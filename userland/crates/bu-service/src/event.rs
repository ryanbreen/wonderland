//! One wait for signals, descriptors, and a deadline.
use std::{
    io::{self, PipeReader, Read},
    os::fd::{AsFd, BorrowedFd},
    time::{Duration, Instant},
};

pub struct Signals(PipeReader);

impl Signals {
    pub fn catch(signals: &[i32]) -> io::Result<Self> {
        bu_sys::handlers::wake::catch(signals).map(Self)
    }

    /// The signals that arrived since the last call.
    pub fn take(&mut self) -> Vec<i32> {
        let mut seen = Vec::new();
        let mut bytes = [0; 64];
        loop {
            match self.0.read(&mut bytes) {
                Ok(n) if n != 0 => seen.extend(bytes[..n].iter().map(|&b| i32::from(b))),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => (),
                _ => return seen,
            }
        }
    }

    /// Wait for a signal, for input on one of `inputs`, or for `until`, and
    /// tell which inputs are ready.
    pub fn wait(&self, inputs: &[BorrowedFd<'_>], until: Option<Instant>) -> io::Result<Vec<bool>> {
        let mut all = vec![self.0.as_fd()];
        all.extend(inputs);
        let timeout = until.map_or(-1, |at| {
            let left = at.saturating_duration_since(Instant::now());
            // Round up, so the wait doesn't spin in the last millisecond.
            let left = left + Duration::from_micros(999);
            left.as_millis().min(i32::MAX as u128) as i32
        });
        match bu_sys::terminal::poll_inputs(&all, timeout) {
            Ok(mut ready) => {
                ready.remove(0);
                Ok(ready)
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => Ok(vec![false; inputs.len()]),
            Err(e) => Err(e),
        }
    }
}
