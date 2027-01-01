//! Directory entries addressed by descriptor. A rename, or a link put in the
//! place of a path component, cannot redirect an operation on such an entry.
//! Std resolves whole paths, so it has no safe equivalent of these calls.
use libbreenix::fs::{
    Stat, AT_SYMLINK_NOFOLLOW, O_APPEND, O_CREAT, O_DIRECTORY, O_EXCL, O_NOATIME, O_NOFOLLOW, O_NONBLOCK, O_PATH,
    O_WRONLY, W_OK,
};
use crate::children::visit_names;
use libbreenix::syscall::{nr, raw};
use std::{
    ffi::{CStr, CString, OsStr, OsString},
    fs::File,
    io,
    os::{
        fd::{AsRawFd, FromRawFd},
        unix::ffi::OsStrExt,
    },
    path::Path,
};

const AT_FDCWD: i32 = -100;
const AT_REMOVEDIR: u64 = 0x200;
const O_CLOEXEC: u32 = 0x80000;

/// A path relative to an open directory, or to the current one. No call
/// except `status_through`, `allows`, `is_writable`, `pin_directory`, `open_write`, `open_read(true, _)`,
/// `pin(true, _)`, and `open_component(true)` follows a final symbolic link.
#[derive(Clone, Copy)]
pub struct Entry<'a> {
    pub parent: Option<&'a File>,
    pub name: &'a Path,
}

impl Entry<'_> {
    /// The directory number, and a name that stays terminated while held.
    fn parts(&self) -> io::Result<(u64, CString)> {
        let parent = self.parent.map_or(AT_FDCWD, |dir| dir.as_raw_fd());
        let name = CString::new(self.name.as_os_str().as_bytes())?;
        Ok((parent as i64 as u64, name))
    }

    pub fn status(&self) -> io::Result<crate::Status> {
        let (dir, name) = self.parts()?;
        Self::look_up(dir, &name, AT_SYMLINK_NOFOLLOW)
    }

    /// The status of what a final link leads to.
    pub fn status_through(&self) -> io::Result<crate::Status> {
        let (dir, name) = self.parts()?;
        Self::look_up(dir, &name, 0)
    }

    /// The status of a path, without following a final link. This allocates
    /// nothing, so a signal handler can call it.
    pub(crate) fn status_of(path: &CStr) -> io::Result<crate::Status> {
        Self::look_up(AT_FDCWD as i64 as u64, path, AT_SYMLINK_NOFOLLOW)
    }

    /// The status of a name in an open folder, in the same way.
    pub(crate) fn status_in(folder: &File, name: &CStr) -> io::Result<crate::Status> {
        Self::look_up(folder.as_raw_fd() as u64, name, AT_SYMLINK_NOFOLLOW)
    }

    fn look_up(dir: u64, name: &CStr, flags: u32) -> io::Result<crate::Status> {
        let mut status = Stat::new();
        // SAFETY: the kernel reads the terminated name and writes one Stat to the exclusive
        // record. Both outlive the call.
        result(unsafe {
            raw::syscall4(
                nr::NEWFSTATAT,
                dir,
                name.as_ptr() as u64,
                &mut status as *mut Stat as u64,
                flags.into(),
            )
        })?;
        Ok(crate::os::status(status))
    }

    fn open(&self, flags: u32, mode: u32) -> io::Result<File> {
        let (dir, name) = self.parts()?;
        // SAFETY: the kernel only reads the terminated name, which outlives the call.
        let fd = result(unsafe {
            raw::syscall4(
                nr::OPENAT,
                dir,
                name.as_ptr() as u64,
                flags.into(),
                mode.into(),
            )
        })?;
        // SAFETY: the open succeeded, so fd is a new descriptor with no other owner.
        Ok(unsafe { File::from_raw_fd(fd as i32) })
    }

    /// Open a directory for reading its entries and addressing them.
    pub fn open_directory(&self) -> io::Result<File> {
        self.open_dir(O_NOFOLLOW)
    }

    /// Open a directory the caller extracts into. Children inherit it.
    pub fn open_component(&self, follow: bool) -> io::Result<File> {
        let link = if follow { 0 } else { O_NOFOLLOW };
        self.open(O_DIRECTORY | link, 0)
    }

    /// Resolve a supplied pathname normally, without requesting read access.
    pub fn pin_directory(&self) -> io::Result<File> {
        self.open_dir(O_PATH)
    }

    /// Pin a directory component without reading it or following a link.
    pub fn pin_directory_nofollow(&self) -> io::Result<File> {
        self.open_dir(O_PATH | O_NOFOLLOW)
    }

    /// Pin an entry of any type without reading it.
    pub fn pin(&self, follow: bool, directory: bool) -> io::Result<File> {
        let link = if follow { 0 } else { O_NOFOLLOW };
        let kind = if directory { O_DIRECTORY } else { 0 };
        self.open(O_PATH | O_CLOEXEC | link | kind, 0)
    }

    /// Pin an entry of any type without reading it or following a link.
    pub fn pin_nofollow(&self) -> io::Result<File> {
        self.open(O_PATH | O_NOFOLLOW, 0)
    }

    fn open_dir(&self, mode: u32) -> io::Result<File> {
        self.open(O_DIRECTORY | mode | O_CLOEXEC, 0)
    }

    /// Exclusive creation relative to the parent, including for dangling links.
    pub fn create_new(&self, mode: u32) -> io::Result<File> {
        self.open(O_WRONLY | O_CREAT | O_EXCL | O_NOFOLLOW, mode)
    }

    /// Open relative to the pinned parent without following links or waiting on a FIFO.
    pub fn open_read_nofollow(&self) -> io::Result<File> {
        self.open(O_NOFOLLOW | O_NONBLOCK, 0)
    }

    /// Open for reading without waiting on a FIFO, following a final link
    /// only on request, and accepting only a directory on request.
    pub fn open_read(&self, follow: bool, directory: bool) -> io::Result<File> {
        let link = if follow { 0 } else { O_NOFOLLOW };
        let kind = if directory { O_DIRECTORY } else { 0 };
        self.open(O_NONBLOCK | O_CLOEXEC | link | kind, 0)
    }

    /// `open_read` that leaves the time of the last access alone, for the owner and the superuser.
    pub fn open_read_unseen(&self, follow: bool, directory: bool) -> io::Result<File> {
        let link = if follow { 0 } else { O_NOFOLLOW };
        let kind = if directory { O_DIRECTORY } else { 0 };
        self.open(O_NOATIME | O_NONBLOCK | O_CLOEXEC | link | kind, 0)
    }

    /// Inspect the opened file before truncating. A substituted FIFO must not block.
    pub fn open_write_nofollow(&self) -> io::Result<File> {
        self.open(O_WRONLY | O_NOFOLLOW | O_NONBLOCK, 0)
    }

    /// Open a file to write at its end, and make it if it is not there.
    pub fn open_append_nofollow(&self, mode: u32) -> io::Result<File> {
        self.open(O_WRONLY | O_CREAT | O_APPEND | O_NOFOLLOW | O_CLOEXEC, mode)
    }

    /// Open a device or pipe for writing. This follows links, and waits for
    /// the reader of a FIFO.
    pub fn open_write(&self) -> io::Result<File> {
        self.open(O_WRONLY | O_CLOEXEC, 0)
    }

    pub fn is_writable(&self) -> bool {
        self.allows(W_OK)
    }

    /// Whether access(2) allows MODE for what a final link leads to.
    pub fn allows(&self, mode: u32) -> bool {
        self.parts().is_ok_and(|(dir, name)| {
            // SAFETY: the kernel only reads the terminated name, which outlives the call.
            result(unsafe {
                raw::syscall4(nr::FACCESSAT, dir, name.as_ptr() as u64, mode.into(), 0)
            })
            .is_ok()
        })
    }

    /// Remove an empty directory, or any other kind of entry.
    pub fn remove(&self, directory: bool) -> io::Result<()> {
        let (dir, name) = self.parts()?;
        let flags = if directory { AT_REMOVEDIR } else { 0 };
        // SAFETY: the kernel only reads the terminated name, which outlives the call.
        done(unsafe { raw::syscall3(nr::UNLINKAT, dir, name.as_ptr() as u64, flags) })
    }

    /// Set both times, as seconds and nanoseconds since the epoch. A link gets them itself.
    pub fn set_times(&self, accessed: (i64, i64), modified: (i64, i64)) -> io::Result<()> {
        crate::set_entry_times(self, accessed, modified)
    }

    pub fn create_directory(&self, mode: u32) -> io::Result<()> {
        let (dir, name) = self.parts()?;
        // SAFETY: the kernel only reads the terminated name, which outlives the call.
        done(unsafe { raw::syscall3(nr::MKDIRAT, dir, name.as_ptr() as u64, mode.into()) })
    }

    /// Create a special node. Permissions are subject to the umask.
    pub fn make_node(&self, mode: u32, device: u64) -> io::Result<()> {
        let (dir, name) = self.parts()?;
        // SAFETY: the kernel only reads the terminated name, which outlives the call.
        done(unsafe {
            raw::syscall4(
                nr::MKNODAT,
                dir,
                name.as_ptr() as u64,
                mode.into(),
                device,
            )
        })
    }

    /// Create a symbolic link that stores `target` verbatim.
    pub fn symlink(&self, target: &OsStr) -> io::Result<()> {
        let (dir, name) = self.parts()?;
        let target = CString::new(target.as_bytes())?;
        // SAFETY: the kernel only reads the two terminated strings, which outlive the call.
        done(unsafe {
            raw::syscall3(
                nr::SYMLINKAT,
                target.as_ptr() as u64,
                dir,
                name.as_ptr() as u64,
            )
        })
    }

    /// The target of a symbolic link, cut off after `limit` bytes.
    pub fn read_link(&self, limit: usize) -> io::Result<Vec<u8>> {
        let (dir, name) = self.parts()?;
        let mut target = vec![0; limit];
        // SAFETY: the kernel reads the terminated name and writes at most target.len() bytes
        // to that private buffer. Both outlive the call.
        let len = result(unsafe {
            raw::syscall4(
                nr::READLINKAT,
                dir,
                name.as_ptr() as u64,
                target.as_mut_ptr() as u64,
                target.len() as u64,
            )
        })?;
        target.truncate(len as usize);
        Ok(target)
    }

    /// Give this entry, not the target of a link, a second name.
    pub fn link_to(&self, new: &Entry<'_>) -> io::Result<()> {
        let ((from, old), (to, name)) = (self.parts()?, new.parts()?);
        // SAFETY: the kernel only reads the two terminated names, which outlive the call.
        done(unsafe {
            raw::syscall5(
                nr::LINKAT,
                from,
                old.as_ptr() as u64,
                to,
                name.as_ptr() as u64,
                0,
            )
        })
    }

    pub fn rename(&self, new: &Entry<'_>) -> io::Result<()> {
        let ((from, old), (to, name)) = (self.parts()?, new.parts()?);
        // SAFETY: the kernel only reads the two terminated names, which outlive the call.
        done(unsafe {
            raw::syscall4(
                nr::RENAMEAT,
                from,
                old.as_ptr() as u64,
                to,
                name.as_ptr() as u64,
            )
        })
    }

    /// Move a finished file to its final name, replacing one only on request.
    pub fn publish(&self, new: &Entry<'_>, replace: bool) -> io::Result<()> {
        const RENAME_NOREPLACE: u64 = 1;
        let ((from, old), (to, name)) = (self.parts()?, new.parts()?);
        // SAFETY: the kernel only reads the two terminated names, which outlive the call.
        done(unsafe {
            raw::syscall5(
                nr::RENAMEAT2,
                from,
                old.as_ptr() as u64,
                to,
                name.as_ptr() as u64,
                if replace { 0 } else { RENAME_NOREPLACE },
            )
        })
    }

    /// Rename, and leave what is at `new` alone, which is an error then.
    pub fn rename_new(&self, new: &Entry<'_>) -> io::Result<()> {
        self.publish(new, false)
    }

    pub fn set_owner_nofollow(&self, uid: u32, gid: u32) -> io::Result<()> {
        let (dir, name) = self.parts()?;
        // SAFETY: the kernel only reads the terminated name, which outlives the call.
        done(unsafe {
            raw::syscall5(
                nr::FCHOWNAT,
                dir,
                name.as_ptr() as u64,
                uid.into(),
                gid.into(),
                AT_SYMLINK_NOFOLLOW.into(),
            )
        })
    }
}

fn result(value: u64) -> io::Result<u64> {
    match value as i64 {
        error @ ..=-1 => Err(io::Error::from_raw_os_error(-error as i32)),
        _ => Ok(value),
    }
}
fn done(value: u64) -> io::Result<()> {
    result(value).map(|_| ())
}

/// The remaining names in an open directory, without dot and dot-dot.
pub fn directory_names(dir: &File) -> io::Result<Vec<OsString>> {
    let mut names = Vec::new();
    visit_names(dir, |name, _, _| {
        if name != "." && name != ".." {
            names.push(name.to_owned());
        }
        Ok(true)
    })?;
    Ok(names)
}

/// A directory that stays open after its names are read.
pub struct Directory(File);

impl Directory {
    pub fn new(dir: File) -> io::Result<Self> {
        Ok(Self(dir))
    }

    /// Consume the names, stopping when the visitor returns false. It gets .
    /// and .. where the directory has them, the kind of each file, which is the
    /// bits of its mode that say it, or 0 where the file system does not, and
    /// the number of the file.
    pub fn visit(
        &mut self,
        visit: impl FnMut(&OsStr, u32, u64) -> io::Result<bool>,
    ) -> io::Result<()> {
        visit_names(&self.0, visit)
    }
}
