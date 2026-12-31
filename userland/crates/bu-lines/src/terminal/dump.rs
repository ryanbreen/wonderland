//! Pictures of a screen as text: Vim's reference manual, terminal-screendump. Measured: each
//! line has a row. A cell starts with a bar, or with > where the cursor is, and has its text. A
//! + follows where something changes, or a * where a cell is two wide: the attributes, and the
//! two colors as six digits and the number of the color, or an & for what is as before. An @
//! repeats the cell before it.
use super::{screen::row_of_glyphs, Editor, Row, Terminal};
use crate::{texts::about, Result};
use bu_bytes::ByteSlice;
use bu_mux::cell::{Colour, Glyph, Look};
use bu_mux::{cell, history};
use std::{
    fmt::Write as _,
    fs::File,
    io::{Read, Write},
};

const NO_FILE: &str = "E485: Can't read file %s";
const NO_WRITING: &str = "E482: Can't create file %s";
const EXISTS: &str = "E953: File exists: %s";
const OVER: &str = "E958: Job already finished";
const NO_DICT: &str = "E1206: Dictionary required for argument 3";
/// Local bounds for a file that is read.
const LARGEST: u64 = 16 << 20;
pub(super) const MOST_CELLS: usize = 1 << 18;
/// How many cells of a line count. No terminal is as wide.
pub(super) const WIDEST: usize = 1000;

/// The bits of the attributes there, which term_scrape() has too.
const BITS: [(u16, u16); 5] = [
    (cell::REVERSE, 1),
    (cell::BOLD, 2),
    (cell::ITALICS, 4),
    (cell::LINES, 8),
    (cell::STRIKE, 1024),
];
pub(super) fn bits_of(attrs: u16) -> u16 {
    let bits = BITS.iter().filter(|(own, _)| attrs & own != 0);
    bits.map(|(_, bit)| bit).sum()
}

/// One picture, or two with what differs between them.
pub(crate) struct Dump {
    pub rows: Vec<Vec<Glyph>>,
    /// The row and the cell of the cursor, from 0.
    pub cursor: Option<(usize, usize)>,
    /// The names of two files, and where the lines between the parts are, from 0.
    parts: Option<([Vec<u8>; 2], [usize; 2])>,
}
pub(super) struct Picture {
    pub rows: Vec<Vec<Glyph>>,
    /// The row and the cell of the cursor.
    cursor: Option<(usize, usize)>,
}
impl Picture {
    fn width(&self) -> usize {
        self.rows.iter().map(Vec::len).max().unwrap_or(0)
    }
}

/// The colors of a look, each with its number: 1 to 16, or 255 for any other one.
fn colors_of(look: &Look, terminal: &Terminal, ground: [u32; 2]) -> [(u32, u32); 2] {
    let one = |color: Colour, ground: u32| {
        let number = match color {
            Colour::Default | Colour::Terminal => 0,
            Colour::Basic(n) | Colour::Indexed(n @ 0..=15) => u32::from(n) + 1,
            _ => 255,
        };
        let value = super::value_of(color, terminal.palette());
        (value.unwrap_or(ground), number)
    };
    [one(look.fg, ground[0]), one(look.bg, ground[1])]
}

/// The picture of a screen.
pub(super) fn drawn(
    terminal: &Terminal,
    ground: [u32; 2],
    (rows, cols): (usize, usize),
) -> Vec<u8> {
    let vt = &terminal.vt;
    let (high, wide) = terminal.size();
    let cursor = vt.cursor();
    let mut out = String::new();
    let (mut before, mut state) = (None, None);
    let mut count = 0;
    for y in 0..rows.min(high) {
        let mut at = 0;
        for glyph in history::glyphs(vt, vt.row(y)) {
            let width = usize::from(glyph.width);
            if width == 0 {
                continue;
            }
            if at >= cols.min(wide) {
                break;
            }
            let here = cursor == (at, y);
            at += width;
            let cell = (glyph.ch, glyph.marks, glyph.width, glyph.look);
            if before == Some(cell) && !here {
                count += 1;
                continue;
            }
            flush(&mut count, &mut out);
            out.push(if here { '>' } else { '|' });
            glyph.push_to(&mut out);
            let bits = bits_of(glyph.look.attrs);
            let [fg, bg] = colors_of(&glyph.look, terminal, ground);
            let now = (glyph.width, bits, fg, bg);
            if state != Some(now) {
                out.push(if glyph.width == 2 { '*' } else { '+' });
                let (known, old_fg, old_bg) = match state {
                    None => (None, None, None),
                    Some((_, bits, fg, bg)) => (Some(bits), Some(fg), Some(bg)),
                };
                let same = (known, old_fg, old_bg) == (Some(bits), Some(fg), Some(bg));
                if same {
                    out.push('&');
                } else {
                    let _ = write!(out, "{bits}");
                    for (color, old) in [(fg, old_fg), (bg, old_bg)] {
                        match old == Some(color) {
                            true => out.push('&'),
                            false => drop(write!(out, "#{:06x}{}", color.0, color.1)),
                        }
                    }
                }
                state = Some(now);
            }
            before = Some(cell);
        }
        flush(&mut count, &mut out);
        out.push('\n');
    }
    out.into_bytes()
}
fn flush(count: &mut usize, out: &mut String) {
    let count = std::mem::take(count);
    if count > 0 {
        let _ = write!(out, "@{count}");
    }
}

/// A number, as far as one is there.
fn number(text: &mut &[u8]) -> Option<usize> {
    let count = text.iter().take_while(|b| b.is_ascii_digit()).count();
    let (digits, rest) = text.split_at(count);
    *text = rest;
    std::str::from_utf8(digits).ok()?.parse().ok()
}
/// A color, or the one before it.
fn color(text: &mut &[u8], before: Colour) -> Colour {
    if let Some(rest) = text.strip_prefix(b"&") {
        *text = rest;
        return before;
    }
    let digits = |text: &[u8]| {
        let digits = std::str::from_utf8(text.get(1..7)?).ok()?;
        let plain = digits.bytes().all(|b| b.is_ascii_hexdigit());
        u32::from_str_radix(digits, 16).ok().filter(|_| plain)
    };
    let Some(value) = digits(text).filter(|_| text[0] == b'#') else {
        return before;
    };
    *text = &text[7..];
    let [_, r, g, b] = value.to_be_bytes();
    match number(text) {
        Some(0) => Colour::Default,
        Some(n @ 1..=16) => Colour::Basic(n as u8 - 1),
        _ => Colour::Rgb(r, g, b),
    }
}

/// Read a picture. What is none of one ends its line.
pub(super) fn read(data: &[u8]) -> Picture {
    let mut picture = Picture {
        rows: Vec::new(),
        cursor: None,
    };
    let (mut look, mut width, mut last) = (Look::default(), 1, None::<Glyph>);
    let mut left = MOST_CELLS;
    for line in data.split_terminator_line() {
        let mut line = line.strip_suffix(b"\r").unwrap_or(line);
        let mut row = Vec::new();
        while let Some((&first, mut rest)) = line.split_first() {
            if first == b'@' {
                let count = number(&mut rest)
                    .unwrap_or(0)
                    .min(left)
                    .min(WIDEST - row.len());
                left -= count;
                row.extend(
                    last.iter()
                        .flat_map(|last| std::iter::repeat_n(*last, count)),
                );
                line = rest;
                continue;
            }
            if !b"|>".contains(&first) || left == 0 || row.len() == WIDEST {
                break;
            }
            left -= 1;
            if first == b'>' {
                picture.cursor = Some((picture.rows.len(), row.len()));
            }
            // The text goes up to what can come after it, which can also be the text itself.
            let own = rest.units().next().map_or(0, |unit| unit.width());
            let more = rest[own..].iter().take_while(|b| !b"|>+*@".contains(b));
            let end = own + more.count();
            let text = String::from_utf8_lossy(&rest[..end]).into_owned();
            rest = &rest[end..];
            if let [sign @ (b'+' | b'*'), after @ ..] = rest {
                width = if *sign == b'*' { 2 } else { 1 };
                rest = after;
                if let [b'&', after @ ..] = rest {
                    // Only the width is another one, unless the colors follow.
                    if !matches!(after.first(), Some(b'&' | b'#')) {
                        rest = after;
                        row.extend(cell_of(&text, look, width, &mut last));
                        line = rest;
                        continue;
                    }
                }
                if let Some(bits) = number(&mut rest) {
                    let set = BITS.iter().filter(|(_, bit)| bits & usize::from(*bit) != 0);
                    let one = |own: u16| {
                        if own == cell::LINES {
                            cell::UNDERSCORE
                        } else {
                            own
                        }
                    };
                    look.attrs = set.map(|(own, _)| one(*own)).sum();
                }
                look.fg = color(&mut rest, look.fg);
                look.bg = color(&mut rest, look.bg);
            }
            row.extend(cell_of(&text, look, width, &mut last));
            line = rest;
        }
        picture.rows.push(row);
    }
    picture
}
fn cell_of(text: &str, look: Look, width: u8, last: &mut Option<Glyph>) -> Option<Glyph> {
    let mut all = text.chars();
    let mut glyph = Glyph::new(all.next().unwrap_or(' '), look);
    for (mark, own) in glyph.marks.iter_mut().zip(all) {
        *mark = own;
    }
    glyph.width = width;
    *last = Some(glyph);
    *last
}
trait Rows {
    fn split_terminator_line(&self) -> impl Iterator<Item = &[u8]>;
}
impl Rows for [u8] {
    fn split_terminator_line(&self) -> impl Iterator<Item = &[u8]> {
        let text = self.strip_suffix(b"\n").unwrap_or(self);
        let none = self.is_empty();
        text.split(|b| *b == b'\n').filter(move |_| !none)
    }
}

/// What differs between two pictures, a letter for each cell.
pub(super) fn difference(one: &Picture, two: &Picture, cols: usize) -> Vec<Vec<Glyph>> {
    let letter = |y: usize, x: usize| {
        // Measured: a line that only one of them has is new, or gone, up to its end.
        match (one.rows.len() > y, two.rows.len() > y) {
            (false, true) => return '+',
            (true, false) => return '-',
            _ => {}
        }
        let of = |picture: &Picture| picture.rows.get(y).and_then(|row| row.get(x)).copied();
        let (a, b) = match (of(one), of(two)) {
            (Some(a), Some(b)) => (a, b),
            (None, Some(_)) => return '+',
            (Some(_), None) => return '-',
            (None, None) => return '?',
        };
        let here = |picture: &Picture| picture.cursor == Some((y, x));
        match () {
            () if (a.ch, a.marks) != (b.ch, b.marks) => 'X',
            () if a.width != b.width => 'w',
            () if a.look.fg != b.look.fg => 'f',
            () if a.look.bg != b.look.bg => 'b',
            () if a.look.attrs != b.look.attrs => 'a',
            () if here(one) && !here(two) => '>',
            () if here(two) && !here(one) => '<',
            () => ' ',
        }
    };
    let row = |y| {
        (0..cols)
            .map(|x| Glyph::new(letter(y, x), Look::default()))
            .collect()
    };
    let count = one.rows.len().max(two.rows.len());
    (0..count.min(MOST_CELLS / cols.max(1))).map(row).collect()
}
/// A line with a name between two parts.
fn between(name: &[u8], cols: usize) -> Vec<Glyph> {
    let name = String::from_utf8_lossy(name).into_owned();
    let all = name.chars().count() + 2;
    let side = (cols.saturating_sub(all) / 2).max(3);
    let sign = "=".repeat(side);
    let rest = "=".repeat(cols.saturating_sub(all + 2 * side));
    let text = format!("{sign} {name} {sign}{rest}");
    text.chars()
        .map(|c| Glyph::new(c, Look::default()))
        .collect()
}

impl Dump {
    /// The lines of the text.
    pub(super) fn lines(&self) -> Vec<Row> {
        match self.rows.is_empty() {
            true => vec![row_of_glyphs(&[])],
            false => self.rows.iter().map(|row| row_of_glyphs(row)).collect(),
        }
    }
    /// Let the first picture and the second one change places. False where there is only one.
    pub(super) fn swap(&mut self) -> bool {
        let Some((names, [first, second])) = &mut self.parts else {
            return false;
        };
        let cols = self.rows.iter().map(Vec::len).max().unwrap_or(0);
        let below = self.rows.split_off(*second + 1);
        self.rows.pop();
        let middle = self.rows.split_off(*first + 1);
        self.rows.pop();
        let above = std::mem::replace(&mut self.rows, below);
        names.swap(0, 1);
        let same = [between(&names[0], cols), between(&names[1], cols)];
        let [one, two] = same;
        *first = self.rows.len();
        self.rows.push(one);
        self.rows.extend(middle);
        *second = self.rows.len();
        self.rows.push(two);
        self.rows.extend(above);
        true
    }
}

impl Editor {
    fn read_picture(&mut self, name: &[u8]) -> Result<Picture> {
        let wrong = || about(name, NO_FILE);
        let path = crate::files::expanded(name);
        let file = File::open(crate::builtin::path_of(&path)).map_err(|_| wrong())?;
        let mut data = Vec::new();
        let read_all = file.take(LARGEST).read_to_end(&mut data);
        read_all.map_err(|_| wrong())?;
        Ok(read(&data))
    }
    /// Read a file, or two of them, whose difference is wanted. Returns how wide it is.
    pub(super) fn dump_from(&mut self, one: &[u8], two: Option<&[u8]>) -> Result<(Dump, usize)> {
        let first = self.read_picture(one)?;
        let Some(two) = two else {
            let width = first.width();
            let dump = Dump {
                rows: first.rows,
                cursor: first.cursor,
                parts: None,
            };
            return Ok((dump, width));
        };
        let second = self.read_picture(two)?;
        let cols = first.width().max(second.width());
        let differs = difference(&first, &second, cols);
        let mut rows = first.rows;
        let above = rows.len();
        rows.push(between(one, cols));
        rows.extend(differs);
        let below = rows.len();
        rows.push(between(two, cols));
        rows.extend(second.rows);
        let parts = Some(([one.to_vec(), two.to_vec()], [above, below]));
        let cursor = first.cursor;
        let dump = Dump {
            rows,
            cursor,
            parts,
        };
        Ok((dump, cols))
    }
    /// Let the two pictures of term_dumpdiff() change places.
    pub fn swap_dump(&mut self) -> bool {
        let file = self.number;
        let terminal = self.terminals.get_mut(&file);
        let Some(dump) = terminal.and_then(|terminal| terminal.dump.as_mut()) else {
            return false;
        };
        if !dump.swap() {
            return false;
        }
        let rows = dump.lines();
        let place = (self.buffer.dot, self.cursor);
        let known = rows.len();
        self.lay_rows(file, known, rows, true);
        self.buffer.saved();
        self.stand_at(place.0, place.1);
        true
    }
    /// term_dumpwrite().
    pub(super) fn write_dump(
        &mut self,
        file: usize,
        name: &[u8],
        options: Option<&crate::value::Value>,
    ) -> Result<()> {
        use crate::value::Value;
        let most = match options {
            None => (usize::MAX, usize::MAX),
            Some(value @ Value::Dict(_)) => {
                let one = |name: &str| match crate::editing::item(value, name) {
                    Some(count) => {
                        let count = usize::try_from(count.number()?).unwrap_or(0);
                        Ok(if count == 0 { usize::MAX } else { count })
                    }
                    None => Ok::<_, &'static str>(usize::MAX),
                };
                (one("rows")?, one("columns")?)
            }
            Some(_) => return Err(NO_DICT),
        };
        let ground = self.ground_values(file);
        let Some(terminal) = self.terminals.get(&file) else {
            return Ok(());
        };
        if terminal.is_over() {
            return Err(OVER);
        }
        let path = crate::files::expanded(name);
        let path = crate::builtin::path_of(&path);
        if !name.is_empty() && path.symlink_metadata().is_ok() {
            return Err(about(name, EXISTS));
        }
        let shown = if name.is_empty() { b"<empty>" } else { name };
        let data = drawn(terminal, ground, most);
        let made = File::options().write(true).create_new(true).open(path);
        let written = made.and_then(|mut file| file.write_all(&data));
        written.map_err(|_| about(shown, NO_WRITING))
    }
}
