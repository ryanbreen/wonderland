//! What the server knows of a client, and how it speaks to it.
use crate::{
    control::Control,
    keys::{Decoder, Key},
    menu::Overlay,
    model::{now, Environment, Server},
    prompt::Prompt,
    status::Line,
    terminal::{Screen, Terminal},
    wire::Kind,
};
use bu_mux::peer::Peer;
use std::{os::unix::net::UnixStream, time::Instant};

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
    pub peer: Peer,
    pub greeted: bool,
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
    /// How many of its last frames came right after the one before.
    pub busy: u8,
    /// The size of a character in pixels.
    pub cell: (u32, u32),
    pub features: String,
    pub utf8: bool,
    /// It speaks with lines, and has no terminal.
    pub control: Option<Box<Control>>,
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
    /// It belongs to another user who may only look, so what it asks for changes nothing but itself.
    pub is_guest: bool,
    pub ignores_size: bool,
    pub own_pane: bool,
    /// The panes that are active for this client alone.
    pub panes: std::collections::BTreeMap<u32, u32>,
    pub screen: Option<Screen>,
    /// The memory of the screen before that one. With `seen` it has the same glyphs as `screen`.
    pub spare: Vec<crate::cell::Glyph>,
    pub seen: Option<crate::draw::Seen>,
    /// Its terminal got what comes first, and not yet what comes last.
    has_begun: bool,
    /// It has yet to be asked what it can do.
    pub is_new: bool,
    pub dirty: bool,
    /// A pane that it shows has written something. For that alone, the status line is made anew only once a second.
    pub has_output: bool,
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
            id,
            peer: Peer::new(stream),
            uid,
            greeted: false,
            name: String::new(),
            term: String::new(),
            tty: String::new(),
            cwd: String::new(),
            pid: 0,
            user: String::new(),
            environment: Environment::default(),
            width: 80,
            height: 24,
            has_size: false,
            busy: 0,
            cell: (0, 0),
            features: String::new(),
            utf8: false,
            control: None,
            has_terminal: false,
            force_256: false,
            terminal: Terminal::default(),
            session: None,
            last_session: None,
            created: now(),
            activity: now(),
            used: 0,
            table: "root".to_owned(),
            repeats: None,
            table_number: 0,
            decoder: Decoder::default(),
            escape_number: 0,
            pastes: false,
            last_key: None,
            fast_keys: false,
            read_only: false,
            is_guest: false,
            ignores_size: false,
            own_pane: false,
            panes: std::collections::BTreeMap::new(),
            screen: None,
            spare: Vec::new(),
            seen: None,
            has_begun: false,
            is_new: false,
            dirty: false,
            has_output: false,
            drawn: Instant::now(),
            draw_due: false,
            rings: false,
            stopped: false,
            message: None,
            prompt: None,
            overlay: None,
            lines: Vec::new(),
            status_time: 0,
            pan: None,
            clicks: crate::mouse::Clicks::default(),
            status: 0,
            failed: false,
            ending: false,
            input: None,
            locked: false,
            focused: true,
        }
    }

    pub fn flag_names(&self) -> String {
        let control = self.control.as_deref();
        let pause = control
            .and_then(|control| control.pause_after)
            .map(|time| format!("pause-after={time}"));
        let flags = [
            (self.session.is_some(), "attached"),
            (self.focused, "focused"),
            (control.is_some(), "control-mode"),
            (self.ignores_size, "ignore-size"),
            (
                control.is_some_and(|control| control.no_output),
                "no-output",
            ),
            (
                control.is_some_and(|control| control.wait_exit),
                "wait-exit",
            ),
            (pause.is_some(), pause.as_deref().unwrap_or_default()),
            (self.read_only, "read-only"),
            (self.own_pane, "active-pane"),
            (self.stopped, "suspended"),
            (self.utf8, "UTF-8"),
        ];
        flags
            .iter()
            .filter(|(on, _)| *on)
            .map(|(_, name)| *name)
            .collect::<Vec<_>>()
            .join(",")
    }

    pub fn set_size(&mut self, size: (u32, u32), pixels: (u32, u32)) {
        self.has_size = true;
        let most = |n: u32, usual: usize| {
            if n == 0 {
                usual
            } else {
                (n as usize).min(10_000)
            }
        };
        (self.width, self.height) = (most(size.0, 80), most(size.1, 24));
        self.cell = (pixels.0 / self.width as u32, pixels.1 / self.height as u32);
    }

    /// The size of a cell in pixels, if its terminal tells it.
    pub fn pixels(&self) -> Option<(usize, usize)> {
        let (w, h) = self.cell;
        (self.control.is_none() && w > 0 && h > 0)
            .then_some((w.min(256) as usize, h.min(256) as usize))
    }

    pub fn send(&mut self, kind: Kind, body: &[u8]) {
        match kind {
            Kind::Output => crate::log::copy(body),
            kind => log!("to client {}: {kind:?}, {} bytes", self.id, body.len()),
        }
        self.peer.send(kind, body);
    }

    /// How much waits for it that it has not read, on its way and in control mode before that.
    pub fn behind(&self) -> usize {
        self.peer.waiting() + self.control.as_ref().map_or(0, |control| control.behind())
    }

    /// Text for its standard output.
    pub fn print(&mut self, text: &[u8]) {
        match &mut self.control {
            Some(control) => control.say(text),
            None => self.peer.print(text),
        }
    }

    /// Text for its standard error output.
    pub fn complain(&mut self, message: &str) {
        if let Some(control) = &mut self.control {
            return control.tell(message);
        }
        let mut bytes = crate::text::printable_error(message, self.utf8);
        bytes.push(b'\n');
        self.send(Kind::PrintError, &bytes);
    }

    /// Bytes for its terminal that are no part of the screen. One that is far behind misses them.
    pub fn send_raw(&mut self, bytes: &[u8]) {
        if self.control.is_none() && self.session.is_some() && !self.stopped && !self.locked {
            crate::log::copy(bytes);
            self.peer.offer(bytes);
        }
    }

    /// Say that it is to end.
    pub fn end(&mut self, message: &str) {
        if self.ending {
            return;
        }
        self.ending = true;
        log!("client {} ends: {message}", self.id);
        match &mut self.control {
            Some(control) => {
                control.give_last(&mut self.peer);
                let mut body = crate::wire::Fields::default();
                body.number(self.status);
                body.put(control.reason.as_bytes());
                body.number(u32::from(control.wait_exit));
                self.peer.send(Kind::Exit, &body.0);
            }
            None => self.peer.exit(self.status, message.as_bytes()),
        }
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
        if self.control.is_some() {
            return;
        }
        (self.screen, self.has_begun, self.is_new) = (None, true, true);
        let begin = self.terminal.begin();
        self.send(Kind::Output, &begin);
    }
}

/// The keys of the terminal's own entry, and `user-keys`.
pub fn known_keys(server: &Server, terminal: &Terminal) -> Vec<(Vec<u8>, Key)> {
    let mut all = crate::terminal::keys(terminal);
    for (at, text) in server.array(Default::default(), "user-keys") {
        let bytes = crate::text::to_bytes(&text);
        if !bytes.is_empty() {
            all.push((bytes, Key::new(crate::keys::Base::User(at as u16))));
        }
    }
    all
}
