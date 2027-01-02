//! The editor: its buffers, what its keys do, and the questions it asks.
use super::*;
use buffer::{Format, Kind, Part};
use files::History;
use keymap::{Bound, Code};
use menus::{Cmd, Toggle};
use std::{
    ops::Range,
    process::{Command, Stdio},
    time::Instant,
};
mod checks;

/// Whether to go on, and what to do with the terminal set aside.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Outcome {
    Key,
    Quit,
    Suspend,
    /// Run a program on a copy of the text: the speller, or a formatter.
    Program {
        words: Vec<u8>,
        spell: bool,
    },
}
/// A question on the status line.
#[derive(Clone, PartialEq, Debug)]
pub(super) enum Ask {
    Find {
        replace: bool,
    },
    With,
    /// A match to replace, and the place of the sweep.
    Each(Range<usize>, Sweep),
    Write {
        exit: bool,
    },
    Insert,
    Execute,
    GoTo,
    GoToDirectory,
    FindName,
    Save,
    Exists {
        exit: bool,
    },
    Different {
        exit: bool,
    },
    Changed {
        exit: bool,
    },
    Locked(Vec<u8>),
    /// Whether to save a buffer that its linter would read from the disk.
    SaveToLint,
    /// Whether to open the named file, which a linter speaks of.
    OpenToLint(Vec<u8>),
    /// What to put in place of a word that the spelling program does not know.
    Respell,
}
impl Ask {
    fn choice(&self) -> bool {
        use Ask::*;
        matches!(
            self,
            Each(..)
                | Save
                | Exists { .. }
                | Different { .. }
                | Changed { .. }
                | Locked(_)
                | SaveToLint
                | OpenToLint(_)
        )
    }
    /// The list of old answers it adds to.
    fn history(&self) -> Option<usize> {
        match self {
            Ask::Find { .. } => Some(0),
            Ask::With => Some(1),
            Ask::Execute => Some(2),
            _ => None,
        }
    }
}
/// One Replace session: the start of the first match it offered before
/// wrapping to the top, which is where the swept text begins, and whether it
/// has wrapped.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub(super) struct Sweep {
    first: Option<usize>,
    wrapped: bool,
    /// Whether it had a match to ask about.
    asked: bool,
    count: usize,
    from: usize,
    /// The end of the marked text, when only that is swept, and its mark, which comes back.
    end: Option<usize>,
    pub mark: Option<usize>,
    /// The first row of the window before it, which comes back.
    top: view::Spot,
}
pub(super) struct Status {
    pub text: Vec<u8>,
    /// Shown even when the bars are hidden.
    pub loud: bool,
    pub alarm: bool,
    pub keys: usize,
    pub since: Instant,
    /// Stays until a key, even over the text.
    pub stays: bool,
}
/// The file browser: its directory, its entries, and the chosen one.
pub(super) struct Browser {
    pub dir: PathBuf,
    pub entries: Vec<Entry>,
    pub at: usize,
    /// The question that asked for the browser, and its answer so far.
    back: Ask,
    answer: Vec<u8>,
}
/// What a search in the help text must not change below it.
struct Covered {
    case: bool,
    regex: bool,
    backward: bool,
    asked: Option<Asked>,
}
/// A question that the help text covers, and its answer so far.
struct Asked {
    ask: Ask,
    prompt: Vec<u8>,
    caret: usize,
    old: Option<usize>,
    draft: Vec<u8>,
    /// What a replacement that is being asked about replaces.
    query: Vec<u8>,
}
pub(super) struct Entry {
    pub name: Vec<u8>,
    pub path: PathBuf,
    pub note: String,
}
#[derive(Default)]
struct Completion {
    start: usize,
    stem: Vec<u8>,
    from: usize,
    seen: Vec<Vec<u8>>,
}
pub(super) struct Editor {
    pub o: Config,
    pub bufs: Vec<Buffer>,
    pub at: usize,
    /// More than one buffer was open at some time.
    pub several: bool,
    /// The help text, when it is on the screen, and the menu it is about.
    pub viewer: Option<Buffer>,
    pub browser: Option<Browser>,
    pub ask: Option<Ask>,
    pub prompt: Vec<u8>,
    pub caret: usize,
    pub status: Option<Status>,
    pub query: Vec<u8>,
    pub case: bool,
    pub regex: bool,
    pub backward: bool,
    pub format: Format,
    pub part: Part,
    pub back_up: bool,
    pub convert: bool,
    /// The match to show in its own colors until the next key.
    pub spot: Option<Range<usize>>,
    pub recording: bool,
    /// The buffer was just read, written, or switched to.
    pub fresh: bool,
    pub size: (usize, usize),
    pub history: History,
    paste: Vec<u8>,
    /// What was copied in a prompt.
    answer: Vec<u8>,
    old: Option<usize>,
    draft: Vec<u8>,
    meta: bool,
    verbatim: Option<Vec<u8>>,
    last: Option<Cmd>,
    /// What is typed next is a step of its own to undo. Without that it joins what was typed
    /// last, also after the cursor was away from there.
    anew: bool,
    pieces: Vec<u8>,
    goal: Option<usize>,
    /// Hard wrapping made the next line, so it takes what the next wrap adds.
    spill: bool,
    cycle: usize,
    completion: Option<Completion>,
    macros: Vec<Key>,
    /// How many of the last keys are one command: Escape, and what follows it.
    chord: usize,
    /// How many bound texts are being typed, one in another.
    depth: usize,
    covered: Option<Covered>,
    /// Draw the whole screen again, as something else may have written on it.
    pub redraw: bool,
    clicked: Option<usize>,
    /// The names that Tab found for an answer, to show in place of the text.
    pub names: Vec<Vec<u8>>,
    /// How many buffers at the front have been checked for a lock.
    checked: usize,
    /// The buffer that was shown before the one now being opened.
    came_from: Option<usize>,
    /// Ring at the next drawing.
    pub bell: bool,
    linting: Option<checks::Linting>,
    spelling: Option<checks::Spelling>,
    /// Run the linter once the buffer is saved.
    lint_next: bool,
    /// Wait so long with the message on the screen, and then go on.
    pub pause: Option<Duration>,
}
fn step(text: &[u8], at: usize) -> usize {
    at + text[at..].units().next().map_or(0, |u| u.width())
}
fn step_back(text: &[u8], at: usize) -> usize {
    at - text[..at].units().next_back().map_or(0, |u| u.width())
}
fn plural(n: usize, one: &str) -> String {
    format!("{n} {one}{}", if n == 1 { "" } else { "s" })
}
impl Editor {
    pub fn new(o: Config, bufs: Vec<Buffer>) -> Self {
        let mut e = Self {
            several: bufs.len() > 1,
            at: 0,
            viewer: None,
            browser: None,
            ask: None,
            prompt: vec![],
            caret: 0,
            status: None,
            query: vec![],
            case: o.case,
            regex: o.regex,
            backward: false,
            format: Format::Unix,
            part: Part::All,
            back_up: false,
            convert: !o.raw,
            spot: None,
            recording: false,
            fresh: true,
            size: (24, 80),
            history: if o.history {
                History::load()
            } else {
                History::default()
            },
            paste: vec![],
            answer: vec![],
            old: None,
            draft: vec![],
            meta: false,
            verbatim: None,
            last: None,
            anew: false,
            pieces: vec![],
            goal: None,
            spill: false,
            cycle: 0,
            completion: None,
            macros: vec![],
            chord: 0,
            depth: 0,
            covered: None,
            redraw: false,
            clicked: None,
            names: vec![],
            checked: 0,
            came_from: None,
            bell: false,
            linting: None,
            spelling: None,
            lint_next: false,
            pause: None,
            o,
            bufs,
        };
        if let Some(search) = e.o.search.take() {
            e.query = search.pattern;
            (e.case, e.regex, e.spot) = (search.case, search.regex, search.found)
        }
        let read = |g: &Vec<u8>| g.starts_with(b"Read ");
        for b in &mut e.bufs {
            b.finish(&e.o)
        }
        if e.several && e.bufs[0].greeting.as_ref().is_some_and(read) {
            e.bufs[0].greeting = None;
            e.switched()
        }
        // A file that is read in view mode opens beside the others.
        e.o.multi |= e.o.view;
        e.greet();
        if let Some(path) = e.o.mistakes.clone() {
            e.ring([b"Mistakes in '", path.as_os_str().as_bytes(), b"'"].concat())
        } else if let Some(name) = e.o.syntax.clone().filter(|_| e.o.plain) {
            e.alarm([b"Unknown syntax name: ", &name[..]].concat())
        }
        e
    }
    pub fn buf(&mut self) -> &mut Buffer {
        match &mut self.viewer {
            Some(b) => b,
            None => &mut self.bufs[self.at],
        }
    }
    pub fn shown(&self) -> &Buffer {
        self.viewer.as_ref().unwrap_or(&self.bufs[self.at])
    }
    fn note(&mut self, text: impl Into<Vec<u8>>, loud: bool, alarm: bool) {
        self.status = Some(Status {
            text: text.into(),
            loud,
            alarm,
            keys: if self.o.quick || self.o.minibar || self.o.zero {
                1
            } else {
                20
            },
            since: Instant::now(),
            stays: false,
        })
    }
    /// A message that does not show when the bars are hidden.
    fn quiet(&mut self, text: impl Into<Vec<u8>>) {
        self.note(text, false, false)
    }
    pub fn say(&mut self, text: impl Into<Vec<u8>>) {
        self.note(text, true, false)
    }
    pub fn alarm(&mut self, text: impl Into<Vec<u8>>) {
        self.note(text, true, true)
    }
    /// An alarm about a key, which goes at the next one.
    fn briefly(&mut self, text: impl Into<Vec<u8>>) {
        self.alarm(text);
        if let Some(s) = &mut self.status {
            s.keys = 1
        }
    }
    /// An alarm about a file or a program, which is heard too.
    fn ring(&mut self, text: impl Into<Vec<u8>>) {
        self.bell = true;
        self.alarm(text)
    }
    fn greet(&mut self) {
        if let Some(text) = self.bufs[self.at].greeting.take() {
            if text.is_empty() {
                self.status = None
            } else {
                let quiet = [&b"Read "[..], b"Welcome "]
                    .iter()
                    .any(|t| text.starts_with(t));
                // The rest is what went wrong with the file.
                let alarm = !quiet && text != b"New File";
                self.bell |= alarm;
                self.note(text, !quiet, alarm)
            }
        }
    }
    fn switched(&mut self) {
        let b = &self.bufs[self.at];
        let name = if b.path.as_os_str().is_empty() {
            b"New Buffer".to_vec()
        } else {
            b.path.as_os_str().as_bytes().to_vec()
        };
        let lines = plural(buffer::lines(&b.data), "line");
        self.fresh = true;
        self.quiet([&name[..], b" -- ", lines.as_bytes()].concat())
    }

    /// Lock the files that are open, asking about those another editor has.
    pub fn take_locks(&mut self) {
        if !self.o.lock {
            return;
        }
        while self.checked < self.bufs.len() {
            let path = self.bufs[self.checked].path.clone();
            if !path.as_os_str().is_empty() {
                match files::holder(&path) {
                    Some(Ok(question)) => {
                        self.ask = Some(Ask::Locked(question));
                        return;
                    }
                    Some(Err(bad)) => {
                        self.bufs[self.checked].greeting = None;
                        self.alarm(bad)
                    }
                    None => {
                        self.lock(self.checked, false);
                    }
                }
            }
            self.checked += 1
        }
        self.came_from = None
    }
    /// Lock a buffer's file; false when another editor has it, and keeps it.
    /// `over` replaces the lock of another nano.
    fn lock(&mut self, i: usize, over: bool) -> bool {
        let b = &mut self.bufs[i];
        b.lock = None;
        if !self.o.lock || b.path.as_os_str().is_empty() {
            return true;
        }
        match files::lock(&b.path, &self.o.version, over) {
            Ok(lock) => {
                b.lock = lock;
                return b.lock.is_some();
            }
            // What is wrong with the file itself is said first.
            Err(_) if self.status.as_ref().is_some_and(|s| s.alarm) => (),
            Err(e) => {
                let text = format!("Error writing lock file: {}", files::plain(&e));
                self.alarm(text)
            }
        }
        true
    }
    fn answer_lock(&mut self, answer: u8) -> Outcome {
        self.ask = None;
        match (answer, self.came_from.take()) {
            (b'y', _) => {
                self.lock(self.checked, true);
                self.checked += 1;
            }
            // The buffers that were open before stay as they are.
            (_, Some(from)) => {
                self.linting = None;
                self.bufs.remove(self.checked);
                self.at = from;
                self.status = None
            }
            (b'n', None) => {
                self.bufs.remove(self.checked);
                if self.at >= self.bufs.len() {
                    self.at = self.bufs.len().saturating_sub(1)
                }
                if self.bufs.is_empty() {
                    let mut b = Buffer::empty();
                    b.finish(&self.o);
                    self.bufs.push(b);
                    self.say(self.welcome());
                } else {
                    self.greet()
                }
            }
            _ => return Outcome::Quit,
        }
        self.take_locks();
        if self.ask.is_none() {
            self.show_remark()
        }
        Outcome::Key
    }
    fn welcome(&self) -> String {
        let key = if self.o.modern { 'H' } else { 'G' };
        format!("Welcome to nano.  For basic help, type Ctrl+{key}.")
    }

    pub fn menu_is_choice(&self, ask: &Ask) -> bool {
        ask.choice()
    }
    /// How long to wait before something on the screen goes by itself.
    pub fn fades(&self) -> Option<Duration> {
        let over = self.o.zero || self.o.minibar;
        let status = self.status.as_ref().filter(|s| over && s.loud && !s.stays);
        if status.is_none() && self.spot.is_none() || self.ask.is_some() {
            return None;
        }
        let whole = Duration::from_millis(if self.o.quick { 800 } else { 1500 });
        let since = status.map_or(Duration::ZERO, |s| s.since.elapsed());
        Some(whole.saturating_sub(since))
    }
    /// The message goes with the old window, but not what a linter says.
    pub fn resized(&mut self) {
        self.status = None;
        if self.ask.is_none() && self.viewer.is_none() {
            self.show_remark()
        }
    }
    pub fn faded(&mut self) {
        self.spot = None;
        if self.o.zero || self.o.minibar {
            self.status = None
        }
    }
    fn start_prompt(&mut self, ask: Ask, text: Vec<u8>) {
        self.caret = text.len();
        self.prompt = text;
        self.ask = Some(ask);
        self.old = None;
        self.status = None;
        self.names.clear();
    }
    /// The text before the answer on the status line.
    pub fn label(&self) -> Vec<u8> {
        let Some(ask) = &self.ask else { return vec![] };
        let on = |flag: bool, text: &'static str| if flag { text } else { "" };
        match ask {
            Ask::Find { replace } => {
                let mut text = format!(
                    "Search{}{}{}{}{}",
                    on(self.case, " [Case Sensitive]"),
                    on(self.regex, " [Regexp]"),
                    on(self.backward, " [Backwards]"),
                    on(*replace, " (to replace)"),
                    on(*replace && self.shown().mark.is_some(), " in selection"),
                )
                .into_bytes();
                if !self.query.is_empty() {
                    text.extend(b" [");
                    text.extend(self.short_query(self.size.1 / 3));
                    text.push(b']')
                }
                text.extend(b": ");
                text
            }
            Ask::With => b"Replace with: ".to_vec(),
            Ask::Each(..) => b"Replace this instance?".to_vec(),
            Ask::Write { .. } => format!(
                "{}{}{}: ",
                match self.part {
                    Part::Append if self.shown().mark.is_some() => "Append Selection to File",
                    Part::Prepend if self.shown().mark.is_some() => "Prepend Selection to File",
                    Part::Append => "Append to File",
                    Part::Prepend => "Prepend to File",
                    Part::Selection => "Write Selection to File",
                    Part::All => "Write to File",
                },
                match self.format {
                    Format::Dos => " [DOS Format]",
                    Format::Mac => " [Mac Format]",
                    Format::Unix => "",
                },
                on(self.back_up, " [Backup]"),
            )
            .into_bytes(),
            Ask::Insert => {
                let dir = self.o.confine.as_ref().map_or(b"./".to_vec(), |d| {
                    [d.as_os_str().as_bytes(), b"/"].concat()
                });
                let start = match (self.o.multi, self.convert) {
                    (false, true) => "File to insert",
                    (false, false) => "File to insert unconverted",
                    (true, true) => "File to read into new buffer",
                    (true, false) => "File to read unconverted into new buffer",
                };
                [start.as_bytes(), b" [from ", &dir[..], b"]: "].concat()
            }
            Ask::Execute if self.o.multi => b"Command to execute in new buffer: ".to_vec(),
            Ask::Execute => b"Command to execute: ".to_vec(),
            Ask::GoTo => b"Enter line number, column number: ".to_vec(),
            Ask::GoToDirectory => b"Go To Directory: ".to_vec(),
            Ask::FindName => {
                let query = if self.query.is_empty() {
                    vec![]
                } else {
                    [b" [", &self.query[..], b"]"].concat()
                };
                let start = format!("Search{}", on(self.backward, " [Backwards]"));
                [start.as_bytes(), &query, b": "].concat()
            }
            Ask::Save => b"Save modified buffer?".to_vec(),
            Ask::Exists { .. } => [b"File \"", &self.prompt[..], b"\" exists; OVERWRITE?"].concat(),
            Ask::Different { .. } => b"Save file under DIFFERENT NAME?".to_vec(),
            Ask::Changed { .. } => {
                b"File was modified since you opened it; continue saving?".to_vec()
            }
            Ask::Locked(text) => text.clone(),
            Ask::SaveToLint => b"Save modified buffer before linting?".to_vec(),
            Ask::OpenToLint(name) => [
                b"This message is for unopened file ",
                &name[..],
                b", open it in a new buffer?",
            ]
            .concat(),
            Ask::Respell => b"Edit a replacement: ".to_vec(),
        }
    }
    pub fn menu(&self) -> menus::Menu {
        use menus::Menu;
        match &self.ask {
            None if self.viewer.is_some() => Menu::Viewer,
            None if self.browser.is_some() => Menu::Browser,
            None if self.linting.is_some() => Menu::Linter,
            None if self.spelling.is_some() => Menu::Spell,
            None => Menu::Main {
                several: self.bufs.len() > 1,
            },
            Some(Ask::Find { .. }) if self.viewer.is_some() => Menu::SearchHelp,
            Some(Ask::Find { replace: false }) => Menu::Search,
            Some(Ask::Find { replace: true }) => Menu::SearchToReplace,
            Some(Ask::With) => Menu::ReplaceWith,
            Some(Ask::GoToDirectory) => Menu::GoToDirectory,
            Some(Ask::FindName) => Menu::FindFile,
            Some(Ask::Write { .. }) => Menu::Write,
            Some(Ask::Insert) => Menu::Insert,
            Some(Ask::Execute) => Menu::Execute,
            Some(Ask::GoTo) => Menu::GoTo,
            Some(Ask::Respell) => Menu::Spell,
            Some(Ask::Each(..)) => Menu::YesNo { all: true },
            Some(_) => Menu::YesNo { all: false },
        }
    }

    fn write_prompt(&mut self, exit: bool) {
        let b = &self.bufs[self.at];
        self.format = if self.o.unix { Format::Unix } else { b.format };
        self.back_up = self.o.backup;
        let selection = !exit && !self.o.restricted && b.mark.is_some();
        self.part = if selection {
            Part::Selection
        } else {
            Part::All
        };
        let name = if selection {
            vec![]
        } else {
            b.path.as_os_str().as_bytes().to_vec()
        };
        self.start_prompt(Ask::Write { exit }, name)
    }
    /// Write the buffer to a name that was accepted; close it after `exit`.
    fn save(&mut self, name: Vec<u8>, exit: bool) -> Outcome {
        self.ask = None;
        let path = PathBuf::from(OsStr::from_bytes(&name));
        if let Err(e) = files::allowed(&path, &self.o, false) {
            self.alarm(files::read_failure(&e));
            return Outcome::Key;
        }
        let mut o = self.o.clone();
        o.backup = self.back_up;
        o.view = false;
        let (format, part) = (self.format, self.part);
        let b = &mut self.bufs[self.at];
        let old = std::mem::replace(&mut b.format, format);
        let whole = part == Part::All;
        let moved = b.path != path;
        let result = if whole {
            b.save(&path, &o).map(|_| buffer::lines(&b.data))
        } else {
            b.save_part(&path, part, &o)
        };
        match result {
            Ok(lines) => {
                if whole {
                    if moved {
                        b.syntax = syntax::choose(&o, &b.path, &b.data);
                    }
                } else {
                    b.format = old
                }
                self.fresh = true;
                self.note(
                    format!("Wrote {}", plural(lines, "line")),
                    !self.o.minibar,
                    false,
                );
                if whole && moved && !self.lock(self.at, false) {
                    self.alarm("Someone else is also editing this file")
                }
                if exit {
                    return self.close();
                }
                if std::mem::take(&mut self.lint_next) {
                    self.lint_file()
                }
            }
            Err(e) => {
                b.format = old;
                self.lint_next = false;
                self.ring(save_failure(&path, &e))
            }
        }
        Outcome::Key
    }
    /// Ask what a save to a name needs, and then save.
    fn check_save(&mut self, exit: bool, sure: bool) -> Outcome {
        let name = self.prompt.clone();
        let path = PathBuf::from(OsStr::from_bytes(&name));
        let b = &self.bufs[self.at];
        if self.part == Part::All {
            let own = b.path == path;
            if !own && !sure && !b.path.as_os_str().is_empty() {
                self.ask = Some(Ask::Different { exit });
                return Outcome::Key;
            }
            if !own && path.symlink_metadata().is_ok() {
                self.ask = Some(Ask::Exists { exit });
                return Outcome::Key;
            }
            if own && !self.o.no_read && b.changed(&path) {
                self.ask = Some(Ask::Changed { exit });
                return Outcome::Key;
            }
        } else if self.part == Part::Selection && path.symlink_metadata().is_ok() {
            self.ask = Some(Ask::Exists { exit });
            return Outcome::Key;
        }
        self.save(name, exit)
    }
    fn save_now(&mut self, exit: bool) -> Outcome {
        self.write_prompt(exit);
        self.part = Part::All;
        self.prompt = self.bufs[self.at].path.as_os_str().as_bytes().to_vec();
        self.caret = self.prompt.len();
        if self.prompt.is_empty() {
            return Outcome::Key;
        }
        self.check_save(exit, false)
    }
    /// Close the buffer without a question; the last one ends the program.
    fn close(&mut self) -> Outcome {
        let b = &self.bufs[self.at];
        if self.o.positions && !b.path.as_os_str().is_empty() {
            let row = buffer::lines(&b.data[..b.start()]) + 1;
            let col = b.data[b.start()..b.pos].units().count() + 1;
            files::remember(&b.path, row, col)
        }
        if self.bufs.len() == 1 {
            return Outcome::Quit;
        }
        self.bufs.remove(self.at);
        self.at %= self.bufs.len();
        self.checked = self.bufs.len();
        self.switched();
        self.goal = None;
        Outcome::Key
    }
    /// Open a buffer after the others and show it.
    fn adopt(&mut self, mut b: Buffer) {
        b.finish(&self.o);
        self.came_from = Some(self.at);
        self.checked = self.bufs.len();
        self.bufs.push(b);
        self.at = self.bufs.len() - 1;
        self.several = true;
        self.greet();
        self.take_locks();
    }

    /// Offer the next match from `start`, or from the top once the end is
    /// reached. After that wrap, only matches that end by the start of the
    /// first match offered before it, as the text from there on was already
    /// swept; with no such match, the sweep runs on to the end, as no text
    /// was swept before the wrap. A match that spans the starting cursor begins before it, so
    /// it is reached after the wrap.
    fn next_replacement(&mut self, start: Option<usize>, mut sweep: Sweep) {
        let b = &self.bufs[self.at];
        let find = |from: usize| b.seek(&self.query, self.regex, self.case, from, false);
        let mut found = match start.map_or(Ok(None), find) {
            Ok(found) => found,
            Err(text) => {
                self.ask = None;
                self.bufs[self.at].mark = sweep.mark;
                self.alarm(text);
                return;
            }
        };
        if let Some(end) = sweep.end {
            found = found.filter(|r| r.end <= end);
            sweep.wrapped = true;
        }
        if found.is_none() && !sweep.wrapped {
            sweep.wrapped = true;
            found = find(0).ok().flatten();
        }
        if let (true, Some(first)) = (sweep.wrapped, sweep.first) {
            // A wrapped match that starts before the swept text and ends in
            // it is passed over; a later one may still end before it.
            while let Some(r) = &found {
                if r.start >= first {
                    found = None;
                } else if r.end > first {
                    found = find(step(&b.data, r.start)).ok().flatten();
                    continue;
                }
                break;
            }
        }
        match found {
            Some(r) => {
                if !sweep.wrapped {
                    sweep.first.get_or_insert(r.start);
                }
                sweep.asked = true;
                self.bufs[self.at].pos = r.start;
                self.bufs[self.at].aim = Aim::Reveal;
                self.spot = Some(r.clone());
                self.ask = Some(Ask::Each(r, sweep))
            }
            None => {
                self.ask = None;
                self.spot = None;
                let b = &mut self.bufs[self.at];
                b.pos = sweep.from.min(b.data.len());
                b.mark = sweep.mark;
                b.top = sweep.top;
                b.aim = Aim::Reveal;
                if sweep.asked {
                    self.say(format!("Replaced {}", plural(sweep.count, "occurrence")))
                } else {
                    self.not_found()
                }
            }
        }
    }
    fn answer_each(&mut self, answer: u8) {
        while let Some(Ask::Each(range, mut sweep)) = self.ask.clone() {
            // A newline that the text needs after a replacement at its end is
            // not searched.
            let last = range.end == self.bufs[self.at].data.len();
            if answer != b'n' {
                let text = self.replacement(&range);
                let b = &mut self.bufs[self.at];
                b.change(range.clone(), &text, Kind::Replacement, false);
                sweep.count += 1;
                // The places after the match move by the change in length. The cursor and the
                // mark stay in front of what takes the place of an empty match.
                let moved = |at: usize| (at + text.len()).saturating_sub(range.len());
                let kept = |at: usize| {
                    if at >= range.end && at > range.start {
                        moved(at)
                    } else {
                        at
                    }
                };
                sweep.from = b.whole(kept(sweep.from));
                sweep.end = sweep.end.map(moved);
                sweep.mark = sweep.mark.map(|at| b.whole(kept(at)));
                if let (true, Some(first)) = (sweep.wrapped, &mut sweep.first) {
                    *first = moved(*first)
                }
            } else {
                self.bufs[self.at].pos = range.start;
            }
            // An empty match moves on by one character before the next search,
            // and none counts right after the text of another match.
            // After a no, the next match can start inside this one.
            let b = &self.bufs[self.at];
            let start = if last {
                None
            } else if answer == b'n' {
                Some(b.next())
            } else if !range.is_empty() && !self.empty_here() {
                Some(b.pos)
            } else {
                Some(b.next())
            };
            self.next_replacement(start, sweep);
            if answer != b'a' {
                break;
            }
        }
    }
    /// Whether the next match is an empty one at the cursor.
    fn empty_here(&self) -> bool {
        let b = &self.bufs[self.at];
        self.regex
            && b.seek(&self.query, true, self.case, b.pos, false)
                .is_ok_and(|r| r == Some(b.pos..b.pos))
    }
    /// The replacement text, where \1 to \9 are groups of a regex.
    fn replacement(&self, range: &Range<usize>) -> Vec<u8> {
        if !self.regex {
            return self.prompt.clone();
        }
        let data = &self.bufs[self.at].data;
        let groups = syntax::regex(&self.query, !self.case)
            .ok()
            .and_then(|r| r.captures_at_bytes(data, range.start).ok().flatten())
            .unwrap_or_default();
        let mut out = vec![];
        let mut rest = &self.prompt[..];
        while let Some((&c, more)) = rest.split_first() {
            match more.first() {
                Some(d @ b'1'..=b'9') if c == b'\\' => {
                    if let Some(Some(r)) = groups.get(usize::from(d - b'0')) {
                        out.extend(&data[r.clone()])
                    }
                    rest = &more[1..];
                }
                _ => {
                    out.push(c);
                    rest = more
                }
            }
        }
        out
    }
    /// The pattern, or the start of a wider one and three dots.
    fn short_query(&self, most: usize) -> Vec<u8> {
        if view::width(&self.query) <= most {
            return self.query.clone();
        }
        // Measured: these are bytes, up to the end of a character.
        let mut end = most.min(self.query.len());
        while !self.query.is_boundary(end) {
            end += 1
        }
        [&self.query[..end], b"..."].concat()
    }
    fn not_found(&mut self) {
        let query = self.short_query(self.size.1 / 2);
        let text = [b"\"", &query[..], b"\" not found"].concat();
        self.alarm(text)
    }
    fn find(&mut self, backward: bool) {
        if self.query.is_empty() {
            // The last search of an earlier session.
            let last = self.history.lists[0].last();
            self.query = last.cloned().unwrap_or_default();
        }
        if self.query.is_empty() {
            self.alarm("No current search pattern");
            return;
        }
        let (query, regex, case) = (self.query.clone(), self.regex, self.case);
        let b = self.buf();
        let here = b.pos;
        let from = if backward { here } else { step(&b.data, here) };
        let mut wrapped = !backward && here == b.data.len();
        let first = if wrapped {
            Ok(None)
        } else {
            b.seek(&query, regex, case, from, backward)
        };
        let found = first.and_then(|r| match r {
            Some(r) => Ok(Some(r)),
            None => {
                wrapped = true;
                let end = if backward { b.data.len() + 1 } else { 0 };
                b.seek(&query, regex, case, end, backward)
            }
        });
        match found {
            Err(text) => self.alarm(text),
            Ok(None) => self.not_found(),
            Ok(Some(r)) => {
                b.pos = r.start;
                b.aim = Aim::Reveal;
                self.status = None;
                self.o.post = self.viewer.is_none();
                self.spot = Some(r.clone());
                self.goal = None;
                if r.start == here {
                    self.say("This is the only occurrence")
                } else if wrapped {
                    self.say("Search Wrapped")
                }
            }
        }
    }

    fn insert_file(&mut self, name: &[u8]) {
        let path = files::real(name);
        if self.o.multi {
            let o = Config {
                raw: !self.convert,
                ..self.o.clone()
            };
            match Buffer::open(path, &o) {
                Ok(mut b) => {
                    if self.o.positions {
                        if let Some((r, c)) = files::position(&b.path) {
                            b.go(r, c)
                        }
                    }
                    self.adopt(b)
                }
                Err(e) => self.ring(files::read_failure(&e)),
            }
            return;
        }
        let read = files::allowed(&path, &self.o, true).and_then(|()| {
            if path.is_dir() {
                return Err(files::directory(&path));
            }
            files::is_device(&path)?;
            fs::read(&path).map_err(|e| match e.kind() {
                io::ErrorKind::NotFound => {
                    options::complain("File \"", path.as_os_str().as_bytes(), "\" not found")
                }
                _ => files::reading(&path, &e),
            })
        });
        match read {
            Ok(data) => self.take_text(data, Kind::Insertion),
            Err(e) => self.ring(files::read_failure(&e)),
        }
    }
    /// Convert the line endings, unless the prompt or -N says to keep them.
    fn decode(&self, data: &mut Vec<u8>) -> Format {
        if self.convert {
            buffer::decode(data)
        } else {
            Format::Unix
        }
    }
    fn take_text(&mut self, mut data: Vec<u8>, kind: Kind) {
        let format = self.decode(&mut data);
        let note = buffer::size_note(&data, format);
        let height = view_geometry(self, self.size).height;
        let b = &mut self.bufs[self.at];
        b.change(b.pos..b.pos, &data, kind, false);
        if buffer::lines(&data) >= height {
            b.aim = Aim::Reveal
        }
        self.say(format!("Read {note}"))
    }
    /// Run a shell command and read what it writes. A command after "|"
    /// reads the marked text, or all of it, and what it writes replaces that.
    fn execute(&mut self, text: &[u8]) {
        let (filter, command) = match text.strip_prefix(b"|") {
            Some(rest) => (true, rest),
            None => (false, text),
        };
        let b = &self.bufs[self.at];
        let range = b.region().unwrap_or(0..b.data.len());
        let input = if filter {
            b.data[range.clone()].to_vec()
        } else {
            vec![]
        };
        let output = shell(command, filter.then_some(input));
        let mut data = match output {
            Ok((data, true)) => data,
            Ok((data, false)) => {
                // The last line that it wrote, without the name that wrote it.
                let text = data.strip_suffix(b"\n").unwrap_or(&data);
                let last = text.rsplit(|&c| c == 10).next().unwrap_or_default();
                let colon = last.windows(2).position(|pair| pair == b": ");
                let why = colon.map_or(b"---".as_slice(), |at| &last[at + 2..]);
                self.ring([b"Error: ", why].concat());
                return;
            }
            Err(e) => {
                self.ring(format!("Error: {}", files::plain(&e)));
                return;
            }
        };
        if self.o.multi {
            let mut b = Buffer::empty();
            b.format = self.decode(&mut data);
            b.greeting = Some(format!("Read {}", buffer::size_note(&data, b.format)).into());
            b.data = data;
            b.saved = None;
            self.adopt(b);
            return;
        }
        if !filter {
            self.take_text(data, Kind::Insertion);
            return;
        }
        let format = self.decode(&mut data);
        let note = buffer::size_note(&data, format);
        self.filter(range, &data, false);
        self.say(format!("Read {note}"))
    }
    /// Put the text a program made in place of the marked text, or of it all.
    fn filter(&mut self, range: Range<usize>, data: &[u8], stay: bool) {
        let b = &mut self.bufs[self.at];
        let marked = b.mark.take().is_some();
        let row = b.data[..b.pos].iter().filter(|&&c| c == 10).count();
        let col = if stay {
            b.data[b.start()..b.pos].units().count()
        } else {
            0
        };
        b.change(range, data, Kind::Filter, false);
        if stay || !marked {
            b.go(row as isize + 1, col as isize + 1);
            b.aim = Aim::Flow;
            let pos = b.pos;
            b.rest_at(pos)
        }
    }
    /// The text that a speller or a formatter gets, from the marked text.
    pub fn program_text(&self) -> Vec<u8> {
        let b = &self.bufs[self.at];
        b.data[b.region().unwrap_or(0..b.data.len())].to_vec()
    }
    pub fn program_done(&mut self, name: &[u8], spell: bool, result: io::Result<Option<Vec<u8>>>) {
        let quoted = |a: &str, b: &str| [a.as_bytes(), name, b.as_bytes()].concat();
        match result {
            Err(_) => self.alarm(quoted("Error invoking '", "'")),
            Ok(None) => self.alarm(quoted("Program '", "' complained")),
            Ok(Some(text)) if text == self.program_text() => self.say("Nothing changed"),
            Ok(Some(text)) => {
                let b = &self.bufs[self.at];
                let range = b.region().unwrap_or(0..b.data.len());
                self.filter(range, &text, true);
                self.say(if spell {
                    "Finished checking spelling"
                } else {
                    "Buffer has been processed"
                })
            }
        }
    }

    fn leave_prompt(&mut self) {
        self.ask = None;
        self.prompt.clear();
        self.caret = 0;
        self.lint_next = false;
        self.names.clear();
    }
    fn choice_key(&mut self, key: Key) -> Outcome {
        if key == Key::Escape {
            self.meta ^= true;
            return Outcome::Key;
        }
        let meta = std::mem::take(&mut self.meta);
        let answer = match key {
            Key::Byte(b'x' | b'X') if meta => {
                self.o.hide ^= true;
                return Outcome::Key;
            }
            Key::Byte(12) => {
                self.redraw = true;
                return Outcome::Key;
            }
            // The same letters with Control, and the ones that stand for a yes and a no.
            Key::Byte(0 | 25) => b'y',
            Key::Byte(14 | 17) => b'n',
            Key::Byte(1) => b'a',
            Key::Byte(c) => c.to_ascii_lowercase(),
            _ => 0,
        };
        let Some(ask) = self.ask.clone() else {
            return Outcome::Key;
        };
        let all = matches!(ask, Ask::Each(..));
        if !(matches!(answer, 3 | b'y' | b'n') || all && answer == b'a') {
            self.bell = true;
            return Outcome::Key;
        }
        let yes = answer == b'y';
        match ask {
            Ask::Locked(_) => return self.answer_lock(answer),
            Ask::SaveToLint if yes => {
                self.lint_next = true;
                return self.save_now(false);
            }
            Ask::SaveToLint if answer == b'n' => self.lint_file(),
            Ask::SaveToLint => {
                self.leave_prompt();
                self.quiet("Cancelled")
            }
            Ask::OpenToLint(name) => self.answer_open(&name, answer),
            Ask::Each(..) if self.spelling.is_some() => self.answer_misspelled(answer),
            Ask::Each(_, sweep) => {
                if answer == 3 {
                    self.leave_prompt();
                    self.spot = None;
                    let b = &mut self.bufs[self.at];
                    b.pos = sweep.from.min(b.data.len());
                    b.mark = sweep.mark;
                    b.top = sweep.top;
                    self.say(format!("Replaced {}", plural(sweep.count, "occurrence")))
                } else {
                    self.answer_each(answer)
                }
            }
            Ask::Save if answer == 3 => {
                self.leave_prompt();
                self.quiet("Cancelled")
            }
            Ask::Save if yes => {
                self.write_prompt(true);
                if self.o.restricted && !self.prompt.is_empty() {
                    return self.check_save(true, false);
                }
            }
            Ask::Save => {
                self.leave_prompt();
                return self.close();
            }
            Ask::Exists { exit } | Ask::Changed { exit } if yes => {
                let name = self.prompt.clone();
                return self.save(name, exit);
            }
            Ask::Different { exit } if yes => return self.check_save(exit, true),
            Ask::Exists { exit } | Ask::Different { exit } => {
                // Control+C goes back to the name too.
                self.caret = self.prompt.len();
                self.ask = Some(Ask::Write { exit })
            }
            _ => self.leave_prompt(),
        }
        Outcome::Key
    }
    /// Give the prompt an older or newer answer from its list.
    fn recall(&mut self, older: bool) {
        let Some(which) = self.ask.as_ref().and_then(Ask::history) else {
            return;
        };
        let list = &self.history.lists[which];
        let at = match (self.old, older) {
            (None, true) if !list.is_empty() => {
                self.draft = self.prompt.clone();
                Some(list.len() - 1)
            }
            (Some(i), true) => Some(i.saturating_sub(1)),
            (Some(i), false) if i + 1 < list.len() => Some(i + 1),
            (Some(_), false) => None,
            _ => return,
        };
        self.prompt = at.map_or_else(|| std::mem::take(&mut self.draft), |i| list[i].clone());
        self.old = at;
        self.caret = self.prompt.len();
    }
    fn prompt_key(&mut self, key: Key) -> Outcome {
        let Some(ask) = self.ask.clone() else {
            return Outcome::Key;
        };
        if ask.choice() {
            return self.choice_key(key);
        }
        let meta = std::mem::take(&mut self.meta);
        // Control+H, where the terminal tells it from Backspace.
        let key = match key {
            Key::Modified(base, 4) if *base == Key::Byte(b'h') => {
                if self.o.modern {
                    Key::Byte(7)
                } else {
                    Key::Backspace
                }
            }
            key => key,
        };
        // A search in the help text is a plain one, and only for the text that is shown.
        if self.menu() == menus::Menu::SearchHelp {
            let other = match key {
                Key::Byte(c) if meta => matches!(c.to_ascii_lowercase(), b'c' | b'r' | b'b' | b'x'),
                Key::Byte(c) => matches!(c, 18 | 20 | 31),
                _ => false,
            };
            if other {
                self.bell = true;
                return Outcome::Key;
            }
        }
        let named = self.o.restricted
            && matches!(ask, Ask::Write { .. })
            && !self.bufs[self.at].path.as_os_str().is_empty();
        match key {
            Key::Escape => self.meta = !meta,
            Key::Backspace if meta => self.bell = true,
            Key::Byte(c) if meta => match (c.to_ascii_lowercase(), &ask) {
                (b'c', Ask::Find { .. }) => self.case ^= true,
                (b'r', Ask::Find { .. }) => self.regex ^= true,
                (b'b', Ask::Find { .. }) => self.backward ^= true,
                (b'd', Ask::Write { .. }) => {
                    self.format = if self.format == Format::Dos {
                        Format::Unix
                    } else {
                        Format::Dos
                    }
                }
                (b'm', Ask::Write { .. }) => {
                    self.format = if self.format == Format::Mac {
                        Format::Unix
                    } else {
                        Format::Mac
                    }
                }
                (k @ (b'a' | b'p'), Ask::Write { .. }) if !self.o.restricted => {
                    let to = if k == b'a' {
                        Part::Append
                    } else {
                        Part::Prepend
                    };
                    let b = &self.bufs[self.at];
                    let marked = b.mark.is_some();
                    if self.part == to {
                        self.part = if marked { Part::Selection } else { Part::All }
                    } else {
                        if self.part == Part::All && self.prompt == b.path.as_os_str().as_bytes() {
                            self.prompt.clear();
                            self.caret = 0
                        }
                        self.part = to
                    }
                }
                // It stays as it is for later files.
                (b'b', Ask::Write { .. }) if !self.o.restricted => {
                    self.back_up ^= true;
                    self.o.backup = self.back_up
                }
                (b'f', Ask::Insert | Ask::Execute) if !self.o.view => self.o.multi ^= true,
                (b'n', Ask::Insert) => self.convert ^= true,
                (b'6' | b'^', _) => {
                    self.answer.clone_from(&self.prompt);
                    self.caret = 0
                }
                (b' ', _) => return self.prompt_key(Key::Modified(Key::Left.into(), 4)),
                (b'\\', Ask::Execute) => {
                    if self.prompt.first() == Some(&b'|') {
                        self.prompt.remove(0);
                        self.caret = self.caret.saturating_sub(1)
                    } else {
                        self.prompt.insert(0, b'|');
                        self.caret += 1
                    }
                }
                (b'x', _) => self.o.hide ^= true,
                (b'\\', Ask::FindName) => return self.first_or_last(false),
                (b'/', Ask::FindName) => return self.first_or_last(true),
                _ => self.bell = true,
            },
            Key::Enter => return self.accept(ask),
            Key::Byte(3) if ask == Ask::Respell => self.end_spelling(),
            Key::Byte(3) => {
                self.leave_prompt();
                self.quiet("Cancelled")
            }
            Key::Byte(7) | Key::Function(1) => {
                if self.viewer.is_some() {
                    self.bell = true;
                    return Outcome::Key;
                }
                let menu = self.menu();
                let asked = Asked {
                    ask,
                    prompt: self.prompt.clone(),
                    caret: self.caret,
                    old: self.old,
                    draft: self.draft.clone(),
                    query: self.query.clone(),
                };
                self.leave_prompt();
                self.open_help(menu, Some(asked))
            }
            Key::Byte(12) => self.redraw = true,
            Key::Byte(c @ (25 | 22)) if ask == Ask::FindName => return self.first_or_last(c == 22),
            Key::Byte(18) if matches!(ask, Ask::Find { .. }) => {
                let replace = matches!(ask, Ask::Find { replace: false });
                if replace && self.o.view {
                    return Outcome::Key;
                }
                self.ask = Some(Ask::Find { replace })
            }
            Key::Byte(20 | 31) if ask == (Ask::Find { replace: false }) => {
                self.ask = Some(Ask::GoTo);
            }
            // The first and the last line, from the prompts for a line and for a search.
            Key::Byte(c @ (25 | 22)) if matches!(ask, Ask::GoTo | Ask::Find { replace: false }) => {
                self.leave_prompt();
                self.buf().unshift();
                return self.run(match c {
                    25 => Cmd::FirstLine,
                    _ => Cmd::LastLine,
                });
            }
            Key::Byte(20) if ask == Ask::GoTo => {
                self.ask = Some(Ask::Find { replace: false });
            }
            Key::Byte(c @ (23 | 15)) if ask == Ask::GoTo => {
                self.leave_prompt();
                self.buf().unshift();
                return self.run(match c {
                    23 => Cmd::ParagraphStart,
                    _ => Cmd::ParagraphEnd,
                });
            }
            Key::Byte(24) if ask == Ask::Insert && !self.o.view => {
                self.start_prompt(Ask::Execute, vec![])
            }
            Key::Byte(20)
                if matches!(ask, Ask::Insert | Ask::Write { .. }) && !self.o.restricted =>
            {
                self.browse(ask)
            }
            Key::Byte(c @ (19 | 20 | 25 | 10 | 15 | 22 | 26)) if ask == Ask::Execute => {
                self.leave_prompt();
                return match c {
                    26 => Outcome::Suspend,
                    19 | 20 => self.run(Cmd::Spell),
                    25 => self.run(Cmd::Linter),
                    10 => self.run(Cmd::JustifyAll),
                    15 => self.run(Cmd::Formatter),
                    _ => self.run(Cmd::CutTillEnd),
                };
            }
            Key::Up | Key::Byte(16) => self.recall(true),
            Key::Down | Key::Byte(14) => self.recall(false),
            Key::Byte(0) => return self.prompt_key(Key::Modified(Key::Right.into(), 4)),
            Key::Left | Key::Byte(2) => self.caret = step_back(&self.prompt, self.caret),
            Key::Right | Key::Byte(6) => self.caret = step(&self.prompt, self.caret),
            Key::Home | Key::Byte(1) => self.caret = 0,
            Key::End | Key::Byte(5) => self.caret = self.prompt.len(),
            _ if named => (),
            // The keys with Shift are the plain ones, but for Delete.
            Key::Modified(base, 1) if *base == Key::Delete => {
                return self.prompt_key(Key::Backspace)
            }
            Key::Modified(base, 1) if !matches!(*base, Key::Byte(9) | Key::Function(_)) => {
                return self.prompt_key(*base)
            }
            Key::Modified(base, 4 | 5) if matches!(*base, Key::Left | Key::Right) => {
                let answer = Buffer {
                    data: self.prompt.clone(),
                    pos: self.caret,
                    ..Buffer::default()
                };
                self.caret = if *base == Key::Left {
                    answer.previous_word(&self.o)
                } else {
                    answer.next_word(&self.o)
                }
            }
            Key::Modified(base, 3) if *base == Key::Left => self.caret = 0,
            Key::Modified(base, 3) if *base == Key::Right => self.caret = self.prompt.len(),
            Key::Backspace => {
                let start = step_back(&self.prompt, self.caret);
                self.prompt.drain(start..self.caret);
                self.caret = start
            }
            Key::Delete | Key::Byte(4) => {
                let end = step(&self.prompt, self.caret);
                self.prompt.drain(self.caret..end);
            }
            // The rest of the answer, or at its end all of it.
            Key::Byte(11) | Key::Function(9) => {
                if self.caret == self.prompt.len() {
                    self.caret = 0
                }
                self.prompt.truncate(self.caret)
            }
            Key::Byte(21) | Key::Function(10) => {
                let line = if self.answer.is_empty() {
                    self.paste.split(|&c| c == 10).next().unwrap_or_default()
                } else {
                    &self.answer
                };
                let line = line.to_vec();
                self.type_answer(&line)
            }
            Key::Byte(9) if matches!(ask, Ask::Insert | Ask::Write { .. }) => self.complete_name(),
            Key::Byte(c @ 32..=255) => self.type_answer(&[c]),
            Key::Paste(mut text) => {
                // Only the text of the lines: an answer has no line ends.
                text.retain(|c| !matches!(c, 10 | 13));
                self.type_answer(&text)
            }
            _ => self.bell = true,
        }
        Outcome::Key
    }
    fn type_answer(&mut self, text: &[u8]) {
        self.prompt.splice(self.caret..self.caret, text.to_vec());
        self.caret += text.len()
    }
    /// Complete a file name as far as the names that start so agree, and list them.
    fn complete_name(&mut self) {
        let typed = self.prompt[..self.caret].to_vec();
        let at = typed.iter().rposition(|&c| c == b'/').map_or(0, |i| i + 1);
        let dir = if at == 0 { &b"."[..] } else { &typed[..at] };
        let mut found: Option<Vec<u8>> = None;
        self.names.clear();
        for e in fs::read_dir(files::real(dir))
            .into_iter()
            .flatten()
            .flatten()
        {
            let mut name = e.file_name().into_vec();
            if !name.starts_with(&typed[at..]) || at == typed.len() && name.starts_with(b".") {
                continue;
            }
            self.names.push(name.clone());
            if e.path().is_dir() {
                name.push(b'/')
            }
            found = Some(match found {
                None => name,
                Some(old) => old
                    .iter()
                    .zip(&name)
                    .take_while(|(a, b)| a == b)
                    .map(|(a, _)| *a)
                    .collect(),
            })
        }
        if let Some(name) = found.filter(|n| n.len() > typed.len() - at) {
            self.type_answer(&name[typed.len() - at..])
        }
        if self.names.len() < 2 {
            self.names.clear()
        }
        self.names
            .sort_by_cached_key(|name| (name.to_ascii_lowercase(), name.clone()))
    }
    /// Act on the text given to a prompt.
    fn accept(&mut self, ask: Ask) -> Outcome {
        let text = std::mem::take(&mut self.prompt);
        self.caret = 0;
        self.ask = None;
        self.names.clear();
        if let Some(which) = ask.history() {
            self.history.add(which, &text)
        }
        match ask {
            Ask::Find { replace } => {
                if !text.is_empty() {
                    self.query = text
                }
                if self.query.is_empty() {
                    self.quiet("Cancelled")
                } else if replace {
                    self.start_prompt(Ask::With, vec![])
                } else {
                    self.travel(|e| e.find(e.backward))
                }
            }
            Ask::With => {
                self.prompt = text;
                let from = self.bufs[self.at].pos;
                let region = self.bufs[self.at].region();
                let sweep = Sweep {
                    from,
                    end: region.as_ref().map(|r| r.end),
                    mark: self.bufs[self.at].mark.take(),
                    top: self.bufs[self.at].top,
                    ..Sweep::default()
                };
                self.next_replacement(Some(region.map_or(from, |r| r.start)), sweep);
            }
            Ask::Write { .. } if text.is_empty() => self.quiet("Cancelled"),
            Ask::Write { exit } => {
                self.prompt = files::real(&text).into_os_string().into_vec();
                return self.check_save(exit, false);
            }
            Ask::Insert if text.is_empty() && self.o.multi => {
                let mut b = Buffer::empty();
                b.greeting = Some(vec![]);
                self.adopt(b)
            }
            Ask::Insert if text.is_empty() => self.quiet("Cancelled"),
            Ask::Insert => self.insert_file(&text),
            Ask::Execute if text.is_empty() => self.quiet("Cancelled"),
            Ask::Execute => self.execute(&text),
            Ask::GoTo if text.is_empty() => self.quiet("Cancelled"),
            Ask::GoTo => match std::str::from_utf8(&text).ok().and_then(options::location) {
                Some((line, col)) => self.travel(|e| e.go(line, col)),
                None => self.alarm("Invalid line or column number"),
            },
            Ask::GoToDirectory => self.enter_directory(files::real(&text)),
            Ask::FindName => self.find_name(&text),
            Ask::Respell => self.respell(text),
            _ => (),
        }
        Outcome::Key
    }

    fn go(&mut self, line: isize, col: Option<isize>) {
        if let Some(col) = col {
            let o = self.o.clone();
            self.buf().go_to_column(line, col, &o);
            self.goal = None;
            return;
        }
        // A line alone keeps the column.
        let o = self.o.clone();
        let goal = self.goal.take();
        let b = self.buf();
        let lay = view::Lay::new(&b.data, &o, 1);
        let goal = goal.unwrap_or_else(|| lay.col(lay.line_of(b.pos), b.pos));
        b.go(line, 1);
        let lay = view::Lay::new(&b.data, &o, usize::MAX / 2);
        b.pos = lay.place(lay.spot(b.pos), goal);
        self.goal = Some(goal)
    }
    /// Do something that can move the cursor, and lets go of what Shift marked if it did.
    fn travel<T>(&mut self, go: impl FnOnce(&mut Self) -> T) -> T {
        let from = self.buf().pos;
        let done = go(self);
        let b = self.buf();
        if b.pos != from {
            b.unshift()
        }
        done
    }
    fn open_help(&mut self, menu: menus::Menu, asked: Option<Asked>) {
        self.covered = Some(Covered {
            case: std::mem::take(&mut self.case),
            regex: std::mem::take(&mut self.regex),
            backward: std::mem::take(&mut self.backward),
            asked,
        });
        self.viewer = Some(Buffer {
            data: menus::help_text(&self.o, menu),
            saved: Some(0),
            ..Buffer::default()
        });
        self.goal = None;
        self.spot = None;
        self.status = None;
    }
    /// Choose the first or the last file of the browser, from the prompt for a name.
    fn first_or_last(&mut self, last: bool) -> Outcome {
        self.leave_prompt();
        if let Some(b) = &mut self.browser {
            b.at = if last { b.entries.len() - 1 } else { 0 }
        }
        Outcome::Key
    }
    fn browse(&mut self, back: Ask) {
        let answer = self.prompt.clone();
        let typed = PathBuf::from(OsStr::from_bytes(&self.prompt));
        let dir = if typed.is_dir() {
            typed
        } else {
            let parent = typed.parent().filter(|p| !p.as_os_str().is_empty());
            parent.unwrap_or(Path::new(".")).to_owned()
        };
        self.leave_prompt();
        self.browser = Some(Browser {
            dir: PathBuf::new(),
            entries: vec![],
            at: 0,
            back,
            answer,
        });
        self.enter_directory(dir);
        if self.browser.as_ref().is_some_and(|b| b.entries.is_empty()) {
            self.browser = None
        }
    }
    fn enter_directory(&mut self, dir: PathBuf) {
        let Some(browser) = &mut self.browser else {
            return;
        };
        let dir = browser.dir.join(dir);
        let read = files::allowed(&dir, &self.o, true).and_then(|()| {
            let dir = fs::canonicalize(&dir)?;
            let entries = fs::read_dir(&dir)?;
            Ok((dir, entries))
        });
        let (dir, list) = match read {
            Ok(found) => found,
            Err(e) => {
                let mut text = b"Cannot open directory: ".to_vec();
                text.extend(files::read_failure(&e));
                self.alarm(text);
                return;
            }
        };
        let from = std::mem::replace(&mut browser.dir, dir.clone());
        let mut entries: Vec<(bool, Entry)> = list
            .flatten()
            .map(|e| {
                let path = e.path();
                let meta = fs::metadata(&path).ok();
                let folder = meta.as_ref().is_some_and(fs::Metadata::is_dir);
                let link = path.is_symlink();
                let note = match &meta {
                    Some(_) if folder && link => "(dir)".to_string(),
                    Some(_) if folder => "(dir)".into(),
                    Some(_) if link => "--".into(),
                    Some(m) => size(m.len()),
                    None => "--".into(),
                };
                let name = e.file_name().into_vec();
                (!folder, Entry { name, path, note })
            })
            .collect();
        entries.sort_by(|a, b| (a.0, &a.1.name).cmp(&(b.0, &b.1.name)));
        browser.entries = entries.into_iter().map(|e| e.1).collect();
        if let Some(parent) = dir.parent() {
            browser.entries.insert(
                0,
                Entry {
                    name: b"..".to_vec(),
                    path: parent.to_owned(),
                    note: "(parent dir)".into(),
                },
            )
        }
        // Coming up from a directory, choose it.
        browser.at = browser
            .entries
            .iter()
            .position(|e| e.path == from)
            .unwrap_or(0);
        self.status = None;
    }
    fn find_name(&mut self, text: &[u8]) {
        if !text.is_empty() {
            self.query = text.to_vec()
        }
        self.next_name(self.backward)
    }
    fn next_name(&mut self, backward: bool) {
        if self.query.is_empty() {
            self.alarm("No current search pattern");
            return;
        }
        let Some(b) = &mut self.browser else { return };
        let holds = |e: &Entry| {
            e.name
                .windows(self.query.len().max(1))
                .any(|w| w.eq_ignore_ascii_case(&self.query))
        };
        let n = b.entries.len();
        match (1..=n)
            .map(|i| (b.at + if backward { n - i } else { i }) % n)
            .find(|&i| holds(&b.entries[i]))
        {
            Some(i) if i == b.at => self.say("This is the only occurrence"),
            Some(i) => b.at = i,
            None => self.not_found(),
        }
    }
    /// The width of a browser column, and how many go side by side.
    pub fn browser_columns(b: &Browser, cols: usize) -> (usize, usize) {
        let widest = b
            .entries
            .iter()
            .map(|e| view::width(&e.name) + 10)
            .max()
            .unwrap_or(0)
            .clamp(15, cols.max(15));
        (widest, ((cols + 2) / (widest + 2)).max(1))
    }
    fn browser_key(&mut self, key: Key, meta: bool, modern: bool) -> Outcome {
        let height = view_geometry(self, self.size).height;
        let Some(b) = &mut self.browser else {
            return Outcome::Key;
        };
        let across = Self::browser_columns(b, self.size.1).1;
        let page = across * height;
        let last = b.entries.len() - 1;
        let column = b.at % across;
        let cmd = match (&key, meta) {
            (Key::Byte(b's' | b'S'), false) => Some(Cmd::Enter),
            (Key::Byte(b'g' | b'G'), false) => Some(Cmd::GoTo),
            (Key::Byte(b'?'), false) => Some(Cmd::Help),
            // The key that opened it.
            (Key::Byte(20), false) => Some(Cmd::Exit),
            _ => page_command(&key, meta, modern),
        };
        let to = match cmd {
            Some(Cmd::Left) => b.at.saturating_sub(1),
            Some(Cmd::Right) => b.at + 1,
            Some(Cmd::Up) => b.at.checked_sub(across).unwrap_or(b.at),
            Some(Cmd::Down) if b.at + across <= last => b.at + across,
            Some(Cmd::Down) => b.at,
            Some(Cmd::PageUp) => b.at.checked_sub(page).unwrap_or(column),
            Some(Cmd::PageDown) if b.at + page <= last => b.at + page,
            Some(Cmd::PageDown) => last,
            Some(Cmd::FirstLine) => 0,
            Some(Cmd::LastLine) => last,
            Some(Cmd::WordLeft) => b.at - column,
            Some(Cmd::WordRight) => b.at - column + across - 1,
            Some(Cmd::BlockUp) => b.at / page * page + column,
            Some(Cmd::BlockDown) => {
                let end = (b.at / page + 1) * page - across + column;
                if end <= last {
                    end
                } else {
                    last - (last + across - column) % across
                }
            }
            Some(Cmd::Enter) => {
                let path = b.entries[b.at].path.clone();
                if path.is_dir() {
                    self.enter_directory(path);
                    return Outcome::Key;
                }
                let back = b.back.clone();
                self.browser = None;
                let name = env::current_dir()
                    .ok()
                    .and_then(|d| path.strip_prefix(d).ok().map(Path::to_owned))
                    .unwrap_or(path);
                let name = name.into_os_string().into_vec();
                if back == Ask::Insert {
                    self.insert_file(&name);
                } else {
                    self.start_prompt(back, name)
                }
                return Outcome::Key;
            }
            Some(Cmd::Exit) => {
                let (back, answer) = (b.back.clone(), std::mem::take(&mut b.answer));
                self.browser = None;
                self.start_prompt(back, answer);
                return Outcome::Key;
            }
            Some(Cmd::GoTo) => {
                self.start_prompt(Ask::GoToDirectory, vec![]);
                return Outcome::Key;
            }
            Some(cmd @ (Cmd::Where | Cmd::WhereWas)) => {
                self.backward = cmd == Cmd::WhereWas;
                self.start_prompt(Ask::FindName, vec![]);
                return Outcome::Key;
            }
            Some(cmd @ (Cmd::Next | Cmd::Previous)) => {
                self.next_name(cmd == Cmd::Previous);
                return Outcome::Key;
            }
            Some(Cmd::Cycle) => {
                let chosen = b.entries[b.at].path.clone();
                self.redraw = true;
                self.enter_directory(PathBuf::from("."));
                if let Some(b) = &mut self.browser {
                    b.at = b.entries.iter().position(|e| e.path == chosen).unwrap_or(0)
                }
                return Outcome::Key;
            }
            Some(Cmd::Toggle(menus::Toggle::NoHelp)) => {
                self.o.hide ^= true;
                return Outcome::Key;
            }
            Some(Cmd::Help) => {
                self.open_help(self.menu(), None);
                return Outcome::Key;
            }
            _ => {
                self.unbound(&key, meta);
                return Outcome::Key;
            }
        };
        b.at = to.min(last);
        Outcome::Key
    }

    /// Take a key. While a macro is recorded, it is kept too.
    pub fn key(&mut self, k: Key) -> Outcome {
        if self.recording {
            self.macros.push(k.clone())
        }
        self.chord = if self.meta { self.chord + 1 } else { 1 };
        // A match that was found stays marked while a question is asked.
        let spot = self.spot.take();
        let outcome = self.act(k);
        if self.ask.is_some() && self.spot.is_none() {
            self.spot = spot
        }
        outcome
    }
    fn act(&mut self, k: Key) -> Outcome {
        if self.verbatim.is_some() {
            self.take_verbatim(k);
            return Outcome::Key;
        }
        if let Key::Unknown(seq) = &k {
            self.meta = false;
            if self.menu() == menus::Menu::Linter {
                return Outcome::Key;
            }
            self.fade();
            // A key of a keypad, after ESC O, has no meaning, nor has a report of the focus.
            // What else is after ESC [ may be the mouse.
            let Some(seq) = seq
                .strip_prefix(b"\x1b[")
                .filter(|s| !matches!(s, [b'I' | b'O']))
            else {
                return Outcome::Key;
            };
            if self.o.mouse && !self.o.raw_keys {
                if let Some((row, col, what)) = mouse(seq) {
                    match what {
                        Mouse::Click => return self.click(row, col),
                        Mouse::Wheel(cmd) if self.ask.is_none() && self.browser.is_none() => {
                            let help = view_geometry(self, self.size).help;
                            if !help || row + 2 < self.size.0 {
                                self.scroll(cmd);
                                self.scroll(cmd)
                            }
                        }
                        _ => (),
                    }
                    return Outcome::Key;
                }
            }
            if self.ask.is_none() {
                self.alarm("Unknown sequence")
            }
            return Outcome::Key;
        }
        if k != Key::Escape && !(self.o.keys.is_empty()) {
            if let Some(code) = Code::of(&k, self.meta, self.o.keys.shifted) {
                let bound = self.o.keys.find(self.menu().bit(), code).cloned();
                let capital = matches!(code, Code::ShiftMeta(_));
                match bound {
                    Some(Bound::Function(name)) => {
                        self.meta = false;
                        return self.function(name.as_bytes());
                    }
                    Some(Bound::Text(text)) => {
                        self.meta = false;
                        self.fade();
                        return self.type_bound(&text);
                    }
                    Some(Bound::Nothing) => {
                        self.meta = false;
                        self.no_command(code);
                        return Outcome::Key;
                    }
                    None if capital => {
                        self.meta = false;
                        self.no_command(code);
                        return Outcome::Key;
                    }
                    None => (),
                }
            }
        }
        self.default_key(k, self.o.modern)
    }
    /// A key without a function in the menu.
    fn no_command(&mut self, code: Code) {
        if self.ask.is_some() {
            self.bell = true
        } else {
            self.fade();
            self.last = None;
            self.briefly(code.unbound())
        }
    }
    /// Do what a function of a nanorc file does in this menu: what its default key does there.
    fn function(&mut self, name: &[u8]) -> Outcome {
        let menu = self.menu().bit();
        let main = menu == keymap::MAIN;
        match name {
            b"refresh" => self.redraw = true,
            b"nohelp" if !main && menu != keymap::HELP => self.o.hide ^= true,
            b"center" => self.buf().aim = Aim::Center,
            b"suspend" if main && !self.o.restricted => return Outcome::Suspend,
            b"suspend" if main => return self.run(Cmd::Suspend),
            b"linter" if main => return self.run(Cmd::Linter),
            b"formatter" if main => return self.run(Cmd::Formatter),
            b"discardbuffer" if menu == keymap::WRITE => {
                self.leave_prompt();
                return self.close();
            }
            _ => {
                let Some(function) = keymap::function(name, menu) else {
                    self.bell |= self.ask.is_some();
                    return Outcome::Key;
                };
                for key in function.typed() {
                    let next = self.default_key(key, false);
                    if next != Outcome::Key {
                        return next;
                    }
                }
            }
        }
        Outcome::Key
    }
    /// Type the text of a bound key, and do the functions that it names.
    fn type_bound(&mut self, text: &[u8]) -> Outcome {
        // A text can name its own key.
        if self.depth == 20 {
            return Outcome::Key;
        }
        self.depth += 1;
        let next = self.type_parts(text);
        self.depth -= 1;
        next
    }
    fn type_parts(&mut self, mut text: &[u8]) -> Outcome {
        while !text.is_empty() {
            let next;
            if let Some(rest) = text.strip_prefix(b"{{}") {
                text = rest;
                next = self.act(Key::Byte(b'{'))
            } else if let Some(rest) = text.strip_prefix(b"{") {
                let Some(end) = rest.iter().position(|&c| c == b'}') else {
                    self.briefly("Missing }");
                    break;
                };
                let name = &rest[..end];
                text = &rest[end + 1..];
                if !keymap::known(name) {
                    self.briefly([b"Unknown function: ", name].concat());
                    break;
                }
                next = self.function(name)
            } else {
                let end = text.iter().position(|&c| c == b'{').unwrap_or(text.len());
                let mut keys = Decoder::whole();
                keys.push(&text[..end]);
                text = &text[end..];
                let mut last = Outcome::Key;
                while let Some(key) = keys.take_distinct_lf(true) {
                    last = self.act(key);
                    if last != Outcome::Key {
                        break;
                    }
                }
                next = last
            }
            if next != Outcome::Key {
                return next;
            }
        }
        Outcome::Key
    }
    fn default_key(&mut self, k: Key, modern: bool) -> Outcome {
        if self.ask.is_some() {
            return self.prompt_key(k);
        }
        let meta = std::mem::take(&mut self.meta);
        if k == Key::Escape {
            self.meta = !meta;
            return Outcome::Key;
        }
        if self.menu() == menus::Menu::Linter {
            if !meta {
                self.lint_key(k)
            }
            return Outcome::Key;
        }
        self.fade();
        if self.viewer.is_some() {
            return match page_command(&k, meta, modern) {
                Some(cmd) if cmd.pages() => self.run(cmd),
                _ => {
                    self.unbound(&k, meta);
                    Outcome::Key
                }
            };
        }
        if self.browser.is_some() {
            return self.browser_key(k, meta, modern);
        }
        // Control+H, where the terminal tells it from Backspace.
        let k = match k {
            Key::Modified(base, 4) if *base == Key::Byte(b'h') && !modern => Key::Backspace,
            k => k,
        };
        match k {
            Key::Byte(c @ 32..=255) if !meta => {
                self.type_byte(c);
                return Outcome::Key;
            }
            Key::Paste(text) => {
                if self.refused(true) {
                    return Outcome::Key;
                }
                self.last = None;
                let mut text = text;
                text.iter_mut().filter(|c| **c == 13).for_each(|c| *c = 10);
                self.bufs[self.at].unshift();
                self.bufs[self.at].insert(&text);
                self.status = None;
                self.goal = None;
                return Outcome::Key;
            }
            _ => (),
        }
        match menus::command(&k, meta, modern) {
            Some(cmd) => {
                let shifted = matches!(&k, Key::Modified(base, bits)
                    if bits & 1 != 0 && **base != Key::Byte(9) && **base != Key::Delete);
                let b = self.buf();
                if shifted && (cmd.travels() || cmd.may_travel()) {
                    if b.mark.is_none() {
                        (b.mark, b.soft) = (Some(b.pos), true)
                    }
                } else if cmd.travels() {
                    b.unshift()
                } else if cmd.may_travel() {
                    return self.travel(|e| e.run(cmd));
                }
                self.run(cmd)
            }
            None => {
                self.last = None;
                self.unbound(&k, meta);
                Outcome::Key
            }
        }
    }
    fn unbound(&mut self, key: &Key, meta: bool) {
        let text = match (key, Code::of(key, meta, false)) {
            (_, Some(code)) => code.unbound(),
            (Key::Byte(c @ 32..=126), _) => format!("Unbound key: {}", *c as char),
            _ => "Unbound key".into(),
        };
        self.briefly(text)
    }
    /// A key ends the marking of a match, and counts against the message.
    fn fade(&mut self) {
        self.spot = None;
        self.fresh = false;
        if let Some(s) = &mut self.status {
            s.keys = s.keys.saturating_sub(1);
            if s.keys == 0 || self.o.constant {
                self.status = None
            }
        }
    }
    /// Whether an edit is refused in the help text and in view mode.
    fn refused(&mut self, edits: bool) -> bool {
        if edits && self.viewer.is_some() {
            return true;
        }
        if edits && self.o.view {
            self.alarm("Key is invalid in view mode");
            return true;
        }
        false
    }
    fn type_byte(&mut self, c: u8) {
        if self.refused(true) {
            return;
        }
        // Hold the bytes of a character until it is whole, or cannot be.
        self.pieces.push(c);
        if let Err(e) = std::str::from_utf8(&self.pieces) {
            if e.error_len().is_none() {
                return;
            }
        }
        let text = std::mem::take(&mut self.pieces);
        let goes_on = !std::mem::take(&mut self.anew);
        let b = &mut self.bufs[self.at];
        b.unshift();
        b.change(b.pos..b.pos, &text, Kind::Addition, goes_on);
        self.goal = None;
        self.last = None;
        self.completion = None;
        if self.o.hard_wrap {
            self.wrap_line()
        }
    }
    /// Break the cursor's line when it is over the width.
    fn wrap_line(&mut self) {
        let width = self.o.fill_width(self.size.1).max(1);
        let b = &mut self.bufs[self.at];
        let (start, end, pos) = (b.start(), b.end(), b.pos);
        let line = &b.data[start..end];
        let from = line
            .iter()
            .take_while(|c| matches!(c, b' ' | b'\t'))
            .count();
        let Some(at) = para::break_at(line, width, from, self.o.tab) else {
            return;
        };
        let at = start + at;
        let blank = |c: &u8| matches!(c, b' ' | b'\t');
        let next = b.data.get(end + 1..).unwrap_or_default();
        let next = next.split(|&c| c == 10).next().unwrap_or_default();
        // A new line starts like the one after it, or like this one.
        let model = if next.trim_ascii().is_empty() {
            line
        } else {
            next
        };
        let blanks = model.iter().take_while(|c| blank(c)).count();
        let lead = if self.o.indent {
            model[..blanks].to_vec()
        } else {
            vec![]
        };
        let mut keep = at;
        if self.o.trim {
            // The blank that was just typed stays.
            let least = if pos < at { pos } else { start };
            while keep > least && blank(&b.data[keep - 1]) {
                keep -= 1
            }
        }
        let mut text = [&lead[..], &b.data[at..end]].concat();
        let mut stop = end;
        // What an earlier break moved to the next line follows this text.
        let mut joined = false;
        if self.spill {
            let rest = next.strip_prefix(&lead[..]).unwrap_or(next);
            let gap = !text.last().is_some_and(blank);
            let both = [&text[..], if gap { b" " } else { b"" }, rest].concat();
            if view::width(&both) <= width {
                joined = true;
                stop = end + 1 + next.len();
                text = both
            }
        }
        text.insert(0, 10);
        b.change(keep..stop, &text, Kind::Break, false);
        if pos >= at {
            b.rest_at(keep + 1 + lead.len() + pos - at);
            self.spill &= !joined
        } else {
            b.rest_at(pos.min(keep));
            self.spill = true
        }
    }
    /// Whether the digits of a character are being typed.
    pub fn reads_code(&self) -> bool {
        self.verbatim.as_ref().is_some_and(|held| !held.is_empty())
    }
    fn take_verbatim(&mut self, k: Key) {
        let mut held = self.verbatim.take().unwrap_or_default();
        self.status = None;
        let byte = match k {
            Key::Byte(c) => c,
            Key::Escape => 27,
            Key::Enter => 13,
            Key::Backspace => 127,
            _ => return,
        };
        let digits = !held.is_empty();
        let text = if byte.is_ascii_hexdigit() {
            held.push(byte.to_ascii_uppercase());
            if held.len() < 6 {
                let gap = " ".repeat(6 - held.len());
                let shown = [b"Unicode Input: ", gap.as_bytes(), &held[..]].concat();
                self.say(shown);
                self.verbatim = Some(held);
                return;
            }
            code(&held)
        } else if digits {
            if !matches!(byte, b' ' | 13) {
                self.alarm("Invalid code");
                return;
            }
            code(&held)
        } else {
            Some(vec![byte])
        };
        match text {
            Some(text) => {
                let b = &mut self.bufs[self.at];
                b.unshift();
                let goes_on = !std::mem::take(&mut self.anew);
                b.change(b.pos..b.pos, &text, Kind::Addition, goes_on)
            }
            None => self.alarm("Invalid code"),
        }
    }
    fn click(&mut self, row: usize, col: usize) -> Outcome {
        let geo = view_geometry(self, self.size);
        let (rows, cols) = self.size;
        if geo.help && row + 2 >= rows {
            // The help lines act like the keys they name.
            let mut last = Outcome::Key;
            for k in menus::keys_at(self.menu(), &self.o, cols, row + 2 - rows, col) {
                last = self.act(k)
            }
            return last;
        }
        let text = geo.first..geo.first + geo.height;
        let page = self.browser.is_some() || self.viewer.is_some() || self.ask.is_some();
        if page || !text.contains(&row) || col < geo.margin {
            return Outcome::Key;
        }
        let b = &self.bufs[self.at];
        let lay = view::Lay::new(&b.data, &self.o, geo.width);
        let (spot, left) = lay.step(b.top, (row - geo.first) as isize);
        let pos = if left > 0 {
            b.data.len()
        } else {
            let from = draw::first_column(&lay, &self.o, geo.width, b.pos, spot.0);
            lay.place(spot, from + col - geo.margin)
        };
        let again = self.clicked == Some(pos) && b.pos == pos;
        self.last = None;
        self.goal = None;
        if again {
            self.clicked = None;
            return self.run(Cmd::Mark);
        }
        self.clicked = Some(pos);
        self.bufs[self.at].pos = pos;
        Outcome::Key
    }

    /// Change whole lines: `edit` gives the bytes to take off a line at a
    /// column, and those to put there.
    fn edit_lines(
        &mut self,
        kind: Kind,
        edit: impl Fn(&[u8]) -> Vec<(usize, usize, Vec<u8>)>,
    ) -> bool {
        let b = &mut self.bufs[self.at];
        let region = b.region().unwrap_or(b.pos..b.pos);
        let start = b.data[..region.start]
            .iter()
            .rposition(|&c| c == 10)
            .map_or(0, |i| i + 1);
        // A region that ends at a line's start does not have that line.
        let last = if region.end > region.start && b.data[region.end - 1] == 10 {
            region.end - 1
        } else {
            region.end
        };
        let end = b.data[last..]
            .iter()
            .position(|&c| c == 10)
            .map_or(b.data.len(), |i| last + i);
        let (pos, mark) = (b.pos, b.mark);
        let (mut to, mut to_mark) = (pos, mark);
        let mut out = vec![];
        let mut at = start;
        let mut changed = false;
        for line in b.data[start..end].split(|&c| c == 10) {
            if at > start {
                out.push(10)
            }
            let mut from = 0;
            for (col, gone, new) in edit(line) {
                changed |= gone > 0 || !new.is_empty();
                out.extend(&line[from..col]);
                out.extend(&new);
                from = col + gone;
                let place = at + col;
                let shift = |old: usize, now: &mut usize| {
                    if old >= place + gone && (old > place || gone > 0) {
                        *now = *now + new.len() - gone
                    } else if old > place {
                        *now -= old - place
                    }
                };
                shift(pos, &mut to);
                if let (Some(old), Some(now)) = (mark, &mut to_mark) {
                    shift(old, now)
                }
            }
            out.extend(&line[from..]);
            at += line.len() + 1;
        }
        if changed {
            b.change(start..end, &out, kind, false);
            b.rest_at(to);
            b.mark = to_mark;
        }
        changed
    }
    fn comment(&mut self) {
        let b = &self.bufs[self.at];
        let mark = b
            .syntax
            .and_then(|i| self.o.syntaxes[i].comment.clone())
            .unwrap_or_else(|| b"#".to_vec());
        if mark.is_empty() {
            self.alarm("Commenting is not supported for this file type");
            return;
        }
        let (before, after) = match mark.iter().position(|&c| c == b'|') {
            Some(i) => (mark[..i].to_vec(), mark[i + 1..].to_vec()),
            None => (mark, vec![]),
        };
        let empty = |l: &[u8]| l.trim_ascii().is_empty();
        let has = |l: &[u8]| {
            l.starts_with(&before) && l.ends_with(&after) && l.len() >= before.len() + after.len()
        };
        let lay: Vec<Vec<u8>> = {
            let r = b.region().unwrap_or(b.pos..b.pos);
            let start = b.data[..r.start]
                .iter()
                .rposition(|&c| c == 10)
                .map_or(0, |i| i + 1);
            let last = if !r.is_empty() && b.data[r.end - 1] == 10 {
                r.end - 1
            } else {
                r.end
            };
            let end = b.data[last..]
                .iter()
                .position(|&c| c == 10)
                .map_or(b.data.len(), |i| last + i);
            b.data[start..end]
                .split(|&c| c == 10)
                .map(<[u8]>::to_vec)
                .collect()
        };
        let marked = b.region().is_some_and(|r| !r.is_empty());
        if b.pos == b.data.len() && b.start() == b.pos && b.pos > 0 && !marked {
            self.alarm("Cannot comment past end of file");
            return;
        }
        let blank = lay.iter().all(|l| empty(l));
        let on = lay.iter().filter(|l| !empty(l)).all(|l| has(l)) && !blank;
        let (a, z) = (before.clone(), after.clone());
        self.edit_lines(if on { Kind::Uncomment } else { Kind::Comment }, move |l| {
            if on && has(l) && !empty(l) {
                vec![(0, a.len(), vec![]), (l.len() - z.len(), z.len(), vec![])]
            } else if !on && (blank || !empty(l)) {
                vec![(0, 0, a.clone()), (l.len(), 0, z.clone())]
            } else {
                vec![]
            }
        });
    }
    fn complete(&mut self) {
        let o = self.o.clone();
        let b = &mut self.bufs[self.at];
        let mut state = match self.completion.take() {
            Some(c) => c,
            None => {
                let start = b.data[..b.pos].unit_indices().fold(0, |start, (i, u)| {
                    let own = o.word_chars.contains(&b.data[i]);
                    if buffer::in_word(&u) || own {
                        start
                    } else {
                        i + u.width()
                    }
                });
                Completion {
                    start,
                    stem: b.data[start..b.pos].to_vec(),
                    from: 0,
                    seen: vec![],
                }
            }
        };
        if state.stem.is_empty() {
            self.alarm("No word fragment");
            return;
        }
        let part = |at: usize| {
            b.data[at..]
                .units()
                .next()
                .is_some_and(|u| buffer::in_word(&u))
                || b.data.get(at).is_some_and(|c| o.word_chars.contains(c))
        };
        let mut at = state.from;
        let mut found = None;
        while at < b.data.len() {
            if !part(at) {
                at = step(&b.data, at);
                continue;
            }
            let start = at;
            while at < b.data.len() && part(at) {
                at = step(&b.data, at)
            }
            let word = &b.data[start..at];
            if start != state.start
                && word.len() > state.stem.len()
                && word.starts_with(&state.stem)
                && !state.seen.iter().any(|w| w == word)
            {
                found = Some(word.to_vec());
                break;
            }
        }
        let gone = state.start..b.pos;
        match found {
            Some(word) => {
                // The text before the cursor grows, and so does what is read.
                let grown = word.len() as isize - gone.len() as isize;
                state.from = if at > state.start {
                    at.saturating_add_signed(grown)
                } else {
                    at
                };
                state.seen.push(word.clone());
                b.unshift();
                if !state.seen[1..].is_empty() {
                    b.undo(false);
                }
                let gone = state.start + state.stem.len();
                b.change(gone..gone, &word[state.stem.len()..], Kind::Addition, false);
                self.completion = Some(state);
            }
            None => {
                if state.seen.is_empty() {
                    self.alarm("No matches");
                    return;
                }
                b.undo(false);
                self.say("No further matches");
            }
        }
    }
    fn bracket(&mut self) {
        let pairs = self.o.pairs.clone().unwrap_or_else(|| b"(<[{)>]}".to_vec());
        let half = pairs.len() / 2;
        let b = &mut self.bufs[self.at];
        let Some(i) = b
            .data
            .get(b.pos)
            .and_then(|c| pairs.iter().position(|p| p == c))
        else {
            self.alarm("Not a bracket");
            return;
        };
        let (own, other) = (pairs[i], pairs[(i + half) % (half * 2)]);
        let mut depth = 0;
        let mut test = |c: u8| {
            if c == own {
                depth += 1
            } else if c == other {
                depth -= 1
            }
            depth == 0
        };
        let found = if i < half {
            b.data[b.pos..]
                .iter()
                .position(|&c| test(c))
                .map(|n| b.pos + n)
        } else {
            b.data[..=b.pos].iter().rposition(|&c| test(c))
        };
        match found {
            Some(at) => {
                b.pos = at;
                b.aim = Aim::Reveal
            }
            None => self.alarm("No matching bracket"),
        }
    }
    fn anchors(&mut self, cmd: Cmd) {
        let b = &mut self.bufs[self.at];
        let start = b.start();
        if cmd == Cmd::Anchor {
            let there = b.anchors.binary_search(&start);
            match there {
                Ok(i) => {
                    b.anchors.remove(i);
                }
                Err(i) => b.anchors.insert(i, start),
            }
            self.say(if there.is_ok() {
                "Removed anchor"
            } else {
                "Placed anchor"
            });
            return;
        }
        if b.anchors.is_empty() {
            self.alarm("There are no anchors");
            return;
        }
        let to = if cmd == Cmd::NextAnchor {
            b.anchors.iter().find(|&&a| a > start).or(b.anchors.first())
        } else {
            b.anchors
                .iter()
                .rev()
                .find(|&&a| a < start)
                .or(b.anchors.last())
        };
        let to = *to.unwrap_or(&start);
        if to == start {
            self.say("This is the only anchor");
            return;
        }
        b.pos = to;
        b.aim = Aim::Reveal;
        self.quiet("Jumped to anchor")
    }
    fn justify(&mut self, all: bool) {
        if all && self.buf().data.is_empty() {
            return;
        }
        let width = self.o.fill_width(self.size.1).max(1);
        let o = self.o.clone();
        let b = &mut self.bufs[self.at];
        let mut shape = para::Shape::new(&b.data, &o);
        let row = shape.line_of(b.pos);
        let mut out = vec![];
        let region = b.region();
        if region.as_ref().is_some_and(Range::is_empty) {
            self.alarm("Selection is empty");
            return;
        }
        if let Some(r) = region {
            let (range, text, to) = shape.region(&b.data, r, width);
            // The justified text is marked as the text was. A mark that comes first stays before
            // the line break that the text can now start with.
            let start = range.start;
            let from = start + usize::from(text.first() == Some(&10));
            let ahead = b.mark > Some(b.pos);
            b.mark = None;
            b.change(range, &text, Kind::Justification, false);
            b.mark = Some(if ahead { to } else { start });
            b.rest_at(if ahead { from } else { to });
            self.say("Justified selection");
            return;
        }
        let (first, end, note) = if all {
            shape.justify_all(width, &mut out);
            (0, shape.count(), "Justified file")
        } else {
            b.aim = Aim::Reveal;
            let Some(p) = shape.at(shape.line_of(b.pos)) else {
                b.pos = b.data.len();
                return;
            };
            shape.justify(p.clone(), width, &mut out);
            (p.start, p.end, "Justified paragraph")
        };
        let start = shape.start(first);
        let stop = if end < shape.count() {
            shape.start(end)
        } else {
            out.pop();
            b.data.len()
        };
        b.mark = None;
        b.change(start..stop, &out, Kind::Justification, false);
        if all {
            // The cursor stays on its row, at the start.
            let starts = (0..b.data.len())
                .filter(|&i| b.data[i] == 10)
                .map(|i| i + 1);
            let to = starts.take(row).last().unwrap_or(0);
            b.rest_at(to);
            b.aim = Aim::Center
        }
        self.note(note, all, false)
    }
    fn count(&mut self) {
        let b = self.shown();
        let region = b.region();
        let text = &b.data[region.clone().unwrap_or(0..b.data.len())];
        let mut words = 0;
        let mut inside = false;
        for u in text.units() {
            let punctuation = |c: char| !c.is_whitespace() && !c.is_control();
            let word =
                buffer::in_word(&u) || self.o.word_bounds && u.scalar().is_some_and(punctuation);
            words += usize::from(word && !inside);
            inside = word;
        }
        let note = format!(
            "{}{},  {},  {}",
            if region.is_some() {
                "In Selection:  "
            } else {
                ""
            },
            plural(buffer::lines(text), "line"),
            plural(words, "word"),
            plural(text.units().count(), "character"),
        );
        self.say(note)
    }
    fn toggle(&mut self, what: Toggle) {
        let o = &mut self.o;
        let (flag, name, inverse) = match what {
            Toggle::Zero => {
                o.zero ^= true;
                self.status = None;
                return;
            }
            Toggle::NoHelp => (&mut o.hide, "Help mode", true),
            Toggle::Constant => {
                o.constant ^= true;
                o.zero = false;
                self.status = None;
                return;
            }
            Toggle::SoftWrap => (&mut o.wrap, "Soft wrapping of overlong lines", false),
            Toggle::Numbers => (&mut o.numbers, "Line numbering", false),
            Toggle::Whitespace => (&mut o.show_blanks, "Whitespace display", false),
            Toggle::Color => (&mut o.plain, "Color syntax highlighting", true),
            Toggle::SmartHome => (&mut o.smart, "Smart home key", false),
            Toggle::AutoIndent => (&mut o.indent, "Auto indent", false),
            Toggle::CutToEnd => (&mut o.cut, "Cut to end", false),
            Toggle::HardWrap => (&mut o.hard_wrap, "Hard wrapping of overlong lines", false),
            Toggle::TabsToSpaces => (&mut o.spaces, "Conversion of typed tabs to spaces", false),
            Toggle::Mouse => (&mut o.mouse, "Mouse support", false),
        };
        *flag ^= true;
        let on = *flag != inverse;
        let text = format!("{name} {}", if on { "enabled" } else { "disabled" });
        let seen = matches!(what, Toggle::NoHelp | Toggle::Numbers | Toggle::Whitespace);
        self.note(text, !seen, false)
    }
    fn vertical(&mut self, rows: isize) {
        let geo = view_geometry(self, self.size);
        let o = self.o.clone();
        let goal = self.goal;
        let b = self.buf();
        let lay = view::Lay::new(&b.data, &o, geo.width);
        let from = lay.spot(b.pos);
        let goal = goal.unwrap_or_else(|| {
            lay.col(from.0, b.pos)
                - if o.wrap {
                    lay.chunks(from.0)[from.1]
                } else {
                    0
                }
        });
        let (to, _) = lay.step(from, rows);
        if to != from {
            b.pos = lay.place(to, goal)
        }
        self.goal = Some(goal);
    }
    fn page(&mut self, down: bool) {
        let geo = view_geometry(self, self.size);
        let o = self.o.clone();
        let goal = self.goal;
        let b = self.buf();
        let lay = view::Lay::new(&b.data, &o, geo.width);
        let from = lay.spot(b.pos);
        let goal = goal.unwrap_or_else(|| {
            lay.col(from.0, b.pos)
                - if o.wrap {
                    lay.chunks(from.0)[from.1]
                } else {
                    0
                }
        });
        let by = geo.height.saturating_sub(2).max(1) as isize;
        let by = if down { by } else { -by };
        let start = if o.jumpy { b.top } else { from };
        let (to, short) = lay.step(start, by);
        let goal = if short > 0 && !down { 0 } else { goal };
        if short > 0 && down {
            // Past the end: go there, and scroll no more than it takes.
            b.pos = b.data.len();
            self.goal = None;
            return;
        }
        if short > 0 {
            b.pos = lay.place(to, goal);
            if !down {
                b.top = (0, 0)
            }
        } else {
            if o.jumpy {
                b.top = to
            } else {
                b.top = lay.step(b.top, by).0
            }
            b.pos = lay.place(to, goal);
        }
        self.goal = Some(goal);
    }
    fn blocks(&mut self, down: bool) {
        let b = self.buf();
        let starts: Vec<usize> = std::iter::once(0)
            .chain(
                (0..b.data.len())
                    .filter(|&i| b.data[i] == 10)
                    .map(|i| i + 1),
            )
            .collect();
        let empty = |i: usize| {
            let end = starts.get(i + 1).map_or(b.data.len(), |s| s - 1);
            b.data[starts[i]..end].trim_ascii().is_empty()
        };
        let mut line = starts.partition_point(|&s| s <= b.pos) - 1;
        if down {
            let mut was = empty(line);
            while line + 1 < starts.len() && (!was || empty(line)) {
                line += 1;
                was |= empty(line);
            }
        } else {
            let mut was = false;
            while line > 0 && !(was && empty(line)) {
                line -= 1;
                was |= !empty(line);
            }
            if empty(line) && line + 1 < starts.len() && was {
                line += 1
            }
        }
        b.pos = starts[line];
        b.aim = Aim::Reveal;
    }
    fn cut(&mut self, copy: bool, again: bool) {
        let whole = !self.o.cut;
        let b = self.buf();
        let marked = b.region();
        let range = b.cut_range(whole);
        if range.is_empty() {
            let b = self.buf();
            b.mark = None;
            if copy && !again {
                self.paste.clear()
            }
            self.quiet(if copy {
                "Copied nothing"
            } else {
                "Nothing was cut"
            });
            return;
        }
        let text = b.data[range.clone()].to_vec();
        if !again || marked.is_some() {
            self.paste.clear()
        }
        self.paste.extend(text);
        if marked.is_some() {
            // What is cut next starts anew.
            self.last = None
        }
        let b = self.buf();
        b.mark = None;
        if !copy {
            // The cursor stays on its row of the window when the text above that goes.
            let newlines = |text: &[u8]| text.iter().filter(|&&c| c == 10).count();
            let (above, line) = (newlines(&b.data[..range.start]), newlines(&b.data[..b.pos]));
            if above < b.top.0 {
                b.top = ((above + b.top.0).saturating_sub(line), 0)
            }
            b.change(range, b"", Kind::Cut, again && marked.is_none());
        } else if marked.is_none() {
            // Copying again takes the next line too.
            b.pos = range.end
        }
    }
    fn erase(&mut self, range: Range<usize>, kind: Kind) {
        let goes_on =
            matches!(kind, Kind::Backspace | Kind::Delete) && !std::mem::take(&mut self.anew);
        let b = &mut self.bufs[self.at];
        // The newline that the text ends with stays.
        let last = b.ends && range.end == b.data.len() && b.data[range.clone()] == *b"\n";
        if range.is_empty() {
            return;
        }
        if kind != Kind::Delete {
            b.unshift()
        }
        if last && b.data[..range.start].last().is_some_and(|&c| c != 10) {
            // It still is a step to undo.
            let kind = if kind == Kind::Cut { kind } else { Kind::Join };
            b.change(range.start..range.start, b"", kind, false);
            return;
        }
        let join = b.data[range.clone()] == *b"\n";
        b.change(
            range,
            b"",
            if join && kind != Kind::Cut {
                Kind::Join
            } else {
                kind
            },
            goes_on && !join,
        )
    }
    /// Move the window by a row, and the cursor when it would be out of it.
    fn scroll(&mut self, cmd: Cmd) {
        let o = self.o.clone();
        let geo = view_geometry(self, self.size);
        let b = self.buf();
        let lay = view::Lay::new(&b.data, &o, geo.width);
        let by = if cmd == Cmd::ScrollUp { -1 } else { 1 };
        let (top, _) = lay.step(b.top, by);
        b.top = top;
        let cur = lay.spot(b.pos);
        let bottom = lay.step(top, geo.height as isize - 1).0;
        if cur < top {
            self.vertical(1)
        } else if cur > bottom {
            self.vertical(-1)
        }
    }
    pub fn run(&mut self, cmd: Cmd) -> Outcome {
        use Cmd::*;
        let goal = self.goal;
        // What neither moves the cursor nor changes the text keeps the column too.
        let rests = matches!(
            cmd,
            Mark | Location | Count | GoTo | Where | Replace | Toggle(_)
        ) || matches!(
            cmd,
            WriteOut | Save | Insert | Execute | Help | Cycle | Record
        );
        if !(rests || matches!(cmd, Up | Down | PageUp | PageDown | ScrollUp | ScrollDown)) {
            self.goal = None
        }
        if cmd != Complete {
            self.completion = None
        }
        if cmd != Cycle {
            self.cycle = 0
        }
        let last = self.last.replace(cmd);
        if matches!(cmd, Cut | Copy | Paste | ZapLine | Complete | CutTillEnd)
            || matches!(cmd, Backspace | Delete if self.o.zap && self.shown().mark.is_some())
        {
            self.status = None
        }
        if !matches!(cmd, Left | Right | Home | End | Backspace | Delete) {
            self.spill = false
        }
        if self.o.restricted && cmd.restricted() {
            self.ring("This function is disabled in restricted mode");
            return Outcome::Key;
        }
        if self.refused(cmd.edits()) {
            return Outcome::Key;
        }
        if self.viewer.is_some() {
            match cmd {
                _ if !cmd.pages() => return Outcome::Key,
                Exit | Help => {
                    self.viewer = None;
                    self.status = None;
                    self.show_remark();
                    if let Some(c) = self.covered.take() {
                        (self.case, self.regex, self.backward) = (c.case, c.regex, c.backward);
                        if let Some(a) = c.asked {
                            self.start_prompt(a.ask, a.prompt);
                            (self.caret, self.old, self.draft) = (a.caret, a.old, a.draft);
                            self.query = a.query;
                            self.show_word()
                        }
                    }
                    return Outcome::Key;
                }
                Cycle => {
                    self.redraw = true;
                    return Outcome::Key;
                }
                _ => (),
            }
        }
        let o = self.o.clone();
        let geo = view_geometry(self, self.size);
        match cmd {
            Help => self.open_help(self.menu(), None),
            Exit => {
                let b = &self.bufs[self.at];
                if !b.dirty() || o.view {
                    return self.close();
                }
                if o.save && !b.path.as_os_str().is_empty() {
                    return self.save_now(true);
                }
                self.start_prompt(Ask::Save, vec![]);
            }
            WriteOut => self.write_prompt(false),
            Save => return self.save_now(false),
            Insert => self.start_prompt(Ask::Insert, vec![]),
            Execute => self.start_prompt(Ask::Execute, vec![]),
            Where | WhereWas => {
                self.backward = cmd == WhereWas;
                self.start_prompt(Ask::Find { replace: false }, vec![])
            }
            Replace => {
                self.backward = false;
                self.start_prompt(Ask::Find { replace: true }, vec![])
            }
            Next | Previous => self.find(cmd == Previous),
            GoTo => self.start_prompt(Ask::GoTo, vec![]),
            Cut => self.cut(false, last == Some(Cut)),
            Copy => self.cut(true, last == Some(Copy)),
            Paste => {
                if self.paste.is_empty() {
                    self.alarm("Cutbuffer is empty")
                } else {
                    let text = self.paste.clone();
                    let b = &mut self.bufs[self.at];
                    b.unshift();
                    b.insert(&text);
                    if buffer::lines(&text) < geo.height {
                        b.aim = Aim::Flow
                    }
                }
            }
            CutTillEnd => {
                let b = &mut self.bufs[self.at];
                if b.pos + usize::from(b.ends) >= b.data.len() {
                    self.quiet("Nothing was cut");
                    return Outcome::Key;
                }
                self.paste = b.data[b.pos..].to_vec();
                b.change(b.pos..b.data.len(), b"", Kind::Cut, false)
            }
            ZapLine => {
                let b = &mut self.bufs[self.at];
                let range = b.cut_range(!o.cut);
                b.mark = None;
                if !range.is_empty() {
                    b.change(range, b"", Kind::Zap, last == Some(ZapLine))
                }
            }
            Justify => self.justify(false),
            JustifyAll => self.justify(true),
            Location => {
                let text = self.position();
                self.say(text);
                if let Some(s) = &mut self.status {
                    s.stays = true
                }
            }
            Count => self.count(),
            Undo | Redo => {
                let redo = cmd == Redo;
                match self.bufs[self.at].undo(redo) {
                    Some(kind) => {
                        self.anew = true;
                        self.buf().aim = Aim::Reveal;
                        self.quiet(format!(
                            "{} {}",
                            if redo { "Redid" } else { "Undid" },
                            kind.name()
                        ))
                    }
                    None => self.alarm(if redo {
                        "Nothing to redo"
                    } else {
                        "Nothing to undo"
                    }),
                }
            }
            Mark => {
                let b = self.buf();
                b.soft = false;
                let on = b.mark.is_none();
                b.mark = on.then_some(b.pos);
                self.quiet(if on { "Mark Set" } else { "Mark Unset" })
            }
            Bracket => self.bracket(),
            Left => {
                let b = self.buf();
                b.pos = b.prev()
            }
            Right => {
                let b = self.buf();
                b.pos = b.next()
            }
            WordLeft => {
                let b = self.buf();
                b.pos = b.previous_word(&o)
            }
            WordRight => {
                let b = self.buf();
                b.pos = b.next_word(&o)
            }
            Home | End => {
                let b = self.buf();
                let lay = view::Lay::new(&b.data, &o, geo.width);
                let (line, chunk) = lay.spot(b.pos);
                let range = lay.range(line);
                let chunks = lay.chunks(line);
                if cmd == End {
                    let edge = lay.place((line, chunk), usize::MAX / 2);
                    b.pos = if b.pos == edge { range.end } else { edge };
                    return Outcome::Key;
                }
                let text = lay.line(line);
                let first = text.iter().take_while(|c| matches!(c, b' ' | 9)).count();
                let first = if first == text.len() { 0 } else { first };
                let start = lay.at(line, chunks[chunk]);
                b.pos = if o.smart && chunk == 0 {
                    if b.pos == range.start + first {
                        range.start
                    } else {
                        range.start + first
                    }
                } else if b.pos == start {
                    range.start
                } else {
                    start
                }
            }
            Up => self.vertical(-1),
            Down => self.vertical(1),
            PageUp => self.page(false),
            PageDown => self.page(true),
            BlockUp => self.blocks(false),
            BlockDown => self.blocks(true),
            ScrollUp | ScrollDown => self.scroll(cmd),
            ParagraphStart | ParagraphEnd => {
                let b = self.buf();
                let shape = para::Shape::new(&b.data, &o);
                let line = shape.line_of(b.pos);
                let to = if cmd == ParagraphStart {
                    let mut line = line;
                    if line > 0 && shape.begins(line) {
                        line -= 1
                    }
                    while line > 0 && !shape.begins(line) {
                        line -= 1
                    }
                    shape.start(line)
                } else {
                    match shape.at(line) {
                        Some(p) if p.end < shape.count() => shape.start(p.end),
                        _ => b.data.len(),
                    }
                };
                b.pos = to;
                b.aim = Aim::Reveal
            }
            TopRow | BottomRow => {
                let b = self.buf();
                let lay = view::Lay::new(&b.data, &o, geo.width);
                let by = if cmd == TopRow { 0 } else { geo.height - 1 };
                let spot = lay.step(b.top, by as isize).0;
                let goal = goal.unwrap_or_else(|| lay.col(lay.line_of(b.pos), b.pos));
                b.pos = lay.place(spot, goal);
                self.goal = Some(goal)
            }
            FirstLine => {
                let b = self.buf();
                b.pos = 0
            }
            LastLine => {
                let b = self.buf();
                b.pos = b.data.len();
                b.pos = b.start().max(b.end());
            }
            PreviousFile | NextFile => {
                let n = self.bufs.len();
                if n == 1 {
                    self.alarm("No more open file buffers");
                    return Outcome::Key;
                }
                self.at = (self.at + if cmd == NextFile { 1 } else { n - 1 }) % n;
                self.switched();
                if self.bufs[self.at].greeting.is_some() {
                    // Its messages were for its first showing.
                    self.bufs[self.at].greeting = None
                }
            }
            Tab => self.tab(),
            Enter => {
                let b = &mut self.bufs[self.at];
                b.unshift();
                let mut text = vec![10];
                if o.indent {
                    let line = &b.data[b.start()..b.pos];
                    let blanks = line.iter().take_while(|c| matches!(c, b' ' | 9)).count();
                    text.extend(&line[..blanks]);
                    // A line of only its indentation gives all of it up.
                    let whole = !matches!(b.data.get(b.pos), Some(b' ' | 9));
                    if blanks == line.len() && blanks > 0 && whole {
                        b.change(b.pos - blanks..b.pos, &text, Kind::Break, false);
                        return Outcome::Key;
                    }
                }
                b.change(b.pos..b.pos, &text, Kind::Break, false)
            }
            Backspace | Delete if o.zap && self.bufs[self.at].mark.is_some() => {
                let b = &mut self.bufs[self.at];
                let region = b.region().filter(|r| !r.is_empty());
                b.mark = None;
                if let Some(r) = region {
                    b.change(r, b"", Kind::Zap, false)
                }
            }
            Backspace | Delete => {
                let b = &self.bufs[self.at];
                if (cmd == Backspace) != o.rebind {
                    self.erase(b.prev()..b.pos, Kind::Backspace)
                } else {
                    self.erase(b.pos..b.next(), Kind::Delete)
                }
            }
            ChopLeft => {
                let b = &mut self.bufs[self.at];
                b.mark = None;
                // Stop at the start of the line; from there, join the line of
                // the word before.
                let start = b.start();
                let word = b.previous_word(&o);
                let from = if start == b.pos {
                    b.data[word..start]
                        .iter()
                        .position(|&c| c == 10)
                        .map_or(word, |n| word + n)
                } else {
                    word.max(start)
                };
                if from == b.pos {
                    self.quiet("Nothing was cut");
                    return Outcome::Key;
                }
                let range = from..b.pos;
                self.erase(range, Kind::Cut)
            }
            ChopRight => {
                let b = &mut self.bufs[self.at];
                b.mark = None;
                let end = b.end();
                let to = b.next_word(&o);
                let to = if end == b.pos { to } else { to.min(end) };
                let last = b.ends && end == b.pos && end + 1 == b.data.len();
                if to == b.pos || last {
                    self.quiet("Nothing was cut");
                    return Outcome::Key;
                }
                let range = b.pos..to;
                self.erase(range, Kind::Cut)
            }
            Indent => {
                let unit = self.indent_unit();
                self.edit_lines(Kind::Indent, |l| {
                    if l.is_empty() {
                        vec![]
                    } else {
                        vec![(0, 0, unit.clone())]
                    }
                });
            }
            Unindent => {
                self.edit_lines(Kind::Unindent, |l| {
                    let mut n = 0;
                    while n < o.tab && l.get(n) == Some(&b' ') {
                        n += 1
                    }
                    if n < o.tab && l.get(n) == Some(&9) {
                        n += 1
                    }
                    vec![(0, n, vec![])]
                });
            }
            Comment => self.comment(),
            Complete => self.complete(),
            Record => {
                self.recording ^= true;
                if self.recording {
                    self.macros.clear();
                    self.say("Recording a macro...")
                } else {
                    // The keys that stop the recording are not in the macro.
                    let kept = self.macros.len().saturating_sub(self.chord);
                    self.macros.truncate(kept);
                    self.say("Stopped recording")
                }
            }
            Run => {
                if self.recording {
                    // The key is not a part of what is recorded.
                    let kept = self.macros.len().saturating_sub(self.chord);
                    self.macros.truncate(kept);
                    self.alarm("Cannot run macro while recording")
                } else if self.macros.is_empty() {
                    self.alarm("Macro is empty")
                } else {
                    for k in self.macros.clone() {
                        let next = self.act(k);
                        if next != Outcome::Key {
                            return next;
                        }
                    }
                    self.last = Some(Run)
                }
            }
            Anchor | PreviousAnchor | NextAnchor => self.anchors(cmd),
            Verbatim => {
                self.verbatim = Some(vec![]);
                self.say("Verbatim Input")
            }
            Cycle => {
                let aim = [Aim::Center, Aim::Top, Aim::Bottom][self.cycle % 3];
                self.cycle += 1;
                self.redraw = true;
                self.buf().aim = aim
            }
            Spell => {
                let own = || env::var_os("SPELL").map(OsString::into_vec);
                match o.speller.clone().or_else(own) {
                    Some(words) => return Outcome::Program { words, spell: true },
                    None => self.check_spelling(),
                }
            }
            Linter => self.lint(),
            Formatter => {
                let own = self.bufs[self.at].syntax.map(|i| &o.syntaxes[i]);
                match own.and_then(|s| s.formatter.clone()) {
                    None => self.alarm("No formatter is defined for this type of file"),
                    Some(words) => {
                        return Outcome::Program {
                            words,
                            spell: false,
                        }
                    }
                }
            }
            Suspend => self.alarm("To suspend, type ^T^Z"),
            Toggle(what) => self.toggle(what),
        }
        Outcome::Key
    }
    fn indent_unit(&self) -> Vec<u8> {
        let own = self.bufs[self.at]
            .syntax
            .and_then(|i| self.o.syntaxes[i].tab.clone());
        own.unwrap_or_else(|| {
            if self.o.spaces {
                vec![b' '; self.o.tab]
            } else {
                vec![9]
            }
        })
    }
    /// A Tab is a part of what is typed before and after it.
    fn tab(&mut self) {
        let goes_on = !std::mem::take(&mut self.anew);
        let own = self.bufs[self.at]
            .syntax
            .and_then(|i| self.o.syntaxes[i].tab.clone());
        let marked = self.bufs[self.at].region();
        if marked.is_some_and(|r| self.bufs[self.at].data[r].contains(&10)) {
            self.run(Cmd::Indent);
            return;
        }
        let o = self.o.clone();
        let b = &mut self.bufs[self.at];
        let text = match own {
            Some(text) => text,
            None if o.spaces => {
                let lay = view::Lay::new(&b.data, &o, 1);
                let x = lay.col(lay.line_of(b.pos), b.pos);
                vec![b' '; o.tab - x % o.tab]
            }
            None => vec![9],
        };
        b.unshift();
        b.change(b.pos..b.pos, &text, Kind::Addition, goes_on);
        if o.hard_wrap {
            self.wrap_line()
        }
    }
    /// The report of the cursor's place that ^C and -c give.
    pub fn position(&self) -> String {
        let b = self.shown();
        let lay = view::Lay::new(&b.data, &self.o, 1);
        let line = lay.line_of(b.pos);
        let col = lay.col(line, b.pos) + 1;
        let cols = lay.col(line, lay.range(line).end) + 1;
        let (lines, chars) = (lay.lines(), b.data.units().count());
        let (row, at) = (line + 1, b.data[..b.pos].units().count());
        let part = |a: usize, b: usize| if b == 0 { 0 } else { 100 * a / b };
        let digits = |n: usize| n.to_string().len();
        format!(
            "line {row:>lw$}/{lines} ({:>2}%), col {col:>2}/{cols:>2} ({:>3}%), char {at:>cw$}/{chars} ({:>2}%)",
            part(row, lines),
            part(col, cols),
            part(at, chars),
            lw = digits(lines).max(2),
            cw = digits(chars).max(2),
        )
    }
}
/// The command of a key in the help text and in the file browser, where plain keys are
/// commands too.
fn page_command(key: &Key, meta: bool, modern: bool) -> Option<Cmd> {
    use Cmd::*;
    let own = match key {
        Key::Byte(b'q' | b'Q' | b'x' | b'X' | b'e' | b'E' | 3) => Exit,
        Key::Byte(b' ') => PageDown,
        Key::Byte(b'-' | b'b' | b'B') | Key::Backspace => PageUp,
        Key::Byte(b'/') => Where,
        Key::Byte(b'n' | b'N') => Next,
        Key::Home => FirstLine,
        Key::End => LastLine,
        key => return menus::command(key, meta, modern),
    };
    if meta {
        menus::command(key, true, modern)
    } else {
        Some(own)
    }
}
/// The size of a file in the browser: up to four digits, and a unit.
fn size(n: u64) -> String {
    let (mut n, mut unit) = (n, 0);
    while n >= 1024 && unit < 3 {
        n >>= 10;
        unit += 1
    }
    format!("{n:>4} {:>2}", ["B", "KB", "MB", "GB"][unit])
}
fn code(digits: &[u8]) -> Option<Vec<u8>> {
    let n = u32::from_str_radix(std::str::from_utf8(digits).ok()?, 16).ok()?;
    Some(char::from_u32(n)?.to_string().into_bytes())
}
/// What the mouse did: a button that comes up is a click.
#[derive(PartialEq, Debug)]
enum Mouse {
    Click,
    Wheel(Cmd),
    Other,
}
impl Mouse {
    fn of(button: usize, press: bool) -> Self {
        match (button, press) {
            (0, false) => Self::Click,
            (64, true) => Self::Wheel(Cmd::ScrollUp),
            (65, true) => Self::Wheel(Cmd::ScrollDown),
            _ => Self::Other,
        }
    }
}
/// A mouse report after "ESC [": its row and column from 0, and what the mouse did. Xterm
/// Control Sequences, "Mouse Tracking".
fn mouse(seq: &[u8]) -> Option<(usize, usize, Mouse)> {
    if let [b'M', button, x, y] = seq {
        let at = |c: u8| usize::from(c.checked_sub(33)?).into();
        let at: (Option<usize>, Option<usize>) = (at(*y), at(*x));
        // This form does not say which button comes up.
        let what = match button {
            35 => Mouse::Click,
            _ => Mouse::of(usize::from(button.checked_sub(32)?), true),
        };
        return Some((at.0?, at.1?, what));
    }
    let body = std::str::from_utf8(seq.strip_prefix(b"<")?).ok()?;
    let press = body.ends_with('M');
    let mut parts = body[..body.len() - 1].split(';').map(str::parse::<usize>);
    let (button, x, y) = (
        parts.next()?.ok()?,
        parts.next()?.ok()?,
        parts.next()?.ok()?,
    );
    Some((
        y.checked_sub(1)?,
        x.checked_sub(1)?,
        Mouse::of(button, press),
    ))
}
/// What a shell command writes, its errors too, or `None` when it fails.
fn shell(command: &[u8], input: Option<Vec<u8>>) -> io::Result<(Vec<u8>, bool)> {
    let shell = env::var_os("SHELL").unwrap_or_else(|| "/bin/sh".into());
    let mut run = Command::new(shell);
    run.arg("-c").arg(OsStr::from_bytes(command));
    collect(run, input, true)
}
/// What a program writes, with its errors or without, and whether it was content. A signal that
/// ends the editor ends the wait: the editor sees it at its next look at the keys.
fn collect(command: Command, input: Option<Vec<u8>>, errors: bool) -> io::Result<(Vec<u8>, bool)> {
    crate::attended(
        move || gather(command, input, errors),
        bu_sys::handlers::guard::stopping,
    )
}
fn gather(
    mut command: Command,
    input: Option<Vec<u8>>,
    errors: bool,
) -> io::Result<(Vec<u8>, bool)> {
    let (mut out, writer) = io::pipe()?;
    let mut child = command
        .stdin(if input.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stderr(if errors {
            writer.try_clone()?.into()
        } else {
            Stdio::null()
        })
        .stdout(writer)
        .spawn()?;
    // It holds the end of the pipe that is written to.
    drop(command);
    let feed = child.stdin.take().zip(input).map(|(mut pipe, text)| {
        std::thread::spawn(move || {
            // A command that stops reading early is not an error.
            let _ = pipe.write_all(&text);
        })
    });
    let mut data = vec![];
    out.read_to_end(&mut data)?;
    let status = child.wait()?;
    if let Some(feed) = feed {
        let _ = feed.join();
    }
    Ok((data, status.success()))
}
/// The status line for a failed save, naming any kept copy of the new text.
pub(super) fn save_failure(path: &Path, e: &io::Error) -> Vec<u8> {
    let mut status = b"Error writing ".to_vec();
    status.extend(path.as_os_str().as_bytes());
    let kept = e.get_ref().and_then(|e| e.downcast_ref::<buffer::Kept>());
    let cause = kept.map_or(e, |k| &k.error);
    status.extend(format!(": {}", files::plain(cause)).bytes());
    if let Some(kept) = kept {
        status.extend(b"; the new text is in ");
        status.extend(kept.copy.as_os_str().as_bytes());
    }
    status
}
