//! The terminal of a client that the server reads and writes itself, so that no other process stands between a key and its
//! echo. The client opens it once more for that, and gives it away only to a server of its own user.
use bu_sys::{
    events::{Interest, Poller},
    terminal::TCSANOW,
    Termios,
};
use std::{
    collections::VecDeque,
    fs::File,
    io::{self, IsTerminal, Read, Write},
    os::fd::AsFd,
};

pub struct Direct {
    file: File,
    make_raw: fn(&mut Termios),
    /// What the server set, and what was there before.
    modes: Option<(Termios, Termios)>,
    /// What the terminal has not taken yet.
    waiting: VecDeque<u8>,
    /// What is typed is for the server.
    reads: bool,
    watched: Option<Interest>,
}

/// What came from a terminal.
pub enum Typed {
    Nothing,
    Bytes(Vec<u8>),
    /// It is gone.
    End,
}

impl Direct {
    /// Whatever a client sends, only a terminal is one.
    pub fn new(file: File, make_raw: fn(&mut Termios)) -> Option<Self> {
        file.is_terminal().then_some(Self { file, make_raw, modes: None, waiting: VecDeque::new(), reads: false, watched: None })
    }

    /// From now on it is the server's.
    pub fn take(&mut self) {
        self.reads = true;
        let Ok(now) = bu_sys::terminal_attributes(self.file.as_fd()) else { return };
        let mut raw = now;
        (self.make_raw)(&mut raw);
        let before = self.modes.map_or(now, |(_, before)| before);
        if raw != now && bu_sys::set_terminal_attributes(self.file.as_fd(), TCSANOW, &raw).is_err() { return; }
        self.modes = Some((bu_sys::terminal_attributes(self.file.as_fd()).unwrap_or(raw), before));
    }

    /// What is typed is for others again.
    pub fn leave(&mut self) { self.reads = false; }

    /// The client hears now what to do. If it is to have its terminal back, it puts the modes right.
    pub fn settle(&mut self) { if !self.reads { self.modes = None; } }

    pub fn waiting(&self) -> usize { self.waiting.len() }

    pub fn write(&mut self, bytes: &[u8]) { self.waiting.extend(bytes); }

    /// Show what it takes now. One that is gone takes all.
    pub fn flush(&mut self) {
        while !self.waiting.is_empty() {
            match self.file.write(self.waiting.as_slices().0) {
                Ok(count) if count > 0 => { self.waiting.drain(..count); }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                _ => self.waiting.clear(),
            }
        }
    }

    pub fn read(&mut self) -> Typed {
        let mut buffer = [0; 4096];
        if !self.reads { return Typed::Nothing; }
        match self.file.read(&mut buffer) {
            Ok(0) => Typed::End,
            Ok(count) => Typed::Bytes(buffer[..count].to_vec()),
            Err(error) if matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted) => Typed::Nothing,
            Err(_) => Typed::End,
        }
    }

    pub fn watch(&mut self, poller: &mut Poller, token: u64) {
        let wish = match (self.reads, self.waiting.is_empty()) {
            (true, true) => Some(Interest::Read),
            (true, false) => Some(Interest::Both),
            (false, false) => Some(Interest::Write),
            (false, true) => None,
        };
        if wish == self.watched { return; }
        let fd = self.file.as_fd();
        let done = match (self.watched, wish) {
            (None, Some(wish)) => poller.add(fd, token, wish),
            (_, Some(wish)) => poller.change(fd, token, wish),
            (_, None) => poller.remove(fd),
        };
        if done.is_ok() { self.watched = wish; }
    }

    /// The client is gone. If it could not put the terminal right, that is done here.
    pub fn close(mut self, poller: &mut Poller) {
        if self.watched.is_some() { let _ = poller.remove(self.file.as_fd()); }
        let Some((ours, before)) = self.modes else { return };
        self.flush();
        // Someone else may have the terminal by now.
        if bu_sys::terminal_attributes(self.file.as_fd()).is_ok_and(|now| now == ours) { let _ = bu_sys::set_terminal_attributes(self.file.as_fd(), TCSANOW, &before); }
    }
}
