//! The reader on a terminal: one window, a mode line, and a line for messages
//! and answers. The layout and the messages follow the reference's screens in
//! suite/golden and the notes in suite/README.md.
use crate::{
    keys::{command, unknown, Command, Count, Prefix, Question, KEYS, VI_KEYS},
    library::{entry, first_index, index, is_text, matching, Library, Place, Source},
    manual::{Manual, Page, Reference},
    view::{clipped, columns, layout, shown, Look, Subject, View},
};
use bu_regex::{Options, Regex};
use bu_screen::{Decoder, Input, InputMode, Key, Prompt, Screen, Terminal};
use std::{
    collections::VecDeque,
    io,
    ops::Range,
    process::ExitCode,
    rc::Rc,
    time::{Duration, Instant},
};

mod typed;

const WELCOME: &str = "This is Info. Type H for a list of keys, and q to quit.";
const LAST: &str = "No more nodes within this document";
const FIRST: &str = "No 'Prev' or 'Up' for this node within this document";
/// How long a counted move goes on before the keys are looked at.
const SLICE: Duration = Duration::from_millis(50);

struct Search {
    text: String,
    pattern: Regex,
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
    prompt: Prompt,
    note: String,
}

struct Reader<'a> {
    library: &'a Library,
    view: View,
    history: Vec<View>,
    size: (usize, usize),
    message: String,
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
    vi: bool,
    index: Option<&str>,
) -> ExitCode {
    match read(library, places, error, vi, index) {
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
    vi: bool,
    index: Option<&str>,
) -> io::Result<()> {
    let mut tty = Terminal::open_in(InputMode::Reader)?;
    let mut reader = Reader::new(library, &places, tty.size(), vi);
    reader.message = error.clone().unwrap_or_else(|| WELCOME.into());
    if let (Some(text), None) = (index, error) {
        reader.message.clear();
        reader.find_index(text);
        reader.history.clear();
    }
    let mut screen = Screen::new(bu_sys::Stdout, false)?;
    let mut decoder = Decoder::whole();
    let mut prefix = Prefix::None;
    let mut count = Count::default();
    loop {
        let is_moving = reader.moving.is_some();
        if !is_moving {
            let (lines, row, column) = reader.draw();
            screen.draw_at(reader.size.0, reader.size.1, &lines, row + 1, column + 1)?;
        }
        let input = if is_moving {
            decoder.read(&mut tty, Duration::ZERO)?
        } else if let Some(key) = reader.waiting.pop_front() {
            Input::Key(key)
        } else {
            decoder.read(&mut tty, Duration::MAX)?
        };
        let key = match input {
            Input::Key(key) if is_moving => {
                reader.interrupt(key);
                continue;
            }
            Input::Key(key) => key,
            Input::Eof | Input::Signal(_) => return Ok(()),
            Input::Suspend => {
                screen.suspend(&tty, true)?;
                continue;
            }
            Input::Resize => {
                reader.resize(tty.size());
                screen.invalidate();
                continue;
            }
            Input::Timeout => {
                reader.move_on();
                continue;
            }
        };
        if reader.asking.is_some() {
            reader.answer(key);
            continue;
        }
        if reader.typed.is_some() {
            reader.type_on(key);
            continue;
        }
        reader.message.clear();
        if count.take(prefix, &key, vi) {
            prefix = Prefix::None;
            continue;
        }
        prefix = match (prefix, &key) {
            (Prefix::None, Key::Escape) => Prefix::Meta,
            (Prefix::None, Key::Byte(24)) => Prefix::Control,
            (Prefix::None, Key::Byte(b':')) if vi => Prefix::Colon,
            (Prefix::None, Key::Byte(b'Z')) if vi => Prefix::Zed,
            _ => {
                match command(prefix, &key, vi) {
                    Some(Command::Quit) => return Ok(()),
                    Some(Command::Redraw) => screen.invalidate(),
                    Some(command) => reader.act(command, count.number()),
                    None => reader.message = unknown(prefix, &key),
                }
                count = Count::default();
                Prefix::None
            }
        };
    }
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
    fn new(library: &'a Library, places: &[Place], size: (usize, usize), vi: bool) -> Self {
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
        let mut view = View::new(library, subject, size.1);
        if let [place] = places {
            view.point = place.point.min(view.page.text.len().saturating_sub(1));
        }
        let mut reader = Self {
            library,
            view,
            history: Vec::new(),
            size,
            message: String::new(),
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
            vi,
        };
        let height = reader.height();
        reader.view.show_point(height);
        reader
    }

    fn height(&self) -> usize {
        self.size.0.saturating_sub(2).max(1)
    }

    fn resize(&mut self, size: (usize, usize)) {
        self.size = size;
        let height = self.height();
        for view in self.history.iter_mut().chain([&mut self.view]) {
            let start = view.rows[view.top].bytes.start;
            view.rows = layout(&view.page.text, size.1, view.page.plain);
            view.top = view.row(start);
            view.show_point(height);
        }
    }

    /// The lines of the screen, and where the cursor is.
    fn draw(&self) -> (Vec<Vec<u8>>, usize, usize) {
        let (rows, width) = self.size;
        let height = self.height();
        let view = &self.view;
        let mut lines = view.painted(height, &self.looks());
        lines.resize(height, Vec::new());
        let total = view.rows.len();
        let place = match (view.top, view.top + height >= total) {
            (0, true) => "All".into(),
            (0, false) => "Top".into(),
            (_, true) => "Bot".into(),
            (top, false) => format!("{}%", 100 * top / (total - height)),
        };
        let mode = format!("-----Info: {}, {total} lines --{place}", view.title());
        let mut mode = clipped(mode.as_bytes(), width);
        let used = bu_screen::columns(&mode);
        mode.resize(mode.len() + width - used, b'-');
        lines.push([b"\x1b[7m", &mode[..], b"\x1b[m"].concat());
        let mut cursor = (view.row(view.point) - view.top, view.column());
        let last = if let Some(asking) = &self.asking {
            let question = self.question(asking.question);
            let question = question.as_bytes();
            let mut line = [question, asking.prompt.line(), asking.note.as_bytes()].concat();
            // A line that is too long gives up its start, and not what is typed.
            let mut column = columns(&[question, asking.prompt.before_cursor()].concat(), false);
            let mut start = 0;
            for (_, bytes) in bu_locale::units(&line) {
                if column < width {
                    break;
                }
                column = column.saturating_sub(columns(bytes, false));
                start += bytes.len();
            }
            line.drain(..start);
            cursor = (height + 1, column);
            line
        } else if let Some(typed) = &self.typed {
            // The cursor stays in the text, at the match.
            typed.prompt(self.literal)
        } else {
            self.message.as_bytes().to_vec()
        };
        lines.push(clipped(&last, width));
        lines.truncate(rows);
        (lines, cursor.0.min(rows - 1), cursor.1.min(width - 1))
    }

    /// What looks different in the window: the links, the one that RET follows, and the matches
    /// of the last search.
    fn looks(&self) -> Vec<(Range<usize>, Look)> {
        let view = &self.view;
        let window = view.window(self.height());
        let next = self.under(|_| true).map(|r| r.start);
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
        let pattern = self.search.as_ref().filter(|_| self.marked);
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

    fn question(&self, question: Question) -> String {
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
        }
    }

    /// Show another page, and keep this one for `l`.
    fn show(&mut self, subject: Subject, point: usize) {
        let mut view = View::new(self.library, subject, self.size.1);
        view.point = point.min(view.page.text.len().saturating_sub(1));
        view.show_point(self.height());
        self.history.push(std::mem::replace(&mut self.view, view));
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
                self.message = crate::no_node(name);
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
            let height = self.height();
            self.view.show_point(height);
        }
    }

    fn pointer(&mut self, kind: &str) {
        let target = self.view.node().and_then(|(manual, node)| {
            let node = &manual.nodes[node];
            match kind {
                "Next" => node.next.clone(),
                "Prev" => node.prev.clone(),
                _ => node.up.clone(),
            }
        });
        let Some(target) = target else {
            self.message = format!("No '{kind}' pointer for this node");
            return;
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
            None => self.message = crate::no_node(&target),
        }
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
                self.message = FIRST.into();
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
                self.message = LAST.into();
                return false;
            }
        }
        true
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
            } else if !self.leave() {
                self.view.point = self.view.page.text.len().saturating_sub(1);
            }
        } else if view.top > 0 {
            view.top -= 1;
            view.keep_point(height);
        } else if self.back() {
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
        let to = if forward && row + 1 < self.view.rows.len() {
            row + 1
        } else if !forward && row > 0 {
            row - 1
        } else if forward && self.leave() {
            0
        } else if !forward && self.back() {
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
        let step = height.saturating_sub(2).max(1);
        let view = &mut self.view;
        if forward {
            if view.top + height < view.rows.len() {
                view.top += step;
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
        let height = self.height();
        self.view.show_point(height);
    }

    /// Move as often as the count says, the other way when it is negative. It is a number of
    /// lines for the keys that move by a screen, and of a node for those that go to the first
    /// or the last one. Other commands take no notice of it.
    fn counted(&mut self, command: Command, count: i64) {
        let ahead = count >= 0;
        let command = match command {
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
                if let Some(point) = self.view.step(self.view.point, forward) {
                    self.view.point = point;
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
            Command::Next => self.pointer("Next"),
            Command::Prev => self.pointer("Prev"),
            Command::Up => self.pointer("Up"),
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
                    self.message = crate::no_node("(dir)Top");
                }
            }
            Command::History => match self.history.pop() {
                Some(view) => self.view = view,
                None => self.message = "No earlier node in history".into(),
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
                    None if entries.is_empty() => self.message = "No menu in this node".into(),
                    None => self.message = format!("There aren't {n} items in this menu"),
                }
            }
            Command::Match(forward) => self.find(forward),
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
            Command::Help => {
                let mut text = KEYS.as_bytes().to_vec();
                if self.vi {
                    text.extend(VI_KEYS.bytes());
                }
                let title = "*Info Help*".to_string();
                let manual = self.view.manual().cloned();
                self.show(
                    Subject::Made {
                        title,
                        text,
                        manual,
                    },
                    0,
                );
            }
            Command::Abort => self.message = "Quit".into(),
            Command::Ask(question) => self.ask(question),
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
            Command::Delete => self.message = "Cannot delete the last window".into(),
            Command::Redraw | Command::Quit => {}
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
            self.message = "No more references here".into();
            return;
        };
        loop {
            let next = if forward {
                node.checked_add(1)
            } else {
                node.checked_sub(1)
            };
            let Some(next) = next.filter(|&n| n < manual.nodes.len()) else {
                self.message = (if forward { LAST } else { FIRST }).into();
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

    fn ask(&mut self, question: Question) {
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
                prompt: Prompt::default(),
                note: String::new(),
            });
        } else {
            self.message = none.into();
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
                let nodes = self.view.manual().map(|m| m.nodes.iter());
                nodes
                    .into_iter()
                    .flatten()
                    .map(|n| n.name.clone())
                    .collect()
            }
            _ => Vec::new(),
        }
    }

    /// A key while there is a question.
    fn answer(&mut self, key: Key) {
        let mut asking = self.asking.take().expect("a question is open");
        asking.note.clear();
        let question = asking.question;
        let line = String::from_utf8_lossy(asking.prompt.line()).into_owned();
        let names = self.names(question);
        let start = line.to_lowercase();
        let mut matches: Vec<&str> = names
            .iter()
            .map(String::as_str)
            .filter(|name| name.to_lowercase().starts_with(&start))
            .collect();
        matches.sort_unstable();
        matches.dedup();
        match key {
            Key::Escape | Key::Byte(7) => {
                self.message = "Quit".into();
                return;
            }
            Key::Byte(b'\t') => {
                let more = common(&matches);
                if matches.is_empty() {
                    asking.note = " [No completions]".into();
                } else if more.len() > line.len() {
                    // Take the letters as the name has them.
                    asking.prompt.edit(Key::End);
                    asking.prompt.edit(Key::Byte(21));
                    asking.prompt.edit(Key::Paste(more.as_bytes().to_vec()));
                } else if matches.len() > 1 {
                    asking.note =
                        format!(" [{} completions: {}]", matches.len(), matches.join(", "));
                }
            }
            Key::Enter => {
                let mut line = line;
                let must_match = matches!(question, Question::Menu | Question::Reference);
                if must_match && !line.is_empty() {
                    let exact = matches.iter().find(|name| name.to_lowercase() == start);
                    match (exact, matches.as_slice()) {
                        (Some(name), _) | (None, [name]) => line = name.to_string(),
                        (None, []) => asking.note = " [No completions]".into(),
                        (None, _) => asking.note = " [Not complete]".into(),
                    }
                }
                if asking.note.is_empty() {
                    self.message.clear();
                    self.answered(question, &line);
                    self.settle();
                    return;
                }
            }
            key => {
                asking.prompt.edit(key);
            }
        }
        self.asking = Some(asking);
    }

    fn answered(&mut self, question: Question, line: &str) {
        if let Question::Search { back, exact } = question {
            let text = match (&self.search, line) {
                (Some(last), "") => last.text.clone(),
                (None, "") => return,
                _ => line.to_string(),
            };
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
            Question::Node => match self.library.go(line.trim(), self.view.manual()) {
                Some(place) => self.go(place),
                None => self.message = crate::no_node(line.trim()),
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
                        self.message = crate::no_item(&word, &place.name());
                        self.go(place);
                    }
                }
            }
            Question::Program => {
                // From any node, the way starts at the top, as in the reference.
                let top = self.view.manual().map(|m| Place::node(m, m.top()));
                match top.and_then(|top| self.library.usage(&top, line.trim())) {
                    Some(place) => self.go(place),
                    None => self.message = format!("No node on running '{}'", line.trim()),
                }
            }
            Question::Index => self.find_index(line),
            Question::IndexMenu => self.index_menu(line),
            Question::Search { .. } => {}
        }
    }

    /// The pattern of a search's text. Case counts when it has a capital.
    fn pattern(&self, text: &str, exact: bool) -> Result<Regex, bu_regex::Error> {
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
        Regex::new(&source, options)
    }

    fn start_search(&mut self, text: String, exact: bool) {
        match self.pattern(&text, exact) {
            Ok(pattern) => {
                self.search = Some(Search { text, pattern });
            }
            Err(e) => self.message = format!("regexp error: {e}"),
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
            self.message = "No previous search string".into();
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
            self.message = "Search failed".into();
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
            self.message = "No indices found.".into();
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
            self.message = "No previous index search string".into();
            return;
        };
        if search.hits.is_empty() {
            self.message = format!("No index entries containing '{}'", search.text);
            return;
        }
        let Some((reference, name)) = search.hits.get(search.next).cloned() else {
            search.next = 0;
            self.message = format!("No more index entries containing '{}'", search.text);
            return;
        };
        search.next += 1;
        let label = raised(&reference.label, &search.text);
        let place = self.library.follow(&reference, Some(&search.manual));
        self.message = match place {
            Some(place) => {
                self.go(place);
                format!("Found '{label}' in {name}. (',' tries to find next.)")
            }
            None => crate::no_node(&reference.target),
        };
    }

    fn index_menu(&mut self, text: &str) {
        let Some(manual) = self.view.manual().cloned() else {
            return;
        };
        let hits = matching(&manual, text);
        if hits.is_empty() {
            self.message = format!("No index entries containing '{text}'");
            return;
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

    fn rows(text: &str, width: usize) -> Vec<String> {
        let rows = layout(text.as_bytes(), width, false).into_iter();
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
            Reader::new(&self.library, &[place], (rows, 60), vi)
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
            "See \x1b[m\x1b[1m*note \x1b[m\x1b[1m\x1b[7mOne\x1b[m::."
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
        let mut view = View::new(&library, Subject::Place(place.source), 60);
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
            assert_eq!(command(Prefix::Control, &Key::Byte(3), vi), quit);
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
            unknown(Prefix::Meta, &Key::Byte(1)),
            "Unknown command (M-C-a)"
        );
    }
}
