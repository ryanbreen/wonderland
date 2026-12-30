//! Standard output for many threads: what each writes about a file stays together.
use bu_sys::Stdout;
use std::{
    io::{self, Write},
    sync::{Condvar, Mutex},
    time::{Duration, Instant},
};

#[derive(Default)]
struct State {
    /// A thread is in the middle of a file.
    held: bool,
    /// Something was written.
    any: bool,
    error: Option<io::Error>,
}

#[derive(Default)]
pub struct Output {
    state: Mutex<State>,
    free: Condvar,
}

impl Output {
    /// What went wrong when something was written.
    pub fn error(&self) -> Option<io::Error> {
        self.state.lock().ok()?.error.take()
    }
}

/// How soon what was found is written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pace {
    /// With each line.
    Lines,
    /// When there is much of it, by the only thread.
    Alone,
    /// When there is much of it, or some time went by after a file.
    Shared,
}

pub struct Writer<'a> {
    to: &'a Output,
    pace: Pace,
    /// What stands between two files.
    between: &'a [u8],
    pub text: Vec<u8>,
    /// The text starts with that of a file, so that BETWEEN may go before it.
    opens: bool,
    held: bool,
    last: Option<Instant>,
    /// How many bytes were made, with what stands between two files if one thread writes them.
    made: i64,
    pub broken: bool,
}

impl<'a> Writer<'a> {
    pub fn new(to: &'a Output, pace: Pace, between: &'a [u8]) -> Self {
        Self {
            to,
            pace,
            between,
            text: Vec::new(),
            opens: false,
            held: false,
            last: None,
            made: 0,
            broken: false,
        }
    }

    /// How many bytes were made so far.
    pub fn made(&self) -> i64 {
        self.made + self.text.len() as i64
    }

    /// Something is to be written about another file.
    pub fn begin(&mut self) {
        if self.text.is_empty() {
            self.opens = true;
        } else {
            self.text.extend_from_slice(self.between);
            if self.pace == Pace::Shared {
                self.made -= self.between.len() as i64;
            }
        }
    }

    /// A line is complete.
    #[inline]
    pub fn line(&mut self) {
        let most = match self.pace {
            Pace::Lines => 0,
            Pace::Alone => 1 << 16,
            Pace::Shared => 1 << 20,
        };
        if self.text.len() > most {
            self.write();
        }
    }

    /// All about a file is there.
    pub fn end(&mut self) {
        let now = match self.pace {
            _ if self.text.is_empty() => false,
            _ if self.held && self.pace != Pace::Alone => true,
            Pace::Lines => true,
            Pace::Alone => self.text.len() > 1 << 16,
            Pace::Shared => {
                let long = |last: Instant| last.elapsed() > Duration::from_millis(5);
                self.text.len() > 1 << 16 || self.last.is_none_or(long)
            }
        };
        if now {
            self.write();
        }
        self.release();
    }

    /// Write what is there.
    pub fn write(&mut self) {
        if self.text.is_empty() {
            return;
        }
        let Ok(mut state) = self.to.state.lock() else {
            return;
        };
        while state.held && !self.held {
            match self.to.free.wait(state) {
                Ok(next) => state = next,
                Err(_) => return,
            }
        }
        (state.held, self.held) = (true, true);
        let mut result = Ok(());
        if state.error.is_none() && !self.broken {
            if self.opens && state.any && !self.between.is_empty() {
                result = Stdout.write_all(self.between);
                if self.pace != Pace::Shared {
                    self.made += self.between.len() as i64;
                }
            }
            result = result.and_then(|()| Stdout.write_all(&self.text));
        }
        self.broken |= result.is_err() || state.error.is_some();
        if let Err(error) = result {
            state.error = Some(error);
        }
        state.any = true;
        self.opens = false;
        self.made += self.text.len() as i64;
        self.text.clear();
        if self.pace == Pace::Shared {
            self.last = Some(Instant::now());
        }
    }

    /// Let others write. A thread that looks for its next file has to have done so, because one that waits for a
    /// file holds the list of them while it writes what it has.
    pub fn release(&mut self) {
        if std::mem::take(&mut self.held) {
            if let Ok(mut state) = self.to.state.lock() {
                state.held = false;
            }
            self.to.free.notify_one();
        }
    }

    pub fn finish(&mut self) {
        self.write();
        self.release();
    }
}
