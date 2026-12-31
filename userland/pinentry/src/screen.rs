//! The terminal: what is asked there, and what a person answers.
use bu_secret::Secret;
use bu_sys::{
    accounts::session::{wait_ready, Ready},
    handlers::caught,
    signal::{self, sigaction, Sigaction, SIGHUP, SIGINT, SIGQUIT, SIGTERM},
    terminal::{lflag, TCSAFLUSH, TCSANOW},
    Termios,
};
use std::{
    cell::Cell,
    fs::File,
    io::{self, ErrorKind, Read, Write},
    os::fd::{AsFd, BorrowedFd},
    time::{Duration, Instant},
};

/// Why there is no answer.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Stop {
    /// The user wants nothing more to do with it.
    Closed,
    Timeout,
    /// Whoever asked is gone, or the terminal is.
    Gone,
}
impl From<io::Error> for Stop {
    fn from(_: io::Error) -> Self {
        Self::Gone
    }
}
const CAUGHT: [i32; 4] = [SIGINT, SIGQUIT, SIGTERM, SIGHUP];
/// The longest passphrase that somebody can type.
const MOST: usize = 1024;

/// The terminal for as long as it shows no key that is pressed. Then it is as it was.
pub struct Screen<'a> {
    terminal: &'a File,
    /// This has something to read only when whoever asked is gone.
    asker: BorrowedFd<'a>,
    old: Termios,
    end: Option<Instant>,
    /// Nobody answers any more, in the middle of a line.
    is_over: Cell<bool>,
    seen: [u32; 4],
    before: [Sigaction; 4],
}
impl<'a> Screen<'a> {
    pub fn new(
        terminal: &'a File,
        asker: BorrowedFd<'a>,
        time: Option<Duration>,
    ) -> io::Result<Self> {
        // First what can fail before anything is changed.
        let old = bu_sys::terminal_attributes(terminal.as_fd())?;
        let seen = CAUGHT.map(caught);
        let mut before = [Sigaction::default(); 4];
        for (signal, before) in CAUGHT.into_iter().zip(&mut before) {
            sigaction(signal, Some(&Sigaction::counted()), Some(before))?;
        }
        // Whatever comes now, this puts all of it back.
        let own = Self {
            terminal,
            asker,
            old,
            end: time.map(|own| Instant::now() + own),
            is_over: Cell::new(false),
            seen,
            before,
        };
        let mut quiet = old;
        // Each key comes by itself, and Control-C is one of them.
        quiet.c_lflag &= !(lflag::ICANON
            | lflag::ISIG
            | lflag::ECHO
            | lflag::ECHOE
            | lflag::ECHOK
            | lflag::ECHONL);
        // What was typed ahead of a question is no answer to it.
        bu_sys::set_terminal_attributes(terminal.as_fd(), TCSAFLUSH, &quiet)?;
        Ok(own)
    }
    pub fn show(&self, text: &str) -> io::Result<()> {
        (&*self.terminal).write_all(text.as_bytes())
    }
    /// The next key.
    fn key(&self) -> Result<u8, Stop> {
        self.pressed().inspect_err(|_| self.is_over.set(true))
    }
    fn pressed(&self) -> Result<u8, Stop> {
        let mut key = [0];
        loop {
            if self.signal().is_some() {
                return Err(Stop::Gone);
            }
            let left = self
                .end
                .map(|end| end.checked_duration_since(Instant::now()));
            let left = match left {
                Some(None) => return Err(Stop::Timeout),
                Some(Some(left)) => left.min(Duration::from_secs(1)),
                // A signal can come just before the wait.
                None => Duration::from_secs(1),
            };
            let mut ready = [
                Ready::new(self.terminal.as_fd(), true, false),
                Ready::new(self.asker, true, false),
            ];
            match wait_ready(&mut ready, Some(left)) {
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(_) => return Err(Stop::Gone),
                Ok(0) => continue,
                Ok(_) if ready[1].ready => return Err(Stop::Gone),
                Ok(_) => {}
            }
            match (&*self.terminal).read(&mut key) {
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(_) | Ok(0) => return Err(Stop::Gone),
                // Control-C, and Control-backslash.
                Ok(_) if matches!(key[0], 3 | 28) => return Err(Stop::Closed),
                Ok(_) => return Ok(std::mem::take(&mut key[0])),
            }
        }
    }
    /// A line that nobody sees.
    pub fn line(&self) -> Result<Secret, Stop> {
        // It never grows, so that no copy stays behind.
        let mut own = Secret(Vec::with_capacity(MOST));
        loop {
            match self.key()? {
                b'\r' | b'\n' => break,
                4 if own.is_empty() => return Err(Stop::Closed),
                4 => break,
                8 | 127 => {
                    // A character of several bytes goes away as one.
                    while own.0.pop().is_some_and(|b| b & 0xc0 == 0x80) {}
                }
                // Control-U.
                21 => {
                    bu_sys::wipe(&mut own.0);
                    own.0.clear();
                }
                b if own.len() < MOST => own.0.push(b),
                _ => {}
            }
        }
        self.show("\n")?;
        Ok(own)
    }
    /// One of these letters, in any case.
    pub fn letter(&self, all: &str) -> Result<usize, Stop> {
        loop {
            self.show(&format!("[{all}]? "))?;
            let b = self.key()?;
            if (32..127).contains(&b) {
                self.show(&char::from(b).to_string())?;
            }
            self.show("\n")?;
            let own = all.bytes().position(|own| own.eq_ignore_ascii_case(&b));
            match own {
                Some(own) => return Ok(own),
                None => self.show("Invalid selection.\n")?,
            }
        }
    }
    pub fn any_key(&self) -> Result<(), Stop> {
        self.show("Press any key to continue.")?;
        self.key()?;
        Ok(self.show("\n")?)
    }
    /// The signal that came since the start.
    fn signal(&self) -> Option<i32> {
        let mut all = CAUGHT.into_iter().zip(self.seen);
        all.find(|(signal, seen)| caught(*signal) != *seen)
            .map(|own| own.0)
    }
}
impl Drop for Screen<'_> {
    fn drop(&mut self) {
        // Without a wait for a terminal that shows nothing more: there may be little time.
        let _ = bu_sys::set_terminal_attributes(self.terminal.as_fd(), TCSANOW, &self.old);
        let came = self.signal();
        for (signal, before) in CAUGHT.into_iter().zip(&self.before) {
            let _ = sigaction(signal, Some(before), None);
        }
        // What the terminal shows next begins on a line of its own. After Control-S this waits for
        // somebody, and a signal ends it.
        if self.is_over.get() {
            let _ = self.show("\n");
        }
        // It takes effect now that the terminal is as it was.
        if let Some(signal) = came {
            let _ = signal::kill(std::process::id() as i32, signal);
        }
    }
}
