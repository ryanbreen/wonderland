//! The lckpwdf(3) lock on `etc/.pwd.lock`: a POSIX record lock over the whole
//! file, through EOF and any later extension, held until it is released or the
//! descriptor closes. fcntl(2) F_SETLKW waits for a conflicting holder.
use std::{
    io,
    os::fd::{AsRawFd, BorrowedFd},
};

/// Take (`lock`) or release a write lock on the whole file, waiting for a
/// conflicting holder and retrying a wait that a signal interrupts.
pub fn lock_whole_file(fd: BorrowedFd<'_>, lock: bool) -> io::Result<()> {
    loop {
        match set_lock(fd.as_raw_fd(), lock, SETLKW) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            result => return result,
        }
    }
}

/// Take a write lock on the whole file if nobody else has one there, and say whether that
/// worked. fcntl(2) F_SETLK does not wait.
pub fn try_lock_whole_file(fd: BorrowedFd<'_>) -> io::Result<bool> {
    // On each of these systems F_SETLK is the number before F_SETLKW.
    match set_lock(fd.as_raw_fd(), true, SETLKW - 1) {
        Ok(()) => Ok(true),
        // POSIX lets a system say either.
        Err(e)
            if e.kind() == io::ErrorKind::WouldBlock
                || e.kind() == io::ErrorKind::PermissionDenied =>
        {
            Ok(false)
        }
        Err(e) => Err(e),
    }
}

/// Linux and Breenix share the LP64 struct flock: type, whence, start,
/// length, PID.
#[cfg(any(target_os = "linux", target_os = "breenix"))]
#[repr(C)]
struct Flock {
    kind: i16,
    whence: i16,
    start: i64,
    len: i64,
    pid: i32,
}
#[cfg(any(target_os = "linux", target_os = "breenix"))]
const SETLKW: i32 = 7;
#[cfg(any(target_os = "linux", target_os = "breenix"))]
const WRLCK: i16 = 1;

/// macOS's sys/fcntl.h struct flock: start, length, PID, type, whence.
#[cfg(target_os = "macos")]
#[repr(C)]
struct Flock {
    start: i64,
    len: i64,
    pid: i32,
    kind: i16,
    whence: i16,
}
#[cfg(target_os = "macos")]
const SETLKW: i32 = 9;
#[cfg(target_os = "macos")]
const WRLCK: i16 = 3;

/// FreeBSD's struct flock: start, length, PID, type, whence, system ID.
#[cfg(target_os = "freebsd")]
#[repr(C)]
struct Flock {
    start: i64,
    len: i64,
    pid: i32,
    kind: i16,
    whence: i16,
    system: i32,
}
#[cfg(target_os = "freebsd")]
const SETLKW: i32 = 13;
#[cfg(target_os = "freebsd")]
const WRLCK: i16 = 3;

const UNLCK: i16 = 2;

/// Whether somebody else has a record lock on a part of the file, one that others can share too.
/// fcntl(2) F_GETLK tells it also of a file that is open for reading alone.
pub fn is_record_locked(fd: BorrowedFd<'_>) -> io::Result<bool> {
    let mut record = whole_file(true);
    // On each of these systems F_GETLK is two before F_SETLKW.
    set(fd.as_raw_fd(), &mut record, SETLKW - 2)?;
    Ok(record.kind != UNLCK)
}

fn whole_file(lock: bool) -> Flock {
    Flock {
        kind: if lock { WRLCK } else { UNLCK },
        whence: 0,
        start: 0,
        len: 0,
        pid: 0,
        #[cfg(target_os = "freebsd")]
        system: 0,
    }
}

#[cfg(target_os = "breenix")]
#[inline(always)]
fn set(fd: i32, record: &mut Flock, command: i32) -> io::Result<()> {
    use libbreenix::syscall::{nr, raw::syscall3};
    // SAFETY: the descriptor is borrowed by the caller for the call, and
    // fcntl reads and writes the struct flock behind the exclusive borrow.
    let ret = unsafe {
        syscall3(
            nr::FCNTL,
            fd as u64,
            command as u64,
            record as *mut Flock as u64,
        )
    } as i64;
    if ret < 0 {
        return Err(io::Error::from_raw_os_error(-ret as i32));
    }
    Ok(())
}

#[cfg(not(target_os = "breenix"))]
#[inline(always)]
fn set(fd: i32, record: &mut Flock, command: i32) -> io::Result<()> {
    extern "C" {
        fn fcntl(fd: i32, command: i32, ...) -> i32;
    }
    // SAFETY: the descriptor is borrowed by the caller for the call, and fcntl reads and writes
    // the host's struct flock behind the exclusive borrow.
    if unsafe { fcntl(fd, command, record as *mut Flock) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn set_lock(fd: i32, lock: bool, command: i32) -> io::Result<()> {
    set(fd, &mut whole_file(lock), command)
}

/// As `try_lock_whole_file`, for the one byte at `at`, which need not be there.
pub fn try_lock_byte(fd: BorrowedFd<'_>, at: i64) -> io::Result<bool> {
    match set(fd.as_raw_fd(), &mut Flock { start: at, len: 1, ..whole_file(true) }, SETLKW - 1) {
        Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::PermissionDenied) => Ok(false),
        result => result.map(|()| true),
    }
}
