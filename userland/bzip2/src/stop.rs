//! Leave with a message, and status 1, when a signal asks to end a conversion.
use bu_sys::{
    handlers::caught,
    signal::{sigaction, Sigaction, SIGHUP, SIGINT, SIGTERM, SIG_IGN},
};
use std::io::{self, Read};

const SIGNALS: [i32; 3] = [SIGHUP, SIGINT, SIGTERM];

/// Whether one of the signals came during a conversion.
pub fn stopped() -> bool {
    SIGNALS.into_iter().any(|sig| caught(sig) != 0)
}

/// An input that fails once a signal has come. While it lives, the signals are
/// caught, except those that this program was started to ignore.
pub struct Stoppable<R> {
    input: R,
    saved: Vec<(i32, Sigaction)>,
}
impl<R> Stoppable<R> {
    pub fn new(input: R) -> io::Result<Self> {
        let mut this = Self {
            input,
            saved: Vec::new(),
        };
        for sig in SIGNALS {
            let mut old = Sigaction::default();
            sigaction(sig, None, Some(&mut old))?;
            if old.handler != SIG_IGN {
                sigaction(sig, Some(&Sigaction::counted()), None)?;
                this.saved.push((sig, old));
            }
        }
        Ok(this)
    }
}
impl<R: Read> Read for Stoppable<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        loop {
            if stopped() {
                // Not Interrupted, after which the caller would try again.
                return Err(io::Error::other("stopped by a signal"));
            }
            match self.input.read(buf) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                read => return read,
            }
        }
    }
}
impl<R> Drop for Stoppable<R> {
    fn drop(&mut self) {
        for (sig, old) in &self.saved {
            let _ = sigaction(*sig, Some(old), None);
        }
    }
}
