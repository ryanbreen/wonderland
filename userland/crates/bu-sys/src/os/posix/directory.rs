//! Descriptor-relative lookup, enumeration, and removal keep working
//! when another directory replaces the original path.
use super::{abi, checked};
use crate::Status;
use std::{
    ffi::{c_char, c_void, CStr, CString, OsStr, OsString},
    fs::File,
    io,
    mem::MaybeUninit,
    os::{
        fd::{AsRawFd, FromRawFd, IntoRawFd},
        unix::ffi::OsStrExt,
    },
    path::Path,
};

// POSIX openat, fstatat, faccessat, unlinkat, and directory streams.
// status_fields, pinned_entries, and remaining_names exercise these calls.
extern "C" {
    fn openat(dir: i32, path: *const c_char, flags: i32, ...) -> i32;
    #[cfg_attr(
        all(target_os = "macos", target_arch = "x86_64"),
        link_name = "fstatat$INODE64"
    )]
    fn fstatat(dir: i32, path: *const c_char, out: *mut abi::Stat, flags: i32) -> i32;
    fn faccessat(dir: i32, path: *const c_char, mode: i32, flags: i32) -> i32;
    fn fchownat(dir: i32, path: *const c_char, uid: u32, gid: u32, flags: i32) -> i32;
    #[cfg(not(target_os = "linux"))]
    fn fchmodat(dir: i32, path: *const c_char, mode: abi::Mode, flags: i32) -> i32;
    fn unlinkat(dir: i32, path: *const c_char, flags: i32) -> i32;
    #[cfg_attr(
        all(target_os = "macos", target_arch = "x86_64"),
        link_name = "fdopendir$INODE64"
    )]
    fn fdopendir(fd: i32) -> *mut c_void;
    #[cfg_attr(
        all(target_os = "macos", target_arch = "x86_64"),
        link_name = "readdir$INODE64"
    )]
    fn readdir(stream: *mut c_void) -> *const c_char;
    fn closedir(stream: *mut c_void) -> i32;
    // archive_entries exercises these.
    fn mkdirat(dir: i32, path: *const c_char, mode: abi::Mode) -> i32;
    fn symlinkat(target: *const c_char, dir: i32, path: *const c_char) -> i32;
    fn readlinkat(dir: i32, path: *const c_char, out: *mut u8, len: usize) -> isize;
    fn renameat(from: i32, old: *const c_char, to: i32, new: *const c_char) -> i32;
    fn linkat(from: i32, old: *const c_char, to: i32, new: *const c_char, flags: i32) -> i32;
    #[cfg(any(target_os = "macos", target_os = "freebsd"))]
    fn mkfifoat(dir: i32, path: *const c_char, mode: abi::Mode) -> i32;
    fn mknodat(dir: i32, path: *const c_char, mode: abi::Mode, device: abi::Device) -> i32;
}

// open(2) and chmod(2) of FreeBSD. a_change_reaches_what_was_found exercises them.
#[cfg(target_os = "freebsd")]
const O_PATH: u32 = 0x40_0000;
#[cfg(target_os = "freebsd")]
const AT_EMPTY_PATH: i32 = 0x4000;

/// chown(2) for what `Entry::hold` holds.
#[cfg(target_os = "freebsd")]
pub(crate) fn own_held(file: &File, uid: u32, gid: u32) -> io::Result<()> {
    let fd = file.as_raw_fd();
    // SAFETY: with AT_EMPTY_PATH, fchownat(2) acts on the open descriptor and only reads
    // the terminated empty name. Std's fchown refuses O_PATH.
    checked(unsafe { fchownat(fd, c"".as_ptr(), uid, gid, AT_EMPTY_PATH) })
}

/// chmod(2) for the same.
#[cfg(target_os = "freebsd")]
pub(crate) fn mode_held(file: &File, mode: u32) -> io::Result<()> {
    let fd = file.as_raw_fd();
    // SAFETY: as in own_held, for fchmodat(2).
    checked(unsafe { fchmodat(fd, c"".as_ptr(), mode as abi::Mode, AT_EMPTY_PATH) })
}

/// A path relative to an open directory, or to the current one. No call
/// except `is_writable`, `pin_directory`, `open_write`, `open_read(true, _)`,
/// `pin(true, _)`, and `open_component(true)` follows a final symbolic link.
/// Std resolves whole paths, so it has no safe equivalent of these calls.
#[derive(Clone, Copy)]
pub struct Entry<'a> {
    pub parent: Option<&'a File>,
    pub name: &'a Path,
}

/// FreeBSD open(2) refuses a symbolic link under O_NOFOLLOW with EMLINK, which
/// reads as "Too many links". Linux and macOS say that the name is not a
/// directory when one was asked for, and otherwise report a loop.
fn refused_link(error: io::Error, flags: u32) -> io::Error {
    // intro(2) numbers both.
    const EMLINK: i32 = 31;
    const ENOTDIR: i32 = 20;
    if !cfg!(target_os = "freebsd") || error.raw_os_error() != Some(EMLINK) {
        return error;
    }
    io::Error::from_raw_os_error(if flags & abi::O_DIRECTORY != 0 {
        ENOTDIR
    } else {
        crate::errno::ELOOP
    })
}

impl Entry<'_> {
    /// The directory number, and a name that stays terminated while held.
    fn parts(&self) -> io::Result<(i32, CString)> {
        let dir = self.parent.map_or(abi::AT_FDCWD, AsRawFd::as_raw_fd);
        Ok((dir, CString::new(self.name.as_os_str().as_bytes())?))
    }

    pub fn status(&self) -> io::Result<Status> {
        let (dir, name) = self.parts()?;
        Self::look_up(dir, &name, abi::AT_SYMLINK_NOFOLLOW)
    }

    /// The status of what a final link leads to.
    pub fn status_through(&self) -> io::Result<Status> {
        let (dir, name) = self.parts()?;
        Self::look_up(dir, &name, 0)
    }

    /// The status of a path, without following a final link. This allocates
    /// nothing, so a signal handler can call it.
    pub(crate) fn status_of(path: &CStr) -> io::Result<Status> {
        Self::look_up(abi::AT_FDCWD, path, abi::AT_SYMLINK_NOFOLLOW)
    }

    /// The status of a name in an open folder, in the same way.
    pub(crate) fn status_in(folder: &File, name: &CStr) -> io::Result<Status> {
        Self::look_up(folder.as_raw_fd(), name, abi::AT_SYMLINK_NOFOLLOW)
    }

    fn look_up(dir: i32, name: &CStr, flags: i32) -> io::Result<Status> {
        let mut out = MaybeUninit::<abi::Stat>::zeroed();
        // SAFETY: `name` ends in a NUL, and `out` has the size of the record. A signal
        // handler may make this call too.
        checked(unsafe { fstatat(dir, name.as_ptr(), out.as_mut_ptr(), flags) })?;
        // SAFETY: Stat holds only integers, so the zeroed record was valid before the call
        // filled it.
        let s = unsafe { out.assume_init() };
        #[cfg(target_os = "macos")]
        let (st_dev, st_rdev) = (s.dev as u64, s.rdev as u64);
        #[cfg(not(target_os = "macos"))]
        let (st_dev, st_rdev) = (s.dev, s.rdev);
        #[cfg(target_os = "linux")]
        let st_mode = s.mode;
        #[cfg(not(target_os = "linux"))]
        let st_mode = u32::from(s.mode);
        #[cfg(any(target_os = "macos", all(target_os = "linux", target_arch = "aarch64")))]
        let st_nlink = u64::from(s.nlink);
        #[cfg(any(
            target_os = "freebsd",
            all(target_os = "linux", target_arch = "x86_64")
        ))]
        let st_nlink = s.nlink;
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        let st_blksize = s.blksize;
        #[cfg(not(all(target_os = "linux", target_arch = "x86_64")))]
        let st_blksize = i64::from(s.blksize);
        Ok(Status {
            st_dev,
            st_ino: s.ino,
            st_mode,
            st_nlink,
            st_uid: s.uid,
            st_gid: s.gid,
            st_rdev,
            st_size: s.size,
            st_blksize,
            st_blocks: s.blocks,
            st_atime: s.accessed.sec,
            st_atime_nsec: s.accessed.nsec,
            st_mtime: s.modified.sec,
            st_mtime_nsec: s.modified.nsec,
            st_ctime: s.changed.sec,
            st_ctime_nsec: s.changed.nsec,
        })
    }

    /// Exclusive creation relative to the pinned parent, including for dangling links.
    pub fn create_new(&self, mode: u32) -> io::Result<File> {
        self.output(abi::O_CREAT | abi::O_EXCL, mode)
    }

    /// Open relative to the pinned parent without following links or waiting on a FIFO.
    pub fn open_read_nofollow(&self) -> io::Result<File> {
        self.open(abi::O_NOFOLLOW | abi::O_NONBLOCK, 0)
    }

    /// Open for reading without waiting on a FIFO, following a final link
    /// only on request, and accepting only a directory on request.
    pub fn open_read(&self, follow: bool, directory: bool) -> io::Result<File> {
        self.open(abi::O_NONBLOCK | Self::lookup(follow, directory), 0)
    }

    /// `open_read` that leaves the time of the last access alone, for the owner and the superuser.
    #[cfg(target_os = "linux")]
    pub fn open_read_unseen(&self, follow: bool, directory: bool) -> io::Result<File> {
        self.open(abi::O_NOATIME | abi::O_NONBLOCK | Self::lookup(follow, directory), 0)
    }

    /// `open_read` for a handle that names the file but cannot read it,
    /// which needs no permission on the file and opens no device. Without
    /// `follow`, a final link is itself the file.
    #[cfg(target_os = "linux")]
    pub fn pin(&self, follow: bool, directory: bool) -> io::Result<File> {
        self.open(abi::O_PATH | Self::lookup(follow, directory), 0)
    }

    fn lookup(follow: bool, directory: bool) -> u32 {
        let link = if follow { 0 } else { abi::O_NOFOLLOW };
        link | if directory { abi::O_DIRECTORY } else { 0 }
    }

    /// Inspect the opened file before truncating. A substituted FIFO must not block.
    pub fn open_write_nofollow(&self) -> io::Result<File> {
        self.output(abi::O_NONBLOCK, 0)
    }

    /// Open a file to write at its end, and make it if it is not there.
    pub fn open_append_nofollow(&self, mode: u32) -> io::Result<File> {
        self.output(abi::O_CREAT | abi::O_APPEND, mode)
    }

    /// Open a device or pipe for writing. This follows links, and waits for
    /// the reader of a FIFO.
    pub fn open_write(&self) -> io::Result<File> {
        self.open(abi::O_WRONLY, 0)
    }

    fn output(&self, extra: u32, mode: u32) -> io::Result<File> {
        self.open(abi::O_WRONLY | abi::O_NOFOLLOW | extra, mode)
    }

    fn open(&self, flags: u32, mode: u32) -> io::Result<File> {
        let (dir, name) = self.parts()?;
        let flags = flags | abi::O_CLOEXEC;
        // SAFETY: openat(2) only reads the terminated name, which outlives the call, and
        // takes the creation mode as a promoted integer.
        let fd = unsafe { openat(dir, name.as_ptr(), flags as i32, mode & 0o7777) };
        checked(fd).map_err(|e| refused_link(e, flags))?;
        // SAFETY: the open succeeded, so fd is a new descriptor with no other owner.
        Ok(unsafe { File::from_raw_fd(fd) })
    }

    pub fn set_owner_nofollow(&self, uid: u32, gid: u32) -> io::Result<()> {
        let (dir, name) = self.parts()?;
        // SAFETY: fchownat(2) only reads the terminated name, which outlives the call.
        checked(unsafe { fchownat(dir, name.as_ptr(), uid, gid, abi::AT_SYMLINK_NOFOLLOW) })
    }

    /// `pin` for FreeBSD.
    #[cfg(target_os = "freebsd")]
    pub(crate) fn hold(&self, follow: bool) -> io::Result<File> {
        self.open(O_PATH | Self::lookup(follow, false), 0)
    }

    /// The same as set_owner_nofollow, and a final link is followed on request.
    #[cfg(target_os = "macos")]
    pub(crate) fn set_owner(&self, uid: u32, gid: u32, follow: bool) -> io::Result<()> {
        let (dir, name) = self.parts()?;
        // SAFETY: as in set_owner_nofollow.
        checked(unsafe { fchownat(dir, name.as_ptr(), uid, gid, Self::flags(follow)) })
    }

    #[cfg(target_os = "macos")]
    pub(crate) fn set_mode(&self, mode: u32, follow: bool) -> io::Result<()> {
        let (dir, name) = self.parts()?;
        // SAFETY: fchmodat(2) only reads the terminated name, which outlives the call.
        checked(unsafe { fchmodat(dir, name.as_ptr(), mode as abi::Mode, Self::flags(follow)) })
    }

    #[cfg(target_os = "macos")]
    fn flags(follow: bool) -> i32 {
        if follow {
            0
        } else {
            abi::AT_SYMLINK_NOFOLLOW
        }
    }

    /// Give the entry, which may be a link, the user and the group that `choose` has
    /// for what it finds. `u32::MAX` leaves one as it is. What is looked at is what
    /// changes only for a regular file, because the other kinds cannot be opened
    /// without an effect.
    #[cfg(target_os = "macos")]
    pub fn give(&self, choose: impl FnOnce(u32, u32) -> (u32, u32)) -> io::Result<()> {
        use std::os::unix::fs::MetadataExt;
        const KEEP: (u32, u32) = (u32::MAX, u32::MAX);
        let status = self.status()?;
        if !status.is_file() {
            return match choose(status.st_uid, status.st_gid) {
                KEEP => Ok(()),
                (uid, gid) => self.set_owner_nofollow(uid, gid),
            };
        }
        let file = self.open_read_nofollow()?;
        let m = file.metadata()?;
        match choose(m.uid(), m.gid()) {
            KEEP => Ok(()),
            (uid, gid) => std::os::unix::fs::fchown(&file, Some(uid), Some(gid)),
        }
    }

    /// Set both times, as seconds and nanoseconds since the epoch. A link gets them itself.
    pub fn set_times(&self, accessed: (i64, i64), modified: (i64, i64)) -> io::Result<()> {
        let (dir, name) = self.parts()?;
        super::set_times(dir, &name, super::times([accessed, modified]), true)
    }

    pub fn create_directory(&self, mode: u32) -> io::Result<()> {
        let (dir, name) = self.parts()?;
        // SAFETY: mkdirat(2) only reads the terminated name, which outlives the call.
        checked(unsafe { mkdirat(dir, name.as_ptr(), mode as abi::Mode) })
    }

    /// Create a special node. Permissions are subject to the umask.
    pub fn make_node(&self, mode: u32, device: u64) -> io::Result<()> {
        let (dir, name) = self.parts()?;
        #[cfg(any(target_os = "macos", target_os = "freebsd"))]
        if mode & abi::S_IFMT == abi::S_IFIFO {
            // macOS reserves mknodat(2) for root, even for a FIFO. FreeBSD's refuses the device
            // number that stat(2) gives for one there.
            // SAFETY: mkfifoat(2) only reads the terminated name, which outlives the call.
            return checked(unsafe { mkfifoat(dir, name.as_ptr(), (mode & 0o7777) as abi::Mode) });
        }
        #[cfg(target_os = "macos")]
        let device = super::native_device(device)?;
        // SAFETY: mknodat(2) only reads the terminated name, which outlives the call.
        checked(unsafe { mknodat(dir, name.as_ptr(), mode as abi::Mode, device) })
    }

    /// Create a symbolic link that stores `target` verbatim.
    pub fn symlink(&self, target: &OsStr) -> io::Result<()> {
        let (dir, name) = self.parts()?;
        let target = CString::new(target.as_bytes())?;
        // SAFETY: symlinkat(2) only reads the two terminated strings, which outlive the call.
        checked(unsafe { symlinkat(target.as_ptr(), dir, name.as_ptr()) })
    }

    /// The target of a symbolic link, cut off after `limit` bytes.
    pub fn read_link(&self, limit: usize) -> io::Result<Vec<u8>> {
        let (dir, name) = self.parts()?;
        let mut target = vec![0; limit];
        // SAFETY: readlinkat(2) reads the terminated name and writes at most target.len()
        // bytes to that private buffer.
        let len = unsafe { readlinkat(dir, name.as_ptr(), target.as_mut_ptr(), target.len()) };
        target.truncate(usize::try_from(len).map_err(|_| io::Error::last_os_error())?);
        Ok(target)
    }

    /// Give this entry, not the target of a link, a second name.
    pub fn link_to(&self, new: &Entry<'_>) -> io::Result<()> {
        let ((from, old), (to, name)) = (self.parts()?, new.parts()?);
        // SAFETY: linkat(2) only reads the two terminated names, which outlive the call.
        checked(unsafe { linkat(from, old.as_ptr(), to, name.as_ptr(), 0) })
    }

    /// The name that the directory itself has for this entry, which can be written in other ways
    /// on a disk that takes Case and case for one name. Each hard link has its own.
    #[cfg(target_os = "macos")]
    pub fn stored_name(&self) -> io::Result<std::ffi::OsString> {
        use std::os::unix::ffi::OsStringExt;
        // getattrlist(2). A probe printed these numbers, the size of the list, and the places of
        // the offset and the length. stored_names exercises the call.
        #[repr(C)]
        struct AttributeList {
            count: u16,
            reserved: u16,
            common: u32,
            volume: u32,
            directory: u32,
            file: u32,
            fork: u32,
        }
        const NAME: u32 = 1;
        const NO_FOLLOW: u32 = 1;
        extern "C" {
            fn getattrlistat(
                dir: i32,
                path: *const c_char,
                list: *mut AttributeList,
                out: *mut u8,
                size: usize,
                options: std::ffi::c_ulong,
            ) -> i32;
        }
        let mut list = AttributeList {
            count: 5,
            reserved: 0,
            common: NAME,
            volume: 0,
            directory: 0,
            file: 0,
            fork: 0,
        };
        let (dir, name) = self.parts()?;
        // The size of all, the offset of the name from here, its length, and the name.
        let mut out = [0; 2048];
        // SAFETY: getattrlistat(2) reads the terminated name and the list, and writes at most
        // out.len() bytes to that private buffer.
        checked(unsafe {
            let size = out.len();
            getattrlistat(dir, name.as_ptr(), &mut list, out.as_mut_ptr(), size, NO_FOLLOW.into())
        })?;
        let word = |at: usize| u32::from_ne_bytes([out[at], out[at + 1], out[at + 2], out[at + 3]]);
        let (start, len) = (4 + word(4) as usize, word(8) as usize);
        let stored = out.get(start..start + len).and_then(|name| name.split_last());
        // The length counts the zero at the end.
        match stored {
            Some((0, name)) if !name.is_empty() => Ok(OsString::from_vec(name.to_vec())),
            _ => Err(io::ErrorKind::Unsupported.into()),
        }
    }

    pub fn rename(&self, new: &Entry<'_>) -> io::Result<()> {
        let ((from, old), (to, name)) = (self.parts()?, new.parts()?);
        // SAFETY: renameat(2) only reads the two terminated names, which outlive the call.
        checked(unsafe { renameat(from, old.as_ptr(), to, name.as_ptr()) })
    }

    /// Rename, and leave what is at `new` alone, which is an error then. A system without
    /// such a rename says that it is not supported.
    pub fn rename_new(&self, new: &Entry<'_>) -> io::Result<()> {
        let ((from, old), (to, name)) = (self.parts()?, new.parts()?);
        #[cfg(target_os = "linux")]
        return crate::storage::rename_as((from, &old), (to, &name), crate::storage::NOREPLACE);
        #[cfg(target_os = "macos")]
        {
            extern "C" {
                fn renameatx_np(
                    from: i32,
                    old: *const c_char,
                    to: i32,
                    new: *const c_char,
                    flags: u32,
                ) -> i32;
            }
            const RENAME_EXCL: u32 = 4;
            // SAFETY: renameatx_np(2) only reads the two terminated names, which outlive the
            // call.
            checked(unsafe {
                renameatx_np(from, old.as_ptr(), to, name.as_ptr(), RENAME_EXCL)
            })
        }
        #[cfg(target_os = "freebsd")]
        {
            let _ = (from, old, to, name);
            Err(io::ErrorKind::Unsupported.into())
        }
    }

    /// Move a finished file to its final name, replacing one only on request.
    /// POSIX linkat(2) creates a name without following the source or
    /// replacing the leaf, so no host needs a nonportable rename flag.
    pub fn publish(&self, new: &Entry<'_>, replace: bool) -> io::Result<()> {
        if replace {
            return self.rename(new);
        }
        self.link_to(new)?;
        self.remove(false)
    }

    /// Open a directory the caller extracts into.
    pub fn open_component(&self, follow: bool) -> io::Result<File> {
        self.open_dir(if follow { 0 } else { abi::O_NOFOLLOW })
    }

    pub fn open_directory(&self) -> io::Result<File> {
        self.open_dir(abi::O_NOFOLLOW)
    }

    /// Linux O_PATH, and O_SEARCH on macOS and FreeBSD, allow lookup without
    /// directory read permission.
    pub fn pin_directory(&self) -> io::Result<File> {
        self.open_dir(PIN)
    }

    pub fn pin_directory_nofollow(&self) -> io::Result<File> {
        self.open_dir(PIN | abi::O_NOFOLLOW)
    }

    fn open_dir(&self, mode: u32) -> io::Result<File> {
        self.open(abi::O_DIRECTORY | mode, 0)
    }

    pub fn is_writable(&self) -> bool {
        self.allows(abi::W_OK)
    }

    /// Whether access(2) allows MODE for what a final link leads to.
    pub fn allows(&self, mode: u32) -> bool {
        self.parts().is_ok_and(|(dir, name)| {
            // SAFETY: faccessat(2) only reads the terminated name, which outlives the call.
            unsafe { faccessat(dir, name.as_ptr(), mode as i32, 0) == 0 }
        })
    }

    pub fn remove(&self, directory: bool) -> io::Result<()> {
        let (dir, name) = self.parts()?;
        let flags = if directory { abi::AT_REMOVEDIR } else { 0 };
        // SAFETY: unlinkat(2) only reads the terminated name, which outlives the call.
        checked(unsafe { unlinkat(dir, name.as_ptr(), flags) })
    }
}

#[cfg(target_os = "linux")]
const PIN: u32 = abi::O_PATH;
#[cfg(not(target_os = "linux"))]
const PIN: u32 = abi::O_SEARCH;

struct Stream(*mut c_void);
impl Drop for Stream {
    fn drop(&mut self) {
        // SAFETY: a Stream holds a stream from a successful fdopendir(3) and closes it once.
        unsafe { closedir(self.0) };
    }
}

/// Consume the remaining names at the shared file offset, excluding . and ..
pub fn directory_names(dir: &File) -> io::Result<Vec<OsString>> {
    let mut names = Vec::new();
    visit_directory(dir.try_clone()?, |name| {
        names.push(name.to_owned());
        Ok(true)
    })?;
    Ok(names)
}

/// Consume a directory stream, stopping when the visitor returns false.
/// Use an independent open if the caller needs another pass after stopping.
pub fn visit_directory(
    copy: File,
    mut visit: impl FnMut(&OsStr) -> io::Result<bool>,
) -> io::Result<()> {
    Directory::new(copy)?.visit(|name, _, _| Ok(name == "." || name == ".." || visit(name)?))
}

/// A directory that stays open after its names are read.
pub struct Directory(Stream);

impl Directory {
    pub fn new(dir: File) -> io::Result<Self> {
        // SAFETY: fdopendir(3) takes the number of a live descriptor. On failure dir still
        // owns it, and on success it is released below.
        let raw = unsafe { fdopendir(dir.as_raw_fd()) };
        if raw.is_null() {
            return Err(io::Error::last_os_error());
        }
        let _ = dir.into_raw_fd();
        Ok(Self(Stream(raw)))
    }

    /// Consume the names, stopping when the visitor returns false. It gets .
    /// and .. where the directory has them, the kind of each file, which is the
    /// bits of its mode that say it, or 0 where the file system does not, and
    /// the number of the file.
    pub fn visit(
        &mut self,
        mut visit: impl FnMut(&OsStr, u32, u64) -> io::Result<bool>,
    ) -> io::Result<()> {
        let Stream(stream) = self.0;
        loop {
            // Clear errno so an enumeration error cannot look like end of stream.
            crate::errno::clear();
            // SAFETY: self holds a live directory stream that only this loop uses.
            let record = unsafe { readdir(stream) };
            if record.is_null() {
                let error = io::Error::last_os_error();
                return if error.raw_os_error() == Some(0) {
                    Ok(())
                } else {
                    Err(error)
                };
            }
            // SAFETY: a non-null record holds a terminated d_name at NAME_OFFSET, valid
            // until the next readdir(3), which the borrow ends before.
            let name = unsafe { CStr::from_ptr(record.add(abi::NAME_OFFSET)) }.to_bytes();
            // SAFETY: the same record has the byte d_type at KIND_OFFSET, before
            // the name.
            let kind = unsafe { *record.add(abi::KIND_OFFSET).cast::<u8>() };
            let kind = u32::from(kind) << 12;
            // SAFETY: the same record starts with the 64 bits of d_ino on each of
            // these systems. The read asks for no alignment.
            let inode = unsafe { record.cast::<u64>().read_unaligned() };
            if !visit(OsStr::from_bytes(name), kind, inode)? {
                return Ok(());
            }
        }
    }
}
