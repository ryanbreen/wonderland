//! Stay behind while a child runs, and pass on to it what sudo is told.
use super::*;
use bu_sys::{
    handlers::sender,
    signal::{SIGALRM, SIGCHLD, SIGCONT, SIGUSR1, SIGUSR2},
    Signal, SignalSet,
};
use std::os::unix::process::ExitStatusExt;

/// How the child ended, with its status or the signal that killed it, and the
/// signal that told sudo itself to end meanwhile.
pub type Outcome = (Result<u8, i32>, Option<i32>);

/// The signals that go on to the child, unless the caller ignores them.
const RELAYED: [i32; 7] = [SIGHUP, SIGINT, SIGQUIT, SIGTERM, SIGUSR1, SIGUSR2, SIGALRM];

/// Run `work` in a child, with the signal handling of this process as it was,
/// and wait for its end.
pub fn stand_by(work: impl FnOnce() -> u8) -> io::Result<Outcome> {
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
    let child = match shell::fork()? {
        Fork::Child => {
            drop(held);
            let _ = mask.restore();
            std::process::exit(work().into())
        }
        Fork::Parent(pid) => pid,
    };
    let outcome = supervise(child, counts, || mask.suspend_without(watched));
    drop(held);
    mask.restore()?;
    outcome
}

/// Wait for the child. When it stops, stop too, so that the caller's shell sees
/// a stopped job. `counts` has the signals that go on to the child, and how
/// often each was caught before. They arrive during `wait` alone.
fn supervise(
    child: i32,
    mut counts: Vec<(i32, u32)>,
    wait: impl Fn() -> io::Result<()>,
) -> io::Result<Outcome> {
    let own = std::process::id() as i32;
    // The keys of a terminal signal the child too.
    let typed = job::terminal().is_some();
    let mut told = None;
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
            return Ok((end, told));
        }
        if changed.is_some() {
            continue;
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
            // As in the original, the child does not hear from itself.
            if key || from == Some(child) {
                continue;
            }
            if ENDING.contains(sig) {
                told = Some(*sig);
            }
            bu_sys::signal::kill(child, *sig)?;
        }
    }
}
