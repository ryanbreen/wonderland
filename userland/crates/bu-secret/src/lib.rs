//! A secret that a user types at a terminal, and that does not stay in memory.
#![forbid(unsafe_code)]
use bu_sys::{
    accounts::session::{wait_ready, Ready},
    handlers::caught,
    signal::{self, sigaction, Sigaction, SIGHUP, SIGINT, SIGQUIT, SIGTERM, SIGTSTP},
    terminal::{lflag, TCSADRAIN, TCSAFLUSH},
};
use std::{
    fs::File,
    io::{self, ErrorKind, Read, Write},
    ops::Deref,
    os::fd::AsFd,
    time::Duration,
};

/// The longest answer. The buffer never grows, so that no copy of a secret stays behind.
pub const MOST: usize = 4096;

/// An answer, or something else that does not stay in memory after this. One that does not know its
/// size from the start grows with `add`, which leaves nothing behind either.
#[derive(Default)]
pub struct Secret(pub Vec<u8>);
impl Secret {
    pub fn with_room(size: usize) -> Self {
        Self(Vec::with_capacity(size))
    }
    /// Add bytes. Without room for them, all of it moves to a larger buffer, and the old one is
    /// wiped.
    pub fn add(&mut self, more: &[u8]) {
        let (size, room) = (self.0.len() + more.len(), self.0.capacity());
        if size > room {
            let mut larger = Self::with_room(size.max(2 * room));
            larger.0.extend_from_slice(&self.0);
            *self = larger;
        }
        self.0.extend_from_slice(more);
    }
    /// Keep the first bytes alone.
    pub fn cut(&mut self, size: usize) {
        let size = size.min(self.0.len());
        bu_sys::wipe(&mut self.0[size..]);
        self.0.truncate(size);
    }
}
impl Drop for Secret {
    fn drop(&mut self) {
        // What was longer once has the rest behind its end.
        self.0.resize(self.0.capacity(), 0);
        bu_sys::wipe(&mut self.0);
    }
}
impl Deref for Secret {
    type Target = [u8];
    fn deref(&self) -> &[u8] {
        &self.0
    }
}

const CAUGHT: [i32; 5] = [SIGINT, SIGQUIT, SIGTERM, SIGHUP, SIGTSTP];
/// The answer of whoever is at the terminal. A signal takes effect after the terminal is as it
/// was, and the user is asked again if it did not end the program.
pub fn typed(terminal: &File, prompt: &str, shown: bool) -> io::Result<Option<Vec<u8>>> {
    loop {
        let seen = CAUGHT.map(caught);
        let mut before = [Sigaction::default(); 5];
        for (signal, before) in CAUGHT.into_iter().zip(&mut before) {
            sigaction(signal, Some(&Sigaction::counted()), Some(before))?;
        }
        let old = bu_sys::terminal_attributes(terminal.as_fd())?;
        let mut hidden = old;
        if !shown {
            hidden.c_lflag &= !(lflag::ECHO | lflag::ECHOE | lflag::ECHOK | lflag::ECHONL);
        }
        // What was typed ahead of a question is no answer to it.
        let action = if shown { TCSADRAIN } else { TCSAFLUSH };
        bu_sys::set_terminal_attributes(terminal.as_fd(), action, &hidden)?;
        let came = || {
            let mut all = CAUGHT.into_iter().zip(seen);
            all.find(|(signal, seen)| caught(*signal) != *seen)
        };
        let answer = line(terminal, prompt, || came().is_some());
        bu_sys::set_terminal_attributes(terminal.as_fd(), TCSADRAIN, &old)?;
        if !shown {
            (&*terminal).write_all(b"\n")?;
        }
        for (signal, before) in CAUGHT.into_iter().zip(&before) {
            sigaction(signal, Some(before), None)?;
        }
        let Some((signal, _)) = came() else {
            return answer;
        };
        signal::kill(std::process::id() as i32, signal)?;
        // Whoever counts the signals has to learn of this one before the user can go on.
        let own = CAUGHT.iter().position(|one| *one == signal);
        if own.is_some_and(|at| before[at].handler == Sigaction::counted().handler) {
            return Ok(None);
        }
    }
}
/// Show the prompt, and read a line without its end. Nothing means that the input ended.
fn line(
    mut terminal: &File,
    prompt: &str,
    stopped: impl Fn() -> bool,
) -> io::Result<Option<Vec<u8>>> {
    terminal.write_all(b"\r")?;
    terminal.write_all(prompt.as_bytes())?;
    let mut answer = Vec::with_capacity(MOST);
    let mut key = [0];
    loop {
        // A signal can come just before the wait.
        let mut ready = [Ready::new(terminal.as_fd(), true, false)];
        let waited = wait_ready(&mut ready, Some(Duration::from_secs(1)));
        if stopped() {
            bu_sys::wipe(&mut answer);
            return Ok(None);
        }
        match waited {
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
            Ok(0) => continue,
            Ok(_) => {}
        }
        match terminal.read(&mut key) {
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
            Ok(0) if answer.is_empty() => return Ok(None),
            Ok(0) => break,
            Ok(_) if matches!(key[0], b'\r' | b'\n') => break,
            Ok(_) if answer.len() < MOST => answer.push(key[0]),
            Ok(_) => {}
        }
    }
    bu_sys::wipe(&mut key);
    Ok(Some(answer))
}
