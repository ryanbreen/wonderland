//! top(1) §4 and §5: what each key does, and the questions that some of them ask.
use super::{
    columns::{index, Room, FIELDS},
    delay,
    fields::Row,
    inspect::{self, Inspect},
    number,
    panel::Panel,
    sample::Frame,
    screens::{Fields, Palette},
    table::Tasks,
    window::{turn, Style, Window},
    Filter, Options, Predicate,
};
use bu_screen::{Key, Prompt};
use bu_sys::signal::{signame, LAST_NAMED, SIGHUP, SIGTERM};

/// What the screen shows.
#[derive(Default)]
pub(super) enum Place {
    #[default]
    Tasks,
    /// The second page, or the first.
    Help(bool),
    Fields(Fields),
    Palette(Palette),
    Inspect(Inspect),
}

/// A question on the message line.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(super) enum Ask {
    User {
        any: bool,
    },
    Filter {
        exact: bool,
    },
    Filters,
    /// The PID that no answer stands for, here and below.
    KillPid(Option<u32>),
    Signal(u32),
    /// For the group of the process, or for itself.
    NicePid(Option<u32>, bool),
    Nice(u32),
    Group(u32),
    Delay,
    Limit,
    /// The highest number of a memory node.
    Node(usize),
    Locate,
    Width,
    Window,
    Rename,
    Inspect(Option<u32>),
    /// In the text of `Y`.
    Find,
}

/// What only a terminal has.
#[derive(Default)]
pub(super) struct Session {
    pub place: Place,
    pub ask: Option<Ask>,
    /// The answer so far, and the ones before.
    pub line: Prompt,
    /// The first task in view, by its number there.
    pub first: Option<u32>,
    /// The PID of its process, if one can be meant without typing it.
    pub pid: Option<u32>,
    pub panel: Option<Panel>,
    pub element: Option<isize>,
    /// The newest is last.
    pub messages: Vec<Vec<u8>>,
    /// The rows for tasks in the current window, and the tasks that it has.
    pub page: usize,
    pub count: usize,
}

/// What is left to do for a key.
#[derive(PartialEq, Debug)]
pub(super) enum Action {
    Draw,
    /// Take a new sample.
    Refresh,
    /// The same, with a baseline for tasks that were not in view.
    Resample,
    Say(Vec<u8>),
    Save,
    Kill(u32, i32),
    Nice(u32, i32),
    Group(u32, i32),
    Quit,
}
use Action::{Draw, Say};
fn say(text: &str) -> Action {
    Say(text.into())
}
fn state(name: &str, on: bool) -> Action {
    Say(format!("{name} {}", if on { "On" } else { "Off" }).into())
}

/// The cells that Left and Right move in the last field.
const STOP: usize = 8;

/// signal(7) names and numbers through SIGRTMAX.
fn signal(raw: &[u8]) -> Option<i32> {
    if raw.is_empty() {
        return Some(SIGTERM);
    }
    if let Some(n) = number::<i32>(raw) {
        return (0..=64).contains(&n).then_some(n);
    }
    let name = raw.to_ascii_uppercase();
    let name = name.strip_prefix(b"SIG").unwrap_or(&name);
    (SIGHUP..=LAST_NAMED).find(|&n| signame(n).trim_start_matches("SIG").as_bytes() == name)
}
fn integer() -> Action {
    say("Unacceptable integer")
}
/// The PID that an answer names. An empty or negative one is the default, if there is
/// one, and 0 is this program.
fn target(raw: &[u8], default: Option<u32>, frame: &Frame) -> Result<Option<u32>, Action> {
    if raw.is_empty() {
        return Ok(default);
    }
    let pid = match number::<i32>(raw).ok_or_else(integer)? {
        0 => std::process::id(),
        n => match u32::try_from(n) {
            Ok(pid) => pid,
            Err(_) => return Ok(default),
        },
    };
    // Another process can have the number of a thread as its PID.
    let thread = |row: &&Row| row.stat.pid == pid && frame.pid(row) != pid;
    match frame.rows.iter().find(thread) {
        Some(row) => Err(Say(
            format!("{pid} is a thread of PID {}", frame.pid(row)).into()
        )),
        None => Ok(Some(pid)),
    }
}
fn ask_pid(what: &str, default: Option<u32>) -> String {
    let default = default.map(|pid| format!("[default pid = {pid}] "));
    format!("{what} {}", default.unwrap_or_default())
}

impl Options {
    /// A digit and the name of the current window.
    pub fn label(&self) -> Vec<u8> {
        let number = format!("{}:", self.current + 1);
        [number.as_bytes(), &self.name].concat()
    }
    /// Whether the screen waits, and no new sample is taken.
    pub fn paused(&self) -> bool {
        self.session.ask.is_some() || !matches!(self.session.place, Place::Tasks)
    }
    /// A message goes to the log too.
    pub fn log(&mut self, text: &[u8]) {
        let log = &mut self.session.messages;
        if log.len() == 10 {
            log.remove(0);
        }
        log.push(text.to_vec());
    }
    /// The question, and what was typed so far.
    pub fn question(&self) -> Option<Vec<u8>> {
        let text = match self.session.ask? {
            Ask::User { .. } => "Which user (blank for all) ".into(),
            Ask::Filter { exact } => {
                let kind = if exact {
                    "case sensitive"
                } else {
                    "ignoring case"
                };
                let n = self.predicates.len() + 1;
                format!("add filter #{n} ({kind}) as: [!]FLD?VAL ")
            }
            Ask::Filters => {
                let mut text = b"<Enter> to resume, filters: ".to_vec();
                if self.predicates.is_empty() {
                    text.extend(b"none");
                }
                for (i, p) in self.predicates.iter().enumerate() {
                    text.extend(if i == 0 { b"'".as_slice() } else { b" + '" });
                    text.extend(&p.raw);
                    text.push(b'\'');
                }
                return Some(text);
            }
            Ask::KillPid(pid) => ask_pid("PID to signal/kill", pid),
            Ask::Signal(pid) => format!("Send pid {pid} signal [15/sigterm] "),
            Ask::NicePid(pid, _) => ask_pid("PID to renice", pid),
            Ask::Nice(pid) => format!("Renice PID {pid} to value "),
            Ask::Group(pid) => format!("set pid {pid} AGNI value to "),
            Ask::Delay => format!("Change delay from {:.1} to ", self.delay.as_secs_f64()),
            Ask::Limit => format!(
                "Maximum tasks = {}, change to (0 is unlimited) ",
                self.limit
            ),
            Ask::Node(last) => format!("expand which numa node (0-{last}) "),
            Ask::Locate | Ask::Find => "Locate string ".into(),
            Ask::Width => format!(
                "width incr is {}, change to (0 default, -1 auto) ",
                self.extra_width
            ),
            Ask::Window => "Choose field group (1 - 4) ".into(),
            Ask::Rename => {
                let name = String::from_utf8_lossy(&self.name);
                format!("Rename window '{name}' to (1-3 chars) ")
            }
            Ask::Inspect(pid) => ask_pid("inspect at PID", pid),
        };
        Some(text.into())
    }

    pub fn key(&mut self, key: Key, frame: &Frame, size: (usize, usize)) -> Action {
        if let Some(ask) = self.session.ask.take() {
            return self.answer(ask, key, frame, size.1);
        }
        match std::mem::take(&mut self.session.place) {
            Place::Tasks => return self.command(key, frame, size),
            Place::Help(second) => {
                let stays = match key {
                    Key::Byte(b'q') | Key::Escape | Key::Enter => return Draw,
                    Key::Byte(b'h' | b'?') => true,
                    Key::Byte(b'a') if second => self.go(1),
                    Key::Byte(b'w') if second => self.go(3),
                    Key::Byte(n @ b'1'..=b'4') if second => {
                        self.current = usize::from(n - b'1');
                        true
                    }
                    _ => second,
                };
                self.session.place = Place::Help(stays);
            }
            Place::Fields(mut fields) => {
                if fields.key(&key, self) {
                    self.session.place = Place::Fields(fields);
                }
            }
            Place::Palette(mut palette) => {
                if palette.key(&key, self) {
                    self.session.place = Place::Palette(palette);
                }
            }
            Place::Inspect(mut inspect) => {
                let asked = inspect.key(&key, &frame.source.proc, self, size.0);
                let mut action = Draw;
                match asked {
                    inspect::Ask::End => return Draw,
                    inspect::Ask::Nothing => (),
                    inspect::Ask::Locate => self.session.ask = Some(Ask::Find),
                    inspect::Ask::Again => action = find(&mut inspect),
                }
                self.session.place = Place::Inspect(inspect);
                return action;
            }
        }
        Draw
    }
    /// Make the window that is `n` further the current one.
    pub fn go(&mut self, n: usize) -> bool {
        self.current = (self.current + n) % 4;
        true
    }

    /// A key while a question is open.
    fn answer(&mut self, ask: Ask, key: Key, frame: &Frame, width: usize) -> Action {
        if key == Key::Escape {
            self.session.line.clear();
            return Draw;
        }
        if ask == Ask::Window {
            if let Key::Byte(n @ b'1'..=b'4') = key {
                self.current = usize::from(n - b'1');
            }
            return Draw;
        }
        let Some(raw) = self.session.line.edit(key) else {
            self.session.ask = Some(ask);
            return Draw;
        };
        let text = raw.trim_ascii();
        match ask {
            Ask::Window | Ask::Filters => (),
            Ask::User { .. } if text.is_empty() => self.filter = None,
            Ask::User { any } => match Filter::new(text, any) {
                Some(filter) => self.filter = Some(filter),
                None => {
                    self.filter = None;
                    return say("Invalid user");
                }
            },
            Ask::Filter { .. } if text.is_empty() => (),
            Ask::Filter { exact } => match Predicate::parse(&raw, exact) {
                Ok(p) => self.predicates.push(p),
                Err(e) => return Say(e),
            },
            Ask::KillPid(pid) => match target(text, pid, frame) {
                Ok(pid) => self.session.ask = pid.map(Ask::Signal),
                Err(why) => return why,
            },
            Ask::Signal(pid) => match signal(text) {
                Some(0) => (),
                Some(n) => return Action::Kill(pid, n),
                None => return say("Invalid signal"),
            },
            Ask::NicePid(pid, group) => match target(text, pid, frame) {
                Ok(pid) if group => self.session.ask = pid.map(Ask::Group),
                Ok(pid) => self.session.ask = pid.map(Ask::Nice),
                Err(why) => return why,
            },
            Ask::Nice(_) | Ask::Group(_) | Ask::Delay | Ask::Limit | Ask::Node(_) | Ask::Width
                if text.is_empty() => {}
            Ask::Nice(pid) | Ask::Group(pid) => match number(text) {
                Some(n) if ask == Ask::Nice(pid) => return Action::Nice(pid, n),
                Some(n) => return Action::Group(pid, n),
                None => return integer(),
            },
            Ask::Delay => match delay(text) {
                Ok(d) => self.delay = d,
                Err(_) => return say("Unacceptable floating point"),
            },
            Ask::Limit => match number::<i32>(text).map(usize::try_from) {
                Some(Ok(n)) => self.limit = n,
                Some(Err(_)) => return say("Invalid maximum"),
                None => return integer(),
            },
            Ask::Node(last) => match number::<i32>(text).map(usize::try_from) {
                Some(Ok(n)) if n <= last => {
                    self.node = Some(n);
                    self.nodes = true;
                    self.cores = true;
                    self.adjacent = 1;
                }
                Some(_) => return say("invalid numa node"),
                None => return integer(),
            },
            Ask::Width => match number::<i32>(text) {
                Some(n @ 0..=512) => self.extra_width = n,
                Some(_) => self.extra_width = -1,
                None => return integer(),
            },
            Ask::Locate => {
                self.search = raw;
                return self.locate(frame, width);
            }
            Ask::Find => {
                if let Place::Inspect(inspect) = &mut self.session.place {
                    inspect.search = raw;
                    return find(inspect);
                }
            }
            Ask::Rename => {
                let (name, _) = super::line::cells(text, 3);
                if !name.is_empty() {
                    self.name = name;
                }
            }
            Ask::Inspect(pid) if text.is_empty() => {
                if let Some(pid) = pid {
                    self.session.place = Place::Inspect(Inspect::new(pid));
                }
            }
            Ask::Inspect(_) => match number::<i32>(text) {
                Some(0) => (),
                Some(n) => match target(text, None, frame) {
                    Ok(Some(pid)) if frame.row(pid).is_some() => {
                        self.session.place = Place::Inspect(Inspect::new(pid))
                    }
                    Err(refused) => return refused,
                    _ => return Say(format!("unable to inspect, pid {n} not found").into()),
                },
                None => return integer(),
            },
        }
        Draw
    }

    fn ask(&mut self, ask: Ask) -> Action {
        self.session.ask = Some(ask);
        Draw
    }

    /// A key while the tasks are in view.
    fn command(&mut self, key: Key, frame: &Frame, size: (usize, usize)) -> Action {
        if self.alternate && self.off && of_tasks(&key) {
            let label = String::from_utf8_lossy(&self.label()).into_owned();
            return Say(format!("Command disabled, activate {label} with '-' or '_'").into());
        }
        if self.secure && matches!(key, Key::Byte(b'k' | b'r' | b'd' | b's' | 18)) {
            return say("Unavailable in secure mode");
        }
        if !self.alternate && matches!(key, Key::Byte(b'a' | b'w' | b'_' | b'+' | b'-' | b'G')) {
            return say("Command disabled, 'A' mode required");
        }
        if let Some(panel) = Panel::of(&key) {
            let session = &mut self.session;
            session.panel = (session.panel != Some(panel)).then_some(panel);
            session.element = None;
            return Draw;
        }
        let key = match key {
            Key::Modified(tab, 1) if *tab == Key::Byte(9) => {
                let element = &mut self.session.element;
                *element = element.map(|n| n - 1);
                return Draw;
            }
            key => key,
        };
        let Key::Byte(b) = key else {
            return self.scroll(key, frame, size.1);
        };
        let (first, pid) = (self.session.first, self.session.pid);
        match b {
            b' ' => return Action::Refresh,
            b'q' => return Action::Quit,
            b'h' | b'?' => self.session.place = Place::Help(false),
            b'f' => self.session.place = Place::Fields(Fields::new(self)),
            b'Z' => self.session.place = Place::Palette(Palette::new(self)),
            b'W' => return Action::Save,
            9 => {
                let element = &mut self.session.element;
                *element = Some(element.map_or(0, |n| n + 1));
            }

            b'A' => self.alternate = !self.alternate,
            b'a' => _ = self.go(1),
            b'w' => _ = self.go(3),
            b'g' => return self.ask(Ask::Window),
            b'G' => return self.ask(Ask::Rename),
            b'-' => self.off = !self.off,
            b'_' => self.windows.iter_mut().for_each(|w| w.off = !w.off),
            b'=' | b'+' => {
                if b == b'=' {
                    self.reset();
                } else {
                    self.windows.iter_mut().for_each(Window::reset);
                }
                self.session.panel = None;
                if !self.pids.is_empty() {
                    self.pids.clear();
                    self.self_indices.clear();
                    return Action::Resample;
                }
            }

            b'0' => self.suppress_zero = !self.suppress_zero,
            b'B' => self.no_bold = !self.no_bold,
            b'b' => self.emphasis = !self.emphasis,
            b'x' => self.mark_sort = !self.mark_sort,
            b'y' => self.mark_running = !self.mark_running,
            b'z' => self.color = !self.color,
            b'J' => self.numeric_left = !self.numeric_left,
            b'j' => self.text_right = !self.text_right,
            b'C' => self.coordinates = !self.coordinates,
            b'E' => self.summary_scale = (self.summary_scale + 1) % 6,
            b'e' => self.task_scale = (self.task_scale + 1) % 5,
            5 => self.task_time = (self.task_time + 1) % 5,
            b'X' => return self.ask(Ask::Width),

            b'l' => self.hide_load = !self.hide_load,
            b't' => {
                let w: &mut Window = self;
                turn(&mut w.cpu_style, &mut w.hide_cpu);
            }
            b'm' => {
                let w: &mut Window = self;
                turn(&mut w.memory_style, &mut w.hide_memory);
            }
            b'1' => {
                self.cores = self.nodes || !self.cores;
                self.nodes = false;
                self.node = None;
                self.adjacent = 1;
            }
            b'2' | b'3' => {
                let nodes = frame.source.proc.memory_nodes();
                let Some((&last, _)) = nodes.last_key_value() else {
                    return say("sorry, NUMA extensions unavailable");
                };
                if b == b'3' {
                    return self.ask(Ask::Node(last));
                }
                if self.node.take().is_none() {
                    self.nodes = !self.nodes;
                }
                self.cores &= self.nodes;
                self.adjacent = 1;
            }
            b'4' => {
                self.cores = true;
                self.nodes = false;
                self.node = None;
                let graphs = self.cpu_style != Style::Text || self.memory_style != Style::Text;
                let most = match (graphs, size.1) {
                    (true, _) => 8,
                    (false, 81..) => 2,
                    _ => 1,
                };
                self.adjacent = if self.adjacent < most {
                    self.adjacent + 1
                } else {
                    1
                };
            }
            b'!' | b'5' if !self.cores || self.nodes => return say("wrong mode, command inactive"),
            b'!' => {
                let most = 16.min(frame.cpus.len() - 1);
                self.combine = if self.combine < most {
                    self.combine * 2
                } else {
                    1
                };
            }
            b'5' if frame.mixed(self) => self.kinds = (self.kinds + 1) % 4,
            b'5' => (),

            b'I' => {
                self.solaris = !self.solaris;
                return state("Irix mode", !self.solaris);
            }
            b'H' => {
                self.threads = !self.threads;
                return Action::Resample;
            }
            b'S' => {
                self.cumulative = !self.cumulative;
                return state("Cumulative time", self.cumulative);
            }
            b'c' => self.args = !self.args,
            b'i' => self.active = !self.active,
            b'n' | b'#' => return self.ask(Ask::Limit),
            b'u' | b'U' => return self.ask(Ask::User { any: b == b'U' }),
            b'o' | b'O' => return self.ask(Ask::Filter { exact: b == b'O' }),
            15 => return self.ask(Ask::Filters),

            b'M' => self.sort_by(index("%MEM")),
            b'N' => self.sort_by(index("PID")),
            b'P' => self.sort_by(index("%CPU")),
            b'T' => self.sort_by(index("TIME+")),
            b'R' => self.ascending = !self.ascending,
            b'<' | b'>' => {
                let fields = self.visible().collect::<Vec<_>>();
                let next = fields
                    .iter()
                    .position(|&field| field == self.order)
                    .and_then(|i| {
                        if b == b'<' {
                            i.checked_sub(1)
                        } else {
                            Some(i + 1)
                        }
                    })
                    .and_then(|i| fields.get(i));
                if let Some(&field) = next {
                    self.sort_by(field);
                }
            }
            b'V' => {
                self.forest = !self.forest;
                if self.visible().all(|field| field != index("COMMAND")) {
                    return state("Forest mode", self.forest);
                }
            }
            b'v' if self.forest => {
                if let Some(first) = first.filter(|first| !self.collapsed.remove(first)) {
                    self.collapsed.insert(first);
                }
            }
            b'F' if self.forest => {
                (self.focus, self.offset) = match (self.focus, first) {
                    (None, Some(first)) => (Some((first, self.offset)), 0),
                    (None, None) => (None, self.offset),
                    (Some((_, offset)), _) => (None, offset),
                };
            }
            b'v' | b'F' => (),

            b'L' => return self.ask(Ask::Locate),
            b'&' if self.search.is_empty() => {
                return say("Locate next inactive, use \"L\"");
            }
            b'&' => return self.locate(frame, size.1),

            b'd' | b's' => return self.ask(Ask::Delay),
            b'k' | b'r' | 18 | b'Y' if frame.rows.is_empty() => (),
            b'k' => return self.ask(Ask::KillPid(pid)),
            b'r' => return self.ask(Ask::NicePid(pid, false)),
            18 => return self.ask(Ask::NicePid(pid, true)),
            b'Y' => return self.ask(Ask::Inspect(pid)),
            _ => return say("Unknown command - try 'h' for help"),
        }
        Draw
    }

    fn scroll(&mut self, key: Key, frame: &Frame, width: usize) -> Action {
        let (page, tasks) = (self.session.page.max(1), self.session.count);
        let fields = self.visible().collect::<Vec<_>>();
        // The text of the last field scrolls when no other is in view.
        let alone = self.column + 1 == fields.len()
            && fields.last().is_some_and(|&f| FIELDS[f].room == Room::Rest);
        let end = Tasks::last_column(frame, self, width);
        let w: &mut Window = self;
        match key {
            Key::Enter => return Action::Refresh,
            Key::Up => w.offset = w.offset.saturating_sub(1),
            Key::Down => w.offset += 1,
            Key::PageUp => w.offset = w.offset.saturating_sub(page),
            Key::PageDown => w.offset += page,
            Key::Left if w.shift > 0 => w.shift = w.shift.saturating_sub(STOP),
            Key::Left => w.column = w.column.saturating_sub(1),
            Key::Right if alone => w.shift = (w.shift + STOP).min(512),
            Key::Right => w.column += 1,
            Key::Home => w.home(),
            Key::End => {
                w.offset = tasks.saturating_sub(page);
                w.column = end;
                w.shift = 0;
            }
            _ => return say("Unknown command - try 'h' for help"),
        }
        w.offset = w.offset.min(tasks.saturating_sub(1));
        w.column = w.column.min(fields.len().saturating_sub(1));
        Draw
    }

    /// Bring the next task with the string to the top, below the one that is there.
    fn locate(&mut self, frame: &Frame, width: usize) -> Action {
        if self.search.is_empty() {
            return Draw;
        }
        let tasks = Tasks::new(frame, self, self, width);
        let has = |i: &usize| {
            let line = tasks.plain(*i);
            line.windows(self.search.len()).any(|s| s == self.search)
        };
        match (self.offset + 1..tasks.len()).find(has) {
            Some(at) => self.offset = at,
            None => return Say(missing(&self.search, has(&self.offset))),
        }
        Draw
    }
}

/// `here` is whether there is one at the place where the search began.
fn missing(text: &[u8], here: bool) -> Vec<u8> {
    let another: &[u8] = if here { b"another " } else { b"" };
    [another, b"\"", text, b"\" not found"].concat()
}
fn find(inspect: &mut Inspect) -> Action {
    match inspect.locate() {
        Ok(()) => Draw,
        Err(here) => Say(missing(&inspect.search, here)),
    }
}

/// Whether a window whose tasks are hidden refuses the command.
fn of_tasks(key: &Key) -> bool {
    match key {
        Key::Byte(b) => b"cCFiJjLnoORSuUvVxyz#<>&\x0f".contains(b),
        key => matches!(
            key,
            Key::Up
                | Key::Down
                | Key::Left
                | Key::Right
                | Key::Home
                | Key::End
                | Key::PageUp
                | Key::PageDown
        ),
    }
}
