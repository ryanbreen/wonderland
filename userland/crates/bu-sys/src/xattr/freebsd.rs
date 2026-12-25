//! FreeBSD extattr(3) and extattr_get_fd(2). Only the user namespace
//! travels as user.*. Check-only until archive_attributes runs natively.
//! Std has no extended attribute API.
use std::{
    ffi::{c_char, CStr, CString},
    fs::File,
    io::{self, Write},
    os::fd::AsRawFd,
};

#[link(name = "util")]
extern "C" {
    fn extattr_string_to_namespace(name: *const c_char, out: *mut i32) -> i32;
}

extern "C" {
    fn extattr_list_fd(fd: i32, ns: i32, buf: *mut u8, size: usize) -> isize;
    fn extattr_get_fd(fd: i32, ns: i32, name: *const c_char, buf: *mut u8, size: usize) -> isize;
    fn extattr_set_fd(fd: i32, ns: i32, name: *const c_char, buf: *const u8, size: usize) -> isize;
    fn extattr_delete_fd(fd: i32, ns: i32, name: *const c_char) -> i32;
    // extattr_get_file(2): by name, and of a link itself.
    fn extattr_list_file(path: *const c_char, ns: i32, buf: *mut u8, size: usize) -> isize;
    fn extattr_list_link(path: *const c_char, ns: i32, buf: *mut u8, size: usize) -> isize;
    fn extattr_get_file(
        path: *const c_char,
        ns: i32,
        name: *const c_char,
        buf: *mut u8,
        size: usize,
    ) -> isize;
    fn extattr_get_link(
        path: *const c_char,
        ns: i32,
        name: *const c_char,
        buf: *mut u8,
        size: usize,
    ) -> isize;
}

fn count(n: isize) -> io::Result<usize> {
    usize::try_from(n).map_err(|_| io::Error::last_os_error())
}

fn user() -> io::Result<i32> {
    let mut ns = 0;
    // SAFETY: the call reads a static NUL-terminated name and writes one
    // i32 to ns. Std has no attribute namespaces.
    count(unsafe { extattr_string_to_namespace(c"user".as_ptr(), &mut ns) } as isize)?;
    Ok(ns)
}

fn local(name: &[u8]) -> io::Result<CString> {
    let suffix = name
        .strip_prefix(b"user.")
        .ok_or(io::ErrorKind::Unsupported)?;
    Ok(CString::new(suffix)?)
}

/// Write the names into `names` and return their total length.
pub fn list(file: &File, names: &mut [u8]) -> io::Result<usize> {
    // SAFETY: the call writes at most buf.len() bytes to that exclusive
    // slice. Std cannot list attributes.
    list_by(names, |ns, buf| unsafe {
        extattr_list_fd(file.as_raw_fd(), ns, buf.as_mut_ptr(), buf.len())
    })
}
fn list_by(names: &mut [u8], read: impl Fn(i32, &mut [u8]) -> isize) -> io::Result<usize> {
    // FreeBSD prefixes each name with a byte count. The caller expects
    // terminated names, including the namespace. Refuse partial results.
    let mut buf = vec![0; names.len() + 1];
    let n = count(read(user()?, &mut buf))?;
    let mut input = &buf[..n];
    let mut out = &mut *names;
    let capacity = out.len();
    while let Some((&len, rest)) = input.split_first() {
        let (name, next) = rest
            .split_at_checked(len.into())
            .ok_or(io::ErrorKind::InvalidData)?;
        out.write_all(b"user.")?;
        out.write_all(name)?;
        out.write_all(&[0])?;
        input = next;
    }
    Ok(capacity - out.len())
}

/// Read one value into `value` and return its length.
pub fn get(file: &File, name: &[u8], value: &mut [u8]) -> io::Result<usize> {
    // SAFETY: name is NUL-terminated and outlives the call, which writes at
    // most buf.len() bytes to that exclusive slice. Std cannot read one.
    get_by(name, value, |ns, name, buf| unsafe {
        extattr_get_fd(
            file.as_raw_fd(),
            ns,
            name.as_ptr(),
            buf.as_mut_ptr(),
            buf.len(),
        )
    })
}
fn get_by(
    name: &[u8],
    value: &mut [u8],
    read: impl Fn(i32, &CStr, &mut [u8]) -> isize,
) -> io::Result<usize> {
    let name = local(name)?;
    let mut buf = vec![0; value.len() + 1];
    let n = count(read(user()?, &name, &mut buf))?;
    value
        .get_mut(..n)
        .ok_or(io::ErrorKind::InvalidData)?
        .copy_from_slice(&buf[..n]);
    Ok(n)
}

/// Create or replace one value.
pub fn set(file: &File, name: &[u8], value: &[u8]) -> io::Result<()> {
    let name = local(name)?;
    let ns = user()?;
    // SAFETY: name is NUL-terminated, and the call only reads it and
    // value.len() bytes of value. Std cannot set an attribute.
    let n = count(unsafe {
        extattr_set_fd(
            file.as_raw_fd(),
            ns,
            name.as_ptr(),
            value.as_ptr(),
            value.len(),
        )
    })?;
    if n != value.len() {
        return Err(io::ErrorKind::WriteZero.into());
    }
    Ok(())
}

pub fn remove(file: &File, name: &[u8]) -> io::Result<()> {
    let name = local(name)?;
    let ns = user()?;
    // SAFETY: the call only reads the NUL-terminated name, which outlives
    // it. Std cannot remove an attribute.
    count(unsafe { extattr_delete_fd(file.as_raw_fd(), ns, name.as_ptr()) } as isize)?;
    Ok(())
}

/// The same by name, for a link itself as well. A file is opened to change them, so only
/// one that opens for reading gets any.
pub mod path {
    use super::{io, CString, File};
    use std::{os::unix::ffi::OsStrExt, path::Path};

    fn open(path: &Path, no_follow: bool) -> io::Result<File> {
        if no_follow {
            crate::Entry {
                parent: None,
                name: path,
            }
            .open_read_nofollow()
        } else {
            File::open(path)
        }
    }
    pub fn get(path: &Path, no_follow: bool, name: &[u8], buf: &mut [u8]) -> io::Result<usize> {
        let path = CString::new(path.as_os_str().as_bytes())?;
        let read = if no_follow {
            super::extattr_get_link
        } else {
            super::extattr_get_file
        };
        // SAFETY: both terminated strings outlive the call, which writes at most
        // buf.len() bytes to that exclusive slice. Std cannot read an attribute.
        super::get_by(name, buf, |ns, name, buf| unsafe {
            read(path.as_ptr(), ns, name.as_ptr(), buf.as_mut_ptr(), buf.len())
        })
    }
    pub fn list(path: &Path, no_follow: bool, buf: &mut [u8]) -> io::Result<usize> {
        let path = CString::new(path.as_os_str().as_bytes())?;
        let read = if no_follow {
            super::extattr_list_link
        } else {
            super::extattr_list_file
        };
        // SAFETY: the terminated path outlives the call, which writes at most
        // buf.len() bytes to that exclusive slice. Std cannot list attributes.
        super::list_by(buf, |ns, buf| unsafe {
            read(path.as_ptr(), ns, buf.as_mut_ptr(), buf.len())
        })
    }
    pub fn set(path: &Path, no_follow: bool, name: &[u8], value: &[u8]) -> io::Result<()> {
        super::set(&open(path, no_follow)?, name, value)
    }
    pub fn remove(path: &Path, no_follow: bool, name: &[u8]) -> io::Result<()> {
        super::remove(&open(path, no_follow)?, name)
    }
}
