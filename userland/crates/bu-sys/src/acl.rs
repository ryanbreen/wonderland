//! POSIX ACLs (acl(5)) as Linux and Breenix keep them: the extended attributes
//! `system.posix_acl_access` and `system.posix_acl_default`, whose value is the
//! published layout (version 2, then one `{u16 tag, u16 perm, u32 id}` record
//! per entry). bu-acl encodes and decodes the value; this module moves it, by
//! name or, with `get_open`, `set_open`, and `remove_open`, through an open
//! file, which a link put in the place of one of its names cannot redirect.
//! `Held` is one file held for reading and changing its owner, mode, and ACLs,
//! and for changing its times and extended attributes.
//!
//! A file with no ACL answers ENODATA, which `get` reports as `None` and
//! `remove` as success. Hosts without the attributes (macOS and FreeBSD keep
//! other ACL models) answer ENOTSUP for every call, as Linux does on a
//! filesystem without ACLs.
use crate::accounts::Table;
use std::{fs::File, io, path::Path};

pub const ACCESS: &[u8] = b"system.posix_acl_access";
pub const DEFAULT: &[u8] = b"system.posix_acl_default";

#[cfg(any(target_os = "linux", target_os = "breenix"))]
const ENODATA: i32 = 61;
// intro(2): 45 is ENOTSUP on macOS, whose EOPNOTSUPP is 102, and both on
// FreeBSD. Its text is "Operation not supported".
#[cfg(not(any(target_os = "linux", target_os = "breenix")))]
const ENOTSUP: i32 = 45;

#[cfg(any(target_os = "linux", target_os = "breenix"))]
fn name(default: bool) -> &'static [u8] {
    if default {
        DEFAULT
    } else {
        ACCESS
    }
}

#[cfg(any(target_os = "linux", target_os = "breenix"))]
use crate::xattr::{get as file_get, path as attr, remove as file_remove, set as file_set};

/// The stored value of the access or default ACL, or `None` when the file
/// has none.
#[cfg(any(target_os = "linux", target_os = "breenix"))]
pub fn get(path: &Path, default: bool, follow: bool) -> io::Result<Option<Vec<u8>>> {
    value(|buf| attr::get(path, !follow, name(default), buf))
}

/// Whether a file has an access or default ACL, which is not read. macOS has one list
/// of its own kind for each file, which counts as the access ACL. FreeBSD has others.
pub fn is_present(path: &Path, default: bool) -> bool {
    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    return attr::get(path, false, name(default), &mut []).is_ok();
    #[cfg(target_os = "macos")]
    return !default && matches!(extended::List::of_path(path), Ok(Some(list)) if list.has_entry());
    #[cfg(not(any(target_os = "linux", target_os = "breenix", target_os = "macos")))]
    {
        let _ = (path, default);
        false
    }
}

/// `get` through an open file, which a link put in the place of one of its
/// names cannot redirect.
#[cfg(any(target_os = "linux", target_os = "breenix"))]
pub fn get_open(file: &File, default: bool) -> io::Result<Option<Vec<u8>>> {
    value(|buf| file_get(file, name(default), buf))
}

#[cfg(any(target_os = "linux", target_os = "breenix"))]
fn value(mut get: impl FnMut(&mut [u8]) -> io::Result<usize>) -> io::Result<Option<Vec<u8>>> {
    // Most files have none, so ask for its length first, without a buffer. The list can
    // be longer (ERANGE) or gone by the second call.
    const ERANGE: i32 = 34;
    let absent = |e: &io::Error| e.raw_os_error() == Some(ENODATA);
    loop {
        let read = get(&mut []).and_then(|len| {
            let mut buf = vec![0; len];
            let len = get(&mut buf)?;
            buf.truncate(len);
            Ok(buf)
        });
        match read {
            Err(e) if absent(&e) => return Ok(None),
            Err(e) if e.raw_os_error() == Some(ERANGE) => continue,
            read => return read.map(Some),
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "breenix"))]
pub fn set(path: &Path, default: bool, follow: bool, value: &[u8]) -> io::Result<()> {
    attr::set(path, !follow, name(default), value)
}

#[cfg(any(target_os = "linux", target_os = "breenix"))]
pub fn remove(path: &Path, default: bool, follow: bool) -> io::Result<()> {
    absent_is_removed(attr::remove(path, !follow, name(default)))
}

#[cfg(any(target_os = "linux", target_os = "breenix"))]
pub fn set_open(file: &File, default: bool, value: &[u8]) -> io::Result<()> {
    file_set(file, name(default), value)
}

#[cfg(any(target_os = "linux", target_os = "breenix"))]
pub fn remove_open(file: &File, default: bool) -> io::Result<()> {
    absent_is_removed(file_remove(file, name(default)))
}

/// Give a new file that takes the place of another the access ACL of that one, which was read
/// before, or take away the one that it got from its folder.
pub fn take_over(list: io::Result<Option<Vec<u8>>>, new: &File) -> io::Result<()> {
    match list {
        Ok(Some(list)) => set_open(new, false, &list),
        Ok(None) => remove_open(new, false),
        // The hosts without such lists, and a file system that keeps none.
        Err(_) if cfg!(not(any(target_os = "linux", target_os = "breenix"))) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::Unsupported => Ok(()),
        Err(e) => Err(e),
    }
}

#[cfg(any(target_os = "linux", target_os = "breenix"))]
fn absent_is_removed(result: io::Result<()>) -> io::Result<()> {
    match result {
        Err(e) if e.raw_os_error() == Some(ENODATA) => Ok(()),
        other => other,
    }
}

#[cfg(not(any(target_os = "linux", target_os = "breenix")))]
pub fn get_open(_: &File, _: bool) -> io::Result<Option<Vec<u8>>> {
    Err(io::Error::from_raw_os_error(ENOTSUP))
}

#[cfg(not(any(target_os = "linux", target_os = "breenix")))]
pub fn set_open(_: &File, _: bool, _: &[u8]) -> io::Result<()> {
    Err(io::Error::from_raw_os_error(ENOTSUP))
}

#[cfg(not(any(target_os = "linux", target_os = "breenix")))]
pub fn remove_open(_: &File, _: bool) -> io::Result<()> {
    Err(io::Error::from_raw_os_error(ENOTSUP))
}

#[cfg(not(any(target_os = "linux", target_os = "breenix")))]
pub fn get(path: &Path, _: bool, follow: bool) -> io::Result<Option<Vec<u8>>> {
    unsupported(path, follow).map(|()| None)
}

#[cfg(not(any(target_os = "linux", target_os = "breenix")))]
pub fn set(path: &Path, _: bool, follow: bool, _: &[u8]) -> io::Result<()> {
    unsupported(path, follow)
}

#[cfg(not(any(target_os = "linux", target_os = "breenix")))]
pub fn remove(path: &Path, _: bool, follow: bool) -> io::Result<()> {
    unsupported(path, follow)
}

/// A missing file reports its own error first, as the attribute calls do.
#[cfg(not(any(target_os = "linux", target_os = "breenix")))]
fn unsupported(path: &Path, follow: bool) -> io::Result<()> {
    if follow {
        std::fs::metadata(path)?;
    } else {
        std::fs::symlink_metadata(path)?;
    }
    Err(io::Error::from_raw_os_error(ENOTSUP))
}

/// macOS keeps one list for each file, of its own kind (acl(3)). Std has no
/// access lists.
#[cfg(target_os = "macos")]
mod extended {
    use super::{File, Path, ENOTSUP};
    use std::{
        ffi::{c_char, c_void, CString},
        io,
        os::{fd::AsRawFd, unix::ffi::OsStrExt},
    };
    extern "C" {
        fn acl_get_file(path: *const c_char, kind: i32) -> *mut c_void;
        fn acl_get_fd_np(fd: i32, kind: i32) -> *mut c_void;
        fn acl_set_fd_np(fd: i32, acl: *mut c_void, kind: i32) -> i32;
        fn acl_init(count: i32) -> *mut c_void;
        fn acl_free(acl: *mut c_void) -> i32;
        fn acl_size(acl: *mut c_void) -> isize;
        fn acl_copy_ext_native(buf: *mut u8, acl: *mut c_void, size: isize) -> isize;
        fn acl_get_entry(acl: *mut c_void, index: i32, entry: *mut *mut c_void) -> i32;
        fn acl_get_tag_type(entry: *mut c_void, tag: *mut i32) -> i32;
        fn acl_delete_entry(acl: *mut c_void, entry: *mut c_void) -> i32;
    }
    /// ACL_TYPE_EXTENDED and ACL_EXTENDED_ALLOW in <sys/acl.h>.
    const EXTENDED: i32 = 0x100;
    const ALLOW: i32 = 1;

    /// A list that is not null.
    pub struct List(*mut c_void);
    impl Drop for List {
        fn drop(&mut self) {
            // SAFETY: a List owns what one of the calls below allocated.
            unsafe { acl_free(self.0) };
        }
    }

    /// The list that a call found. A file without one answers ENOENT.
    fn found(acl: *mut c_void) -> io::Result<Option<List>> {
        if !acl.is_null() {
            return Ok(Some(List(acl)));
        }
        let e = io::Error::last_os_error();
        match e.kind() == io::ErrorKind::NotFound || e.raw_os_error() == Some(ENOTSUP) {
            true => Ok(None),
            false => Err(e),
        }
    }

    impl List {
        pub fn of_path(path: &Path) -> io::Result<Option<List>> {
            let path = CString::new(path.as_os_str().as_bytes())?;
            // SAFETY: the call reads one terminated name, and returns null or a
            // list for acl_free.
            found(unsafe { acl_get_file(path.as_ptr(), EXTENDED) })
        }

        pub fn of(file: &File) -> io::Result<Option<List>> {
            // SAFETY: the descriptor is open, and the call returns null or a
            // list for acl_free.
            found(unsafe { acl_get_fd_np(file.as_raw_fd(), EXTENDED) })
        }

        /// A list with no entries, which takes the list of a file away.
        pub fn empty() -> io::Result<List> {
            // SAFETY: the call returns null or a list for acl_free.
            let acl = unsafe { acl_init(0) };
            match acl.is_null() {
                true => Err(io::Error::last_os_error()),
                false => Ok(List(acl)),
            }
        }

        pub fn give(&self, file: &File) -> io::Result<()> {
            // SAFETY: the descriptor is open, and the call only reads the list.
            crate::os::posix::checked(unsafe { acl_set_fd_np(file.as_raw_fd(), self.0, EXTENDED) })
        }

        /// The external form, which is the same for two lists that are.
        pub fn bytes(&self) -> io::Result<Vec<u8>> {
            let error = |_| io::Error::last_os_error();
            // SAFETY: the list is alive.
            let size = unsafe { acl_size(self.0) };
            let mut bytes = vec![0; usize::try_from(size).map_err(error)?];
            // SAFETY: the call writes at most size bytes, which bytes has.
            let written = unsafe { acl_copy_ext_native(bytes.as_mut_ptr(), self.0, size) };
            bytes.truncate(usize::try_from(written).map_err(error)?);
            Ok(bytes)
        }

        pub fn has_entry(&self) -> bool {
            let mut entry = std::ptr::null_mut();
            // SAFETY: the list is alive. The call writes one pointer, and fails without an entry.
            unsafe { acl_get_entry(self.0, 0, &mut entry) == 0 }
        }

        /// Take out each entry that allows something.
        pub fn deny_only(&mut self) -> io::Result<()> {
            let mut index = 0;
            loop {
                let (mut entry, mut tag) = (std::ptr::null_mut(), 0);
                // SAFETY: the list is alive and nothing else uses it. The call
                // writes one pointer, and fails after the last entry.
                if unsafe { acl_get_entry(self.0, index, &mut entry) } != 0 {
                    return Ok(());
                }
                // SAFETY: the entry is one of the list, and the call writes one
                // integer, the size of the C enumeration.
                crate::os::posix::checked(unsafe { acl_get_tag_type(entry, &mut tag) })?;
                if tag == ALLOW {
                    // SAFETY: as above. The entry is not used after this.
                    crate::os::posix::checked(unsafe { acl_delete_entry(self.0, entry) })?;
                } else {
                    index += 1;
                }
            }
        }
    }
}

/// One file, looked up once: every call reaches the file found then,
/// whatever its name comes to mean, and whether or not the name can still
/// be looked up.
///
/// On Linux the handle is an O_PATH one, which needs no permission on the
/// file and opens no device. Such a handle takes no changes itself, but its
/// name in /proc/self/fd leads to the file it holds (open(2), O_PATH; proc(5)).
/// Without /proc, and on the other hosts, the file is opened for reading. The
/// root directory's handle shows which it is before the file is looked up,
/// since a second lookup of the name could find another file.
pub struct Held {
    file: File,
    /// The handle's name in /proc/self/fd, where the calls go through it.
    name: Option<std::path::PathBuf>,
}

/// A file that is already open, whatever it is open for.
impl From<File> for Held {
    fn from(file: File) -> Held {
        Held { file, name: None }
    }
}

impl Held {
    /// `directory` accepts only a directory; a final link is an error unless
    /// it is followed.
    pub fn open(entry: &crate::Entry<'_>, follow: bool, directory: bool) -> io::Result<Held> {
        #[cfg(target_os = "linux")]
        return Held::open_named(entry, follow, directory, |file| {
            format!("/proc/self/fd/{}", std::os::fd::AsRawFd::as_raw_fd(file)).into()
        });
        #[cfg(not(target_os = "linux"))]
        Ok(Held { file: entry.open_read(follow, directory)?, name: None })
    }

    #[cfg(target_os = "linux")]
    fn open_named(
        entry: &crate::Entry<'_>,
        follow: bool,
        directory: bool,
        name: impl Fn(&File) -> std::path::PathBuf,
    ) -> io::Result<Held> {
        use std::os::unix::fs::MetadataExt;
        let leads_to = |name: &Path, file: &File| {
            let id = |m: &std::fs::Metadata| (m.dev(), m.ino());
            matches!((std::fs::metadata(name), file.metadata()), (Ok(a), Ok(b)) if id(&a) == id(&b))
        };
        let root = crate::Entry { parent: None, name: Path::new("/") }.pin(true, true);
        if !root.is_ok_and(|root| leads_to(&name(&root), &root)) {
            return Ok(Held { file: entry.open_read(follow, directory)?, name: None });
        }
        let file = entry.pin(follow, directory)?;
        if file.metadata()?.is_symlink() {
            return Err(io::Error::from_raw_os_error(crate::errno::ELOOP));
        }
        let name = name(&file);
        if !leads_to(&name, &file) {
            return Err(io::Error::other("Cannot use the open file through /proc/self/fd"));
        }
        Ok(Held { file, name: Some(name) })
    }

    pub fn metadata(&self) -> io::Result<std::fs::Metadata> {
        self.file.metadata()
    }

    /// The open file, which reads and writes only if it was open for that when
    /// it became a `Held`.
    pub fn file(&self) -> &File {
        &self.file
    }

    pub fn get(&self, default: bool) -> io::Result<Option<Vec<u8>>> {
        match &self.name {
            Some(name) => get(name, default, true),
            None => get_open(&self.file, default),
        }
    }

    pub fn set(&self, default: bool, value: &[u8]) -> io::Result<()> {
        match &self.name {
            Some(name) => set(name, default, true, value),
            None => set_open(&self.file, default, value),
        }
    }

    pub fn remove(&self, default: bool) -> io::Result<()> {
        match &self.name {
            Some(name) => remove(name, default, true),
            None => remove_open(&self.file, default),
        }
    }

    pub fn chown(&self, uid: Option<u32>, gid: Option<u32>) -> io::Result<()> {
        match &self.name {
            Some(name) => std::os::unix::fs::chown(name, uid, gid),
            None => std::os::unix::fs::fchown(&self.file, uid, gid),
        }
    }

    pub fn set_mode(&self, mode: u32) -> io::Result<()> {
        let mode = std::os::unix::fs::PermissionsExt::from_mode(mode);
        match &self.name {
            Some(name) => std::fs::set_permissions(name, mode),
            None => self.file.set_permissions(mode),
        }
    }

    /// Set both times, as seconds and nanoseconds since the epoch.
    pub fn set_times(&self, accessed: (i64, i64), modified: (i64, i64)) -> io::Result<()> {
        match &self.name {
            Some(name) => crate::set_file_times(name, accessed, modified, false),
            None => {
                let fd = std::os::fd::AsRawFd::as_raw_fd(&self.file);
                crate::datetime::set_fd_times(fd, accessed, modified)
            }
        }
    }

    /// The same for a FIFO or a device at `entry`. Breenix's kernel refuses those with EBADF
    /// until December 25, 2026. Then the name changes, if it still leads to the file.
    pub fn set_node_times(
        &self,
        entry: &crate::Entry<'_>,
        accessed: (i64, i64),
        modified: (i64, i64),
    ) -> io::Result<()> {
        let result = self.set_times(accessed, modified);
        #[cfg(target_os = "breenix")]
        if matches!(&result, Err(e) if e.raw_os_error() == Some(crate::errno::EBADF)) {
            use std::os::unix::fs::MetadataExt;
            let (held, now) = (self.metadata()?, entry.pin_nofollow()?.metadata()?);
            if (held.dev(), held.ino()) == (now.dev(), now.ino()) {
                return crate::set_entry_times(entry, accessed, modified);
            }
        }
        #[cfg(not(target_os = "breenix"))]
        let _ = entry;
        result
    }

    /// Create or replace one extended attribute.
    pub fn set_attribute(&self, name: &[u8], value: &[u8]) -> io::Result<()> {
        match &self.name {
            Some(path) => crate::xattr::path::set(path, false, name, value),
            None => crate::xattr::set(&self.file, name, value),
        }
    }
}

/// The lists of macOS.
#[cfg(target_os = "macos")]
impl Held {
    /// Give the file the list of `from`. It loses its own when `from` has none,
    /// or is None.
    pub fn copy_extended(&self, from: Option<&Path>) -> io::Result<()> {
        use extended::List;
        match from.map(List::of_path).transpose()?.flatten() {
            Some(list) => list.give(&self.file),
            None if List::of(&self.file)?.is_some() => List::empty()?.give(&self.file),
            None => Ok(()),
        }
    }

    /// Whether the file has the same list as `other`, or neither has one.
    pub fn same_extended(&self, other: &Path) -> io::Result<bool> {
        use extended::List;
        let bytes = |list: Option<List>| list.map(|list| list.bytes()).transpose();
        Ok(bytes(List::of(&self.file)?)? == bytes(List::of_path(other)?)?)
    }

    /// Leave only the entries that deny something in the file's list, so that
    /// it lets nobody in, and what is made in it still inherits a refusal.
    pub fn deny_extended(&self) -> io::Result<()> {
        let Some(mut list) = extended::List::of(&self.file)? else {
            return Ok(());
        };
        list.deny_only()?;
        list.give(&self.file)
    }
}

/// The user ID of an account name, for an ACL entry's qualifier.
pub fn user_id(name: &[u8]) -> Option<u32> {
    Table::Users.id_of(name)
}

/// The group ID of a group name, for an ACL entry's qualifier.
pub fn group_id(name: &[u8]) -> Option<u32> {
    Table::Groups.id_of(name)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::MetadataExt, path::PathBuf};

    #[test]
    fn a_held_file_is_looked_up_once() {
        let dir = std::env::temp_dir().join(format!("bu-sys-held-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let report = dir.join("report");
        let entry = crate::Entry { parent: None, name: &report };
        // Whether handles can be used by name at all, and whether the
        // file's own handle can.
        for (names, own) in [(false, false), (true, false), (true, true)] {
            for follow in [false, true] {
                let what = format!("names {names}, own {own}, follow {follow}");
                fs::write(&report, "first").unwrap();
                let first = fs::metadata(&report).unwrap().ino();
                // Another file takes the name as soon as the first is open.
                let name = |file: &File| -> PathBuf {
                    if file.metadata().unwrap().ino() != first {
                        return if names { "/".into() } else { dir.join("missing") };
                    }
                    fs::rename(&report, dir.join("kept")).unwrap();
                    fs::write(&report, "second").unwrap();
                    dir.join(if own { "kept" } else { "missing" })
                };
                match Held::open_named(&entry, follow, false, name) {
                    Ok(held) => {
                        assert_eq!(held.metadata().unwrap().ino(), first, "{what}");
                        assert_eq!((held.name.is_some(), names), (own, own), "{what}");
                    }
                    Err(e) => assert!(names && !own, "{what}: {e}"),
                }
            }
            // A link is not followed unless asked, and not held itself.
            let link = dir.join("link");
            std::os::unix::fs::symlink(&report, &link).unwrap();
            let entry = crate::Entry { parent: None, name: &link };
            let error = Held::open_named(&entry, false, false, |_| if names { "/".into() } else { dir.join("missing") }).err();
            assert_eq!(error.and_then(|e| e.raw_os_error()), Some(crate::errno::ELOOP), "names {names}");
            fs::remove_file(&link).unwrap();
        }
        fs::remove_dir_all(&dir).unwrap();
    }
}
