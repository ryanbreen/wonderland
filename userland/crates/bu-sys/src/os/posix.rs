//! Shared command edges on Linux, macOS, and FreeBSD. The C calls below use the
//! POSIX interfaces. Native records stay on this side of the boundary.
use super::abi;
use crate::Timespec;
use std::{
    ffi::{c_char, CStr, CString},
    fs::File,
    io::{self, IsTerminal, Read},
    os::{
        fd::{AsFd, AsRawFd, BorrowedFd},
        unix::{ffi::OsStrExt, process::CommandExt},
    },
    path::Path,
    process::Command,
};

#[cfg(not(target_os = "linux"))]
mod deferred;
mod directory;
mod filesystem;
pub(crate) mod flags;
pub(crate) mod jobs;
pub(crate) mod usage;
#[cfg(not(target_os = "linux"))]
pub use abi::device;
pub use directory::{directory_names, visit_directory, Directory, Entry};
#[cfg(target_os = "freebsd")]
pub(crate) use directory::{mode_held, own_held};
pub use filesystem::{fstatfs, statfs};
#[cfg(not(target_os = "linux"))]
pub use filesystem::{mount_target, mounts};
#[cfg(not(target_os = "linux"))]
pub mod terminal;
#[cfg(not(target_os = "linux"))]
pub use terminal::{set_terminal_attributes, terminal_attributes};
#[cfg(target_os = "macos")]
mod notifications;
#[cfg(not(target_os = "linux"))]
pub use deferred::*;
#[cfg(target_os = "macos")]
pub use notifications::wait_for_child;

/// FreeBSD discards default SIGCHLD even when blocked. Catch it before
/// scanning so an exit during the scan stays pending for sigtimedwait.
#[cfg(target_os = "freebsd")]
pub fn wait_for_child<T>(mut scan: impl FnMut() -> io::Result<Option<T>>) -> io::Result<T> {
    use signal::{sigaction, sigmask, Sigaction, Signal, SignalSet, SIGCHLD};
    let mut mask = SignalSet::default();
    mask.insert(Signal::CHLD);
    let old = mask.block()?;
    let mut prior = Sigaction::default();
    if let Err(e) = sigaction(SIGCHLD, Some(&Sigaction::counted()), Some(&mut prior)) {
        old.restore()?;
        return Err(e);
    }
    let result = loop {
        match scan() {
            Ok(Some(value)) => break Ok(value),
            Err(e) => break Err(e),
            Ok(None) => {}
        }
        if let Err(e) = launch::wait_signal(sigmask(SIGCHLD), None) {
            if e.kind() != io::ErrorKind::Interrupted {
                break Err(e);
            }
        }
    };
    let restored = sigaction(SIGCHLD, Some(&prior), None);
    old.restore()?;
    restored?;
    result
}
#[cfg(test)]
pub(crate) mod config_probes;
#[cfg(test)]
mod signal_probes;
use crate::configuration;
pub mod identity;
pub use identity::{find_group, find_owner, group_name, owner_name};
mod names;
#[cfg(target_os = "freebsd")]
pub use names::interface_traffic;
pub use names::{
    interface_addresses, network_interfaces, networks, resolve_family, resolve_host, set_hostname,
    system_fields,
};
pub(crate) mod credentials;
#[cfg(all(test, target_os = "macos"))]
mod mac_times;

extern "C" {
    #[link_name = "access"]
    fn path_access(path: *const c_char, mode: i32) -> i32;
    fn utimensat(dir: i32, path: *const c_char, times: *const abi::Time, flags: i32) -> i32;
    fn futimens(fd: i32, times: *const abi::Time) -> i32;
    // mkfifo(2), mknod(2), and umask(2). See node_mode.
    #[cfg(not(target_os = "linux"))]
    fn mkfifo(path: *const c_char, mode: abi::Mode) -> i32;
    fn mknod(path: *const c_char, mode: abi::Mode, device: abi::Device) -> i32;
    fn umask(mode: abi::Mode) -> abi::Mode;
    fn fchdir(fd: i32) -> i32;
    #[link_name = "isatty"]
    fn terminal_fd(fd: i32) -> i32;
    fn dup2(from: i32, to: i32) -> i32;
}

pub(crate) fn checked(result: i32) -> io::Result<()> {
    if result < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

pub(crate) fn kill(pid: i32, signal: i32) -> io::Result<()> {
    extern "C" {
        fn kill(pid: i32, signal: i32) -> i32;
    }
    // SAFETY: kill(2) takes two integers and checks both. Std can only kill
    // its own child.
    checked(unsafe { kill(pid, signal) })
}

pub fn random_bytes(buf: &mut [u8]) -> io::Result<usize> {
    // random(4). An interrupted or short read cannot become a partial seed.
    File::open("/dev/urandom")?.read_exact(buf)?;
    Ok(buf.len())
}

pub fn check_access(path: impl AsRef<[u8]>, mode: u32) -> io::Result<()> {
    let path = CString::new(path.as_ref())?;
    // SAFETY: access(2) only reads the terminated path, which outlives the
    // call. Std has no access check.
    checked(unsafe { path_access(path.as_ptr(), mode as i32) })
}

/// MetadataExt widens the signed dev_t of macOS. That form and a raw 32-bit
/// number are accepted, and a larger one is refused, not cut off.
#[cfg(target_os = "macos")]
fn native_device(device: u64) -> io::Result<abi::Device> {
    const EINVAL: i32 = 22;
    let native = device as abi::Device;
    if device != native as u64 && device != u64::from(native as u32) {
        return Err(io::Error::from_raw_os_error(EINVAL));
    }
    Ok(native)
}

pub fn make_node(path: &Path, mode: u32, device: u64) -> io::Result<()> {
    let path = CString::new(path.as_os_str().as_bytes())?;
    #[cfg(not(target_os = "linux"))]
    if mode & abi::S_IFMT == abi::S_IFIFO {
        // macOS reserves mknod for privileged callers even for a pipe.
        // SAFETY: mkfifo(2) only reads the terminated path, which outlives
        // the call. Std has only an unstable equivalent.
        return checked(unsafe { mkfifo(path.as_ptr(), (mode & 0o7777) as abi::Mode) });
    }
    #[cfg(target_os = "macos")]
    let device = native_device(device)?;
    // SAFETY: mknod(2) only reads the terminated path, which outlives the
    // call. Std cannot create special nodes.
    checked(unsafe { mknod(path.as_ptr(), mode as abi::Mode, device) })
}

/// Changes the process-wide mask. Use only in a single-threaded command.
pub fn replace_umask(mask: u32) -> u32 {
    // SAFETY: umask(2) takes one integer and cannot fail. Std has no file
    // mode mask.
    unsafe { umask((mask & 0o777) as abi::Mode) as u32 }
}

fn times([a, b]: [(i64, i64); 2]) -> [abi::Time; 2] {
    // touch's two marker values are outside the nanosecond range.
    // Keep NOW and OMIT atomic for path, link, and descriptor updates.
    [a, b].map(|(sec, nsec)| abi::Time {
        sec,
        nsec: match nsec {
            0x3fff_ffff => abi::UTIME_NOW,
            0x3fff_fffe => abi::UTIME_OMIT,
            value => value,
        },
    })
}

fn set_times(dir: i32, path: &CStr, values: [abi::Time; 2], no_follow: bool) -> io::Result<()> {
    let flags = if no_follow {
        abi::AT_SYMLINK_NOFOLLOW
    } else {
        0
    };
    // SAFETY: utimensat(2) only reads the terminated name and two native
    // timestamps, which outlive the call. Std sets times only through an
    // open file, and without the two markers.
    checked(unsafe { utimensat(dir, path.as_ptr(), values.as_ptr(), flags) })
}

pub fn set_file_times(
    path: &Path,
    accessed: (i64, i64),
    modified: (i64, i64),
    no_follow: bool,
) -> io::Result<()> {
    let path = CString::new(path.as_os_str().as_bytes())?;
    set_times(abi::AT_FDCWD, &path, times([accessed, modified]), no_follow)
}

pub fn set_link_times_at(dir: BorrowedFd<'_>, path: &CStr, time: Timespec) -> io::Result<()> {
    set_times(
        dir.as_raw_fd(),
        path,
        times([(time.tv_sec, time.tv_nsec); 2]),
        true,
    )
}

/// Wait until a file is on its device: its data alone, or its attributes too.
/// macOS flushes the cache of the disk that holds a file with F_FULLFSYNC,
/// which std uses, and the cache of a disk that is the file itself with
/// DKIOCSYNCHRONIZECACHE.
pub fn sync_file(file: &std::fs::File, data: bool) -> io::Result<()> {
    let result = if data { file.sync_data() } else { file.sync_all() };
    #[cfg(target_os = "macos")]
    if let Err(e) = &result {
        const EINVAL: i32 = 22;
        const EACCES: i32 = 13;
        const ENODEV: i32 = 19;
        const ENOTTY: i32 = 25;
        const ENOTSUP: i32 = 45;
        // _IO('d', 22), from sys/disk.h.
        const DKIOCSYNCHRONIZECACHE: u64 = 0x2000_6416;
        extern "C" {
            fn fsync(fd: i32) -> i32;
            fn ioctl(fd: i32, request: u64, ...) -> i32;
        }
        if !matches!(e.raw_os_error(), Some(EINVAL | ENODEV | ENOTTY | ENOTSUP)) {
            return result;
        }
        use std::os::unix::fs::FileTypeExt;
        let kind = file.metadata()?.file_type();
        // SAFETY: fsync(2) only reads the open descriptor.
        checked(unsafe { fsync(file.as_raw_fd()) })?;
        if !kind.is_block_device() && !kind.is_char_device() {
            return Ok(());
        }
        // SAFETY: this request takes no third argument.
        let flushed = checked(unsafe { ioctl(file.as_raw_fd(), DKIOCSYNCHRONIZECACHE) });
        return match flushed.as_ref().err().and_then(io::Error::raw_os_error) {
            // A disk without a cache has nothing to flush, and only a
            // descriptor that can write may flush one. fsync(2) has given the
            // disk its data in both cases.
            Some(ENOTSUP | EACCES) => Ok(()),
            // A device that is no disk cannot be synced, as on Linux.
            Some(ENOTTY | ENODEV) => Err(io::Error::from_raw_os_error(EINVAL)),
            _ => flushed,
        };
    }
    result
}

/// Put a message in the system's log with syslog(3), which macOS documents as
/// the way there and which reports no failure. The body keeps its bytes up to
/// a NUL, which becomes a space.
#[cfg(target_os = "macos")]
pub fn system_log(priority: u8, tag: &[u8], body: &[u8]) {
    use std::{ffi::c_char, sync::Mutex};
    extern "C" {
        fn openlog(ident: *const c_char, options: i32, facility: i32);
        fn syslog(priority: i32, format: *const c_char, ...);
        fn closelog();
    }
    // The library keeps the address of the tag, and no document says that
    // closelog(3) forgets it. So the tag stays here until the next openlog(3)
    // has replaced it.
    static LOG: Mutex<Option<CString>> = Mutex::new(None);
    let text = |bytes: &[u8]| {
        let bytes: Vec<u8> = bytes.iter().map(|&b| if b == 0 { b' ' } else { b }).collect();
        CString::new(bytes).unwrap_or_default()
    };
    let (tag, body) = (text(tag), text(body));
    let mut kept = LOG.lock().unwrap_or_else(|e| e.into_inner());
    // SAFETY: openlog(3) keeps the tag, and LOG keeps it live until the next
    // one has taken its place. syslog(3) reads the terminated format, and its
    // %s the terminated body.
    unsafe {
        openlog(tag.as_ptr(), 0, 8);
        syslog(priority.into(), c"%s".as_ptr(), body.as_ptr());
        closelog();
    }
    *kept = Some(tag);
}

// sync(2) has no arguments and returns void on the three hosts.
pub fn sync_storage() {
    extern "C" {
        fn sync();
    }
    // SAFETY: sync(2) takes no arguments and cannot fail. Std syncs only one
    // file.
    unsafe { sync() }
}

/// Flush the file system that holds an open file. macOS and FreeBSD lack
/// syncfs(2), so there this is sync(2).
pub fn sync_filesystem(file: BorrowedFd<'_>) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    {
        extern "C" {
            fn syncfs(fd: i32) -> i32;
        }
        // SAFETY: syncfs(2) only reads the open descriptor. Std syncs only
        // one file.
        checked(unsafe { syncfs(file.as_raw_fd()) })
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = file;
        sync_storage();
        Ok(())
    }
}

pub fn set_clock_time(clock: u32, stamp: &Timespec) -> io::Result<()> {
    extern "C" {
        fn clock_settime(id: i32, time: *const abi::Time) -> i32;
    }
    // Map public key 0 to realtime. Other clock IDs are host-specific.
    if clock != 0 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    let time = abi::Time {
        sec: stamp.tv_sec,
        nsec: stamp.tv_nsec,
    };
    // SAFETY: clock_settime(2) only reads the live native timestamp. Std
    // cannot set a clock.
    checked(unsafe { clock_settime(abi::CLOCK_REALTIME, &time) })
}

pub fn processor_count(all: bool) -> usize {
    if all {
        if let Ok(Some(count @ 1..)) = configuration::system(83) {
            return count as usize;
        }
    }
    std::thread::available_parallelism().map_or(1, usize::from)
}

pub mod datetime {
    use super::*;
    pub fn resolution() -> io::Result<Timespec> {
        extern "C" {
            fn clock_getres(id: i32, time: *mut abi::Time) -> i32;
        }
        let mut time = abi::Time { sec: 0, nsec: 0 };
        // SAFETY: clock_getres(2) writes one native timestamp to the
        // exclusive record. Std does not report a clock's resolution.
        checked(unsafe { clock_getres(abi::CLOCK_REALTIME, &mut time) })?;
        Ok(Timespec {
            tv_sec: time.sec,
            tv_nsec: time.nsec,
        })
    }

    pub fn set_fd_times(fd: i32, accessed: (i64, i64), modified: (i64, i64)) -> io::Result<()> {
        let values = times([accessed, modified]);
        // SAFETY: futimens(2) checks the number and only reads two live
        // native timestamps. Std's set_times lacks the two markers.
        checked(unsafe { futimens(fd, values.as_ptr()) })
    }
}

pub fn isatty(fd: BorrowedFd<'_>) -> bool {
    fd.is_terminal()
}
pub fn isatty_fd(fd: u32) -> bool {
    // SAFETY: isatty(3) takes one integer and checks it. Std asks only about
    // a descriptor it can borrow, and this one may be closed.
    unsafe { terminal_fd(fd as i32) == 1 }
}

/// Host load averages without requiring a procfs mount.
pub fn load_averages() -> io::Result<[f64; 3]> {
    extern "C" {
        fn getloadavg(load: *mut f64, count: i32) -> i32;
    }
    let mut load = [0.; 3];
    // SAFETY: getloadavg(3) writes at most count doubles into this array.
    if unsafe { getloadavg(load.as_mut_ptr(), 3) } == 3 {
        Ok(load)
    } else {
        Err(io::Error::other("load averages unavailable"))
    }
}

pub fn wait_interval(ns: u64) -> io::Result<()> {
    std::thread::sleep(std::time::Duration::from_nanos(ns));
    Ok(())
}
pub fn process_gone(pid: i32) -> bool {
    kill(pid, 0).is_err_and(|e| e.raw_os_error() == Some(abi::ESRCH))
}

/// Where the next data or the next hole begins. lseek(2) reports ENXIO when no more data
/// follows the requested offset.
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
pub fn seek_extent(file: &std::fs::File, start: u64, hole: bool) -> io::Result<Option<u64>> {
    use std::os::fd::AsRawFd;
    extern "C" {
        fn lseek(fd: i32, offset: i64, whence: i32) -> i64;
    }
    let offset = i64::try_from(start).map_err(|_| io::ErrorKind::InvalidInput)?;
    let whence = if hole { abi::SEEK_HOLE } else { abi::SEEK_DATA };
    // SAFETY: lseek(2) takes the number of a live descriptor and two
    // integers. Std cannot seek to data or a hole.
    let position = unsafe { lseek(file.as_raw_fd(), offset, whence) };
    if position >= 0 {
        return Ok(Some(position as u64));
    }
    let error = io::Error::last_os_error();
    if !hole && error.raw_os_error() == Some(abi::ENXIO) {
        Ok(None)
    } else {
        Err(error)
    }
}

pub fn change_directory(dir: BorrowedFd<'_>) -> io::Result<()> {
    // SAFETY: fchdir(2) takes the number of a live descriptor. Std changes
    // directory only by path, which a rename can redirect.
    checked(unsafe { fchdir(dir.as_raw_fd()) })
}
pub fn child_directory(cmd: &mut Command, dir: File) {
    // SAFETY: the callback owns the open directory and calls only fchdir(2),
    // which is async-signal-safe. Std's current_dir takes a path, which a
    // rename can redirect.
    unsafe { cmd.pre_exec(move || change_directory(dir.as_fd())) };
}

pub fn errno_name(error: &io::Error) -> String {
    // The signal and clock diagnostics keep symbolic names for OS errors.
    match error.raw_os_error() {
        Some(abi::EPERM) => "EPERM".into(),
        Some(_) if error.kind() == io::ErrorKind::InvalidInput => "EINVAL".into(),
        _ => error.to_string(),
    }
}

#[cfg(not(target_os = "linux"))]
pub mod process {
    use super::*;
    pub fn kill(pid: i32, signal: i32) -> io::Result<()> {
        super::kill(pid, signal)
    }
    pub use super::jobs::{
        flock, getpriority, reap, setpriority, Scope, Usage, LOCK_EX, LOCK_NB, LOCK_SH, LOCK_UN,
    };
    #[cfg(target_os = "macos")]
    pub use super::terminal::terminal_pair;

    #[cfg(target_os = "freebsd")]
    pub fn terminal_pair() -> io::Result<(File, File)> {
        use std::os::fd::FromRawFd;
        // FreeBSD openpty(3), terminal_pair. Null optional arguments avoid
        // a shared name buffer and require no native termios layout.
        #[link(name = "util")]
        extern "C" {
            fn openpty(
                master: *mut i32,
                slave: *mut i32,
                name: *mut c_char,
                attrs: *const std::ffi::c_void,
                size: *const std::ffi::c_void,
            ) -> i32;
        }
        let (mut master, mut slave) = (-1, -1);
        // SAFETY: openpty(3) writes two numbers to separate locals, and the
        // null pointers omit the optional arguments. Std has no terminals.
        checked(unsafe {
            openpty(
                &mut master,
                &mut slave,
                std::ptr::null_mut(),
                std::ptr::null(),
                std::ptr::null(),
            )
        })?;
        // SAFETY: the call succeeded, so both are new descriptors with no other
        // owner. Std takes ownership only through this call.
        let (master, slave) = unsafe { (File::from_raw_fd(master), File::from_raw_fd(slave)) };
        // Return close-on-exec duplicates.
        Ok((master.try_clone()?, slave.try_clone()?))
    }
    pub fn setsid() -> io::Result<u64> {
        extern "C" {
            fn setsid() -> i32;
        }
        // SAFETY: setsid(2) only returns an integer. Std cannot start a
        // session in the running process.
        let sid = unsafe { setsid() };
        checked(sid)?;
        Ok(sid as u64)
    }
    pub use super::credentials::*;
}

pub mod launch {
    #[cfg(target_os = "linux")]
    pub use super::abi::{
        signals::wait_signal,
        tty::{controlling_stdout, session},
    };
    pub use super::jobs::{inherit, monitor};
    use super::*;

    pub fn redirect(from: &impl AsFd, to: u32) -> io::Result<()> {
        // A higher number could belong to a File elsewhere in the process.
        if to > 2 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        // SAFETY: dup2(2) takes a live descriptor and a standard stream, which
        // std keeps open. Std cannot replace an open descriptor.
        checked(unsafe { dup2(from.as_fd().as_raw_fd(), to as i32) })?;
        crate::stdio::opened(to);
        Ok(())
    }
    pub fn lock_number(number: i32, op: i32) -> io::Result<()> {
        let result = crate::lock_descriptor(number, op);
        #[cfg(target_os = "macos")]
        if op & !abi::LOCK_NB == abi::LOCK_UN
            && result
                .as_ref()
                .is_err_and(|e| e.raw_os_error() == Some(abi::ENOTSUP))
            && abi::is_pipe(number)
        {
            // A pipe cannot hold an advisory lock on macOS. Releasing
            // an absent lock is idempotent. Acquisition still fails.
            return Ok(());
        }
        result
    }
    pub fn ignore_hangup() -> io::Result<()> {
        use crate::signal::{sigaction, Sigaction, SIGHUP};
        sigaction(SIGHUP, Some(&Sigaction::ignore()), None)
    }
    pub use crate::pager::{ordinary, share_descriptor, spawn_shielded, with_pager_signals};
    pub fn group_leader() -> io::Result<bool> {
        Ok(crate::shell::own_group() as u32 == std::process::id())
    }
    #[cfg(not(target_os = "linux"))]
    pub fn session(ctty: bool) -> io::Result<()> {
        process::setsid()?;
        if ctty {
            terminal::controlling(0)?;
        }
        Ok(())
    }
    pub fn new_session(cmd: &mut Command, ctty: bool) {
        // SAFETY: the callback owns a bool and makes only the setsid and ioctl
        // system calls, so it neither allocates nor takes a lock after the
        // fork. Std can start a child's group but not its session.
        unsafe { cmd.pre_exec(move || session(ctty)) };
    }
    /// Make the child's working directory its root directory before exec
    /// (chroot(2)), so the program and the paths it opens resolve inside that
    /// tree. Set the working directory with `Command::current_dir`, which std
    /// applies first. Needs a privileged parent.
    pub fn root_at_working_dir(cmd: &mut Command) {
        // SAFETY: the callback captures no state and makes one chroot system
        // call on a one-byte path, which std converts on the stack, so it
        // neither allocates nor takes a lock after the fork. Std has no hook
        // between fork and exec without unsafe.
        unsafe { cmd.pre_exec(|| super::credentials::chroot(c".")) };
    }
    #[cfg(target_os = "freebsd")]
    pub use super::abi::signals::wait_signal;
    #[cfg(target_os = "macos")]
    pub use super::notifications::wait_signal;
    #[cfg(not(target_os = "linux"))]
    pub fn controlling_stdout(cmd: &mut Command) {
        // SAFETY: the callback captures no state and makes one ioctl system
        // call, so it neither allocates nor takes a lock after the fork. Std
        // cannot set a child's terminal.
        unsafe { cmd.pre_exec(|| terminal::controlling(1)) };
    }
}
