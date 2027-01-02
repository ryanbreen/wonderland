//! The server of a session: one thread that waits for clients, for the programs in windows, and for the time to come.
use crate::{
    displays::{Hello, Leave},
    front,
    model::{Context, Id, Session, Settings, Timer, User, Visitor},
};
use bu_mux::{
    direct::Typed,
    front::Front,
    peer::{Peer, TERMINAL},
    text,
    wire::{Kind, Taken},
};
use bu_sys::{
    events::{Event, Interest, Poller},
    handlers,
    signal::{self, Sigaction, Signal, SignalSet},
};
use std::{
    collections::BTreeMap,
    io,
    os::{
        fd::AsFd,
        unix::{ffi::OsStrExt, net::UnixListener},
    },
    path::PathBuf,
    time::{Duration, Instant},
};

const LISTENER: u64 = 0;
pub const CLIENT: u64 = 1 << 60;
pub const WINDOW: u64 = 2 << 60;
pub const EXEC: u64 = 3 << 60;
pub const BACKTICK: u64 = 4 << 60;
pub const BLANKER: u64 = 5 << 60;
pub const LINE: u64 = 6 << 60;
const KIND: u64 = 7 << 60;

/// So long a new session waits for the client that started it.
const FIRST: Duration = Duration::from_secs(30);

/// What the first client says about a new session.
#[derive(Default)]
pub struct Start {
    pub all_capabilities: bool,
    /// No option and no command was given.
    pub plain: bool,
    pub config: Option<String>,
    pub escape: Option<String>,
    pub flow: Option<char>,
    pub lines: Option<usize>,
    pub interrupt: bool,
    pub title: Option<String>,
    pub log_file: Option<String>,
    pub log: bool,
    pub shell: Option<String>,
    pub term: Option<String>,
    pub words: Vec<String>,
    pub folder: PathBuf,
    pub name: String,
    pub host: String,
    pub encoding: crate::encoding::Encoding,
    pub detached: bool,
    pub size: (usize, usize),
}

/// Serve until there is nothing left to serve.
pub fn run(listener: UnixListener, path: PathBuf, start: Start) -> io::Result<()> {
    listener.set_nonblocking(true)?;
    let mut welcome = SignalSet::default();
    for signal in [Signal::CHLD, Signal::TERM, Signal::INT] {
        welcome.insert(signal);
        signal::sigaction(signal.number(), Some(&Sigaction::counted()), None)?;
    }
    // Terminals come and go. Its programs hear of the end of theirs as usual.
    signal::sigaction(signal::SIGHUP, Some(&Sigaction::ignore()), None)?;
    welcome.block()?;
    let mut poller = Poller::new()?;
    poller.add(listener.as_fd(), LISTENER, Interest::Accept)?;
    let detached = start.detached;
    let mut session = Session::new(poller, listener, path, start);
    if detached {
        session.begin(None);
    } else {
        session.after(FIRST, Timer::Nothing);
    }
    let mut children = 0;
    let mut events = Vec::new();
    loop {
        session.settle();
        if session.is_over() {
            break;
        }
        let limit = session
            .timers
            .first_key_value()
            .map(|((time, _), _)| time.saturating_duration_since(Instant::now()));
        session.poller.wait(&mut events, limit, welcome)?;
        if handlers::caught(signal::SIGTERM) + handlers::caught(signal::SIGINT) > 0
            && !session.leaving
        {
            session.leave();
        }
        let ended = handlers::caught(signal::SIGCHLD);
        for event in &events {
            session.handle(event);
        }
        if ended != children {
            children = ended;
            session.reap();
        }
        session.ring();
    }
    session.end();
    // With -D -m someone can still read this.
    for text in &session.untold {
        bu_sys::eprintln!("{text}");
    }
    Ok(())
}

impl Session {
    fn new(poller: Poller, listener: UnixListener, socket: PathBuf, start: Start) -> Self {
        let word = |word: std::ffi::OsString| text::from_bytes(word.as_bytes());
        let mut environment: BTreeMap<String, String> = std::env::vars_os()
            .map(|(name, value)| (word(name), word(value)))
            .collect();
        for name in ["STY", "WINDOW", "TERMCAP", "LINES", "COLUMNS", "WINDOWID"] {
            environment.remove(name);
        }
        let uid = bu_sys::user_ids().0;
        let name = bu_sys::accounts::user_by_id(uid)
            .map_or_else(|| uid.to_string(), |user| text::from_bytes(&user.name));
        let folder = std::env::current_dir().map_or_else(
            |_| "/".to_owned(),
            |folder| text::from_bytes(folder.as_os_str().as_bytes()),
        );
        let settings = Settings::new(&start, environment.get("SHELL").cloned());
        let escape = settings.escape;
        Self {
            poller,
            listener,
            socket,
            pid: std::process::id(),
            windows: BTreeMap::new(),
            displays: BTreeMap::new(),
            visitors: BTreeMap::new(),
            users: vec![User::new(&name, escape)],
            settings,
            binds: BTreeMap::from([(String::new(), crate::keys::usual_binds(escape))]),
            maps: crate::keys::usual_maps(),
            maps_version: 0,
            registers: BTreeMap::new(),
            layouts: Vec::new(),
            layout_last: None,
            backticks: BTreeMap::new(),
            digraphs: BTreeMap::new(),
            environment,
            folder,
            timers: BTreeMap::new(),
            count: 0,
            nested: 0,
            zone: bu_time::Zone::load(std::env::var("TZ").ok().as_deref())
                .unwrap_or_else(|_| bu_time::Zone::utc()),
            names: bu_time::Times::current(),
            leaving: false,
            leaves_at: None,
            partings: Default::default(),
            ready: false,
            first: None,
            first_until: Instant::now() + FIRST,
            unheard: Vec::new(),
            closing: Vec::new(),
            lost: Vec::new(),
            untold: Vec::new(),
            buffer: Vec::new(),
            picked: None,
            asleep: None,
            load: Default::default(),
            current: None,
            previous: None,
            parted: None,
            typed_lines: Vec::new(),
            tty: String::new(),
            start,
        }
    }

    /// Read the configuration and make the first windows.
    fn begin(&mut self, display: Option<Id>) {
        let context = display.map(|id| self.context_of(id)).unwrap_or_default();
        // The first windows ask how much room there is.
        if let Some(id) = display {
            self.arrange(id);
        }
        self.read_config(&context);
        if self.asleep.is_none() {
            self.begin_windows(display);
        }
    }

    /// After the configuration, even if that slept.
    pub fn begin_windows(&mut self, display: Option<Id>) {
        let words = std::mem::take(&mut self.start.words);
        let display = display.filter(|id| self.displays.contains_key(id));
        let context = display.map(|id| self.context_of(id)).unwrap_or_default();
        let mut failed = None;
        let notice = self.start.plain && self.windows.is_empty() && self.settings.startup_message;
        if !words.is_empty() || self.windows.is_empty() {
            let new = crate::windows::New {
                words,
                title: self.settings.shell_title.clone(),
                ..Default::default()
            };
            let configured = self.settings.new.clone();
            self.settings.given(&self.start);
            failed = self.new_window(&context, new).err();
            self.settings.new = configured;
        }
        self.ready = true;
        if let Some(id) = display {
            self.first_display(id);
            self.arrive(id, None);
            if notice && !self.windows.is_empty() {
                self.show_notice(id);
            }
        }
        // Only now does it stay on the screen.
        if let Some(message) = failed {
            self.say(&context, &message);
        }
        let waiting: Vec<Id> = self
            .visitors
            .values()
            .filter(|visitor| visitor.waits)
            .map(|visitor| visitor.id)
            .collect();
        for id in waiting {
            self.dismiss(id, 0, "");
        }
        // Those who came too early.
        let early: Vec<(Id, Hello)> = self
            .visitors
            .values_mut()
            .filter_map(|visitor| Some((visitor.id, visitor.hello.take()?)))
            .collect();
        for (id, hello) in early {
            self.greet(id, hello);
        }
        if self.windows.is_empty() {
            self.leave();
        }
    }

    /// Whether nothing is left for which the server should be there.
    fn is_over(&mut self) -> bool {
        if self.leaving {
            return self.displays.is_empty()
                && self.visitors.is_empty()
                && self.partings.is_empty()
                || self.leaves_at.is_some_and(|time| time <= Instant::now());
        }
        if self.ready || self.asleep.is_some() {
            return false;
        }
        // The client that started it went away before there was a session, or never came.
        self.first.map_or_else(
            || self.first_until <= Instant::now(),
            |first| !self.displays.contains_key(&first) && !self.visitors.contains_key(&first),
        )
    }

    /// Do all that can be done now, and show it.
    fn settle(&mut self) {
        if self.ready && !self.leaving && self.windows.is_empty() {
            self.leave();
        }
        self.partings.flush(&mut self.poller);
        let mut gone = Vec::new();
        let mut draws = true;
        while draws {
            self.draw_displays_due();
            draws = false;
            for display in self.displays.values_mut() {
                match display.peer.flush() {
                    Ok(caught_up) => draws |= caught_up,
                    Err(_) => gone.push(display.id),
                }
                display
                    .peer
                    .watch(&mut self.poller, CLIENT | u64::from(display.id), false);
            }
        }
        for visitor in self.visitors.values_mut() {
            if visitor.peer.flush().is_err() {
                gone.push(visitor.id);
            }
            visitor
                .peer
                .watch(&mut self.poller, CLIENT | u64::from(visitor.id), false);
        }
        for id in gone {
            self.lose(id);
        }
    }

    /// End all: the windows are gone, or someone asked for it.
    pub fn leave(&mut self) {
        if self.leaving {
            return;
        }
        self.leaving = true;
        let windows: Vec<Id> = self.windows.keys().copied().collect();
        for window in windows {
            self.close_window(window);
        }
        // Those who are there hear at the end what a log could not take.
        if self.closing.is_empty() {
            self.part();
        } else {
            self.tell_all("Waiting for the end of a log");
        }
    }

    /// Let all go who are there.
    pub fn part(&mut self) {
        self.leaves_at = Some(Instant::now() + Duration::from_secs(2));
        self.after(Duration::from_secs(2), Timer::Nothing);
        if !self.displays.values().any(|display| !display.ending)
            && !self.visitors.values().any(|visitor| visitor.waits)
        {
            self.untold.clone_from(&self.lost);
        }
        let ids: Vec<Id> = self.displays.keys().copied().collect();
        for id in ids {
            self.detach(id, Leave::Ended);
        }
        let waiting: Vec<Id> = self
            .visitors
            .values()
            .filter(|visitor| visitor.waits)
            .map(|visitor| visitor.id)
            .collect();
        for id in waiting {
            self.dismiss(id, u32::from(!self.lost.is_empty()), &self.lost.join("\n"));
        }
    }

    /// Leave no socket and no program behind.
    fn end(&mut self) {
        let ids: Vec<u32> = self.backticks.keys().copied().collect();
        for id in ids {
            self.remove_backtick(id);
        }
        // Whoever is still here could not put its terminal right, and nobody is left later who can.
        for (_, display) in std::mem::take(&mut self.displays) {
            display.peer.close(&mut self.poller, &mut self.partings);
        }
        let _ = std::fs::remove_file(&self.socket);
        std::mem::take(&mut self.partings).finish(&mut self.poller);
        crate::line::wait();
    }

    fn handle(&mut self, event: &Event) {
        let id = (event.token & !KIND) as u32;
        match event.token & KIND {
            CLIENT => {
                let from_terminal = event.token & TERMINAL != 0;
                let peer = self
                    .displays
                    .get_mut(&id)
                    .map(|display| &mut display.peer)
                    .or_else(|| self.visitors.get_mut(&id).map(|visitor| &mut visitor.peer));
                let Some(peer) = peer else { return };
                if event.writable && peer.waiting() > 0 && peer.flush().is_err() {
                    return self.lose(id);
                }
                match event.readable.then_some(from_terminal) {
                    Some(true) => match peer.typed() {
                        // There is no window any more for which a key or a command could be.
                        Typed::Bytes(bytes) => {
                            if !self.leaving {
                                self.typed(id, &bytes);
                            }
                        }
                        // Its terminal is gone.
                        Typed::End => self.lose(id),
                        Typed::Nothing => {}
                    },
                    Some(false) => self.hear(id),
                    None => {}
                }
            }
            WINDOW => {
                if event.readable && !self.read_window(id) {
                    return;
                }
                if event.writable {
                    self.flush_window(id);
                }
            }
            EXEC => {
                if event.readable && !self.read_exec(id, event.token) {
                    return;
                }
                if event.writable {
                    self.flush_exec(id);
                }
            }
            BACKTICK => self.read_backtick(id),
            BLANKER => self.read_blanker(id),
            LINE => self.hear_line(id),
            _ => self.welcome(),
        }
    }

    fn welcome(&mut self) {
        loop {
            let stream = match bu_mux::front::accept(&self.listener) {
                Ok(Some(stream)) => stream,
                Ok(None) => return,
                Err(wait) => {
                    let _ = self.poller.remove(self.listener.as_fd());
                    return self.after(wait, Timer::Listen);
                }
            };
            let Ok(uid) = bu_sys::socket::peer_user(stream.as_fd()) else {
                continue;
            };
            let own = bu_sys::user_ids().0;
            // Others come in only once their users are known.
            if uid != own
                && uid != 0
                && !(self.settings.multiuser && self.known_user(uid).is_some())
            {
                continue;
            }
            if stream.set_nonblocking(true).is_err() {
                continue;
            }
            let id = self.counted() as Id;
            if self
                .poller
                .add(stream.as_fd(), CLIENT | u64::from(id), Interest::Read)
                .is_err()
            {
                continue;
            }
            let mut peer = Peer::new(stream);
            peer.send(Kind::Welcome, front::GREETING.as_bytes());
            self.visitors.insert(id, Visitor::new(id, peer, uid));
        }
    }

    /// Take what a client says.
    fn hear(&mut self, id: Id) {
        let own = bu_sys::user_ids().0;
        // The first word can have a terminal with it.
        let takes = self
            .visitors
            .get(&id)
            .filter(|visitor| !visitor.greeted && visitor.uid == own)
            .map(|_| <front::Client as Front>::make_raw as fn(&mut _));
        let mut first = true;
        loop {
            let peer = self
                .displays
                .get_mut(&id)
                .map(|display| &mut display.peer)
                .or_else(|| self.visitors.get_mut(&id).map(|visitor| &mut visitor.peer));
            let Some(peer) = peer else { return };
            if std::mem::take(&mut first) {
                match peer.read(takes) {
                    Ok(0) => return self.lose(id),
                    Err(error)
                        if matches!(
                            error.kind(),
                            io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                        ) =>
                    {
                        return
                    }
                    Err(_) => return self.lose(id),
                    Ok(_) => {}
                }
            }
            let (kind, body) = match peer.frames.next() {
                Ok(Some(frame)) => frame,
                Ok(None) => return,
                Err(_) => return self.lose(id),
            };
            if let Some(visitor) = self.visitors.get_mut(&id) {
                if visitor.ending {
                    continue;
                }
                if visitor.greeted || kind != Kind::Hello {
                    return self.lose(id);
                }
                visitor.greeted = true;
                let Some(hello) = Hello::read(&body) else {
                    return self.lose(id);
                };
                self.greet(id, hello);
                continue;
            }
            match kind {
                // There is no window any more for which a key or a command could be.
                Kind::Input => {
                    if !self.leaving {
                        self.typed(id, &body);
                    }
                }
                Kind::Size => {
                    let mut fields = Taken(&body);
                    if let (Some(w), Some(h)) = (fields.number(), fields.number()) {
                        self.display_resized(id, (w as usize, h as usize));
                    }
                }
                Kind::Shown => {
                    if let Some(display) = self.displays.get_mut(&id) {
                        display.peer.shown(&body);
                    }
                }
                Kind::Returned => {
                    if let Some(display) = self.displays.get_mut(&id) {
                        display.peer.returned(&body);
                    }
                }
                Kind::Back => self.came_back(id),
                // Its terminal is gone.
                Kind::DataEnd => return self.lose(id),
                _ => return self.lose(id),
            }
        }
    }

    fn lose(&mut self, id: Id) {
        if let Some(visitor) = self.visitors.remove(&id) {
            visitor.peer.close(&mut self.poller, &mut self.partings);
        } else {
            self.lose_display(id);
        }
    }

    /// Let a client go with a status and a message.
    pub fn dismiss(&mut self, id: Id, status: u32, message: &str) {
        let Some(visitor) = self.visitors.get_mut(&id).filter(|visitor| !visitor.ending) else {
            return;
        };
        visitor.ending = true;
        visitor.peer.exit(status, &text::to_bytes(message));
    }

    /// A client says who it is and what it wants.
    fn greet(&mut self, id: Id, hello: Hello) {
        let Some(uid) = self.visitors.get(&id).map(|visitor| visitor.uid) else {
            return;
        };
        if self.leaving {
            return self.dismiss(id, 1, "[screen is terminating]");
        }
        // Root is the owner everywhere. Someone else can have been known until a moment ago.
        let Some(user) = self.known_user(uid).or((uid == 0).then_some(0)) else {
            return self.lose(id);
        };
        let first = !self.ready && self.first.is_none() && hello.flags & front::FIRST != 0;
        if first {
            self.first = Some(id);
        }
        if !self.ready && !first {
            // The session is only there once its first client has begun it.
            if let Some(visitor) = self.visitors.get_mut(&id) {
                visitor.hello = Some(hello);
            }
            return;
        }
        match hello.task {
            front::ATTACH => {
                self.tty.clone_from(&hello.tty);
                let fresh = hello.flags & front::FRESH != 0;
                match self.attach(id, &hello, user) {
                    Ok(()) if first => {
                        self.begin(Some(id));
                        if fresh {
                            self.tell(id, "New screen...");
                        }
                    }
                    Ok(()) => {}
                    Err(message) => self.dismiss(id, 0, &format!("{message}\r")),
                }
            }
            front::DETACH => {
                let leave = if hello.flags & front::POWER != 0 {
                    Leave::RemotePower
                } else {
                    Leave::Remote
                };
                let all: Vec<Id> = self
                    .displays
                    .values()
                    .filter(|display| user == 0 || display.user == user)
                    .map(|display| display.id)
                    .collect();
                for display in all {
                    self.detach(display, leave);
                }
                self.dismiss(id, 0, "");
            }
            front::READY => {
                if self.ready {
                    self.dismiss(id, 0, "");
                } else if let Some(visitor) = self.visitors.get_mut(&id) {
                    visitor.waits = true;
                }
            }
            task => {
                self.command_from(id, user, hello, task == front::QUERY);
                // It ended the session, and hears what a log could not take.
                if self.leaving && !self.closing.is_empty() {
                    if let Some(visitor) = self.visitors.get_mut(&id) {
                        visitor.waits = true;
                    }
                    return;
                }
                let status = self.visitors.get(&id).map_or(0, |visitor| visitor.status);
                if self.leaving {
                    return self.dismiss(
                        id,
                        status.max(u32::from(!self.lost.is_empty())),
                        &self.lost.join("\n"),
                    );
                }
                self.dismiss(id, status, "");
            }
        }
    }

    /// `-X` and `-Q`, and `screen` in a window of this session.
    fn command_from(&mut self, id: Id, user: usize, hello: Hello, asks: bool) {
        let display = self
            .displays
            .values()
            .filter(|display| display.user == user && !display.ending)
            .max_by_key(|display| display.typed_at)
            .map(|display| display.id);
        let mut window = match display {
            Some(id) => self.displays.get(&id).and_then(|display| display.window()),
            None => self.current,
        };
        if let Some(name) = &hello.pick {
            if name != "-" {
                window = match self.window_named(name) {
                    Some(window) => Some(window),
                    None => {
                        let message = "Could not find pre-select window.";
                        if asks {
                            self.answer_visitor(id, message, 1);
                        }
                        if let Some(display) = display {
                            self.tell(display, message);
                        }
                        return;
                    }
                };
            }
        }
        // The next one takes the message of the last one away.
        if let Some(display) = display {
            self.take_message(display);
        }
        let unseen = hello.flags & front::WITHIN != 0
            && self
                .windows
                .values()
                .find(|window| window.tty == hello.tty)
                .is_some_and(|window| self.showing(window.id).next().is_none());
        let folder = Some(hello.folder.clone()).filter(|folder| !folder.is_empty());
        let context = Context {
            display,
            window,
            user,
            from: "-X".to_owned(),
            asker: asks.then_some(id),
            folder,
            unseen,
            ..Context::default()
        };
        // The words of `screen` in a window are those of a shell, which has expanded them already.
        let words = if hello.flags & front::WITHIN != 0 {
            hello.words
        } else {
            hello
                .words
                .iter()
                .map(|word| crate::parse::word(word, &|name| self.variable(&context, name)))
                .collect()
        };
        self.run_words(&context, &words);
    }

    pub fn answer_visitor(&mut self, id: Id, text: &str, status: u32) {
        let Some(visitor) = self.visitors.get_mut(&id) else {
            return;
        };
        visitor.peer.print(&text::to_bytes(text));
        visitor.status = visitor.status.max(status);
    }

    /// Do what the time has come for.
    fn ring(&mut self) {
        let now = Instant::now();
        while let Some(entry) = self
            .timers
            .first_entry()
            .filter(|entry| entry.key().0 <= now)
        {
            let timer = entry.remove();
            self.timed(timer);
        }
    }

    fn timed(&mut self, timer: Timer) {
        match timer {
            Timer::Nothing => {}
            Timer::Listen => {
                let _ = self
                    .poller
                    .add(self.listener.as_fd(), LISTENER, Interest::Accept);
            }
            Timer::Message(id, number) => self.message_over(id, number),
            Timer::Keys(id, number) => self.keys_expired(id, number),
            Timer::Draw(id) => {
                if let Some(display) = self.displays.get_mut(&id) {
                    display.draw_due = false;
                }
            }
            Timer::Status(id) => {
                if let Some(display) = self
                    .displays
                    .get_mut(&id)
                    .filter(|display| display.status_due.is_some_and(|due| due <= Instant::now()))
                {
                    (display.status_due, display.dirty) = (None, true);
                }
            }
            Timer::Silence(id, number) => self.silence_over(id, number),
            Timer::Flush(id) => self.flush_log(id),
            Timer::Paste(id) => self.paste_more(id),
            Timer::Gone(id, pid) => {
                if self.windows.get(&id).is_some_and(|window| {
                    window.pid == pid
                        && (pid != 0 || window.program.is_none() && window.line.is_none())
                }) {
                    self.program_ended(id);
                }
            }
            Timer::Line(id) => self.line_is_late(id),
            Timer::Backtick(id, number) => self.refresh_backtick(id, number),
            Timer::Idle(id) => self.is_idle(id),
            Timer::Sleep(number) => {
                if self.asleep.as_ref().is_some_and(|(own, _)| *own == number) {
                    self.wake();
                }
            }
            Timer::Zombie(id) => self.revive(id),
            Timer::Logs => self.finish_logs(),
            Timer::Escape(id, number) => self.escape_expired(id, number),
        }
    }

    /// Go on with the lines after a `sleep`.
    pub fn wake(&mut self) {
        let Some((_, lines)) = self.asleep.take() else {
            return;
        };
        self.run_lines(lines);
        if !self.ready && self.asleep.is_none() {
            let first = self.displays.keys().next().copied();
            self.begin_windows(first);
        }
    }
}

#[cfg(test)]
mod tests;
