//! One file, for a look at it and a change of its owner or mode.
//!
//! Whoever owns a directory can put something else under a name in it at any time, such as
//! a link to a file of root's. So a command that changes the files of others looks its file
//! up once, in a directory that is open, and what it finds is what it changes.
#[cfg(any(target_os = "linux", target_os = "breenix"))]
use crate::calls::{call, number};
use crate::Entry;
use std::{fs::File, io, os::unix::fs::MetadataExt};

/// Linux and Breenix hold a file of any kind, also one that the user cannot read. The
/// others have no handle for that, so each call looks the name up again there. It is still
/// the name in the open directory, and a link there is followed only on request.
pub struct Found<'a>(Handle<'a>);

enum Handle<'a> {
    Open(&'a File),
    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    Pin(File, Entry<'a>, bool),
    #[cfg(not(any(target_os = "linux", target_os = "breenix")))]
    Name(Entry<'a>, bool),
}

/// What `Found::look` sees.
#[derive(Clone, Copy)]
pub struct Look {
    pub dev: u64,
    pub ino: u64,
    /// With the bits that say the kind.
    pub mode: u32,
    pub uid: u32,
    pub gid: u32,
}
impl Look {
    pub fn is_dir(&self) -> bool {
        self.mode & crate::S_IFMT == crate::S_IFDIR
    }
    pub fn is_symlink(&self) -> bool {
        self.mode & crate::S_IFMT == crate::S_IFLNK
    }
}
impl From<std::fs::Metadata> for Look {
    fn from(m: std::fs::Metadata) -> Self {
        Self {
            dev: m.dev(),
            ino: m.ino(),
            mode: m.mode(),
            uid: m.uid(),
            gid: m.gid(),
        }
    }
}

/// A file that is open for reading.
impl<'a> From<&'a File> for Found<'a> {
    fn from(file: &'a File) -> Self {
        Self(Handle::Open(file))
    }
}

/// chown(2): -1 leaves one as it is.
fn id(id: Option<u32>) -> u32 {
    id.unwrap_or(u32::MAX)
}

#[cfg(any(target_os = "linux", target_os = "breenix"))]
impl<'a> Found<'a> {
    pub fn open(at: Entry<'a>, follow: bool) -> io::Result<Self> {
        Ok(Self(Handle::Pin(at.pin(follow, false)?, at, follow)))
    }

    fn file(&self) -> &File {
        match &self.0 {
            Handle::Open(file) => file,
            Handle::Pin(file, ..) => file,
        }
    }

    pub fn look(&self) -> io::Result<Look> {
        self.file().metadata().map(Look::from)
    }

    pub fn chown(&self, uid: Option<u32>, gid: Option<u32>) -> io::Result<()> {
        use std::os::fd::AsRawFd;
        const AT_EMPTY_PATH: usize = 0x1000;
        let file = self.file();
        let (fd, uid, gid) = (
            file.as_raw_fd() as usize,
            id(uid) as usize,
            id(gid) as usize,
        );
        let name = c"".as_ptr() as usize;
        // SAFETY: with AT_EMPTY_PATH, fchownat(2) acts on the open descriptor and only
        // reads the terminated empty name. Std's fchown refuses O_PATH.
        unsafe { call(number::FCHOWNAT, [fd, name, uid, gid, AT_EMPTY_PATH, 0]) }.map(drop)
    }

    /// The file is not a link.
    pub fn set_mode(&self, mode: u32) -> io::Result<()> {
        let mode = mode & 0o7777;
        match &self.0 {
            Handle::Open(file) => file.set_permissions(permissions(mode)),
            #[cfg(target_os = "linux")]
            Handle::Pin(file, at, follow) => match held_mode(file, mode) {
                Some(result) => result,
                None => named_mode(file, *at, *follow, mode),
            },
            #[cfg(target_os = "breenix")]
            Handle::Pin(file, at, follow) => named_mode(file, *at, *follow, mode),
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "breenix"))]
fn permissions(mode: u32) -> std::fs::Permissions {
    std::os::unix::fs::PermissionsExt::from_mode(mode)
}

/// Set the mode of what an O_PATH descriptor holds. fchmodat2(2) does it from Linux 6.6 on,
/// and its name in /proc/self/fd does it before (proc(5)). A filter of system calls can
/// answer EPERM for a call that it does not know. None means that there is neither.
#[cfg(target_os = "linux")]
fn held_mode(file: &File, mode: u32) -> Option<io::Result<()>> {
    use std::os::fd::AsRawFd;
    const AT_EMPTY_PATH: usize = 0x1000;
    let (fd, name) = (file.as_raw_fd(), c"".as_ptr() as usize);
    let args = [fd as usize, name, mode as usize, AT_EMPTY_PATH, 0, 0];
    // SAFETY: fchmodat2(2) only reads the terminated empty name. Std's fchmod refuses O_PATH.
    match unsafe { call(crate::calls::shared::FCHMODAT2, args) } {
        Err(e) if matches!(e.raw_os_error(), Some(38 | crate::errno::EPERM)) => {}
        result => return Some(result.map(drop)),
    }
    let name = format!("/proc/self/fd/{fd}");
    let same = |m: std::fs::Metadata| {
        let held = file.metadata();
        held.is_ok_and(|held| (held.dev(), held.ino()) == (m.dev(), m.ino()))
    };
    let leads = std::fs::metadata(&name).is_ok_and(same);
    leads.then(|| std::fs::set_permissions(name, permissions(mode)))
}

/// The same through a second descriptor. Where the file cannot be read, and for a device or
/// a socket, whose opening can fail or do something, only its name in the open directory is
/// left. That call follows a link, so there is a look right before it.
#[cfg(any(target_os = "linux", target_os = "breenix"))]
fn named_mode(file: &File, at: Entry, follow: bool, mode: u32) -> io::Result<()> {
    use std::os::{fd::AsRawFd, unix::ffi::OsStrExt};
    let changed = || io::Error::other("file changed during traversal");
    let held = file.metadata()?;
    let same = |m: Look| (m.dev, m.ino) == (held.dev(), held.ino());
    if held.is_file() || held.is_dir() {
        match at.open_read(follow, false) {
            Ok(open) if same(open.metadata()?.into()) => {
                return open.set_permissions(permissions(mode))
            }
            Ok(_) => return Err(changed()),
            Err(e) if e.kind() != io::ErrorKind::PermissionDenied => return Err(e),
            Err(_) => {}
        }
    }
    if !same(Found::open(at, follow)?.look()?) {
        return Err(changed());
    }
    const AT_FDCWD: i32 = -100;
    let dir = at.parent.map_or(AT_FDCWD, |dir| dir.as_raw_fd());
    let name = std::ffi::CString::new(at.name.as_os_str().as_bytes())?;
    let args = [dir as usize, name.as_ptr() as usize, mode as usize, 0, 0, 0];
    // SAFETY: fchmodat(2) only reads the terminated name, which outlives the call. Std has
    // no chmod relative to a directory.
    unsafe { call(number::FCHMODAT, args) }.map(drop)
}

#[cfg(not(any(target_os = "linux", target_os = "breenix")))]
impl<'a> Found<'a> {
    /// A name that is not there fails in the call that uses it.
    pub fn open(at: Entry<'a>, follow: bool) -> io::Result<Self> {
        Ok(Self(Handle::Name(at, follow)))
    }

    pub fn look(&self) -> io::Result<Look> {
        let s = match &self.0 {
            Handle::Open(file) => return file.metadata().map(Look::from),
            Handle::Name(at, true) => at.status_through()?,
            Handle::Name(at, false) => at.status()?,
        };
        Ok(Look {
            dev: s.st_dev,
            ino: s.st_ino,
            mode: s.st_mode,
            uid: s.st_uid,
            gid: s.st_gid,
        })
    }

    pub fn chown(&self, uid: Option<u32>, gid: Option<u32>) -> io::Result<()> {
        match &self.0 {
            Handle::Open(file) => std::os::unix::fs::fchown(file, uid, gid),
            Handle::Name(at, follow) => at.set_owner(id(uid), id(gid), *follow),
        }
    }

    /// The file is not a link.
    pub fn set_mode(&self, mode: u32) -> io::Result<()> {
        match &self.0 {
            Handle::Open(file) => {
                file.set_permissions(std::os::unix::fs::PermissionsExt::from_mode(mode))
            }
            Handle::Name(at, follow) => at.set_mode(mode & 0o7777, *follow),
        }
    }
}

#[test]
fn a_change_reaches_what_was_found() -> io::Result<()> {
    use std::{fs, os::unix::fs::symlink, path::Path};
    let root = std::env::temp_dir().join(format!("bu-found-{}", std::process::id()));
    fs::create_dir(&root)?;
    let result = (|| {
        for name in ["other", "file"] {
            fs::write(root.join(name), "")?;
            fs::set_permissions(
                root.join(name),
                std::os::unix::fs::PermissionsExt::from_mode(0o600),
            )?;
        }
        let parent = File::open(&root)?;
        let at = Entry {
            parent: Some(&parent),
            name: Path::new("file"),
        };
        // The file needs no permission.
        let mode = |name| fs::symlink_metadata(root.join(name)).map(|m| m.mode() & 0o7777);
        for bits in [0, 0o200, 0o640] {
            Found::open(at, false)?.set_mode(bits)?;
            assert_eq!(mode("file")?, bits);
        }
        let found = Found::open(at, false)?;
        let look = found.look()?;
        found.chown(Some(look.uid), None)?;
        found.chown(None, None)?;
        #[cfg(any(target_os = "linux", target_os = "breenix"))]
        named_mode(&at.pin(false, false)?, at, false, 0o604)?;
        // A link takes the place of the name.
        fs::rename(root.join("file"), root.join("moved"))?;
        symlink("other", root.join("file"))?;
        let _ = found.set_mode(0o644);
        assert_eq!(mode("other")?, 0o600);
        #[cfg(any(target_os = "linux", target_os = "breenix"))]
        {
            assert_eq!(mode("moved")?, 0o644);
            let Handle::Pin(file, ..) = &found.0 else {
                unreachable!()
            };
            assert!(named_mode(file, at, false, 0o666).is_err());
            assert_eq!(mode("other")?, 0o600);
        }
        assert!(Found::open(at, false)?.look()?.is_symlink());
        Found::open(at, true)?.set_mode(0o660)?;
        assert_eq!(mode("other")?, 0o660);
        Ok(())
    })();
    fs::remove_dir_all(&root)?;
    result
}
