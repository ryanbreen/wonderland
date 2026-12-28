//! The screen in cells, and the bytes that turn one picture of it into the next. A monitor
//! that runs all day over a slow line sends only what changed, in the shortest form.
use std::io::Write;

/// No color of its own: the terminal's.
pub const PLAIN: u8 = 255;

pub const BOLD: u8 = 1;
pub const DIM: u8 = 2;
pub const REVERSE: u8 = 4;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Style {
    pub fg: u8,
    pub bg: u8,
    pub attributes: u8,
}
pub const NORMAL: Style = Style {
    fg: PLAIN,
    bg: PLAIN,
    attributes: 0,
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Cell {
    /// NUL is the second half of a wide character.
    pub ch: char,
    /// A mark that joins the character, or NUL.
    pub mark: char,
    pub style: Style,
}
impl Cell {
    fn blank(style: Style) -> Self {
        Self {
            ch: ' ',
            mark: '\0',
            style,
        }
    }
    fn is_blank(&self) -> bool {
        self.ch == ' ' && self.mark == '\0' && self.style.attributes & REVERSE == 0
    }
    /// Whether the two look the same. A space shows no letters.
    fn looks(&self, other: &Self) -> bool {
        self == other || self.is_blank() && other.is_blank() && self.style.bg == other.style.bg
    }
}

/// One line of text, with a style for each character.
#[derive(Clone, Default, Debug)]
pub struct Line(pub Vec<(char, Style)>);
impl Line {
    pub fn new(text: &str, style: Style) -> Self {
        let mut line = Self::default();
        line.push(text, style);
        line
    }
    pub fn push(&mut self, text: &str, style: Style) {
        self.0.extend(text.chars().map(|c| (c, style)));
    }
    pub fn text(&self) -> String {
        self.0.iter().map(|(c, _)| *c).collect()
    }
    pub fn paint(&mut self, from: usize, to: usize, style: Style) {
        let to = to.min(self.0.len());
        for (_, s) in self.0.get_mut(from..to).unwrap_or_default() {
            *s = style;
        }
    }
}

pub struct Grid {
    pub rows: usize,
    pub cols: usize,
    cells: Vec<Cell>,
}
impl Grid {
    pub fn new(rows: usize, cols: usize, style: Style) -> Self {
        Self {
            rows,
            cols,
            cells: vec![Cell::blank(style); rows * cols],
        }
    }
    pub fn clear(&mut self, style: Style) {
        self.cells.fill(Cell::blank(style));
    }
    pub fn row(&self, row: usize) -> &[Cell] {
        &self.cells[row * self.cols..][..self.cols]
    }
    pub fn fill(&mut self, row: usize, from: usize, to: usize, ch: char, style: Style) {
        if row < self.rows {
            for col in from..to.min(self.cols) {
                self.cells[row * self.cols + col] = Cell {
                    ch,
                    mark: '\0',
                    style,
                };
            }
        }
    }
    /// Put a character in columns before `end`, and give the column after it. It is left out
    /// where it has no room.
    pub fn put(&mut self, row: usize, col: usize, end: usize, ch: char, style: Style) -> usize {
        let end = end.min(self.cols);
        let width = match ch {
            ' '..='~' => 1,
            _ => bu_locale::wcwidth(ch),
        };
        if row >= self.rows {
            return col;
        }
        let at = row * self.cols + col;
        match width {
            0 if ch != '\0' && col > 0 && col <= end => {
                let before = if self.cells[at - 1].ch == '\0' && col > 1 {
                    at - 2
                } else {
                    at - 1
                };
                self.cells[before].mark = ch;
                col
            }
            1 if col < end => {
                self.cells[at] = Cell {
                    ch,
                    mark: '\0',
                    style,
                };
                col + 1
            }
            2 if col + 1 < end => {
                self.cells[at] = Cell {
                    ch,
                    mark: '\0',
                    style,
                };
                self.cells[at + 1] = Cell {
                    ch: '\0',
                    mark: '\0',
                    style,
                };
                col + 2
            }
            2 if col < end => {
                self.cells[at] = Cell::blank(style);
                col + 1
            }
            _ => col,
        }
    }
    pub fn text(&mut self, row: usize, col: usize, end: usize, text: &str, style: Style) -> usize {
        text.chars()
            .fold(col, |col, c| self.put(row, col, end, c, style))
    }
    /// A line from its character `skip` on.
    pub fn line(&mut self, row: usize, col: usize, end: usize, line: &Line, skip: usize) -> usize {
        line.0
            .iter()
            .skip(skip)
            .fold(col, |col, &(c, style)| self.put(row, col, end, c, style))
    }
}

/// What the terminal can do beyond the common control sequences.
#[derive(Clone, Copy, Debug)]
pub struct Terminal {
    /// 0 without colors, 8, or more, where the bright ones are colors of their own.
    pub colors: u16,
    /// Whether it has dim text.
    pub dims: bool,
    /// Whether it repeats a character (REP) and erases some (ECH).
    pub repeats: bool,
    /// Whether an erased cell takes the background that is set.
    pub erases_in_color: bool,
}

/// What the terminal shows, and where its cursor and its style stand.
pub struct Painter {
    shown: Option<Grid>,
    at: Option<(usize, usize)>,
    style: Option<Style>,
    terminal: Terminal,
}
/// As many bytes as a move of the cursor can take.
const FAR: usize = 10;
impl Painter {
    pub fn new(terminal: Terminal) -> Self {
        Self {
            shown: None,
            at: None,
            style: None,
            terminal,
        }
    }
    /// The terminal shows something else by now: the next picture is drawn whole.
    pub fn forget(&mut self) {
        (self.shown, self.at, self.style) = (None, None, None);
    }

    fn sgr(&self, style: Style, out: &mut Vec<u8>) {
        let Style { fg, bg, attributes } = style;
        let mut word = Vec::new();
        let before = self.style;
        // Only a full reset ends an attribute.
        let reset = before.is_none_or(|b| {
            b.attributes & !attributes != 0
                || (b.fg != PLAIN && fg == PLAIN && b.bg != PLAIN && bg == PLAIN)
        });
        let old = if reset {
            word.push(String::new());
            NORMAL
        } else {
            before.unwrap_or(NORMAL)
        };
        for (bit, code) in [(BOLD, "1"), (DIM, "2"), (REVERSE, "7")] {
            if bit == DIM && !self.terminal.dims {
                continue;
            }
            if attributes & !old.attributes & bit != 0 {
                word.push(code.into());
            }
        }
        if self.terminal.colors > 0 {
            for (new, old, base) in [(fg, old.fg, 30u16), (bg, old.bg, 40)] {
                if new != old {
                    word.push(
                        match new {
                            PLAIN => base + 9,
                            0..8 => base + u16::from(new),
                            _ => base + 60 + u16::from(new - 8),
                        }
                        .to_string(),
                    );
                }
            }
        }
        if !word.is_empty() {
            out.extend_from_slice(b"\x1b[");
            out.extend_from_slice(word.join(";").as_bytes());
            out.push(b'm');
        }
    }
    fn set(&mut self, style: Style, out: &mut Vec<u8>) {
        if self.style != Some(style) {
            self.sgr(style, out);
            self.style = Some(style);
        }
    }

    /// Move to a cell in the shortest way. Cells on the way that have the style that is set
    /// can be written again.
    fn go(&mut self, row: usize, col: usize, next: &Grid, out: &mut Vec<u8>) {
        if self.at == Some((row, col)) {
            return;
        }
        let mut best = format!("\x1b[{};{}H", row + 1, col + 1).into_bytes();
        if col == 0 {
            best = format!("\x1b[{}H", row + 1).into_bytes();
        }
        if let Some((r, c)) = self.at.filter(|&(r, c)| c < next.cols && r <= row) {
            // Down with line feeds, which keep the column, and then along the row.
            let mut offer = |start: usize, mut way: Vec<u8>| {
                if row - r > 3 {
                    return;
                }
                way.extend(std::iter::repeat_n(b'\n', row - r));
                match col {
                    _ if col == start => (),
                    _ if col > start => {
                        let cells = &next.row(row)[start..col];
                        let same = cells.iter().all(|c| {
                            Some(c.style) == self.style && c.ch.is_ascii() && c.ch != '\0'
                        });
                        if same && cells.len() < 5 {
                            way.extend(cells.iter().map(|c| c.ch as u8));
                        } else if col - start == 1 {
                            way.extend_from_slice(b"\x1b[C");
                        } else {
                            way.extend_from_slice(format!("\x1b[{}C", col - start).as_bytes());
                        }
                    }
                    _ if start - col < 4 => way.extend(std::iter::repeat_n(8, start - col)),
                    _ => way.extend_from_slice(format!("\x1b[{}D", start - col).as_bytes()),
                }
                if way.len() < best.len() {
                    best = way;
                }
            };
            offer(c, Vec::new());
            offer(0, vec![b'\r']);
        }
        out.extend_from_slice(&best);
        self.at = Some((row, col));
    }

    /// Write the cells of a row from `from` to `to`.
    fn write(&mut self, next: &Grid, row: usize, from: usize, to: usize, out: &mut Vec<u8>) {
        let cells = next.row(row);
        let mut col = from;
        while col < to {
            let cell = cells[col];
            let run = cells[col..to]
                .iter()
                .take_while(|c| c.looks(&cell) && c.mark == '\0')
                .count();
            // A blank has no letters to color.
            let style = match self.style {
                Some(now)
                    if cell.is_blank()
                        && now.bg == cell.style.bg
                        && now.attributes & REVERSE == 0 =>
                {
                    now
                }
                _ => cell.style,
            };
            self.go(row, col, next, out);
            self.set(style, out);
            let erases = self.terminal.erases_in_color || style.bg == PLAIN;
            if cell.is_blank() && erases && col + run == next.cols && run > 3 {
                out.extend_from_slice(b"\x1b[K");
                return;
            }
            if cell.is_blank() && erases && self.terminal.repeats && run > 2 * FAR {
                let _ = write!(out, "\x1b[{run}X");
                col += run;
                continue;
            }
            let mut text = [0; 4];
            let text = cell.ch.encode_utf8(&mut text).as_bytes();
            if self.terminal.repeats && run * text.len() > text.len() + 6 {
                out.extend_from_slice(text);
                let _ = write!(out, "\x1b[{}b", run - 1);
                col += run;
            } else {
                if cell.ch != '\0' {
                    out.extend_from_slice(text);
                }
                if cell.mark != '\0' {
                    let _ = write!(out, "{}", cell.mark);
                }
                col += 1;
            }
            self.at = (col < next.cols).then_some((row, col));
        }
    }

    /// Move the rows that only stand higher or lower now, as those of a list do when a process
    /// comes or goes: the terminal does it for a few bytes.
    fn scroll(&mut self, old: &mut Grid, next: &Grid, out: &mut Vec<u8>) {
        /// How far rows are looked for, and the bytes that a move takes.
        const FARTHEST: usize = 8;
        const MOVE: isize = 25;
        let erased = Cell::blank(Style {
            bg: match self.terminal.erases_in_color {
                true => next.cells.last().map_or(PLAIN, |c| c.style.bg),
                false => PLAIN,
            },
            ..NORMAL
        });
        let blank = vec![erased; next.cols];
        let cost = |was: &[Cell], is: &[Cell]| {
            let (mut sum, mut same) = (0, true);
            for (was, is) in was.iter().zip(is) {
                let looks = was.looks(is);
                sum += isize::from(!looks) + 6 * isize::from(same && !looks);
                same = looks;
            }
            sum
        };
        let rows = next.rows;
        let now: Vec<isize> = (0..rows).map(|r| cost(old.row(r), next.row(r))).collect();
        if now.iter().filter(|&&c| c > 0).count() < 3 {
            return;
        }
        let new: Vec<isize> = (0..rows).map(|r| cost(&blank, next.row(r))).collect();
        // What is saved, by how many rows, whether up, and the first and last row of the part.
        let mut best = (0, 0, false, 0, 0);
        for by in 1..=FARTHEST.min(rows / 2) {
            for up in [true, false] {
                // The rows from `top` to `end` stand in another place, and `by` rows are new.
                let (mut sum, mut top) = (0, 0);
                for row in 0..rows - by {
                    let (is, was) = if up { (row, row + by) } else { (row + by, row) };
                    if sum <= 0 {
                        (sum, top) = (0, row);
                    }
                    sum += now[is] - cost(old.row(was), next.row(is));
                    let end = row + by;
                    let shown = if up {
                        end + 1 - by..end + 1
                    } else {
                        top..top + by
                    };
                    let saved = sum - MOVE + shown.map(|r| now[r] - new[r]).sum::<isize>();
                    if saved > best.0 {
                        best = (saved, by, up, top, end);
                    }
                }
            }
        }
        let (saved, by, up, top, end) = best;
        if saved == 0 {
            return;
        }
        self.set(erased.style, out);
        let _ = write!(out, "\x1b[{};{}r", top + 1, end + 1);
        if up {
            let _ = write!(out, "\x1b[{}H", end + 1);
            out.extend(std::iter::repeat_n(b'\n', by));
        } else {
            let _ = write!(out, "\x1b[{}H", top + 1);
            out.extend(b"\x1bM".repeat(by));
        }
        out.extend_from_slice(b"\x1b[r");
        self.at = None;
        let part = &mut old.cells[top * next.cols..(end + 1) * next.cols];
        let cells = by * next.cols;
        if up {
            part.copy_within(cells.., 0);
            let from = part.len() - cells;
            part[from..].fill(erased);
        } else {
            part.copy_within(..part.len() - cells, cells);
            part[..cells].fill(erased);
        }
    }

    /// The bytes that make the terminal show this. The cursor stays where the last ones end.
    pub fn paint(&mut self, next: &Grid, out: &mut Vec<u8>) {
        let old = match self.shown.take() {
            Some(mut old) if (old.rows, old.cols) == (next.rows, next.cols) => {
                self.scroll(&mut old, next, out);
                old
            }
            _ => {
                self.style = None;
                self.set(NORMAL, out);
                out.extend_from_slice(b"\x1b[H\x1b[2J");
                self.at = Some((0, 0));
                Grid::new(next.rows, next.cols, NORMAL)
            }
        };
        for row in 0..next.rows {
            let (was, is) = (old.row(row), next.row(row));
            if was == is {
                continue;
            }
            // A wide character is written whole.
            let differs = |col: usize| {
                !was[col].looks(&is[col])
                    || is[col].ch == '\0' && !was[col - 1].looks(&is[col - 1])
                    || is
                        .get(col + 1)
                        .is_some_and(|c| c.ch == '\0' && !was[col + 1].looks(c))
            };
            let mut col = 0;
            while let Some(from) = (col..next.cols).find(|&c| differs(c)) {
                let mut to = from + 1;
                // A short gap costs less than a move over it, if it needs no style of its own.
                loop {
                    while to < next.cols && differs(to) {
                        to += 1;
                    }
                    let gap = (to..next.cols).take_while(|&c| !differs(c)).count();
                    let one = is[to - 1].style;
                    let cheap = gap < 4
                        && to + gap < next.cols
                        && is[to..to + gap].iter().all(|c| {
                            (c.style == one || c.is_blank() && c.style.bg == one.bg)
                                && c.ch.is_ascii()
                        });
                    if !cheap {
                        break;
                    }
                    to += gap;
                }
                self.write(next, row, from, to, out);
                col = to;
            }
        }
        let mut now = old;
        now.cells.copy_from_slice(&next.cells);
        self.shown = Some(now);
    }

    /// The cursor, for a line that is being typed, or out of the way.
    pub fn cursor(&mut self, row: usize, col: usize, next: &Grid, out: &mut Vec<u8>) {
        self.go(row, col.min(next.cols.saturating_sub(1)), next, out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FULL: Terminal = Terminal {
        colors: 256,
        dims: true,
        repeats: true,
        erases_in_color: true,
    };

    #[test]
    fn only_what_changed_is_sent() {
        let mut painter = Painter::new(FULL);
        let mut grid = Grid::new(3, 40, NORMAL);
        let mut out = Vec::new();
        painter.paint(&grid, &mut out);
        assert_eq!(out, b"\x1b[m\x1b[H\x1b[2J");
        out.clear();
        painter.paint(&grid, &mut out);
        assert!(out.is_empty());
        grid.text(1, 10, 40, "12.5", NORMAL);
        painter.paint(&grid, &mut out);
        assert_eq!(out, b"\n\x1b[10C12.5");
        out.clear();
        grid.text(1, 10, 40, "12.6", NORMAL);
        painter.paint(&grid, &mut out);
        assert_eq!(out, b"\x086");
        out.clear();
        let red = Style { fg: 1, ..NORMAL };
        grid.text(2, 0, 40, &"|".repeat(30), red);
        painter.paint(&grid, &mut out);
        assert_eq!(out, b"\r\n\x1b[31m|\x1b[29b");
    }

    #[test]
    fn rows_that_move_are_not_sent_again() {
        let list = |from: usize| {
            let mut grid = Grid::new(9, 60, NORMAL);
            for row in 2..8 {
                grid.text(row, 0, 60, &format!("{:>30}", (from + row) * 1111), NORMAL);
            }
            grid
        };
        let mut painter = Painter::new(FULL);
        let mut out = Vec::new();
        painter.paint(&list(10), &mut out);
        out.clear();
        painter.paint(&list(11), &mut out);
        let text = String::from_utf8_lossy(&out);
        assert_eq!(text, "\x1b[3;8r\x1b[8H\n\x1b[r\x1b[8;26H19998");
        out.clear();
        painter.paint(&list(10), &mut out);
        let text = String::from_utf8_lossy(&out);
        assert_eq!(text, "\x1b[3;8r\x1b[3H\x1bM\x1b[r\x1b[3;26H13332");
    }

    #[test]
    fn a_wide_character_is_replaced_whole() {
        let mut painter = Painter::new(FULL);
        let mut grid = Grid::new(1, 10, NORMAL);
        grid.text(0, 0, 10, "a日b", NORMAL);
        let mut out = Vec::new();
        painter.paint(&grid, &mut out);
        out.clear();
        grid.text(0, 0, 10, "a本b", NORMAL);
        painter.paint(&grid, &mut out);
        // Writing the letter before it again is shorter than going over it.
        assert_eq!(out, "\ra本".as_bytes());
        // One that has only half its room left is a blank.
        assert_eq!(grid.text(0, 9, 10, "日", NORMAL), 10);
        assert_eq!(grid.row(0)[9].ch, ' ');
    }
}
