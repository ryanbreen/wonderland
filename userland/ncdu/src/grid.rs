//! The cells of the screen, so that a window can cover a part of the list.
use crate::{options::Scheme, text::width};
use bu_bytes::Charset;
use bu_locale::wcwidth;

/// What a text stands for. The color scheme says how it looks.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Role {
    Text,
    Bold,
    Flag,
    Number,
    Graph,
    Folder,
    /// The title of a window.
    Title,
    /// A key that can be pressed.
    Key,
    /// The first and the last row, and the tab of a window that is open.
    Bar,
    BarBold,
    BarNumber,
    BarKey,
    /// The answer that Enter gives.
    Chosen,
}

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct Style {
    pub fore: Option<u8>,
    pub back: Option<u8>,
    pub bold: bool,
    pub reverse: bool,
}

const BLACK: Option<u8> = Some(0);
const RED: Option<u8> = Some(1);
const GREEN: Option<u8> = Some(2);
const YELLOW: Option<u8> = Some(3);
const BLUE: Option<u8> = Some(4);
const MAGENTA: Option<u8> = Some(5);
const CYAN: Option<u8> = Some(6);
const WHITE: Option<u8> = Some(7);

/// The looks that the recordings of the reference have, also in the line that is selected.
pub fn style(scheme: Scheme, role: Role, selected: bool) -> Style {
    use Role::*;
    let look = |fore, back, bold| Style {
        fore,
        back,
        bold,
        reverse: false,
    };
    let plain = match scheme {
        Scheme::DarkBackground => look(WHITE, BLACK, false),
        _ => Style::default(),
    };
    if scheme == Scheme::Off {
        return Style {
            bold: matches!(role, Bold | Title | Key | BarBold | BarKey),
            reverse: selected || matches!(role, Bar | BarBold | BarNumber | BarKey | Chosen),
            ..plain
        };
    }
    let back = if selected { GREEN } else { plain.back };
    match role {
        Text if selected => look(WHITE, back, true),
        Text => plain,
        Bold => Style {
            bold: true,
            ..plain
        },
        Flag => look(RED, back, false),
        Number | Key => look(YELLOW, back, true),
        Graph => look(MAGENTA, back, false),
        Folder | Title => look(BLUE, back, true),
        Bar => look(BLACK, CYAN, false),
        BarBold => look(BLACK, CYAN, true),
        BarNumber | BarKey => look(YELLOW, CYAN, true),
        // It is not from the scheme.
        Chosen => Style {
            reverse: true,
            ..Style::default()
        },
    }
}

#[derive(Clone, PartialEq, Eq)]
struct Cell {
    /// None in the second column of a wide character.
    c: Option<char>,
    marks: String,
    style: Style,
}

pub struct Grid {
    pub rows: usize,
    pub columns: usize,
    cells: Vec<Cell>,
    scheme: Scheme,
    lines: bool,
    /// Where the cursor stays, counted from 1.
    pub cursor: (usize, usize),
}

impl Grid {
    pub fn new(rows: usize, columns: usize, scheme: Scheme) -> Self {
        let blank = Cell {
            c: Some(' '),
            marks: String::new(),
            style: style(scheme, Role::Text, false),
        };
        Self {
            rows,
            columns,
            cells: vec![blank; rows * columns],
            scheme,
            lines: Charset::of_locale() == Charset::Utf8,
            cursor: (1, 1),
        }
    }

    /// Write a text, as far as there is room, and return the column after it.
    pub fn put(&mut self, row: usize, column: usize, role: Role, text: &str) -> usize {
        self.write(row, column, style(self.scheme, role, false), text)
    }
    pub fn write(&mut self, row: usize, mut column: usize, style: Style, text: &str) -> usize {
        if row >= self.rows {
            return column + width(text);
        }
        for c in text.chars() {
            let wide = wcwidth(c);
            if wide <= 0 {
                // A mark belongs to the letter before it.
                if let Some(at) = (0..column.min(self.columns))
                    .rev()
                    .map(|c| row * self.columns + c)
                    .find(|&at| self.cells[at].c.is_some())
                {
                    self.cells[at].marks.push(c);
                }
                continue;
            }
            let wide = wide as usize;
            if column + wide > self.columns {
                return self.columns;
            }
            for part in 0..wide {
                self.clear_half(row, column + part);
                self.cells[row * self.columns + column + part] = Cell {
                    c: (part == 0).then_some(c),
                    marks: String::new(),
                    style,
                };
            }
            column += wide;
        }
        column
    }
    /// What covers one half of a wide character leaves a blank in the other one.
    fn clear_half(&mut self, row: usize, column: usize) {
        let at = row * self.columns + column;
        if self.cells[at].c.is_none() && column > 0 {
            self.blank(at - 1);
        }
        if column + 1 < self.columns && self.cells[at + 1].c.is_none() {
            self.blank(at + 1);
        }
    }
    fn blank(&mut self, at: usize) {
        self.cells[at].c = Some(' ');
        self.cells[at].marks.clear();
    }
    /// Blanks up to a column.
    pub fn fill(&mut self, row: usize, from: usize, to: usize, style: Style) {
        for column in from..to.min(self.columns) {
            self.write(row, column, style, " ");
        }
    }

    /// A window in the middle. Returns the row and the column of its corner.
    pub fn window(&mut self, rows: usize, columns: usize, title: &str) -> (usize, usize) {
        let top = (self.rows / 2).saturating_sub(rows / 2);
        let left = (self.columns / 2).saturating_sub(columns / 2);
        let [side, line, corners @ ..] = match self.lines {
            true => [
                "\u{2502}", "\u{2500}", "\u{250c}", "\u{2510}", "\u{2514}", "\u{2518}",
            ],
            false => ["|", "-", "+", "+", "+", "+"],
        };
        let inner = columns.saturating_sub(2);
        for row in 0..rows {
            let (left_side, middle, right_side) = match row {
                0 => (corners[0], line, corners[1]),
                row if row + 1 == rows => (corners[2], line, corners[3]),
                _ => (side, " ", side),
            };
            let text = [left_side, &middle.repeat(inner), right_side].concat();
            self.put(top + row, left, Role::Text, &text);
        }
        self.put(top, left + 4, Role::Title, title);
        (top, left)
    }

    /// The rows as a terminal takes them. Blanks at the end that look like nothing are left out.
    pub fn to_lines(&self) -> Vec<Vec<u8>> {
        let nothing = Style::default();
        let lines = self.cells.chunks(self.columns.max(1)).map(|cells| {
            let is_seen = |cell: &Cell| cell.c != Some(' ') || cell.style != nothing;
            let end = cells.iter().rposition(is_seen).map_or(0, |i| i + 1);
            let (mut line, mut now) = (String::new(), nothing);
            for cell in &cells[..end] {
                let Some(c) = cell.c else { continue };
                if cell.style != now {
                    now = cell.style;
                    line.push_str("\x1b[0");
                    for (code, on) in [("1", now.bold), ("7", now.reverse)] {
                        if on {
                            line.push(';');
                            line.push_str(code);
                        }
                    }
                    for (base, color) in [(30, now.fore), (40, now.back)] {
                        if let Some(color) = color {
                            line.push_str(&format!(";{}", base + color));
                        }
                    }
                    line.push('m');
                }
                line.push(c);
                line.push_str(&cell.marks);
            }
            if now != nothing {
                line.push_str("\x1b(B\x1b[m");
            }
            line.into_bytes()
        });
        lines.collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_covers_half_of_a_wide_character() {
        let mut grid = Grid::new(1, 8, Scheme::Off);
        grid.put(0, 0, Role::Text, "a\u{65e5}\u{65e5}\u{65e5}bcd");
        // The last character would not fit.
        assert_eq!(grid.to_lines(), ["a\u{65e5}\u{65e5}\u{65e5}b".as_bytes()]);
        grid.put(0, 2, Role::Bold, "xy");
        grid.put(0, 4, Role::Text, "e\u{301}");
        let line = "a \x1b[0;1mxy\x1b[0me\u{301}\u{65e5}b";
        assert_eq!(grid.to_lines(), [line.as_bytes()]);
    }
}
