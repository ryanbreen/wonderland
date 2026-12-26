//! The C library's calls that take numbers alone, and answer with one.
//!
//! No address goes in, so none of these can be made to reach this program's
//! memory, and a number that means nothing only gets an error. That makes
//! each safe to call from anywhere, which one comment claims here for all of
//! them. Std has none of them for any number: it asks only about descriptors
//! and processes of its own.
//!
//! A call that closes or replaces a descriptor is not here, since the number
//! may belong to someone else. Neither is fork(2).
use std::{
    io,
    os::fd::{FromRawFd, OwnedFd},
};

#[cfg(target_os = "breenix")]
type Mode = u32;
#[cfg(not(target_os = "breenix"))]
use crate::Mode;

// SAFETY: [A1 A2] the signatures are those of the manual pages, and no argument or result is an
// address.
unsafe extern "C" {
    pub(crate) safe fn getuid() -> u32;
    pub(crate) safe fn geteuid() -> u32;
    pub(crate) safe fn getgid() -> u32;
    pub(crate) safe fn getegid() -> u32;
    pub(crate) safe fn getpgrp() -> i32;
    pub(crate) safe fn setpgid(pid: i32, group: i32) -> i32;
    pub(crate) safe fn setsid() -> i32;
    pub(crate) safe fn tcgetpgrp(fd: i32) -> i32;
    pub(crate) safe fn tcsetpgrp(fd: i32, group: i32) -> i32;
    pub(crate) safe fn raise(signal: i32) -> i32;
    pub(crate) safe fn umask(mode: Mode) -> Mode;
    pub(crate) safe fn lseek(fd: i32, offset: i64, whence: i32) -> i64;
    pub(crate) safe fn sysconf(name: i32) -> i64;
    pub(crate) safe fn listen(fd: i32, backlog: i32) -> i32;
    safe fn socket(domain: i32, kind: i32, protocol: i32) -> i32;
}

// SAFETY: [A1 A2] as above.
#[cfg(not(target_os = "breenix"))]
unsafe extern "C" {
    pub(crate) safe fn setuid(id: u32) -> i32;
    pub(crate) safe fn setgid(id: u32) -> i32;
    pub(crate) safe fn getsid(pid: i32) -> i32;
    pub(crate) safe fn kill(pid: i32, signal: i32) -> i32;
    pub(crate) safe fn getpriority(which: i32, who: u32) -> i32;
    pub(crate) safe fn setpriority(which: i32, who: u32, nice: i32) -> i32;
    pub(crate) safe fn flock(fd: i32, operation: i32) -> i32;
    pub(crate) safe fn fchdir(fd: i32) -> i32;
    pub(crate) safe fn isatty(fd: i32) -> i32;
    pub(crate) safe fn tcflush(fd: i32, selector: i32) -> i32;
    pub(crate) safe fn sync();
}

// SAFETY: [A1 A2] as above. sigqueue(3) takes a union of an int and a pointer, which is not
// followed, and which both ABIs pass as a number.
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
unsafe extern "C" {
    pub(crate) safe fn setresuid(real: u32, effective: u32, saved: u32) -> i32;
    pub(crate) safe fn setresgid(real: u32, effective: u32, saved: u32) -> i32;
    pub(crate) safe fn posix_fadvise(fd: i32, offset: i64, length: i64, advice: i32) -> i32;
    pub(crate) safe fn sigqueue(pid: i32, signal: i32, value: usize) -> i32;
}

// SAFETY: [A1 A2] as above.
#[cfg(target_os = "linux")]
unsafe extern "C" {
    pub(crate) safe fn vhangup() -> i32;
    pub(crate) safe fn pause() -> i32;
    pub(crate) safe fn syncfs(fd: i32) -> i32;
    pub(crate) safe fn fallocate(fd: i32, mode: i32, offset: i64, length: i64) -> i32;
    pub(crate) safe fn personality(persona: std::ffi::c_ulong) -> i32;
    pub(crate) safe fn inotify_init1(flags: i32) -> i32;
    pub(crate) safe fn __libc_current_sigrtmin() -> i32;
    pub(crate) safe fn __libc_current_sigrtmax() -> i32;
}

// SAFETY: [A1 A2] as above.
#[cfg(target_os = "macos")]
unsafe extern "C" {
    pub(crate) safe fn seteuid(id: u32) -> i32;
    pub(crate) safe fn setegid(id: u32) -> i32;
    pub(crate) safe fn setreuid(real: u32, effective: u32) -> i32;
    pub(crate) safe fn setregid(real: u32, effective: u32) -> i32;
    pub(crate) safe fn fsync(fd: i32) -> i32;
    pub(crate) safe fn kqueue() -> i32;
    pub(crate) safe fn posix_openpt(flags: i32) -> i32;
    pub(crate) safe fn grantpt(fd: i32) -> i32;
    pub(crate) safe fn unlockpt(fd: i32) -> i32;
    pub(crate) safe fn setiopolicy_np(kind: i32, scope: i32, policy: i32) -> i32;
}

// SAFETY: [A1 A2] as above.
#[cfg(target_os = "freebsd")]
unsafe extern "C" {
    pub(crate) safe fn sched_getscheduler(pid: i32) -> i32;
    pub(crate) safe fn sched_get_priority_min(policy: i32) -> i32;
    pub(crate) safe fn sched_get_priority_max(policy: i32) -> i32;
}

/// A new socket: socket(2).
pub(crate) fn open_socket(domain: i32, kind: i32, protocol: i32) -> io::Result<OwnedFd> {
    let fd = socket(domain, kind, protocol);
    if fd < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: [A25] the descriptor is new, so nothing else owns it.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}
