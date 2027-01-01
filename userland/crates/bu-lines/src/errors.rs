//! The commands of the lists of errors, and the window that shows one: Vim's reference manual,
//! quickfix.txt. The lists themselves are in lists.rs.
use super::{
    address::number,
    buffers::{Leaving, Made, ELSEWHERE, TAKEN},
    builtin::path_of,
    editing::dictionary,
    lists::{texts_in, Entry, How, Numbers, NO_ERRORS, NO_LOCATIONS, QUICKFIX},
    maps::{Side, Size, WindowCommand},
    more::{More, COMMANDS},
    pattern::{self, Place, Source},
    settings::Scope,
    shell_line::{ShellLine, Taker},
    tags::Definition,
    value::Value,
    Editor, Input, Pattern, Result, Shape, ADDRESS, WRITE,
};
use std::{io::Write, rc::Rc};

const NO_MORE: &str = "E553: No more items";
const OLDEST: &str = "E380: At bottom of quickfix stack";
const NEWEST: &str = "E381: At top of quickfix stack";
const NOT_OPENED: &str = "E40: Can't open errorfile %s";
const NOT_TEXT: &str = "E777: String or List expected";
pub(crate) const NOT_POSITIVE: &str = "E939: Positive count required";
const NOTHING_NAMED: &str = "E683: File name missing or invalid pattern";
const BAD_PATTERN: &str = "E682: Invalid search pattern or delimiter";
const NO_MATCH: &str = "E480: No match: %s";
const NOT_LOADED: &str = "E681: Buffer is not loaded";
/// The type that :helpgrep gives its entries. Measured.
const HELP: u8 = 1;
/// The height of the window: Vim's reference manual, :copen.
const HEIGHT: usize = 10;

/// Where a list is read from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Origin {
    File,
    Value,
    Buffer,
}
/// What becomes of it: a new list whose first error is gone to, a new list, or more of the
/// current one.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum To {
    Jump,
    Get,
    Add,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Errors {
    Go,
    Next,
    Previous,
    First,
    Last,
    NextFile,
    PreviousFile,
    /// Go to the entry that is next to the cursor, before or after it, by lines or by columns
    /// too.
    Near {
        before: bool,
        columns: bool,
    },
    List,
    Older,
    Newer,
    History,
    Read(Origin, To),
    /// Run a program, and read what it prints.
    Make,
    Grep {
        add: bool,
    },
    /// Search files for a pattern.
    Search {
        add: bool,
    },
    SearchHelp,
    Tag,
    Open,
    Close,
    Window,
    Bottom,
    /// Run a command at each entry, or in each file.
    Each {
        files: bool,
    },
}
use Errors::*;

impl Errors {
    /// Whether numbers can be in front of it. Measured.
    pub(crate) fn takes_range(self) -> bool {
        let none = matches!(self, Bottom | Close | List | Make | SearchHelp | Tag);
        !none && !matches!(self, Read(Origin::File | Origin::Value, _))
    }
    /// Whether these are a count, and no lines or entries.
    pub(crate) fn takes_count(self) -> bool {
        self.takes_range() && !matches!(self, Go | Each { .. } | Read(..))
    }
}

/// How the entries of a file or of a window are named in a list.
fn kind_of(entry: &Entry) -> String {
    let word = match entry.kind {
        b'e' | b'E' => " error".to_owned(),
        b'w' | b'W' => " warning".to_owned(),
        b'i' | b'I' => " info".to_owned(),
        b'n' | b'N' => " note".to_owned(),
        // Measured: a number without a letter is one of an error.
        0 | 1 if entry.number > 0 => " error".to_owned(),
        0 | 1 => String::new(),
        letter => format!(" {}", char::from(letter)),
    };
    match entry.number {
        1.. => format!("{word} {:3}", entry.number),
        _ => word,
    }
}
/// The lines and columns of an entry.
fn place_of(entry: &Entry) -> String {
    let range = |from: i64, to: i64| match to > 0 && to != from {
        true => format!("{from}-{to}"),
        false => from.to_string(),
    };
    let mut text = range(entry.line, entry.end_line);
    if entry.col > 0 {
        text.push_str(" col ");
        text.push_str(&range(entry.col.into(), entry.end_col.into()));
    }
    text
}
/// The text of an entry on one line: newlines and the blanks after them are one blank.
fn on_one_line(text: &[u8]) -> Vec<u8> {
    let mut made = Vec::with_capacity(text.len());
    let mut rest = text;
    while let Some((&b, tail)) = rest.split_first() {
        rest = tail;
        if b == b'\n' {
            made.push(b' ');
            while let [b' ' | b'\t' | b'\n', tail @ ..] = rest {
                rest = tail;
            }
        } else {
            made.push(b);
        }
    }
    made
}

/// The text of an entry as a list shows it. Measured: one without a place keeps its blanks, so that
/// the marks of a compiler stay below the code.
fn text_of(entry: &Entry) -> Vec<u8> {
    let blanks = entry.file == 0 && entry.line == 0;
    on_one_line(if blanks {
        &entry.text
    } else {
        entry.text.trim_ascii_start()
    })
}

/// The end of the expression at the start of some arguments: a bar or a quotation mark after
/// it, which starts a comment, but not one in a text.
pub(crate) fn after_value(args: &[u8]) -> usize {
    let mut at = 0;
    // Whether an operand can come here, so that a quotation mark starts a text.
    let mut wants = true;
    while let Some(&b) = args.get(at) {
        match b {
            b'\'' => {
                let mut end = at + 1;
                while end < args.len() && args[end] != b'\'' {
                    end += 1;
                }
                (at, wants) = (end, false);
            }
            b'"' if wants => {
                let mut end = at + 1;
                while end < args.len() && args[end] != b'"' {
                    end += 1 + usize::from(args[end] == b'\\');
                }
                if end >= args.len() {
                    return at;
                }
                (at, wants) = (end, false);
            }
            b'"' => return at,
            b'|' if args.get(at + 1) == Some(&b'|') => (at, wants) = (at + 1, true),
            b'|' | b'\n' => return at,
            b' ' | b'\t' => {}
            b')' | b']' | b'}' => wants = false,
            b => wants = !(b.is_ascii_alphanumeric() || b == b'_'),
        }
        at += 1;
    }
    args.len()
}

/// The lines of a file that no buffer has.
struct Lines(Vec<Vec<u8>>);
impl Source for Lines {
    fn line(&self, row: usize) -> Option<&[u8]> {
        self.0.get(row.checked_sub(1)?).map(Vec::as_slice)
    }
}

/// What :vimgrep looks for.
struct Quest {
    pattern: Rc<Pattern>,
    /// For the message that there is none.
    text: Vec<u8>,
    fuzzy: bool,
    all: bool,
    /// How many are enough.
    most: usize,
}

impl Editor {
    /// The current entry and the last one of a list, for a range that counts entries, or those
    /// that name a place: the first one of each file, or all.
    pub(crate) fn entry_units(&self, location: bool, files: Option<bool>) -> (usize, usize, usize) {
        let key = match location {
            true => self.lists.of_window.get(&self.window_id).copied(),
            false => Some(QUICKFIX),
        };
        let Some(list) = key.and_then(|key| self.lists.list(key)) else {
            return (1, 1, 1);
        };
        let shows = key.is_some() && self.lists.shown_in(self.number) == key;
        let here = match shows {
            // Vim's reference manual, quickfix-window: .cc goes to the error at the cursor.
            true => self.buffer.dot.max(1) - 1,
            false => list.at,
        };
        match files {
            None => (1, here + 1, list.entries.len()),
            Some(files) => {
                let all = places(&list.entries, files);
                let own = all.partition_point(|at| *at <= here).max(1);
                (1, own, all.len())
            }
        }
    }

    /// Whose lists a command means. None if a window has no location list.
    fn list_key(&mut self, location: bool, make: bool) -> Option<usize> {
        match location {
            true => self.location(make),
            false => Some(QUICKFIX),
        }
    }
    /// The same for a command that needs a list which is there.
    fn known_key(&mut self, location: bool) -> Result<usize> {
        match self.list_key(location, false) {
            Some(key) if !location || self.lists.list(key).is_some() => Ok(key),
            _ => Err(NO_LOCATIONS),
        }
    }

    pub(crate) fn errors(
        &mut self,
        (what, location): (Errors, bool),
        bang: bool,
        range: Option<(usize, usize)>,
        args: &[u8],
        input: &mut Input<'_>,
        out: &mut dyn Write,
    ) -> Result<()> {
        self.settle_entries();
        if range.is_some() && what.takes_count() {
            // The number is none of a line, so the cursor stays where it is.
            let here = (self.buffer.dot, self.cursor);
            self.arrive_at(here);
        }
        let count = |editor: &mut Self| -> Result<Option<usize>> {
            let mut rest = args;
            let given = number(&mut rest)?;
            match rest.trim_ascii() {
                [] if given == Some(0) => Err(NOT_POSITIVE),
                [] => Ok(given.or(range.map(|range| range.1))),
                rest => Err(editor.blame(rest, "Trailing characters")),
            }
        };
        match what {
            Read(from, to) => self.read_errors(from, to, location, bang, range, args, out),
            Make => self.run_for_errors(b"make", location, false, bang, args, out),
            Grep { add } if self.value("grepprg") == b"internal" => {
                self.search_files(location, add, bang, range, args, out)
            }
            Grep { add } => self.run_for_errors(b"grep", location, add, bang, args, out),
            Search { add } => self.search_files(location, add, bang, range, args, out),
            SearchHelp => self.search_help(location, args, out),
            Tag => self.list_definitions(args, bang, out),
            List => self.list_entries(location, bang, args, out),
            Older | Newer => {
                let steps = count(self)?.unwrap_or(1);
                self.step_lists(location, what == Older, steps, out)
            }
            History => {
                let nr = count(self)?;
                self.list_history(location, nr, out)
            }
            Open | Window | Close | Bottom => {
                let height = count(self)?;
                self.turn_window(what, location, height, out)
            }
            Go | First | Last => {
                let given = count(self)?;
                let Some(key) = self.list_key(location, false) else {
                    return Err(self.nothing_at(what, location));
                };
                let Some(list) = self.lists.list(key).filter(|l| !l.entries.is_empty()) else {
                    return Err(self.nothing_at(what, location));
                };
                let last = list.entries.len();
                let to = match (what, given) {
                    (Go, Some(0)) => return Err(ADDRESS),
                    (_, Some(given)) => given.clamp(1, last),
                    (First, None) => 1,
                    (Last, None) => last,
                    _ => list.at + 1,
                };
                self.go_to_entry(key, to - 1, bang, false, out)
            }
            Next | Previous | NextFile | PreviousFile => {
                let steps = count(self)?.unwrap_or(1).max(1);
                let key = self.known_key(location)?;
                let to = self.stepped(key, what, steps)?;
                self.go_to_entry(key, to, bang, false, out)
            }
            Near { before, columns } => {
                if range.is_some_and(|range| range.1 == 0) {
                    return Err(ADDRESS);
                }
                let steps = count(self)?.unwrap_or(1).max(1);
                let key = self.known_key(location)?;
                let to = self.nearest(key, before, columns, steps)?;
                self.go_to_entry(key, to, bang, false, out)
            }
            Each { files } => self.at_each_entry(location, files, bang, range, args, input, out),
        }
    }
    fn nothing_at(&mut self, what: Errors, location: bool) -> &'static str {
        match what {
            // Measured: this one names the command.
            Go => self.blame(if location { b"ll" } else { b"cc" }, "E42: No Errors: %s"),
            _ if location => NO_LOCATIONS,
            _ => NO_ERRORS,
        }
    }

    /// Where a number of steps lead from the current entry.
    fn stepped(&self, key: usize, what: Errors, steps: usize) -> Result<usize> {
        let list = self.lists.list(key).filter(|list| !list.entries.is_empty());
        let list = list.ok_or(NO_ERRORS)?;
        let entries = &list.entries;
        // Measured: a list without a place is walked through by all of its lines.
        let any = !list.has_errors();
        let counts = |at: &usize| any || entries.get(*at).is_some_and(|entry| entry.valid);
        let file = |at: usize| entries.get(at).map_or(0, |entry| entry.file);
        let other = |at: usize, from: usize| file(at) > 0 && file(at) != from;
        let mut at = list.at;
        for step in 0..steps {
            let from = file(at);
            let next = match what {
                Next => (at + 1..entries.len()).find(counts),
                Previous => (0..at).rev().find(counts),
                NextFile => (at + 1..entries.len()).find(|n| counts(n) && other(*n, from)),
                _ => (0..at).rev().find(|n| counts(n) && other(*n, from)),
            };
            match next {
                Some(next) => at = next,
                None if step == 0 => return Err(NO_MORE),
                None => break,
            }
        }
        Ok(at)
    }
    /// The entry of this file that is next to the cursor. Vim's reference manual, :cabove and
    /// :cbefore.
    fn nearest(&self, key: usize, before: bool, columns: bool, steps: usize) -> Result<usize> {
        let list = self.lists.list(key).ok_or(NO_ERRORS)?;
        let own = |entry: &Entry| entry.valid && entry.file == self.number;
        let mut all: Vec<(i64, i32, usize)> = (list.entries.iter().enumerate())
            .filter(|(_, entry)| own(entry))
            .map(|(at, entry)| (entry.line, if columns { entry.col } else { 0 }, at))
            .collect();
        if all.is_empty() {
            return Err(NO_ERRORS);
        }
        all.sort_unstable();
        if !columns {
            // The first one of each line counts.
            all.dedup_by_key(|place| place.0);
        }
        let col = i32::try_from(self.cursor + 1).unwrap_or(i32::MAX);
        let here = (self.buffer.dot as i64, if columns { col } else { 0 });
        let found = match before {
            true => {
                let end = all.partition_point(|place| (place.0, place.1) < here);
                end.checked_sub(1)
                    .map(|last| last.saturating_sub(steps - 1))
            }
            false => {
                let start = all.partition_point(|place| (place.0, place.1) <= here);
                let last = all.len() - 1;
                (start <= last).then(|| last.min(start.saturating_add(steps - 1)))
            }
        };
        found.map(|at| all[at].2).ok_or(NO_MORE)
    }

    /// The key Enter in the window of a list: go to the entry in the line of the cursor, in a new
    /// window with `split`. False if this is no such window.
    pub fn enter_entry(&mut self, split: bool, out: &mut dyn Write) -> Result<bool> {
        let Some(key) = self.lists.shown_in(self.number) else {
            return Ok(false);
        };
        self.settle_entries();
        // Measured: a line below the last entry is for that one.
        let count = self.lists.list(key).map_or(0, |list| list.entries.len());
        let at = self.buffer.dot.max(1).min(count.max(1)) - 1;
        self.go_to_entry(key, at, false, split, out).map(|()| true)
    }
    /// Whether the text shows a list.
    pub fn is_list(&self) -> bool {
        self.lists.shown_in(self.number).is_some()
    }
    /// The line of the current entry in the window of a list.
    pub fn current_entry(&self) -> Option<usize> {
        let list = self.lists.list(self.lists.shown_in(self.number)?)?;
        (!list.entries.is_empty()).then_some(list.at + 1)
    }

    /// Go to an entry of the current list, and say what it is.
    fn go_to_entry(
        &mut self,
        key: usize,
        at: usize,
        bang: bool,
        split: bool,
        out: &mut dyn Write,
    ) -> Result<()> {
        let said = self.visit_entry(key, at, bang, split, out)?;
        // The screen has room for one message, and what keeps them gets both.
        self.keep_said(said.as_bytes(), out)
    }
    /// Say something that the next message takes the place of.
    fn keep_said(&mut self, text: &[u8], out: &mut dyn Write) -> Result<()> {
        if self.capturing && !text.is_empty() {
            out.write_all(&[text, b"\n"].concat()).map_err(|_| WRITE)?;
        } else if self.redirect.is_some() && !text.is_empty() {
            self.keep_message(text);
        }
        Ok(())
    }
    /// Go to an entry of the current list. Its message becomes the note, and that of its file
    /// is returned.
    pub(crate) fn visit_entry(
        &mut self,
        key: usize,
        at: usize,
        bang: bool,
        split: bool,
        out: &mut dyn Write,
    ) -> Result<String> {
        let Some(list) = self.lists.list_mut(key) else {
            return Err(NO_ERRORS);
        };
        let count = list.entries.len();
        let id = list.id;
        // A command can have made the list anew since the number was chosen.
        let Some(entry) = list.entries.get(at).cloned() else {
            return Err(if count == 0 { NO_ERRORS } else { NO_MORE });
        };
        let before = std::mem::replace(&mut list.at, at);
        self.mark_entry(key, out)?;
        self.note.clear();
        if entry.file == 0 {
            // Measured: the cursor goes to the first text of its line.
            let here = (self.buffer.dot, self.first_text());
            self.arrive_at(here);
        } else if let Err(error) = self.open_entry(key, &entry, bang, split, out) {
            {
                let list = self.lists.list_mut(key).filter(|list| list.id == id);
                if let Some(list) = list {
                    list.at = before.min(list.entries.len().saturating_sub(1));
                }
                let detail = std::mem::take(&mut self.detail);
                self.mark_entry(key, out)?;
                self.detail = detail;
                return Err(error);
            }
        }
        let said = self.take_note();
        let text = on_one_line(entry.text.trim_ascii_start());
        let text = String::from_utf8_lossy(&super::seen(&text)).into_owned();
        self.note = format!("({} of {count}){}: {text}", at + 1, kind_of(&entry));
        Ok(said)
    }
    /// Show the file of an entry, and go to its place.
    fn open_entry(
        &mut self,
        key: usize,
        entry: &Entry,
        bang: bool,
        split: bool,
        out: &mut dyn Write,
    ) -> Result<()> {
        let name = self.name_of(entry.file).map(<[u8]>::to_vec);
        let of_help = |name: &Vec<u8>| entry.kind == HELP || self.own_help(name).is_some();
        if let Some(name) = name.filter(of_help) {
            self.show_help_at(&Definition::of_help(b"", name), out)?;
        } else {
            self.window_for_entry(key, entry.file, split, out)?;
            if self.number != entry.file {
                if self.name_of(entry.file).is_none() {
                    let number = entry.file.to_string();
                    return Err(self.blame(number.as_bytes(), "Buffer not found"));
                }
                self.list_again(entry.file);
                let how = Leaving {
                    write: true,
                    hide: bang && self.buffer.modified(),
                    anyway: bang,
                    ..Leaving::default()
                };
                self.go_to_buffer(entry.file, how, out)?;
                let row = self.buffer.dot;
                if self.note == self.describe() {
                    // Measured: the message is from before the cursor moves.
                    self.buffer.focus(1);
                    self.note = self.describe();
                    self.buffer.focus(row);
                }
            }
        }
        let rows = self.buffer.len().max(1);
        if let Some(row) = usize::try_from(entry.line).ok().filter(|row| *row > 0) {
            let row = row.min(rows);
            self.buffer.focus(row);
            let line = self.buffer.line(row).unwrap_or_default();
            let col = usize::try_from(entry.col).unwrap_or(0);
            let col = match (col, entry.on_screen) {
                (0, _) => self.first_text(),
                (col, true) => self.columns().at_column(line, col - 1),
                (col, false) => (col - 1).min(line.len().saturating_sub(1)),
            };
            self.arrive_at((row, col));
        } else if !entry.pattern.is_empty() {
            let pattern = self.compile(&entry.pattern, None)?;
            let mut found = None;
            for row in 1..=rows {
                if let Some(at) = pattern.find(&self.buffer, row, 0)? {
                    found = Some(at.from());
                    break;
                }
            }
            if let Some(place) = found {
                self.arrive_at((place.row, place.col));
            }
        }
        self.jumped = true;
        if self.opens_folds_for(b"quickfix") {
            self.show_line(self.buffer.dot.max(1));
        }
        Ok(())
    }
    fn opens_folds_for(&self, name: &[u8]) -> bool {
        let mut parts = self.value("foldopen").split(|&b| b == b',');
        parts.any(|part| part == name)
    }
    /// Go to the window where a file of an entry is shown. Vim's reference manual,
    /// quickfix-window, location-list-window, and switchbuf.
    fn window_for_entry(
        &mut self,
        key: usize,
        file: usize,
        split: bool,
        out: &mut dyn Write,
    ) -> Result<()> {
        let wants = |editor: &Self, name: &[u8]| {
            let mut parts = editor.value("switchbuf").split(|&b| b == b',');
            parts.any(|part| part == name)
        };
        let in_list = self.value("buftype") == b"quickfix";
        let shapes = self.windows_now(out)?;
        let page = shapes.iter().find(|shape| shape.current).map(|s| s.page);
        let mut own: Vec<Shape> = shapes
            .iter()
            .filter(|s| Some(s.page) == page)
            .cloned()
            .collect();
        let here = own.iter().position(|shape| shape.current).unwrap_or(0);
        if !in_list && !split {
            if file == self.number {
                return Ok(());
            }
            if wants(self, b"uselast") {
                if let Some(last) = own.iter().find(|shape| shape.last) {
                    let last = last.id;
                    self.window_command(WindowCommand::Enter(last), out)?;
                    if file == self.number {
                        return Ok(());
                    }
                }
            }
            if self.finds_window(file, out)? {
                return Ok(());
            }
            let page = wants(self, b"newtab");
            let across = wants(self, b"vsplit");
            if page || across || wants(self, b"split") {
                let side = match page {
                    true => Side::Page(self.tab.max(1)),
                    false => Side::Usual,
                };
                let size = None;
                self.window_command(WindowCommand::Split { across, side, size }, out)?;
            }
            return Ok(());
        }
        if split {
            let (side, across) = self.shape;
            let side = if side == Side::Usual {
                Side::Before
            } else {
                side
            };
            self.window_command(
                WindowCommand::Split {
                    across,
                    side,
                    size: None,
                },
                out,
            )?;
            return Ok(());
        }
        // The windows from the one before this one on, and then those after it.
        let mut order: Vec<Shape> = own.drain(..here).rev().collect();
        order.extend(own.into_iter().skip(1).rev());
        let is_plain = |shape: &&Shape| self.kind_of(shape.file, "buftype").is_empty();
        let lists = &self.lists.of_window;
        let is_list = |shape: &Shape| self.kind_of(shape.file, "buftype") == b"quickfix";
        let of_key = |shape: &&Shape| lists.get(&shape.id) == Some(&key) && !is_list(shape);
        let mut found = None;
        if key != QUICKFIX {
            found = order.iter().find(of_key).map(|shape| shape.id);
        }
        let showing = |shape: &&Shape| shape.file == file;
        found = found.or_else(|| order.iter().find(showing).map(|shape| shape.id));
        if found.is_none() && wants(self, b"usetab") {
            found = shapes.iter().find(showing).map(|shape| shape.id);
        }
        found = found.or_else(|| order.iter().find(is_plain).map(|shape| shape.id));
        if key == QUICKFIX {
            let last = || order.iter().find(|shape| shape.last).map(|shape| shape.id);
            found = found.or_else(|| last().filter(|_| wants(self, b"uselast")));
            found = found.or_else(|| order.first().map(|shape| shape.id));
        }
        match found {
            Some(window) => self.window_command(WindowCommand::Enter(window), out)?,
            None => {
                let (across, side, size) = (false, Side::Before, None);
                self.window_command(WindowCommand::Split { across, side, size }, out)?
            }
        };
        if key != QUICKFIX {
            // Vim's reference manual, location-list-window: it has this list from now on.
            let known = self.lists.of_window.get(&self.window_id);
            let has = known.is_some_and(|own| self.lists.list(*own).is_some());
            if !has || found.is_none() {
                self.lists.of_window.insert(self.window_id, key);
            }
        }
        Ok(())
    }

    /// Print the entries, or some of them.
    fn list_entries(
        &mut self,
        location: bool,
        all: bool,
        args: &[u8],
        out: &mut dyn Write,
    ) -> Result<()> {
        let key = self.known_key(location)?;
        let list = self.lists.list(key).filter(|list| !list.entries.is_empty());
        let list = list.ok_or(NO_ERRORS)?;
        let (last, here) = (list.entries.len() as i64, list.at as i64 + 1);
        let mut rest = args;
        let more = rest
            .strip_prefix(b"+")
            .inspect(|tail| rest = tail)
            .is_some();
        let mut next = || -> Option<i64> {
            let negative = rest
                .strip_prefix(b"-")
                .inspect(|tail| rest = tail)
                .is_some();
            let digits = rest.iter().take_while(|b| b.is_ascii_digit()).count();
            let text = std::str::from_utf8(&rest[..digits]).ok()?;
            let number: i64 = match text {
                "" => return None,
                text => text.parse().unwrap_or(i64::MAX),
            };
            rest = rest[digits..].trim_ascii_start();
            Some(if negative { -number } else { number })
        };
        let first = next();
        let (mut low, mut high) = (first.unwrap_or(1), first.unwrap_or(last));
        if more {
            (low, high) = (here, here.saturating_add(first.unwrap_or(0)));
        }
        let mut tail = rest;
        if let (Some(after), false) = (tail.strip_prefix(b","), more) {
            rest = after.trim_ascii_start();
            let mut end = rest;
            let negative = end.strip_prefix(b"-").inspect(|tail| end = tail).is_some();
            let given = number(&mut end)?.map(|n| i64::try_from(n).unwrap_or(i64::MAX));
            high = given.map_or(last, |n| if negative { -n } else { n });
            tail = end;
        }
        if !tail.trim_ascii().is_empty() {
            return Err(self.blame(tail, "Trailing characters"));
        }
        let from_end = |n: i64| if n < 0 { (last + n + 1).max(1) } else { n };
        let (low, high) = (from_end(low), from_end(high));
        let Some(list) = self.lists.list(key) else {
            return Ok(());
        };
        let mut text = Vec::new();
        let any = all || !list.has_errors();
        for (at, entry) in (1i64..).zip(&list.entries) {
            if at < low || at > high || !(any || entry.valid) {
                continue;
            }
            text.extend(format!("{at:2}").bytes());
            let name = match entry.module.is_empty() {
                true => self.name_of(entry.file).unwrap_or_default(),
                false => &entry.module,
            };
            if !name.is_empty() {
                text.push(b' ');
                text.extend(name);
            }
            if entry.line > 0 {
                text.push(b':');
                text.extend(place_of(entry).bytes());
            }
            text.extend(kind_of(entry).bytes());
            text.push(b':');
            if !entry.pattern.is_empty() {
                text.extend(on_one_line(&entry.pattern));
                text.push(b':');
            }
            text.push(b' ');
            text.extend(text_of(entry));
            text.push(b'\n');
        }
        self.table = true;
        out.write_all(&super::seen(&text)).map_err(|_| WRITE)
    }

    /// The line of :chistory for a list, and of :colder with `alone`.
    fn told_list(&self, key: usize, at: usize, alone: bool) -> Vec<u8> {
        let Some(stack) = self.lists.stacks.get(&key) else {
            return Vec::new();
        };
        let Some(list) = stack.lists.get(at) else {
            return Vec::new();
        };
        let mark = match (alone, at == stack.at) {
            (true, _) => "",
            (_, true) => "> ",
            _ => "  ",
        };
        let count = stack.lists.len();
        let start = format!(
            "{mark}error list {} of {count}; {} errors ",
            at + 1,
            list.entries.len()
        );
        let mut line = format!("{start:<34}").into_bytes();
        line.extend(on_one_line(&list.title));
        // Measured: what is too long for the screen loses its middle.
        let most = self.screen_columns().saturating_sub(1);
        if line.len() > most && std::str::from_utf8(&line).is_ok_and(|line| line.is_ascii()) {
            let start = most.saturating_sub(3) / 2;
            let end = line.len() - most.saturating_sub(3 + start);
            line = [&line[..start], b"...", &line[end..]].concat();
        }
        line
    }
    fn step_lists(
        &mut self,
        location: bool,
        older: bool,
        steps: usize,
        out: &mut dyn Write,
    ) -> Result<()> {
        let key = match self.list_key(location, false) {
            Some(key) => key,
            None => return Err(NO_LOCATIONS),
        };
        let stack = self.lists.stacks.entry(key).or_default();
        let last = stack.lists.len().saturating_sub(1);
        let to = match older {
            true => stack.at.checked_sub(steps),
            false => Some(stack.at + steps).filter(|to| *to <= last),
        };
        let error = match older {
            true => OLDEST,
            false => NEWEST,
        };
        stack.at = to.unwrap_or(if older { 0 } else { last });
        if stack.lists.is_empty() {
            return Err(error);
        }
        if to.is_none() {
            self.report(error, out)?;
        }
        self.tell_list(key, out)
    }
    /// Say which list is the current one now.
    fn tell_list(&mut self, key: usize, out: &mut dyn Write) -> Result<()> {
        let at = self.lists.stacks.get(&key).map_or(0, |stack| stack.at);
        let line = self.told_list(key, at, true);
        self.show_list(key, None, out)?;
        self.note = String::from_utf8_lossy(&super::seen(&line)).into_owned();
        Ok(())
    }
    fn list_history(
        &mut self,
        location: bool,
        nr: Option<usize>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let key = self.list_key(location, false);
        let count = key.and_then(|key| self.lists.stacks.get(&key));
        let count = count.map_or(0, |stack| stack.lists.len());
        if let Some(nr) = nr {
            let Some(key) = key.filter(|_| count > 0) else {
                return Err(if location { NO_LOCATIONS } else { ADDRESS });
            };
            if nr == 0 || nr > count {
                return Err(ADDRESS);
            }
            if let Some(stack) = self.lists.stacks.get_mut(&key) {
                stack.at = nr - 1;
            }
            return self.tell_list(key, out);
        }
        let Some(key) = key.filter(|_| count > 0) else {
            self.note = "No entries".into();
            return Ok(());
        };
        let mut text = Vec::new();
        for at in 0..count {
            text.extend(self.told_list(key, at, false));
            text.push(b'\n');
        }
        self.table = true;
        out.write_all(&super::seen(&text)).map_err(|_| WRITE)
    }

    /// The whole name of one of these commands, which its events have.
    fn command_name(what: Errors, location: bool) -> &'static str {
        let own = |more: &More| matches!(more, More::Errors(a, b) if (*a, *b) == (what, location));
        let mut all = COMMANDS.iter();
        all.find(|(.., more)| own(more))
            .map_or("", |(name, ..)| name)
    }
    fn fire_errors(
        &mut self,
        event: &str,
        name: &str,
        file: bool,
        out: &mut dyn Write,
    ) -> Result<()> {
        if !self.awaits(event) {
            return Ok(());
        }
        let about = match file {
            true => name.as_bytes().to_vec(),
            false => self.name.clone(),
        };
        self.events.told = Some((self.number, Some(name.as_bytes().to_vec())));
        let result = self.run_event(event, None, &about, out).map(drop);
        self.events.told = None;
        result
    }
    /// Go to the current entry of a list that was just made, if its first one names a place.
    fn go_to_first(
        &mut self,
        key: usize,
        bang: bool,
        id: usize,
        out: &mut dyn Write,
    ) -> Result<()> {
        // A command of the event can have made other lists.
        let list = self.lists.list(key).filter(|list| list.id == id);
        match list
            .filter(|list| !list.entries.is_empty())
            .map(|list| list.at)
        {
            Some(at) => self.go_to_entry(key, at, bang, false, out),
            None => Ok(()),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn read_errors(
        &mut self,
        from: Origin,
        to: To,
        location: bool,
        bang: bool,
        range: Option<(usize, usize)>,
        args: &[u8],
        out: &mut dyn Write,
    ) -> Result<()> {
        let mut title = self
            .lists
            .title(Some(args).filter(|_| from != Origin::Value));
        if from == Origin::Value && args.is_empty() {
            return Err("Argument required");
        }
        let window = self.window_id;
        let name = Self::command_name(Read(from, to), location);
        let file = from == Origin::File;
        self.fire_errors("QuickFixCmdPre", name, file, out)?;
        let mut format = self.value("errorformat").to_vec();
        let mut missing = None;
        let lines: Vec<Vec<u8>> = match from {
            Origin::File => {
                if !args.is_empty() {
                    let name = self.filename(args)?;
                    self.set_text("errorfile", name);
                }
                let name = self.value("errorfile").to_vec();
                match std::fs::read(path_of(&super::files::expanded(&name))) {
                    Ok(data) => self.lines_of_output(data),
                    Err(_) => {
                        missing = Some(name);
                        Vec::new()
                    }
                }
            }
            Origin::Value => {
                // Vim's reference manual, :cexpr: the global value counts.
                if let Some(Value::Text(global)) = self.option_in(b"g:", b"errorformat") {
                    format = global;
                }
                let value = self.whole_value(args, out)?;
                texts_in(&value).ok_or(NOT_TEXT)?
            }
            Origin::Buffer => {
                let mut rest = args;
                let number = match args {
                    [] => self.number,
                    _ => number(&mut rest)?.filter(|_| rest.is_empty()).unwrap_or(0),
                };
                if self.name_of(number).is_none() {
                    return Err("E474: Invalid argument");
                }
                if !self.loaded().contains(&number) {
                    return Err(NOT_LOADED);
                }
                let name = self.name_of(number).unwrap_or_default();
                if !name.is_empty() {
                    title = [&title, &b" ("[..], name, b")"].concat();
                }
                let lines = self.there_do(number, |editor| {
                    let rows = editor.buffer.len();
                    let (low, high) = range.unwrap_or((1, rows));
                    if low == 0 || high > rows.max(1) {
                        return Err(ADDRESS);
                    }
                    let lines = (low..=high.min(rows)).filter_map(|row| editor.buffer.line(row));
                    Ok(lines.map(<[u8]>::to_vec).collect::<Vec<_>>())
                });
                lines.unwrap_or(Ok(Vec::new()))?
            }
        };
        let how = if to == To::Add { How::Add } else { How::New };
        let mut result = Ok(());
        let mut made = None;
        if let Some(name) = missing {
            result = Err(self.blame(&name, NOT_OPENED));
        } else if let Some(key) = self.list_key(location, true) {
            let lines = lines.iter().map(|line| &line[..]);
            result = self.fill(key, how, title, &format, lines, out);
            made = self.lists.list(key).map(|list| (key, list.id));
        }
        let detail = std::mem::take(&mut self.detail);
        self.fire_errors("QuickFixCmdPost", name, file, out)?;
        self.detail = detail;
        result?;
        match made.filter(|_| to == To::Jump && self.window_id == window) {
            Some((key, id)) => self.go_to_first(key, bang, id, out),
            None => Ok(()),
        }
    }
    /// Read the errors of a file at the start, or those of the file that errorfile names.
    pub fn first_errors(&mut self, name: &[u8], out: &mut dyn Write) -> Result<()> {
        let line = [&b"cgetfile "[..], &Self::escaped(name)].concat();
        self.command(&line, &mut std::io::empty(), out)
    }
    /// The lines that a program wrote, in the encoding that makeencoding names.
    fn lines_of_output(&self, data: Vec<u8>) -> Vec<Vec<u8>> {
        let from = super::encoding::Encoding::from_name(self.value("makeencoding"));
        let data = from.and_then(|from| from.decode(&data)).unwrap_or(data);
        let data = data.strip_suffix(b"\n").unwrap_or(&data);
        if data.is_empty() {
            return Vec::new();
        }
        let lines = data.split(|&b| b == b'\n');
        lines
            .map(|line| line.strip_suffix(b"\r").unwrap_or(line).to_vec())
            .collect()
    }

    /// :make and :grep: run a program, show what it prints, and read that.
    fn run_for_errors(
        &mut self,
        kind: &[u8],
        location: bool,
        add: bool,
        bang: bool,
        args: &[u8],
        out: &mut dyn Write,
    ) -> Result<()> {
        self.unrestricted()?;
        let makes = kind == b"make";
        let what = if makes { Make } else { Grep { add } };
        let name = Self::command_name(what, location);
        self.fire_errors("QuickFixCmdPre", name, false, out)?;
        if self.flag("autowrite") || self.flag("autowriteall") {
            self.write_all(false, out)?;
        }
        let program = self
            .value(if makes { "makeprg" } else { "grepprg" })
            .to_vec();
        // Vim's reference manual, makeprg: $* stands for the arguments, and otherwise they come
        // at the end.
        let mut command = Vec::new();
        let mut rest = &program[..];
        let mut placed = false;
        while !rest.is_empty() {
            match rest.strip_prefix(b"$*") {
                Some(tail) => {
                    command.extend(args);
                    (rest, placed) = (tail, true);
                }
                None => {
                    command.push(rest[0]);
                    rest = &rest[1..];
                }
            }
        }
        if !placed && !args.is_empty() {
            command.push(b' ');
            command.extend(args);
        }
        let ShellLine {
            script,
            names,
            shown,
        } = self.shell_line(&command, Taker::Shell)?;
        let file = self.output_file()?;
        let pipe = self.value("shellpipe").to_vec();
        let pipe = match pipe.windows(2).position(|two| two == b"%s") {
            _ if pipe.is_empty() => Vec::new(),
            Some(at) => [b" ", &pipe[..at], &file, &pipe[at + 2..]].concat(),
            None => [b" ", &pipe[..], b" ", &file].concat(),
        };
        if !self.options.script || self.capturing {
            let line = [b":!", &shown[..], &pipe, b"\n"].concat();
            out.write_all(&super::seen(&line)).map_err(|_| WRITE)?;
        }
        self.run_program(&[script, pipe].concat(), &names, out)?;
        let mut title = vec![b':'];
        title.extend(&shown);
        if !placed && args.is_empty() {
            title.push(b' ');
        }
        let format = match makes {
            true => self.value("errorformat"),
            false => self.value("grepformat"),
        };
        let format = format.to_vec();
        let window = self.window_id;
        let data = std::fs::read(path_of(&file)).unwrap_or_default();
        let _ = std::fs::remove_file(path_of(&file));
        let lines = self.lines_of_output(data);
        let Some(key) = self.list_key(location, true) else {
            return Ok(());
        };
        let how = if add { How::Add } else { How::New };
        let lines = lines.iter().map(|line| &line[..]);
        let result = self.fill(key, how, title, &format, lines, out);
        let id = self.lists.list(key).map_or(0, |list| list.id);
        let detail = std::mem::take(&mut self.detail);
        self.fire_errors("QuickFixCmdPost", name, false, out)?;
        self.detail = detail;
        result?;
        match !bang && self.window_id == window {
            true => self.go_to_first(key, false, id, out),
            false => Ok(()),
        }
    }
    /// The file that a program writes its output to. Vim's reference manual, makeef: ## is a
    /// number that makes it a new one.
    fn output_file(&mut self) -> Result<Vec<u8>> {
        let name = self.value("makeef").to_vec();
        if name.is_empty() {
            return self.scratch_name();
        }
        let name = super::files::expanded(&name);
        let Some(at) = name.windows(2).position(|two| two == b"##") else {
            return Ok(name);
        };
        let mut number = std::process::id() as usize;
        loop {
            let tried = [&name[..at], number.to_string().as_bytes(), &name[at + 2..]].concat();
            if !path_of(&tried).exists() {
                return Ok(tried);
            }
            number += 1;
        }
    }

    /// :vimgrep: Vim's reference manual, :vimgrep.
    fn search_files(
        &mut self,
        location: bool,
        add: bool,
        bang: bool,
        range: Option<(usize, usize)>,
        args: &[u8],
        out: &mut dyn Write,
    ) -> Result<()> {
        if args.is_empty() {
            return Err("Argument required");
        }
        let title = self.lists.title(Some(args));
        let window = self.window_id;
        let name = Self::command_name(Search { add }, location);
        self.fire_errors("QuickFixCmdPre", name, false, out)?;
        let (mut search, jumps, files) = self.search_wanted(args)?;
        search.most = range.map_or(usize::MAX, |range| range.1.max(1));
        let files = self.filenames(files)?;
        if files.is_empty() {
            return Err(NOTHING_NAMED);
        }
        let mut entries = Vec::new();
        let mut numbers = Numbers::default();
        let here = self.loaded();
        for file in files {
            self.checkpoint()?;
            if search.most == 0 {
                break;
            }
            self.keep_said(&super::seen(&file), out)?;
            let loaded = self
                .known_number(&mut numbers, &file)
                .filter(|own| here.contains(own));
            let found = match loaded {
                Some(own) => {
                    let found = |editor: &mut Self| editor.found_in(&mut search, &editor.buffer);
                    self.there_do(own, found).unwrap_or(Ok(Vec::new()))?
                }
                None => match std::fs::read(path_of(&file)) {
                    Ok(mut data) => {
                        self.decode(&mut data, true);
                        let data = data.strip_suffix(b"\n").unwrap_or(&data);
                        let lines = data.split(|&b| b == b'\n').map(<[u8]>::to_vec);
                        self.found_in(&mut search, &Lines(lines.collect()))?
                    }
                    Err(_) => {
                        let text = [b"Cannot open file \"", &file[..], b"\"\n"].concat();
                        out.write_all(&super::seen(&text)).map_err(|_| WRITE)?;
                        continue;
                    }
                },
            };
            if found.is_empty() {
                continue;
            }
            let number = self.number_for(&mut numbers, &file);
            entries.extend(found.into_iter().map(|mut entry| {
                entry.file = number;
                entry
            }));
        }
        let none = entries.is_empty();
        let Some(key) = self.list_key(location, true) else {
            return Ok(());
        };
        let how = if add { How::Add } else { How::New };
        self.put_entries(key, how, title, entries, out)?;
        let id = self.lists.list(key).map_or(0, |list| list.id);
        self.fire_errors("QuickFixCmdPost", name, false, out)?;
        let empty = self
            .lists
            .list(key)
            .is_none_or(|list| list.entries.is_empty());
        if none && empty {
            return Err(self.blame(&search.text, NO_MATCH));
        }
        match jumps && self.window_id == window {
            true => self.go_to_first(key, bang, id, out),
            false => Ok(()),
        }
    }
    /// The pattern of :vimgrep, whether it goes to the first match, and the names of the files.
    fn search_wanted<'a>(&mut self, args: &'a [u8]) -> Result<(Quest, bool, &'a [u8])> {
        let first = args.first().copied().unwrap_or(b' ');
        let (mut all, mut jumps, mut fuzzy) = (false, true, false);
        let (text, files) = if first.is_ascii_alphanumeric() || first == b'_' {
            let end = args.iter().position(|b| matches!(b, b' ' | b'\t'));
            args.split_at(end.unwrap_or(args.len()))
        } else {
            let end = 1 + pattern::end(&args[1..], first, self.flag("magic"));
            if args.get(end) != Some(&first) {
                return Err(BAD_PATTERN);
            }
            let mut rest = &args[end + 1..];
            while let [flag @ (b'g' | b'j' | b'f'), tail @ ..] = rest {
                match flag {
                    b'g' => all = true,
                    b'j' => jumps = false,
                    _ => fuzzy = true,
                }
                rest = tail;
            }
            (&args[1..end], rest)
        };
        let mut text = text.to_vec();
        if text.is_empty() {
            text = self.last_pattern.clone();
            if text.is_empty() {
                return Err("E35: No previous regular expression");
            }
        }
        let pattern = match fuzzy {
            true => Rc::new(self.compile_with(b"", None, true)?),
            false => Rc::new(self.compile(&text, None)?),
        };
        let search = Quest {
            pattern,
            text,
            fuzzy,
            all,
            most: usize::MAX,
        };
        let files = files.trim_ascii();
        if files.is_empty() {
            return Err(NOTHING_NAMED);
        }
        Ok((search, jumps, files))
    }
    fn found_in(&self, search: &mut Quest, text: &dyn Source) -> Result<Vec<Entry>> {
        let mut entries = Vec::new();
        let mut row = 1;
        while let Some(line) = text.line(row) {
            if row % 1024 == 0 {
                self.checkpoint()?;
            }
            let mut col = 0;
            while search.most > 0 {
                let mut end = Place { row: 0, col: 0 };
                let mut start = Place { row, col: 0 };
                if search.fuzzy {
                    let rest = line.get(col..).unwrap_or_default();
                    let Some(at) = super::fuzzy::first_place(rest, &search.text) else {
                        break;
                    };
                    start.col = col + at.0;
                    col = start.col + at.1.max(1);
                } else {
                    let Some(found) = search.pattern.find(text, row, col)? else {
                        break;
                    };
                    (start, end) = (found.from(), found.to());
                    col = match end.row == row {
                        true => end.col.max(start.col + 1),
                        false => usize::MAX,
                    };
                }
                let own = text.line(start.row).unwrap_or(line);
                entries.push(Entry {
                    file: 0,
                    line: start.row as i64,
                    end_line: end.row as i64,
                    col: i32::try_from(start.col + 1).unwrap_or(i32::MAX),
                    end_col: match end.row {
                        0 => 0,
                        _ => i32::try_from(end.col + 1).unwrap_or(i32::MAX),
                    },
                    on_screen: false,
                    number: 0,
                    kind: 0,
                    pattern: Vec::new(),
                    module: Vec::new(),
                    text: super::builtin::of_line(own),
                    valid: true,
                    data: None,
                });
                search.most -= 1;
                if !search.all || col > line.len() {
                    break;
                }
            }
            if search.most == 0 {
                break;
            }
            row += 1;
        }
        Ok(entries)
    }

    /// :helpgrep: search the files of the help.
    fn search_help(&mut self, location: bool, args: &[u8], out: &mut dyn Write) -> Result<()> {
        if args.is_empty() {
            return Err("Argument required");
        }
        let title = self.lists.title(Some(args));
        let name = Self::command_name(SearchHelp, location);
        self.fire_errors("QuickFixCmdPre", name, false, out)?;
        let (text, language) = match args {
            [text @ .., b'@', a, b] if a.is_ascii_alphabetic() && b.is_ascii_alphabetic() => {
                (text, Some([*a, *b].to_ascii_lowercase()))
            }
            text => (text, None),
        };
        let mut search = Quest {
            pattern: Rc::new(self.compile(text, None)?),
            text: text.to_vec(),
            fuzzy: false,
            all: false,
            most: usize::MAX,
        };
        let mut entries = Vec::new();
        let mut numbers = Numbers::default();
        for name in self.help_texts(language.as_ref().map(|language| &language[..])) {
            self.checkpoint()?;
            let data = match self.own_help(&name) {
                Some(text) => text.as_bytes().to_vec(),
                None => std::fs::read(path_of(&name)).unwrap_or_default(),
            };
            let lines = data.split(|&b| b == b'\n').map(<[u8]>::to_vec);
            let found = self.found_in(&mut search, &Lines(lines.collect()))?;
            if found.is_empty() {
                continue;
            }
            let number = self.number_for(&mut numbers, &name);
            entries.extend(found.into_iter().map(|mut entry| {
                (entry.file, entry.kind) = (number, HELP);
                entry
            }));
        }
        let none = entries.is_empty();
        let Some(key) = self.list_key(location, true) else {
            return Ok(());
        };
        self.put_entries(key, How::New, title, entries, out)?;
        let id = self.lists.list(key).map_or(0, |list| list.id);
        self.fire_errors("QuickFixCmdPost", name, false, out)?;
        if none {
            return Err(self.blame(text, NO_MATCH));
        }
        self.go_to_first(key, false, id, out)
    }
    /// :ltag: the definitions of a name become the location list.
    fn list_definitions(&mut self, args: &[u8], bang: bool, out: &mut dyn Write) -> Result<()> {
        let (name, all, ..) = self.definitions_of(args)?;
        let title = [b"ltag ", &name[..]].concat();
        let mut entries = Vec::new();
        let mut numbers = Numbers::default();
        for one in all.iter() {
            let file = self.number_for(&mut numbers, &one.path);
            let (line, pattern) = one.place();
            entries.push(Entry {
                file,
                line: line.map_or(0, |line| line as i64),
                end_line: 0,
                col: 0,
                end_col: 0,
                on_screen: false,
                number: 0,
                kind: 0,
                pattern,
                module: Vec::new(),
                text: name.strip_prefix(b"/").unwrap_or(&name).to_vec(),
                valid: true,
                data: None,
            });
        }
        let Some(key) = self.list_key(true, true) else {
            return Ok(());
        };
        self.put_entries(key, How::New, title, entries, out)?;
        self.go_to_definition(&name, all, None, 1, bang, out)
    }

    #[allow(clippy::too_many_arguments)]
    fn at_each_entry(
        &mut self,
        location: bool,
        files: bool,
        bang: bool,
        range: Option<(usize, usize)>,
        args: &[u8],
        input: &mut Input<'_>,
        out: &mut dyn Write,
    ) -> Result<()> {
        if args.is_empty() {
            return Err("Argument required");
        }
        let key = self.list_key(location, false);
        let Some((key, list)) = key.and_then(|key| Some((key, self.lists.list(key)?))) else {
            return Ok(());
        };
        let all = places(&list.entries, files);
        let (Some(&first), Some(&last)) = (all.first(), all.last()) else {
            return Ok(());
        };
        let range = match range {
            None => (first, last),
            Some((_, high)) if high > all.len() => return Err(ADDRESS),
            Some((low, high)) => (all[low.max(1) - 1], all[high.max(1) - 1]),
        };
        let each = super::buffers::Each {
            list: Some(super::buffers::List::Entries { key, files }),
            begun: false,
            pages: false,
            range,
            how: Leaving {
                hide: bang || self.flag("hidden"),
                anyway: bang,
                ..Leaving::default()
            },
            command: args.to_vec(),
        };
        self.in_each(each, input, out)
    }
    /// The next entry where :cdo or :cfdo runs its command, from 0.
    pub(crate) fn next_place(&self, key: usize, files: bool, after: usize) -> Option<usize> {
        let list = self.lists.list(key)?;
        places(&list.entries, files)
            .into_iter()
            .find(|at| *at > after)
    }

    /// The window of this page that shows a list, and the one whose list it is.
    pub(crate) fn windows_of_list(
        &mut self,
        key: usize,
        out: &mut dyn Write,
    ) -> Result<(Option<usize>, Option<usize>)> {
        let shapes = self.windows_now(out)?;
        let page = shapes.iter().find(|shape| shape.current).map(|s| s.page);
        let file = self.lists.stacks.get(&key).and_then(|stack| stack.buffer);
        let mut here = shapes.iter().filter(|shape| Some(shape.page) == page);
        let shows = here.find(|shape| Some(shape.file) == file).map(|s| s.id);
        let own = |shape: &&Shape| {
            Some(shape.file) != file
                && key != QUICKFIX
                && self.lists.of_window.get(&shape.id) == Some(&key)
        };
        Ok((shows, shapes.iter().find(own).map(|shape| shape.id)))
    }
    fn turn_window(
        &mut self,
        what: Errors,
        location: bool,
        height: Option<usize>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let key = self.list_key(location, false);
        let known = key.filter(|key| !location || self.lists.list(*key).is_some());
        let Some(key) = known else {
            return match what {
                Close => Ok(()),
                _ => Err(NO_LOCATIONS),
            };
        };
        let shown = self.windows_of_list(key, out)?.0;
        let errors = self.lists.list(key).is_some_and(|list| list.has_errors());
        match what {
            Window if !errors && shown.is_none() => Ok(()),
            Close | Window if what == Close || !errors => match shown {
                Some(window) => self.close_list_window(window, out),
                None => Ok(()),
            },
            Bottom => {
                let Some(window) = shown else { return Ok(()) };
                let shapes = self.windows_now(out)?;
                let Some(shape) = shapes.into_iter().find(|shape| shape.id == window) else {
                    return Ok(());
                };
                self.in_window_do(&shape, out, |editor, _| {
                    editor.arrive_at((editor.buffer.len().max(1), 0));
                    Ok(())
                })
            }
            _ => self.open_list_window(key, shown, height, out),
        }
    }
    fn close_list_window(&mut self, window: usize, out: &mut dyn Write) -> Result<()> {
        let (force, hide) = (false, false);
        let command = match window == self.window_id {
            true => WindowCommand::Close { force, hide },
            false => WindowCommand::Shut {
                id: window,
                force,
                hide,
            },
        };
        self.window_command(command, out).map(drop)
    }
    fn open_list_window(
        &mut self,
        key: usize,
        shown: Option<usize>,
        height: Option<usize>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let (side, across) = self.shape;
        let from = self.window_id;
        if let Some(window) = shown {
            self.window_command(WindowCommand::Enter(window), out)?;
            if let Some(height) = height {
                let resize = WindowCommand::Resize {
                    across,
                    size: Size::Exactly(height),
                    window: None,
                };
                self.window_command(resize, out)?;
            }
            return Ok(());
        }
        let side = match side {
            Side::Usual if key == QUICKFIX && !across => {
                // Vim's reference manual, quickfix-window: below the last window.
                let last = self.windows.max(1);
                if self.window != last {
                    self.window_command(WindowCommand::Go(last), out)?;
                }
                Side::After
            }
            Side::Usual => Side::After,
            side => side,
        };
        let size = height.or((!across).then_some(HEIGHT));
        self.window_command(WindowCommand::Split { across, side, size }, out)?;
        let made = self.split;
        if self.window_id != made {
            return Err(ELSEWHERE);
        }
        self.window_command(WindowCommand::Before(from), out)?;
        match key {
            QUICKFIX => drop(self.lists.of_window.remove(&made)),
            key => drop(self.lists.of_window.insert(made, key)),
        }
        let how = Leaving {
            hide: true,
            anyway: true,
            ..Leaving::default()
        };
        let known = self.lists.stacks.get(&key).and_then(|stack| stack.buffer);
        let known = known.filter(|file| self.name_of(*file).is_some());
        let file = match known {
            Some(file) => {
                self.go_to_buffer(file, how, out)?;
                file
            }
            None => {
                let last = self.last_number;
                let file = self.new_text_here(how, out)?;
                if file <= last {
                    return Err(TAKEN);
                }
                self.lists.stacks.entry(key).or_default().buffer = Some(file);
                file
            }
        };
        let made = Made { file, window: made };
        self.in_made(made, out, |editor, out| {
            editor.unlisted = false;
            let options = b"buftype=quickfix bufhidden=hide noswapfile nodiff foldmethod=manual";
            editor.set_options(Scope::Local, options, out)
        })?;
        // That one goes with the window alone, which can be gone by now.
        let shape = self.window_of_made(made, out)?;
        if let Some(shape) = shape.filter(|_| !across) {
            self.in_window_do(&shape, out, |editor, out| {
                editor.set_options(Scope::Local, b"winfixheight", out)
            })?;
        }
        self.show_list(key, None, out)?;
        let at = self.lists.list(key).map_or(0, |list| list.at);
        if (self.number, self.window_id) == (made.file, made.window) {
            self.arrive_at((at + 1, 0));
        }
        self.note.clear();
        Ok(())
    }

    /// Bring the file that shows a list up to date, from an entry on or all of it.
    pub(crate) fn show_list(
        &mut self,
        key: usize,
        from: Option<usize>,
        out: &mut dyn Write,
    ) -> Result<()> {
        let file = self.lists.stacks.get(&key).and_then(|stack| stack.buffer);
        let Some(file) = file.filter(|file| self.loaded().contains(file)) else {
            return Ok(());
        };
        self.title_list(key, out)?;
        let lines = self.lines_of_list(key, from.unwrap_or(0), out)?;
        self.write_list(file, lines, from);
        if from.is_some() {
            return Ok(());
        }
        // Vim's reference manual, quickfix-window: these two events come when it was filled.
        let run = |editor: &mut Self| {
            editor.set_options(Scope::Local, b"modifiable", out)?;
            editor.set_options(Scope::Local, b"filetype=qf nomodifiable", out)?;
            editor.fire("BufReadPost", b"quickfix", out)?;
            editor.fire("BufWinEnter", b"quickfix", out)
        };
        self.there_do(file, run).unwrap_or(Ok(()))
    }
    /// Let the windows that show a list have its title.
    pub(crate) fn title_list(&mut self, key: usize, out: &mut dyn Write) -> Result<()> {
        let file = self.lists.stacks.get(&key).and_then(|stack| stack.buffer);
        let Some(file) = file else { return Ok(()) };
        let title = self.lists.list(key).map(|list| list.title.clone());
        for shape in self.windows_now(out)? {
            if shape.file == file {
                let scope = self.scope_of(b'w', shape.id);
                let mut items = scope.items.borrow_mut();
                match &title {
                    Some(title) => {
                        items.insert(b"quickfix_title".to_vec(), Value::Text(title.clone()))
                    }
                    None => items.remove(&b"quickfix_title"[..]),
                };
            }
        }
        Ok(())
    }
    /// The windows that show a list put their cursor on the current entry.
    fn mark_entry(&mut self, key: usize, out: &mut dyn Write) -> Result<()> {
        let file = self.lists.stacks.get(&key).and_then(|stack| stack.buffer);
        let Some(file) = file.filter(|file| self.elsewhere.contains(file) || *file == self.number)
        else {
            return Ok(());
        };
        let row = self.lists.list(key).map_or(0, |list| list.at) + 1;
        for shape in self.windows_now(out)? {
            if shape.file == file {
                let went = self.went;
                self.in_window_do(&shape, out, |editor, _| {
                    editor.arrive_at((row.min(editor.buffer.len().max(1)), 0));
                    Ok(())
                })?;
                if !shape.current {
                    self.went = went;
                }
            }
        }
        Ok(())
    }
    /// What the window says of each entry from one on: Vim's reference manual,
    /// quickfix-window-function.
    fn lines_of_list(
        &mut self,
        key: usize,
        from: usize,
        out: &mut dyn Write,
    ) -> Result<Vec<Vec<u8>>> {
        let Some(list) = self.lists.list(key) else {
            return Ok(Vec::new());
        };
        let (id, count, says) = (list.id, list.entries.len(), list.says.clone());
        let mut own = Vec::new();
        if count > from && (says.is_some() || self.asks("quickfixtextfunc")) {
            let window = match key {
                QUICKFIX => 0,
                key => self.windows_of_list(key, out)?.1.unwrap_or(0),
            };
            let about = dictionary([
                ("quickfix", Value::from(key == QUICKFIX)),
                ("winid", Value::from(window)),
                ("id", Value::from(id)),
                ("start_idx", Value::from(from + 1)),
                ("end_idx", Value::from(count)),
            ]);
            let said = match says {
                Some(says) => self.call_value(&says, vec![about], out),
                None => self.call_option("quickfixtextfunc", vec![about], out),
            };
            if let Value::List(lines) = said? {
                let lines = lines.items.borrow();
                own = lines
                    .iter()
                    .map(|line| line.text().unwrap_or_default())
                    .collect();
            }
        }
        let Some(list) = self.lists.list(key) else {
            return Ok(Vec::new());
        };
        let mut lines = Vec::with_capacity(count.saturating_sub(from));
        let mut own = own.into_iter();
        for entry in list.entries.iter().skip(from) {
            if let Some(line) = own.next().filter(|line: &Vec<u8>| !line.is_empty()) {
                lines.push(line);
                continue;
            }
            let mut line = match entry.module.is_empty() {
                true => self.name_of(entry.file).unwrap_or_default().to_vec(),
                false => entry.module.clone(),
            };
            line.push(b'|');
            if entry.line > 0 {
                line.extend(place_of(entry).bytes());
                line.extend(kind_of(entry).bytes());
            } else if !entry.pattern.is_empty() {
                line.extend(on_one_line(&entry.pattern));
            }
            line.extend(b"| ");
            line.extend(text_of(entry));
            lines.push(line);
        }
        Ok(lines)
    }
}

/// The entries that name a place, or the first one of those of each file in turn.
fn places(entries: &[Entry], files: bool) -> Vec<usize> {
    let mut last = 0;
    let valid = entries.iter().enumerate().filter(|(_, entry)| entry.valid);
    let own = valid.filter(|(_, entry)| {
        let other = entry.file != std::mem::replace(&mut last, entry.file);
        !files || other
    });
    own.map(|(at, _)| at).collect()
}
