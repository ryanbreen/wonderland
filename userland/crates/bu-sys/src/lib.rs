//! What the commands need from the system. It is the only crate with unsafe code,
//! and it settles most differences between Linux, macOS, FreeBSD, and Breenix.

/// Overwrite secret bytes or words even when the buffer is about to be freed.
pub fn wipe<T: Copy + Default>(buffer: &mut [T]) {
    for slot in buffer {
        // SAFETY: the mutable slice yields a valid, aligned &mut T.
        // Copy rules out destructors that a volatile store would bypass.
        unsafe { std::ptr::write_volatile(slot, T::default()) };
    }
}

/// The OS string made of exactly these bytes. On the Unix targets this crate
/// builds for, names, arguments, and environment values are byte strings, so
/// the conversion keeps each byte as it is.
pub fn os_string(bytes: Vec<u8>) -> std::ffi::OsString {
    std::os::unix::ffi::OsStringExt::from_vec(bytes)
}

/// The OS string slice made of exactly these bytes, as for [`os_string`].
pub fn os_str(bytes: &[u8]) -> &std::ffi::OsStr {
    std::os::unix::ffi::OsStrExt::from_bytes(bytes)
}

pub mod accounts;
pub mod aes;
mod calls;
pub mod cgroup;
pub mod chacha;
pub mod configuration;
pub mod console;
pub mod cpu;
pub mod disk;
mod unmount;
pub use unmount::unmount;
pub mod errno;
mod file_status;
#[cfg(target_os = "linux")]
pub use file_status::{birth_time, known, Known};
pub mod handlers;
pub mod heap;
pub mod hoard;
#[cfg(feature = "measure")]
pub mod measure;
pub mod icmp;
pub mod icmp6;
pub mod klog;
pub mod libcrypt;
pub mod loopdev;
pub mod mounting;
pub mod namespace;
pub mod netcfg;
pub mod nis;
pub mod acl;
pub mod persona;
pub mod posix_ipc;
pub mod privilege;
pub mod procctl;
pub mod procinfo;
pub mod real_time;
pub mod sched;
mod signal_text;
pub mod swap;
#[cfg(target_os = "freebsd")]
mod sysctl;
pub mod sysinfo;
pub mod trace;
pub mod tunnel;
pub mod tuntap;
pub mod usb;
pub mod util;
#[cfg(any(target_os = "macos", target_os = "freebsd"))]
pub mod utmpx;
#[cfg(any(target_os = "breenix", target_os = "linux"))]
pub use file_status::mounts;
pub use file_status::Mount;
#[cfg(target_os = "breenix")]
pub use file_status::{fstatfs, statfs};
#[cfg(target_os = "linux")]
mod memfile;
mod newer;
#[cfg(target_arch = "x86_64")]
pub use newer::fetch;
pub use newer::{alike, newer, newer_of};
mod settled;
pub use settled::Settled;
#[cfg(target_os = "linux")]
pub mod power;
#[cfg(target_os = "linux")]
pub use memfile::memory_file;
mod mode;
mod os;
mod tcp;
mod types;
#[cfg(target_os = "macos")]
pub use os::abi::disable_atime_updates;
pub use tcp::connect_bound;
pub mod udp;
#[cfg(not(target_os = "breenix"))]
pub type Mode = os::abi::Mode;
mod children;
pub use children::{children, Child};
pub mod front;
mod conceal;
pub use conceal::conceal;
mod found;
pub use found::{Found, Look};
mod listed;
pub use listed::{listed_group, listed_owner};
pub use mode::mode_string;
pub use types::*;
mod pager;
mod residency;
pub use residency::{cached_pages, page_size, resident_pages, CachedPages};
mod scratch;
pub mod screen;
pub mod storage;
pub mod server;
pub mod sha;
pub mod shell;
pub mod socket;
mod started;
pub use started::started_by;
mod stdio;
#[cfg(target_os = "macos")]
mod trust;
#[cfg(target_os = "macos")]
pub use trust::system_trusts;
#[cfg_attr(target_os = "freebsd", path = "xattr/freebsd.rs")]
#[cfg_attr(target_os = "breenix", path = "xattr/breenix.rs")]
pub mod xattr;
pub mod watch;
pub use scratch::ScratchFile;
use std::io::{self, Write};
use std::process::ExitCode;
pub use stdio::{
    default_sigpipe, end_by_sigpipe, messages, outlive_reader, preserve_sigpipe, quiet_sigpipe,
    restore_sigpipe, say, stderr, stdin, stdin_file, stdout, stdout_ready, tell, unbroken, Shown,
};

mod pipe;
pub use pipe::{descriptor_path, inherit_pipe, NamedPipe, PipeOperand};

#[cfg(any(target_os = "breenix", target_os = "linux"))]
include!("legacy.rs");
#[cfg(any(target_os = "macos", target_os = "freebsd"))]
pub use os::posix::*;

pub use signal::{Signal, SignalSet};
pub use terminal::Termios;
pub fn terminal_columns(fd: std::os::fd::BorrowedFd<'_>) -> Option<u16> {
    terminal::window_size(fd).ok().map(|ws| ws.ws_col)
}

/// stty(1)'s iutf8, the same bit on Breenix, Linux, macOS, and FreeBSD.
const IUTF8: u32 = 0x4000;

/// Set whether the terminal's line editing erases whole UTF-8 characters.
pub fn set_utf8_input(fd: std::os::fd::BorrowedFd<'_>, on: bool) -> io::Result<()> {
    let mut attributes = terminal_attributes(fd)?;
    if on {
        attributes.c_iflag |= IUTF8;
    } else {
        attributes.c_iflag &= !IUTF8;
    }
    set_terminal_attributes(fd, terminal::TCSADRAIN, &attributes)
}

/// Replace one signal's action, restarting interrupted calls as signal(3)
/// does, and return the previous one. This is async-signal-safe, for use in
/// handlers and between fork and exec.
fn set_disposition(number: i32, handler: Handler) -> io::Result<signal::Sigaction> {
    let next = signal::Sigaction {
        handler,
        flags: signal::SA_RESTART,
        ..Default::default()
    };
    let mut old = signal::Sigaction::default();
    signal::sigaction(number, Some(&next), Some(&mut old))?;
    Ok(old)
}

/// Let a filter parent handle EPIPE while its children retain normal SIGPIPE.
pub fn ignore_sigpipe() -> io::Result<()> {
    set_disposition(signal::SIGPIPE, signal::SIG_IGN).map(|_| ())
}

/// Restore waitable child exits even if the invoking shell ignored SIGCHLD.
pub fn default_sigchld() -> io::Result<()> {
    set_disposition(signal::SIGCHLD, signal::SIG_DFL).map(|_| ())
}

/// Fd 1 for an archive, or other data that is of no use when it is cut short: a reader
/// that has gone is an error, also after `quiet_sigpipe`.
pub struct DataOutput;

impl Write for DataOutput {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        stdout_ready()?;
        shell::write(1, bytes)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Fd 1 without a buffer: each write is one write(2), so its error reaches the caller at
/// once, also when the descriptor was closed at the start. After `quiet_sigpipe`, output
/// for a reader that has gone counts as written.
pub struct Stdout;

impl Write for Stdout {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let written = DataOutput.write(bytes);
        if written.as_ref().is_err_and(stdio::quiet_pipe) {
            return Ok(bytes.len());
        }
        written
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// The status of a command that ends with `result`. An error is told on standard error as
/// `NAME: REASON`, in one write and with the bytes of the name as they are. If nobody can
/// read that, the status still says it.
pub fn finish(name: impl AsRef<std::ffi::OsStr>, result: io::Result<()>) -> ExitCode {
    let Err(error) = result else {
        return ExitCode::SUCCESS;
    };
    let reason = errno::reason(&error);
    let name = name.as_ref().as_encoded_bytes();
    let line = [name, b": ", reason.as_bytes(), b"\n"].concat();
    let _ = stderr().and_then(|mut messages| messages.write_all(&line));
    ExitCode::FAILURE
}

/// Kill every process of the group that `leader` started, as std can only kill one. A
/// group that has ended is no error. kill(2) gives the numbers 0 and 1 another meaning when
/// it takes them for a group, all of the caller's own group and all processes, so they are
/// refused here, like a number that no process can have.
pub fn kill_process_group(leader: u32) -> io::Result<()> {
    let Ok(group @ 2..) = i32::try_from(leader) else {
        return Err(io::ErrorKind::InvalidInput.into());
    };
    signal::kill(-group, signal::SIGKILL).or_else(|error| match error.raw_os_error() {
        Some(os::ESRCH) => Ok(()),
        _ => Err(error),
    })
}

/// Have reads and writes that would wait fail with `WouldBlock`. That holds for the open
/// file, so also for each descriptor that shares it, in other processes too.
pub fn nonblocking(fd: std::os::fd::BorrowedFd<'_>) -> io::Result<()> {
    change_status(fd, OpenFlags::NONBLOCK as i32, 0).map(drop)
}

/// flock(2) on a number, which may be closed.
fn lock_descriptor(fd: i32, operation: i32) -> io::Result<()> {
    #[cfg(target_os = "breenix")]
    {
        use libbreenix::syscall::{nr, raw};
        // SAFETY: flock(2) takes two integers and checks both. Std locks only
        // a File it owns.
        let result = unsafe { raw::syscall2(nr::FLOCK, fd as u64, operation as u64) } as i64;
        if result < 0 {
            return Err(io::Error::from_raw_os_error(-result as i32));
        }
    }
    #[cfg(not(target_os = "breenix"))]
    {
        extern "C" {
            fn flock(fd: i32, operation: i32) -> i32;
        }
        // SAFETY: flock(2) takes two integers and checks both. Std locks only
        // a File it owns.
        if unsafe { flock(fd, operation) } < 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

/// Lock an open file against all others that ask for its lock, or fail with `WouldBlock`
/// if one has it. The lock ends when the last descriptor of the open file is closed.
pub fn lock_exclusive(fd: std::os::fd::BorrowedFd<'_>) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    lock_descriptor(fd.as_raw_fd(), os::LOCK_EX | os::LOCK_NB)
}

/// What the kernel answers to a reboot(2) that cannot restart anything, because the magic
/// numbers are 0: -1 (EPERM) to a caller without the right to, and -22 (EINVAL) to others.
#[cfg(target_os = "breenix")]
pub fn reboot_probe() -> i64 {
    use libbreenix::syscall::{nr, raw};
    // SAFETY: with these magic numbers reboot(2) only fails, and it reads
    // nothing through the last argument. Std cannot restart the system.
    unsafe { raw::syscall4(nr::REBOOT, 0, 0, 0, 0) as i64 }
}

extern "C" {
    fn getuid() -> u32;
    fn geteuid() -> u32;
    fn getgid() -> u32;
    fn getegid() -> u32;
}

/// The real and the effective user ID.
pub fn user_ids() -> (u32, u32) {
    // SAFETY: getuid(2) and geteuid(2) only return an integer and cannot
    // fail. Std does not report the caller's IDs.
    unsafe { (getuid(), geteuid()) }
}

pub fn real_gid() -> u32 {
    // SAFETY: the call only returns an integer and cannot fail. Std does
    // not report the caller's IDs.
    unsafe { getgid() }
}

pub fn effective_gid() -> u32 {
    // SAFETY: the call only returns an integer and cannot fail. Std does
    // not report the caller's IDs.
    unsafe { getegid() }
}

/// The fcntl(2) commands that exchange one flag word.
#[derive(Clone, Copy)]
enum FlagWord {
    GetDescriptor = os::F_GETFD as isize,
    #[cfg(not(target_os = "breenix"))]
    SetDescriptor = os::abi::F_SETFD as isize,
    GetStatus = os::F_GETFL as isize,
    SetStatus = os::F_SETFL as isize,
    /// F_SETLEASE of fcntl(2), with the libc crate's number.
    #[cfg(target_os = "linux")]
    Lease = 1024,
}

/// Read or replace a flag word of a descriptor, which may be closed.
fn flag_word(fd: i32, command: FlagWord, value: i32) -> io::Result<i32> {
    extern "C" {
        fn fcntl(fd: i32, command: i32, ...) -> i32;
    }
    // Our own C library reads the argument as a 64-bit word.
    #[cfg(target_os = "breenix")]
    let value = value as u64;
    // SAFETY: a FlagWord command takes an integer or ignores it, not a pointer,
    // and fcntl(2) checks the number. Std has no descriptor flags.
    let result = unsafe { fcntl(fd, command as i32, value) };
    if result < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(result)
}

/// Whether the kernel says that nobody else has this regular file open, which counts a loop
/// device over it. That is when it gives a write lease on the file, which only its owner and
/// root can ask for, and which goes back at once. `false` proves nothing.
pub fn is_alone(file: &std::fs::File) -> bool {
    #[cfg(target_os = "linux")]
    {
        use std::os::fd::AsRawFd;
        // F_WRLCK and F_UNLCK, as fcntl(2) names them and the libc crate numbers them.
        let ask = |kind| flag_word(file.as_raw_fd(), FlagWord::Lease, kind);
        ask(1).is_ok() && ask(2).is_ok()
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = file;
        false
    }
}

/// Set and clear status flags of an open file, such as O_APPEND. The result
/// holds those it has afterward: a system may leave out one that it lacks.
pub fn change_status(
    fd: std::os::fd::BorrowedFd<'_>,
    set: i32,
    clear: i32,
) -> io::Result<i32> {
    use std::os::fd::AsRawFd;
    let fd = fd.as_raw_fd();
    let flags = flag_word(fd, FlagWord::GetStatus, 0)?;
    let wanted = flags & !clear | set;
    if wanted == flags {
        return Ok(flags);
    }
    flag_word(fd, FlagWord::SetStatus, wanted)?;
    flag_word(fd, FlagWord::GetStatus, 0)
}

/// The name that a watchdog driver gives its device: ioctl(2) WDIOC_GETSUPPORT, which
/// answers `struct watchdog_info` of the kernel's watchdog API: its options and the firmware
/// version, 32 bits each, and a name of 32 bytes.
pub fn watchdog_identity(device: std::os::fd::BorrowedFd<'_>) -> io::Result<Vec<u8>> {
    const GET_SUPPORT: usize = 0x8028_5700;
    let mut record = [0u32; 10];
    // SAFETY: the request writes the 40 bytes of the live record. Std has no such request.
    unsafe { calls::ioctl(device, GET_SUPPORT, record.as_mut_ptr() as usize) }?;
    let name = record[2..].iter().flat_map(|word| word.to_ne_bytes());
    Ok(name.take_while(|&byte| byte != 0).collect())
}

/// Keep every page that this process has, or will have, in memory: mlockall(2) with
/// MCL_CURRENT and MCL_FUTURE. macOS and FreeBSD answer ENOSYS here.
pub fn lock_memory() -> io::Result<()> {
    // SAFETY: the call takes a set of flags and no pointer. Std has no such call.
    unsafe { calls::call(calls::number::MLOCKALL, [3, 0, 0, 0, 0, 0]) }.map(drop)
}

/// Set the watchdog timeout and return the negotiated value, or feed it
/// when no timeout is supplied. Neither request is exposed by std.
pub fn watchdog_ioctl(fd: std::os::fd::BorrowedFd<'_>, timeout: Option<i32>) -> io::Result<i32> {
    use std::os::fd::AsRawFd;
    let mut seconds = timeout.unwrap_or_default();
    let request: u64 = if timeout.is_some() { 0xc0045706 } else { 0x80045705 };
    #[cfg(target_os = "breenix")]
    {
        use libbreenix::syscall::{nr, raw};
        // SAFETY: the descriptor is live, and both watchdog requests take
        // at most one writable int, retained until the syscall returns.
        let rc = unsafe {
            raw::syscall3(
                nr::IOCTL,
                fd.as_raw_fd() as u64,
                request,
                &mut seconds as *mut i32 as u64,
            )
        } as i64;
        if rc < 0 {
            return Err(io::Error::from_raw_os_error(-rc as i32));
        }
    }
    #[cfg(not(target_os = "breenix"))]
    {
        extern "C" {
            #[cfg(target_os = "linux")]
            fn ioctl(fd: i32, request: usize, ...) -> i32;
            #[cfg(not(target_os = "linux"))]
            fn ioctl(fd: i32, request: u64, ...) -> i32;
        }
        // SAFETY: the Linux watchdog API takes an int pointer. The file
        // and the pointed-to integer are live throughout the synchronous call.
        if unsafe { ioctl(fd.as_raw_fd(), request as _, &mut seconds as *mut i32) } < 0 {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(seconds)
}
