//! A file in memory that no folder names, for programs that this one becomes or starts.
use crate::shell;
use std::{
    ffi::{c_char, CStr},
    fs::File,
    io::{self, Write},
    os::fd::{AsRawFd, FromRawFd},
};

// memfd_create(2) and fcntl(2), from the libc crate's Linux bindings.
const MFD_CLOEXEC: u32 = 1;
const MFD_ALLOW_SEALING: u32 = 2;
const F_ADD_SEALS: i32 = 1033;
/// F_SEAL_SEAL, F_SEAL_SHRINK, F_SEAL_GROW, and F_SEAL_WRITE.
const SEALS: i32 = 1 | 2 | 4 | 8;

/// Make a file with these contents, which nobody can change afterwards, and leave it
/// open across exec. Return its descriptor, which is `least` or more if the limit on
/// open files allows that.
pub fn memory_file(name: &CStr, contents: &[u8], least: i32) -> io::Result<i32> {
    extern "C" {
        fn memfd_create(name: *const c_char, flags: u32) -> i32;
        fn fcntl(fd: i32, command: i32, ...) -> i32;
    }
    // SAFETY: memfd_create(2) reads the NUL-terminated name, which outlives the
    // call. Std has no files in memory.
    let fd = unsafe { memfd_create(name.as_ptr(), MFD_CLOEXEC | MFD_ALLOW_SEALING) };
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: the call returned this new descriptor, so this is its only owner.
    let mut file = unsafe { File::from_raw_fd(fd) };
    file.write_all(contents)?;
    // SAFETY: the command takes an integer, not a pointer. Std has no seals.
    if unsafe { fcntl(fd, F_ADD_SEALS, SEALS) } < 0 {
        return Err(io::Error::last_os_error());
    }
    let kept = shell::duplicate(file.as_raw_fd(), least)
        .or_else(|_| shell::duplicate(file.as_raw_fd(), 0))?;
    crate::launch::inherit(kept, false)?;
    Ok(kept)
}
