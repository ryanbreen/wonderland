//! What the server has: sessions with windows with panes, clients, and everything that belongs to them.
use crate::{
    client::Client,
    history::History,
    jobs::Job,
    keys::Key,
    layout,
    mode::Mode,
    options::{self, Options, Value},
    queue::{Queue, Timer, Waiter},
};
use bu_sys::events::Poller;
use libvt::TermEmu;
use std::{
    collections::{BTreeMap, VecDeque},
    fs::File,
    os::unix::net::UnixListener,
    path::PathBuf,
    rc::Rc,
    time::Instant,
};

/// The variables that programs get. One without a value is taken from them.
#[derive(Clone, Debug, Default)]
pub struct Environment(pub BTreeMap<String, Variable>);

#[derive(Clone, Debug, Default)]
pub struct Variable {
    pub value: Option<String>,
    /// Programs do not get it.
    pub hidden: bool,
}

impl Environment {
    pub fn set(&mut self, name: &str, value: Option<&str>, hidden: bool) {
        self.0.insert(
            name.to_owned(),
            Variable {
                value: value.map(str::to_owned),
                hidden,
            },
        );
    }
    pub fn get(&self, name: &str) -> Option<&str> {
        self.0.get(name)?.value.as_deref()
    }
}

pub struct Session {
    pub id: u32,
    pub name: String,
    pub path: String,
    pub created: i64,
    pub activity: i64,
    pub last_attached: i64,
    pub windows: BTreeMap<u32, Link>,
    pub current: u32,
    /// The windows that were the current one before, the latest last.
    pub last: Vec<u32>,
    pub options: Options,
    pub environment: Environment,
    /// Sessions of a group have the same windows.
    pub group: Option<String>,
    /// Counts up at each use, since times are only seconds.
    pub used: u64,
}

/// A window in a session.
#[derive(Clone, Copy, Debug, Default)]
pub struct Link {
    pub window: u32,
    pub bell: bool,
    pub activity: bool,
    pub silence: bool,
}

pub struct Window {
    pub id: u32,
    pub name: String,
    /// In the order of their numbers.
    pub panes: Vec<u32>,
    pub active: u32,
    /// The panes that were active before, the latest last.
    pub last: Vec<u32>,
    pub layout: layout::Cell,
    /// The layout behind a pane that has the whole window.
    pub unzoomed: Option<layout::Cell>,
    /// The layout before the last one that was chosen.
    pub old_layout: Option<String>,
    pub preset: Option<usize>,
    pub options: Options,
    pub w: usize,
    pub h: usize,
    /// The size of a cell in pixels, as programs in it hear it.
    pub cell: (usize, usize),
    /// Its size when no client has a say: the first one, or that of `resize-window`.
    pub manual: (usize, usize),
    pub activity: i64,
    pub heard: Instant,
    /// Its name will be compared with what runs in it.
    pub naming: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum End {
    Status(i32),
    Signal(i32),
    /// The program could not be asked.
    Unknown,
}

pub struct Pane {
    pub id: u32,
    pub window: u32,
    pub pid: i32,
    pub terminal: Option<File>,
    pub tty: String,
    pub vt: TermEmu,
    pub history: History,
    /// The bytes of an escape sequence that has not ended.
    pub unfinished: Vec<u8>,
    pub options: Options,
    pub path: String,
    /// The command, or nothing for a shell.
    pub command: Vec<String>,
    pub shell: String,
    pub title: String,
    /// What OSC 7 told.
    pub reported_path: String,
    /// The mode that has the pane is the last one.
    pub modes: Vec<Mode>,
    pub search: Option<(String, bool)>,
    pub ended: Option<End>,
    pub dead_since: i64,
    pub input_off: bool,
    pub pipe: Option<u64>,
    /// What waits for the program to read it.
    pub typed_ahead: bu_mux::program::Typed,
    pub x: usize,
    pub y: usize,
    /// Its colors, from `window-style` and `window-active-style`.
    pub unseen: bool,
    pub used: u64,
    /// The size that its terminal still has to get.
    pub resize_due: bool,
    /// A key went to its program, which has not written since.
    pub typed: bool,
    pub focused: bool,
    /// The colors that a client in control mode named for it.
    pub answered: [Option<libvt::Color>; 2],
    /// It has no program, and shows what commands give it.
    pub empty: bool,
}

pub struct Buffer {
    pub name: String,
    pub automatic: bool,
    pub data: Rc<Vec<u8>>,
    pub created: i64,
    pub order: u64,
}

/// Where an option is asked for.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Place {
    pub session: Option<u32>,
    pub window: Option<u32>,
    pub pane: Option<u32>,
}

/// A window of a session, by its number there.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Target {
    pub session: Option<u32>,
    pub index: Option<u32>,
    pub window: Option<u32>,
    pub pane: Option<u32>,
}

impl From<Target> for Place {
    fn from(target: Target) -> Self {
        Self {
            session: target.session,
            window: target.window,
            pane: target.pane,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Binding {
    pub list: Rc<crate::command::List>,
    pub note: String,
    pub repeats: bool,
}

pub struct Server {
    pub poller: Poller,
    pub listener: Option<UnixListener>,
    pub socket: PathBuf,
    pub start: i64,
    pub options: Options,
    pub session_options: Options,
    pub window_options: Options,
    pub environment: Environment,
    pub sessions: BTreeMap<u32, Session>,
    pub windows: BTreeMap<u32, Window>,
    pub panes: BTreeMap<u32, Pane>,
    pub clients: BTreeMap<u32, Client>,
    /// The numbers of the next session, window, pane, and client.
    pub next: [u32; 4],
    pub tables: BTreeMap<String, BTreeMap<Key, Binding>>,
    /// The tables as they are at first.
    pub usual_keys: BTreeMap<String, BTreeMap<Key, Binding>>,
    pub buffers: Vec<Buffer>,
    pub marked: Option<Target>,
    pub messages: VecDeque<(i64, u64, String)>,
    pub queues: BTreeMap<u32, Queue>,
    pub waiters: BTreeMap<u64, Waiter>,
    pub channels: BTreeMap<String, crate::run::Channel>,
    pub jobs: BTreeMap<u64, Job>,
    pub shown: BTreeMap<String, crate::jobs::Shown>,
    /// The shell commands that formats asked for, with the session for each.
    pub wanted: std::cell::RefCell<Vec<(String, Option<u32>)>>,
    /// While `display-message -v` waits for it, what is said about a format.
    pub told: std::cell::RefCell<Option<Vec<String>>>,
    pub timers: BTreeMap<(Instant, u64), Timer>,
    pub config_files: Vec<String>,
    pub config_errors: Vec<String>,
    /// Whether a client said what it wants, and whether the configuration was read for it.
    pub ready: bool,
    pub read_config: bool,
    pub served: bool,
    /// Windows may need other sizes.
    pub sizes_due: bool,
    /// The clients that wait until the configuration has run.
    pub held: Vec<u64>,
    /// Whether the lines of `history-file` were taken.
    pub read_history: bool,
    /// The other users who may come in, by their numbers, and whether they may change something.
    pub access: BTreeMap<u32, (String, bool)>,
    /// What clients read or write for commands.
    pub readings: BTreeMap<u64, crate::run::Reading>,
    /// What has come of files, for the commands that wait for it.
    pub answers: VecDeque<(u64, std::io::Result<Vec<u8>>)>,
    /// How many buffers got a name of their own.
    pub buffers_made: u64,
    /// What panes are read into.
    pub buffer: Vec<u8>,
    pub history: BTreeMap<&'static str, Vec<String>>,
    /// Counts up for each new job, timer, buffer, and use of a session.
    pub count: u64,
    pub zone: bu_time::Zone,
    pub names: bu_time::Times,
    pub leaving: bool,
    pub leaves_at: Option<Instant>,
    pub partings: bu_mux::direct::Partings,
    pub user: (u32, String),
    pub host: String,
}

pub use bu_mux::now;

impl Server {
    pub fn counted(&mut self) -> u64 {
        self.count += 1;
        self.count
    }

    /// The value of an option for a place, from the nearest that has it.
    pub fn option(&self, place: Place, name: &str) -> Option<&Value> {
        let scope = match options::find(name) {
            Some(spec) => spec.scope,
            None if name.starts_with('@') => {
                options::SERVER | options::SESSION | options::WINDOW | options::PANE
            }
            None => return None,
        };
        let of = |scoped: u8| scope & scoped != 0;
        let pane = place
            .pane
            .and_then(|id| self.panes.get(&id))
            .filter(|_| of(options::PANE))
            .map(|pane| &pane.options);
        let window = place
            .window
            .and_then(|id| self.windows.get(&id))
            .filter(|_| of(options::WINDOW))
            .map(|window| &window.options);
        let session = place
            .session
            .and_then(|id| self.sessions.get(&id))
            .filter(|_| of(options::SESSION))
            .map(|session| &session.options);
        let global = |scoped: u8, all| of(scoped).then_some(all);
        [
            pane,
            window,
            global(options::WINDOW, &self.window_options),
            session,
            global(options::SESSION, &self.session_options),
            global(options::SERVER, &self.options),
        ]
        .into_iter()
        .flatten()
        .find_map(|options| options.get(name))
    }

    pub fn text(&self, place: Place, name: &str) -> &str {
        match self.option(place, name) {
            Some(Value::Text(text)) => text,
            _ => "",
        }
    }
    pub fn number(&self, place: Place, name: &str) -> i64 {
        match self.option(place, name) {
            Some(Value::Number(n)) => *n,
            _ => 0,
        }
    }
    pub fn flag(&self, place: Place, name: &str) -> bool {
        self.number(place, name) != 0
    }
    pub fn key_option_at(&self, place: Place, name: &str) -> Option<Key> {
        match self.option(place, name) {
            Some(Value::Key(key)) => *key,
            _ => None,
        }
    }
    pub fn array(&self, place: Place, name: &str) -> Vec<(u32, String)> {
        match self.option(place, name) {
            Some(Value::Array(all)) => all.iter().map(|(&at, text)| (at, text.clone())).collect(),
            _ => Vec::new(),
        }
    }

    pub fn place_of_pane(&self, pane: u32) -> Place {
        Place {
            session: None,
            window: self.panes.get(&pane).map(|pane| pane.window),
            pane: Some(pane),
        }
    }

    /// The current window of a session, and its active pane.
    pub fn target_of(&self, session: u32) -> Target {
        let Some(own) = self.sessions.get(&session) else {
            return Target::default();
        };
        let window = own.window();
        let pane = window
            .and_then(|window| self.windows.get(&window))
            .map(|window| window.active);
        Target {
            session: Some(session),
            index: Some(own.current),
            window,
            pane,
        }
    }

    pub fn session_named(&self, name: &str) -> Option<&Session> {
        self.sessions.values().find(|session| session.name == name)
    }

    /// The clients of a session.
    pub fn attached(&self, session: u32) -> impl Iterator<Item = &Client> {
        self.clients
            .values()
            .filter(move |client| client.session == Some(session))
    }

    /// The sessions that have a window, each with its number there.
    pub fn links_of(&self, window: u32) -> Vec<(u32, u32)> {
        let links = self.sessions.values().flat_map(|session| {
            session
                .windows
                .iter()
                .map(move |(&index, link)| (session.id, index, link.window))
        });
        links
            .filter(|&(_, _, linked)| linked == window)
            .map(|(session, index, _)| (session, index))
            .collect()
    }

    /// In how many places a window is, where that of all sessions of a group is one.
    pub fn places_of(&self, window: u32) -> usize {
        let first = |session: u32| self.group_of(session).first().copied().unwrap_or(session);
        self.links_of(window)
            .into_iter()
            .map(|(session, index)| (first(session), index))
            .collect::<std::collections::BTreeSet<_>>()
            .len()
    }

    /// Whether two sessions are not the same and have the same windows.
    pub fn share_windows(&self, one: u32, other: u32) -> bool {
        one != other && self.group_of(one).contains(&other)
    }

    /// The other sessions of the group of one.
    pub fn group_of(&self, session: u32) -> Vec<u32> {
        let Some(group) = self
            .sessions
            .get(&session)
            .and_then(|session| session.group.as_ref())
        else {
            return vec![session];
        };
        self.sessions
            .values()
            .filter(|session| session.group.as_ref() == Some(group))
            .map(|session| session.id)
            .collect()
    }

    pub fn log(&mut self, message: &str) {
        let limit = self.number(Place::default(), "message-limit") as usize;
        let number = self.counted();
        self.messages.push_back((now(), number, message.to_owned()));
        while self.messages.len() > limit {
            self.messages.pop_front();
        }
    }

    /// The window at a place as the pane has it: what has the pane now, also behind others.
    pub fn index_of(&self, session: u32, window: u32) -> Option<u32> {
        self.sessions
            .get(&session)?
            .windows
            .iter()
            .find(|(_, link)| link.window == window)
            .map(|(&index, _)| index)
    }

    pub fn pane_number(&self, pane: u32) -> i64 {
        let Some(window) = self
            .panes
            .get(&pane)
            .and_then(|pane| self.windows.get(&pane.window))
        else {
            return 0;
        };
        let base = self.number(
            Place {
                window: Some(window.id),
                ..Place::default()
            },
            "pane-base-index",
        );
        base + window
            .panes
            .iter()
            .position(|&own| own == pane)
            .unwrap_or(0) as i64
    }

    pub fn redraw_session(&mut self, session: u32) {
        for client in self
            .clients
            .values_mut()
            .filter(|client| client.session == Some(session))
        {
            client.dirty = true;
        }
    }

    /// Draw anew what shows a window.
    pub fn redraw_window(&mut self, window: u32) {
        for (session, _) in self.links_of(window) {
            self.redraw_session(session);
        }
    }

    pub fn redraw_pane(&mut self, pane: u32) {
        if let Some(window) = self.panes.get(&pane).map(|pane| pane.window) {
            self.redraw_window(window);
        }
    }

    pub fn redraw_all(&mut self) {
        for client in self.clients.values_mut() {
            client.dirty = true;
        }
    }
}

impl Session {
    pub fn window(&self) -> Option<u32> {
        self.windows.get(&self.current).map(|link| link.window)
    }

    /// The number of the last window, if it is still there.
    pub fn last_index(&self) -> Option<u32> {
        self.last
            .iter()
            .rev()
            .copied()
            .find(|index| self.windows.contains_key(index))
    }
}

impl Window {
    /// The visible part of the layout: all panes, or the one that has the window.
    pub fn zoomed(&self) -> bool {
        self.unzoomed.is_some()
    }

    pub fn last_pane(&self) -> Option<u32> {
        self.last
            .iter()
            .rev()
            .copied()
            .find(|pane| self.panes.contains(pane))
    }

    /// The layout with all panes.
    pub fn full_layout(&self) -> &layout::Cell {
        self.unzoomed.as_ref().unwrap_or(&self.layout)
    }

    pub fn shows(&self, pane: u32) -> bool {
        self.layout.find(pane).is_some()
    }
}

impl Pane {
    pub fn size(&self) -> (usize, usize) {
        self.vt.size()
    }
    pub fn mode(&self) -> Option<&Mode> {
        self.modes.last()
    }
    pub fn is_dead(&self) -> bool {
        self.terminal.is_none()
    }
}
