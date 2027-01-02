//! The system calls a session program makes once it has authenticated someone:
//! the caller's identity, the change to the account's, the controlling
//! terminal and its foreground group, and the console's switch lock. The
//! policy around them lives in bu-login. Interfaces follow POSIX.1-2024 and the
//! Linux man pages (setresuid(2), setgroups(2), ioctl_tty(2), ioctl_vt(2),
//! vhangup(2), close_range(2)); Breenix provides the same calls through
//! libbreenix.
use std::{
    fs::File,
    io::{self, Read, Write},
    os::fd::{AsRawFd, BorrowedFd},
    time::Duration,
};

/// A password in memory, overwritten when dropped.
pub struct Secret(pub Vec<u8>);
impl Drop for Secret {
    fn drop(&mut self) {
        crate::wipe(&mut self.0);
    }
}

/// Take the variable NAME out of the environment, for a password in it: no program that this one starts later gets
/// it, and nothing of it is left where it was. A program does that at its start.
pub fn take_variable(name: &std::ffi::CStr) -> Option<Secret> {
    use std::ffi::{c_char, CStr, OsStr};
    extern "C" {
        fn getenv(name: *const c_char) -> *mut c_char;
    }
    // SAFETY: getenv(3) gives null, or a terminated string in the environment, which is memory of this process that it
    // can write. The bytes ahead of the end are changed and not their number. A program changes its environment before
    // it starts another thread, not while.
    let secret = unsafe {
        let value = getenv(name.as_ptr());
        if value.is_null() {
            return None;
        }
        let size = CStr::from_ptr(value).to_bytes().len();
        let bytes = std::slice::from_raw_parts_mut(value.cast::<u8>(), size);
        let secret = Secret(bytes.to_vec());
        crate::wipe(bytes);
        secret
    };
    std::env::remove_var::<&OsStr>(std::os::unix::ffi::OsStrExt::from_bytes(name.to_bytes()));
    Some(secret)
}

/// The longest password read, in bytes.
pub const MAX_PASSWORD: usize = 1024;

/// The caller's real user ID.
pub fn real_uid() -> u32 {
    imp::real_uid()
}

static CALLER: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
/// Take root's real user ID, for a set-user-ID program that is about to do something that its
/// caller must not stop in the middle: a process gets signals from whoever has its real ID, and
/// SIGSTOP and SIGKILL cannot be blocked. `caller_uid` still tells whose the call is. The terminal
/// can still stop the program, and SIGCONT comes through from the same session.
pub fn become_root() -> io::Result<()> {
    CALLER.get_or_init(real_uid);
    Ok(crate::process::setuid(0)?)
}
/// The real user ID, or the one that there was before `become_root`.
pub fn caller_uid() -> u32 {
    CALLER.get().copied().unwrap_or_else(real_uid)
}

/// The caller's supplementary groups in the kernel's order. On macOS the
/// first is the effective group.
#[cfg(any(target_os = "macos", target_os = "freebsd"))]
pub(crate) fn ordered_groups() -> Vec<u32> {
    imp::groups()
}
/// The real, effective, and saved user IDs, or group IDs, of this process.
#[cfg(target_os = "freebsd")]
pub(crate) fn own_ids(group: bool) -> io::Result<[u32; 3]> {
    imp::own_ids(group)
}

/// The caller's supplementary groups, sorted, without repeats.
pub fn groups() -> Vec<u32> {
    let mut list = imp::groups();
    list.sort_unstable();
    list.dedup();
    list
}

/// Take the account's supplementary groups, then its group IDs, then its user
/// IDs, and read each back. For a target other than root, regaining uid 0 must
/// then fail. `name` names the account in the error, and to macOS when the
/// account has more groups than its kernel holds.
pub fn take_identity(name: &str, uid: u32, gid: u32, list: &[u32]) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    imp::set_ids(name, uid, gid, list).map_err(|e| e.to_string())?;
    #[cfg(not(target_os = "macos"))]
    imp::set_ids(uid, gid, list).map_err(|e| e.to_string())?;
    let mut wanted = list.to_vec();
    wanted.sort_unstable();
    wanted.dedup();
    let held = groups();
    // The kernel of macOS then has some of the groups, and asks for the others.
    let part = cfg!(target_os = "macos") && held.len() < wanted.len();
    let taken = held == wanted || part && held.contains(&gid) && held.iter().all(|id| wanted.contains(id));
    if !imp::ids_are(uid, gid) || !taken {
        return Err(format!("credentials differ after becoming {name}"));
    }
    if uid != 0 && imp::regain_root() {
        return Err(format!("{name} could take uid 0 back"));
    }
    Ok(())
}

/// Read a password from the terminal on `fd` with the echo off, after writing
/// `prompt` there. Input ends at a newline; at most `MAX_PASSWORD` bytes.
pub fn read_password(fd: BorrowedFd<'_>, prompt: impl AsRef<[u8]>) -> Result<Secret, String> {
    use crate::terminal::{lflag, TCSAFLUSH, TCSANOW};
    let failed = |e: io::Error| format!("terminal: {e}");
    let saved = crate::terminal_attributes(fd).map_err(failed)?;
    // Copy the descriptor before echo goes off, so no failure after that
    // returns with it off.
    let mut file = File::from(fd.try_clone_to_owned().map_err(|e| e.to_string())?);
    let mut hidden = saved;
    hidden.c_lflag &= !(lflag::ECHO | lflag::ECHONL);
    crate::set_terminal_attributes(fd, TCSAFLUSH, &hidden).map_err(failed)?;
    let _ = file.write_all(prompt.as_ref());
    // The whole buffer exists up front: growing it would leave a copy of the
    // password in freed memory.
    let mut secret = Secret(Vec::with_capacity(MAX_PASSWORD));
    let result = loop {
        let mut byte = [0u8];
        match file.read(&mut byte) {
            Ok(0) => break Err("password input ended".to_string()),
            Ok(_) if byte[0] == b'\n' || byte[0] == b'\r' => break Ok(()),
            Ok(_) if byte[0] == 0 || secret.0.len() == MAX_PASSWORD => {
                break Err("password input invalid".to_string())
            }
            Ok(_) => secret.0.push(byte[0]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => break Err(format!("read password: {e}")),
        }
    };
    let _ = crate::set_terminal_attributes(fd, TCSANOW, &saved);
    let _ = file.write_all(b"\n");
    result.map(|()| secret)
}

/// Make the terminal on `fd` the caller's controlling terminal (TIOCSCTTY).
/// The caller leads a session without a controlling terminal.
pub fn set_controlling_terminal(fd: BorrowedFd<'_>) -> io::Result<()> {
    imp::set_controlling_terminal(fd.as_raw_fd())
}
/// The same for root, who gets the terminal also from another session. That one gets no signal.
/// A system without such a request refuses it as above.
pub fn take_over_terminal(fd: BorrowedFd<'_>) -> io::Result<()> {
    imp::take_over_terminal(fd.as_raw_fd())
}
/// Give up the caller's controlling terminal, which `fd` is (TIOCNOTTY). From the leader of a
/// session this is for the whole session, and the foreground group gets SIGHUP and SIGCONT. A host
/// where no program of ours does that reports `Unsupported`.
pub fn give_up_terminal(fd: BorrowedFd<'_>) -> io::Result<()> {
    imp::give_up_terminal(fd.as_raw_fd())
}

/// The foreground process group of the terminal on `fd`.
pub fn foreground_group(fd: BorrowedFd<'_>) -> io::Result<i32> {
    imp::foreground_group(fd.as_raw_fd())
}

/// Make `group` the foreground process group of the terminal on `fd`.
pub fn set_foreground_group(fd: BorrowedFd<'_>, group: i32) -> io::Result<()> {
    imp::set_foreground_group(fd.as_raw_fd(), group)
}

/// Revoke the controlling terminal from each open file description on it,
/// the caller's own included (vhangup). Root only. A host without the call
/// reports `Unsupported`.
pub fn hang_up() -> io::Result<()> {
    imp::hang_up()
}

/// Breenix's console input-provenance report: begin a window (0), report a
/// refused authentication (1), or an accepted one (2). Only Breenix's console
/// has it; elsewhere the call does no work.
pub fn console_input_proof(fd: BorrowedFd<'_>, action: i32) -> io::Result<()> {
    imp::console_input_proof(fd.as_raw_fd(), action)
}

/// What `wait_ready` waits for on one descriptor, and what it found.
pub struct Ready<'a> {
    pub fd: BorrowedFd<'a>,
    pub read: bool,
    pub write: bool,
    /// Set by `wait_ready`: the descriptor is ready, has hung up, or failed.
    pub ready: bool,
}
impl<'a> Ready<'a> {
    pub fn new(fd: BorrowedFd<'a>, read: bool, write: bool) -> Self {
        Self {
            fd,
            read,
            write,
            ready: false,
        }
    }
}

/// Wait until one of `fds` is ready or `timeout` passes (no timeout waits for
/// ever), as poll(2) does. Returns how many are ready. A signal ends the
/// wait with `Interrupted`.
pub fn wait_ready(fds: &mut [Ready<'_>], timeout: Option<Duration>) -> io::Result<usize> {
    imp::wait_ready(fds, timeout)
}

/// Close each open descriptor from `lowest` up, so that a command gets only the
/// standard streams.
///
/// Nothing may use an `OwnedFd`, `File`, or other std handle of a closed number
/// afterwards, or drop it once another file has the number. Neither the compiler
/// nor this function checks that.
pub fn close_from(lowest: u32) -> io::Result<()> {
    imp::close_from(lowest)
}

/// The virtual console requests of ioctl_vt(2) that vlock makes. Only Breenix
/// and Linux have virtual consoles; elsewhere each reports `Unsupported`.
pub mod console {
    use crate::console;
    use std::{fs::File, io};

    /// The highest console number vlock works with.
    pub const LAST: u8 = 8;

    /// Elsewhere no descriptor is asked.
    fn supported() -> io::Result<()> {
        if cfg!(any(target_os = "breenix", target_os = "linux")) {
            return Ok(());
        }
        Err(io::ErrorKind::Unsupported.into())
    }
    /// The active console, and the bit mask of consoles in use (VT_GETSTATE).
    pub fn state(fd: &File) -> io::Result<(u8, u16)> {
        supported()?;
        console::state(fd).map(|state| (state.active as u8, state.mask))
    }
    /// The first console nobody has open (VT_OPENQRY).
    pub fn free(fd: &File) -> io::Result<Option<u8>> {
        supported()?;
        let n = console::free(fd)?;
        Ok(u8::try_from(n).ok().filter(|n| (1..=LAST).contains(n)))
    }
    /// Show console `n` and wait until it is shown (VT_ACTIVATE, VT_WAITACTIVE).
    pub fn switch(fd: &File, n: u8) -> io::Result<()> {
        supported()?;
        console::activate(fd, n.into())?;
        console::wait_active(fd, n.into())
    }
    /// Turn console switching off, or on again (VT_LOCKSWITCH, VT_UNLOCKSWITCH).
    pub fn lock_switch(fd: &File, lock: bool) -> io::Result<()> {
        supported()?;
        console::lock_switch(fd, lock)
    }
    /// Free console `n` (VT_DISALLOCATE).
    pub fn release(fd: &File, n: u8) -> io::Result<()> {
        supported()?;
        console::release(fd, n.into())
    }
}

#[cfg(target_os = "breenix")]
mod imp {
    use super::Ready;
    use libbreenix::{accounts::session, error::Error, types::Fd};
    use std::{io, time::Duration};

    fn os(Error::Os(errno): Error) -> io::Error {
        io::Error::from_raw_os_error(errno as i32)
    }
    fn fd(raw: i32) -> Fd {
        Fd::from_raw(raw as u64)
    }
    pub fn real_uid() -> u32 {
        session::real_uid()
    }
    pub fn groups() -> Vec<u32> {
        session::groups()
    }
    pub fn set_ids(uid: u32, gid: u32, list: &[u32]) -> io::Result<()> {
        let account = libbreenix::accounts::Account {
            name: String::new(),
            uid,
            gid,
            gecos: String::new(),
            home: String::new(),
            shell: String::new(),
            groups: list.to_vec(),
        };
        // libbreenix reads each ID back and refuses a regained uid 0 itself.
        session::take_identity(&account).map_err(io::Error::other)
    }
    pub fn ids_are(_: u32, _: u32) -> bool {
        true
    }
    pub fn regain_root() -> bool {
        false
    }
    pub fn set_controlling_terminal(raw: i32) -> io::Result<()> {
        libbreenix::termios::set_controlling_terminal(fd(raw)).map_err(os)
    }
    fn request(raw: i32, number: u64, argument: u64) -> io::Result<()> {
        use libbreenix::syscall::{nr, raw};
        // SAFETY: both requests of the callers take an integer, not a pointer.
        let result = unsafe { raw::syscall3(nr::IOCTL, raw as u64, number, argument) };
        Error::from_syscall(result as i64).map(drop).map_err(os)
    }
    pub fn take_over_terminal(raw: i32) -> io::Result<()> {
        request(raw, libbreenix::termios::request::TIOCSCTTY, 1)
    }
    pub fn give_up_terminal(raw: i32) -> io::Result<()> {
        const TIOCNOTTY: u64 = 0x5422;
        request(raw, TIOCNOTTY, 0)
    }
    pub fn foreground_group(raw: i32) -> io::Result<i32> {
        libbreenix::termios::tcgetpgrp(fd(raw)).map_err(os)
    }
    pub fn set_foreground_group(raw: i32, group: i32) -> io::Result<()> {
        libbreenix::termios::tcsetpgrp(fd(raw), group).map_err(os)
    }
    pub fn hang_up() -> io::Result<()> {
        libbreenix::termios::vhangup().map_err(os)
    }
    pub fn console_input_proof(raw: i32, action: i32) -> io::Result<()> {
        libbreenix::termios::console_input_proof(fd(raw), action).map_err(os)
    }
    pub fn wait_ready(fds: &mut [Ready<'_>], timeout: Option<Duration>) -> io::Result<usize> {
        use libbreenix::io::{
            poll_events::{POLLIN, POLLOUT},
            poll_ns, PollFd,
        };
        use std::os::fd::AsRawFd;
        let mut list: Vec<PollFd> = fds
            .iter()
            .map(|r| {
                let events = if r.read { POLLIN } else { 0 } | if r.write { POLLOUT } else { 0 };
                PollFd::new(fd(r.fd.as_raw_fd()), events)
            })
            .collect();
        let ns = timeout.map(|t| u64::try_from(t.as_nanos()).unwrap_or(u64::MAX));
        let count = poll_ns(&mut list, ns).map_err(os)?;
        for (r, p) in fds.iter_mut().zip(&list) {
            r.ready = p.revents != 0;
        }
        Ok(count as usize)
    }
    pub fn close_from(lowest: u32) -> io::Result<()> {
        libbreenix::io::close_range(lowest, u32::MAX).map_err(os)
    }
}

#[cfg(not(target_os = "breenix"))]
mod imp {
    use super::Ready;
    use crate::numbers;
    use std::{io, os::fd::AsRawFd, time::Duration};

    // The request and count types match the other declarations in this crate.
    #[cfg(target_os = "linux")]
    type Request = usize;
    #[cfg(not(target_os = "linux"))]
    type Request = u64;
    #[cfg(target_os = "linux")]
    type Count = usize;
    #[cfg(not(target_os = "linux"))]
    type Count = u32;
    extern "C" {
        fn getgroups(size: i32, list: *mut u32) -> i32;
        fn ioctl(fd: i32, request: Request, ...) -> i32;
        fn poll(fds: *mut PollFd, count: Count, timeout: i32) -> i32;
    }
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    extern "C" {
        fn getresuid(r: *mut u32, e: *mut u32, s: *mut u32) -> i32;
        fn getresgid(r: *mut u32, e: *mut u32, s: *mut u32) -> i32;
    }

    /// struct pollfd from poll(2), one layout on the hosts this file builds for.
    #[repr(C)]
    struct PollFd {
        fd: i32,
        events: i16,
        revents: i16,
    }
    const POLLIN: i16 = 0x1;
    const POLLOUT: i16 = 0x4;

    #[cfg(target_os = "linux")]
    const TIOCSCTTY: Request = 0x540e;
    // _IO('t', 97) in sys/ttycom.h.
    #[cfg(any(target_os = "macos", target_os = "freebsd"))]
    const TIOCSCTTY: Request = 0x2000_7461;

    fn checked(rc: i32) -> io::Result<i32> {
        if rc < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(rc)
        }
    }

    pub fn real_uid() -> u32 {
        numbers::getuid()
    }
    pub fn groups() -> Vec<u32> {
        let mut list = vec![0u32; 1024];
        // SAFETY: getgroups(2) writes at most `size` IDs into the buffer.
        let n = unsafe { getgroups(list.len() as i32, list.as_mut_ptr()) };
        list.truncate(n.max(0) as usize);
        list
    }

    #[cfg(target_os = "linux")]
    fn set_groups(list: &[u32]) -> io::Result<()> {
        extern "C" {
            fn setgroups(size: usize, list: *const u32) -> i32;
        }
        // SAFETY: setgroups(2) reads `size` IDs from the live slice.
        checked(unsafe { setgroups(list.len(), list.as_ptr()) }).map(drop)
    }
    #[cfg(not(target_os = "linux"))]
    fn set_groups(list: &[u32]) -> io::Result<()> {
        extern "C" {
            fn setgroups(size: i32, list: *const u32) -> i32;
        }
        let size = i32::try_from(list.len()).map_err(|_| io::ErrorKind::InvalidInput)?;
        // SAFETY: setgroups(2) reads `size` IDs from the live slice.
        checked(unsafe { setgroups(size, list.as_ptr()) }).map(drop)
    }

    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    pub fn set_ids(uid: u32, gid: u32, list: &[u32]) -> io::Result<()> {
        set_groups(list)?;
        checked(numbers::setresgid(gid, gid, gid))?;
        checked(numbers::setresuid(uid, uid, uid)).map(drop)
    }
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    pub fn own_ids(group: bool) -> io::Result<[u32; 3]> {
        let mut v = [u32::MAX; 3];
        let get = if group { getresgid } else { getresuid };
        // SAFETY: getresuid(2) and getresgid(2) write one ID through each of the three
        // distinct live pointers.
        checked(unsafe { get(&mut v[0], &mut v[1], &mut v[2]) })?;
        Ok(v)
    }
    #[cfg(any(target_os = "linux", target_os = "freebsd"))]
    pub fn ids_are(uid: u32, gid: u32) -> bool {
        own_ids(false).is_ok_and(|ids| ids == [uid; 3]) && own_ids(true).is_ok_and(|ids| ids == [gid; 3])
    }

    // macOS has no setresuid(2). For a process whose effective user is root,
    // setgid(2) and setuid(2) set the real, effective, and saved IDs.
    #[cfg(target_os = "macos")]
    pub fn set_ids(name: &str, uid: u32, gid: u32, list: &[u32]) -> io::Result<()> {
        if list.len() > crate::os::posix::identity::credential_limit()? {
            crate::process::take_account_groups(name.as_bytes(), gid, list)?;
        } else {
            set_groups(list)?;
        }
        checked(numbers::setgid(gid))?;
        checked(numbers::setuid(uid)).map(drop)
    }
    #[cfg(target_os = "macos")]
    pub fn ids_are(uid: u32, gid: u32) -> bool {
        [numbers::getuid(), numbers::geteuid()] == [uid; 2]
            && [numbers::getgid(), numbers::getegid()] == [gid; 2]
    }

    pub fn regain_root() -> bool {
        // It succeeds only when the process may still become root, which is the
        // failure being checked.
        numbers::setuid(0) == 0
    }

    pub fn set_controlling_terminal(fd: i32) -> io::Result<()> {
        // SAFETY: TIOCSCTTY takes an integer, not a pointer.
        checked(unsafe { ioctl(fd, TIOCSCTTY, 0i32) }).map(drop)
    }
    pub fn take_over_terminal(fd: i32) -> io::Result<()> {
        // SAFETY: TIOCSCTTY takes an integer, not a pointer. The BSDs take no notice of it.
        checked(unsafe { ioctl(fd, TIOCSCTTY, 1i32) }).map(drop)
    }
    #[cfg(target_os = "linux")]
    pub fn give_up_terminal(fd: i32) -> io::Result<()> {
        const TIOCNOTTY: Request = 0x5422;
        // SAFETY: TIOCNOTTY takes no argument and passes no pointer.
        checked(unsafe { ioctl(fd, TIOCNOTTY, 0i32) }).map(drop)
    }
    #[cfg(not(target_os = "linux"))]
    pub fn give_up_terminal(_: i32) -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }
    pub fn foreground_group(fd: i32) -> io::Result<i32> {
        checked(numbers::tcgetpgrp(fd))
    }
    pub fn set_foreground_group(fd: i32, group: i32) -> io::Result<()> {
        checked(numbers::tcsetpgrp(fd, group)).map(drop)
    }

    #[cfg(target_os = "linux")]
    pub fn hang_up() -> io::Result<()> {
        checked(numbers::vhangup()).map(drop)
    }
    #[cfg(not(target_os = "linux"))]
    pub fn hang_up() -> io::Result<()> {
        Err(io::ErrorKind::Unsupported.into())
    }

    pub fn console_input_proof(_: i32, _: i32) -> io::Result<()> {
        Ok(())
    }

    pub fn wait_ready(fds: &mut [Ready<'_>], timeout: Option<Duration>) -> io::Result<usize> {
        let mut list: Vec<PollFd> = fds
            .iter()
            .map(|r| PollFd {
                fd: r.fd.as_raw_fd(),
                events: if r.read { POLLIN } else { 0 } | if r.write { POLLOUT } else { 0 },
                revents: 0,
            })
            .collect();
        // poll(2) counts milliseconds. Round up, so a short wait still waits.
        let ms = timeout.map_or(-1, |t| {
            i32::try_from(t.as_nanos().div_ceil(1_000_000)).unwrap_or(i32::MAX)
        });
        // SAFETY: poll(2) reads and writes `count` records of the live vector.
        let count = checked(unsafe { poll(list.as_mut_ptr(), list.len() as _, ms) })?;
        for (r, p) in fds.iter_mut().zip(&list) {
            r.ready = p.revents != 0;
        }
        Ok(count as usize)
    }

    pub fn close_from(lowest: u32) -> io::Result<()> {
        #[cfg(target_os = "linux")]
        {
            extern "C" {
                fn syscall(number: i64, ...) -> i64;
            }
            // close_range(2) is system call 436 on both 64-bit architectures.
            // SAFETY: the call takes three integers and no pointers.
            let rc = unsafe { syscall(436, lowest, u32::MAX, 0u32) };
            if rc == 0 {
                return Ok(());
            }
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(38) {
                return Err(error);
            }
        }
        // FreeBSD's /dev/fd lists only the first three without fdescfs(4).
        #[cfg(target_os = "freebsd")]
        {
            extern "C" {
                fn closefrom(lowest: i32);
            }
            // SAFETY: closefrom(2) takes one integer and has no result.
            unsafe { closefrom(lowest as i32) };
            Ok(())
        }
        // Without close_range(2), close what the descriptor directory lists.
        #[cfg(not(target_os = "freebsd"))]
        close_listed(lowest)
    }

    #[cfg(not(target_os = "freebsd"))]
    fn close_listed(lowest: u32) -> io::Result<()> {
        extern "C" {
            fn close(fd: i32) -> i32;
        }
        let listing = if cfg!(target_os = "linux") {
            "/proc/self/fd"
        } else {
            "/dev/fd"
        };
        let open: Vec<i32> = std::fs::read_dir(listing)?
            .filter_map(|entry| entry.ok()?.file_name().to_str()?.parse().ok())
            .filter(|&fd: &i32| fd >= lowest as i32)
            .collect();
        for fd in open {
            // SAFETY: no code in this process uses these descriptors after
            // this point; the listing's own descriptor is already closed,
            // so its EBADF is ignored.
            unsafe { close(fd) };
        }
        Ok(())
    }
}
