//! Stay behind while a child runs, and pass on to it what sudo is told.
use super::*;
use bu_sys::{
    handlers::sender,
    signal::{
        setitimer, Itimerval, Timeval, ITIMER_REAL, SIGALRM, SIGCHLD, SIGCONT, SIGKILL, SIGUSR1,
        SIGUSR2,
    },
    Signal, SignalSet,
};
use std::os::unix::process::ExitStatusExt;

/// How the child ended.
pub struct Outcome {
    /// Its status, or the signal that killed it.
    pub end: Result<u8, i32>,
    /// The signal that told sudo itself to end meanwhile.
    pub told: Option<i32>,
    /// Whether it was told to end because its time was up. It may have caught
    /// that and ended as if nothing had happened.
    pub late: bool,
}

/// The signals that go on to the child, unless the caller ignores them.
const RELAYED: [i32; 7] = [SIGHUP, SIGINT, SIGQUIT, SIGTERM, SIGUSR1, SIGUSR2, SIGALRM];

/// Run `work` in a child, with the signal handling of this process as it was,
/// and wait for its end, or end it when it has had its time.
pub fn stand_by(work: impl FnOnce() -> u8, timeout: Option<Duration>) -> io::Result<Outcome> {
    // The caller may signal a process with the caller's real user ID, and so
    // could lift the time limit, or keep the end from the records.
    bu_sys::process::setuid(0)?;
    let mut watched = SignalSet::default();
    for &sig in RELAYED.iter().chain(&[SIGCHLD]) {
        if let Some(signal) = Signal::from_number(sig) {
            watched.insert(signal);
        }
    }
    let mask = watched.block()?;
    // An inherited SIG_IGN would reap the child before its status is read.
    let mut held = Held::set(&[SIGCHLD], Sigaction::counted())?;
    let relayed = held.add_unless_ignored(&RELAYED, Sigaction::counted_with_sender())?;
    let counts = relayed.iter().map(|&sig| (sig, caught(sig))).collect();
    if timeout.is_some() && !relayed.contains(&SIGALRM) {
        held.add(&[SIGALRM], Sigaction::counted())?;
    }
    let child = match shell::fork()? {
        Fork::Child => {
            drop(held);
            let _ = mask.restore();
            std::process::exit(work().into())
        }
        Fork::Parent(pid) => pid,
    };
    let late = timeout.map(|timeout| Instant::now() + timeout);
    if let Some(timeout) = timeout {
        // It wakes the wait below, which looks at the time itself.
        ring(timeout)?;
    }
    let outcome = supervise(child, counts, late, || mask.suspend_without(watched));
    if timeout.is_some() {
        let _ = ring(Duration::ZERO);
    }
    drop(held);
    mask.restore()?;
    outcome
}

/// Have SIGALRM come after this time, and then again after each grace. Zero
/// ends that.
fn ring(after: Duration) -> io::Result<()> {
    let time = |time: Duration| Timeval {
        tv_sec: time.as_secs() as i64,
        tv_usec: 0,
    };
    let timer = Itimerval {
        it_interval: time(job::GRACE),
        it_value: time(after),
    };
    setitimer(ITIMER_REAL, &timer, None)
}

/// Wait for the child. When it stops, stop too, so that the caller's shell sees
/// a stopped job. `counts` has the signals that go on to the child, and how
/// often each was caught before. They arrive during `wait` alone.
fn supervise(
    child: i32,
    mut counts: Vec<(i32, u32)>,
    late: Option<Instant>,
    wait: impl Fn() -> io::Result<()>,
) -> io::Result<Outcome> {
    let own = std::process::id() as i32;
    // The keys of a terminal signal the child too.
    let typed = job::terminal().is_some();
    let mut told = None;
    let timed = late.is_some();
    let mut over = false;
    let mut late = late.map(|at| (at, job::LATE));
    loop {
        let mut changed = shell::wait(child, false, true)?;
        if let Some(sig) = changed.and_then(|(_, status)| status.stopped_signal()) {
            // A key stops both at once, and they go on one after the other. A
            // moment later the child's own state tells which it was.
            std::thread::sleep(Duration::from_millis(50));
            changed = shell::wait(child, false, true)?;
            if changed.is_none() {
                bu_sys::signal::kill(own, sig)?;
                bu_sys::signal::kill(child, SIGCONT)?;
            }
        }
        let end = changed.and_then(|(_, status)| match (status.code(), status.signal()) {
            (Some(code), _) => Some(Ok(code as u8)),
            (_, Some(sig)) => Some(Err(sig)),
            // It stopped, or went on.
            _ => None,
        });
        if let Some(end) = end {
            return Ok(Outcome {
                end,
                told,
                late: over,
            });
        }
        if changed.is_some() {
            continue;
        }
        if let Some((at, signals)) = late.filter(|(at, _)| Instant::now() >= *at) {
            over = true;
            for &sig in signals {
                bu_sys::signal::kill(child, sig)?;
            }
            late = (signals == job::LATE).then(|| (at + job::GRACE, &[SIGKILL][..]));
        }
        match wait() {
            Err(e) if e.kind() != io::ErrorKind::Interrupted => return Err(e),
            _ => {}
        }
        for (sig, before) in &mut counts {
            let now = caught(*sig);
            if std::mem::replace(before, now) == now {
                continue;
            }
            let from = sender(*sig);
            let key = typed && from.is_none() && [SIGINT, SIGQUIT].contains(sig);
            let timer = timed && from.is_none() && *sig == SIGALRM;
            // As in the original, the child does not hear from itself.
            if key || timer || from == Some(child) {
                continue;
            }
            if ENDING.contains(sig) {
                told = Some(*sig);
            }
            bu_sys::signal::kill(child, *sig)?;
        }
    }
}
