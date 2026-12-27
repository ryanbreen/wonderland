//! The signals that end a run. They are only noted, so that a run that they end takes its
//! files off the web server, runs the hooks that start things again, and unlocks its
//! folders. Everything that waits asks here.
use crate::Failure;
use bu_sys::signal::{sigaction, Sigaction, SIGHUP, SIGINT, SIGTERM, SIG_IGN};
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
pub fn asked() -> bool {
    ALL.iter()
        .any(|signal| bu_sys::handlers::caught(*signal) > 0)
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
