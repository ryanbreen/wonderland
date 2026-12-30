//! The cells of a screen, on which boxes lie one over the other.
use crate::text::{clusters, width};
use bu_bytes::Charset;

/// The colors have the numbers of a terminal: black, red, green, yellow, blue, magenta, cyan,
/// and white, and from 8 on the bright ones.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub struct Style {
    pub fore: Option<u8>,
    pub back: Option<u8>,
    pub bold: bool,
    pub underline: bool,
    pub reverse: bool,
}

pub const BLACK: u8 = 0;
pub const RED: u8 = 1;
pub const GREEN: u8 = 2;
pub const YELLOW: u8 = 3;
pub const BLUE: u8 = 4;
pub const MAGENTA: u8 = 5;
pub const CYAN: u8 = 6;
pub const WHITE: u8 = 7;

impl Style {
    pub const PLAIN: Self = Self {
        fore: None,
        back: None,
        bold: false,
        underline: false,
        reverse: false,
    };
    pub const fn new(fore: u8, back: u8) -> Self {
        Self {
            fore: Some(fore),
            back: Some(back),
            ..Self::PLAIN
        }
    }
    pub const fn bold(self) -> Self {
        Self { bold: true, ..self }
    }
    pub const fn reversed(self) -> Self {
        Self {
            reverse: true,
            ..self
        }
    }
    /// Append the sequence that selects it, whatever was selected before.
    fn select(self, line: &mut Vec<u8>, colors: u16) {
        line.extend(b"\x1b[0");
        // Terminals of eight colors have the bright ones as bold letters.
        let bright = colors < 16 && self.fore.is_some_and(|c| c > WHITE);
        for (code, on) in [
            (b'1', self.bold || bright),
            (b'4', self.underline),
            (b'7', self.reverse),
        ] {
            if on {
                line.extend([b';', code]);
            }
        }
        for (base, color) in [(b'3', self.fore), (b'4', self.back)] {
            match color {
                None => {}
                Some(color) if color <= WHITE || colors < 16 => {
                    line.extend([b';', base, b'0' + (color & 7)]);
                }
                Some(color) => line.extend(format!(";{}8;5;{color}", char::from(base)).bytes()),
            }
        }
        line.push(b'm');
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
struct Cell {
    /// Empty in the second column of a wide character.
    text: String,
    style: Style,
}

/// How the lines of a frame reach the terminal.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lines {
    Unicode,
    /// The line drawing set of the DEC terminals, for a locale without the characters.
    Dec,
    Ascii,
}

pub const HORIZONTAL: &str = "\u{2500}";
pub const VERTICAL: &str = "\u{2502}";
pub const TEE_LEFT: &str = "\u{251c}";
pub const TEE_RIGHT: &str = "\u{2524}";
pub const CORNERS: [&str; 4] = ["\u{250c}", "\u{2510}", "\u{2514}", "\u{2518}"];

/// The characters for frames and bars, the letters of the DEC set for them as in vt100(4) and
/// terminfo(5), and what is left of them in ASCII.
const DRAWN: [(&str, u8, u8); 19] = [
    (HORIZONTAL, b'q', b'-'),
    (VERTICAL, b'x', b'|'),
    (CORNERS[0], b'l', b'+'),
    (CORNERS[1], b'k', b'+'),
    (CORNERS[2], b'm', b'+'),
    (CORNERS[3], b'j', b'+'),
    (TEE_LEFT, b't', b'+'),
    (TEE_RIGHT, b'u', b'+'),
    ("\u{252c}", b'w', b'+'),
    ("\u{2534}", b'v', b'+'),
    ("\u{253c}", b'n', b'+'),
    ("\u{2592}", b'a', b':'),
    ("\u{25ae}", b'0', b'#'),
    ("\u{2191}", b'-', b'^'),
    ("\u{2193}", b'.', b'v'),
    ("\u{2190}", b',', b'<'),
    ("\u{2192}", b'+', b'>'),
    ("\u{25c6}", b'`', b'+'),
    ("\u{b7}", b'~', b'o'),
];

/// A part of the screen.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Area {
    pub top: usize,
    pub left: usize,
    pub rows: usize,
    pub columns: usize,
}
impl Area {
    pub fn new(top: usize, left: usize, rows: usize, columns: usize) -> Self {
        Self {
            top,
            left,
            rows,
            columns,
        }
    }
    pub fn bottom(self) -> usize {
        self.top + self.rows
    }
    pub fn right(self) -> usize {
        self.left + self.columns
    }
    pub fn contains(self, row: usize, column: usize) -> bool {
        (self.top..self.bottom()).contains(&row) && (self.left..self.right()).contains(&column)
    }
    /// What a frame leaves inside.
    pub fn inside(self) -> Self {
        Self {
            top: self.top + 1,
            left: self.left + 1,
            rows: self.rows.saturating_sub(2),
            columns: self.columns.saturating_sub(2),
        }
    }
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Grid {
    pub rows: usize,
    pub columns: usize,
    cells: Vec<Cell>,
    /// Where the cursor stays, counted from 0, and whether it is seen.
    pub cursor: (usize, usize),
    pub cursor_shown: bool,
}

impl Grid {
    pub fn new(rows: usize, columns: usize, style: Style) -> Self {
        let blank = Cell {
            text: " ".to_owned(),
            style,
        };
        Self {
            rows,
            columns,
            cells: vec![blank; rows * columns],
            cursor: (0, 0),
            cursor_shown: false,
        }
    }

    /// Write a text, as far as there is room, and return the column after it.
    pub fn put(&mut self, row: usize, column: usize, style: Style, text: &str) -> usize {
        self.put_within(row, column, self.columns, style, text)
    }

    /// The same, with a column that it does not reach.
    pub fn put_within(
        &mut self,
        row: usize,
        mut column: usize,
        end: usize,
        style: Style,
        text: &str,
    ) -> usize {
        let end = end.min(self.columns);
        if row >= self.rows {
            return column;
        }
        for part in clusters(text) {
            let wide = width(part);
            if wide == 0 {
                // A mark without a letter.
                continue;
            }
            if column + wide > end {
                break;
            }
            for half in 0..wide {
                self.clear_half(row, column + half);
                self.cells[row * self.columns + column + half] = Cell {
                    text: match half {
                        0 => part.to_owned(),
                        _ => String::new(),
                    },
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
        if self.cells[at].text.is_empty() && column > 0 {
            " ".clone_into(&mut self.cells[at - 1].text);
        }
        if column + 1 < self.columns && self.cells[at + 1].text.is_empty() {
            " ".clone_into(&mut self.cells[at + 1].text);
        }
    }

    pub fn fill(&mut self, area: Area, style: Style) {
        self.fill_with(area, style, " ");
    }
    pub fn fill_with(&mut self, area: Area, style: Style, text: &str) {
        for row in area.top..area.bottom().min(self.rows) {
            for column in area.left..area.right().min(self.columns) {
                self.put(row, column, style, text);
            }
        }
    }

    /// A frame, whose upper and left lines can look different from the others.
    pub fn frame(&mut self, area: Area, upper: Style, lower: Style) {
        self.frame_of(area, upper, lower, HORIZONTAL, VERTICAL, CORNERS);
    }

    /// The same of other characters.
    pub fn frame_of(
        &mut self,
        area: Area,
        upper: Style,
        lower: Style,
        horizontal: &str,
        vertical: &str,
        corners: [&str; 4],
    ) {
        if area.rows < 2 || area.columns < 2 {
            return;
        }
        let (bottom, right) = (area.bottom() - 1, area.right() - 1);
        for column in area.left + 1..right {
            self.put(area.top, column, upper, horizontal);
            self.put(bottom, column, lower, horizontal);
        }
        for row in area.top + 1..bottom {
            self.put(row, area.left, upper, vertical);
            self.put(row, right, lower, vertical);
        }
        for (corner, row, column, style) in [
            (corners[0], area.top, area.left, upper),
            (corners[1], area.top, right, lower),
            (corners[2], bottom, area.left, upper),
            (corners[3], bottom, right, lower),
        ] {
            self.put(row, column, style, corner);
        }
    }

    /// Take a part of another screen of the same size.
    pub fn take(&mut self, area: Area, from: &Self) {
        if (self.rows, self.columns) != (from.rows, from.columns) {
            return;
        }
        let right = area.right().min(self.columns);
        if area.left >= right {
            return;
        }
        for row in area.top..area.bottom().min(self.rows) {
            let (first, end) = (row * self.columns + area.left, row * self.columns + right);
            // Half of a wide character at an edge is a blank, on both sides of it.
            let has_next = right < self.columns;
            if area.left > 0 && self.cells[first].text.is_empty() {
                " ".clone_into(&mut self.cells[first - 1].text);
            }
            if has_next && self.cells[end].text.is_empty() {
                " ".clone_into(&mut self.cells[end].text);
            }
            self.cells[first..end].clone_from_slice(&from.cells[first..end]);
            if self.cells[first].text.is_empty() {
                " ".clone_into(&mut self.cells[first].text);
            }
            if has_next && from.cells[end].text.is_empty() {
                " ".clone_into(&mut self.cells[end - 1].text);
            }
        }
    }

    /// Take all from another screen that is not in this part of it, nor in so many last rows.
    pub fn restore_around(&mut self, own: Area, last: usize, from: &Self) {
        let end = self.rows.saturating_sub(last);
        for (top, left, bottom, right) in [
            (0, 0, own.top, self.columns),
            (own.top, 0, own.bottom(), own.left),
            (own.top, own.right(), own.bottom(), self.columns),
            (own.bottom(), 0, end, self.columns),
        ] {
            let rows = bottom.min(end).saturating_sub(top);
            self.take(Area::new(top, left, rows, right.saturating_sub(left)), from);
        }
    }

    /// Change how cells look and keep what they say.
    pub fn style_at(&self, row: usize, column: usize) -> Style {
        let is_inside = row < self.rows && column < self.columns;
        match is_inside {
            true => self.cells[row * self.columns + column].style,
            false => Style::PLAIN,
        }
    }

    pub fn restyle(&mut self, area: Area, change: impl Fn(Style) -> Style) {
        for row in area.top..area.bottom().min(self.rows) {
            for column in area.left..area.right().min(self.columns) {
                let cell = &mut self.cells[row * self.columns + column];
                cell.style = change(cell.style);
            }
        }
    }

    /// The rows as a terminal takes them. Each of them is written to its end, so that nothing
    /// depends on the color with which a terminal erases.
    pub fn to_lines(&self, lines: Lines, colors: u16) -> Vec<Vec<u8>> {
        let row = |cells: &[Cell]| {
            let (mut line, mut now, mut drawing) = (Vec::new(), None, false);
            for cell in cells {
                if cell.text.is_empty() {
                    continue;
                }
                if now != Some(cell.style) {
                    now = Some(cell.style);
                    cell.style.select(&mut line, colors);
                }
                let drawn = DRAWN.iter().find(|&&(text, ..)| text == cell.text);
                let drawn = drawn.filter(|_| lines != Lines::Unicode);
                let to_draw = drawn.is_some() && lines == Lines::Dec;
                if drawing != to_draw {
                    drawing = to_draw;
                    line.extend(if drawing { b"\x1b(0" } else { b"\x1b(B" });
                }
                match drawn {
                    Some(&(_, dec, ascii)) => line.push(if to_draw { dec } else { ascii }),
                    None => line.extend(cell.text.as_bytes()),
                }
            }
            line.extend(b"\x1b(B\x1b[m");
            line
        };
        self.cells.chunks(self.columns.max(1)).map(row).collect()
    }
}

impl Lines {
    /// What the locale and the terminal have.
    pub fn of_terminal(term: &str) -> Self {
        if Charset::of_locale() == Charset::Utf8 {
            return Self::Unicode;
        }
        match term {
            "dumb" | "cygwin" | "pcansi" | "ansi" => Self::Ascii,
            _ => Self::Dec,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_box_covers_half_of_a_wide_character() {
        let mut grid = Grid::new(1, 6, Style::PLAIN);
        grid.put(0, 0, Style::PLAIN, "a\u{65e5}\u{65e5}\u{65e5}");
        let line = |grid: &Grid| {
            let line = grid.to_lines(Lines::Dec, 8).remove(0);
            String::from_utf8(line).expect("text")
        };
        // The last character would not fit.
        assert_eq!(line(&grid), "\x1b[0ma\u{65e5}\u{65e5} \x1b(B\x1b[m");
        grid.put(0, 2, Style::new(RED, WHITE).bold(), VERTICAL);
        assert_eq!(
            line(&grid),
            "\x1b[0ma \x1b[0;1;31;47m\x1b(0x\x1b[0m\x1b(B\u{65e5} \x1b(B\x1b[m"
        );
        // So does the edge of a part from another screen, on both sides.
        let mut wide = Grid::new(1, 6, Style::PLAIN);
        wide.put(0, 0, Style::PLAIN, "\u{65e5}\u{65e5}\u{65e5}");
        let mut plain = Grid::new(1, 6, Style::PLAIN);
        plain.put(0, 0, Style::PLAIN, "abcdef");
        let mut both = plain.clone();
        both.take(Area::new(0, 1, 1, 4), &wide);
        assert_eq!(line(&both), "\x1b[0ma \u{65e5} f\x1b(B\x1b[m");
        wide.take(Area::new(0, 1, 1, 4), &plain);
        assert_eq!(line(&wide), "\x1b[0m bcde \x1b(B\x1b[m");
    }
}
