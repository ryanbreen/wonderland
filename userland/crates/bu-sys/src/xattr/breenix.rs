//! Extended attributes of a file through libbreenix. A list holds each name
//! followed by a NUL.
use libbreenix::{error::Error, fs, types::Fd};
use std::{fs::File, io, os::fd::AsRawFd};

fn error(Error::Os(errno): Error) -> io::Error {
    io::Error::from_raw_os_error(errno as i32)
}
fn fd(file: &File) -> Fd {
    Fd::from_raw(file.as_raw_fd() as u64)
}

/// List the names into `names` and return their length.
pub fn list(file: &File, names: &mut [u8]) -> io::Result<usize> {
    fs::flistxattr(fd(file), names).map_err(error)
}
/// Read one value into `value` and return its length.
pub fn get(file: &File, name: &[u8], value: &mut [u8]) -> io::Result<usize> {
    fs::fgetxattr(fd(file), name, value).map_err(error)
}
/// Create or replace one value.
pub fn set(file: &File, name: &[u8], value: &[u8]) -> io::Result<()> {
    fs::fsetxattr(fd(file), name, value, 0).map_err(error)
}
pub fn remove(file: &File, name: &[u8]) -> io::Result<()> {
    fs::fremovexattr(fd(file), name).map_err(error)
}

/// The same by name, for a link itself and for what cannot be opened.
pub mod path {
    use super::{error, fs, io};
    use std::{os::unix::ffi::OsStrExt, path::Path};

    pub fn get(path: &Path, no_follow: bool, name: &[u8], buf: &mut [u8]) -> io::Result<usize> {
        let path = path.as_os_str().as_bytes();
        if no_follow {
            fs::lgetxattr(path, name, buf)
        } else {
            fs::getxattr(path, name, buf)
        }
        .map_err(error)
    }
    pub fn list(path: &Path, no_follow: bool, buf: &mut [u8]) -> io::Result<usize> {
        let path = path.as_os_str().as_bytes();
        if no_follow {
            fs::llistxattr(path, buf)
        } else {
            fs::listxattr(path, buf)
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
}
