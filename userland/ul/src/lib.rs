//! ul(1) — render overstruck text for a terminal.
#![forbid(unsafe_code)]
use bu_diag::Diagnostics;
use bu_opt::{Arg, Spec};
use bu_terminfo::Entry;
use std::process::ExitCode;
const HELP: &str = r#"Usage: ul [OPTION]... [FILE]...
Read files or standard input. Translate underscore overstrikes into
underlining and repeated letters into bold text for the selected terminal.
  -i, --indicated  Show emphasis on a separate line below the text.
  -t, -T, --terminal TYPE  Select a terminal description in place of TERM.
  --help  Show usage    --version  Show release
"#;
const OPTIONS: &[Spec] = &[
    Spec::new("indicated", Some('i'), Arg::Flag),
    Spec::new("terminal", Some('t'), Arg::Required),
    Spec::new("term-type", Some('T'), Arg::Required),
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("version", Some('V'), Arg::Flag),
];
pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    let diag = Diagnostics("ul");
    if let Err(e) = bu_sys::default_sigpipe() {
        return diag.error(e, 1);
    }
    let args: Vec<_> = argv.skip(1).collect();
    let parsed = match bu_opt::getopt_native(OPTIONS, &args) {
        Ok(p) => p,
        Err(e) => return diag.usage_os(&e, 1),
    };
    for o in &parsed.options {
        match o.name {
            "help" => return diag.help(HELP, 0),
            "version" => return diag.version(env!("CARGO_PKG_VERSION"), 0),
            _ => {}
        }
    }

    let indicated = parsed.options.iter().any(|o| o.name == "indicated");
    let env = std::env::var_os("TERM").unwrap_or_else(|| "dumb".into());
    let given = parsed.options.iter().filter_map(|o| o.value).next_back();
    let named = given.unwrap_or(&env);
    let known = Entry::load(named).ok();
    // The reference warns only about a terminal named with -t, in the name's
    // own bytes. An unknown TERM quietly becomes dumb.
    if let (None, Some(given)) = (&known, given) {
        report(&[
            b"terminal `",
            given.as_encoded_bytes(),
            b"' is not known, defaulting to `dumb'",
        ]);
    }
    let terminal = known.or_else(|| Entry::load("dumb".as_ref()).ok());
    let mut files = parsed.operands;
    if files.is_empty() {
        files.push(std::ffi::OsStr::new("-"));
    }
    let mut failed = false;
    let mut page = Page::new(terminal, indicated);
    let result = bu_diag::stdout(|out| {
        for file in files {
            let mut input = match bu_io::input(file) {
                Ok(f) => f,
                Err(e) => {
                    report(&[
                        b"cannot open ",
                        file.as_encoded_bytes(),
                        b": ",
                        bu_diag::file_error(&e).as_bytes(),
                    ]);
                    failed = true;
                    continue;
                }
            };
            let mut line = Vec::new();
            while input.read_until(b'\n', &mut line)? != 0 {
                page.read(out, &line)?;
                line.clear();
            }
            page.end_file(out)?;
        }
        Ok(())
    });
    diag.finish(result, failed.into())
}
/// Write `ul: ` and the pieces to stderr, keeping operand bytes as given.
fn report(pieces: &[&[u8]]) {
    let mut err = io::stderr().lock();
    let _ = err
        .write_all(b"ul: ")
        .and_then(|_| pieces.iter().try_for_each(|p| err.write_all(p)))
        .and_then(|_| err.write_all(b"\n"));
}
use bu_bytes::{ByteSlice, Unit};
use std::{
    collections::BTreeMap,
    io::{self, Write},
};
const UNDERLINE: u8 = 1;
const BOLD: u8 = 2;
const ALTERNATE: u8 = 4;
const RAISED: u8 = 8;
const LOWERED: u8 = 16;

#[derive(Default)]
struct Cell {
    glyph: Option<Unit>,
    /// What takes up no room and belongs to the character before it.
    marks: Vec<u8>,
    mode: u8,
    width: usize,
}
/// What a cell becomes when a character is struck over the one that it has.
fn strike(cell: &mut (Unit, u8), glyph: Unit, own: u8) {
    let line = Unit::Scalar('_');
    cell.1 = match cell.0 {
        _ if glyph == line => cell.1 | UNDERLINE | own,
        was if was == line => cell.1 | UNDERLINE | own,
        was if was == glyph => cell.1 | BOLD | own,
        _ => own,
    };
    if cell.0 == line {
        cell.0 = glyph;
    }
}
/// The parts of a line that has only blanks, and characters of one or more columns that may
/// be struck over in their place: where each is in the line, what shows, and its mode. None
/// stands for a line that needs more.
fn parts(line: &[u8]) -> Option<Vec<Part>> {
    let mut parts: Vec<Part> = Vec::with_capacity(line.len());
    // Whether a backspace has just gone over the last part.
    let mut back = false;
    for (i, u) in line.unit_indices() {
        let c = u.scalar()?;
        let width = match c {
            '\n' | '\t' | ' '..='~' => 1,
            '\x08' => {
                let last = parts.last()?;
                if back || last.width != 1 || matches!(line[last.at], b' ' | b'\t') {
                    return None;
                }
                back = true;
                continue;
            }
            _ if c.is_control() => return None,
            _ => match bu_screen::columns(&line[i..i + u.width()]) {
                0 => return None,
                width => width,
            },
        };
        if back {
            if width != 1 || c.is_ascii_whitespace() {
                return None;
            }
            back = false;
            strike(&mut parts.last_mut()?.cell, u, 0);
            continue;
        }
        parts.push(Part { at: i, cell: (u, 0), width });
    }
    (!back).then_some(parts)
}
struct Part {
    at: usize,
    cell: (Unit, u8),
    width: usize,
}
/// Whether the line has only blanks and characters that each take up room, one after another.
fn is_plain(line: &[u8]) -> bool {
    line.unit_indices().all(|(i, u)| match u.scalar() {
        Some('\t' | '\n' | ' '..='~') => true,
        Some(c) => !c.is_control() && bu_screen::columns(&line[i..i + u.width()]) > 0,
        None => false,
    })
}

fn write_glyph(out: &mut impl Write, glyph: Unit) -> io::Result<()> {
    match glyph {
        Unit::Scalar(c) if c.is_ascii() => out.write_all(&[c as u8]),
        Unit::Scalar(c) => out.write_all(c.encode_utf8(&mut [0; 4]).as_bytes()),
        Unit::Invalid(b) => out.write_all(&[b]),
    }
}

/// Write a plain line with blanks for its tabs.
fn print(out: &mut impl Write, line: &[u8]) -> io::Result<()> {
    let mut column = 0;
    let mut parts = line.split(|&b| b == b'\t').peekable();
    while let Some(part) = parts.next() {
        out.write_all(part)?;
        if parts.peek().is_some() {
            column += bu_screen::columns(part);
            let blanks = 8 - column % 8;
            bu_io::pad(out, b' ', blanks)?;
            column += blanks;
        }
    }
    Ok(())
}

/// The line being put together, and where the paper is.
struct Page {
    /// None gives the marks below the text, and no other emphasis.
    terminal: Option<Entry>,
    indicated: bool,
    cells: BTreeMap<usize, Cell>,
    column: usize,
    /// One past the last column that the line has reached.
    length: usize,
    /// The length of the line that a motion left, which this one is filled up to
    /// until it has a character of its own.
    filled: usize,
    mode: u8,
    /// Half a line above the line's own height is -1, and half a line below it is 1.
    half: i8,
    /// Lines that lie over others, whose blanks must not erase what is there.
    over: u32,
}
impl Page {
    fn new(terminal: Option<Entry>, indicated: bool) -> Self {
        Self {
            terminal,
            indicated,
            cells: BTreeMap::new(),
            column: 0,
            length: 0,
            filled: 0,
            mode: 0,
            half: 0,
            over: 0,
        }
    }
    /// Write the first of the capabilities that the terminal has.
    fn capability(&self, out: &mut impl Write, keys: &[&str]) -> io::Result<()> {
        let entry = self.terminal.as_ref();
        match keys.iter().find_map(|key| entry?.text(key)) {
            Some(text) => out.write_all(&bu_terminfo::unpadded(text)),
            None => Ok(()),
        }
    }
    /// Add one line of input, with its newline if it has one.
    fn read(&mut self, out: &mut impl Write, line: &[u8]) -> io::Result<()> {
        if self.is_clear() && line.ends_with(b"\n") {
            if is_plain(line) {
                return print(out, line);
            }
            if let Some(parts) = parts(line).filter(|_| !self.indicated) {
                return self.emphasize(out, &parts);
            }
        }
        let mut units = line.unit_indices();
        while let Some((i, u)) = units.next() {
            let bytes = &line[i..i + u.width()];
            match u.scalar() {
                Some('\n') => self.flush(out)?,
                Some('\x0c') => {
                    self.flush(out)?;
                    out.write_all(b"\x0c")?;
                }
                Some('\x08') => self.column = self.column.saturating_sub(1),
                Some('\r') => self.column = 0,
                Some(' ') => self.column += 1,
                Some('\t') => self.column += 8 - self.column % 8,
                Some('\x0e') => self.mode |= ALTERNATE,
                Some('\x0f') => self.mode &= !ALTERNATE,
                Some('\x1b') => {
                    let next = units.next().map(|(_, u)| u);
                    self.escape(out, next.and_then(|u| u.scalar()))?;
                }
                Some(c) if c.is_control() => continue,
                _ => self.put(u, bytes),
            }
            self.length = self.length.max(self.column);
        }
        Ok(())
    }
    /// Write a line that was put together without moving over the paper.
    fn emphasize(&self, out: &mut impl Write, parts: &[Part]) -> io::Result<()> {
        // The changes that this line has needed so far.
        let mut changes: Vec<(u8, u8, Vec<u8>)> = Vec::new();
        let (mut column, mut mode) = (0, 0);
        for &Part { cell: (glyph, next), width, .. } in parts {
            if next != mode {
                let known = changes.iter().position(|c| (c.0, c.1) == (mode, next));
                let known = match known {
                    Some(known) => known,
                    None => {
                        let mut text = Vec::new();
                        self.change(&mut text, mode, next)?;
                        changes.push((mode, next, text));
                        changes.len() - 1
                    }
                };
                out.write_all(&changes[known].2)?;
                mode = next;
            }
            column += match glyph {
                Unit::Scalar('\t') => {
                    let blanks = 8 - column % 8;
                    bu_io::pad(out, b' ', blanks)?;
                    blanks
                }
                glyph => {
                    write_glyph(out, glyph)?;
                    width
                }
            };
        }
        Ok(())
    }
    /// Whether a line would lie on clear paper.
    fn is_clear(&self) -> bool {
        let used = self.length + self.filled + self.column;
        used == 0 && self.mode == 0 && self.half == 0 && self.over == 0
    }
    fn put(&mut self, glyph: Unit, bytes: &[u8]) {
        let width = match bytes {
            [b' '..=b'~'] => 1,
            _ => bu_screen::columns(bytes),
        };
        if width == 0 {
            if let Some((_, prev)) = self.cells.range_mut(..self.column).next_back() {
                prev.marks.extend_from_slice(bytes);
            }
            return;
        }
        let cell = self.cells.entry(self.column).or_default();
        let underscore = bytes == b"_";
        let (glyph, mode) = match cell.glyph {
            // An underscore by itself is not raised, lowered, or alternate.
            None if underscore => (glyph, cell.mode),
            None => (glyph, self.mode),
            Some(was) if cell.marks.is_empty() => {
                let mut struck = (was, cell.mode);
                strike(&mut struck, glyph, self.mode);
                struck
            }
            // With marks, an underscore is a character like others.
            Some(was) if underscore => (was, cell.mode | UNDERLINE | self.mode),
            Some(was) => (was, self.mode),
        };
        (cell.glyph, cell.mode) = (Some(glyph), mode);
        cell.width = width;
        self.column += width;
        if !underscore {
            self.filled = 0;
        }
    }
    /// The motions of a teletype: 7 is a line up, 8 half a line up, and 9 half a line down.
    fn escape(&mut self, out: &mut impl Write, code: Option<char>) -> io::Result<()> {
        match code {
            Some('7') => self.up(out),
            // Two halves the same way are a whole line.
            Some('8') => {
                let half = std::mem::take(&mut self.half);
                match half {
                    0 => (self.half, self.mode) = (-1, self.mode | RAISED),
                    1 => self.mode &= !LOWERED,
                    _ => self.up(out)?,
                }
                Ok(())
            }
            Some('9') => {
                let half = std::mem::take(&mut self.half);
                match half {
                    0 => (self.half, self.mode) = (1, self.mode | LOWERED),
                    -1 => self.mode &= !RAISED,
                    _ => self.turn(out)?,
                }
                Ok(())
            }
            code => {
                let code = code.map_or(0o37777777777, u32::from);
                let text = format!("unknown escape sequence in input: 33, {code:o}");
                Err(io::Error::other(text))
            }
        }
    }
    /// Finish the line and go on below it in the same column.
    fn turn(&mut self, out: &mut impl Write) -> io::Result<()> {
        let (column, filled) = (self.column, self.length.max(self.filled));
        self.flush(out)?;
        (self.column, self.filled) = (column, filled);
        Ok(())
    }
    fn up(&mut self, out: &mut impl Write) -> io::Result<()> {
        self.over += 1;
        self.turn(out)?;
        // One for the newline that ended the line, and one for the line itself.
        self.capability(out, &["cuu1"])?;
        self.capability(out, &["cuu1"])?;
        self.over += 1;
        Ok(())
    }
    fn end_file(&mut self, out: &mut impl Write) -> io::Result<()> {
        if self.length.max(self.filled) > 0 {
            self.flush(out)?;
        }
        Ok(())
    }
    fn change(&self, out: &mut impl Write, from: u8, to: u8) -> io::Result<()> {
        if from == to || self.indicated {
            return Ok(());
        }
        match from {
            0 => {}
            UNDERLINE => self.capability(out, &["rmul", "sgr0"])?,
            _ => self.capability(out, &["sgr0"])?,
        }
        // What the terminal lacks stands out instead.
        match to {
            0 => Ok(()),
            UNDERLINE => self.capability(out, &["smul", "smso"]),
            BOLD => self.capability(out, &["bold", "smso"]),
            ALTERNATE => self.capability(out, &["rev", "smso"]),
            RAISED => {
                self.capability(out, &["smul", "smso"])?;
                self.capability(out, &["dim", "smso"])
            }
            LOWERED => self.capability(out, &["dim", "smso"]),
            // Two kinds at once stand out, whichever they are.
            _ => self.capability(out, &["smso"]),
        }
    }
    fn flush(&mut self, out: &mut impl Write) -> io::Result<()> {
        let cells = std::mem::take(&mut self.cells);
        let mut marks = Vec::new();
        let mut mode = 0;
        let mut x = 0;
        let length = self.length.max(self.filled);
        while x < length {
            let cell = cells.get(&x);
            let next = cell.map_or(0, |c| c.mode);
            self.change(out, mode, next)?;
            mode = next;
            if self.indicated && mode != 0 {
                marks.resize(x, b' ');
                let mark = match mode {
                    UNDERLINE => b'_',
                    BOLD => b'!',
                    ALTERNATE => b'g',
                    RAISED => b'^',
                    LOWERED => b'v',
                    _ => b'X',
                };
                marks.resize(x + cell.map_or(1, |c| c.width), mark);
            }
            if let Some(cell) = cell {
                if let Some(glyph) = cell.glyph {
                    write_glyph(out, glyph)?;
                }
                out.write_all(&cell.marks)?;
                x += cell.width;
            } else {
                if self.over > 0 {
                    self.capability(out, &["cuf1"])?;
                } else {
                    out.write_all(b" ")?;
                }
                x += 1;
            }
        }
        self.change(out, mode, 0)?;
        writeln!(out)?;
        if !marks.is_empty() {
            out.write_all(&marks)?;
            writeln!(out)?;
        }
        // A raised or lowered part ends with the line, also where the paper stays half
        // a line away. The alternate characters go on.
        self.mode &= ALTERNATE;
        (self.column, self.length, self.filled) = (0, 0, 0);
        self.over = self.over.saturating_sub(1);
        Ok(())
    }
}
