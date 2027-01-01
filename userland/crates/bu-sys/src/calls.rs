//! System calls that neither std nor libbreenix wraps, made by number.
//!
//! Linux makes them through the C library's syscall(2), and Breenix, which
//! takes Linux's numbers, through libbreenix. macOS and FreeBSD number their
//! calls differently and lack every one named here, so `call` answers ENOSYS
//! there without making a call, and `ioctl` answers ENOTTY, as Linux does for
//! a file that lacks the request.
//!
//! The numbers are the rust-lang libc crate's `SYS_*` constants for Linux on
//! x86_64 and aarch64.
use std::io;
use std::os::fd::{FromRawFd, OwnedFd};

#[cfg(all(any(target_os = "linux", target_os = "breenix"), target_arch = "x86_64"))]
pub(crate) mod number {
    pub const IOCTL: usize = 16;
    pub const SENDFILE: usize = 40;
    pub const SOCKET: usize = 41;
    #[cfg(target_os = "linux")]
    pub const CLONE: usize = 56;
    pub const EXECVE: usize = 59;
    pub const WAIT4: usize = 61;
    pub const WAITID: usize = 247;
    pub const PTRACE: usize = 101;
    pub const GETGROUPS: usize = 115;
    pub const GETRESUID: usize = 118;
    pub const GETRESGID: usize = 120;
    pub const CAPGET: usize = 125;
    pub const CAPSET: usize = 126;
    pub const FSTATFS: usize = 138;
    pub const GETDENTS64: usize = 217;
    pub const MLOCKALL: usize = 151;
    pub const PRCTL: usize = 157;
    pub const SWAPON: usize = 167;
    pub const SWAPOFF: usize = 168;
    pub const INOTIFY_ADD_WATCH: usize = 254;
    pub const INOTIFY_INIT1: usize = 294;
    pub const EPOLL_CTL: usize = 233;
    pub const KEYCTL: usize = 250;
    pub const MQ_OPEN: usize = 240;
    pub const MQ_UNLINK: usize = 241;
    pub const MQ_TIMEDSEND: usize = 242;
    pub const MQ_TIMEDRECEIVE: usize = 243;
    pub const MQ_GETSETATTR: usize = 245;
    pub const UNSHARE: usize = 272;
    pub const FCHOWNAT: usize = 260;
    #[cfg(target_os = "linux")]
    pub const RECVMMSG: usize = 299;
    #[cfg(target_os = "linux")]
    pub const SENDMMSG: usize = 307;
    pub const FCHMODAT: usize = 268;
    pub const SETNS: usize = 308;
    pub const PROCESS_VM_READV: usize = 310;
    pub const PROCESS_VM_WRITEV: usize = 311;
    pub const KCMP: usize = 312;
    pub const SECCOMP: usize = 317;
    #[cfg(target_os = "breenix")]
    pub const SYNCFS: usize = 306;
    pub const GETRANDOM: usize = 318;
    pub const EXECVEAT: usize = 322;
    pub const EPOLL_PWAIT: usize = 281;
    pub const EPOLL_CREATE1: usize = 291;
    #[cfg(target_os = "breenix")]
    pub const PPOLL: usize = 271;
    pub const COPY_FILE_RANGE: usize = 326;
    #[cfg(target_os = "linux")]
    pub const PWRITEV2: usize = 328;
}

/// aarch64's numbers. The architectures this crate does not run on, which
/// only `cargo check` reaches, share them.
#[cfg(not(all(any(target_os = "linux", target_os = "breenix"), target_arch = "x86_64")))]
pub(crate) mod number {
    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    pub const EPOLL_CREATE1: usize = 20;
    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    pub const EPOLL_CTL: usize = 21;
    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    pub const EPOLL_PWAIT: usize = 22;
    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    pub const INOTIFY_INIT1: usize = 26;
    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    pub const INOTIFY_ADD_WATCH: usize = 27;
    #[cfg(target_os = "breenix")]
    pub const PPOLL: usize = 73;
    pub const IOCTL: usize = 29;
    pub const FSTATFS: usize = 44;
    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    pub const FCHMODAT: usize = 53;
    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    pub const FCHOWNAT: usize = 54;
    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    pub const GETDENTS64: usize = 61;
    pub const SENDFILE: usize = 71;
    pub const CAPGET: usize = 90;
    pub const CAPSET: usize = 91;
    pub const UNSHARE: usize = 97;
    pub const PTRACE: usize = 117;
    #[cfg(not(any(target_os = "macos", target_os = "freebsd")))]
    pub const GETRESUID: usize = 148;
    #[cfg(not(any(target_os = "macos", target_os = "freebsd")))]
    pub const GETRESGID: usize = 150;
    #[cfg(not(any(target_os = "macos", target_os = "freebsd")))]
    pub const GETGROUPS: usize = 158;
    pub const PRCTL: usize = 167;
    pub const MQ_OPEN: usize = 180;
    pub const MQ_UNLINK: usize = 181;
    pub const MQ_TIMEDSEND: usize = 182;
    pub const MQ_TIMEDRECEIVE: usize = 183;
    pub const MQ_GETSETATTR: usize = 185;
    pub const SOCKET: usize = 198;
    pub const SWAPON: usize = 224;
    pub const KEYCTL: usize = 219;
    #[cfg(target_os = "linux")]
    pub const CLONE: usize = 220;
    pub const EXECVE: usize = 221;
    pub const SWAPOFF: usize = 225;
    pub const MLOCKALL: usize = 230;
    #[cfg(target_os = "linux")]
    pub const RECVMMSG: usize = 243;
    #[cfg(target_os = "linux")]
    pub const SENDMMSG: usize = 269;
    pub const WAIT4: usize = 260;
    pub const WAITID: usize = 95;
    pub const SETNS: usize = 268;
    pub const PROCESS_VM_READV: usize = 270;
    pub const PROCESS_VM_WRITEV: usize = 271;
    pub const KCMP: usize = 272;
    pub const SECCOMP: usize = 277;
    #[cfg(target_os = "breenix")]
    pub const SYNCFS: usize = 267;
    pub const GETRANDOM: usize = 278;
    pub const EXECVEAT: usize = 281;
    pub const COPY_FILE_RANGE: usize = 285;
    #[cfg(target_os = "linux")]
    pub const PWRITEV2: usize = 287;
}

/// The calls added since both architectures share one table.
pub(crate) mod shared {
    pub const OPEN_TREE: usize = 428;
    pub const MOVE_MOUNT: usize = 429;
    pub const FSOPEN: usize = 430;
    pub const FSCONFIG: usize = 431;
    pub const FSMOUNT: usize = 432;
    pub const FSPICK: usize = 433;
    pub const PIDFD_OPEN: usize = 434;
    pub const OPENAT2: usize = 437;
    pub const PIDFD_GETFD: usize = 438;
    pub const MOUNT_SETATTR: usize = 442;
    pub const QUOTACTL_FD: usize = 443;
    pub const LANDLOCK_CREATE_RULESET: usize = 444;
    pub const LANDLOCK_ADD_RULE: usize = 445;
    pub const LANDLOCK_RESTRICT_SELF: usize = 446;
    pub const CACHESTAT: usize = 451;
    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    pub const FCHMODAT2: usize = 452;
}

/// ENOSYS on macOS and FreeBSD (intro(2)).
#[cfg(not(any(target_os = "linux", target_os = "breenix")))]
const ENOSYS: i32 = 78;

/// Make one system call, with unused arguments zero.
///
/// # Safety
///
/// Every pointer among the arguments must be valid for what the call does
/// with it, and the call must not break an invariant of the running program.
#[cfg(target_os = "linux")]
pub(crate) unsafe fn call(number: usize, args: [usize; 6]) -> io::Result<usize> {
    extern "C" {
        fn syscall(number: std::ffi::c_long, ...) -> std::ffi::c_long;
    }
    let [a, b, c, d, e, f] = args;
    // SAFETY: the caller vouches for the arguments. A call that takes fewer
    // ignores the rest.
    let result = unsafe { syscall(number as std::ffi::c_long, a, b, c, d, e, f) };
    if result == -1 {
        return Err(io::Error::last_os_error());
    }
    Ok(result as usize)
}

/// # Safety
///
/// As for the Linux backend.
#[cfg(target_os = "breenix")]
pub(crate) unsafe fn call(number: usize, args: [usize; 6]) -> io::Result<usize> {
    let [a, b, c, d, e, f] = args.map(|arg| arg as u64);
    // SAFETY: the caller vouches for the arguments. A call that takes fewer
    // ignores the rest.
    let result = unsafe { libbreenix::syscall::raw::syscall6(number as u64, a, b, c, d, e, f) } as i64;
    if (-4095..0).contains(&result) {
        return Err(io::Error::from_raw_os_error(-result as i32));
    }
    Ok(result as usize)
}

/// # Safety
///
/// Nothing: this backend makes no call.
#[cfg(not(any(target_os = "linux", target_os = "breenix")))]
pub(crate) unsafe fn call(_: usize, _: [usize; 6]) -> io::Result<usize> {
    Err(io::Error::from_raw_os_error(ENOSYS))
}

/// Own the descriptor that a call returned.
///
/// # Safety
///
/// `result` must come from a call that has just made a new descriptor.
pub(crate) unsafe fn descriptor(result: io::Result<usize>) -> io::Result<OwnedFd> {
    // SAFETY: the descriptor is new, so nothing else owns it.
    result.map(|fd| unsafe { OwnedFd::from_raw_fd(fd as i32) })
}

/// Make one ioctl(2) request.
///
/// # Safety
///
/// `argument` must be what the request takes: an integer, or a pointer to a
/// live record that the kernel may read, and write when the request says so.
pub(crate) unsafe fn ioctl(file: std::os::fd::BorrowedFd<'_>, request: usize, argument: usize) -> io::Result<usize> {
    use std::os::fd::AsRawFd;
    if cfg!(not(any(target_os = "linux", target_os = "breenix"))) {
        return Err(io::Error::from_raw_os_error(crate::errno::ENOTTY));
    }
    // SAFETY: the caller vouches for the argument, and the descriptor is live.
    unsafe { call(number::IOCTL, [file.as_raw_fd() as usize, request, argument, 0, 0, 0]) }
}
