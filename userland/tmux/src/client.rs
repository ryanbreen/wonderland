//! What the server knows of a client, and how it speaks to it.
use crate::{
    keys::{Decoder, Key},
    menu::Overlay,
    model::{now, Environment, Server},
    prompt::Prompt,
    status::Line,
    terminal::{Screen, Terminal},
    wire::{self, Fields, Frames, Kind},
};
use bu_sys::events::Interest;
use std::{
    io::{self, Write},
    os::{fd::AsFd, unix::net::UnixStream},
    time::Instant,
};

/// With so much waiting for it, a client gets nothing more that is no part of the screen.
const MOST: usize = 1 << 24;

/// A message in the status line.
pub struct Message {
    pub text: String,
    /// Which of the messages it is, for the time at which it goes.
    pub number: u64,
    /// Keys do not take it away, or nothing but a key does.
    pub ignores_keys: bool,
}

pub struct Client {
    pub id: u32,
    pub stream: UnixStream,
    pub frames: Frames,
    pub greeted: bool,
    /// What waits for the client to read it.
    waiting: Vec<u8>,
    writes: bool,
    /// So many bytes went to its terminal that it has not shown yet.
    pub unshown: usize,
    pub written: u64,
    pub name: String,
    pub term: String,
    pub tty: String,
    pub cwd: String,
    pub pid: u32,
    pub uid: u32,
    pub user: String,
    pub environment: Environment,
    pub width: usize,
    pub height: usize,
    pub has_size: bool,
    /// It got a frame just before the last one.
    pub busy: bool,
    /// The size of a character in pixels.
    pub cell: (u32, u32),
    pub features: String,
    pub utf8: bool,
    pub control: bool,
    pub quiet: bool,
    pub has_terminal: bool,
    pub force_256: bool,
    pub terminal: Terminal,
    pub session: Option<u32>,
    pub last_session: Option<u32>,
    pub created: i64,
    pub activity: i64,
    /// Counts up with each use, since times are only seconds.
    pub used: u64,
    /// The table of the next key.
    pub table: String,
    /// The table was set for one key, or for more keys until a time.
    pub repeats: Option<Instant>,
    pub table_number: u64,
    pub decoder: Decoder,
    pub escape_number: u64,
    pub pastes: bool,
    pub last_key: Option<Instant>,
    pub fast_keys: bool,
    pub read_only: bool,
    pub ignores_size: bool,
    pub own_pane: bool,
    /// The panes that are active for this client alone.
    pub panes: std::collections::BTreeMap<u32, u32>,
    pub screen: Option<Screen>,
    /// Its terminal got what comes first, and not yet what comes last.
    has_begun: bool,
    /// It has yet to be asked what it can do.
    pub is_new: bool,
    pub dirty: bool,
    pub drawn: Instant,
    pub draw_due: bool,
    /// Its terminal is to ring with the next frame.
    pub rings: bool,
    pub stopped: bool,
    pub message: Option<Message>,
    pub prompt: Option<Prompt>,
    pub overlay: Option<Overlay>,
    pub lines: Vec<Line>,
    pub status_time: i64,
    /// How far a window that is larger than the terminal is moved, if not by the cursor.
    pub pan: Option<(usize, usize)>,
    pub clicks: crate::mouse::Clicks,
    /// Its status when it ends, and what it says.
    pub status: u32,
    /// A command of its own was refused.
    pub failed: bool,
    pub ending: bool,
    /// What a command waits for from its standard input.
    pub input: Option<(u64, Vec<u8>)>,
    pub locked: bool,
    pub focused: bool,
}

impl Client {
    pub fn new(id: u32, stream: UnixStream, uid: u32) -> Self {
        Self {
            id, stream, uid, frames: Frames::default(), greeted: false, waiting: Vec::new(), writes: false, unshown: 0, written: 0,
            name: String::new(), term: String::new(), tty: String::new(), cwd: String::new(), pid: 0, user: String::new(),
            environment: Environment::default(), width: 80, height: 24, has_size: false, busy: false, cell: (0, 0), features: String::new(), utf8: false, control: false,
            quiet: false, has_terminal: false, force_256: false, terminal: Terminal::default(), session: None, last_session: None,
            created: now(), activity: now(), used: 0, table: "root".to_owned(), repeats: None, table_number: 0, decoder: Decoder::default(),
            escape_number: 0, pastes: false, last_key: None, fast_keys: false, read_only: false, ignores_size: false, own_pane: false,
            panes: std::collections::BTreeMap::new(), screen: None, has_begun: false, is_new: false, dirty: false, drawn: Instant::now(), draw_due: false, rings: false, stopped: false, message: None,
            prompt: None, overlay: None, lines: Vec::new(), status_time: 0, pan: None, clicks: crate::mouse::Clicks::default(), status: 0, failed: false,
            ending: false, input: None, locked: false, focused: true,
        }
    }

    pub fn flag_names(&self) -> String {
        let flags = [(self.session.is_some(), "attached"), (self.focused, "focused"), (self.control, "control-mode"),
            (self.ignores_size, "ignore-size"), (self.read_only, "read-only"), (self.own_pane, "active-pane"), (self.stopped, "suspended"),
            (self.utf8, "UTF-8")];
        flags.iter().filter(|(on, _)| *on).map(|(_, name)| *name).collect::<Vec<_>>().join(",")
    }

    pub fn set_size(&mut self, size: (u32, u32), pixels: (u32, u32)) {
        self.has_size = true;
        let most = |n: u32, usual: usize| if n == 0 { usual } else { (n as usize).min(10_000) };
        (self.width, self.height) = (most(size.0, 80), most(size.1, 24));
        self.cell = (pixels.0 / self.width as u32, pixels.1 / self.height as u32);
    }

    pub fn has_waiting(&self) -> bool { !self.waiting.is_empty() }

    pub fn send(&mut self, kind: Kind, body: &[u8]) {
        self.waiting.extend_from_slice(&wire::frame(kind, body));
        if kind == Kind::Output {
            self.unshown += body.len();
            self.written += body.len() as u64;
        }
    }

    /// Text for its standard output.
    pub fn print(&mut self, text: &[u8]) {
        for part in text.chunks(1 << 20) { self.send(Kind::Print, part); }
    }

    /// Text for its standard error output.
    pub fn complain(&mut self, message: &str) {
        let mut bytes = crate::text::printable_error(message, self.utf8);
        bytes.push(b'\n');
        self.send(Kind::PrintError, &bytes);
    }

    /// Bytes for its terminal that are no part of the screen. One that is far behind misses them.
    pub fn send_raw(&mut self, bytes: &[u8]) {
        if self.session.is_some() && !self.stopped && !self.locked && self.waiting.len() <= MOST { self.send(Kind::Output, bytes); }
    }

    /// Give it what it can take now.
    pub fn flush(&mut self) -> io::Result<()> {
        while !self.waiting.is_empty() {
            match (&self.stream).write(&self.waiting) {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(count) => { self.waiting.drain(..count); }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    /// Whether it waits for more or less than before.
    pub fn watch(&mut self, poller: &mut bu_sys::events::Poller, token: u64) {
        let writes = !self.waiting.is_empty();
        if writes != self.writes {
            self.writes = writes;
            let _ = poller.change(self.stream.as_fd(), token, if writes { Interest::Both } else { Interest::Read });
        }
    }

    /// Say that it is to end.
    pub fn end(&mut self, message: &str) {
        if self.ending { return; }
        self.ending = true;
        let mut body = Fields::default();
        body.number(self.status);
        body.put(message.as_bytes());
        self.send(Kind::Exit, &body.0);
    }

    /// Give its terminal back.
    pub fn leave_terminal(&mut self) {
        let screen = self.screen.take();
        if std::mem::take(&mut self.has_begun) {
            let end = self.terminal.end(screen.as_ref());
            self.send(Kind::Output, &end);
        }
    }

    /// Take its terminal.
    pub fn enter_terminal(&mut self) {
        (self.screen, self.has_begun, self.is_new) = (None, true, true);
        let begin = self.terminal.begin();
        self.send(Kind::Output, &begin);
    }
}

/// The keys of the terminal's own entry, and `user-keys`.
pub fn known_keys(server: &Server, terminal: &Terminal) -> Vec<(Vec<u8>, Key)> {
    let mut all = terminal.keys();
    for (at, text) in server.array(Default::default(), "user-keys") {
        let bytes = crate::text::to_bytes(&text);
        if !bytes.is_empty() { all.push((bytes, Key::new(crate::keys::Base::User(at as u16)))); }
    }
    all
}
