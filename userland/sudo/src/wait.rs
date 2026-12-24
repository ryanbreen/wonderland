//! Stay behind while a child runs, and pass on to it what sudo is told.
use super::*;
use bu_sys::{
    launch::wait_signal,
    signal::{sigmask, SIGALRM, SIGCHLD, SIGCONT, SIGUSR1, SIGUSR2},
    Signal, SignalSet,
};
use std::os::unix::process::ExitStatusExt;

/// How the child ended, with its status or the signal that killed it, and the
/// signal that told sudo itself to end meanwhile.
pub type Outcome = (Result<u8, i32>, Option<i32>);

/// Run `work` in a child, with the signal handling of this process as it was,
/// and wait for its end.
pub fn stand_by(work: impl FnOnce() -> u8) -> io::Result<Outcome> {
    // The keys of a terminal signal the child too.
    let keys = [SIGINT, SIGQUIT];
    let typed = job::terminal().is_some();
    let ignored = Held::set(if typed { &keys } else { &[] }, Sigaction::ignore())?;
    // An inherited SIG_IGN would reap the child before its status is read.
    let reaped = Held::set(&[SIGCHLD], Sigaction::default_action())?;
    let mut watched = vec![SIGCHLD, SIGHUP, SIGTERM, SIGUSR1, SIGUSR2, SIGALRM];
    watched.extend(keys.iter().filter(|_| !typed));
    let mut set = SignalSet::default();
    for signal in watched.iter().filter_map(|&sig| Signal::from_number(sig)) {
        set.insert(signal);
    }
    let mask = set.block()?;
    let child = match shell::fork()? {
        Fork::Child => {
            drop((ignored, reaped));
            let _ = mask.restore();
            std::process::exit(work().into())
        }
        Fork::Parent(pid) => pid,
    };
    let outcome = supervise(child, &watched);
    drop((ignored, reaped));
    mask.restore()?;
    outcome
}

/// Wait for the child. When it stops, stop too, so that the caller's shell sees
/// a stopped job.
fn supervise(child: i32, watched: &[i32]) -> io::Result<Outcome> {
    let mask = watched.iter().fold(0, |bits, &sig| bits | sigmask(sig));
    let own = std::process::id() as i32;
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
        match wait_signal(mask, None) {
            Ok(Some(sig)) if sig != SIGCHLD => {
                if ENDING.contains(&sig) {
                    told = Some(sig);
                }
                bu_sys::signal::kill(child, sig)?;
            }
            Err(e) if e.kind() != io::ErrorKind::Interrupted => return Err(e),
            _ => {}
        }
    }
}
