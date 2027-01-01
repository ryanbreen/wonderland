//! The screen, the keys, and the questions on the last lines.
use super::{
    editor::{room, Editor, Progress, Search},
    region, view,
    view::{Look, Row},
};
use bu_screen::{Decoder, Input, InputMode, Key, Prompt, Screen, Terminal};
use std::{
    ffi::OsStr,
    fs::File,
    io,
    os::{fd::AsFd, unix::ffi::OsStrExt},
    path::Path,
    time::{Duration, Instant},
};

/// The bytes that hexadecimal digits stand for, which can have blanks between them.
fn digits(s: &[u8]) -> Result<Vec<u8>, &'static str> {
    let digits: Option<Vec<u32>> = s
        .iter()
        .filter(|&&c| c != b' ')
        .map(|&c| char::from(c).to_digit(16))
        .collect();
    let digits = digits.ok_or("Invalid hexa string")?;
    if !digits.len().is_multiple_of(2) {
        return Err("Must be an even number of chars");
    }
    let pairs = digits.chunks_exact(2);
    Ok(pairs.map(|pair| (pair[0] << 4 | pair[1]) as u8).collect())
}
/// The bytes to fill a region with. One digit alone is a byte too.
fn filling(s: &[u8], ascii: bool) -> Result<Vec<u8>, &'static str> {
    match s {
        _ if ascii => Ok(s.to_vec()),
        [digit] => digits(&[b'0', *digit]),
        _ => digits(s).map_err(|_| "Invalid hexa string"),
    }
}
/// A position in hexadecimal, with or without 0x.
fn position(text: &[u8]) -> Option<u64> {
    let text = std::str::from_utf8(text).ok()?.trim();
    let digits = text.strip_prefix("0x").or(text.strip_prefix("0X"));
    let digits = digits.unwrap_or(text);
    if !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    u64::from_str_radix(digits, 16).ok()
}
/// A sector by its number, which is decimal unless it starts with 0x.
fn sector(text: &[u8]) -> Option<u64> {
    let text = std::str::from_utf8(text).ok()?.trim();
    let number = match text.strip_prefix("0x").or(text.strip_prefix("0X")) {
        Some(digits) => u64::from_str_radix(digits, 16),
        None => text.parse(),
    };
    number.ok()?.checked_mul(SECTOR)
}
const SECTOR: u64 = 512;
/// A region that is copied or filled is in memory, so it can be no larger than this.
const MOST: u64 = 256 << 20;
/// How many times an arrow after Escape moves.
const TIMES: usize = 4;

/// What waits for an answer about the edits that are not saved.
#[derive(Clone, Copy)]
enum After {
    Quit,
    Search(bool),
    Open,
}
enum Dialog {
    Search(bool, bool, Prompt),
    Fill(Prompt),
    Goto(Prompt),
    Sector(Prompt),
    Save(After),
    Cut,
    Open(Prompt),
    Write(Prompt),
    Overwrite(Vec<u8>),
    /// The first line of the list that is on the screen.
    Help(usize),
    Notice(String),
}
fn notice(text: &str) -> Option<Dialog> {
    Some(Dialog::Notice(text.into()))
}
fn failed(what: &str, e: &io::Error) -> Option<Dialog> {
    Some(Dialog::Notice(format!(
        "{what} failed: {}",
        bu_diag::file_error(e)
    )))
}
impl Dialog {
    /// The line that is typed, if this asks for one.
    fn prompt(&mut self) -> Option<&mut Prompt> {
        match self {
            Dialog::Search(_, _, prompt)
            | Dialog::Fill(prompt)
            | Dialog::Goto(prompt)
            | Dialog::Sector(prompt)
            | Dialog::Open(prompt)
            | Dialog::Write(prompt) => Some(prompt),
            _ => None,
        }
    }
    /// The question, and what is typed so far.
    fn text(&self, ascii: bool) -> (&str, Vec<u8>) {
        let (text, prompt) = match self {
            Dialog::Search(_, true, prompt) => ("Ascii string to search: ", prompt),
            Dialog::Search(_, false, prompt) => ("Hexa string to search: ", prompt),
            Dialog::Fill(prompt) if ascii => ("Ascii string to fill with: ", prompt),
            Dialog::Fill(prompt) => ("Hexa string to fill with: ", prompt),
            Dialog::Goto(prompt) => ("New position ? ", prompt),
            Dialog::Sector(prompt) => ("New sector ? ", prompt),
            Dialog::Open(prompt) | Dialog::Write(prompt) => ("File name: ", prompt),
            Dialog::Save(_) => return ("Save changes (Yes/No/Cancel) ?", vec![]),
            Dialog::Cut => return ("Really truncate here? (y/N)", vec![]),
            Dialog::Overwrite(_) => return ("Overwrite it (Yes/No)", vec![]),
            Dialog::Notice(text) => return (text, vec![]),
            Dialog::Help(_) => return ("", vec![]),
        };
        let mut line = match self {
            Dialog::Goto(_) => b"0x".to_vec(),
            _ => vec![],
        };
        line.extend(prompt.line().iter().filter(|c| !c.is_ascii_control()));
        (text, line)
    }
}
/// Put a question in the middle of a row, and return its line and where the cursor is then.
fn center(text: &str, typed: &[u8], cols: usize) -> (Vec<u8>, usize) {
    let left = cols.saturating_sub(text.len()) / 2;
    let left = left.min(cols.saturating_sub(text.len() + typed.len() + 1));
    let mut line = vec![b' '; left];
    line.extend(text.bytes().chain(typed.iter().copied()));
    // The end of a long line is what is typed now.
    line.drain(..(line.len() + 1).saturating_sub(cols));
    let end = line.len() + 1;
    (line, end)
}
/// The keys, for F1.
const HELP: &[&str] = &[
    "Arrows, ^F ^B ^N ^P   move, four times after Esc or with Ctrl",
    "Home, ^A   End, ^E    go to the start or the end of the row",
    "Page Up, Esc V, F5    go back a page",
    "Page Down, ^V, F6     go on by a page",
    "<   >                 go to the start or the end of the file",
    "Enter, ^G, F4         go to a position, and with -s Enter to a sector",
    "/, ^S   ^R            search forward or backward, Tab changes the format",
    "Esc L                 show the page from the cursor on",
    "Tab, ^T               change between hexadecimal and text",
    "^Q                    enter the next key as a byte of the text",
    "Backspace             undo the byte before, four of them after Esc",
    "^U                    undo everything that is not saved",
    "^Space, F9            set the mark, or take it away",
    "Esc W, Delete, F7     copy from the mark to the cursor",
    "^Y, Insert, F8        paste over the bytes from the cursor on",
    "Esc I, F12            fill from the mark to the cursor",
    "Esc Y, F11            write what was copied to a file",
    "Esc T                 end the file here, at once",
    "F2, ^W                save",
    "F3, ^O                open another file",
    "^L                    draw the screen again",
    "F10, ^X   ^C          quit, and with ^C without saving",
];
/// A prompt that holds a line.
fn holding(line: &[u8]) -> Prompt {
    let mut prompt = Prompt::default();
    for &b in line {
        prompt.edit(Key::Byte(b));
    }
    prompt
}
const DEVICE_END: &str = "end of device";

/// What the options and the operand ask for.
pub(super) struct Options {
    pub(super) length: Option<usize>,
    pub(super) sector: bool,
    pub(super) color: bool,
}
/// An open file, and whether it can only be read.
pub(super) fn open(path: &OsStr) -> io::Result<(File, bool)> {
    match File::options().read(true).write(true).open(path) {
        Ok(file) => Ok((file, false)),
        Err(_) => Ok((File::open(path)?, true)),
    }
}
pub(super) struct Session {
    options: Options,
    ed: Editor,
    path: Vec<u8>,
    readonly: bool,
    /// The first byte on the screen.
    base: u64,
    mark: Option<u64>,
    copied: Vec<u8>,
    dialog: Option<Dialog>,
    search: Option<Search>,
    /// The last answers for hexadecimal digits and for text, to search and to fill.
    sought: [Vec<u8>; 2],
    filled: [Vec<u8>; 2],
    /// The file before this one, and the last name to write.
    opened: Vec<u8>,
    written: Vec<u8>,
    /// Whether the next key is a byte, and whether it follows Escape.
    quote: bool,
    meta: bool,
}
/// The terminal as the last look at it found it.
struct Sizes {
    rows: usize,
    cols: usize,
    row: Row,
    /// The rows with bytes.
    shown: usize,
}
impl Sizes {
    fn line(&self) -> u64 {
        self.row.width as u64
    }
    fn page(&self) -> u64 {
        self.line() * self.shown as u64
    }
}
enum Next {
    Go,
    Quit,
}
impl Session {
    pub(super) fn new(
        options: Options,
        file: File,
        path: &OsStr,
        readonly: bool,
    ) -> io::Result<Self> {
        Ok(Self {
            options,
            ed: Editor::new(file)?,
            path: path.as_bytes().to_vec(),
            readonly,
            base: 0,
            mark: None,
            copied: vec![],
            dialog: None,
            search: None,
            sought: Default::default(),
            filled: Default::default(),
            opened: vec![],
            written: vec![],
            quote: false,
            meta: false,
        })
    }
    /// The bytes in a row for this terminal. A length that was asked for and does not fit is
    /// an error at the start only.
    fn sizes(&self, tty: &Terminal, first: bool) -> io::Result<Sizes> {
        let (mut rows, mut cols) = tty.window();
        if rows < 3 || cols < 20 || rows * cols > 4_194_304 {
            if first {
                return Err(io::Error::other("terminal size out of range"));
            }
            (rows, cols) = (rows.clamp(3, 2048), cols.clamp(20, 2048));
        }
        let last = self.ed.size().unwrap_or(self.ed.pos).saturating_sub(1);
        let room = cols.saturating_sub(view::offset_digits(last) - 8);
        let sector = Row {
            width: 16,
            group: 8,
        };
        if self.options.sector && (sector.columns() <= room || first) {
            if sector.columns() > room {
                return Err(io::Error::other("the terminal is too narrow for --sector"));
            }
            // A page is a part of a sector, or some whole ones.
            let shown = 1 << (rows - 1).ilog2();
            let row = sector;
            return Ok(Sizes {
                rows,
                cols,
                row,
                shown,
            });
        }
        let row = |width| Row { width, group: 4 };
        // As many groups of four as fit.
        let fits = (1..=cols / 16).map(|n| row(4 * n));
        let most = fits
            .take_while(|row| row.columns() <= room)
            .last()
            .unwrap_or(row(1));
        let mut row = self.options.length.map_or(most, row);
        if row.columns() > room {
            if first {
                let text = "term is too small (width) for selected line length";
                return Err(io::Error::other(text));
            }
            row = most;
        }
        let shown = rows - 1;
        Ok(Sizes {
            rows,
            cols,
            row,
            shown,
        })
    }
    /// Move the lines no more than the cursor needs.
    fn scroll(&mut self, sizes: &Sizes) {
        let (line, page) = (sizes.line(), sizes.page());
        if self.options.sector {
            self.base = self.ed.pos / page * page;
            return;
        }
        let mut skip = self.base % line;
        if self.ed.pos < skip {
            (self.base, skip) = (0, 0);
        }
        let here = skip + (self.ed.pos - skip) / line * line;
        self.base = self.base.min(here).max((here + line).saturating_sub(page));
    }
    fn status(&self, sizes: &Sizes) -> Vec<u8> {
        let state = if self.readonly {
            "-%%"
        } else if !self.ed.modified() {
            "---"
        } else {
            "-**"
        };
        let name = self.path.rsplit(|&b| b == b'/').next().unwrap_or_default();
        let name = name.iter().copied().filter(|c| !c.is_ascii_control());
        let pos = self.ed.pos;
        let mut status = format!("{state}  ").into_bytes();
        status.extend(name.take(sizes.cols.saturating_sub(30).max(8)));
        status.extend(format!("       --0x{pos:X}").bytes());
        let mut part = 0;
        if let Some(size) = self.ed.size() {
            // The original rounds down in a file of less than 200 bytes.
            let half = if size < 200 { 0 } else { u128::from(size) / 2 };
            part = (100 * u128::from(pos) + half) / u128::from(size.max(1));
            status.extend(format!("/0x{size:X}").bytes());
        }
        status.extend(format!("--{part}%").bytes());
        if self.options.sector {
            status.extend(format!("--sector {}", pos / SECTOR).bytes());
        }
        status.resize(status.len().max(sizes.row.columns()), b'-');
        status.truncate(sizes.cols);
        status
    }
    /// Put the question over the lines, and return where the cursor is then.
    fn ask(&self, sizes: &Sizes, lines: &mut [Vec<u8>]) -> Option<(usize, usize)> {
        let dialog = self.dialog.as_ref()?;
        // The row in the middle of those with bytes.
        let half = sizes.shown / 2 + 1;
        if let Dialog::Help(top) = dialog {
            let mut help = HELP[*top..].iter().map(|line| line.as_bytes());
            for line in &mut lines[..sizes.rows - 1] {
                *line = help.next().unwrap_or_default().to_vec();
                line.truncate(sizes.cols);
            }
            lines[sizes.rows - 1] = b"(press any key)".to_vec();
            return Some((sizes.rows, 16));
        }
        let mut texts = vec![dialog.text(self.ed.ascii)];
        if let Dialog::Notice(_) = dialog {
            texts.push(("(press any key)", vec![]));
        }
        if let Dialog::Overwrite(_) = dialog {
            texts.insert(0, ("File exists", vec![]));
        }
        // Blank lines are around it if there is room.
        let first = half - texts.len();
        let mut col = 1;
        for line in &mut lines[first.saturating_sub(1)..=half] {
            line.clear()
        }
        for (i, (text, typed)) in texts.into_iter().enumerate() {
            (lines[first + i], col) = center(text, &typed, sizes.cols);
        }
        Some((half, col))
    }
    fn say(&mut self, text: &str) {
        self.dialog = notice(text)
    }
    /// Change the byte here and move past it, to the same digit.
    fn enter(&mut self, b: u8) {
        match self.ed.put(b) {
            Ok(true) => self.ed.pos += 1,
            Ok(false) => self.say(DEVICE_END),
            Err(e) => self.dialog = failed("Read", &e),
        }
    }
    /// Change the digit here.
    fn digit(&mut self, n: u8) {
        let byte = match self.ed.bytes(self.ed.pos, 1) {
            Ok(bytes) => bytes.first().copied().unwrap_or(0),
            Err(e) => return self.dialog = failed("Read", &e),
        };
        if self.ed.low {
            self.enter((byte & 240) | n);
            self.ed.low = self.dialog.is_some()
        } else {
            match self.ed.put((byte & 15) | (n << 4)) {
                Ok(true) => self.ed.low = true,
                Ok(false) => self.say(DEVICE_END),
                Err(e) => self.dialog = failed("Read", &e),
            }
        }
    }
    /// The region from the mark to the cursor, with both ends, up to the end of the file.
    fn region(&self) -> Option<(u64, u64)> {
        let (a, b) = (self.mark?.min(self.ed.pos), self.mark?.max(self.ed.pos));
        let end = self.ed.size().unwrap_or(u64::MAX);
        (a < end).then(|| (a, (b - a + 1).min(end - a)))
    }
    fn copy(&mut self) {
        match self.region() {
            None => self.say("Nothing to copy"),
            Some((_, count)) if count > MOST => self.say("The region is too large to copy"),
            Some((at, count)) => match self.ed.copy(at, count) {
                Ok(bytes) => (self.copied, self.mark) = (bytes, None),
                Err(e) => self.dialog = failed("Read", &e),
            },
        }
    }
    fn put_all(&mut self, bytes: &[u8]) {
        match self.ed.put_all(bytes) {
            Ok(true) => (),
            Ok(false) => self.say(DEVICE_END),
            Err(e) => self.dialog = failed("Read", &e),
        }
    }
    fn paste(&mut self) {
        if self.copied.is_empty() {
            return self.say("Nothing to paste");
        }
        let bytes = std::mem::take(&mut self.copied);
        self.put_all(&bytes);
        self.copied = bytes;
    }
    fn fill(&mut self, line: Vec<u8>) {
        let bytes = filling(&line, self.ed.ascii);
        self.filled[usize::from(self.ed.ascii)] = line;
        let (bytes, (at, count)) = match (bytes, self.region()) {
            (Err(message), _) => return self.say(message),
            (Ok(bytes), Some(region)) if !bytes.is_empty() => (bytes, region),
            _ => return,
        };
        let mut new = match room(count as usize) {
            Ok(new) => new,
            Err(e) => return self.dialog = failed("Fill", &e),
        };
        new.extend(bytes.into_iter().cycle().take(count as usize));
        let pos = std::mem::replace(&mut self.ed.pos, at);
        self.put_all(&new);
        self.ed.pos = pos;
    }
    fn cut(&mut self) {
        match self.ed.cut() {
            Ok(true) => (),
            Ok(false) => self.say("This is not a regular file"),
            Err(e) => self.dialog = failed("Truncate", &e),
        }
        self.mark = self.mark.map(|mark| mark.min(self.ed.pos));
    }
    fn open(&mut self, name: Vec<u8>) {
        if name.is_empty() {
            return;
        }
        let path = OsStr::from_bytes(&name);
        let opened = open(path).and_then(|(file, readonly)| Ok((Editor::new(file)?, readonly)));
        match opened {
            Ok((ed, readonly)) => {
                let ascii = self.ed.ascii;
                (self.ed, self.readonly) = (ed, readonly);
                self.opened = std::mem::replace(&mut self.path, name);
                (self.base, self.mark, self.ed.ascii) = (0, None, ascii);
            }
            Err(e) => self.say(&bu_diag::file_error(&e)),
        }
    }
    fn write(&mut self, name: &[u8]) {
        let path = Path::new(OsStr::from_bytes(name));
        if let Err(e) = region::write(path, &self.copied, self.ed.file()) {
            self.say(&bu_diag::file_error(&e))
        }
    }
    fn save(&mut self) -> bool {
        match self.ed.save() {
            Ok(()) => return true,
            Err(e) => self.dialog = failed("Save", &e),
        }
        false
    }
    /// Go on with what waited for an answer about the edits.
    fn proceed(&mut self, after: After) -> Next {
        self.dialog = Some(match after {
            After::Quit => return Next::Quit,
            After::Search(reverse) => {
                let ascii = self.ed.ascii;
                let line = &self.sought[usize::from(ascii)];
                Dialog::Search(reverse, ascii, holding(line))
            }
            After::Open => Dialog::Open(holding(&self.opened)),
        });
        Next::Go
    }
    fn unless_modified(&mut self, after: After) -> Next {
        if !self.ed.modified() {
            return self.proceed(after);
        }
        self.dialog = Some(Dialog::Save(after));
        Next::Go
    }
    /// Search for a moment, and keep the search if it has further to go.
    fn advance(&mut self, mut search: Search) {
        let start = Instant::now();
        loop {
            match self.ed.find(&mut search) {
                Ok(Progress::Found) => return self.dialog = None,
                Ok(Progress::Missing) => return self.say("not found"),
                Ok(Progress::Unfinished) if start.elapsed() < Duration::from_millis(100) => (),
                Ok(Progress::Unfinished) => {
                    self.search = Some(search);
                    return self.say("searching, press any key to stop");
                }
                Err(e) => return self.dialog = failed("Read", &e),
            }
        }
    }
    /// Take a key for a question. Escape and other keys that do not answer it end it.
    fn answer(&mut self, mut dialog: Dialog, key: Key, sizes: &Sizes) -> Next {
        if let (Dialog::Search(_, ascii, _), Key::Byte(9)) = (&mut dialog, &key) {
            *ascii = !*ascii;
            self.dialog = Some(dialog);
            return Next::Go;
        }
        if let Some(prompt) = dialog.prompt() {
            if key == Key::Escape {
                return Next::Go;
            }
            match prompt.edit(key) {
                Some(line) => self.take(dialog, line),
                None => self.dialog = Some(dialog),
            }
            return Next::Go;
        }
        match dialog {
            Dialog::Save(after) => {
                match key {
                    Key::Byte(b'y' | b'Y') if self.save() => (),
                    Key::Byte(b'n' | b'N') => (),
                    _ => return Next::Go,
                }
                return self.proceed(after);
            }
            Dialog::Cut if matches!(key, Key::Byte(b'y' | b'Y')) => self.cut(),
            Dialog::Overwrite(name) if matches!(key, Key::Byte(b'y' | b'Y')) => self.write(&name),
            Dialog::Help(top) => {
                let next = top + sizes.rows - 1;
                self.dialog = (next < HELP.len()).then_some(Dialog::Help(next));
            }
            _ => (),
        }
        Next::Go
    }
    /// Act on a line that is entered.
    fn take(&mut self, dialog: Dialog, line: Vec<u8>) {
        match dialog {
            Dialog::Search(reverse, ascii, _) => {
                let needle = if ascii {
                    Ok(line.clone())
                } else {
                    digits(&line)
                };
                self.sought[usize::from(ascii)] = line;
                match needle {
                    Ok(needle) if needle.is_empty() => (),
                    Ok(needle) => self.advance(self.ed.search(needle, reverse)),
                    Err(message) => self.say(message),
                }
            }
            Dialog::Fill(_) => self.fill(line),
            Dialog::Goto(_) | Dialog::Sector(_) => {
                let (at, what) = match dialog {
                    Dialog::Goto(_) => (position(&line), "Invalid position!"),
                    _ => (sector(&line), "Invalid sector!"),
                };
                match at {
                    Some(at) if at <= self.ed.size().unwrap_or(i64::MAX as u64) => self.ed.go(at),
                    _ => self.say(what),
                }
            }
            Dialog::Open(_) => self.open(line),
            _ if line.is_empty() => (),
            _ => {
                self.written.clone_from(&line);
                if Path::new(OsStr::from_bytes(&line)).exists() {
                    self.dialog = Some(Dialog::Overwrite(line))
                } else {
                    self.write(&line)
                }
            }
        }
    }
    fn up(&mut self, sizes: &Sizes) {
        let skip = self.base.min(self.ed.pos);
        if self.ed.pos < sizes.line() && skip > 0 && !self.options.sector {
            // The first row that starts at the cursor is less than a row from the start.
            self.ed.pos -= skip;
            self.base = 0;
        }
        self.ed.up(sizes.line())
    }
    /// Move by a page. The cursor stays in its place on the screen.
    fn turn(&mut self, down: bool, sizes: &Sizes) {
        let (line, page) = (sizes.line(), sizes.page());
        let offset = self.ed.pos - self.base;
        let size = self.ed.size();
        if self.options.sector {
            if down {
                self.ed.down(page)
            } else {
                self.ed.up(page)
            }
            return;
        }
        if !down {
            self.base = self.base.saturating_sub(page);
        } else if size.is_none_or(|size| self.base + page <= size) {
            let last = size.map(|n| (n.div_ceil(line) + 1) * line);
            let next = self.base + page;
            self.base = last.map_or(next, |n| n.saturating_sub(page).min(next));
        } else {
            return;
        }
        self.ed.page(offset + self.base)
    }
    fn press(&mut self, key: Key, sizes: &Sizes) -> Next {
        let mut meta = std::mem::take(&mut self.meta);
        let mut times = if meta { TIMES } else { 1 };
        let key = match key {
            Key::Modified(key, modifiers) if modifiers & 6 != 0 => {
                meta |= modifiers & 2 != 0;
                times = TIMES;
                *key
            }
            key => key,
        };
        let line = sizes.line();
        let many = times > 1;
        // Many steps are whole bytes, also among the digits.
        let steps = if many && !self.ed.ascii {
            2 * times
        } else {
            times
        };
        let bytes = times as u64;
        let x = (self.ed.pos - self.base) % line;
        // Escape changes what a letter does.
        let key = match key {
            Key::Byte(b) if meta => match b.to_ascii_lowercase() {
                b'f' => Key::Right,
                b'b' => Key::Left,
                b'n' => Key::Down,
                b'p' => Key::Up,
                b'v' => Key::PageUp,
                b'w' => Key::Function(7),
                b'y' => Key::Function(11),
                b'i' => Key::Function(12),
                b'h' => Key::Function(1),
                b'<' => Key::Byte(b'<'),
                b'>' => Key::Byte(b'>'),
                b'l' => {
                    if !self.options.sector {
                        self.base = self.ed.pos
                    }
                    return Next::Go;
                }
                b't' if self.readonly => {
                    self.say("File is read-only!");
                    return Next::Go;
                }
                b't' => {
                    self.dialog = Some(Dialog::Cut);
                    return Next::Go;
                }
                _ => Key::Escape,
            },
            Key::Home if many => Key::Byte(b'<'),
            Key::End if many => Key::Byte(b'>'),
            key => key,
        };
        match key {
            Key::Function(10) | Key::Byte(24) => return self.unless_modified(After::Quit),
            Key::Function(2) | Key::Byte(23) => {
                self.save();
            }
            Key::Function(3) | Key::Byte(15) => return self.unless_modified(After::Open),
            Key::Byte(9 | 20) => self.ed.ascii = !self.ed.ascii,
            Key::Byte(b'/' | 18 | 19) => {
                return self.unless_modified(After::Search(key == Key::Byte(18)))
            }
            Key::Enter if self.options.sector => {
                self.dialog = Some(Dialog::Sector(Prompt::default()))
            }
            Key::Enter | Key::Function(4) | Key::Byte(7) => {
                self.dialog = Some(Dialog::Goto(Prompt::default()))
            }
            // Measured: many steps that would pass the start or the end are none.
            Key::Left | Key::Byte(2) if many && self.ed.pos < bytes => (),
            Key::Right | Key::Byte(6) if many && self.ed.left_over() < bytes => (),
            Key::Up | Key::Byte(16) if many && self.ed.pos < bytes * line => (),
            Key::Down | Key::Byte(14) if many && self.ed.left_over() < bytes * line => (),
            Key::Left | Key::Byte(2) => (0..steps).for_each(|_| self.ed.left()),
            Key::Right | Key::Byte(6) => (0..steps).for_each(|_| self.ed.right()),
            Key::Up | Key::Byte(16) => (0..times).for_each(|_| self.up(sizes)),
            Key::Down | Key::Byte(14) => (0..times).for_each(|_| self.ed.down(line)),
            Key::Home | Key::Byte(1) => self.ed.seek(self.ed.pos - x),
            Key::End | Key::Byte(5) => self.ed.seek(self.ed.pos - x + line - 1),
            Key::PageDown | Key::Function(6) | Key::Byte(22) => self.turn(true, sizes),
            Key::PageUp | Key::Function(5) => self.turn(false, sizes),
            Key::Byte(b'<') => self.ed.seek(0),
            Key::Byte(b'>') => self.ed.seek(self.ed.size().unwrap_or(self.ed.pos)),
            Key::Byte(21 | 31) => self.ed.undo_all(),
            Key::Backspace => (0..times).for_each(|_| self.ed.undo()),
            Key::Byte(0) | Key::Function(9) => {
                self.mark = if self.mark.is_some() {
                    None
                } else {
                    Some(self.ed.pos)
                }
            }
            Key::Delete | Key::Function(7) => self.copy(),
            Key::Function(11) if self.copied.is_empty() => self.say("Nothing to paste"),
            Key::Function(11) => self.dialog = Some(Dialog::Write(holding(&self.written))),
            Key::Function(1) => self.dialog = Some(Dialog::Help(0)),
            Key::Escape if !meta => self.meta = true,
            Key::Function(12) if self.region().is_none() => (),
            Key::Byte(_) | Key::Insert | Key::Function(8 | 12) if self.readonly => {
                self.say("File is read-only!")
            }
            Key::Insert | Key::Function(8) | Key::Byte(25) => self.paste(),
            Key::Function(12) if self.region().is_some_and(|region| region.1 > MOST) => {
                self.say("The region is too large to fill")
            }
            Key::Function(12) => {
                let line = &self.filled[usize::from(self.ed.ascii)];
                self.dialog = Some(Dialog::Fill(holding(line)))
            }
            Key::Byte(17) => self.quote = true,
            Key::Byte(b) if self.ed.ascii && !b.is_ascii_control() => self.enter(b),
            Key::Byte(b) if b.is_ascii_hexdigit() => {
                self.digit(char::from(b).to_digit(16).unwrap() as u8)
            }
            _ => self.say("Unknown command, press F1 for help"),
        }
        Next::Go
    }
    pub(super) fn run(mut self, mut screen: Display) -> io::Result<()> {
        // What the screen shows. From then on there can be edits, and nothing that the
        // terminal does or that cannot be read ends the command.
        let mut shown = None;
        loop {
            let sizes = self.sizes(&screen.tty, shown.is_none())?;
            let before = (self.ed.pos, self.base);
            self.scroll(&sizes);
            let look = Look {
                color: self.options.color,
                marked: self.region().map(|(at, count)| (at, at + count - 1)),
            };
            let mut lines =
                match view::lines(&mut self.ed, self.base, sizes.shown, sizes.row, &look) {
                    Ok(lines) => lines,
                    // Go back to what could be read, and keep the edits.
                    Err(e) => match shown {
                        Some((pos, first)) if (pos, first) != before => {
                            self.ed.seek(pos);
                            self.base = first;
                            self.search = None;
                            self.dialog = failed("Read", &e);
                            continue;
                        }
                        Some(_) => {
                            let text = format!("Read failed: {}", bu_diag::file_error(&e));
                            vec![text.into_bytes()]
                        }
                        None => return Err(e),
                    },
                };
            shown = Some((self.ed.pos, self.base));
            lines.resize(sizes.rows - 1, vec![]);
            lines.push(self.status(&sizes));
            let place = self.ed.pos - self.base;
            let (y, x) = (
                (place / sizes.line()) as usize,
                (place % sizes.line()) as usize,
            );
            let col = view::offset_digits(self.base + sizes.page() - 1) - 8
                + if self.ed.ascii {
                    sizes.row.text(x)
                } else {
                    sizes.row.cell(x) + usize::from(self.ed.low)
                };
            let (row, col) = self.ask(&sizes, &mut lines).unwrap_or((y + 1, col));
            let size = (sizes.rows, sizes.cols);
            screen.draw(size, &lines, (row, col))?;
            let wait = Duration::from_secs(if self.search.is_some() { 0 } else { 3600 });
            let key = match screen.key(wait)? {
                Some(Input::Key(_)) if self.search.take().is_some() => {
                    self.say("search stopped");
                    continue;
                }
                Some(Input::Timeout) if self.search.is_some() => {
                    let search = self.search.take().unwrap();
                    self.advance(search);
                    continue;
                }
                Some(Input::Key(key)) => key,
                None => break,
                _ => continue,
            };
            if key == Key::Byte(3) && !self.quote {
                break;
            }
            let next = if let Some(dialog) = self.dialog.take() {
                self.answer(dialog, key, &sizes)
            } else if std::mem::take(&mut self.quote) {
                match key {
                    // Measured: among the digits only a digit counts.
                    Key::Byte(b) if !self.ed.ascii && b.is_ascii_hexdigit() => {
                        self.digit(char::from(b).to_digit(16).unwrap() as u8)
                    }
                    _ if !self.ed.ascii => (),
                    Key::Byte(b) => self.enter(b),
                    Key::Enter => self.enter(13),
                    Key::Escape => self.enter(27),
                    Key::Backspace => self.enter(127),
                    _ => (),
                }
                Next::Go
            } else if key == Key::Byte(12) {
                self.meta = false;
                screen.screen.invalidate();
                Next::Go
            } else {
                self.press(key, &sizes)
            };
            if let Next::Quit = next {
                break;
            }
        }
        Ok(())
    }
}
/// The terminal, for as long as the command has it.
pub(super) struct Display {
    tty: Terminal,
    screen: Screen<bu_sys::Shown>,
    keys: Decoder,
}
impl Display {
    pub(super) fn new() -> io::Result<Self> {
        // The terminal is set back when nobody reads the output any more.
        bu_sys::ignore_sigpipe()?;
        let tty = Terminal::open_or_say(InputMode::Editor)?;
        // A file that may not grow is an error, which puts back what was written.
        let ignore = bu_sys::signal::Sigaction::ignore();
        bu_sys::signal::sigaction(bu_sys::signal::SIGXFSZ, Some(&ignore), None)?;
        // hexedit uses raw input and keeps the terminal's erase feedback bit.
        let input = io::stdin();
        let mut attrs = bu_sys::terminal_attributes(input.as_fd())?;
        attrs.c_lflag |= bu_sys::screen::ECHOE;
        bu_sys::set_terminal_attributes(input.as_fd(), bu_sys::terminal::TCSANOW, &attrs)?;
        Ok(Self {
            tty,
            screen: Screen::new(bu_sys::stdout(), false)?,
            keys: Decoder::whole(),
        })
    }
    fn draw(
        &mut self,
        (rows, cols): (usize, usize),
        lines: &[Vec<u8>],
        (row, col): (usize, usize),
    ) -> io::Result<()> {
        self.screen.draw_at(rows, cols, lines, row, col.min(cols))
    }
    /// The next event, or nothing at the end of the input and after a signal.
    fn key(&mut self, wait: Duration) -> io::Result<Option<Input>> {
        Ok(match self.keys.read(&mut self.tty, wait)? {
            Input::Eof | Input::Signal(_) => None,
            Input::Suspend => {
                self.screen.suspend(&self.tty, false)?;
                Some(Input::Suspend)
            }
            // Escape and a key that come together are one key.
            Input::Key(Key::Escape) if self.keys.is_waiting() => {
                match self.keys.read(&mut self.tty, wait)? {
                    Input::Key(key) => Some(Input::Key(Key::Modified(Box::new(key), 2))),
                    _ => Some(Input::Key(Key::Escape)),
                }
            }
            input => Some(input),
        })
    }
    /// Ask for the name of the first file. Without one, nothing is left to do.
    pub(super) fn name(&mut self) -> io::Result<Option<Vec<u8>>> {
        let mut dialog = Dialog::Open(Prompt::default());
        loop {
            let (rows, cols) = self.tty.window();
            let mut lines = vec![vec![]; rows];
            let row = (rows / 2).max(1);
            let (text, typed) = dialog.text(false);
            let (line, end) = center(text, &typed, cols);
            lines[row - 1] = line;
            self.draw((rows, cols), &lines, (row, end))?;
            match self.key(Duration::from_secs(3600))? {
                None | Some(Input::Key(Key::Byte(3) | Key::Escape)) => return Ok(None),
                Some(Input::Key(key)) => {
                    if let Some(name) = dialog.prompt().and_then(|prompt| prompt.edit(key)) {
                        return Ok(Some(name).filter(|name| !name.is_empty()));
                    }
                }
                _ => (),
            }
        }
    }
}
