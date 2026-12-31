//! The signals that end a run. They are only noted, so that a run that they end takes its
//! files off the web server, runs the hooks that start things again, and unlocks its
//! folders. Everything that waits asks here.
use crate::Failure;
use bu_sys::signal::{sigaction, Sigaction, SIGHUP, SIGINT, SIGTERM, SIG_IGN};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

const ALL: [i32; 3] = [SIGHUP, SIGINT, SIGTERM];

pub fn watch() -> std::io::Result<()> {
    for signal in ALL {
        let mut old = Sigaction::default();
        sigaction(signal, None, Some(&mut old))?;
        // nohup(1) and the like have the last word.
        if old.handler != SIG_IGN {
            sigaction(signal, Some(&Sigaction::counted()), None)?;
        }
    }
    Ok(())
}
fn count() -> usize {
    let all = ALL.iter();
    all.map(|signal| bu_sys::handlers::caught(*signal) as usize)
        .sum()
}
pub fn asked() -> bool {
    count() > KNOWN.load(Ordering::Relaxed)
}
/// How many signals do not count, as what has to be done for them is under way.
static KNOWN: AtomicUsize = AtomicUsize::new(0);
/// Let what a run ends with do its work, as long as this is there. A signal that comes now
/// ends that too.
pub fn later() -> Later {
    KNOWN.store(count(), Ordering::Relaxed);
    Later
}
pub struct Later;
impl Drop for Later {
    fn drop(&mut self) {
        KNOWN.store(0, Ordering::Relaxed);
    }
}
pub fn check() -> Result<(), Failure> {
    if asked() {
        return Err(Failure::Stopped);
    }
    Ok(())
}
pub fn sleep(time: Duration) -> Result<(), Failure> {
    let end = Instant::now() + time;
    loop {
        check()?;
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(());
        }
        std::thread::sleep(left.min(Duration::from_millis(200)));
    }
}
