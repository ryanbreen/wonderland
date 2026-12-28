//! Convert the command mask to a native sigset_t at the C boundary.
use super::Time;
use crate::os::posix::checked;
use crate::signal::{sigmask, Sigaction};
use crate::Handler;
use std::io;
use std::os::fd::{AsRawFd, BorrowedFd};
use std::{ptr, time::Duration};

// sigsetops(3) and sigaction(2), Linux LP64. notifications tests the
// mask offset, handler delivery, blocking, and timed consumption.
// The mask is opaque storage, accessed only by the POSIX set operations.
#[derive(Default)]
#[repr(C)]
#[cfg(target_os = "linux")]
struct Set([u64; 16]);

// FreeBSD sigaction(2) and sigsetops(3), masks_and_actions and
// launcher_signals. The flags precede the four native mask words.
#[cfg(target_os = "freebsd")]
#[derive(Default)]
#[repr(C)]
struct Set([u32; 4]);

#[derive(Default)]
#[repr(C)]
struct Action {
    handler: usize,
    #[cfg(target_os = "freebsd")]
    flags: u32,
    mask: Set,
    #[cfg(target_os = "linux")]
    flags: u32,
    #[cfg(target_os = "linux")]
    restorer: usize,
}

extern "C" {
    fn sigfillset(set: *mut Set) -> i32;
    fn sigemptyset(set: *mut Set) -> i32;
    fn sigaddset(set: *mut Set, sig: i32) -> i32;
    fn sigismember(set: *const Set, sig: i32) -> i32;
    fn pthread_sigmask(how: i32, set: *const Set, old: *mut Set) -> i32;
    fn sigsuspend(set: *const Set) -> i32;
    fn sigpending(set: *mut Set) -> i32;
    fn sigtimedwait(set: *const Set, info: *mut std::ffi::c_void, timeout: *const Time) -> i32;
    #[link_name = "sigaction"]
    fn action(sig: i32, new: *const Action, old: *mut Action) -> i32;
}

/// SIGRTMIN of Debian's C library, and so of its programs. musl keeps this signal for itself,
/// and its sigaction(3) and sigaddset(3) refuse the number.
const FIRST: i32 = 34;

/// Whether only the kernel can act on a signal here.
fn kept(sig: i32) -> bool {
    cfg!(target_env = "musl") && sig == FIRST
}

/// The action of `FIRST`, by the system call that sigaction(2) describes under C
/// library/kernel differences.
#[cfg(target_os = "linux")]
mod kernel {
    use super::{checked, Action, Set, Sigaction, FIRST};
    use crate::Handler;
    use std::{io, ptr};

    // struct sigaction of asm/signal.h, and the numbers of the rust-lang libc crate.
    #[derive(Default)]
    #[repr(C)]
    struct Record {
        handler: usize,
        flags: u64,
        restorer: usize,
        mask: u64,
    }
    const SA_RESTORER: u64 = 0x0400_0000;
    #[cfg(target_arch = "x86_64")]
    const SYS_RT_SIGACTION: i64 = 13;
    #[cfg(target_arch = "aarch64")]
    const SYS_RT_SIGACTION: i64 = 134;

    extern "C" {
        fn syscall(number: i64, ...) -> i64;
    }

    // An x86-64 process ends a handler itself, with rt_sigreturn(2), whose number is 15. On
    // ARM64 the kernel has code for that.
    // SAFETY: only the end of a handler comes here, with the stack that the kernel made.
    #[cfg(target_arch = "x86_64")]
    core::arch::global_asm!(
        ".pushsection .text.bu_signal_return,\"ax\",@progbits",
        ".globl bu_signal_return",
        ".hidden bu_signal_return",
        "bu_signal_return:",
        "mov eax, 15",
        "syscall",
        ".popsection",
    );
    #[cfg(target_arch = "x86_64")]
    fn restorer() -> (usize, u64) {
        extern "C" {
            fn bu_signal_return();
        }
        (bu_signal_return as *const () as usize, SA_RESTORER)
    }
    #[cfg(target_arch = "aarch64")]
    fn restorer() -> (usize, u64) {
        (0, 0)
    }

    pub fn sigaction(new: Option<Action>, old: Option<&mut Sigaction>) -> io::Result<()> {
        let next = new.map(|a| {
            let (restorer, flag) = restorer();
            Record {
                handler: a.handler,
                flags: u64::from(a.flags) | flag,
                restorer,
                mask: a.mask.0[0],
            }
        });
        let mut saved = Record::default();
        // SAFETY: rt_sigaction(2) reads next or null and writes saved. Both are separate
        // locals with the layout of the kernel, whose mask has the size of the last
        // argument. A Handler names live code and supplies the flag for its arguments.
        let done = unsafe {
            syscall(
                SYS_RT_SIGACTION,
                FIRST,
                next.as_ref().map_or(ptr::null(), ptr::from_ref),
                &raw mut saved,
                size_of::<u64>(),
            )
        };
        checked(done as i32)?;
        if let Some(out) = old {
            let flags = saved.flags & !SA_RESTORER;
            let (handler, flags) = Handler::from_system(saved.handler as u64, flags);
            let mut mask = Set::default();
            mask.0[0] = saved.mask;
            *out = Sigaction {
                handler,
                mask: mask.bits()?,
                flags,
            };
        }
        Ok(())
    }
}

/// sigsetops(3) excludes signals reserved by the threading runtime.
pub fn signal_mask() -> io::Result<u64> {
    let mut set = Set::default();
    // SAFETY: sigfillset(3) writes one sigset_t to the exclusive Set, which is at least as
    // large.
    checked(unsafe { sigfillset(&mut set) })?;
    set.bits()
}

impl Set {
    fn from_bits(bits: u64) -> io::Result<Self> {
        let mut set = Self::default();
        // SAFETY: sigemptyset(3) writes one sigset_t to the exclusive Set, which is at
        // least as large.
        checked(unsafe { sigemptyset(&mut set) })?;
        #[cfg(target_os = "linux")]
        if kept(FIRST) && bits & sigmask(FIRST) != 0 {
            // sigaddset(3) of musl refuses it. The kernel has a bit for each signal, in order.
            set.0[0] |= sigmask(FIRST);
        }
        for n in (1..=64).filter(|&n| bits & sigmask(n) != 0 && !kept(n)) {
            // SAFETY: the set was initialized above, and sigaddset(3) checks the number.
            checked(unsafe { sigaddset(&mut set, n) })?;
        }
        Ok(set)
    }
    fn bits(&self) -> io::Result<u64> {
        let mut bits = 0;
        for n in 1..=64 {
            // SAFETY: a Set is filled by the system or by from_bits before it is read, and
            // sigismember(3) checks the number.
            let member = unsafe { sigismember(self, n) };
            checked(member)?;
            if member != 0 {
                bits |= sigmask(n);
            }
        }
        Ok(bits)
    }
}

pub fn sigprocmask(how: i32, set: Option<&u64>, old: Option<&mut u64>) -> io::Result<()> {
    let next = set.copied().map(Set::from_bits).transpose()?;
    let mut saved = Set::default();
    // pthread_sigmask(3) returns the error number itself, including in
    // multithreaded callers.
    // SAFETY: the call reads an initialized set or null and writes one sigset_t to a
    // separate local.
    let rc = unsafe {
        pthread_sigmask(
            how,
            next.as_ref().map_or(ptr::null(), ptr::from_ref),
            &mut saved,
        )
    };
    if rc != 0 {
        return Err(io::Error::from_raw_os_error(rc));
    }
    if let Some(out) = old {
        *out = saved.bits()?;
    }
    Ok(())
}

pub(crate) fn suspend(bits: u64) -> io::Result<()> {
    let set = Set::from_bits(bits)?;
    // SAFETY: sigsuspend(2) only reads the initialized set, which outlives the wait.
    checked(unsafe { sigsuspend(&set) })
}

/// The signals that came and are blocked.
pub(crate) fn pending() -> io::Result<u64> {
    let mut set = Set::default();
    // SAFETY: sigpending(2) writes one sigset_t to the exclusive local.
    checked(unsafe { sigpending(&mut set) })?;
    set.bits()
}

/// `SignalSet::wait_input`, by ppoll(2).
pub(crate) fn wait_input(input: BorrowedFd<'_>, bits: u64) -> io::Result<()> {
    #[repr(C)]
    struct PollFd {
        fd: i32,
        events: i16,
        revents: i16,
    }
    // nfds_t.
    #[cfg(target_os = "linux")]
    type Count = u64;
    #[cfg(target_os = "freebsd")]
    type Count = u32;
    #[allow(clashing_extern_declarations)] // events.rs has the same call with other pointers.
    extern "C" {
        fn ppoll(fds: *mut PollFd, count: Count, time: *const Time, mask: *const Set) -> i32;
    }
    let mut record = PollFd {
        fd: input.as_raw_fd(),
        events: super::POLLIN,
        revents: 0,
    };
    let set = Set::from_bits(bits)?;
    // SAFETY: ppoll(2) reads and updates the one live record, and reads the initialized set. No
    // time is a wait without end.
    checked(unsafe { ppoll(&mut record, 1, ptr::null(), &set) })
}

pub fn wait_signal(bits: u64, remaining: Option<Duration>) -> io::Result<Option<i32>> {
    let set = Set::from_bits(bits)?;
    let timeout = remaining.map(|d| Time {
        sec: i64::try_from(d.as_secs()).unwrap_or(i64::MAX),
        nsec: d.subsec_nanos().into(),
    });
    // SAFETY: sigtimedwait(2) reads the initialized set and a live timeout or null. A null
    // info pointer requests no record.
    let n = unsafe {
        sigtimedwait(
            &set,
            ptr::null_mut(),
            timeout.as_ref().map_or(ptr::null(), ptr::from_ref),
        )
    };
    match checked(n) {
        Ok(()) => Ok(Some(n)),
        Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(None),
        Err(e) => Err(e),
    }
}

/// The signals that this process has a handler for, each in its bit of a mask.
#[cfg(target_os = "linux")]
static HANDLED: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The signals that `sigaction` gave a handler here.
#[cfg(target_os = "linux")]
pub(crate) fn handled() -> u64 {
    HANDLED.load(std::sync::atomic::Ordering::Relaxed)
}

pub fn sigaction(sig: i32, new: Option<&Sigaction>, old: Option<&mut Sigaction>) -> io::Result<()> {
    #[cfg(target_os = "linux")]
    if let Some(new) = new {
        use std::sync::atomic::Ordering::Relaxed;
        if new.handler.is_code() {
            HANDLED.fetch_or(sigmask(sig), Relaxed);
        } else {
            HANDLED.fetch_and(!sigmask(sig), Relaxed);
        }
    }
    act(sig, new, old)
}

/// `sigaction` without the note in `HANDLED`, for a process that shares this memory.
pub(crate) fn act(sig: i32, new: Option<&Sigaction>, old: Option<&mut Sigaction>) -> io::Result<()> {
    let next = match new {
        Some(a) => {
            let (address, flags) = a.handler.to_system(a.flags)?;
            Some(Action {
                handler: address as usize,
                mask: Set::from_bits(a.mask)?,
                flags: flags as u32,
                // The C library supplies its own (sigaction(2)).
                #[cfg(target_os = "linux")]
                restorer: 0,
            })
        }
        None => None,
    };
    #[cfg(target_os = "linux")]
    if kept(sig) {
        return kernel::sigaction(next, old);
    }
    let mut saved = Action::default();
    // SAFETY: the call reads next or null and writes one record to saved unless
    // that is null. The records are separate locals with the host's layout. A
    // Handler names live code and supplies the flag for its arguments. Std has
    // no signal actions.
    checked(unsafe {
        action(
            sig,
            next.as_ref().map_or(ptr::null(), ptr::from_ref),
            if old.is_some() {
                &mut saved
            } else {
                ptr::null_mut()
            },
        )
    })?;
    if let Some(out) = old {
        let (handler, flags) = Handler::from_system(saved.handler as u64, saved.flags.into());
        *out = Sigaction {
            handler,
            mask: saved.mask.bits()?,
            flags,
        };
    }
    Ok(())
}
