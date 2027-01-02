#[cfg(target_os = "breenix")]
use crate::{os, FsStatus};
#[cfg(target_os = "breenix")]
use libbreenix::fs::Statfs;
#[cfg(any(test, target_os = "breenix"))]
use std::collections::HashMap;
#[cfg(target_os = "breenix")]
use std::os::fd::BorrowedFd;
#[cfg(target_os = "breenix")]
use std::sync::OnceLock;
use std::{ffi::OsString, io, os::unix::ffi::OsStringExt};
#[cfg(any(test, target_os = "breenix"))]
use std::{fs, path::Path};

#[cfg(target_os = "breenix")]
pub fn statfs(path: &Path) -> io::Result<FsStatus> {
    use std::os::unix::ffi::OsStrExt;
    extern "C" {
        #[link_name = "statfs"]
        fn path_statfs(path: *const std::ffi::c_char, buf: *mut Statfs) -> i32;
    }
    let name = std::ffi::CString::new(path.as_os_str().as_bytes())?;
    let mut result = Statfs::default();
    // SAFETY: statfs(2) reads the terminated name and writes one C-layout record to the
    // exclusive local.
    if unsafe { path_statfs(name.as_ptr(), &mut result) } == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(os::filesystem(result))
}

#[cfg(target_os = "breenix")]
pub fn fstatfs(fd: BorrowedFd<'_>) -> io::Result<FsStatus> {
    libbreenix::fs::fstatfs(super::descriptor(fd))
        .map(os::filesystem)
        .map_err(super::os_error)
}

pub struct Mount {
    pub source: OsString,
    pub target: OsString,
    pub kind: OsString,
    /// The options in force, in the words of mount(8) on Linux.
    #[cfg(any(target_os = "macos", target_os = "freebsd"))]
    pub options: OsString,
}

// Decode once so an escaped backslash cannot introduce another escape.
fn mount_field(mut value: &[u8]) -> OsString {
    let mut out = Vec::with_capacity(value.len());
    while let Some((&byte, rest)) = value.split_first() {
        let decoded = match value.get(..4) {
            Some(b"\\040") => b' ',
            Some(b"\\011") => b'\t',
            Some(b"\\012") => b'\n',
            Some(b"\\134") => b'\\',
            _ => {
                out.push(byte);
                value = rest;
                continue;
            }
        };
        out.push(decoded);
        value = &value[4..];
    }
    OsString::from_vec(out)
}

#[cfg(any(target_os = "breenix", target_os = "linux"))]
pub fn mounts() -> io::Result<Vec<Mount>> {
    Mount::parse(&std::fs::read("/proc/mounts")?)
}

impl Mount {
    /// Parse proc-style mount records without interpreting path bytes as text.
    pub fn parse(data: &[u8]) -> io::Result<Vec<Mount>> {
        data.split(|&b| b == b'\n')
            .filter(|s| !s.is_empty())
            .map(|line| {
                #[cfg(target_os = "breenix")]
                let separator = u8::is_ascii_whitespace;
                // fstab(5) separates fields with spaces and tabs. A form
                // feed can be a literal byte in the mount point.
                #[cfg(not(target_os = "breenix"))]
                let separator = |b: &u8| matches!(*b, b' ' | b'\t');
                let mut fields = line.split(separator).filter(|s| !s.is_empty());
                let mut field = || {
                    fields.next().map(mount_field).ok_or_else(|| {
                        io::Error::new(io::ErrorKind::InvalidData, "incomplete mount record")
                    })
                };
                Ok(Mount {
                    source: field()?,
                    target: field()?,
                    kind: field()?,
                    #[cfg(any(target_os = "macos", target_os = "freebsd"))]
                    options: field()?,
                })
            })
            .collect()
    }
}

#[cfg(target_os = "breenix")]
const USERS: &str = "/etc/passwd";
#[cfg(target_os = "breenix")]
const GROUPS: &str = "/etc/group";

// Display lookup is not login validation. Keep names as bytes while
// requiring a complete record and a numeric ID in the expected field.
#[cfg(any(test, target_os = "breenix"))]
enum Table {
    Users,
    Groups,
}

#[cfg(any(test, target_os = "breenix"))]
impl Table {
    fn entry<'a>(&self, line: &'a [u8]) -> Option<(u32, &'a [u8])> {
        use super::identity::parse::id;
        if line.iter().any(u8::is_ascii_control) {
            return None;
        }
        let mut fields = line.split(|&b| b == b':');
        let name = fields.next()?;
        fields.next()?; // Password data is irrelevant to display names.
        if name.is_empty() {
            return None;
        }
        let number = id(fields.next()?)?;
        match self {
            Self::Users => {
                id(fields.next()?)?;
                fields.next()?;
                fields.next()?;
                fields.next()?;
            }
            Self::Groups => {
                fields.next()?;
            }
        }
        fields.next().is_none().then_some((number, name))
    }
}

#[cfg(any(test, target_os = "breenix"))]
fn account_names(path: impl AsRef<Path>, table: Table) -> io::Result<HashMap<u32, OsString>> {
    let mut names = HashMap::new();
    for line in fs::read(path)?.split(|&b| b == b'\n') {
        if let Some((id, name)) = table.entry(line.strip_suffix(b"\r").unwrap_or(line)) {
            names
                .entry(id)
                .or_insert_with(|| OsString::from_vec(name.to_vec()));
        }
    }
    Ok(names)
}

// Read each table once per command, even for a long list. One that could not be
// read is read again for the next question.
#[cfg(target_os = "breenix")]
fn known_name(
    id: u32,
    known: &OnceLock<HashMap<u32, OsString>>,
    path: &str,
    table: Table,
) -> Option<OsString> {
    let names = match known.get() {
        Some(names) => names,
        None => {
            let names = account_names(path, table).ok()?;
            known.get_or_init(|| names)
        }
    };
    names.get(&id).cloned()
}

/// The name of a user as the accounts are now, or None if no account has the
/// number. A table that is missing or cannot be read is an error.
#[cfg(target_os = "breenix")]
pub fn find_owner(uid: u32) -> io::Result<Option<OsString>> {
    Ok(account_names(USERS, Table::Users)?.remove(&uid))
}

#[cfg(target_os = "breenix")]
pub fn owner_name(uid: u32) -> Option<OsString> {
    static KNOWN: OnceLock<HashMap<u32, OsString>> = OnceLock::new();
    known_name(uid, &KNOWN, USERS, Table::Users)
}

/// `find_owner` for a group.
#[cfg(target_os = "breenix")]
pub fn find_group(gid: u32) -> io::Result<Option<OsString>> {
    Ok(account_names(GROUPS, Table::Groups)?.remove(&gid))
}

#[cfg(target_os = "breenix")]
pub fn group_name(gid: u32) -> Option<OsString> {
    static KNOWN: OnceLock<HashMap<u32, OsString>> = OnceLock::new();
    known_name(gid, &KNOWN, GROUPS, Table::Groups)
}

#[test]
fn account_bytes_do_not_discard_the_table() {
    use std::os::unix::ffi::OsStrExt;
    let path = std::env::temp_dir().join(format!("bu-accounts-{}", std::process::id()));
    let mut file = fs::File::create_new(&path).unwrap();
    std::io::Write::write_all(&mut file, b"a\xff:x:42:1::/:/\nb:x:43:1::/:/\n").unwrap();
    let names = account_names(&path, Table::Users).unwrap();
    fs::remove_file(path).unwrap();
    assert_eq!(names[&42].as_bytes(), b"a\xff");
    assert_eq!(names[&43].as_bytes(), b"b");
}

#[test]
fn display_names_do_not_require_login_credentials() {
    assert_eq!(
        Table::Users.entry(b"n\xff:*:12:5::relative:"),
        Some((12, &b"n\xff"[..]))
    );
    assert_eq!(Table::Groups.entry(b"g\xe9::5:"), Some((5, &b"g\xe9"[..])));
}

/// statx(2), Linux LP64, into the 256 bytes of its record.
#[cfg(target_os = "linux")]
fn statx(fd: i32, name: &[u8], flags: i32, mask: u32) -> io::Result<[u64; 32]> {
    #[cfg(target_arch = "aarch64")]
    const STATX: i64 = 291;
    #[cfg(target_arch = "x86_64")]
    const STATX: i64 = 332;
    extern "C" {
        fn syscall(number: i64, ...) -> i64;
    }
    let name = std::ffi::CString::new(name)?;
    let mut result = [0u64; 32];
    // SAFETY: the name is terminated, and statx writes a 256-byte record
    // into the exclusive, eight-byte-aligned buffer.
    let done = unsafe { syscall(STATX, fd, name.as_ptr(), flags, mask, result.as_mut_ptr()) };
    match done {
        0 => Ok(result),
        _ => Err(io::Error::last_os_error()),
    }
}
/// What the kernel knows of a file without a question to a server that has it.
#[cfg(target_os = "linux")]
pub struct Known {
    pub device: (u64, u64),
    pub inode: u64,
    /// The type and the permissions, as in inode(7).
    pub mode: u32,
    /// The number of the mount, as in proc_pid_mountinfo(5).
    pub mount: u64,
}
/// The device, the inode number, the type, and the mount of the file that a name leads to, from
/// what the kernel has. A file system of FUSE is not asked: statx(2) with AT_STATX_DONT_SYNC takes
/// "whatever the system has cached", and none of these change. None before Linux 5.8, which
/// was the first to tell the mount.
#[cfg(target_os = "linux")]
pub fn known(path: &std::path::Path) -> io::Result<Option<Known>> {
    use std::os::unix::ffi::OsStrExt;
    const AT_NO_AUTOMOUNT: i32 = 0x800;
    const AT_STATX_DONT_SYNC: i32 = 0x4000;
    const TYPE: u32 = 0x1;
    const INO: u32 = 0x100;
    const MNT_ID: u32 = 0x1000;
    const WANTED: u32 = TYPE | INO | MNT_ID;
    let flags = AT_NO_AUTOMOUNT | AT_STATX_DONT_SYNC;
    let name = path.as_os_str().as_bytes();
    let r = statx(crate::os::fs::AT_FDCWD, name, flags, WANTED)?;
    // stx_mask is the first word, stx_mode at byte 28, stx_ino at 32, stx_dev_major and minor
    // at 136, and stx_mnt_id at 144, on both little-endian targets.
    let told = r[0] as u32 & WANTED == WANTED;
    Ok(told.then_some(Known {
        device: (r[17] & 0xffff_ffff, r[17] >> 32),
        inode: r[4],
        mode: (r[3] >> 32) as u32 & 0xffff,
        mount: r[18],
    }))
}
/// The number of the mount that an open file is reached by, as in proc_pid_mountinfo(5). A bind
/// mount of the same file system has another one, while its device is the same. On FreeBSD and
/// macOS it is the ID of statfs(2), which a nullfs(4) has of its own too. None where the system does
/// not tell.
pub fn mount_of(file: &std::fs::File) -> io::Result<Option<u64>> {
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        const AT_EMPTY_PATH: i32 = 0x1000;
        // Whoever serves the file system is not asked: it can be a user, who does not answer.
        const DONT_SYNC: i32 = 0x4000;
        const MNT_ID: u32 = 0x1000;
        let told = statx(file.as_raw_fd(), b"", AT_EMPTY_PATH | DONT_SYNC, MNT_ID);
        if let Some(r) = told.ok().filter(|r| r[0] as u32 & MNT_ID != 0) {
            return Ok(Some(r[18]));
        }
    }
    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    {
        use std::os::fd::AsRawFd;
        let text = std::fs::read_to_string(format!("/proc/self/fdinfo/{}", file.as_raw_fd()))?;
        Ok(text.lines().find_map(|line| line.strip_prefix("mnt_id:")?.trim().parse().ok()))
    }
    #[cfg(not(any(target_os = "linux", target_os = "breenix")))]
    {
        use std::os::fd::AsFd;
        let [first, second] = super::fstatfs(file.as_fd())?.f_fsid.map(|word| u64::from(word as u32));
        Ok(Some(first << 32 | second).filter(|id| *id != 0))
    }
}
#[test]
fn a_file_tells_its_mount() {
    let mount = |path: &str| mount_of(&fs::File::open(path).unwrap()).unwrap().unwrap();
    let (file, folder) = match cfg!(any(target_os = "linux", target_os = "breenix")) {
        true => ("/proc/self", "/proc"),
        false => ("/dev/null", "/dev"),
    };
    assert_eq!(mount(file), mount(folder));
    assert_ne!(mount(folder), mount("/"));
}
#[cfg(target_os = "linux")]
#[test]
fn what_the_kernel_knows_of_a_file() {
    use std::os::unix::fs::MetadataExt;
    let path = std::env::current_exe().unwrap();
    let file = path.metadata().unwrap();
    // Each kernel that the tests run on is newer than 5.8.
    let known = known(&path).unwrap().unwrap();
    assert_eq!((known.inode, known.mode), (file.ino(), file.mode()));
    let device = file.dev();
    let major = ((device >> 8) & 0xfff) | ((device >> 32) & 0xffff_f000);
    let minor = (device & 0xff) | ((device >> 12) & 0xffff_ff00);
    assert_eq!(known.device, (major, minor));
    let mounts = fs::read_to_string("/proc/self/mountinfo").unwrap();
    let number = format!("{} ", known.mount);
    assert!(mounts.lines().any(|line| line.starts_with(&number)));
}

/// The time that a file was made. None selects standard input via AT_EMPTY_PATH.
#[cfg(target_os = "linux")]
pub fn birth_time(
    path: Option<&std::path::Path>,
    metadata: &std::fs::Metadata,
) -> Option<(i64, i64)> {
    use std::os::unix::{ffi::OsStrExt, fs::MetadataExt};
    const AT_EMPTY_PATH: i32 = 0x1000;
    const INO: u32 = 0x100;
    const BTIME: u32 = 0x800;
    let (fd, flags, name) = match path {
        None => (0, AT_EMPTY_PATH, &b""[..]),
        Some(p) => (
            crate::os::fs::AT_FDCWD,
            if metadata.is_symlink() {
                crate::os::fs::AT_SYMLINK_NOFOLLOW
            } else {
                0
            },
            p.as_os_str().as_bytes(),
        ),
    };
    let result = statx(fd, name, flags, INO | BTIME).ok()?;
    // stx_mask, stx_ino, and stx_dev_major/minor. Reject a replaced path.
    let dev = metadata.dev();
    let major = ((dev >> 8) & 0xfff) | ((dev >> 32) & 0xfffff000);
    let minor = (dev & 0xff) | ((dev >> 12) & 0xffffff00);
    if result[0] as u32 & (INO | BTIME) != INO | BTIME
        || result[4] != metadata.ino()
        || result[17] != major | (minor << 32)
    {
        return None;
    }
    // stx_btime starts at byte 80 on both little-endian targets.
    Some((result[10] as i64, i64::from(result[11] as u32)))
}
