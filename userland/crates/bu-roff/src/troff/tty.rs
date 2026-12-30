//! Terminal output: rows of characters, with bold, underlining, and color as
//! ECMA-48 sequences or as overstrikes.
use super::{layout::Style, Device, Font, Settings};
use std::{collections::BTreeMap, rc::Rc};

/// The columns of the longest row. Text past them is left out, as grotty(1)
/// does.
pub(crate) const COLUMNS: i64 = 32767;

#[derive(Clone, Debug)]
pub(crate) struct Cell {
    pub row: i64,
    pub column: i64,
    pub text: Rc<str>,
    pub style: Style,
    /// The text is a hyperlink's control sequence, which takes no room.
    pub link: bool,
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

struct Line<'a> {
    out: String,
    column: i64,
    style: Style,
    settings: &'a Settings,
}

impl Line<'_> {
    /// Change to a cell's style, underlining first and bold last.
    fn restyle(&mut self, style: Style) {
        if self.settings.overstrike || style == self.style {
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
                    self.out += "\x1b[0m";
                    let rest = Style {
                        font: Font::ROMAN,
                        color: style.color.filter(|_| base == 40),
                        fill: None,
                        ..Style::default()
                    };
                    if let Some(color) = rest.color {
                        self.out += &format!("\x1b[{}m", 30 + color);
                    }
                    self.style = rest;
                }
            }
        }
        if style.font.italic() != self.style.font.italic() {
            self.out += match (style.font.italic(), self.settings.slanted) {
                (true, false) => "\x1b[4m",
                (false, false) => "\x1b[24m",
                (true, true) => "\x1b[3m",
                (false, true) => "\x1b[23m",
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

    fn go(&mut self, column: i64) {
        if column < self.column {
            let back = (self.column - column) as usize;
            self.out.extend(std::iter::repeat_n('\x08', back));
        } else if column > self.column {
            // Spaces are not underlined, but may keep the other attributes.
            if self.style.font.italic() || self.style.fill.is_some() {
                let mut style = self.style;
                style.font = Font::terminal(style.font.bold(), false);
                style.fill = None;
                self.restyle(style);
            }
            if self.settings.tabs {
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

    fn put(&mut self, cell: &Cell) {
        self.go(cell.column);
        self.restyle(cell.style);
        if cell.link {
            self.out += &cell.text;
            return;
        }
        let (bold, italic) = (cell.style.font.bold(), cell.style.font.italic());
        // The layout counts a mark on its own as a column.
        let alone = is_mark(&cell.text);
        for c in cell.text.chars() {
            if c == '\x08' {
                self.out.push(c);
                self.column -= 1;
                continue;
            }
            let columns = i64::from(bu_locale::wcwidth(c).max(0));
            if self.settings.overstrike && columns > 0 {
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
    chars.next().is_none() && first.is_some_and(|c| c != '\x08' && bu_locale::wcwidth(c) <= 0)
}

/// A row without fonts. Text printed over other text replaces it, as col(1)
/// with -b has it.
fn plain(cells: &[Cell]) -> String {
    let mut row: BTreeMap<i64, char> = BTreeMap::new();
    let mut marks: Vec<(i64, char)> = Vec::new();
    for cell in cells.iter().filter(|cell| !cell.link) {
        let mut column = cell.column;
        if &*cell.text == "\u{ad}" {
            continue;
        }
        if is_mark(&cell.text) {
            row.extend(cell.text.chars().map(|c| (column, c)));
            continue;
        }
        for c in cell.text.chars() {
            match (c, i64::from(bu_locale::wcwidth(c).max(0))) {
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
        at = column + i64::from(bu_locale::wcwidth(c).max(1));
        out.extend(marks.iter().filter(|m| m.0 == column).map(|m| m.1));
    }
    out.truncate(out.trim_end_matches(' ').len());
    out
}

/// Print a page of `rows` rows. The cells are in order.
pub(crate) fn render(cells: &[Cell], rows: i64, settings: &Settings, out: &mut Vec<u8>) {
    let mut cells = cells.iter().peekable();
    for row in 1..=rows {
        let mut line = Line {
            out: String::new(),
            column: 0,
            style: Style::default(),
            settings,
        };
        if settings.plain {
            let row: Vec<Cell> =
                std::iter::from_fn(|| cells.next_if(|c| c.row == row).cloned()).collect();
            line.out = plain(&row);
        }
        while let Some(cell) = cells.next_if(|c| c.row == row) {
            line.put(cell);
        }
        if line.style != Style::default() {
            line.out += "\x1b[0m";
        }
        line.out.push('\n');
        if settings.device == Device::Latin1 {
            out.extend(line.out.chars().map(|c| u8::try_from(c).unwrap_or(b'?')));
        } else {
            out.extend_from_slice(line.out.as_bytes());
        }
    }
}
