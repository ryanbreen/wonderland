//! What a session is made of.
use crate::{copy::Copy, keys::Keys, log::Log, overlay::Pages, prompt::Prompt, regions::Layout};
use bu_mux::{
    cell::Glyph,
    history::History,
    peer::Peer,
    program::Typed,
    terminal::{Screen, Terminal},
};
use bu_sys::{events::Poller, Termios};
use libvt::TermEmu;
use std::{
    collections::{BTreeMap, VecDeque},
    fs::File,
    os::unix::net::UnixListener,
    path::PathBuf,
    time::{Duration, Instant},
};

pub type Id = u32;

/// On whose behalf, and for what, a command runs.
#[derive(Clone, Default)]
pub struct Context {
    pub display: Option<Id>,
    pub window: Option<Id>,
    pub user: usize,
    /// What comes before a complaint: a file, `-X`, or nothing.
    pub from: String,
    /// The client that gets the answer.
    pub asker: Option<Id>,
    /// The folder for a new window, if it is not the session's.
    pub folder: Option<String>,
    /// How deep files are read within files.
    pub depth: u32,
    /// The question that comes before it was answered.
    pub sure: bool,
    /// A new window is not shown, because the one that asked for it is not.
    pub unseen: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flow {
    Auto,
    On,
    Off,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lock {
    Off,
    Auto,
    On,
}

/// What a new window has.
#[derive(Clone)]
pub struct Defaults {
    pub flow: Flow,
    pub wrap: bool,
    pub monitor: bool,
    pub silence: bool,
    pub lines: usize,
    pub log: bool,
    pub slowpaste: u64,
    pub writelock: Lock,
    pub bce: bool,
    pub encoding: crate::encoding::Encoding,
    pub hstatus: String,
    pub dynamic_title: bool,
}

/// A command with its words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Action {
    pub name: &'static str,
    pub words: Vec<String>,
}

pub struct Exec {
    pub program: Option<File>,
    pub pid: i32,
    pub words: Vec<String>,
    /// What each of its three files is connected to, `.`, `!`, or `:`, and whether it gets what is typed anyway.
    pub files: [u8; 3],
    pub typed_to: bool,
    pub typed: Typed,
    /// The pipe to its input, what waits for that, and the pipe from it, each for `:`.
    pub feeds: Option<File>,
    pub waiting: Vec<u8>,
    pub gives: Option<File>,
}

pub struct Window {
    pub id: Id,
    pub number: u32,
    pub title: String,
    /// The last title that no program chose, for the names of files.
    pub given_title: String,
    /// The end of the prompt and the name of the shell, for a title that follows the commands.
    pub auto_title: Option<(String, String)>,
    /// Whether the next line that is typed is a command, and whether its name is in the next row.
    pub awaits: u8,
    pub hstatus: String,
    /// No words stand for the shell.
    pub words: Vec<String>,
    pub term: Option<String>,
    pub folder: String,
    /// What its programs have in their environment besides that of the session.
    pub environment: Vec<(String, String)>,
    pub program: Option<File>,
    pub pid: i32,
    pub tty: String,
    pub ended: Option<std::process::ExitStatus>,
    pub is_zombie: bool,
    /// It has a line of the computer in place of a program, whose bytes are in `program` once it is open.
    pub is_line: bool,
    pub line: Option<crate::line::Line>,
    pub vt: TermEmu,
    pub history: History,
    pub typed: Typed,
    pub paste: VecDeque<u8>,
    pub paste_due: bool,
    pub slowpaste: u64,
    pub flow: Flow,
    pub monitor: bool,
    pub silence: Option<u32>,
    pub heard: Instant,
    /// A key came since the program wrote.
    pub echoes: bool,
    /// The number of the timer that waits for silence, or 0.
    pub quiet: u64,
    // What the flags tell of a window that nobody looks at.
    pub bell: bool,
    pub active: bool,
    pub silent: bool,
    pub log: Option<Log>,
    pub lock: Lock,
    /// Who alone can write.
    pub writer: Option<usize>,
    pub bce: bool,
    pub encoding: crate::encoding::Encoding,
    pub reader: crate::encoding::Reader,
    pub dynamic_title: bool,
    pub group: Option<Id>,
    pub is_group: bool,
    pub exec: Option<Exec>,
    /// Someone is in copy mode, and nothing is read from the program until then.
    pub held: bool,
    /// When it was shown last, to find the one before.
    pub used: u64,
    pub access: BTreeMap<usize, u8>,
}

pub struct Message {
    pub text: String,
    pub shown: Instant,
    pub number: u64,
    /// It is in the title of the terminal, and not in the last row.
    pub in_title: bool,
    /// A key came since.
    pub old: bool,
}

pub enum Over {
    Pages(Pages),
    Windows(crate::lists::Windows),
    Displays(crate::lists::Displays),
    Copy(Box<Copy>),
    Prompt(Prompt),
}

pub struct Region {
    pub window: Option<Id>,
    pub x: usize,
    pub y: usize,
    pub w: usize,
    pub h: usize,
    /// The part of a bigger window that is in it begins here.
    pub left: usize,
    pub top: usize,
    pub over: Vec<Over>,
    /// The window that was last given the size of the region, and that size.
    pub fitted: Option<(Id, usize, usize)>,
}

pub struct Display {
    pub id: Id,
    pub peer: Peer,
    pub user: usize,
    pub tty: String,
    pub term: String,
    /// The modes that its terminal had before, which new windows have too.
    pub modes: Option<Termios>,
    pub terminal: Terminal,
    /// What puts a text in the title, what ends it, and what takes it away.
    pub hard: Option<[Vec<u8>; 3]>,
    /// What it reads and writes.
    pub encoding: crate::encoding::Encoding,
    pub reader: crate::encoding::Reader,
    pub w: usize,
    pub h: usize,
    pub shown: Option<Screen>,
    /// The memory of the one before, for the next one. With `seen` it has the same glyphs as `shown`.
    pub spare: Vec<Glyph>,
    pub seen: Option<crate::draw::Seen>,
    pub dirty: bool,
    pub drawn: Instant,
    pub busy: bool,
    pub draw_due: bool,
    pub layout: Layout,
    pub layout_number: Option<usize>,
    pub other: Option<Id>,
    pub message: Option<Message>,
    pub later: VecDeque<String>,
    pub last_message: String,
    pub keys: Keys,
    pub hard_shown: String,
    pub status_due: Option<Instant>,
    pub stopped: bool,
    /// A click gives a region the focus, and what the terminal reports now: 0, 1000, 1002, or 1003.
    pub mouse: bool,
    pub mouse_now: u16,
    /// Its output stands still after `xoff`.
    pub held: bool,
    /// The blanker, with its program and terminal, if it is a program.
    pub blanker: Option<Option<(File, i32)>>,
    /// The password that is asked for first, and then what is to be shown.
    pub pending: Option<Pending>,
    pub ending: bool,
    pub typed_at: Instant,
    /// Buttons of the mouse that are down.
    pub pressed: Option<crate::mouse::Press>,
    /// The rows that scrolled away go to the terminal, which keeps them itself: so many of a window did.
    pub scrolled: Option<(Id, u64)>,
}

/// A connection that is no display (yet).
pub struct Visitor {
    pub id: Id,
    pub peer: Peer,
    pub uid: u32,
    pub greeted: bool,
    pub ending: bool,
    pub status: u32,
    /// It goes once the session is ready.
    pub waits: bool,
    /// What it wants, until the session is ready for it.
    pub hello: Option<crate::displays::Hello>,
}

pub struct User {
    pub name: String,
    pub buffer: Vec<u8>,
    pub escape: (u8, u8),
    /// The bits for all windows and all commands, for a user who is not the owner.
    pub access: u8,
    pub runs: bool,
    pub commands: BTreeMap<String, bool>,
    pub group: Option<usize>,
    pub password: Option<String>,
    /// What others may do with new windows of this one.
    pub umask: BTreeMap<String, u8>,
}

/// A display whose user has yet to type the password.
pub struct Pending {
    pub password: String,
    pub pick: Option<String>,
    pub typed: Vec<u8>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hard {
    Last,
    First,
    Message,
    Ignore,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Timer {
    Nothing,
    /// The server listens again.
    Listen,
    Message(Id, u64),
    Keys(Id, u64),
    Draw(Id),
    Status(Id),
    Silence(Id, u64),
    Flush(Id),
    Paste(Id),
    Gone(Id, i32),
    /// A line should be open by now.
    Line(Id),
    Backtick(u32, u64),
    Idle(Id),
    Sleep(u64),
    Zombie(Id),
    Logs,
    /// An escape sequence in the input of a display did not go on.
    Escape(Id, u64),
}

pub struct Settings {
    pub new: Defaults,
    pub break_type: usize,
    pub msgwait: Duration,
    pub msgminwait: Duration,
    pub vbell: bool,
    pub vbellwait: Duration,
    pub bell_msg: String,
    pub activity: String,
    pub vbell_msg: String,
    pub silencewait: u32,
    pub caption: String,
    pub caption_always: bool,
    pub caption_top: bool,
    pub hard: Hard,
    pub hard_always: bool,
    /// Messages go to the title or the status line of the terminal, if there is one.
    pub hard_on: bool,
    pub hard_string: String,
    pub buffer_file: String,
    pub log_file: String,
    pub log_flush: u64,
    pub stamp: bool,
    pub stamp_after: u64,
    pub stamp_string: String,
    pub shell: String,
    pub shell_title: Option<String>,
    pub term: Option<String>,
    pub maptimeout: u64,
    pub startup_message: bool,
    pub zombie: Option<(u8, Option<u8>)>,
    pub zombie_onerror: bool,
    pub zombie_timeout: u64,
    pub hardcopy_append: bool,
    pub hardcopy_folder: Option<String>,
    pub idle: Option<(u64, Action)>,
    pub blanker: Vec<String>,
    pub detach_message: String,
    pub autodetach: bool,
    pub list_string: String,
    pub list_title: String,
    pub time_string: String,
    pub renditions: BTreeMap<&'static str, String>,
    pub attribute_colors: BTreeMap<char, String>,
    pub crlf: bool,
    pub ignorecase: bool,
    pub verbose: bool,
    pub maxwin: u32,
    pub mark_keys: BTreeMap<u8, u8>,
    pub autosave: bool,
    pub layout_attach: Option<usize>,
    pub altscreen: bool,
    pub mouse: bool,
    pub mode: u32,
    pub focus_least: (usize, usize),
    pub multiuser: bool,
    pub escape: (u8, u8),
    /// What `termcapinfo` and the like say: the names of terminals, and what they have or not, outside and in windows.
    pub capabilities: Vec<(String, String, String)>,
    pub password: Option<String>,
    /// What was looked for in copy mode last, and whether backward.
    pub wanted: (String, bool),
}

pub struct Session {
    pub poller: Poller,
    pub listener: UnixListener,
    pub socket: PathBuf,
    pub start: crate::server::Start,
    pub pid: u32,
    pub windows: BTreeMap<Id, Window>,
    pub displays: BTreeMap<Id, Display>,
    pub visitors: BTreeMap<Id, Visitor>,
    pub users: Vec<User>,
    pub settings: Settings,
    pub binds: BTreeMap<String, BTreeMap<u8, Action>>,
    /// The tables of `bindkey`: that of the user, the usual one, and that of copy mode.
    pub maps: [Vec<crate::keys::Mapped>; 3],
    pub registers: BTreeMap<u8, Vec<u8>>,
    pub layouts: Vec<Option<crate::regions::Saved>>,
    pub backticks: BTreeMap<u32, crate::backtick::Backtick>,
    pub digraphs: BTreeMap<(char, char), char>,
    pub environment: BTreeMap<String, String>,
    /// Goes up when one of the tables does change.
    pub maps_version: u64,
    /// The arrangement that the last display left with.
    pub layout_last: Option<usize>,
    /// The windows that were shown last, for the next display.
    pub current: Option<Id>,
    pub previous: Option<Id>,
    /// What the display that left last showed: the next one shows it again, whatever is made meanwhile.
    pub parted: Option<Id>,
    /// Command lines that were typed.
    pub typed_lines: Vec<String>,
    /// The terminal from which the last client came.
    pub tty: String,
    /// The folder of the session, which `chdir` changes.
    pub folder: String,
    pub timers: BTreeMap<(Instant, u64), Timer>,
    pub count: u64,
    /// How many registers are being typed, one within the other.
    pub nested: u32,
    pub zone: bu_time::Zone,
    pub names: bu_time::Times,
    pub leaving: bool,
    pub leaves_at: Option<Instant>,
    pub partings: bu_mux::direct::Partings,
    /// The configuration was read, and windows are there.
    pub ready: bool,
    /// The client that started the session, and until when it is waited for.
    pub first: Option<Id>,
    pub first_until: Instant,
    /// What went wrong while nobody was there to be told.
    pub unheard: Vec<String>,
    /// Logs without a window that have yet to be written to their end.
    pub closing: Vec<crate::log::Rest>,
    /// What logs without a window lack, for the next one who comes or for the end of the session.
    pub lost: Vec<String>,
    /// What logs lack, when the session ended and nobody was there to be told.
    pub untold: Vec<String>,
    pub buffer: Vec<u8>,
    /// The commands after a `sleep`, with their context.
    /// The window that the command just run made or chose, if it did, for those after it. It can be none.
    pub picked: Option<Option<Id>>,
    pub asleep: Option<(u64, VecDeque<(Context, String)>)>,
    /// The load averages, and when they were read.
    pub load: std::cell::RefCell<(Option<Instant>, String)>,
}

impl Session {
    pub fn counted(&mut self) -> u64 {
        self.count += 1;
        self.count
    }

    pub fn after(&mut self, wait: Duration, timer: Timer) {
        let number = self.counted();
        self.timers.insert((Instant::now() + wait, number), timer);
    }

    pub fn window(&self, id: Option<Id>) -> Option<&Window> {
        self.windows.get(&id?)
    }
    pub fn window_mut(&mut self, id: Option<Id>) -> Option<&mut Window> {
        self.windows.get_mut(&id?)
    }
    pub fn numbered(&self, number: u32) -> Option<&Window> {
        self.windows.values().find(|window| window.number == number)
    }

    /// Windows in the order of their numbers.
    pub fn in_order(&self) -> Vec<&Window> {
        let mut all: Vec<&Window> = self.windows.values().collect();
        all.sort_by_key(|window| window.number);
        all
    }

    /// The window that was used last, of those that suit.
    pub fn latest(&self, suits: impl Fn(&Window) -> bool) -> Option<Id> {
        self.windows
            .values()
            .filter(|window| suits(window))
            .max_by_key(|window| (window.used, std::cmp::Reverse(window.number)))
            .map(|window| window.id)
    }

    /// Displays that show a window.
    pub fn showing(&self, window: Id) -> impl Iterator<Item = &Display> {
        self.displays
            .values()
            .filter(move |display| display.layout.shows(window))
    }

    pub fn redraw_window(&mut self, window: Id) {
        for display in self
            .displays
            .values_mut()
            .filter(|display| display.layout.shows(window))
        {
            display.dirty = true;
        }
    }

    pub fn redraw_all(&mut self) {
        for display in self.displays.values_mut() {
            display.dirty = true;
        }
    }

    /// The name of the session without its number.
    pub fn name(&self) -> &str {
        &self.start.name
    }
    pub fn full_name(&self) -> String {
        format!("{}.{}", self.pid, self.start.name)
    }
}

impl Visitor {
    pub fn new(id: Id, peer: Peer, uid: u32) -> Self {
        Self {
            id,
            peer,
            uid,
            greeted: false,
            ending: false,
            status: 0,
            waits: false,
            hello: None,
        }
    }
}

impl Display {
    pub fn region(&self) -> &Region {
        self.layout.focused()
    }
    pub fn region_mut(&mut self) -> &mut Region {
        self.layout.focused_mut()
    }
    pub fn window(&self) -> Option<Id> {
        self.region().window
    }

    /// What lies over the window with the focus and takes the keys.
    pub fn over(&mut self) -> Option<&mut Over> {
        self.region_mut().over.last_mut()
    }

    /// Bytes that a program sends as often as it likes. A terminal that is lent, or that is far behind, misses them.
    pub fn offer(&mut self, bytes: &[u8]) {
        if !self.stopped && !self.ending {
            self.peer.offer(&self.recoded(bytes));
        }
    }

    /// What is drawn in UTF-8 for a terminal with another encoding. Only one for ISO 8859-1 is drawn like that.
    fn recoded<'a>(&self, bytes: &'a [u8]) -> std::borrow::Cow<'a, [u8]> {
        if self.encoding.has_table() {
            self.encoding.draw(bytes)
        } else {
            bytes.into()
        }
    }

    /// What the session itself has for the terminal, which there is little of while that does not keep up.
    pub fn send_raw(&mut self, bytes: &[u8]) {
        for part in self.recoded(bytes).chunks(1 << 16) {
            self.peer.send(bu_mux::wire::Kind::Output, part);
        }
    }
}

impl Window {
    pub fn size(&self) -> (usize, usize) {
        self.vt.size()
    }
}
