//! Stay behind while a child runs, and pass on to it what sudo is told.
use super::*;
use bu_iolog::Tape;
use bu_login::{
    job::Outcome,
    taps::{Copying, Taps, Theirs},
};
use bu_sys::{
    handlers::sender,
    signal::{
        kill, setitimer, sigmask, sigprocmask, Itimerval, Timeval, ITIMER_REAL, SIGALRM, SIGCHLD,
        SIGCONT, SIGKILL, SIGPIPE, SIGTTIN, SIGTTOU, SIGUSR1, SIGUSR2, SIG_BLOCK, SIG_SETMASK,
    },
    Signal, SignalSet,
};
use std::os::unix::process::{parent_id, ExitStatusExt};

/// The signals that go on to the child, unless the caller ignores them. Those
/// that stop a job are caught for another reason too: the child may ignore one,
/// and must not go on without its sudo.
const RELAYED: [i32; 10] = [
    SIGHUP, SIGINT, SIGQUIT, SIGTERM, SIGUSR1, SIGUSR2, SIGALRM, SIGTSTP, SIGTTIN, SIGTTOU,
];
/// Of these, the ones that a terminal sends to the whole job, so to the child.
const KEYS: [i32; 5] = [SIGINT, SIGQUIT, SIGTSTP, SIGTTIN, SIGTTOU];
/// When the child has had its time, and the signals that it gets then.
type Late = Option<(Instant, &'static [i32])>;

/// Run `work` in a child, with the signal handling of this process as it was,
/// and wait for its end, or end it when it has had its time. Its streams go into
/// the log, if there is one.
pub fn stand_by(
    work: impl FnOnce(Theirs) -> u8,
    timeout: Option<Duration>,
    tape: Option<&Arc<Tape>>,
) -> io::Result<Outcome> {
    // The caller may signal a process with the caller's real user ID, and so
    // could lift the time limit, or keep the end from the records.
    bu_sys::accounts::session::become_root()?;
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
    // Each of the two can have a time for the child.
    if (timeout.is_some() || tape.is_some()) && !relayed.contains(&SIGALRM) {
        held.add(&[SIGALRM], Sigaction::counted())?;
    }
    if tape.is_some() {
        // A pipeline whose next program has ended is the child's to notice.
        held.add(&[SIGPIPE], Sigaction::ignore())?;
    }
    let taps = Taps::new(tape)?;
    let child = match shell::fork()? {
        Fork::Child => {
            drop(held);
            let _ = mask.restore();
            std::process::exit(work(taps.theirs()).into())
        }
        Fork::Parent(pid) => pid,
    };
    let taps = taps.start();
    let late = timeout.map(|timeout| Instant::now() + timeout);
    let wait = || mask.suspend_without(watched);
    let outcome = taps.and_then(|taps| {
        if let Some(timeout) = timeout {
            // It wakes the wait, which looks at the time itself.
            ring(timeout)?;
        }
        let mut outcome = supervise(child, counts, late, (tape.map(Arc::as_ref), &taps), wait)?;
        outcome.lost = taps.finish();
        Ok(outcome)
    });
    if outcome.is_err() {
        // The child does not go on without its sudo.
        let _ = kill(child, SIGKILL);
        let _ = shell::wait(child, true, false);
    }
    if timeout.is_some() || tape.is_some() {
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
    (tape, taps): (Option<&Tape>, &Copying),
    wait: impl Fn() -> io::Result<()>,
) -> io::Result<Outcome> {
    let own = std::process::id() as i32;
    // The keys of a terminal signal the child too.
    let typed = job::terminal().is_some();
    // As in the original, a command without a terminal, whose sudo leads no process
    // group, does not have to write again to find out that nobody reads. So
    // `sudo sh -c 'echo; sleep 9' | true` in a script ends at once.
    let told_of_pipes = !typed && shell::own_group() != own;
    let mut told = None;
    let timed = late.is_some() || tape.is_some();
    let mut over = false;
    let mut late: Late = late.map(|at| (at, job::LATE));
    loop {
        let mut changed = shell::wait(child, false, true)?;
        if let Some(sig) = changed.and_then(|(_, status)| status.stopped_signal()) {
            // SIGSTOP can stop both at once, and they go on one after the
            // other. A moment later the child's own state tells which it was.
            std::thread::sleep(Duration::from_millis(50));
            changed = shell::wait(child, false, true)?;
            if changed.is_none() {
                let held = counts.iter().any(|&(held, _)| held == sig);
                if let Some(tape) = tape {
                    tape.signal(sig);
                }
                stop(own, (sig, held), child, late)?;
                if let Some(tape) = tape {
                    tape.signal(SIGCONT);
                }
                kill(child, SIGCONT)?;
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
                // It can have ended while sudo was stopped.
                late: over || due(late),
                lost: None,
            });
        }
        if changed.is_some() {
            continue;
        }
        if taps.unread() && told_of_pipes {
            kill(child, SIGPIPE)?;
        }
        if !over && tape.is_some_and(|tape| !tape.good()) {
            late = Some((Instant::now(), job::LATE));
            // It wakes the wait below after the grace.
            ring(job::GRACE)?;
        }
        if due(late) {
            over = true;
            late = press(child, late)?;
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
            let key = typed && from.is_none() && KEYS.contains(sig);
            let timer = timed && from.is_none() && *sig == SIGALRM;
            // As in the original, the child does not hear from itself.
            if key || timer || from == Some(child) {
                continue;
            }
            if ENDING.contains(sig) {
                told = Some(*sig);
            }
            kill(child, *sig)?;
        }
    }
}

fn due(late: Late) -> bool {
    late.is_some_and(|(at, _)| Instant::now() >= at)
}
/// Send the child what is due, and return what comes next.
fn press(child: i32, late: Late) -> io::Result<Late> {
    let Some((at, signals)) = late else {
        return Ok(None);
    };
    for &sig in signals {
        kill(child, sig)?;
    }
    Ok((signals == job::LATE).then(|| (at + job::GRACE, &[SIGKILL][..])))
}

/// Stop this process by a signal, which it may have `held`, until somebody
/// continues it. kill(2) lets anyone in the session continue the child alone,
/// so another process keeps the child's time meanwhile.
fn stop(own: i32, (sig, held): (i32, bool), child: i32, mut late: Late) -> io::Result<()> {
    let keeper = match late {
        None => None,
        Some(_) => match shell::fork()? {
            Fork::Child => {
                // Away from the signals of the caller's terminal.
                let _ = bu_sys::process::setsid();
                while let Some((at, _)) = late {
                    std::thread::sleep(at.saturating_duration_since(Instant::now()));
                    // Without its parent the child's number can be another's.
                    if parent_id() as i32 != own {
                        break;
                    }
                    late = press(child, late).unwrap_or(None);
                }
                // A thread of the parent may have held a lock when the fork copied it, and an
                // ordinary exit could wait for it. This one takes none.
                loop {
                    let _ = kill(std::process::id() as i32, SIGKILL);
                }
            }
            Fork::Parent(pid) => Some(pid),
        },
    };
    let signals = [sig];
    let default = Held::set(
        if held { &signals } else { &[] },
        Sigaction::default_action(),
    )?;
    let mut mask = 0;
    sigprocmask(SIG_BLOCK, None, Some(&mut mask))?;
    sigprocmask(SIG_SETMASK, Some(&(mask & !sigmask(sig))), None)?;
    let stopped = kill(own, sig);
    sigprocmask(SIG_SETMASK, Some(&mask), None)?;
    drop(default);
    if let Some(pid) = keeper {
        // Before the child is waited for, and its number is free.
        kill(pid, SIGKILL)?;
        shell::wait(pid, true, false)?;
    }
    stopped
}
