//! Styled rows of cells, and the layout of a text in them.
use super::*;
use std::ops::Range;

#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub(super) struct Style {
    pub fg: Option<u8>,
    pub bg: Option<u8>,
    pub bold: bool,
    pub italic: bool,
    pub reverse: bool,
}
impl Style {
    pub const PLAIN: Style = Style {
        fg: None,
        bg: None,
        bold: false,
        italic: false,
        reverse: false,
    };
    pub const REVERSE: Style = Style {
        reverse: true,
        ..Style::PLAIN
    };
    pub const BOLD: Style = Style {
        bold: true,
        ..Style::PLAIN
    };
    pub const fn colors(fg: u8, bg: u8) -> Style {
        Style {
            fg: Some(fg),
            bg: Some(bg),
            ..Style::PLAIN
        }
    }
    /// Select this rendition with the SGR codes of console_codes(4).
    fn select(self, out: &mut Vec<u8>) {
        out.extend(b"\x1b[0");
        for (on, code) in [(self.bold, 1), (self.italic, 3), (self.reverse, 7)] {
            if on {
                out.extend(format!(";{code}").bytes())
            }
        }
        for (color, base) in [(self.fg, 30), (self.bg, 40)] {
            match color {
                None => (),
                Some(n @ 0..=7) => out.extend(format!(";{}", base + n).bytes()),
                Some(n) => out.extend(format!(";{};5;{n}", base + 8).bytes()),
            }
        }
        out.push(b'm');
    }
}
struct Cell {
    text: Range<usize>,
    style: Style,
}
/// One screen row. A wide character fills its first cell; the next is empty.
#[derive(Default)]
pub(super) struct Row {
    bytes: Vec<u8>,
    cells: Vec<Cell>,
}
impl Row {
    fn blank(&mut self, width: usize, style: Style) {
        while self.cells.len() < width {
            let start = self.bytes.len();
            self.bytes.push(b' ');
            self.cells.push(Cell {
                text: start..start + 1,
                style,
            });
        }
    }
    /// Put one character at a column. One of no width joins the cell before it.
    pub fn glyph(&mut self, col: usize, text: &[u8], width: usize, style: Style) {
        let start = self.bytes.len();
        if width == 0 {
            if let Some(cell) = col.checked_sub(1).and_then(|c| self.cells.get_mut(c)) {
                self.bytes.extend_from_within(cell.text.clone());
                self.bytes.extend(text);
                cell.text = start..self.bytes.len();
            }
            return;
        }
        self.blank(col + width, Style::PLAIN);
        let start = self.bytes.len();
        self.bytes.extend(text);
        for (i, cell) in self.cells[col..col + width].iter_mut().enumerate() {
            let end = self.bytes.len();
            cell.text = if i == 0 { start..end } else { end..end };
            cell.style = style;
        }
    }
    /// Put a text from a column on, cut at `limit`; the column after it.
    pub fn put(&mut self, mut col: usize, text: &[u8], limit: usize, style: Style) -> usize {
        for (i, u) in text.unit_indices() {
            let (shown, width) = glyph(&text[i..i + u.width()]);
            if col + width > limit {
                break;
            }
            self.glyph(col, &shown, width, style);
            col += width;
        }
        col
    }
    /// Give cells a rendition, adding blanks for the ones not there yet.
    pub fn paint(&mut self, cols: Range<usize>, style: Style) {
        self.blank(cols.end, Style::PLAIN);
        for cell in &mut self.cells[cols] {
            cell.style = style
        }
    }
    /// Turn one cell the other way round, for a stripe, or both of a wide character.
    pub fn reverse(&mut self, col: usize) {
        self.blank(col + 1, Style::PLAIN);
        self.cells[col].style.reverse ^= true;
        if col > 0 && self.cells[col].text.is_empty() {
            self.cells[col - 1].style.reverse ^= true
        }
    }
    pub fn render(&self) -> Vec<u8> {
        let shown = self
            .cells
            .iter()
            .rposition(|c| c.style != Style::PLAIN || &self.bytes[c.text.clone()] != b" ")
            .map_or(0, |i| i + 1);
        let mut out = Vec::new();
        let mut style = Style::PLAIN;
        for cell in &self.cells[..shown] {
            if cell.style != style {
                style = cell.style;
                if style == Style::PLAIN {
                    out.extend(b"\x1b[m")
                } else {
                    style.select(&mut out)
                }
            }
            out.extend(&self.bytes[cell.text.clone()]);
        }
        if style != Style::PLAIN {
            out.extend(b"\x1b[m")
        }
        out
    }
}
/// The text shown for one character other than a tab or newline, and its width.
pub(super) fn glyph(unit: &[u8]) -> (Vec<u8>, usize) {
    match unit {
        [c @ (0..=31 | 127)] => (vec![b'^', c ^ 64], 2),
        _ => match std::str::from_utf8(unit) {
            Ok(s) => match s.chars().next() {
                Some(c @ '\u{80}'..='\u{9f}') => (vec![b'^', (c as u32 as u8) - 64], 2),
                Some(c) => (unit.to_vec(), bu_locale::wcwidth(c).max(0) as usize),
                None => (vec![], 0),
            },
            Err(_) => ("\u{fffd}".into(), 1),
        },
    }
}
/// A text for the terminal, with its control characters in the form that the screen gives them.
/// Other bytes that are no character stay, as in the reference's messages.
pub(super) fn visible(text: &[u8]) -> Vec<u8> {
    text.unit_indices()
        .flat_map(|(i, u)| match &text[i..i + u.width()] {
            [c @ 0xa0..=0xff] => vec![*c],
            unit => glyph(unit).0,
        })
        .collect()
}
pub(super) fn width(text: &[u8]) -> usize {
    text.unit_indices()
        .map(|(i, u)| glyph(&text[i..i + u.width()]).1)
        .sum()
}
/// The end of a text that fits in `cols`, after "..." when it was cut.
pub(super) fn tail(text: &[u8], cols: usize) -> Vec<u8> {
    let mut left = width(text);
    if left <= cols {
        return text.to_vec();
    }
    let mut start = 0;
    for (i, u) in text.unit_indices() {
        if left + 3 <= cols {
            break;
        }
        left -= glyph(&text[i..i + u.width()]).1;
        start = i + u.width();
    }
    [b"...", &text[start..]].concat()
}

/// A text as the rows of a window: its lines, and the chunks of the long ones.
pub(super) struct Lay<'a> {
    pub data: &'a [u8],
    starts: Vec<usize>,
    tab: usize,
    /// The width of the text area.
    pub width: usize,
    wrap: bool,
    at_blanks: bool,
}
/// A line and one of its chunks.
pub(super) type Spot = (usize, usize);
impl<'a> Lay<'a> {
    pub fn new(data: &'a [u8], o: &Config, width: usize) -> Self {
        let mut starts = vec![0];
        starts.extend(
            data.iter()
                .enumerate()
                .filter(|(_, &c)| c == 10)
                .map(|(i, _)| i + 1),
        );
        Self {
            data,
            starts,
            tab: o.tab,
            width: width.max(1),
            wrap: o.wrap,
            at_blanks: o.at_blanks,
        }
    }
    pub fn lines(&self) -> usize {
        self.starts.len()
    }
    pub fn range(&self, line: usize) -> Range<usize> {
        self.starts[line]..self.starts.get(line + 1).map_or(self.data.len(), |s| s - 1)
    }
    pub fn line(&self, line: usize) -> &'a [u8] {
        &self.data[self.range(line)]
    }
    pub fn line_of(&self, pos: usize) -> usize {
        self.starts.partition_point(|&s| s <= pos) - 1
    }
    /// The byte offset, column, and width of each character of a line.
    pub fn pieces(&self, line: usize) -> impl Iterator<Item = (Range<usize>, usize, usize)> + 'a {
        let (text, tab) = (self.line(line), self.tab);
        let mut col = 0;
        text.unit_indices().map(move |(i, u)| {
            let bytes = i..i + u.width();
            let w = if text[i] == 9 {
                tab - col % tab
            } else {
                glyph(&text[bytes.clone()]).1
            };
            col += w;
            (bytes, col - w, w)
        })
    }
    /// The column of a position on a line.
    pub fn col(&self, line: usize, pos: usize) -> usize {
        let at = pos - self.starts[line];
        self.pieces(line)
            .take_while(|(b, _, _)| b.start < at)
            .last()
            .map_or(0, |(_, c, w)| c + w)
    }
    /// The last position on a line that is not past a column.
    pub fn at(&self, line: usize, col: usize) -> usize {
        let mut at = 0;
        for (b, c, w) in self.pieces(line) {
            if c + w > col {
                break;
            }
            at = b.end;
        }
        self.starts[line] + at
    }
    /// The columns at which the rows of a line start.
    pub fn chunks(&self, line: usize) -> Vec<usize> {
        let mut starts = vec![0];
        if !self.wrap {
            return starts;
        }
        let (mut start, mut blank) = (0, None);
        for (b, c, w) in self.pieces(line) {
            while c + w > start + self.width {
                // A tab over the edge goes on in the next row.
                let tab = self.line(line)[b.start] == 9;
                let next = match blank.take() {
                    Some(at) if self.at_blanks && at > start => at,
                    _ if tab && c < start + self.width => start + self.width,
                    _ => c,
                };
                if next <= start {
                    break;
                }
                start = next;
                starts.push(start);
            }
            if matches!(self.line(line)[b.start], b' ' | 9) {
                blank = Some(c + w)
            }
        }
        starts
    }
    pub fn spot(&self, pos: usize) -> Spot {
        let line = self.line_of(pos);
        if !self.wrap {
            return (line, 0);
        }
        let col = self.col(line, pos);
        (line, self.chunks(line).partition_point(|&c| c <= col) - 1)
    }
    /// The spot some rows further on, or back, and the rows not found.
    pub fn step(&self, from: Spot, rows: isize) -> (Spot, usize) {
        let (mut line, mut chunk) = from;
        let mut left = rows.unsigned_abs();
        if !self.wrap {
            let to = if rows < 0 {
                line.saturating_sub(left)
            } else {
                (line + left).min(self.lines() - 1)
            };
            return ((to, 0), left - to.abs_diff(line));
        }
        let mut last = self.chunks(line).len() - 1;
        chunk = chunk.min(last);
        while left > 0 {
            if rows < 0 {
                if chunk > 0 {
                    chunk -= 1
                } else if line > 0 {
                    line -= 1;
                    chunk = self.chunks(line).len() - 1
                } else {
                    break;
                }
            } else if chunk < last {
                chunk += 1
            } else if line + 1 < self.lines() {
                line += 1;
                chunk = 0;
                last = self.chunks(line).len() - 1
            } else {
                break;
            }
            left -= 1;
        }
        ((line, chunk), left)
    }
    /// The position in a chunk at a column counted from the chunk's start.
    pub fn place(&self, (line, chunk): Spot, goal: usize) -> usize {
        let chunks = self.chunks(line);
        let mut pos = self.at(line, chunks[chunk] + goal);
        if let Some(&next) = chunks.get(chunk + 1) {
            // Stay off the character that starts the next row.
            if self.col(line, pos) >= next {
                pos = self.at(line, next - 1)
            }
        }
        pos
    }
}
