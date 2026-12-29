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
    time::{Duration, Instant},
};

pub struct Direct {
    file: File,
    make_raw: fn(&mut Termios),
    /// Its modes before the client began, as the client says. Nobody reads them again.
    before: Option<Termios>,
    /// Its modes while it is not as it was.
    ours: Option<Termios>,
    /// What ends the client's own last words, if it cannot say that itself.
    last: &'static [u8],
    /// What the terminal has not taken yet.
    waiting: VecDeque<u8>,
    /// What is typed is for the server.
    reads: bool,
    watched: Option<Interest>,
    token: u64,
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
        file.is_terminal().then_some(Self { file, make_raw, before: None, ours: None, last: b"", waiting: VecDeque::new(), reads: false, watched: None, token: 0 })
    }

    /// How it was before the client began.
    pub fn was(&mut self, before: Termios) { self.before = Some(before); }

    /// The client changes the modes itself, and the server only puts them right after it.
    pub fn keep(&mut self, theirs: Termios, last: &'static [u8]) { (self.ours, self.last) = (Some(theirs), last); }

    pub fn is_kept(&self) -> bool { !self.last.is_empty() }

    /// From now on it is the server's.
    pub fn take(&mut self) {
        self.reads = true;
        self.changed();
        if let Some(raw) = self.ours {
            let _ = bu_sys::set_terminal_attributes(self.file.as_fd(), TCSANOW, &raw);
            // This can differ in what the terminal does not have.
            self.ours = Some(bu_sys::terminal_attributes(self.file.as_fd()).unwrap_or(raw));
        }
    }

    /// It is not as it was, whoever does that.
    pub fn changed(&mut self) {
        self.ours = self.before;
        if let Some(modes) = &mut self.ours { (self.make_raw)(modes); }
    }

    /// The client has put it right.
    pub fn returned(&mut self) { self.ours = None; }

    /// What is typed is for others again.
    pub fn leave(&mut self) { self.reads = false; }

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
        self.token = token;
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

    /// The client is gone. If it could not put the terminal right, that is done here, and what the terminal does not take at
    /// once is a parting. Without that, nothing more is for this terminal.
    pub fn close(mut self, poller: &mut Poller, partings: &mut Partings) {
        self.reads = false;
        if let Some((ours, before)) = self.ours.zip(self.before) {
            // Whoever has the terminal by now may have modes of its own, but what is on the screen is still from here.
            let is_ours = bu_sys::terminal_attributes(self.file.as_fd()).is_ok_and(|now| now == ours);
            if is_ours { self.write(self.last); }
            self.flush();
            if is_ours { let _ = bu_sys::set_terminal_attributes(self.file.as_fd(), TCSANOW, &before); }
        } else { self.waiting.clear(); }
        self.watch(poller, self.token);
        if !self.waiting.is_empty() { partings.0.push((self, Instant::now() + PARTING)); }
    }
}

/// How long a terminal may take for its last bytes once its client is gone.
pub const PARTING: Duration = Duration::from_secs(5);

/// Terminals whose clients are gone, and which have yet to take what puts them right. Events for them come with the tokens
/// that their clients had.
#[derive(Default)]
pub struct Partings(Vec<(Direct, Instant)>);

impl Partings {
    pub fn is_empty(&self) -> bool { self.0.is_empty() }

    /// Show what they take now. One that is gone takes all, and nobody waits longer than `PARTING` for one that takes nothing.
    pub fn flush(&mut self, poller: &mut Poller) {
        self.0.retain_mut(|(direct, until)| {
            direct.flush();
            if *until <= Instant::now() { direct.waiting.clear(); }
            direct.watch(poller, direct.token);
            !direct.waiting.is_empty()
        });
    }

    /// The server ends, and nobody is left later who could do this.
    pub fn finish(mut self, poller: &mut Poller) {
        while !self.is_empty() {
            self.flush(poller);
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}
