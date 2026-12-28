//! One file, for a look at it and a change of its owner or mode.
//!
//! Whoever owns a directory can put something else under a name in it at any time, such as
//! a link to a file of root's. So a command that changes the files of others looks its file
//! up once, in a directory that is open, and what it finds is what it changes.
#[cfg(any(target_os = "linux", target_os = "breenix"))]
use crate::calls::{call, number};
use crate::Entry;
use std::{fs::File, io, os::unix::fs::MetadataExt};

/// Linux, Breenix, and FreeBSD hold a file of any kind, also one that the user cannot read.
/// macOS has no handle for that, so each call looks the name up again there. It is still
/// the name in the open directory, and a link there is followed only on request.
pub struct Found<'a>(Handle<'a>);

enum Handle<'a> {
    Open(&'a File),
    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    Pin(File, Entry<'a>, bool),
    /// A name that nobody else can give to another file.
    #[cfg(target_os = "linux")]
    Name(Entry<'a>),
    #[cfg(target_os = "freebsd")]
    Held(File),
    #[cfg(target_os = "macos")]
    Name(Entry<'a>, bool),
}

impl<'a> Found<'a> {
    /// The file with a name in a directory where nobody else can put another one in its place.
    /// So it needs no handle, where the system can change a file by its name and never follows
    /// a link there. A name that is not there can fail as late as in the call that uses it.
    pub fn named(at: Entry<'a>) -> io::Result<Self> {
        #[cfg(target_os = "linux")]
        return Ok(Self(Handle::Name(at)));
        #[cfg(not(target_os = "linux"))]
        Self::open(at, false)
    }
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
    /// Whether nobody but the user ME and the superuser can put another file in the place of
    /// one in this directory. The mode shows it for an access control list too, as the most
    /// that the list gives is in the bits of the group (acl(5)).
    pub fn is_kept_by(&self, me: u32) -> bool {
        self.is_dir() && self.mode & 0o022 == 0 && (self.uid == 0 || self.uid == me)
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

    pub fn look(&self) -> io::Result<Look> {
        match &self.0 {
            Handle::Open(file) => file.metadata().map(Look::from),
            Handle::Pin(file, ..) => file.metadata().map(Look::from),
            #[cfg(target_os = "linux")]
            Handle::Name(at) => at.status().map(|s| Look {
                dev: s.st_dev,
                ino: s.st_ino,
                mode: s.st_mode,
                uid: s.st_uid,
                gid: s.st_gid,
            }),
        }
    }

    pub fn chown(&self, uid: Option<u32>, gid: Option<u32>) -> io::Result<()> {
        use std::os::fd::AsRawFd;
        let file = match &self.0 {
            Handle::Open(file) => *file,
            Handle::Pin(file, ..) => file,
            #[cfg(target_os = "linux")]
            Handle::Name(at) => return at.set_owner_nofollow(id(uid), id(gid)),
        };
        let (fd, own, group) = (
            file.as_raw_fd() as usize,
            id(uid) as usize,
            id(gid) as usize,
        );
        let name = c"".as_ptr() as usize;
        // SAFETY: with AT_EMPTY_PATH, fchownat(2) acts on the open descriptor and only
        // reads the terminated empty name. Std's fchown refuses O_PATH.
        let held = unsafe { call(number::FCHOWNAT, [fd, name, own, group, AT_EMPTY_PATH, 0]) };
        match (held, &self.0) {
            // Breenix's kernel refuses every O_PATH descriptor until December 25, 2026.
            (Err(e), Handle::Pin(file, at, follow))
                if e.raw_os_error() == Some(crate::errno::EBADF) =>
            {
                named_owner(file, *at, *follow, uid, gid)
            }
            (result, _) => result.map(drop),
        }
    }

    /// The file is not a link.
    pub fn set_mode(&self, mode: u32) -> io::Result<()> {
        let mode = mode & 0o7777;
        match &self.0 {
            Handle::Open(file) => file.set_permissions(permissions(mode)),
            Handle::Pin(file, at, follow) => match held_mode(file, mode) {
                Some(result) => result,
                None => named_mode(file, *at, *follow, mode),
            },
            #[cfg(target_os = "linux")]
            Handle::Name(at) => match at.set_mode_nofollow(mode) {
                Err(e) if is_unknown(&e) => Self::open(*at, false)?.set_mode(mode),
                result => result,
            },
        }
    }
}

#[cfg(not(target_os = "macos"))]
impl Entry<'_> {
    /// Give the entry, which may be a link, the user and the group that `choose` has
    /// for what it finds. `u32::MAX` leaves one as it is. What is looked at is what
    /// changes, whatever has the name by then.
    pub fn give(&self, choose: impl FnOnce(u32, u32) -> (u32, u32)) -> io::Result<()> {
        let found = Found::open(*self, false)?;
        let look = found.look()?;
        match choose(look.uid, look.gid) {
            (u32::MAX, u32::MAX) => Ok(()),
            (uid, gid) => found.chown(Some(uid), Some(gid)),
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "breenix"))]
const AT_EMPTY_PATH: usize = 0x1000;

#[cfg(any(target_os = "linux", target_os = "breenix"))]
fn permissions(mode: u32) -> std::fs::Permissions {
    std::os::unix::fs::PermissionsExt::from_mode(mode)
}

/// Whether a system call may be one that the kernel, or a filter, does not know.
#[cfg(any(target_os = "linux", target_os = "breenix"))]
fn is_unknown(e: &io::Error) -> bool {
    matches!(e.raw_os_error(), Some(38 | crate::errno::EPERM))
}

#[cfg(target_os = "linux")]
impl Entry<'_> {
    /// fchmodat2(2), which older kernels lack. It fails for a link.
    fn set_mode_nofollow(&self, mode: u32) -> io::Result<()> {
        use std::os::{fd::AsRawFd, unix::ffi::OsStrExt};
        const AT_FDCWD: i32 = -100;
        const AT_SYMLINK_NOFOLLOW: usize = 0x100;
        let dir = self.parent.map_or(AT_FDCWD, |dir| dir.as_raw_fd()) as usize;
        let name = std::ffi::CString::new(self.name.as_os_str().as_bytes())?;
        let name = name.as_ptr() as usize;
        let args = [dir, name, mode as usize, AT_SYMLINK_NOFOLLOW, 0, 0];
        // SAFETY: the kernel only reads the terminated name, which outlives the call.
        unsafe { call(crate::calls::shared::FCHMODAT2, args) }.map(drop)
    }
}

/// Set the mode of what an O_PATH descriptor holds. fchmodat2(2) does it from Linux 6.6 on,
/// and its name in /proc/self/fd does it before (proc(5)). A filter of system calls can
/// answer EPERM for a call that it does not know. Breenix has the call since it takes such
/// a descriptor in fchownat(2), and never the way through the name. None means that there is
/// neither.
#[cfg(any(target_os = "linux", target_os = "breenix"))]
fn held_mode(file: &File, mode: u32) -> Option<io::Result<()>> {
    use std::os::fd::AsRawFd;
    let (fd, name) = (file.as_raw_fd(), c"".as_ptr() as usize);
    let args = [fd as usize, name, mode as usize, AT_EMPTY_PATH, 0, 0];
    // SAFETY: fchmodat2(2) only reads the terminated empty name. Std's fchmod refuses O_PATH.
    match unsafe { call(crate::calls::shared::FCHMODAT2, args) } {
        Err(e) if is_unknown(&e) => {}
        result => return Some(result.map(drop)),
    }
    if cfg!(target_os = "breenix") {
        return None;
    }
    let name = format!("/proc/self/fd/{fd}");
    let same = |m: std::fs::Metadata| {
        let held = file.metadata();
        held.is_ok_and(|held| (held.dev(), held.ino()) == (m.dev(), m.ino()))
    };
    let leads = std::fs::metadata(&name).is_ok_and(same);
    leads.then(|| std::fs::set_permissions(name, permissions(mode)))
}

/// Where a change that a held file does not take goes instead.
#[cfg(any(target_os = "linux", target_os = "breenix"))]
enum Way {
    /// A second descriptor for the file.
    Open(File),
    /// Its name in the open directory, as the number of the directory and the name.
    Name(usize, std::ffi::CString),
}

/// The name is left where the file cannot be read, and for a link, a device, or a socket,
/// whose opening fails or can do something. It led to the file right before.
#[cfg(any(target_os = "linux", target_os = "breenix"))]
fn way(file: &File, at: Entry, follow: bool) -> io::Result<Way> {
    use std::os::{fd::AsRawFd, unix::ffi::OsStrExt};
    let changed = || io::Error::other("file changed during traversal");
    let held = file.metadata()?;
    let same = |m: Look| (m.dev, m.ino) == (held.dev(), held.ino());
    if held.is_file() || held.is_dir() {
        match at.open_read(follow, false) {
            Ok(open) if same(open.metadata()?.into()) => return Ok(Way::Open(open)),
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
    Ok(Way::Name(dir as usize, name))
}

/// The call for a name follows a link.
#[cfg(any(target_os = "linux", target_os = "breenix"))]
fn named_mode(file: &File, at: Entry, follow: bool, mode: u32) -> io::Result<()> {
    let (dir, name) = match way(file, at, follow)? {
        Way::Open(file) => return file.set_permissions(permissions(mode)),
        Way::Name(dir, name) => (dir, name),
    };
    let args = [dir, name.as_ptr() as usize, mode as usize, 0, 0, 0];
    // SAFETY: fchmodat(2) only reads the terminated name, which outlives the call.
    unsafe { call(number::FCHMODAT, args) }.map(drop)
}

/// This one follows a link only if `follow` found the file behind one.
#[cfg(any(target_os = "linux", target_os = "breenix"))]
fn named_owner(
    file: &File,
    at: Entry,
    follow: bool,
    uid: Option<u32>,
    gid: Option<u32>,
) -> io::Result<()> {
    const AT_SYMLINK_NOFOLLOW: usize = 0x100;
    let (dir, name) = match way(file, at, follow)? {
        Way::Open(file) => return std::os::unix::fs::fchown(&file, uid, gid),
        Way::Name(dir, name) => (dir, name),
    };
    let flags = match follow && Found::open(at, false)?.look()?.is_symlink() {
        true => 0,
        false => AT_SYMLINK_NOFOLLOW,
    };
    let (uid, gid) = (id(uid) as usize, id(gid) as usize);
    // SAFETY: fchownat(2) only reads the terminated name, which outlives the call.
    unsafe { call(number::FCHOWNAT, [dir, name.as_ptr() as usize, uid, gid, flags, 0]) }.map(drop)
}

/// open(2), chmod(2), and chown(2) of FreeBSD: O_PATH, and AT_EMPTY_PATH with its descriptor.
#[cfg(target_os = "freebsd")]
impl<'a> Found<'a> {
    pub fn open(at: Entry<'a>, follow: bool) -> io::Result<Self> {
        Ok(Self(Handle::Held(at.hold(follow)?)))
    }

    fn file(&self) -> &File {
        match &self.0 {
            Handle::Open(file) => file,
            Handle::Held(file) => file,
        }
    }

    pub fn look(&self) -> io::Result<Look> {
        self.file().metadata().map(Look::from)
    }

    /// Linux clears the set-ID bits of anything but a directory in every call. FreeBSD
    /// leaves them when root calls, so a program would run with the rights of its new
    /// owner, and when nothing changes. Here they are cleared right after.
    pub fn chown(&self, uid: Option<u32>, gid: Option<u32>) -> io::Result<()> {
        crate::own_held(self.file(), id(uid), id(gid))?;
        let look = self.look()?;
        // Linux keeps the group's bit where the group may not execute, because it is about
        // locks there (inode(7)). execve(2) of FreeBSD gives such a program the group too.
        match look.mode & 0o6000 {
            bits if bits == 0 || look.is_dir() || look.is_symlink() => Ok(()),
            bits => self.set_mode(look.mode & !bits),
        }
    }

    /// The file is not a link.
    pub fn set_mode(&self, mode: u32) -> io::Result<()> {
        crate::mode_held(self.file(), mode & 0o7777)
    }
}

#[cfg(target_os = "macos")]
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
        #[cfg(target_os = "freebsd")]
        for bits in [0o2705, 0o2745, 0o4700, 0o6755] {
            // The group of the directory need not be one of ours.
            found.chown(None, Some(crate::effective_gid()))?;
            found.set_mode(bits)?;
            assert_eq!(mode("file")?, bits);
            found.chown(None, None)?;
            assert_eq!(mode("file")?, bits & 0o777);
        }
        #[cfg(any(target_os = "linux", target_os = "breenix"))]
        named_mode(&at.pin(false, false)?, at, false, 0o604)?;
        // A link takes the place of the name.
        fs::rename(root.join("file"), root.join("moved"))?;
        symlink("other", root.join("file"))?;
        let _ = found.set_mode(0o644);
        assert_eq!(mode("other")?, 0o600);
        #[cfg(not(target_os = "macos"))]
        assert_eq!(mode("moved")?, 0o644);
        #[cfg(any(target_os = "linux", target_os = "breenix"))]
        {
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

#[test]
fn only_a_directory_that_nobody_else_writes_is_kept() {
    let look = |mode, uid| Look {
        dev: 1,
        ino: 1,
        mode,
        uid,
        gid: 0,
    };
    let dir = crate::S_IFDIR;
    assert!(look(dir | 0o755, 7).is_kept_by(7));
    assert!(look(dir | 0o755, 0).is_kept_by(7));
    assert!(!look(dir | 0o755, 8).is_kept_by(7));
    assert!(!look(dir | 0o775, 7).is_kept_by(7));
    assert!(!look(dir | 0o757, 7).is_kept_by(7));
    assert!(!look(dir | 0o1777, 0).is_kept_by(7));
    assert!(!look(crate::S_IFREG | 0o644, 7).is_kept_by(7));
}

/// A kernel that refuses AT_EMPTY_PATH for an O_PATH descriptor, as Breenix's did: a filter
/// of the thread's system calls plays it.
#[cfg(target_os = "linux")]
#[test]
fn a_kernel_that_refuses_a_held_file_still_changes_its_owner() {
    use crate::privilege::Instruction;
    use std::{fs, os::unix::fs::symlink, path::Path};
    let step = |code, jump_true, jump_false, value| Instruction {
        code,
        jump_true,
        jump_false,
        value,
    };
    // seccomp(2): the number is at 0, and the low half of the fifth argument at 48.
    let filter = [
        step(0x20, 0, 0, 0),
        step(0x15, 0, 3, number::FCHOWNAT as u32),
        step(0x20, 0, 0, 48),
        step(0x45, 0, 1, AT_EMPTY_PATH as u32),
        step(0x06, 0, 0, 0x0005_0000 | crate::errno::EBADF as u32),
        step(0x06, 0, 0, 0x7fff_0000),
    ];
    let root = std::env::temp_dir().join(format!("bu-found-refused-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let work = || -> io::Result<()> {
        crate::privilege::set_no_new_privs()?;
        crate::privilege::filter_system_calls(&filter)?;
        let parent = File::open(&root)?;
        let at = |name| Entry {
            parent: Some(&parent),
            name: Path::new(name),
        };
        let status = |name: &str| fs::symlink_metadata(root.join(name)).map(Look::from);
        fs::write(root.join("file"), "")?;
        fs::write(root.join("secret"), "")?;
        fs::set_permissions(root.join("secret"), permissions(0o200))?;
        fs::create_dir(root.join("dir"))?;
        symlink("file", root.join("link"))?;
        symlink("nowhere", root.join("dangling"))?;
        at("fifo").make_node(0o010600, 0)?;
        // Root gives the files away, and others may only name themselves.
        let me = status("file")?;
        let (uid, gid) = match me.uid {
            0 => (4001, 4002),
            uid => (uid, me.gid),
        };
        for name in ["file", "secret", "dir", "dangling", "fifo"] {
            let found = Found::open(at(name), false)?;
            found.chown(Some(uid), None)?;
            assert_eq!((status(name)?.uid, status(name)?.gid), (uid, me.gid), "{name}");
            found.chown(None, Some(gid))?;
            assert_eq!((status(name)?.uid, status(name)?.gid), (uid, gid), "{name}");
        }
        at("dir").give(|_, _| (me.uid, me.gid))?;
        assert_eq!((status("dir")?.uid, status("dir")?.gid), (me.uid, me.gid));
        // The link itself, or the file behind it.
        Found::open(at("file"), false)?.chown(Some(me.uid), Some(me.gid))?;
        Found::open(at("link"), false)?.chown(Some(uid), Some(gid))?;
        assert_eq!((status("link")?.uid, status("file")?.uid), (uid, me.uid));
        Found::open(at("link"), true)?.chown(Some(uid), Some(gid))?;
        assert_eq!(status("file")?.uid, uid);
        // Something else has the name: that keeps its owner.
        for name in ["file", "fifo"] {
            let found = Found::open(at(name), false)?;
            fs::rename(root.join(name), root.join("moved"))?;
            fs::write(root.join("other"), "")?;
            symlink("other", root.join(name))?;
            assert!(found.chown(Some(uid), Some(gid)).is_err(), "{name}");
            for name in ["other", name] {
                assert_eq!(status(name)?.uid, me.uid, "{name}");
            }
        }
        Ok(())
    };
    let result = std::thread::scope(|scope| scope.spawn(work).join().unwrap());
    fs::remove_dir_all(&root).unwrap();
    result.unwrap();
}
