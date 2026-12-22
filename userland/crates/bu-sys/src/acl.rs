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

#[cfg(target_os = "linux")]
use crate::xattr::path as attr;

#[cfg(target_os = "breenix")]
mod attr {
    use libbreenix::{error::Error, fs};
    use std::{fs::File, io, os::fd::AsRawFd, os::unix::ffi::OsStrExt, path::Path};

    fn error(Error::Os(errno): Error) -> io::Error {
        io::Error::from_raw_os_error(errno as i32)
    }
    pub fn get(path: &Path, no_follow: bool, name: &[u8], buf: &mut [u8]) -> io::Result<usize> {
        let path = path.as_os_str().as_bytes();
        if no_follow {
            fs::lgetxattr(path, name, buf)
        } else {
            fs::getxattr(path, name, buf)
        }
        .map_err(error)
    }
    pub fn set(path: &Path, no_follow: bool, name: &[u8], value: &[u8]) -> io::Result<()> {
        let path = path.as_os_str().as_bytes();
        if no_follow {
            fs::lsetxattr(path, name, value, 0)
        } else {
            fs::setxattr(path, name, value, 0)
        }
        .map_err(error)
    }
    pub fn remove(path: &Path, no_follow: bool, name: &[u8]) -> io::Result<()> {
        let path = path.as_os_str().as_bytes();
        if no_follow {
            fs::lremovexattr(path, name)
        } else {
            fs::removexattr(path, name)
        }
        .map_err(error)
    }
    fn fd(file: &File) -> libbreenix::types::Fd {
        libbreenix::types::Fd::from_raw(file.as_raw_fd() as u64)
    }
    pub fn file_get(file: &File, name: &[u8], buf: &mut [u8]) -> io::Result<usize> {
        fs::fgetxattr(fd(file), name, buf).map_err(error)
    }
    pub fn file_set(file: &File, name: &[u8], value: &[u8]) -> io::Result<()> {
        fs::fsetxattr(fd(file), name, value, 0).map_err(error)
    }
    pub fn file_remove(file: &File, name: &[u8]) -> io::Result<()> {
        fs::fremovexattr(fd(file), name).map_err(error)
    }
}

#[cfg(target_os = "linux")]
use crate::xattr::{get as file_get, remove as file_remove, set as file_set};
#[cfg(target_os = "breenix")]
use attr::{file_get, file_remove, file_set};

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

/// One file, looked up once: every call reaches the file found then,
/// whatever its name comes to mean, and whether or not the name can still
/// be looked up.
///
/// On Linux the handle is an O_PATH one, which needs no permission on the
/// file and opens no device. Such a handle takes no changes itself, but its
/// name in /proc/self/fd leads to the file it holds (open(2), O_PATH; proc(5)).
/// Without /proc, and on the other hosts, the file is opened for reading.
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
        {
            use std::os::{fd::AsRawFd, unix::fs::MetadataExt};
            let file = entry.pin(follow, directory)?;
            let held = file.metadata()?;
            let name = std::path::PathBuf::from(format!("/proc/self/fd/{}", file.as_raw_fd()));
            let same = |m: std::fs::Metadata| (m.dev(), m.ino()) == (held.dev(), held.ino());
            if !held.is_symlink() && std::fs::metadata(&name).is_ok_and(same) {
                return Ok(Held { file, name: Some(name) });
            }
        }
        Ok(Held { file: entry.open_read(follow, directory)?, name: None })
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
