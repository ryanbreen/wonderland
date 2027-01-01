//! macOS signal sets and waits for single-threaded command launchers.
use super::{
    abi::{self, Action, Event, Time},
    checked,
    signal::{sigmask, Sigaction, SignalSet, SIGCHLD, SIG_BLOCK, SIG_SETMASK},
};
use crate::Handler;
use std::{
    io,
    os::fd::{AsRawFd, BorrowedFd, FromRawFd, OwnedFd},
    ptr,
    time::{Duration, Instant},
};

extern "C" {
    fn sigemptyset(set: *mut u32) -> i32;
    fn sigaddset(set: *mut u32, n: i32) -> i32;
    fn pthread_sigmask(how: i32, set: *const u32, old: *mut u32) -> i32;
    fn sigsuspend(set: *const u32) -> i32;
    #[link_name = "sigaction"]
    fn action(n: i32, new: *const Action, old: *mut Action) -> i32;
    fn sigpending(set: *mut u32) -> i32;
    fn sigwait(set: *const u32, signal: *mut i32) -> i32;
    fn kevent(
        fd: i32,
        changes: *const Event,
        nchanges: i32,
        events: *mut Event,
        nevents: i32,
        timeout: *const Time,
    ) -> i32;
}

fn native(mask: u64) -> io::Result<u32> {
    let mask32 = u32::try_from(mask).map_err(|_| io::ErrorKind::InvalidInput)?;
    let mut set = 0;
    // SAFETY: sigemptyset(3) writes one 32-bit sigset_t to the exclusive word.
    checked(unsafe { sigemptyset(&mut set) })?;
    for n in (1..=31).filter(|&n| mask & sigmask(n) != 0) {
        // SAFETY: sigaddset(3) updates the same initialized word and checks the number.
        checked(unsafe { sigaddset(&mut set, n) })?;
    }
    // No signal has the last bit, but a program can start with an action that has it, and has
    // to be able to give that back.
    Ok(set | mask32 & 1 << 31)
}
#[test]
fn an_action_keeps_the_bit_without_a_signal() {
    // INFO, which nothing else here uses.
    const SIGNAL: i32 = 29;
    let mut first = Sigaction::default();
    sigaction(SIGNAL, None, Some(&mut first)).unwrap();
    let mask = 1 << 31 | sigmask(SIGCHLD);
    let wide = Sigaction { mask, ..first };
    sigaction(SIGNAL, Some(&wide), None).unwrap();
    let mut now = Sigaction::default();
    sigaction(SIGNAL, Some(&first), Some(&mut now)).unwrap();
    assert_eq!(now.mask, mask);
    assert!(native(1 << 32).is_err());
}

fn error_number(code: i32) -> io::Result<()> {
    if code == 0 {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(code))
    }
}

pub fn sigprocmask(how: i32, set: Option<&u64>, old: Option<&mut u64>) -> io::Result<()> {
    let set = set.copied().map(native).transpose()?;
    let mut previous = 0;
    // SAFETY: pthread_sigmask(3) reads a live set or null and writes one set to a separate
    // local.
    error_number(unsafe {
        pthread_sigmask(
            how,
            set.as_ref().map_or(ptr::null(), ptr::from_ref),
            &mut previous,
        )
    })?;
    if let Some(out) = old {
        *out = previous.into();
    }
    Ok(())
}
impl SignalSet {
    pub fn current() -> io::Result<Self> {
        let mut old = Self::default();
        sigprocmask(SIG_BLOCK, None, Some(&mut old.0))?;
        Ok(old)
    }
    pub fn block(self) -> io::Result<Self> {
        let mut old = Self::default();
        sigprocmask(SIG_BLOCK, Some(&self.0), Some(&mut old.0))?;
        Ok(old)
    }
    pub fn restore(self) -> io::Result<()> {
        sigprocmask(SIG_SETMASK, Some(&self.0), None)
    }
    pub fn suspend_without(self, notifications: Self) -> io::Result<()> {
        let set = native(self.0 & !notifications.0)?;
        // SAFETY: sigsuspend(2) only reads the live set.
        checked(unsafe { sigsuspend(&set) })
    }
    pub fn wait_input(self, input: BorrowedFd<'_>) -> io::Result<()> {
        super::terminal::select_keys(input, None, Some(native(self.0)?)).map(drop)
    }
}

pub fn sigaction(n: i32, new: Option<&Sigaction>, old: Option<&mut Sigaction>) -> io::Result<()> {
    let record = new
        .map(|a| -> io::Result<Action> {
            let (address, flags) = a.handler.to_system(a.flags)?;
            if flags > u32::MAX as u64 {
                return Err(io::ErrorKind::InvalidInput.into());
            }
            Ok(Action {
                handler: address as usize,
                mask: native(a.mask)?,
                flags: flags as i32,
            })
        })
        .transpose()?;
    let mut saved = Action::default();
    // SAFETY: sigaction(2) reads record or null and writes saved. They are
    // separate locals with the host's layout. A Handler names live code and
    // supplies the flag for its arguments. Std has no signal actions.
    checked(unsafe {
        action(
            n,
            record.as_ref().map_or(ptr::null(), ptr::from_ref),
            &mut saved,
        )
    })?;
    if let Some(out) = old {
        let flags = saved.flags as u32 as u64;
        let (handler, flags) = Handler::from_system(saved.handler as u64, flags);
        *out = Sigaction {
            handler,
            mask: saved.mask.into(),
            flags,
        };
    }
    Ok(())
}

/// The signals that came and are blocked.
pub(crate) fn pending() -> io::Result<u64> {
    let mut bits = 0;
    // SAFETY: sigpending(2) writes one 32-bit set to the exclusive word.
    checked(unsafe { sigpending(&mut bits) })?;
    Ok(bits.into())
}

struct Queue(OwnedFd);
impl Queue {
    fn watch(set: u32) -> io::Result<Self> {
        let fd = crate::numbers::kqueue();
        checked(fd)?;
        // SAFETY: the call succeeded, so fd is a new descriptor with no other owner.
        let queue = Self(unsafe { OwnedFd::from_raw_fd(fd) });
        let changes: Vec<_> = (1..=31)
            .filter(|&n| set & (1 << (n - 1)) != 0)
            .map(|ident| Event {
                ident,
                filter: abi::EVFILT_SIGNAL,
                flags: abi::EV_ADD,
                ..Default::default()
            })
            .collect();
        // Register before inspecting pending state. With no output slots
        // kevent reports registration errors directly and returns.
        // SAFETY: kevent(2) only reads changes.len() live records. Null with no capacity
        // requests no events.
        checked(unsafe {
            kevent(
                fd,
                changes.as_ptr(),
                changes.len() as i32,
                ptr::null_mut(),
                0,
                ptr::null(),
            )
        })?;
        Ok(queue)
    }

    fn next(&self, remaining: Option<Duration>) -> io::Result<Option<i32>> {
        let timeout = remaining.map(|d| Time {
            sec: i64::try_from(d.as_secs()).unwrap_or(i64::MAX),
            nsec: d.subsec_nanos().into(),
        });
        let mut event = Event::default();
        // SAFETY: kevent(2) reads a live timeout or null and writes at most one record to
        // event.
        let n = unsafe {
            kevent(
                self.0.as_raw_fd(),
                ptr::null(),
                0,
                &mut event,
                1,
                timeout.as_ref().map_or(ptr::null(), ptr::from_ref),
            )
        };
        checked(n)?;
        Ok((n != 0).then_some(event.ident as i32))
    }
}

/// The caller has blocked the selected signals. A kqueue observes generation
/// but does not consume a blocked signal. Consume pending delivery with
/// sigwait(2) so restoring the caller's mask cannot deliver it a second time.
pub fn wait_signal(mask: u64, remaining: Option<Duration>) -> io::Result<Option<i32>> {
    let set = native(mask)?;
    let queue = Queue::watch(set)?;
    wait_registered(&queue, set, remaining)
}

fn wait_registered(
    queue: &Queue,
    set: u32,
    remaining: Option<Duration>,
) -> io::Result<Option<i32>> {
    let start = Instant::now();
    let mut notified = None;
    let ready = loop {
        let bits = pending()? as u32;
        if let Some(n) = notified {
            // macOS can discard even a blocked WINCH. Report its event
            // directly when sigwait would block on a missing pending bit.
            let bit = sigmask(n);
            if bits & bit as u32 == 0 && SignalSet::current()?.0 & bit != 0 {
                return Ok(Some(n));
            }
        }
        if bits & set != 0 {
            break bits & set;
        }
        // Keep the original deadline across unblocked notifications.
        let left = remaining.map(|limit| limit.saturating_sub(start.elapsed()));
        if left == Some(Duration::ZERO) {
            return Ok(None);
        }
        notified = queue.next(left)?;
        if notified.is_none() {
            return Ok(None);
        }
    };
    let mut n = 0;
    // The signal is pending and the launcher is the only waiter, so this
    // does not block.
    // SAFETY: sigwait(2) reads one live set and writes one number to a separate local.
    error_number(unsafe { sigwait(&ready, &mut n) })?;
    Ok(Some(n))
}

#[test]
fn discarded_notification() -> io::Result<()> {
    use crate::signal::{kill, SIGWINCH};
    // EVFILT_SIGNAL records even a discarded WINCH. Queue it before
    // inspecting pending state so no scheduling delay is needed.
    let set = native(sigmask(SIGWINCH))?;
    let queue = Queue::watch(set)?;
    kill(std::process::id() as i32, SIGWINCH)?;
    assert_eq!(wait_registered(&queue, set, Some(Duration::ZERO))?, None);
    assert_eq!(
        wait_registered(&queue, set, Some(Duration::from_millis(1)))?,
        None
    );

    // timeout blocks WINCH before waiting. Its default disposition can
    // still leave the kqueue event as the only record of the signal.
    let saved = SignalSet(sigmask(SIGWINCH)).block()?;
    kill(std::process::id() as i32, SIGWINCH)?;
    let observed = wait_registered(&queue, set, Some(Duration::from_secs(1)));
    saved.restore()?;
    assert_eq!(observed?, Some(SIGWINCH));
    Ok(())
}

pub fn wait_for_child<T>(mut scan: impl FnMut() -> io::Result<Option<T>>) -> io::Result<T> {
    // Register before scanning, including for SIGCHLD's default disposition.
    let queue = Queue::watch(native(sigmask(SIGCHLD))?)?;
    loop {
        if let Some(value) = scan()? {
            return Ok(value);
        }
        if let Err(error) = queue.next(None) {
            if error.kind() != io::ErrorKind::Interrupted {
                return Err(error);
            }
        }
    }
}
