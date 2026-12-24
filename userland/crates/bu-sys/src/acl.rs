//! POSIX ACLs (acl(5)) as Linux and Breenix keep them: the extended
//! attributes `system.posix_acl_access` and `system.posix_acl_default`, whose
//! value is the published layout (version 2, then one `{u16 tag, u16 perm,
//! u32 id}` record per entry; Breenix PR #4422 takes the same layout). bu-acl
//! encodes and decodes the value; this module moves it, by name or, with
//! `get_open`, `set_open`, and `remove_open`, through an open file, which a
//! link put in the place of one of its names cannot redirect. `Held` is one
//! file held for reading and changing its owner, mode, and ACLs.
//!
//! A file with no ACL answers ENODATA, which `get` reports as `None` and
//! `remove` as success. Hosts without the attributes (macOS and FreeBSD keep
//! other ACL models) answer EOPNOTSUPP for every call, as Linux does on a
//! filesystem without ACLs.
use std::{fs::File, io, path::Path};

pub const ACCESS: &[u8] = b"system.posix_acl_access";
pub const DEFAULT: &[u8] = b"system.posix_acl_default";

#[cfg(any(target_os = "linux", target_os = "breenix"))]
const ENODATA: i32 = 61;
// intro(2) on macOS and FreeBSD: 45 is ENOTSUP and EOPNOTSUPP respectively,
// "Operation not supported" on both.
#[cfg(not(any(target_os = "linux", target_os = "breenix")))]
const EOPNOTSUPP: i32 = 45;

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

/// `get` through an open file, which a link put in the place of one of its
/// names cannot redirect.
#[cfg(any(target_os = "linux", target_os = "breenix"))]
pub fn get_open(file: &File, default: bool) -> io::Result<Option<Vec<u8>>> {
    value(|buf| file_get(file, name(default), buf))
}

#[cfg(any(target_os = "linux", target_os = "breenix"))]
fn value(mut get: impl FnMut(&mut [u8]) -> io::Result<usize>) -> io::Result<Option<Vec<u8>>> {
    // One record per entry: 4 bytes of header and 8 per entry. Breenix keeps
    // at most 511 entries; grow once if a Linux filesystem keeps more.
    let mut buf = vec![0; 4 + 8 * 512];
    loop {
        match get(&mut buf) {
            Ok(len) => {
                buf.truncate(len);
                return Ok(Some(buf));
            }
            Err(e) if e.raw_os_error() == Some(ENODATA) => return Ok(None),
            Err(e) if e.raw_os_error() == Some(34) && buf.len() < 1 << 20 => buf.resize(buf.len() * 4, 0),
            Err(e) => return Err(e),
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

#[cfg(any(target_os = "linux", target_os = "breenix"))]
fn absent_is_removed(result: io::Result<()>) -> io::Result<()> {
    match result {
        Err(e) if e.raw_os_error() == Some(ENODATA) => Ok(()),
        other => other,
    }
}

#[cfg(not(any(target_os = "linux", target_os = "breenix")))]
pub fn get_open(_: &File, _: bool) -> io::Result<Option<Vec<u8>>> {
    Err(io::Error::from_raw_os_error(EOPNOTSUPP))
}

#[cfg(not(any(target_os = "linux", target_os = "breenix")))]
pub fn set_open(_: &File, _: bool, _: &[u8]) -> io::Result<()> {
    Err(io::Error::from_raw_os_error(EOPNOTSUPP))
}

#[cfg(not(any(target_os = "linux", target_os = "breenix")))]
pub fn remove_open(_: &File, _: bool) -> io::Result<()> {
    Err(io::Error::from_raw_os_error(EOPNOTSUPP))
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
    Err(io::Error::from_raw_os_error(EOPNOTSUPP))
}

/// Give `to` the access ACL of `from`, and the default ACL of a directory. A
/// file that has none, or that is where none can be, changes nothing.
#[cfg(any(target_os = "linux", target_os = "breenix"))]
pub fn copy(from: &Path, to: &Path, directory: bool) -> io::Result<()> {
    for default in [false, true] {
        if default && !directory {
            break;
        }
        let value = match get(from, default, true) {
            // EOPNOTSUPP and ENOSYS.
            Err(e) if matches!(e.raw_os_error(), Some(95 | 38)) => None,
            other => other?,
        };
        if let Some(value) = value {
            set(to, default, true, &value)?;
        }
    }
    Ok(())
}

/// macOS keeps one list for each file, of its own kind (acl(3)).
#[cfg(target_os = "macos")]
pub fn copy(from: &Path, to: &Path, _: bool) -> io::Result<()> {
    use std::{
        ffi::{c_char, c_void, CString},
        os::unix::ffi::OsStrExt,
    };
    extern "C" {
        fn acl_get_file(path: *const c_char, kind: i32) -> *mut c_void;
        fn acl_set_file(path: *const c_char, kind: i32, acl: *mut c_void) -> i32;
        fn acl_free(acl: *mut c_void) -> i32;
    }
    /// ACL_TYPE_EXTENDED in <sys/acl.h>.
    const EXTENDED: i32 = 0x100;
    let from = CString::new(from.as_os_str().as_bytes())?;
    let to = CString::new(to.as_os_str().as_bytes())?;
    // SAFETY: the call reads one terminated name, and returns null or a list
    // that acl_free releases below. Std has no access lists.
    let acl = unsafe { acl_get_file(from.as_ptr(), EXTENDED) };
    if acl.is_null() {
        let e = io::Error::last_os_error();
        // A file without a list answers ENOENT.
        let none = e.kind() == io::ErrorKind::NotFound || e.raw_os_error() == Some(EOPNOTSUPP);
        return if none { Ok(()) } else { Err(e) };
    }
    // SAFETY: the name is terminated, and acl came from acl_get_file.
    let set = unsafe { acl_set_file(to.as_ptr(), EXTENDED, acl) };
    let result = match set {
        0 => Ok(()),
        _ => Err(io::Error::last_os_error()),
    };
    // SAFETY: acl came from acl_get_file, and nothing uses it after this.
    unsafe { acl_free(acl) };
    result
}

/// FreeBSD's lists are not copied.
#[cfg(target_os = "freebsd")]
pub fn copy(_: &Path, _: &Path, _: bool) -> io::Result<()> {
    Ok(())
}

/// The mode for a copy of `path` that cannot take its access ACL. The group
/// bits of a file with an ACL are the most that any named user or group has
/// (acl(5)), so the owning group gets only what its own entry gives.
pub fn mode_without(path: &Path, mode: u32) -> u32 {
    let Ok(Some(value)) = get(path, false, true) else {
        return mode;
    };
    // ACL_GROUP_OBJ is tag 4, after a header of 4 bytes.
    let group = value.get(4..).unwrap_or_default().chunks_exact(8);
    let own = group.into_iter().find(|e| e[..2] == [4, 0]).map(|e| u32::from(e[2]) & 7);
    own.map_or(mode, |bits| mode & !0o070 | mode & bits << 3)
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
}

/// The user ID of an account name, for an ACL entry's qualifier.
pub fn user_id(name: &[u8]) -> Option<u32> {
    #[cfg(target_os = "breenix")]
    return account_field("/etc/passwd", name);
    #[cfg(not(target_os = "breenix"))]
    return crate::identity::user_by_name(name).map(|account| account.uid);
}

/// The group ID of a group name, for an ACL entry's qualifier.
pub fn group_id(name: &[u8]) -> Option<u32> {
    #[cfg(target_os = "breenix")]
    return account_field("/etc/group", name);
    #[cfg(not(target_os = "breenix"))]
    return crate::identity::group_id(name);
}

/// The third field of the line of a passwd(5) or group(5) table that
/// starts with the name.
#[cfg(target_os = "breenix")]
fn account_field(table: &str, name: &[u8]) -> Option<u32> {
    let text = std::fs::read(table).ok()?;
    text.split(|&b| b == b'\n').find_map(|line| {
        let mut fields = line.split(|&b| b == b':');
        if name.is_empty() || fields.next()? != name {
            return None;
        }
        std::str::from_utf8(fields.nth(1)?).ok()?.parse().ok()
    })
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
