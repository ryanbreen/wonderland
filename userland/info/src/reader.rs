//! The reader on a terminal: windows, each with a mode line, and a line for messages
//! and answers. The layout and the messages follow the reference's screens in
//! suite/golden and the notes in suite/README.md.
use crate::{
    keys::{self, edit, plain, prefix, spelled, unknown, Command, Count, Edit, Question, NAMES},
    library::{entry, first_index, index, is_text, matching, Library, Place, Source},
    manual::{Manual, Page, Reference},
    settings::{values, variable, Keys, Settings, VARIABLES},
    view::{clipped, columns, shown, Look, Subject, View},
};
use bu_regex::{Options, Regex};
use bu_screen::{Decoder, Input, InputMode, Key, Screen, Terminal};
use std::{
    collections::VecDeque,
    io::{self, Write},
    ops::Range,
    process::ExitCode,
    rc::Rc,
    time::{Duration, Instant},
};

mod line;
mod named;
mod typed;
mod windows;

const WELCOME: &str = "This is Info. Type H for a list of keys, and q to quit.";
const LAST: &str = "No more nodes within this document";
const FIRST: &str = "No 'Prev' or 'Up' for this node within this document";
/// How long a counted move goes on before the keys are looked at.
const SLICE: Duration = Duration::from_millis(50);
/// Reports of the wheel, in the form that has numbers. DECSET 1000 and 1006 are xterm's.
const MOUSE: [&[u8]; 2] = [b"\x1b[?1000l\x1b[?1006l", b"\x1b[?1000h\x1b[?1006h"];
/// The lines that the wheel moves a window by.
const WHEEL: i64 = 3;

#[derive(Clone)]
struct Search {
    text: String,
    pattern: Rc<Regex>,
}

/// A match: in this node, or in another one of the manual.
struct Found {
    node: Option<usize>,
    at: Range<usize>,
    /// Whether the search went around an end of the manual.
    around: bool,
}

/// The match that the last search went to. It holds while the cursor is where that search put
/// it, and the next search goes on from there.
#[derive(Clone)]
struct Last {
    at: Range<usize>,
    /// For C-s and C-r, the end of the match that the cursor was put at. In a text without a
    /// newline at its end, the cursor itself can be one character before.
    side: Option<usize>,
    /// The cursor, and how many views are behind this one, which each move to a node changes.
    place: (usize, usize),
}

/// A move with a count that goes on.
struct Moving {
    command: Command,
    left: u64,
    /// How many times it can still go to a node: once for each node of the manual, because the
    /// nodes can point at each other in a loop.
    nodes: usize,
    /// How many views there were before it.
    depth: usize,
}

struct IndexSearch {
    text: String,
    hits: Vec<(Reference, String)>,
    next: usize,
    manual: Rc<Manual>,
}

struct Asking {
    question: Question,
    line: line::Line,
    note: String,
    /// The keys of one that has several.
    typed: Vec<Key>,
    /// Whether the next key goes into the answer as it is.
    quoted: bool,
    /// Whether the last key was TAB, and there was nothing to add.
    asked: bool,
    /// The names that complete the answer, in a window.
    list: Option<View>,
    /// The count for a command by name.
    count: Option<i64>,
}

/// What a file of keys, the options, and the variables say.
#[derive(Default)]
pub struct Habits {
    pub vi: bool,
    pub keys: Keys,
    pub settings: Settings,
}

struct Reader<'a> {
    library: &'a Library,
    /// The window with the cursor: what it shows, what it showed before, its lines of text,
    /// and whether long lines are cut in it.
    view: View,
    history: Vec<View>,
    tall: usize,
    cut: bool,
    /// The other windows, and how many of them are above this one.
    windows: Vec<windows::Window>,
    at: usize,
    size: (usize, usize),
    message: String,
    /// Whether to ring the bell.
    bell: bool,
    /// Whether to leave, and whether to draw the whole screen again.
    done: bool,
    redraw: bool,
    settings: Settings,
    keys: Keys,
    /// The keys of a command that has more, and its count.
    typing: Vec<Key>,
    number: Count,
    /// Whether the next keys are only described.
    describing: bool,
    cuts: line::Cuts,
    visited: Vec<Place>,
    tree: Option<named::Tree>,
    /// The text of the last search in all indices.
    apropos: String,
    /// The node that the window with footnotes is for.
    noted: String,
    /// The menu of several manuals or nodes, for a way back to it.
    several: Option<Subject>,
    /// How many lines a screen moves by, when a count said so.
    page: Option<usize>,
    search: Option<Search>,
    /// Whether the matches of the last search are marked.
    marked: bool,
    literal: bool,
    index: Option<IndexSearch>,
    asking: Option<Asking>,
    /// A search that goes on with each letter.
    typed: Option<typed::Typed>,
    last: Option<Last>,
    moving: Option<Moving>,
    /// The keys that came while a move went on.
    waiting: VecDeque<Key>,
    /// The column that moves by lines keep, past lines that are shorter.
    column: Option<usize>,
    vi: bool,
}

pub fn run(
    library: &Library,
    places: Vec<Place>,
    error: Option<String>,
    habits: Habits,
    index: Option<&str>,
    all: bool,
) -> ExitCode {
    match read(library, places, error, habits, index, all) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            crate::say(e);
            ExitCode::FAILURE
        }
    }
}

fn read(
    library: &Library,
    places: Vec<Place>,
    error: Option<String>,
    habits: Habits,
    index: Option<&str>,
    all: bool,
) -> io::Result<()> {
    let mut tty = Terminal::open_in(InputMode::Reader)?;
    let mut reader = Reader::new(library, &places, tty.size(), habits);
    reader.message = error.clone().unwrap_or_else(|| WELCOME.into());
    if places.len() > 1 && !all {
        let subjects = places.into_iter().map(|p| Subject::Place(p.source));
        reader.open_all(subjects.collect(), false);
    }
    if let (Some(text), None) = (index, error) {
        reader.message.clear();
        reader.find_index(text);
        reader.history.clear();
    }
    reader.settle();
    let mut screen = Screen::new(bu_sys::Stdout, false)?;
    let mut mouse = false;
    let result = go(&mut reader, &mut tty, &mut screen, &mut mouse);
    if mouse {
        track(false)?;
    }
    result
}

/// Have the terminal tell of the wheel, or not.
fn track(on: bool) -> io::Result<()> {
    bu_sys::Stdout.write_all(MOUSE[usize::from(on)])
}

fn go(
    reader: &mut Reader,
    tty: &mut Terminal,
    screen: &mut Screen<bu_sys::Stdout>,
    mouse: &mut bool,
) -> io::Result<()> {
    let mut decoder = Decoder::whole();
    while !reader.done {
        if std::mem::take(&mut reader.redraw) {
            screen.invalidate();
        }
        // With no time at all, no key that sends more than one byte would come through.
        let key_time = reader.settings.number("key-time").max(1);
        decoder.key_time = Some(Duration::from_millis(key_time as u64));
        if *mouse != reader.settings.on("mouse") {
            *mouse = !*mouse;
            track(*mouse)?;
        }
        if std::mem::take(&mut reader.bell) {
            if reader.settings.on("visible-bell") {
                // DECSCNM: the whole screen in reverse, and back.
                bu_sys::Stdout.write_all(b"\x1b[?5h")?;
                std::thread::sleep(SLICE);
                bu_sys::Stdout.write_all(b"\x1b[?5l")?;
            } else if reader.settings.on("errors-ring-bell") {
                screen.bell();
            }
        }
        let is_moving = reader.moving.is_some();
        if !is_moving {
            let (lines, row, column) = reader.draw();
            screen.draw_at(reader.size.0, reader.size.1, &lines, row + 1, column + 1)?;
        }
        let input = if is_moving {
            decoder.read(tty, Duration::ZERO)?
        } else if let Some(key) = reader.waiting.pop_front() {
            Input::Key(key)
        } else {
            decoder.read(tty, Duration::MAX)?
        };
        match input {
            Input::Key(key) if is_moving => reader.interrupt(key),
            Input::Key(key) => reader.press(key),
            Input::Eof | Input::Signal(_) => return Ok(()),
            Input::Suspend => {
                if *mouse {
                    track(false)?;
                }
                screen.suspend(tty, true)?;
                if *mouse {
                    track(true)?;
                }
            }
            Input::Resize => {
                reader.resize(tty.size());
                screen.invalidate();
            }
            Input::Timeout => reader.move_on(),
        }
    }
    Ok(())
}

/// The start of the text that all of the names share, in any case.
fn common<'n>(names: &[&'n str]) -> &'n str {
    let Some(first) = names.first() else {
        return "";
    };
    let mut end = first.len();
    for name in &names[1..] {
        let same = first
            .char_indices()
            .zip(name.chars())
            .find(|((_, a), b)| !a.to_lowercase().eq(b.to_lowercase()))
            .map_or(first.len().min(name.len()), |((at, _), _)| at);
        end = end.min(same);
    }
    while !first.is_char_boundary(end) {
        end -= 1;
    }
    &first[..end]
}

impl<'a> Reader<'a> {
    fn new(library: &'a Library, places: &[Place], size: (usize, usize), habits: Habits) -> Self {
        let subject = if places.len() > 1 {
            // --all, or several nodes: a menu of them.
            let mut text = b"Several nodes match.\n\n* Menu:\n\n".to_vec();
            for place in places {
                if let Source::Node(manual, node) = &place.source {
                    let name = &manual.nodes[*node].name;
                    let path = manual.path.display();
                    text.extend(format!("* {path} {name}: ({path}){name}.\n").bytes());
                }
            }
            Subject::Made {
                title: "*Matching nodes*".into(),
                text,
                manual: None,
            }
        } else {
            Subject::Place(places[0].source.clone())
        };
        let several = (places.len() > 1).then(|| subject.clone());
        let mut view = View::new(library, subject, size.1, false);
        if let [place] = places {
            view.point = place.point.min(view.page.text.len().saturating_sub(1));
        }
        let mut reader = Self {
            library,
            view,
            history: Vec::new(),
            tall: size.0.saturating_sub(2).max(1),
            cut: false,
            windows: Vec::new(),
            at: 0,
            size,
            message: String::new(),
            bell: false,
            done: false,
            redraw: false,
            settings: habits.settings,
            keys: habits.keys,
            typing: Vec::new(),
            number: Count::default(),
            describing: false,
            cuts: line::Cuts::default(),
            visited: Vec::new(),
            tree: None,
            apropos: String::new(),
            noted: String::new(),
            several,
            page: None,
            search: None,
            marked: false,
            literal: false,
            index: None,
            asking: None,
            typed: None,
            last: None,
            moving: None,
            waiting: VecDeque::new(),
            column: None,
            vi: habits.vi,
        };
        reader.apply();
        reader.show_cursor();
        reader.visit();
        reader
    }

    fn height(&self) -> usize {
        self.tall
    }

    /// Say what went wrong.
    fn fail(&mut self, message: impl Into<String>) {
        self.message = message.into();
        self.bell = true;
    }

    /// Move the window to have the cursor in it.
    fn show_cursor(&mut self) {
        let step = self.settings.number("scroll-step");
        self.view.show_point(self.tall, step);
    }

    /// Read all nodes on view again, after a variable changed how they show.
    fn read_again(&mut self) {
        let (library, width) = (self.library, self.size.1);
        let mut views: Vec<&mut View> = self.history.iter_mut().chain([&mut self.view]).collect();
        for window in &mut self.windows {
            views.push(&mut window.view);
        }
        for view in views {
            let row = view.top;
            *view = View::new(library, view.subject.clone(), width, false);
            view.top = row.min(view.rows.len() - 1);
            view.point = view.rows[view.top].bytes.start;
        }
        self.lay_out();
    }

    /// A key of the user.
    fn press(&mut self, key: Key) {
        if let (Key::Unknown(bytes), true) = (&key, self.settings.on("mouse")) {
            // A turn of the wheel, up or down.
            let up = bytes.starts_with(b"\x1b[<64;");
            if (up || bytes.starts_with(b"\x1b[<65;")) && self.asking.is_none() {
                self.typed = None;
                self.message.clear();
                self.by_lines(WHEEL, !up, false);
                self.settle();
            }
            return;
        }
        for key in plain(key) {
            if self.asking.is_some() {
                self.answer(key);
            } else if self.typed.is_some() {
                self.type_on(key);
            } else if self.describing {
                self.typing.push(key);
                let typed = std::mem::take(&mut self.typing);
                if self.describe_key(&typed) {
                    self.describing = false;
                } else {
                    self.typing = typed;
                }
            } else {
                self.command(key);
            }
        }
    }

    /// A key of a command.
    fn command(&mut self, key: Key) {
        self.message.clear();
        let before = prefix(&self.typing, self.vi);
        self.typing.push(key);
        let own = self.keys.window.look(&self.typing).is_some() || self.keys.window.alone;
        if let (Some(before), Some(key), false) = (before, self.typing.last(), own) {
            if self.number.take(before, key, self.vi) {
                self.typing.clear();
                return;
            }
        }
        match keys::look(&self.keys.window, &self.typing, self.vi) {
            keys::Look::Open => return,
            keys::Look::Found(command) => {
                self.typing.clear();
                let count = std::mem::take(&mut self.number).number();
                self.act(command, count);
            }
            keys::Look::None => {
                let count = std::mem::take(&mut self.number).number();
                let count = count.filter(|_| !self.vi).map(|n| format!("C-u {n} "));
                self.fail(unknown(&count.unwrap_or_default(), &self.typing));
            }
        }
        self.typing.clear();
    }

    /// The lines of a window, with its mode line.
    fn lines(&self, view: &View, height: usize, cut: bool, active: bool) -> Vec<Vec<u8>> {
        let width = self.size.1;
        let codes = ["match-style", "link-style", "active-link-style"];
        let codes = codes.map(|name| self.settings.style(name));
        let mut lines = view.painted(height, &self.looks(view, height, active), codes);
        lines.resize(height, Vec::new());
        let total = view.rows.len();
        let place = match (view.top, view.top + height >= total) {
            (0, true) => "All".into(),
            (0, false) => "Top".into(),
            (_, true) => "Bot".into(),
            (top, false) => format!("{:2}%", 100 * top / (total - height)),
        };
        let sign = if cut { '$' } else { '-' };
        let mode = format!("--{sign}--Info: {}, {total} lines --{place}", view.title());
        let mut mode = clipped(mode.as_bytes(), width);
        let used = bu_screen::columns(&mode);
        mode.resize(mode.len() + width - used, b'-');
        lines.push([b"\x1b[7m", &mode[..], b"\x1b[m"].concat());
        lines
    }

    /// The lines of the screen, and where the cursor is.
    fn draw(&self) -> (Vec<Vec<u8>>, usize, usize) {
        let (rows, width) = self.size;
        let mut lines = Vec::new();
        let mut cursor = (0, 0);
        let list = self.asking.as_ref().and_then(|asking| asking.list.as_ref());
        for n in 0..self.count() {
            let (view, mut tall, cut) = self.window(n);
            if n != self.at {
                lines.extend(self.lines(view, tall, cut, false));
                continue;
            }
            cursor = (
                (lines.len() + view.row(view.point)).saturating_sub(view.top),
                view.column(),
            );
            if let Some(list) = list {
                // Below this window, or in its place.
                let need = list.rows.len();
                if need + 3 <= tall {
                    tall -= need + 1;
                    lines.extend(self.lines(view, tall, cut, true));
                    tall = need;
                }
                lines.extend(self.lines(list, tall, false, false));
            } else {
                lines.extend(self.lines(view, tall, cut, true));
            }
        }
        let last = if let Some(asking) = &self.asking {
            let question = self.question(asking.question, asking.count);
            let question = question.as_bytes();
            let mut line = [question, asking.line.text(), asking.note.as_bytes()].concat();
            // A line that is too long gives up its start, and not what is typed.
            let mut column = columns(&[question, asking.line.before()].concat(), false);
            let mut start = 0;
            for (_, bytes) in bu_locale::units(&line) {
                if column < width {
                    break;
                }
                column = column.saturating_sub(columns(bytes, false));
                start += bytes.len();
            }
            line.drain(..start);
            cursor = (lines.len(), column);
            line
        } else if let Some(typed) = &self.typed {
            // The cursor stays in the text, at the match.
            typed.prompt(self.literal)
        } else if self.describing {
            let line = format!("Describe key: {}", spelled(&self.typing));
            cursor = (lines.len(), line.len());
            line.into_bytes()
        } else {
            self.message.as_bytes().to_vec()
        };
        lines.push(clipped(&last, width));
        lines.truncate(rows);
        (lines, cursor.0.min(rows - 1), cursor.1.min(width - 1))
    }

    /// What looks different in the window: the links, the one that RET follows, and the matches
    /// of the last search.
    fn looks(&self, view: &View, height: usize, active: bool) -> Vec<(Range<usize>, Look)> {
        let window = view.window(height);
        let next = self.under(|_| true).filter(|_| active).map(|r| r.start);
        let near = |r: &&Reference| r.start < window.end && window.start < r.label_end;
        let links = view.page.references.iter().filter(near);
        let mut looks: Vec<_> = links
            .map(|r| {
                let look = if next == Some(r.start) {
                    Look::Next
                } else {
                    Look::Link
                };
                (r.start..r.label_end, look)
            })
            .collect();
        let pattern = self
            .search
            .as_ref()
            .filter(|_| self.marked && active && self.settings.on("highlight-searches"));
        if let Some(Search { pattern, .. }) = pattern {
            let text = &view.page.text;
            let mut from = window.start;
            while from < window.end {
                let Ok(Some(found)) = pattern.find_at_bytes(text, from) else {
                    break;
                };
                if found.start < found.end && found.start < window.end {
                    looks.push((found.start..found.end, Look::Match));
                }
                let least = view.step(found.start, true).unwrap_or(text.len());
                from = found.end.max(least);
            }
        }
        looks
    }

    fn question(&self, question: Question, count: Option<i64>) -> String {
        match question {
            Question::Menu | Question::Reference => {
                let kind = match question {
                    Question::Menu => "Menu item",
                    _ => "Follow xref",
                };
                match self.default(question) {
                    Some(r) => format!("{kind} ({}): ", r.label),
                    None => format!("{kind}: "),
                }
            }
            Question::Node => "Goto node: ".into(),
            Question::Sequence => "Follow menus: ".into(),
            Question::Program => "Program: ".into(),
            Question::Index => "Index entry: ".into(),
            Question::IndexMenu => "Index topic: ".into(),
            Question::Search { back, exact } => {
                let kind = if self.literal {
                    "Search"
                } else {
                    "Regexp search"
                };
                let how = match (exact, back) {
                    (true, _) => " case-sensitively",
                    (false, true) => " backward",
                    (false, false) => "",
                };
                match &self.search {
                    Some(last) => format!("{kind}{how} [{}]: ", last.text),
                    None => format!("{kind}{how}: "),
                }
            }
            Question::Tree { .. } => {
                let title = self.view.title();
                let node = title.split_once(')').map_or(&title[..], |(_, node)| node);
                format!("Search under {node}: ")
            }
            Question::Apropos if self.apropos.is_empty() => "Index apropos: ".into(),
            Question::Apropos => format!("Index apropos [{}]: ", self.apropos),
            Question::Command => {
                let count = count.map(|n| format!("{n} ")).unwrap_or_default();
                format!("{count}M-x ")
            }
            Question::DescribeCommand => "Describe command: ".into(),
            Question::DescribeVariable => "Describe variable: ".into(),
            Question::WhereIs => "Where is command: ".into(),
            Question::Variable => "Set variable: ".into(),
            Question::Value(place) => {
                let (name, value) = (VARIABLES[place].0, self.settings.value(place));
                format!("Set {name} to value ({value}): ")
            }
            Question::Visited => "Select visited node: ".into(),
            Question::File => "Find file: ".into(),
            Question::Manpage => "Get Manpage: ".into(),
            Question::Height => format!("Set screen height to ({}): ", self.size.0),
        }
    }

    /// Show another page, and keep this one for `l`.
    fn show(&mut self, subject: Subject, point: usize) {
        let mut view = View::new(self.library, subject, self.size.1, self.cut);
        view.point = point.min(view.page.text.len().saturating_sub(1));
        self.history.push(std::mem::replace(&mut self.view, view));
        self.show_cursor();
        self.visit();
    }

    fn go(&mut self, place: Place) {
        self.show(Subject::Place(place.source), place.point);
    }

    fn follow(&mut self, reference: &Reference) {
        match self.library.follow(reference, self.view.manual()) {
            Some(place) => self.go(place),
            None => {
                let name = if reference.target.is_empty() {
                    &reference.label
                } else {
                    &reference.target
                };
                self.fail(crate::no_node(name));
            }
        }
    }

    /// Go to a node that is above this one, with the cursor at its entry.
    fn go_above(&mut self, node: usize) {
        let Some((manual, from)) = self.view.node().map(|(m, n)| (m.clone(), n)) else {
            return;
        };
        self.go(Place::node(&manual, node));
        let name = &manual.nodes[from].name;
        let entry = self.view.page.menu().find(|r| r.target == *name);
        if let Some(start) = entry.map(|r| r.start) {
            self.view.point = start;
            self.view.center_point(self.tall);
        }
    }

    /// Go to the node that this one calls Next, Prev, or Up. Without one, say so.
    fn pointer(&mut self, kind: &str) -> bool {
        let target = self.view.node().and_then(|(manual, node)| {
            let node = &manual.nodes[node];
            match kind {
                "Next" => node.next.clone(),
                "Prev" => node.prev.clone(),
                _ => node.up.clone(),
            }
        });
        let Some(target) = target else {
            self.fail(format!("No '{kind}' pointer for this node"));
            return false;
        };
        let place = self.library.go(&target, self.view.manual());
        match place {
            Some(Place {
                source: Source::Node(manual, node),
                ..
            }) if kind == "Up" && self.view.manual().is_some_and(|m| Rc::ptr_eq(m, &manual)) => {
                self.go_above(node);
            }
            Some(place) => self.go(place),
            None => {
                self.fail(crate::no_node(&target));
                return false;
            }
        }
        true
    }

    /// The node after this one in the order of the manual: into its menu, and
    /// otherwise along, or along from the nearest node above.
    fn after(&self) -> Option<Place> {
        let (manual, mut node) = self.view.node()?;
        let inside = |target: &str| {
            let here = crate::library::split(target).0.is_none();
            here.then(|| manual.locate(target))
                .flatten()
                .map(|(node, _)| node)
        };
        if !self.view.page.index {
            if let Some(first) = self.view.page.menu().find_map(|r| inside(&r.target)) {
                return Some(Place::node(manual, first));
            }
        }
        // A manual with a loop of pointers has an end here all the same.
        for step in 0..manual.nodes.len() {
            let here = &manual.nodes[node];
            let up = here.up.as_deref().and_then(inside);
            // The top's Next is its first chapter, which is behind when the way leads up to it.
            let is_top = step > 0 && up.is_none();
            let next = here.next.as_deref().filter(|_| !is_top);
            if let Some(next) = next.and_then(inside) {
                return Some(Place::node(manual, next));
            }
            node = up?;
        }
        None
    }

    /// The node before this one in that order, and whether it is above.
    fn before(&self) -> Option<(usize, bool)> {
        let (manual, node) = self.view.node()?;
        let inside = |target: &str| {
            let here = crate::library::split(target).0.is_none();
            here.then(|| manual.locate(target))
                .flatten()
                .map(|(node, _)| node)
        };
        let here = &manual.nodes[node];
        let up = here.up.as_deref().and_then(inside);
        let prev = here.prev.as_deref().and_then(inside);
        let Some(mut node) = prev.filter(|&prev| Some(prev) != up) else {
            return up.or(prev).map(|node| (node, true));
        };
        // The last node below the one before.
        for _ in 0..manual.nodes.len() {
            let page = manual.page(node);
            let last = page.menu().filter_map(|r| inside(&r.target)).last();
            match last.filter(|_| !page.index) {
                Some(last) if last != node => node = last,
                _ => break,
            }
        }
        Some((node, false))
    }

    fn back(&mut self) -> bool {
        match self.before() {
            Some((node, true)) => self.go_above(node),
            Some((node, false)) => {
                let manual = self
                    .view
                    .manual()
                    .expect("the node before has a manual")
                    .clone();
                self.go(Place::node(&manual, node));
            }
            None => {
                self.fail(FIRST);
                return false;
            }
        }
        true
    }

    /// Go on to the node after this one. Without one, say so.
    fn leave(&mut self) -> bool {
        match self.after() {
            Some(place) => self.go(place),
            None => {
                let top = self.view.manual().map(|m| Place::node(m, m.top()));
                let top = top.filter(|_| self.settings.on("scroll-last-node"));
                let Some(top) = top else {
                    self.fail(LAST);
                    return false;
                };
                self.go(top);
            }
        }
        true
    }

    /// Where a screen past an end of the node leads, which scroll-behavior says.
    fn scroll_past(&mut self, forward: bool) -> bool {
        match (self.settings.number("scroll-behavior"), forward) {
            (0, true) => self.leave(),
            (0, false) => self.back(),
            (1, true) => self.pointer("Next"),
            (1, false) => self.pointer("Prev"),
            (_, forward) => {
                let end = if forward { "last" } else { "first" };
                self.fail(format!("You are already at the {end} page of this node"));
                false
            }
        }
    }

    fn read_on(&mut self, forward: bool) {
        let height = self.height();
        let view = &self.view;
        if forward && view.top + height >= view.rows.len() {
            self.scroll_on(true);
        } else if !forward && view.top == 0 {
            self.scroll_on(false);
        } else {
            self.scroll_screen(forward);
        }
    }

    /// Move the window by a line, or on to the next node or the one before.
    fn scroll_on(&mut self, forward: bool) {
        let height = self.height();
        let view = &mut self.view;
        if forward {
            if view.top + height < view.rows.len() {
                view.top += 1;
                view.keep_point(height);
            } else if !self.scroll_past(true) {
                self.view.point = self.view.page.text.len().saturating_sub(1);
            }
        } else if view.top > 0 {
            view.top -= 1;
            view.keep_point(height);
        } else if self.scroll_past(false) {
            // The last line is in the middle, and the cursor is at the top.
            let view = &mut self.view;
            let last = view.rows.len() - 1;
            if last >= height {
                view.top = last - (height - 1) / 2;
            }
            view.point = view.rows[view.top].bytes.start;
        }
    }

    /// Move the cursor by a line, and keep its column.
    fn line(&mut self, forward: bool, column: usize) {
        let row = self.view.row(self.view.point);
        let on = self.settings.on("cursor-movement-scrolls");
        let to = if forward && row + 1 < self.view.rows.len() {
            row + 1
        } else if !forward && row > 0 {
            row - 1
        } else if on && forward && self.leave() {
            0
        } else if on && !forward && self.back() {
            self.show_end();
            self.view.rows.len() - 1
        } else {
            self.view.point = self.view.rows[row].bytes.start;
            return;
        };
        // The same column, or the end of a shorter row.
        let view = &mut self.view;
        let bytes = view.rows[to].bytes.clone();
        let mut at = 0;
        view.point = bytes.start;
        for (c, unit) in bu_locale::units(&view.page.text[bytes]) {
            let wide = shown(c, unit, at, view.page.plain).1;
            if c == '\n' || at + wide > column {
                break;
            }
            at += wide;
            view.point += unit.len();
        }
        self.column = Some(column);
    }

    /// Fill the window with the end of the node.
    fn show_end(&mut self) {
        let height = self.height();
        let view = &mut self.view;
        view.top = view.rows.len().saturating_sub(height);
        view.point = view.page.text.len().saturating_sub(1);
    }

    fn scroll_screen(&mut self, forward: bool) {
        let height = self.height();
        let step = self.page.unwrap_or(height.saturating_sub(2)).max(1);
        let view = &mut self.view;
        if forward {
            if view.top + height < view.rows.len() {
                view.top = view.top.saturating_add(step).min(view.rows.len() - 1);
                view.point = view.rows[view.top].bytes.start;
            }
        } else {
            view.top = view.top.saturating_sub(step);
            view.keep_point(height);
        }
    }

    /// Do a command, with the count that came before it.
    fn act(&mut self, command: Command, count: Option<i64>) {
        match count {
            None => self.once(command),
            Some(count) => self.counted(command, count),
        }
        self.move_on();
    }

    fn place(&self) -> (usize, usize) {
        (self.view.point, self.history.len())
    }

    /// After a command: have the cursor in the window, and forget the last match if the cursor
    /// has left it.
    fn settle(&mut self) {
        let place = self.place();
        self.last.take_if(|last| last.place != place);
        self.show_cursor();
        self.follow_footnotes();
    }

    /// Move as often as the count says, the other way when it is negative. It is a number of
    /// lines for the keys that move by a screen, and of a node for those that go to the first
    /// or the last one. Other commands take no notice of it.
    fn counted(&mut self, command: Command, count: i64) {
        let ahead = count >= 0;
        let command = match command {
            Command::Keep { back, on } => {
                self.page = usize::try_from(count.unsigned_abs())
                    .ok()
                    .filter(|&n| n > 0);
                return self.by_lines(count, !back, on);
            }
            Command::Other(forward) => return self.in_other(Command::Read(forward), Some(count)),
            Command::Window(forward) => {
                return self.go_on(if forward {
                    count
                } else {
                    count.saturating_neg()
                });
            }
            Command::Grow => return self.grow(count),
            Command::Ask(Question::Command) => return self.ask(Question::Command, Some(count)),
            Command::Ask(Question::Height) => return self.set_height(count),
            Command::Ask(Question::Search { back, exact }) => {
                let back = back == ahead;
                return self.ask(Question::Search { back, exact }, None);
            }
            Command::Ask(Question::Tree { .. }) => {
                return self.ask(Question::Tree { back: !ahead }, None);
            }
            Command::Middle | Command::Redraw => {
                let rows = self.tall as i64;
                let row = if ahead {
                    count
                } else {
                    rows.saturating_add(count)
                };
                let row = row.clamp(0, rows - 1) as usize;
                let view = &mut self.view;
                if command == Command::Redraw {
                    view.top = view.row(view.point).saturating_sub(row);
                } else {
                    let row = (view.top + row).min(view.rows.len() - 1);
                    view.point = view.rows[row].bytes.start;
                }
                return;
            }
            Command::Read(forward) | Command::Scroll(forward) => {
                return self.by_lines(count, forward, true);
            }
            Command::Screen(forward) | Command::Half(forward) => {
                return self.by_lines(count, forward, false);
            }
            Command::First | Command::Final => {
                if let Some(manual) = self.view.manual().cloned() {
                    let node = usize::try_from(count - 1).unwrap_or(0);
                    self.go(Place::node(&manual, node.min(manual.nodes.len() - 1)));
                }
                return;
            }
            Command::Line(forward) => Command::Line(forward == ahead),
            Command::Character(forward) => Command::Character(forward == ahead),
            Command::Word(forward) => Command::Word(forward == ahead),
            Command::Link(forward) => Command::Link(forward == ahead),
            Command::Forward | Command::Back => {
                if ahead == (command == Command::Forward) {
                    Command::Forward
                } else {
                    Command::Back
                }
            }
            command => return self.once(command),
        };
        self.moving = Some(Moving {
            command,
            left: count.unsigned_abs(),
            nodes: self.view.manual().map_or(1, |m| m.nodes.len()),
            depth: self.history.len(),
        });
    }

    /// Go on with a counted move for a while. It leaves one view for `l`, the last one before
    /// the place where it ends.
    fn move_on(&mut self) {
        let start = Instant::now();
        while let Some(mut moving) = self.moving.take().filter(|m| m.left > 0) {
            let before = self.place();
            self.once(moving.command);
            // At an end of the manual, or of the node for a word.
            if !self.message.is_empty() || before == self.place() {
                break;
            }
            let depth = self.history.len();
            if depth > before.1 {
                self.history.drain(moving.depth..depth - 1);
                moving.nodes -= 1;
                if moving.nodes == 0 {
                    break;
                }
            }
            moving.left -= 1;
            self.moving = Some(moving);
            if start.elapsed() >= SLICE {
                break;
            }
        }
        self.settle();
    }

    /// A key while a move goes on: C-g ends it, and another one waits for its end.
    fn interrupt(&mut self, key: Key) {
        if key == Key::Byte(7) {
            self.moving = None;
            self.message = "Quit".into();
        } else {
            self.waiting.push_back(key);
        }
    }

    /// Move the window by a number of lines, and at an end of the node `on` to the next one or
    /// the one before.
    fn by_lines(&mut self, count: i64, forward: bool, on: bool) {
        let forward = forward == (count >= 0);
        let count = usize::try_from(count.unsigned_abs()).unwrap_or(usize::MAX);
        if count == 0 {
            return;
        }
        let height = self.height();
        let view = &mut self.view;
        let last = view.rows.len() - 1;
        if forward && view.top + height > last || !forward && view.top == 0 {
            if on {
                self.scroll_on(forward);
            }
            return;
        }
        view.top = if forward {
            view.top.saturating_add(count).min(last)
        } else {
            view.top.saturating_sub(count)
        };
        view.keep_point(height);
    }

    fn once(&mut self, command: Command) {
        let height = self.height();
        let column = self.column.take();
        match command {
            Command::Read(forward) => self.read_on(forward),
            Command::Screen(forward) => self.scroll_screen(forward),
            Command::Scroll(forward) => self.scroll_on(forward),
            Command::Half(forward) => {
                let half = (height / 2).max(1);
                let view = &mut self.view;
                if !forward {
                    view.top = view.top.saturating_sub(half);
                } else if view.top + height < view.rows.len() {
                    view.top += half;
                }
                view.keep_point(height);
            }
            Command::Line(forward) => {
                let column = column.unwrap_or_else(|| self.view.column());
                self.line(forward, column);
            }
            Command::Character(forward) => {
                let on = self.settings.on("cursor-movement-scrolls");
                if let Some(point) = self.view.step(self.view.point, forward) {
                    self.view.point = point;
                } else if !on {
                } else if forward {
                    self.leave();
                } else if self.back() {
                    self.show_end();
                }
            }
            Command::Word(forward) => self.words(forward),
            Command::LineStart | Command::LineEnd => {
                let text = &self.view.page.text;
                let point = self.view.point;
                self.view.point = if command == Command::LineStart {
                    text[..point]
                        .iter()
                        .rposition(|&b| b == b'\n')
                        .map_or(0, |n| n + 1)
                } else {
                    let end = text[point..].iter().position(|&b| b == b'\n');
                    end.map_or(text.len().saturating_sub(1), |n| point + n)
                };
            }
            Command::Start => self.view.point = 0,
            Command::End => self.view.point = self.view.page.text.len().saturating_sub(1),
            Command::Middle => {
                let view = &mut self.view;
                let row = (view.top + height / 2).min(view.rows.len() - 1);
                view.point = view.rows[row].bytes.start;
            }
            Command::Next | Command::Prev | Command::Up => {
                self.pointer(match command {
                    Command::Next => "Next",
                    Command::Prev => "Prev",
                    _ => "Up",
                });
            }
            Command::Forward => {
                self.leave();
            }
            Command::Back => {
                self.back();
            }
            Command::Top | Command::First | Command::Final => {
                if let Some(manual) = self.view.manual().cloned() {
                    let node = match command {
                        Command::Top => manual.top(),
                        Command::First => 0,
                        _ => manual.nodes.len() - 1,
                    };
                    self.go(Place::node(&manual, node));
                }
            }
            Command::Directory => {
                if self.library.has_directory() {
                    self.show(Subject::Place(Source::Directory), 0);
                } else {
                    self.fail(crate::no_node("(dir)Top"));
                }
            }
            Command::History => match self.history.pop() {
                Some(view) => self.view = view,
                None => self.fail("No earlier node in history"),
            },
            Command::Link(forward) => self.link(forward),
            Command::Select => self.select(),
            Command::Digit(n) => {
                let entries: Vec<_> = self.view.page.menu().cloned().collect();
                let chosen = if n == 0 {
                    entries.last()
                } else {
                    entries.get(n - 1)
                };
                match chosen {
                    Some(entry) => self.follow(entry),
                    None if entries.is_empty() => self.fail("No menu in this node"),
                    None => self.fail(format!("There aren't {n} items in this menu")),
                }
            }
            Command::Match(forward) => {
                if self.search.is_some() && self.settings.on("search-skip-screen") {
                    // From behind the screen on, as if the cursor were there.
                    let shown = self.view.window(self.tall);
                    let end = if forward { shown.end - 1 } else { shown.start };
                    self.view.point = end.min(self.view.page.text.len().saturating_sub(1));
                    self.last = None;
                }
                self.find(forward);
            }
            Command::Literal => {
                self.literal = !self.literal;
                let kind = if self.literal {
                    "literal strings"
                } else {
                    "regular expressions"
                };
                self.message = format!("Using {kind} for searches");
            }
            Command::NextEntry => self.next_entry(),
            Command::Help => self.help(),
            Command::Abort => self.fail("Quit"),
            Command::Ask(question) => self.ask(question, None),
            Command::Typed { back } => self.start_typed(back),
            Command::Status => {
                let row = self.view.row(self.view.point) + 1;
                let rows = self.view.rows.len();
                let file = match self.view.manual() {
                    Some(manual) => manual.path.display().to_string(),
                    None => "dir".into(),
                };
                let part = 100 * row / rows;
                self.message = format!("File name: {file}, line {row} of {rows} ({part}%)");
            }
            Command::Delete if self.windows.is_empty() => {
                self.fail("Cannot delete the last window");
            }
            Command::Delete => self.close(self.at),
            Command::Split => {
                self.split();
            }
            Command::Window(forward) => self.go_on(if forward { 1 } else { -1 }),
            Command::Alone => self.close_others(),
            Command::Grow => self.grow(1),
            Command::Tile => self.tile(),
            Command::Other(forward) => self.in_other(Command::Read(forward), None),
            Command::Footnotes => self.toggle_footnotes(),
            Command::Visited => self.list_visited(),
            Command::Wrap => {
                self.cut = !self.cut;
                self.lay_out();
            }
            Command::Manuals => match self.several.clone() {
                Some(several) => self.show(several, 0),
                None => self.fail("No list of several manuals"),
            },
            Command::Tutorial => match self.library.go("(info)Help", None) {
                Some(place) => self.go(place),
                None => self.fail(crate::no_node("(info)Help")),
            },
            Command::FindMenu => self.find_menu(),
            Command::VisitMenu => self.visit_menu(),
            Command::Unmark => self.marked = false,
            Command::Tree(forward) => self.next_in_tree(forward),
            Command::Print => self.print(),
            Command::Version => {
                self.message = format!("info (Wonderland) {}", env!("CARGO_PKG_VERSION"));
            }
            Command::Keep { back, on: true } => self.read_on(!back),
            Command::Keep { back, .. } => self.scroll_screen(!back),
            Command::DescribeKey => self.describing = true,
            Command::Redraw => self.redraw = true,
            Command::Quit if !self.windows.is_empty() => self.close(self.at),
            Command::Quit | Command::Leave => self.done = true,
            Command::Nothing => {}
        }
    }

    fn words(&mut self, forward: bool) {
        let letter = |at: usize| {
            let text = &self.view.page.text;
            text[at].is_ascii_alphanumeric() || text[at] >= 0x80
        };
        let mut point = self.view.point;
        let mut inside = false;
        while let Some(next) = self.view.step(point, forward) {
            let on = letter(if forward { point } else { next });
            if inside && !on {
                break;
            }
            inside |= on;
            point = next;
        }
        self.view.point = point;
    }

    /// The entry or reference after the cursor, here or in a later node, or
    /// the one before it.
    fn link(&mut self, forward: bool) {
        let point = self.view.point;
        let mut places = self.view.page.references.iter().map(|r| r.start);
        let here = if forward {
            places.find(|&at| at > point)
        } else {
            places.take_while(|&at| at < point).last()
        };
        if let Some(place) = here {
            self.view.point = place;
            self.view.center_point(self.height());
            return;
        }
        let Some((manual, mut node)) = self.view.node().map(|(m, n)| (m.clone(), n)) else {
            self.fail("No more references here");
            return;
        };
        loop {
            let next = if forward {
                node.checked_add(1)
            } else {
                node.checked_sub(1)
            };
            let Some(next) = next.filter(|&n| n < manual.nodes.len()) else {
                self.fail(if forward { LAST } else { FIRST });
                return;
            };
            node = next;
            let page = manual.page(node);
            let found = if forward {
                page.references.first()
            } else {
                page.references.last()
            };
            if let Some(found) = found {
                let point = found.start;
                self.show(Subject::Place(Source::Node(manual, node)), point);
                return;
            }
        }
    }

    /// The entry or reference under the cursor, or else on its line. One can go on from the
    /// line before.
    fn under(&self, is_wanted: impl Fn(&Reference) -> bool) -> Option<&Reference> {
        let text = &self.view.page.text;
        let point = self.view.point;
        let start = text[..point]
            .iter()
            .rposition(|&b| b == b'\n')
            .map_or(0, |n| n + 1);
        let end = text[point..]
            .iter()
            .position(|&b| b == b'\n')
            .map_or(text.len(), |n| point + n);
        let end = end.max(start + 1);
        let on_line = |r: &&Reference| r.start < end && start < r.end && is_wanted(r);
        let mut found = self.view.page.references.iter().filter(on_line);
        let before = found.clone().rfind(|r| r.start <= point);
        before.or_else(|| found.next())
    }

    fn select(&mut self) {
        if let Some(reference) = self.under(|_| true).cloned() {
            self.follow(&reference);
        }
    }

    /// The entry or reference that no answer to its question means.
    fn default(&self, question: Question) -> Option<&Reference> {
        match question {
            Question::Menu => self.under(|r| r.menu),
            Question::Reference => self.under(|r| !r.menu),
            _ => None,
        }
    }

    fn ask(&mut self, question: Question, count: Option<i64>) {
        let page = &self.view.page;
        let none = match question {
            Question::Menu if page.menu().next().is_none() => "No menu in this node",
            Question::Reference if page.references.iter().all(|r| r.menu) => {
                "No cross references in this node"
            }
            Question::Index | Question::IndexMenu if self.entries().is_empty() => {
                "No indices found."
            }
            _ => "",
        };
        if none.is_empty() {
            self.asking = Some(Asking {
                question,
                line: line::Line::default(),
                note: String::new(),
                typed: Vec::new(),
                quoted: false,
                asked: false,
                list: None,
                count,
            });
        } else {
            self.fail(none);
        }
    }

    /// The names that complete an answer.
    fn names(&self, question: Question) -> Vec<String> {
        let labels = |menu: bool| {
            let page = &self.view.page;
            let chosen = page.references.iter().filter(|r| r.menu == menu);
            chosen.map(|r| r.label.clone()).collect()
        };
        match question {
            Question::Menu => labels(true),
            Question::Reference => labels(false),
            Question::Node => {
                let manual = self.view.manual();
                let nodes = manual.map(|m| m.nodes.iter().map(|n| n.name.clone()));
                let whole = manual.map(|m| format!("({})*", m.short_name()));
                nodes.into_iter().flatten().chain(whole).collect()
            }
            Question::Command | Question::DescribeCommand | Question::WhereIs => {
                NAMES.iter().map(|(name, _, _)| (*name).into()).collect()
            }
            Question::Variable | Question::DescribeVariable => VARIABLES
                .iter()
                .map(|(name, _, _)| (*name).into())
                .collect(),
            Question::Value(place) => values(place).into_iter().map(Into::into).collect(),
            Question::Visited => self.visited_names(),
            _ => Vec::new(),
        }
    }

    /// A key while there is a question.
    fn answer(&mut self, key: Key) {
        let mut asking = self.asking.take().expect("a question is open");
        let had_note = !std::mem::take(&mut asking.note).is_empty();
        if std::mem::take(&mut asking.quoted) {
            asking.line.write(&match key {
                Key::Byte(byte) => vec![byte],
                Key::Enter => vec![b'\r'],
                Key::Escape => vec![27],
                Key::Backspace => vec![0x7f],
                Key::Paste(text) => text,
                _ => Vec::new(),
            });
            self.asking = Some(asking);
            return;
        }
        asking.typed.push(key);
        match edit(&self.keys.answer, &asking.typed) {
            keys::Look::Open => self.asking = Some(asking),
            // The first C-g is for the note.
            keys::Look::Found(Edit::Abort) if had_note => {
                asking.typed.clear();
                self.asking = Some(asking);
            }
            keys::Look::Found(edit) => {
                asking.typed.clear();
                self.edit(asking, edit);
            }
            keys::Look::None => {
                match std::mem::take(&mut asking.typed).as_slice() {
                    [Key::Byte(byte)] if *byte >= b' ' => asking.line.write(&[*byte]),
                    [Key::Paste(text)] => {
                        let line = text.split(|b| b"\r\n".contains(b)).next();
                        asking.line.write(line.unwrap_or_default());
                    }
                    typed => {
                        asking.note = format!(" ['{}' is invalid]", spelled(typed));
                        self.bell = true;
                    }
                }
                asking.asked = false;
                self.asking = Some(asking);
            }
        }
    }

    /// The names in columns, in the order of the alphabet down each of them.
    fn listed(&self, names: &[&str]) -> View {
        let mut text = format!("{} completions:\n", names.len());
        let wide = |name: &&str| columns(name.as_bytes(), false);
        let room = names.iter().map(wide).max().unwrap_or(0) + 4;
        let across = ((self.size.1 - 1) / room).max(1);
        let down = names.len().div_ceil(across);
        for row in 0..down {
            for name in names.iter().skip(row).step_by(down) {
                text += name;
                text.extend(std::iter::repeat_n(' ', room - wide(name)));
            }
            text.truncate(text.trim_end().len());
            text.push('\n');
        }
        text.push('\n');
        let subject = Subject::Made {
            title: "*Completions*".into(),
            text: text.into_bytes(),
            manual: None,
        };
        View::new(self.library, subject, self.size.1, false)
    }

    /// Change the answer, complete it, or take it.
    fn edit(&mut self, mut asking: Asking, edit: Edit) {
        let question = asking.question;
        let line = String::from_utf8_lossy(asking.line.text()).into_owned();
        let names = self.names(question);
        let start = line.to_lowercase();
        let mut matches: Vec<&str> = names
            .iter()
            .map(String::as_str)
            .filter(|name| name.to_lowercase().starts_with(&start))
            .collect();
        matches.sort_by_key(|name| (name.to_lowercase(), *name));
        matches.dedup();
        let asked = std::mem::take(&mut asking.asked);
        match edit {
            Edit::Abort => {
                let is_name = !names.is_empty();
                if line.is_empty() || !is_name {
                    self.message = "Quit".into();
                    return;
                }
                asking.list = None;
                asking.line.set("");
            }
            Edit::Complete | Edit::List => {
                let more = common(&matches);
                if matches.is_empty() {
                    asking.note = " [No completions]".into();
                    self.bell = true;
                } else if edit == Edit::Complete && more.len() > line.len() {
                    // Take the letters as the name has them.
                    asking.line.set(more);
                    asking.asked = true;
                } else if matches.len() == 1 {
                    asking.note = " [Sole completion]".into();
                } else if asked || line.is_empty() || edit == Edit::List {
                    asking.list = Some(self.listed(&matches));
                } else {
                    asking.asked = true;
                }
            }
            Edit::Scroll => {
                if let Some(list) = &mut asking.list {
                    // The list is below the window, or in its place.
                    let step = self.tall.saturating_sub(2).max(1);
                    if list.rows.len() + 3 > self.tall && list.top + self.tall < list.rows.len() {
                        list.top += step;
                    }
                }
            }
            Edit::Quote => asking.quoted = true,
            Edit::Accept => {
                let mut line = line;
                if must_match(question) && !line.is_empty() {
                    let exact = matches.iter().find(|name| name.to_lowercase() == start);
                    match (exact, matches.as_slice()) {
                        (Some(name), _) | (None, [name]) => line = name.to_string(),
                        (None, []) => asking.note = " [No completions]".into(),
                        (None, _) => asking.note = " [Not complete]".into(),
                    }
                }
                if asking.note.is_empty() {
                    self.message.clear();
                    if question == Question::Command {
                        let named = NAMES.iter().find(|(name, _, _)| *name == line);
                        if let Some((_, command, _)) = named {
                            self.act(*command, asking.count);
                        }
                    } else {
                        self.answered(question, &line);
                    }
                    self.settle();
                    return;
                }
                self.bell = true;
            }
            edit => asking.line.edit(edit, &mut self.cuts),
        }
        self.asking = Some(asking);
    }

    fn set_height(&mut self, rows: i64) {
        // As many as the screen has, at most, are known only to the terminal.
        match usize::try_from(rows)
            .ok()
            .filter(|rows| (4..=1000).contains(rows))
        {
            Some(rows) => {
                self.resize((rows, self.size.1));
                self.redraw = true;
            }
            None => self.fail("A screen has 4 to 1000 lines"),
        }
    }

    fn answered(&mut self, question: Question, line: &str) {
        if let Question::Search { back, exact } = question {
            let text = match (&self.search, line) {
                (Some(last), "") => last.text.clone(),
                (None, "") => return,
                _ => line.to_string(),
            };
            if text.chars().count() < self.settings.number("min-search-length") {
                return self.fail("Search string too short");
            }
            self.start_search(text, exact);
            if self.message.is_empty() {
                self.find(!back);
            }
            return;
        }
        if line.is_empty() {
            // Nothing to look up in the index opens the index itself.
            if let (Question::Index, Some(manual)) = (question, self.view.manual()) {
                if let Some(index) = first_index(manual) {
                    self.go(index);
                }
            }
            if let Some(reference) = self.default(question).cloned() {
                self.follow(&reference);
            }
            if question == Question::Apropos && !self.apropos.is_empty() {
                self.index_apropos(&self.apropos.clone());
            }
            return;
        }
        match question {
            Question::Menu | Question::Reference => {
                let menu = question == Question::Menu;
                let references = self.view.page.references.iter().filter(|r| r.menu == menu);
                let found = entry(references.collect::<Vec<_>>().into_iter(), line).cloned();
                if let Some(reference) = found {
                    self.follow(&reference);
                }
            }
            Question::Node => match crate::library::split(line.trim()) {
                (Some(file), "*") => self.whole(file),
                (None, "*") => self.whole(""),
                _ => match self.library.go(line.trim(), self.view.manual()) {
                    Some(place) => self.go(place),
                    None => self.fail(crate::no_node(line.trim())),
                },
            },
            Question::Sequence => {
                let words: Vec<String> = line.split(',').map(|w| w.trim().to_string()).collect();
                let start = Place {
                    source: Source::Directory,
                    point: 0,
                };
                match self.library.walk(start, &words) {
                    Ok(place) => self.go(place),
                    Err((place, word)) => {
                        self.fail(crate::no_item(&word, &place.name()));
                        self.go(place);
                    }
                }
            }
            Question::Program => {
                // From any node, the way starts at the top, as in the reference.
                let top = self.view.manual().map(|m| Place::node(m, m.top()));
                match top.and_then(|top| self.library.usage(&top, line.trim())) {
                    Some(place) => self.go(place),
                    None => self.fail(format!("No node on running '{}'", line.trim())),
                }
            }
            Question::Index => self.find_index(line),
            Question::IndexMenu => self.index_menu(line),
            Question::Tree { back } => self.search_tree(line, back),
            Question::Apropos => self.index_apropos(line),
            Question::DescribeCommand => {
                let what = keys::purpose(line).unwrap_or_default();
                self.message = format!("{line}: {what}");
            }
            Question::WhereIs => self.where_is(line),
            Question::Variable | Question::DescribeVariable => {
                let place = variable(line).unwrap_or_default();
                if question == Question::Variable {
                    self.ask(Question::Value(place), None);
                } else {
                    self.describe_variable(place);
                }
            }
            Question::Value(place) => self.set_variable(place, line),
            Question::Visited => {
                let place = self.visited.iter().find(|p| p.name() == line).cloned();
                if let Some(place) = place {
                    self.go(place);
                }
            }
            Question::File => self.whole(line.trim()),
            Question::Manpage => match self.library.pages(line.trim()) {
                Some(place) => self.go(place),
                None => self.fail(format!("No manual page for '{}'", line.trim())),
            },
            Question::Height => self.set_height(line.trim().parse().unwrap_or(0)),
            Question::Search { .. } | Question::Command => {}
        }
    }

    /// The pattern of a search's text. Case counts when it has a capital.
    fn pattern(&self, text: &str, exact: bool) -> Result<Rc<Regex>, bu_regex::Error> {
        let exact = exact || text.chars().any(char::is_uppercase);
        let source = if self.literal {
            let special = |c: char| r"\.[]{}()*+?^$|".contains(c);
            text.chars()
                .flat_map(|c| special(c).then_some('\\').into_iter().chain([c]))
                .collect()
        } else {
            text.to_string()
        };
        let options = Options {
            icase: !exact,
            newline: true,
            ..Options::default()
        };
        Regex::new(&source, options).map(Rc::new)
    }

    fn start_search(&mut self, text: String, exact: bool) {
        match self.pattern(&text, exact) {
            Ok(pattern) => {
                self.search = Some(Search { text, pattern });
            }
            Err(e) => self.fail(format!("regexp error: {e}")),
        }
    }

    /// The next match from a byte of this node on, or the last one before it. The search goes
    /// on in the other nodes of the file, around its end, and back to this node. Header lines
    /// are not searched.
    fn look(&self, forward: bool, from: usize) -> Option<Found> {
        let pattern = &self.search.as_ref()?.pattern;
        let find = |page: &Page, from: usize| {
            if forward {
                first(pattern, page, from)
            } else {
                last(pattern, page, from)
            }
        };
        let start = |page: &Page| if forward { 0 } else { page.text.len() };
        let page = &self.view.page;
        if let Some(at) = find(page, from) {
            let (node, around) = (None, false);
            return Some(Found { node, at, around });
        }
        let Some((manual, node)) = self.view.node() else {
            let at = find(page, start(page))?;
            let (node, around) = (None, true);
            return Some(Found { node, at, around });
        };
        let count = manual.nodes.len();
        (1..=count).find_map(|step| {
            let (n, around) = if forward {
                ((node + step) % count, node + step >= count)
            } else {
                ((node + count - step) % count, step > node)
            };
            let page = manual.page(n);
            let at = find(&page, start(&page))?;
            let node = (n != node).then_some(n);
            Some(Found { node, at, around })
        })
    }

    /// Put the cursor at a byte of a node of this manual, or of this node.
    fn jump(&mut self, node: Option<usize>, point: usize) {
        match (node, self.view.manual().cloned()) {
            (Some(node), Some(manual)) => {
                self.show(Subject::Place(Source::Node(manual, node)), point);
            }
            _ => {
                let end = self.view.page.text.len().saturating_sub(1);
                self.view.point = point.min(end);
                self.view.center_point(self.height());
            }
        }
    }

    /// Search as `look` does, but go past a match without letters where the cursor is.
    fn look_on(&self, forward: bool, from: usize) -> Option<Found> {
        let found = self.look(forward, from)?;
        let here = self.view.point;
        if found.node.is_some() || found.at != (here..here) {
            return Some(found);
        }
        let next = self.view.step(here, true).filter(|_| forward);
        let end = if forward {
            self.view.page.text.len()
        } else {
            here
        };
        self.look(forward, next.unwrap_or(end))
    }

    /// Go to a match, with the cursor at its start, or for C-s and C-r at this `side` of it.
    fn arrive(&mut self, found: &Found, side: Option<usize>) {
        self.jump(found.node, side.unwrap_or(found.at.start));
        self.last = Some(Last {
            at: found.at.clone(),
            side,
            place: self.place(),
        });
    }

    /// Go to the next match, or the one before.
    fn find(&mut self, forward: bool) {
        if self.search.is_none() {
            self.fail("No previous search string");
            return;
        }
        let point = self.view.point;
        let from = match &self.last {
            Some(last) if forward => last.at.end,
            Some(last) => last.at.start,
            // Not the match that the cursor was moved to.
            None if forward => {
                let next = self.view.step(point, true);
                next.unwrap_or(self.view.page.text.len())
            }
            None => point,
        };
        let found = self.look_on(forward, from);
        self.marked = found.is_some();
        let Some(found) = found else {
            self.fail("Search failed");
            return;
        };
        self.arrive(&found, None);
        if found.around {
            let end = if forward { "beginning" } else { "end" };
            self.message = format!("Search continued from the {end} of the document");
        }
    }

    fn entries(&self) -> Vec<(Reference, String)> {
        self.view.manual().map(|m| index(m)).unwrap_or_default()
    }

    fn find_index(&mut self, text: &str) {
        let Some(manual) = self.view.manual().cloned() else {
            self.fail("No indices found.");
            return;
        };
        self.index = Some(IndexSearch {
            text: text.to_string(),
            hits: matching(&manual, text),
            next: 0,
            manual,
        });
        self.next_entry();
    }

    fn next_entry(&mut self) {
        let Some(search) = &mut self.index else {
            self.fail("No previous index search string");
            return;
        };
        if search.hits.is_empty() {
            let message = format!("No index entries containing '{}'", search.text);
            return self.fail(message);
        }
        let Some((reference, name)) = search.hits.get(search.next).cloned() else {
            search.next = 0;
            let message = format!("No more index entries containing '{}'", search.text);
            return self.fail(message);
        };
        search.next += 1;
        let label = if self.settings.on("show-index-match") {
            raised(&reference.label, &search.text)
        } else {
            reference.label.clone()
        };
        let place = self.library.follow(&reference, Some(&search.manual));
        match place {
            Some(place) => {
                self.go(place);
                self.message = format!("Found '{label}' in {name}. (',' tries to find next.)");
            }
            None => self.fail(crate::no_node(&reference.target)),
        }
    }

    fn index_menu(&mut self, text: &str) {
        let Some(manual) = self.view.manual().cloned() else {
            return;
        };
        let hits = matching(&manual, text);
        if hits.is_empty() {
            return self.fail(format!("No index entries containing '{text}'"));
        }
        let title = format!("Index for '{text}'");
        let short = manual.short_name();
        let mut page =
            format!("File: {short},  Node: {title}\n\nIndex entries with '{text}'\n\n* Menu:\n\n");
        for (r, _) in &hits {
            let line = r.line.map(|n| format!("(line {n:4})")).unwrap_or_default();
            let (label, target) = (format!("{}:", r.label), format!("{}.", r.target));
            page += format!("* {label:<38} {target:<20} {line}").trim_end();
            page.push('\n');
        }
        let title = format!("({short}){title}");
        let manual = Some(manual);
        self.show(
            Subject::Made {
                title,
                text: page.into_bytes(),
                manual,
            },
            0,
        );
    }
}

/// Whether an answer is one of the names.
fn must_match(question: Question) -> bool {
    use Question::*;
    matches!(
        question,
        Menu | Reference
            | Command
            | DescribeCommand
            | WhereIs
            | Variable
            | DescribeVariable
            | Visited
    )
}

/// An index entry with the text that was looked up in capitals, or in small
/// letters when it starts with a capital there. One that is the text stays as it is.
fn raised(label: &str, text: &str) -> String {
    if is_text(label, text) {
        return label.into();
    }
    let lower = label.to_lowercase();
    match lower.find(&text.to_lowercase()) {
        // A letter whose small form has another length moves the rest.
        Some(at) if lower.len() == label.len() => {
            let end = at + text.to_lowercase().len();
            match (label.get(..at), label.get(at..end), label.get(end..)) {
                (Some(a), Some(b), Some(c)) => {
                    let capital = b.starts_with(char::is_uppercase);
                    let b = if capital {
                        b.to_lowercase()
                    } else {
                        b.to_uppercase()
                    };
                    format!("{a}{b}{c}")
                }
                _ => label.into(),
            }
        }
        _ => label.into(),
    }
}

fn first(pattern: &Regex, page: &Page, from: usize) -> Option<Range<usize>> {
    let from = from.max(page.body).min(page.text.len());
    let found = pattern.find_at_bytes(&page.text, from).ok()??;
    (found.start < page.text.len()).then_some(found.start..found.end)
}

fn last(pattern: &Regex, page: &Page, before: usize) -> Option<Range<usize>> {
    let mut found = None;
    let mut from = 0;
    while let Some(at) = first(pattern, page, from).filter(|at| at.start < before) {
        let width = bu_locale::units(&page.text[at.start..]).next()?.1.len();
        from = at.start + width;
        found = Some(at);
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        keys::{command, Prefix},
        view::layout,
    };

    fn rows(text: &str, width: usize) -> Vec<String> {
        let rows = layout(text.as_bytes(), width, false, false).into_iter();
        rows.map(|row| String::from_utf8(row.cells).unwrap())
            .collect()
    }

    #[test]
    fn long_lines_go_on_after_a_backslash() {
        // From the reference in a window 60 columns wide, scaled to 10.
        assert_eq!(
            rows("123456789\n1234567890\n\n", 10),
            ["123456789", "123456789\\", "0", ""]
        );
        assert_eq!(rows("1234567\ty\n", 10), ["1234567 y"]);
        assert_eq!(rows("12345678\ty\n", 10), ["12345678 \\", "        y"]);
        assert_eq!(rows("中中中中中\n", 10), ["中中中中 \\", "中"]);
        assert_eq!(rows("ctl \u{1} \u{1b} e\n", 20), ["ctl ^A ^[ e"]);
        assert_eq!(rows("", 10), [""]);
    }

    #[test]
    fn names_share_their_start() {
        assert_eq!(common(&["Black", "blue"]), "Bl");
        assert_eq!(common(&["Green"]), "Green");
        assert_eq!(common(&["éa", "èb"]), "");
        assert_eq!(common(&[]), "");
    }

    #[test]
    fn a_match_in_an_entry_is_in_capitals() {
        assert_eq!(raised("water, boiling", "Boil"), "water, BOILing");
        assert_eq!(raised("Boiling water", "boil"), "boiling water");
        assert_eq!(raised("the user ID", "user id"), "the USER ID");
        assert_eq!(raised("boil <2>", "boil"), "boil <2>");
        assert_eq!(raised("ẞ boil", "x"), "ẞ boil");
    }

    /// Manuals in a directory of their own, and keys pressed in the reader.
    struct Desk {
        folder: std::path::PathBuf,
        library: Library,
    }

    impl Desk {
        fn new(name: &str, manual: &str) -> Self {
            let folder = std::env::temp_dir().join(format!("info-{name}-{}", std::process::id()));
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("m.info"), manual).unwrap();
            let library = Library::new(&[folder.as_os_str()], Some("/nonexistent".as_ref()));
            Self { folder, library }
        }

        fn open(&self, node: &str, rows: usize, vi: bool) -> Reader<'_> {
            let place = self.library.go(&format!("(m){node}"), None).unwrap();
            let habits = Habits {
                vi,
                ..Habits::default()
            };
            Reader::new(&self.library, &[place], (rows, 60), habits)
        }
    }

    impl Drop for Desk {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.folder);
        }
    }

    /// Press a key, and give the cursor, the node, and the place in it.
    fn press(reader: &mut Reader, key: Key) -> String {
        reader.message.clear();
        reader.act(command(Prefix::None, &key, reader.vi).unwrap(), None);
        let (lines, row, column) = reader.draw();
        let mode = String::from_utf8_lossy(&lines[lines.len() - 2]).into_owned();
        let node = mode.split(')').nth(1).unwrap().split(',').next().unwrap();
        let place = mode
            .split(" lines --")
            .nth(1)
            .unwrap()
            .split('-')
            .next()
            .unwrap();
        format!("{row},{column} {node} {place}")
    }

    fn numbered(count: usize) -> String {
        let lines: String = (1..count).map(|n| format!("Line {n}.\n")).collect();
        format!("x\n\n\x1f\nFile: m.info,  Node: Top,  Up: (dir)\n{lines}")
    }

    const THREE: &str = "\n\x1f\nFile: m.info,  Node: One,  Next: Two\n\n1 One\n=====\n\n\
        Use it.(1)\n\n   ---------\n\n   (1) A long last line.\n\
        \x1f\nFile: m.info,  Node: Two,  Next: Three,  Prev: One\n\n2 Two\n=====\n\n\
        Fresh.\nSee *note One::.\n\
        \x1f\nFile: m.info,  Node: Three,  Prev: Two,  Up: (dir)\n\n3 Three\n=======\n\nWarm it.\n";

    /// The cursor after each key, for keys that are typed one after the other.
    fn columns_after(reader: &mut Reader, keys: &[u8]) -> Vec<(usize, usize)> {
        let press = |&byte: &u8| {
            let key = if byte == b'\r' {
                Key::Enter
            } else {
                Key::Byte(byte)
            };
            if reader.typed.is_some() {
                reader.type_on(key);
            } else {
                reader.act(command(Prefix::None, &key, reader.vi).unwrap(), None);
            }
            let (_, row, column) = reader.draw();
            (row, column)
        };
        keys.iter().map(press).collect()
    }

    // The places are those that the reference showed for the same text, but for }, which it
    // does not have for a text that C-s looked for.
    #[test]
    fn a_match_beside_the_last_one_is_not_passed_over() {
        let text = "\x1f\nFile: m.info,  Node: Top,  Up: (dir)\n\nfoofoo foo\ncafé café\n";
        let desk = Desk::new("beside", text);
        let last = |keys: &[u8], count: usize| {
            let mut reader = desk.open("Top", 14, false);
            let places = columns_after(&mut reader, keys);
            places[places.len() - count..].to_vec()
        };
        let (s, r) = ("\x13", "\x12");
        let after = |keys: String, count| last(keys.as_bytes(), count);
        assert_eq!(after(format!("{s}caf\r{s}{s}{s}"), 2), [(3, 8), (3, 3)]);
        assert_eq!(after(format!("{s}foo\r{s}{s}{s}"), 2), [(2, 6), (2, 10)]);
        assert_eq!(after(format!("{s}caf{s}\r{r}{r}{r}"), 2), [(3, 5), (3, 0)]);
        assert_eq!(after(format!("{r}caf\r{r}{r}{r}"), 2), [(3, 5), (3, 0)]);
        assert_eq!(
            after(format!("{s}foo\r}}}}}}"), 3),
            [(2, 3), (2, 7), (2, 0)]
        );
        // A key that only shows something does not end the search, and a move does.
        assert_eq!(after(format!("{s}foo\r=}}"), 1), [(2, 3)]);
        assert_eq!(after(format!("{s}foo\r=}}={{"), 1), [(2, 0)]);
        assert_eq!(after(format!("{s}foo\r\x06\x02}}"), 1), [(2, 7)]);
        assert_eq!(after(format!("{s}caf{s}{r}{r}{s}{s}"), 2), [(3, 3), (3, 8)]);
        // A match without letters does not hold the search, which goes on to the next é.
        let places = after(format!("{s}é*{s}{s}{s}{s}"), 4);
        assert_eq!(places, [(3, 5), (3, 6), (3, 7), (3, 9)]);
    }

    // The places are those that the reference showed, but for { after C-s.
    #[test]
    fn a_search_goes_on_from_the_ends_of_the_last_match() {
        let text = "\x1f\nFile: m.info,  Node: Top,  Up: (dir)\n\naaaa b\nx x";
        let desk = Desk::new("ends", text);
        let last = |keys: &str| {
            let mut reader = desk.open("Top", 14, false);
            let places = columns_after(&mut reader, keys.as_bytes());
            *places.last().unwrap()
        };
        // The last x has no newline behind it, so the cursor stays on it.
        assert_eq!(last("\x13x\x13\r\x13\x13"), (3, 1));
        assert_eq!(last("\x13x\x13\r}"), (3, 0));
        assert_eq!(last("\x13x\x13\r{"), (3, 0));
        assert_eq!(last("\x13x\x13\r\x13x"), (3, 1));
        // Matches do not share letters.
        let mut reader = desk.open("Top", 14, false);
        answered(&mut reader, b'/', "aa");
        assert_eq!(columns_after(&mut reader, b"}}{"), [(2, 2), (2, 0), (2, 2)]);
        // A match without letters does not hold the search.
        let mut reader = desk.open("Top", 14, false);
        answered(&mut reader, b'/', "b*");
        assert_eq!(columns_after(&mut reader, b"}}"), [(2, 0), (2, 1)]);
    }

    #[test]
    fn a_counted_move_ends_in_a_loop_of_nodes() {
        let node = |name: &str, next: &str| {
            format!("\x1f\nFile: m.info,  Node: {name},  Next: {next},  Up: Top\n\n{name}.\n")
        };
        let text = node("Top", "A") + &node("A", "B") + &node("B", "C") + &node("C", "A");
        let desk = Desk::new("loop", &text);
        let mut reader = desk.open("A", 14, false);
        reader.act(Command::Next, None);
        reader.act(Command::Forward, Some(99_999_999));
        while reader.moving.is_some() {
            reader.move_on();
        }
        // As many steps as there are nodes, and one view more for l.
        assert_eq!(reader.view.title(), "(m)C");
        assert_eq!(reader.history.len(), 2);
        reader.act(Command::History, None);
        assert_eq!(reader.view.title(), "(m)B");
        reader.act(Command::History, None);
        assert_eq!(reader.view.title(), "(m)A");
        // A key waits for the end of the move, and C-g ends it.
        reader.counted(Command::Forward, 3);
        reader.interrupt(Key::Byte(b'n'));
        assert!(reader.moving.is_some());
        reader.interrupt(Key::Byte(7));
        assert!(reader.moving.is_none());
        assert_eq!(reader.message, "Quit");
        assert_eq!(reader.waiting, [Key::Byte(b'n')]);
    }

    // The rows and places in the next three tests are those that the reference
    // showed for nodes with these numbers of lines.
    #[test]
    fn screens_overlap_and_stop_at_the_ends() {
        let desk = Desk::new("screens", &numbered(30));
        let mut reader = desk.open("Top", 14, false);
        let space = || Key::Byte(b' ');
        assert_eq!(press(&mut reader, space()), "0,0 Top 55%");
        assert_eq!(press(&mut reader, space()), "0,0 Top Bot");
        assert_eq!(press(&mut reader, space()), "9,8 Top Bot");
        assert_eq!(reader.message, LAST);
        assert_eq!(press(&mut reader, Key::Backspace), "11,0 Top 55%");
        assert_eq!(press(&mut reader, Key::Backspace), "11,0 Top Top");
        assert_eq!(press(&mut reader, Key::Byte(b'e')), "5,8 Top Bot");
        assert_eq!(press(&mut reader, Key::Down), "5,0 Top Bot");
        assert_eq!(reader.message, LAST);
    }

    #[test]
    fn half_screens_and_lines_with_vi_keys() {
        let desk = Desk::new("half", &numbered(30));
        let mut reader = desk.open("Top", 14, true);
        for place in ["0,0 Top 33%", "0,0 Top 66%", "0,0 Top Bot", "0,0 Top Bot"] {
            assert_eq!(press(&mut reader, Key::Byte(b'd')), place);
        }
        assert_eq!(press(&mut reader, Key::Byte(b'e')), "11,8 Top Bot");
        assert_eq!(reader.message, LAST);
        for place in [
            "11,0 Top 66%",
            "11,0 Top 33%",
            "11,0 Top Top",
            "11,0 Top Top",
        ] {
            assert_eq!(press(&mut reader, Key::Byte(b'u')), place);
        }
        press(&mut reader, Key::Home);
        assert_eq!(press(&mut reader, Key::Byte(b'y')), "0,0 Top Top");
        assert_eq!(reader.message, FIRST);
    }

    #[test]
    fn lines_and_characters_go_on_to_other_nodes() {
        let desk = Desk::new("cross", THREE);
        let mut reader = desk.open("Two", 8, false);
        assert_eq!(press(&mut reader, Key::Up), "5,0 One Bot");
        assert_eq!(press(&mut reader, Key::Up), "4,0 One Bot");
        assert_eq!(press(&mut reader, Key::Byte(b'l')), "0,0 Two Top");
        assert_eq!(press(&mut reader, Key::Left), "5,24 One Bot");
        assert_eq!(press(&mut reader, Key::Right), "0,0 Two Top");

        let mut reader = desk.open("Two", 14, false);
        assert_eq!(press(&mut reader, Key::End), "6,16 Two All");
        // The column stays through the lines that do not have it.
        assert_eq!(press(&mut reader, Key::Down), "0,16 Three All");
        assert_eq!(press(&mut reader, Key::Down), "1,0 Three All");
        assert_eq!(press(&mut reader, Key::Down), "2,7 Three All");

        let mut reader = desk.open("Two", 8, true);
        let (up, down) = (|| Key::Byte(25), || Key::Byte(5));
        assert_eq!(press(&mut reader, up()), "0,0 One Bot");
        assert_eq!(press(&mut reader, up()), "1,0 One Bot");
        for place in ["0,0 Two Top", "0,0 Two Bot", "0,0 Three All"] {
            assert_eq!(press(&mut reader, down()), place);
        }
    }

    #[test]
    fn a_count_moves_by_lines_and_stops_at_the_ends() {
        // The places that the reference showed for the same counts.
        let desk = Desk::new("count", &numbered(28));
        let mut reader = desk.open("Top", 14, false);
        let mut place = |command, count| {
            reader.message.clear();
            reader.act(command, Some(count));
            (reader.view.top, reader.view.row(reader.view.point))
        };
        assert_eq!(place(Command::Read(true), 3), (3, 3));
        assert_eq!(place(Command::Screen(false), 2), (1, 3));
        assert_eq!(place(Command::Line(true), 5), (1, 8));
        assert_eq!(place(Command::Read(true), 0), (1, 8));
        assert_eq!(place(Command::Read(true), 40), (27, 27));
        assert_eq!(place(Command::Screen(true), 40), (27, 27));
        assert_eq!(place(Command::Screen(true), -40), (0, 11));
        assert_eq!(place(Command::Line(true), i64::MAX), (22, 27));
        assert_eq!(reader.message, LAST);
    }

    /// The windows: the lines of text in each, and the title of the one with the cursor.
    fn windows(reader: &Reader) -> (Vec<usize>, String) {
        let sizes = (0..reader.count()).map(|n| reader.window(n).1);
        (sizes.collect(), reader.view.title())
    }

    fn type_all(reader: &mut Reader, keys: &str) {
        for byte in keys.bytes() {
            reader.press(match byte {
                b'\r' => Key::Enter,
                27 => Key::Escape,
                byte => Key::Byte(byte),
            });
        }
    }

    // The sizes are those that the reference gave its windows on a screen of 30 rows.
    #[test]
    fn windows_share_the_rows() {
        let desk = Desk::new("windows", THREE);
        let mut reader = desk.open("Two", 30, false);
        let mut after = |keys: &str| {
            type_all(&mut reader, keys);
            windows(&reader)
        };
        let two = |sizes: &[usize]| (sizes.to_vec(), "(m)Two".to_string());
        assert_eq!(after("\x182"), two(&[14, 13]));
        assert_eq!(after("\x15-3\x18^"), two(&[11, 16]));
        assert_eq!(after("\x1520\x18^"), two(&[11, 16]));
        assert_eq!(after("\x159\x18^"), two(&[20, 7]));
        assert_eq!(after("\x18t"), two(&[13, 14]));
        assert_eq!(after("\x18op").1, "(m)One");
        assert_eq!(after("\x18o"), two(&[13, 14]));
        assert_eq!(after("\x180"), (vec![28], "(m)One".into()));
        assert_eq!(after("\x182\x182\x181").0, [28]);
    }

    /// A small generator (Marsaglia's xorshift).
    fn random(state: &mut u64) -> usize {
        *state ^= *state << 13;
        *state ^= *state >> 7;
        *state ^= *state << 17;
        (*state >> 8) as usize
    }

    #[test]
    fn any_keys_leave_a_whole_screen() {
        let desk = Desk::new("random", THREE);
        let names = NAMES.iter().map(|(name, _, _)| *name);
        // Not the two that run other programs.
        let names: Vec<_> = names
            .filter(|n| !["print-node", "man"].contains(n))
            .collect();
        let keys = [
            "\x182", "\x180", "\x18o", "\x18^", "\x18t", "\x18w", "\x1b\x06", "\x1b\x16", "H",
            "\x18\x02", "\x151", "-", "7", "n", "p", "l", " ", "\x7f", "e", "b", "\r", "\t",
            "\x07", "\x13o", "/e\r", "}", "\x1b/i\r", "\x1b{", "g", "Two", "\x1b?", "\x18bT",
            "\x19", "\x0b", "\x14", "\x1bx", "On", "m", "1",
        ];
        let mut state = 7;
        let mut reader = desk.open("Two", 24, false);
        for _ in 0..8_000 {
            match random(&mut state) % 40 {
                0 => {
                    let size = (1 + random(&mut state) % 40, 1 + random(&mut state) % 90);
                    reader.resize(size);
                }
                1 => {
                    let name = names[random(&mut state) % names.len()];
                    type_all(&mut reader, &format!("\x07\x07\x1bx{name}\r"));
                }
                _ => type_all(&mut reader, keys[random(&mut state) % keys.len()]),
            }
            while reader.moving.is_some() {
                reader.move_on();
            }
            let (lines, row, column) = reader.draw();
            let (rows, width) = reader.size;
            assert_eq!(lines.len(), rows);
            assert!(row < rows && column < width);
            let used: usize = windows(&reader).0.iter().map(|tall| tall + 1).sum();
            assert_eq!(used, rows.saturating_sub(1).max(2));
        }
    }

    #[test]
    fn windows_for_several_nodes_fit_any_screen() {
        let desk = Desk::new("several", THREE);
        for (rows, stays) in (1..14).flat_map(|rows| [(rows, false), (rows, true)]) {
            let mut reader = desk.open("One", rows, false);
            let places = ["One", "Two"].map(|node| desk.library.go(&format!("(m){node}"), None));
            let subjects = places.map(|place| Subject::Place(place.unwrap().source));
            reader.open_all(subjects.into(), stays);
            let used: usize = windows(&reader).0.iter().map(|tall| tall + 1).sum();
            assert_eq!(used, rows.saturating_sub(1).max(2), "{rows} {stays}");
        }
    }

    #[test]
    fn long_lines_can_be_cut() {
        let text = format!(
            "\x1f\nFile: m.info,  Node: Top\n\n{}\nshort\n",
            "long ".repeat(30)
        );
        let desk = Desk::new("cut", &text);
        let mut reader = desk.open("Top", 14, false);
        type_all(&mut reader, "\x18w");
        let lines = reader.draw().0;
        assert_eq!(
            lines[2],
            ["long ".repeat(11), "long$".into()].concat().as_bytes()
        );
        assert_eq!(lines[3], b"short");
        assert!(lines[12].starts_with(b"\x1b[7m--$--Info: (m)Top, 4 lines --All"));
    }

    #[test]
    fn hidden_marks_keep_the_places_of_references() {
        let text =
            "\x1f\nFile: m.info,  Node: Top,  Up: (dir)\n\nSee *note One::, and\n*note two\n\
            words: Two.  *Note a: (m)Two.\n\n* Menu:\n\n* One::  First.\n* 2: Two.  Next.\n\
            \x1f\nFile: m.info,  Node: One\n\x1f\nFile: m.info,  Node: Two\n";
        let desk = Desk::new("hidden", text);
        let mut reader = desk.open("Top", 24, false);
        for (name, value) in [("hide-note-references", "on"), ("nodeline", "no")] {
            reader.settings.set(name, value).unwrap();
        }
        reader.apply();
        let page = &reader.view.page;
        let shown = String::from_utf8(page.text.clone()).unwrap();
        assert_eq!(
            shown,
            "\nSee One, and\ntwo\nwords.  See a.\n\n* One    First.\n* 2        Next.\n"
        );
        let labels = page.references.iter().map(|r| &shown[r.start..r.label_end]);
        let labels: Vec<_> = labels.collect();
        assert_eq!(labels, ["One", "two\nwords", "a", "One", "2"]);
        // A window for each entry too, with the cursor in the last one, as in the reference.
        type_all(&mut reader, "\x1bxvisit-menu\r");
        assert_eq!(windows(&reader), (vec![6, 6, 8], "(m)Two".into()));
    }

    #[test]
    fn links_and_matches_look_different() {
        let desk = Desk::new("looks", THREE);
        let mut reader = desk.open("Two", 14, false);
        let row = |reader: &Reader, n: usize| {
            let (lines, ..) = reader.draw();
            String::from_utf8(lines[n].clone()).unwrap()
        };
        assert_eq!(row(&reader, 6), "See \x1b[m\x1b[4m*note One\x1b[m::.");
        press(&mut reader, Key::Byte(b'\t'));
        assert_eq!(row(&reader, 6), "See \x1b[m\x1b[1m*note One\x1b[m::.");
        press(&mut reader, Key::Byte(b'b'));
        answered(&mut reader, b'/', "one");
        assert_eq!(
            row(&reader, 6),
            "See \x1b[m\x1b[1m*note \x1b[m\x1b[7m\x1b[1mOne\x1b[m::."
        );
        answered(&mut reader, b'/', "none such");
        assert_eq!(row(&reader, 6), "See \x1b[m\x1b[1m*note One\x1b[m::.");
    }

    /// What a reader shows after a question's key and a typed answer.
    fn answered(reader: &mut Reader, key: u8, answer: &str) -> String {
        reader.act(
            command(Prefix::None, &Key::Byte(key), reader.vi).unwrap(),
            None,
        );
        for byte in answer.bytes() {
            reader.answer(Key::Byte(byte));
        }
        let (lines, ..) = reader.draw();
        reader.answer(Key::Enter);
        String::from_utf8(lines.last().unwrap().clone()).unwrap()
    }

    #[test]
    fn the_node_on_a_program_is_found_through_menus() {
        // The reference went to these nodes, from the top and from Other.
        for name in ["Invocation", "Invoking", "Options", "Invoking m"] {
            let node = |name: &str, menu: &str| {
                format!("\x1f\nFile: m.info,  Node: {name},  Up: Top\n\n{menu}\n")
            };
            let menu = format!("* Menu:\n\n* Other::\n* {name}::\n");
            let text = node("Top", &menu) + &node("Other", "") + &node(name, "");
            let desk = Desk::new("program", &text);
            for from in ["Top", "Other"] {
                let mut reader = desk.open(from, 14, false);
                answered(&mut reader, b'O', "m");
                assert_eq!(reader.view.title(), format!("(m){name}"));
            }
        }
    }

    #[test]
    fn an_answer_shows_after_a_long_question() {
        let label = "x".repeat(50);
        let text = format!("\x1f\nFile: m.info,  Node: Top\n\n* Menu:\n\n* {label}: Top.\n");
        let desk = Desk::new("long", &text);
        let mut reader = desk.open("Top", 14, false);
        press(&mut reader, Key::Byte(b'\t'));
        let line = answered(&mut reader, b'm', "tea pot");
        assert!(line.ends_with("xxx): tea pot"), "{line}");
        assert_eq!(line.len(), 59);
        // Letters of two columns are half as many.
        let label = "茶".repeat(25);
        let text = format!("\x1f\nFile: m.info,  Node: Top\n\n* Menu:\n\n* {label}: Top.\n");
        let desk = Desk::new("wide", &text);
        let mut reader = desk.open("Top", 14, false);
        press(&mut reader, Key::Byte(b'\t'));
        let line = answered(&mut reader, b'm', "tea pot");
        assert!(line.ends_with("茶): tea pot"), "{line}");
        assert_eq!(columns(line.as_bytes(), false), 58);
    }

    #[test]
    fn a_page_in_ascii_keeps_its_names_and_columns() {
        let text = "\x1f\nFile: m.info,  Node: Top\n\n* The ‘pot’:: “Café” 茶.\n";
        let mut manual = Manual::new("m".into(), "m".into(), text.into());
        manual.plain = true;
        let manual = Rc::new(manual);
        let library = Library::new(&[], Some("/nonexistent".as_ref()));
        let place = Place::node(&manual, 0);
        let mut view = View::new(&library, Subject::Place(place.source), 60, false);
        let row = view.rows.last().unwrap();
        assert_eq!(row.cells, b"* The 'pot':: \"Cafe'\" ???.");
        view.point = row.bytes.end - 2;
        assert_eq!(view.column(), 25);
        assert_eq!(last_line(&manual), "* The 'pot':: \"Cafe'\" ???.\n");
    }

    fn last_line(manual: &Manual) -> String {
        let text = String::from_utf8(manual.printed(0)).unwrap();
        text.split_inclusive('\n').next_back().unwrap().into()
    }

    #[test]
    fn keys_depend_on_the_prefix_and_the_style() {
        let quit = Some(Command::Quit);
        for vi in [false, true] {
            assert_eq!(command(Prefix::None, &Key::Byte(b'q'), vi), quit);
            assert_eq!(
                command(Prefix::Control, &Key::Byte(3), vi),
                Some(Command::Leave)
            );
            assert_eq!(command(Prefix::None, &Key::Home, vi), Some(Command::Start));
            assert_eq!(command(Prefix::Meta, &Key::Up, vi), None);
        }
        let find = |prefix, byte, vi| command(prefix, &Key::Byte(byte), vi);
        assert_eq!(find(Prefix::None, b'n', false), Some(Command::Next));
        assert_eq!(find(Prefix::None, b'n', true), Some(Command::Match(true)));
        assert_eq!(
            find(Prefix::Control, b'n', false),
            Some(Command::Match(true))
        );
        assert_eq!(find(Prefix::Control, b'n', true), Some(Command::Next));
        assert_eq!(find(Prefix::Meta, b'3', true), Some(Command::Digit(3)));
        assert_eq!(find(Prefix::Colon, b'q', true), quit);
        assert_eq!(find(Prefix::Zed, b'Z', true), quit);
        assert_eq!(find(Prefix::None, b'Z', false), None);
        assert_eq!(
            unknown("", &[Key::Escape, Key::Byte(1)]),
            "Unknown command (M-C-a)"
        );
    }
}
