//! Terminal input for a program that has not authenticated anyone yet. Reads
//! are unbuffered, so what is typed behind a prompt stays for the next
//! program. The echo flag comes back on return, on error, and on a signal.
use bu_sys::{
    accounts::session::{wait_ready, Ready, Secret, MAX_PASSWORD},
    handlers::caught,
    signal::{self, Sigaction},
    terminal::{cc, lflag, TCSANOW},
    Termios,
};
use std::{
    fs::File,
    io::{self, Read, Write},
    os::fd::BorrowedFd,
    time::{Duration, Instant},
};

/// EIO(3): the line was hung up.
const EIO: i32 = 5;

#[derive(Debug)]
pub enum Stop {
    /// End of input, or the line was hung up.
    End,
    Timeout,
    /// A signal from `Input::signals` arrived.
    Signal(i32),
    Failed(String),
}

pub struct Input<'a> {
    pub fd: BorrowedFd<'a>,
    /// A second descriptor for the same open file, for unbuffered reads and
    /// writes. Without one, the reads fail.
    file: Option<File>,
    /// Where the prompts go, if not there.
    output: Option<File>,
    pub deadline: Option<Instant>,
    /// Signals with a counting handler that end a wait.
    pub signals: &'a [i32],
    /// A signal that ends a wait each time that it is caught, and how often it was before.
    again: Option<(i32, u32)>,
}

/// Puts the terminal's modes back when dropped.
pub struct Modes<'a>(BorrowedFd<'a>, Termios);
impl<'a> Modes<'a> {
    pub fn change(
        fd: BorrowedFd<'a>,
        action: i32,
        edit: impl FnOnce(&mut Termios),
    ) -> Result<Self, Stop> {
        let failed = |e| Stop::Failed(format!("terminal: {}", bu_diag::file_error(&e)));
        let saved = bu_sys::terminal_attributes(fd).map_err(failed)?;
        let mut next = saved;
        edit(&mut next);
        let guard = Self(fd, saved);
        bu_sys::set_terminal_attributes(fd, action, &next).map_err(failed)?;
        Ok(guard)
    }
}
impl Drop for Modes<'_> {
    fn drop(&mut self) {
        let _ = bu_sys::set_terminal_attributes(self.0, TCSANOW, &self.1);
    }
}

/// Signal dispositions, put back when dropped.
pub struct Held(Vec<(i32, Sigaction)>);
impl Held {
    pub fn set(signals: &[i32], action: Sigaction) -> io::Result<Self> {
        let mut held = Self(Vec::new());
        held.add(signals, action)?;
        Ok(held)
    }
    /// The signals differ from those that are held already.
    pub fn add(&mut self, signals: &[i32], action: Sigaction) -> io::Result<()> {
        for &sig in signals {
            let mut old = Sigaction::default();
            signal::sigaction(sig, Some(&action), Some(&mut old))?;
            self.0.push((sig, old));
        }
        Ok(())
    }
    /// Leave out the signals that the caller ignores, and return the others.
    pub fn add_unless_ignored(
        &mut self,
        signals: &[i32],
        action: Sigaction,
    ) -> io::Result<Vec<i32>> {
        let mut added = Vec::new();
        for &sig in signals {
            let mut old = Sigaction::default();
            signal::sigaction(sig, None, Some(&mut old))?;
            if old.handler != signal::SIG_IGN {
                self.add(&[sig], action)?;
                added.push(sig);
            }
        }
        Ok(added)
    }
}
impl Drop for Held {
    fn drop(&mut self) {
        for (sig, old) in &self.0 {
            let _ = signal::sigaction(*sig, Some(old), None);
        }
    }
}

/// The signals that can be blocked.
pub fn all_signals() -> bu_sys::SignalSet {
    let mut set = bu_sys::SignalSet::default();
    for signal in (1..=signal::LAST_NAMED).filter_map(bu_sys::Signal::from_number) {
        if !matches!(signal, bu_sys::Signal::KILL | bu_sys::Signal::STOP) {
            set.insert(signal);
        }
    }
    set
}

impl<'a> Input<'a> {
    pub fn new(fd: BorrowedFd<'a>, deadline: Option<Instant>, signals: &'a [i32]) -> Self {
        Self {
            fd,
            file: fd.try_clone_to_owned().ok().map(File::from),
            output: None,
            deadline,
            signals,
            again: None,
        }
    }
    /// A signal with a counting handler that ends a wait too, but only if it comes from now on.
    pub fn stopped_by(self, sig: i32) -> Self {
        Self { again: Some((sig, caught(sig))), ..self }
    }
    /// The same with prompts to another descriptor. The input need not be a terminal.
    pub fn with_output(
        fd: BorrowedFd<'a>,
        output: BorrowedFd<'_>,
        deadline: Option<Instant>,
        signals: &'a [i32],
    ) -> Self {
        Self {
            output: output.try_clone_to_owned().ok().map(File::from),
            ..Self::new(fd, deadline, signals)
        }
    }
    /// Count these signals until the result is dropped, instead of letting
    /// them kill the process while the echo is off.
    pub fn catch(&self) -> io::Result<Held> {
        Held::set(self.signals, Sigaction::counted())
    }
    pub fn print(&self, mut text: &[u8]) {
        let Some(mut file) = self.output.as_ref().or(self.file.as_ref()) else {
            return;
        };
        while !text.is_empty() {
            match file.write(text) {
                Ok(n) if n > 0 => text = &text[n.min(text.len())..],
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                _ => return,
            }
        }
    }
    pub fn byte(&self) -> Result<u8, Stop> {
        // A signal can arrive between its check and the wait. Waking up ten
        // times a second bounds how long it goes unseen.
        const SLICE: Duration = Duration::from_millis(100);
        let mut byte = [0];
        let mut file = self
            .file
            .as_ref()
            .ok_or_else(|| Stop::Failed("read: no descriptor".into()))?;
        loop {
            if let Some(&sig) = self.signals.iter().find(|&&sig| caught(sig) != 0) {
                return Err(Stop::Signal(sig));
            }
            if let Some((sig, _)) = self.again.filter(|&(sig, before)| caught(sig) != before) {
                return Err(Stop::Signal(sig));
            }
            let mut left = None;
            if let Some(deadline) = self.deadline {
                left = Some(deadline.saturating_duration_since(Instant::now()));
                if left == Some(Duration::ZERO) {
                    return Err(Stop::Timeout);
                }
            }
            if !self.signals.is_empty() || self.again.is_some() {
                left = Some(left.map_or(SLICE, |left| left.min(SLICE)));
            }
            if let Some(left) = left {
                let mut fds = [Ready::new(self.fd, true, false)];
                match wait_ready(&mut fds, Some(left)) {
                    Ok(0) => continue,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Ok(_) => {}
                    Err(e) => {
                        return Err(Stop::Failed(format!(
                            "wait for input: {}",
                            bu_diag::file_error(&e)
                        )))
                    }
                }
            }
            match file.read(&mut byte) {
                Ok(0) => return Err(Stop::End),
                Err(e) if e.raw_os_error() == Some(EIO) => return Err(Stop::End),
                Ok(_) => return Ok(byte[0]),
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::Interrupted | io::ErrorKind::WouldBlock
                    ) => {}
                Err(e) => return Err(Stop::Failed(format!("read: {}", bu_diag::file_error(&e)))),
            }
        }
    }
    /// The bytes up to a line end. Longer input is refused, not truncated.
    fn collect(&self, line: &mut Vec<u8>, limit: usize) -> Result<(), Stop> {
        loop {
            match self.byte()? {
                b'\n' | b'\r' => return Ok(()),
                byte if line.len() < limit => line.push(byte),
                _ => return Err(Stop::Failed("input is too long".into())),
            }
        }
    }
    pub fn line(&self, limit: usize) -> Result<Vec<u8>, Stop> {
        let mut line = Vec::new();
        self.collect(&mut line, limit)?;
        Ok(line)
    }
    /// Read a password from a file or a pipe, whose end also ends the line.
    pub fn secret_line(&self) -> Result<Secret, Stop> {
        let mut secret = Secret(Vec::with_capacity(MAX_PASSWORD));
        match self.collect(&mut secret.0, MAX_PASSWORD) {
            Err(Stop::End) if !secret.0.is_empty() => Ok(secret),
            read => read.map(|()| secret),
        }
    }
    /// Print `prompt` and read a password with the echo off. Where the prompts go
    /// elsewhere, the input may be a file or a pipe.
    pub fn secret(&self, prompt: &[u8]) -> Result<Secret, Stop> {
        if self.output.is_some() && !bu_sys::isatty(self.fd) {
            self.print(prompt);
            return self.secret_line();
        }
        // The whole buffer exists up front: growing it would leave a copy of
        // the password in freed memory.
        let mut secret = Secret(Vec::with_capacity(MAX_PASSWORD));
        let modes = Modes::change(self.fd, bu_sys::terminal::TCSAFLUSH, |t| {
            t.c_lflag &= !(lflag::ECHO | lflag::ECHONL);
        })?;
        self.print(prompt);
        let read = self.collect(&mut secret.0, MAX_PASSWORD);
        drop(modes);
        self.print(b"\n");
        read.map(|()| secret)
    }
    /// The same with a star for each byte, and in the end every star goes.
    pub fn starred(&self, prompt: &[u8]) -> Result<Secret, Stop> {
        let read = self.keyed(prompt, true);
        self.print(b"\n");
        read.map(|(secret, _)| secret)
    }
    /// Read a password key by key, so that either end of a line ends it whatever the
    /// terminal makes of the Enter key, and say which one it was. The terminal's own
    /// keys for that take back the last byte or all of them.
    pub fn keyed(&self, prompt: &[u8], stars: bool) -> Result<(Secret, u8), Stop> {
        let (star, back): (&[u8], &[u8]) = if stars { (b"*", b"\x08 \x08") } else { (b"", b"") };
        let mut secret = Secret(Vec::with_capacity(MAX_PASSWORD));
        let mut keys = [0; 3];
        let modes = Modes::change(self.fd, bu_sys::terminal::TCSAFLUSH, |t| {
            keys = [cc::VERASE, cc::VKILL, cc::VEOF].map(|at| t.c_cc[at]);
            t.c_lflag &= !(lflag::ECHO | lflag::ECHONL | lflag::ICANON);
            t.c_cc[cc::VMIN] = 1;
            t.c_cc[cc::VTIME] = 0;
        })?;
        self.print(prompt);
        let [erase, kill, end] = keys;
        let take = |secret: &mut Secret, count: usize| {
            for _ in 0..count.min(secret.0.len()) {
                // The buffer is cleared as far as it is filled.
                if let Some(last) = secret.0.last_mut() {
                    *last = 0;
                }
                secret.0.pop();
                self.print(back);
            }
        };
        let read = loop {
            match self.byte() {
                Err(stop) => break Err(stop),
                Ok(end @ (b'\n' | b'\r')) => break Ok(end),
                // A key that is turned off is 0.
                Ok(byte) if byte != 0 && byte == end => {
                    break if secret.0.is_empty() {
                        Err(Stop::End)
                    } else {
                        Ok(byte)
                    };
                }
                Ok(byte) if byte != 0 && byte == erase => take(&mut secret, 1),
                Ok(byte) if byte != 0 && byte == kill => take(&mut secret, MAX_PASSWORD),
                Ok(byte) if secret.0.len() < MAX_PASSWORD => {
                    secret.0.push(byte);
                    self.print(star);
                }
                Ok(_) => break Err(Stop::Failed("input is too long".into())),
            }
        };
        for _ in 0..secret.0.len() {
            self.print(back);
        }
        drop(modes);
        read.map(|end| (secret, end))
    }
}

/// End the process by a signal it caught, as the caller's shell expects.
pub fn die(sig: i32) -> ! {
    let _ = signal::sigaction(sig, Some(&Sigaction::default_action()), None);
    let _ = bu_sys::SignalSet::default().restore();
    let _ = signal::kill(std::process::id() as i32, sig);
    std::process::exit(128 + sig)
}
