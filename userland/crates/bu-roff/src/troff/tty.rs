//! Terminal output: rows of characters, with bold, underlining, and color as
//! ECMA-48 sequences or as overstrikes.
use super::{layout::Style, Device, Font, HORIZONTAL, VERTICAL};
use crate::Reach;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    rc::Rc,
};

/// How to print on a terminal, as grotty(1)'s options say.
#[derive(Clone, Copy, Debug, Default)]
pub struct Terminal {
    /// Overstrike instead of using ECMA-48 sequences.
    pub overstrike: bool,
    /// Use tabs for wide gaps.
    pub tabs: bool,
    /// Slant instead of underlining, or show in reverse.
    pub slanted: bool,
    pub reversed: bool,
    /// Leave out the lines that are drawn.
    pub undrawn: bool,
    /// Let the last character in a place replace those before it.
    pub single: bool,
    /// End a page with a form feed when its last line is empty.
    pub feeds: bool,
    /// When overstriking, print bold text once, do not underline, or use only the one
    /// or the other for text that is both.
    pub once: bool,
    pub bare: bool,
    pub only_bold: bool,
    pub only_underlined: bool,
}

impl Terminal {
    /// Set what an option such as `-c` says. False means that there is no such option.
    pub fn set(&mut self, option: char) -> bool {
        let field = match option {
            'b' => &mut self.once,
            'B' => &mut self.only_bold,
            'c' => &mut self.overstrike,
            'd' => &mut self.undrawn,
            'f' => &mut self.feeds,
            'h' => &mut self.tabs,
            'i' => &mut self.slanted,
            'o' => &mut self.single,
            'r' => &mut self.reversed,
            'u' => &mut self.bare,
            'U' => &mut self.only_underlined,
            _ => return false,
        };
        *field = true;
        true
    }
}

/// Why something does not print.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outside {
    Above,
    Right,
}

impl std::fmt::Display for Outside {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Above => "output above first line discarded",
            Self::Right => "character with ridiculous horizontal position discarded",
        })
    }
}

/// How a character looks to those outside this crate, with colors from 0 for black to 7
/// for white.
#[derive(Clone, Copy, Debug, Default)]
pub struct Attributes {
    pub bold: bool,
    pub italic: bool,
    pub color: Option<u16>,
    pub fill: Option<u16>,
}

/// A page of a terminal's output.
#[derive(Debug, Default)]
pub struct Sheet {
    cells: Vec<Cell>,
    looks: Looks,
    /// The arms of the lines through each row and column, and how they look.
    lines: BTreeMap<(i64, i64), (u8, Style)>,
}

fn row_of(v: i64) -> i64 {
    (v + VERTICAL / 2).div_euclid(VERTICAL)
}

fn column_of(h: i64) -> i64 {
    place_of(h).max(0)
}

/// The same for text, which may begin before the first column: the terminal then goes back
/// as far as it can.
fn place_of(h: i64) -> i64 {
    (h + HORIZONTAL / 2).div_euclid(HORIZONTAL).max(-COLUMNS)
}

impl Sheet {
    pub fn print(
        &mut self,
        h: i64,
        v: i64,
        text: &Rc<str>,
        look: Attributes,
    ) -> Result<(), Outside> {
        let style = Style {
            font: Font::terminal(look.bold, look.italic),
            color: look.color,
            fill: look.fill,
            ..Style::default()
        };
        self.cell(h, v, text, style, false)
    }

    pub(crate) fn cell(
        &mut self,
        h: i64,
        v: i64,
        text: &str,
        style: Style,
        link: bool,
    ) -> Result<(), Outside> {
        let (row, column) = (row_of(v), place_of(h));
        if row < 1 {
            return Err(Outside::Above);
        }
        if column >= COLUMNS {
            return Err(Outside::Right);
        }
        let what = if link { What::Link } else { What::Text };
        let cell = self.looks.cell(row, column, text, style, what);
        self.cells.push(cell);
        Ok(())
    }

    /// The background changes here, also for the blanks that follow.
    pub fn ink(&mut self, h: i64, v: i64, fill: Option<u16>) {
        let (row, column) = (row_of(v), column_of(h));
        if row < 1 || column >= COLUMNS {
            return;
        }
        let style = Style {
            fill,
            ..Style::default()
        };
        let cell = self.looks.cell(row, column, "", style, What::Ink);
        self.cells.push(cell);
    }

    /// Begin the link to an address, or end it when there is none.
    pub fn link(&mut self, h: i64, v: i64, target: &str) -> Result<(), Outside> {
        // A control character would end the address early.
        let target = target.replace(char::is_control, "");
        let mut words = target.split_whitespace();
        let address = words.next().unwrap_or("").to_owned();
        let more: String = words.map(|word| format!(":{word}")).collect();
        let text = format!("\x1b]8;{more};{address}\x1b\\");
        self.cell(h, v, &text, Style::default(), true)
    }

    /// Draw a line across or down, both ends included. A terminal has no others.
    pub fn line(
        &mut self,
        from: (i64, i64),
        to: (i64, i64),
        look: Attributes,
    ) -> Result<(), Outside> {
        let style = Style {
            color: look.color,
            fill: look.fill,
            ..Style::default()
        };
        if from.0 != to.0 && from.1 != to.1 {
            return Ok(());
        }
        let place = |(h, v): (i64, i64)| (row_of(v), column_of(h));
        let ((top, left), (bottom, right)) = (
            place((from.0.min(to.0), from.1.min(to.1))),
            place((from.0.max(to.0), from.1.max(to.1))),
        );
        // What is above the page does not print. A line is no longer than the text that a
        // page can hold.
        let last = top.max(1).saturating_add(COLUMNS);
        for row in top.max(1)..=bottom.min(last) {
            for column in left..=right.min(COLUMNS - 1) {
                let mut arms = 0;
                for (there, arm) in [
                    (row > top, UP),
                    (row < bottom, DOWN),
                    (column > left, LEFT),
                    (column < right, RIGHT),
                ] {
                    arms |= if there { arm } else { 0 };
                }
                let place = self.lines.entry((row, column)).or_default();
                *place = (place.0 | arms, style);
            }
        }
        if top < 1 {
            Err(Outside::Above)
        } else {
            Ok(())
        }
    }

    /// Draw a shape. A terminal shows its sides that go straight across or down.
    pub fn polygon(
        &mut self,
        mut at: (i64, i64),
        sides: &[[i64; 2]],
        look: Attributes,
    ) -> Result<(), Outside> {
        if sides
            .iter()
            .any(|[across, down]| *across != 0 && *down != 0)
        {
            return Ok(());
        }
        let back = sides.iter().fold([0, 0], |[h, v], [a, d]| [h - a, v - d]);
        for [across, down] in sides.iter().chain([&back]) {
            let to = (at.0 + across, at.1 + down);
            self.line(at, to, look)?;
            at = to;
        }
        Ok(())
    }

    /// The page as text, with at least the rows that `length` has, and leave it empty. It ends
    /// early when it is too much for `reach`.
    pub fn render(
        &mut self,
        length: i64,
        device: Device,
        terminal: Terminal,
        plain: bool,
        reach: &Reach,
        out: &mut Vec<u8>,
    ) {
        // Lines come before the text over them.
        let lines = std::mem::take(&mut self.lines);
        let lines = lines.into_iter().filter(|_| !terminal.undrawn);
        let mut cells = std::mem::take(&mut self.cells);
        let mut looks = std::mem::take(&mut self.looks);
        let lines = lines.map(|((row, column), (arms, style))| {
            let mut space = [0; 4];
            let text = joined(arms, device).encode_utf8(&mut space);
            looks.cell(row, column, text, style, What::Text)
        });
        cells.splice(..0, lines);
        cells.sort_by_key(|c| (c.row, c.column, c.what != What::Ink));
        // Text in the same place has its own background.
        if cells.iter().any(|c| c.what == What::Ink) {
            let over: HashSet<_> = cells
                .iter()
                .filter(|c| c.what == What::Text)
                .map(|c| (c.row, c.column))
                .collect();
            cells.retain(|c| c.what != What::Ink || !over.contains(&(c.row, c.column)));
        }
        if terminal.single {
            cells.reverse();
            cells.dedup_by_key(|c| (c.row, c.column, c.what == What::Text));
            cells.reverse();
        }
        // A page keeps the text below its end, as when `.pl` made it shorter.
        let last = cells.last().map_or(0, |c| i64::from(c.row));
        let rows = last.max(length / VERTICAL);
        let rows = rows.min(i64::from(i32::MAX) / VERTICAL);
        let feeds = terminal.feeds && last < rows;
        let rows = if feeds { last } else { rows };
        looks.render(&cells, rows, (device, terminal, plain), reach, out);
        if feeds {
            out.push(b'\x0c');
        }
    }
}

/// The columns of the longest row. Text past them is left out, as grotty(1)
/// does.
pub(crate) const COLUMNS: i64 = 32767;

/// A page has one for each of its characters, so it is small.
#[derive(Clone, Copy, Debug)]
struct Cell {
    row: i32,
    column: i16,
    what: What,
    /// A character, or a place in `Looks::texts` that comes after all of them.
    text: u32,
    /// A place in `Looks::styles`.
    style: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum What {
    Text,
    /// A hyperlink's control sequence, which takes no room.
    Link,
    /// Only the background changes here.
    Ink,
}

/// What the cells of a page share.
#[derive(Debug, Default)]
struct Looks {
    styles: Vec<Style>,
    places: HashMap<Style, u32>,
    /// The place of the last one that was asked for, which most of the next ones are too.
    last: u32,
    /// The texts that are not one character.
    texts: Vec<Box<str>>,
}

/// The first number that is no character.
const TEXTS: u32 = char::MAX as u32 + 1;

impl Looks {
    fn cell(&mut self, row: i64, column: i64, text: &str, style: Style, what: What) -> Cell {
        if self.styles.get(self.last as usize) != Some(&style) {
            let next = self.styles.len() as u32;
            self.last = *self.places.entry(style).or_insert(next);
            if self.last == next {
                self.styles.push(style);
            }
        }
        let mut chars = text.chars();
        let text = match (chars.next(), chars.next()) {
            (Some(c), None) => c.into(),
            _ => {
                self.texts.push(text.into());
                TEXTS + (self.texts.len() - 1) as u32
            }
        };
        Cell {
            // No page has as many rows.
            row: row.try_into().unwrap_or(i32::MAX),
            column: column.clamp(-COLUMNS, COLUMNS) as i16,
            what,
            text,
            style: self.last,
        }
    }

    /// The text of a cell. One character is written to `space`.
    fn text<'a>(&'a self, cell: &Cell, space: &'a mut [u8; 4]) -> &'a str {
        match char::from_u32(cell.text) {
            Some(c) => c.encode_utf8(space),
            None => &self.texts[(cell.text - TEXTS) as usize],
        }
    }

    fn style(&self, cell: &Cell) -> Style {
        self.styles[cell.style as usize]
    }
}

/// The arms of a line in one character's place.
pub(crate) const UP: u8 = 1;
pub(crate) const DOWN: u8 = 2;
pub(crate) const LEFT: u8 = 4;
pub(crate) const RIGHT: u8 = 8;

/// The character for the lines that meet in one place. A point has no arms.
pub(crate) fn joined(arms: u8, device: Device) -> char {
    let across = arms & (LEFT | RIGHT) != 0;
    let along = arms & (UP | DOWN) != 0;
    match (across, along) {
        (true, false) if device == Device::Utf8 => '─',
        (false, true) if device == Device::Utf8 => '│',
        (true, false) => '-',
        (false, true) => '|',
        _ if device != Device::Utf8 => '+',
        _ => match arms {
            a if a == DOWN | RIGHT => '┌',
            a if a == DOWN | LEFT => '┐',
            a if a == UP | RIGHT => '└',
            a if a == UP | LEFT => '┘',
            a if a == UP | DOWN | RIGHT => '├',
            a if a == UP | DOWN | LEFT => '┤',
            a if a == DOWN | LEFT | RIGHT => '┬',
            a if a == UP | LEFT | RIGHT => '┴',
            _ => '┼',
        },
    }
}

struct Line {
    out: String,
    column: i64,
    style: Style,
    terminal: Terminal,
}

impl Line {
    /// Change to a cell's style, underlining first and bold last.
    fn restyle(&mut self, style: Style) {
        if self.terminal.overstrike || style == self.style {
            return;
        }
        for (new, old, base) in [
            (style.color, self.style.color, 30),
            (style.fill, self.style.fill, 40),
        ] {
            if new == old {
                continue;
            }
            match new {
                Some(color) => self.out += &format!("\x1b[{}m", base + color),
                None => {
                    // No sequence ends one color, so the rest begins again.
                    self.out += "\x1b[0m";
                    if self.style.font.bold() {
                        self.out += "\x1b[1m";
                    }
                    if self.style.font.italic() {
                        self.out += &format!("\x1b[{}m", self.italic());
                    }
                    let other = if base == 30 {
                        self.style.fill.map(|fill| 40 + fill)
                    } else {
                        style.color.map(|color| 30 + color)
                    };
                    if let Some(other) = other {
                        self.out += &format!("\x1b[{other}m");
                    }
                }
            }
        }
        if style.font.italic() != self.style.font.italic() {
            let which = self.italic();
            self.out += &match style.font.italic() {
                true => format!("\x1b[{which}m"),
                false => format!("\x1b[2{which}m"),
            };
        }
        if style.font.bold() != self.style.font.bold() {
            self.out += if style.font.bold() {
                "\x1b[1m"
            } else {
                "\x1b[22m"
            };
        }
        self.style = style;
    }

    fn italic(&self) -> u8 {
        match self.terminal {
            Terminal { slanted: true, .. } => 3,
            Terminal { reversed: true, .. } => 7,
            _ => 4,
        }
    }

    fn go(&mut self, column: i64) {
        if column < self.column {
            let back = (self.column - column) as usize;
            self.out.extend(std::iter::repeat_n('\x08', back));
        } else if column > self.column {
            // Spaces are not underlined, but keep the other attributes.
            if self.style.font.italic() {
                let mut style = self.style;
                style.font = Font::terminal(style.font.bold(), false);
                self.restyle(style);
            }
            if self.terminal.tabs {
                while self.column < column {
                    let stop = self.column / 8 * 8 + 8;
                    if stop > column {
                        break;
                    }
                    self.out.push('\t');
                    self.column = stop;
                }
            }
            let gap = (column - self.column) as usize;
            self.out.extend(std::iter::repeat_n(' ', gap));
        }
        self.column = column;
    }

    fn put(&mut self, cell: &Cell, looks: &Looks) {
        self.go(cell.column.into());
        let new = looks.style(cell);
        if cell.what == What::Ink {
            let mut style = self.style;
            style.fill = new.fill;
            return self.restyle(style);
        }
        self.restyle(new);
        let mut space = [0; 4];
        let mut shown = looks.text(cell, &mut space);
        if cell.what == What::Link {
            if !self.terminal.overstrike {
                self.out += shown;
            }
            return;
        }
        let (bold, italic) = (new.font.bold(), new.font.italic());
        let both = bold && italic;
        let bold = bold && !self.terminal.once && !(both && self.terminal.only_underlined);
        let italic = italic && !self.terminal.bare && !(both && self.terminal.only_bold);
        // The layout counts a mark on its own as a column.
        let alone = is_mark(shown);
        if self.terminal.single {
            shown = shown.rsplit('\x08').next().unwrap_or(shown);
        }
        for c in shown.chars() {
            if c == '\x08' {
                self.out.push(c);
                self.column -= 1;
                continue;
            }
            let columns = crate::character_columns(c);
            if self.terminal.overstrike && columns > 0 {
                let back = std::iter::repeat_n('\x08', columns as usize);
                if italic {
                    self.out.extend(std::iter::repeat_n('_', columns as usize));
                    self.out.extend(back.clone());
                }
                if bold && c != ' ' {
                    self.out.push(c);
                    self.out.extend(back);
                }
            }
            self.out.push(c);
            self.column += if alone { 1 } else { columns };
        }
    }
}

fn is_mark(text: &str) -> bool {
    let mut chars = text.chars();
    let first = chars.next();
    chars.next().is_none() && first.is_some_and(|c| c != '\x08' && crate::character_columns(c) == 0)
}

/// Such a row if each of its characters is one column wide and to the right of the one before
/// it, as in most rows.
fn simple(cells: &[Cell], looks: &Looks) -> Option<String> {
    if cells.first().is_some_and(|cell| cell.column < 0) {
        return None;
    }
    let mut out = String::with_capacity(cells.len() + 16);
    let mut at = 0;
    let mut space = [0; 4];
    for cell in cells.iter().filter(|cell| cell.what == What::Text) {
        let column = i64::from(cell.column);
        let mut chars = looks.text(cell, &mut space).chars();
        let (Some(c), None) = (chars.next(), chars.next()) else {
            return None;
        };
        let narrow = match c {
            ' '..='~' => true,
            '\x08' | '\u{a0}' | '\u{ad}' => false,
            _ => crate::character_columns(c) == 1,
        };
        if !narrow || column < at {
            return None;
        }
        out.extend(std::iter::repeat_n(' ', (column - at) as usize));
        out.push(c);
        at = column + 1;
    }
    out.truncate(out.trim_end_matches(' ').len());
    Some(out)
}

/// A row without fonts. Text printed over other text replaces it, as col(1)
/// with -b has it.
fn plain(cells: &[Cell], looks: &Looks) -> String {
    if let Some(row) = simple(cells, looks) {
        return row;
    }
    let mut row: BTreeMap<i64, char> = BTreeMap::new();
    let mut marks: Vec<(i64, char)> = Vec::new();
    // A terminal cannot go back past its first column, so all of the row moves along.
    let shift = cells
        .first()
        .map_or(0, |cell| i64::from(cell.column.min(0)));
    let mut space = [0; 4];
    for cell in cells.iter().filter(|cell| cell.what == What::Text) {
        let mut column = i64::from(cell.column) - shift;
        let text = looks.text(cell, &mut space);
        if text == "\u{ad}" {
            continue;
        }
        if is_mark(text) {
            row.extend(text.chars().map(|c| (column, c)));
            continue;
        }
        for c in text.chars() {
            match (c, crate::character_columns(c)) {
                ('\x08', _) => column = (column - 1).max(0),
                (_, 0) => marks.push((column - 1, c)),
                // These come out as blanks, as many as they are wide.
                ('\u{a0}' | '\u{3000}', columns) => column += columns,
                (_, columns) => {
                    marks.retain(|(at, _)| *at != column);
                    row.insert(column, c);
                    column += columns;
                }
            }
        }
    }
    let mut out = String::new();
    let mut at = 0;
    for (column, c) in row {
        // The second half of a wide character is not a place for another.
        if column < at {
            continue;
        }
        out.extend(std::iter::repeat_n(' ', (column - at) as usize));
        out.push(c);
        at = column + crate::character_columns(c).max(1);
        out.extend(marks.iter().filter(|m| m.0 == column).map(|m| m.1));
    }
    out.truncate(out.trim_end_matches(' ').len());
    out
}

impl Looks {
    /// Print a page of `rows` rows. The cells are in order.
    fn render(
        &self,
        mut cells: &[Cell],
        rows: i64,
        (device, terminal, without_fonts): (Device, Terminal, bool),
        reach: &Reach,
        out: &mut Vec<u8>,
    ) {
        for row in 1..=rows {
            if !reach.pay(0) {
                return;
            }
            let mut line = Line {
                out: String::new(),
                column: 0,
                style: Style::default(),
                terminal,
            };
            let count = cells.iter().take_while(|c| i64::from(c.row) == row);
            let (here, after) = cells.split_at(count.count());
            cells = after;
            if without_fonts {
                line.out = plain(here, self);
            } else {
                here.iter().for_each(|cell| line.put(cell, self));
            }
            if line.style != Style::default() {
                line.out += "\x1b[0m";
            }
            line.out.push('\n');
            if device == Device::Latin1 {
                out.extend(line.out.chars().map(|c| u8::try_from(c).unwrap_or(b'?')));
            } else {
                out.extend_from_slice(line.out.as_bytes());
            }
        }
    }
}
