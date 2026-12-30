//! Drawing of a prompt and the line after it. The prompt can start anywhere
//! on the screen, so all movement is relative.
use bu_locale::{units, wcwidth};
use std::ops::Range;

/// Marks around the part of a prompt that takes no room.
pub const HIDE: u8 = 1;
pub const SHOW: u8 = 2;

/// Clear the screen from the start of this row on. tmux takes ESC [ J in the first place of the
/// screen for a new screen, and keeps the old rows in its history. So the first column goes
/// before that.
const CLEAR: &[u8] = b"\r\x1b[K\x1b[C\x1b[J\r";

/// The text of a cell. A key makes every cell of the line again, and most of
/// them have one short character.
#[derive(Clone, Debug)]
enum Text {
    Short([u8; 6], u8),
    Long(Vec<u8>),
}

impl Text {
    fn new(text: &[u8]) -> Self {
        let mut short = [0; 6];
        match short.get_mut(..text.len()) {
            Some(own) => {
                own.copy_from_slice(text);
                Self::Short(short, text.len() as u8)
            }
            None => Self::Long(text.to_vec()),
        }
    }

    fn bytes(&self) -> &[u8] {
        match self {
            Self::Short(text, len) => &text[..usize::from(*len)],
            Self::Long(text) => text,
        }
    }

    fn add(&mut self, more: &[u8]) {
        *self = Self::new(&[self.bytes(), more].concat());
    }
}

/// One place of the screen, or two for a wide character.
#[derive(Clone, Debug)]
struct Cell {
    text: Text,
    width: usize,
    marked: bool,
}

impl PartialEq for Cell {
    fn eq(&self, other: &Self) -> bool {
        (self.width, self.marked, self.text.bytes())
            == (other.width, other.marked, other.text.bytes())
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Row {
    cells: Vec<Cell>,
    /// The next row goes on with the same line of text.
    wraps: bool,
}

impl Row {
    fn width(&self) -> usize {
        self.cells.iter().map(|cell| cell.width).sum()
    }
}

/// How the terminal and the line are.
#[derive(Clone, Copy, Default)]
pub struct Shape {
    pub rows: usize,
    pub columns: usize,
    /// Each byte is a character, as in the POSIX locale.
    pub bytewise: bool,
    /// Bytes above 127 show as octal numbers.
    pub octal: bool,
    /// The terminal knows no control sequences.
    pub plain: bool,
    /// A long line scrolls in one row.
    pub scrolls: bool,
}

/// The rows of a text while they are made.
struct Layout {
    rows: Vec<Row>,
    columns: usize,
    column: usize,
}

impl Layout {
    /// Go to the next row if this one is full.
    fn settle(&mut self) {
        if self.column >= self.columns {
            self.next(true);
        }
    }

    fn next(&mut self, wraps: bool) {
        if let Some(row) = self.rows.last_mut() {
            row.wraps = wraps;
        }
        self.rows.push(Row::default());
        self.column = 0;
    }

    fn put(&mut self, text: &[u8], width: usize, marked: bool) {
        if width == 0 {
            // It joins the character before it.
            let last = self.rows.last_mut().and_then(|row| row.cells.last_mut());
            if let Some(cell) = last {
                cell.text.add(text);
                return;
            }
        }
        if self.column + width > self.columns {
            self.next(true);
        }
        if let Some(row) = self.rows.last_mut() {
            row.cells.push(Cell {
                text: Text::new(text),
                width,
                marked,
            });
        }
        self.column += width;
    }

    fn place(&mut self) -> (usize, usize) {
        self.settle();
        (self.rows.len() - 1, self.column)
    }

    /// Add a prompt, whose control sequences take no room.
    fn prompt(&mut self, prompt: &[u8], bytewise: bool) {
        let mut rest = prompt;
        // Hidden text before the first character goes with that.
        let mut before = Vec::new();
        while let Some(&first) = rest.first() {
            let hidden = match rest {
                [HIDE, after @ ..] => {
                    let end = after.iter().position(|&b| b == SHOW);
                    Some(end.map_or(rest.len(), |i| i + 2))
                }
                // ECMA-48 control sequences and control strings.
                [27, b'[', after @ ..] => {
                    let end = after.iter().position(|b| (64..=126).contains(b));
                    Some(end.map_or(rest.len(), |i| i + 3))
                }
                [27, b']', after @ ..] => {
                    let end = after.iter().position(|b| matches!(b, 7 | 27));
                    Some(match end {
                        Some(i) if after[i] == 7 => i + 3,
                        Some(i) => (i + 4).min(rest.len()),
                        None => rest.len(),
                    })
                }
                [27, ..] => Some(rest.len().min(2)),
                [SHOW | 7 | b'\r', ..] => Some(1),
                _ => None,
            };
            if let Some(len) = hidden {
                let text = rest[..len].iter().filter(|b| !matches!(**b, HIDE | SHOW));
                let text: Vec<u8> = text.copied().collect();
                rest = &rest[len..];
                let last = self.rows.last_mut().and_then(|row| row.cells.last_mut());
                match last {
                    Some(cell) => cell.text.add(&text),
                    None => before.extend(text),
                }
                continue;
            }
            let (text, width) = if first == b'\t' {
                let width = (self.column / 8 * 8 + 8 - self.column).min(self.columns);
                (vec![b' '; width], width)
            } else if bytewise {
                (vec![first], 1)
            } else {
                let near = &rest[..rest.len().min(4)];
                let Some((c, text)) = units(near).next() else {
                    break;
                };
                (text.to_vec(), wcwidth(c).max(0) as usize)
            };
            let len = if first == b'\t' { 1 } else { text.len() };
            rest = &rest[len..];
            before.extend(text);
            self.put(&std::mem::take(&mut before), width, false);
        }
        if !before.is_empty() {
            // Only hidden text: a cell without room has it.
            if let Some(row) = self.rows.last_mut() {
                row.cells.push(Cell {
                    text: Text::new(&before),
                    width: 0,
                    marked: false,
                });
            }
        }
    }

    /// Add the line. The result is the place of the cursor.
    fn line(
        &mut self,
        line: &[u8],
        cursor: usize,
        shape: Shape,
        mark: &Range<usize>,
    ) -> (usize, usize) {
        let mut found = None;
        let mut offset = 0;
        while offset < line.len() {
            if offset >= cursor && found.is_none() {
                found = Some(self.place());
            }
            let near = &line[offset..line.len().min(offset + 4)];
            if let (b' '..=b'~', false) = (near[0], mark.contains(&offset)) {
                self.put(&near[..1], 1, false);
                offset += 1;
                continue;
            }
            let (c, text) = if shape.bytewise {
                let b = near[0];
                (if b < 128 { b.into() } else { '\u{fffd}' }, &near[..1])
            } else {
                match units(near).next() {
                    Some(found) => found,
                    None => break,
                }
            };
            let marked = mark.contains(&offset);
            offset += text.len();
            match (text, wcwidth(c)) {
                ([b'\n'], _) => {
                    self.settle();
                    self.next(false);
                }
                ([b'\t'], _) => {
                    self.settle();
                    for _ in 0..(self.column / 8 * 8 + 8 - self.column) {
                        self.put(b" ", 1, marked);
                    }
                }
                ([b @ (0..=31 | 127)], _) => {
                    self.put(b"^", 1, marked);
                    self.put(&[b ^ 64], 1, marked);
                }
                (_, width @ 0..)
                    if text[0] < 128
                        || !shape.octal && (c != char::REPLACEMENT_CHARACTER || text.len() > 1) =>
                {
                    let width = width as usize;
                    // The cursor goes with a wide character to the next row.
                    let last = (self.rows.len() - 1, self.column);
                    if self.column + width > self.columns && found == Some(last) {
                        found = Some((self.rows.len(), 0));
                    }
                    self.put(text, width, marked);
                }
                (text, _) if shape.bytewise && !shape.octal => self.put(text, 1, marked),
                _ => {
                    for b in text {
                        for digit in format!("\\{b:03o}").bytes() {
                            self.put(&[digit], 1, marked);
                        }
                    }
                }
            }
        }
        let end = self.place();
        found.unwrap_or(end)
    }
}

/// What the terminal shows of a prompt and its line.
#[derive(Default)]
pub struct Screen {
    shape: Shape,
    /// The rows that show, from the last line of the prompt.
    shown: Vec<Row>,
    /// The part of the prompt in the first row.
    prompt: Vec<u8>,
    /// The first of all the rows that shows.
    top: usize,
    /// The first column that shows of a line that scrolls.
    left: usize,
    /// How many rows there are below the first one.
    made: usize,
    cursor: (usize, usize),
    /// What starts and ends the marked text, if not the usual highlight.
    pub colors: [Option<Vec<u8>>; 2],
}

impl Screen {
    /// Write the lines of a prompt before its last one, at the left edge of
    /// the screen.
    pub fn start(&mut self, prompt: &[u8], shape: Shape, out: &mut Vec<u8>) {
        let last = prompt.iter().rposition(|&b| b == b'\n');
        let before = &prompt[..last.map_or(0, |i| i + 1)];
        out.extend(before.iter().filter(|b| !matches!(**b, HIDE | SHOW)));
        self.begin(shape);
    }

    /// Forget what shows. The cursor is at the left edge.
    pub fn begin(&mut self, shape: Shape) {
        *self = Self {
            shape,
            ..Self::default()
        };
        if self.shape.columns < 2 {
            self.shape.columns = 80;
        }
        if self.shape.rows == 0 {
            self.shape.rows = 24;
        }
    }

    pub fn shape(&self) -> Shape {
        self.shape
    }

    fn layout(&self, columns: usize) -> Layout {
        Layout {
            rows: vec![Row::default()],
            columns,
            column: 0,
        }
    }

    /// The row and column of a place in the line.
    pub fn locate(&self, prompt: &[u8], line: &[u8], cursor: usize) -> (usize, usize) {
        let mut layout = self.layout(self.shape.columns);
        layout.prompt(prompt, self.shape.bytewise);
        layout.line(line, cursor, self.shape, &(0..0))
    }

    /// Show the last line of a prompt and the line with the cursor at a byte
    /// offset. Only what changed is written.
    pub fn draw(
        &mut self,
        prompt: &[u8],
        line: &[u8],
        cursor: usize,
        mark: Range<usize>,
        out: &mut Vec<u8>,
    ) {
        let last = prompt.iter().rposition(|&b| b == b'\n');
        let prompt = &prompt[last.map_or(0, |i| i + 1)..];
        let shape = self.shape;
        if shape.scrolls || shape.plain {
            self.draw_row(prompt, line, cursor, mark, out);
            return;
        }
        let mut layout = self.layout(shape.columns);
        layout.prompt(prompt, shape.bytewise);
        let (row, column) = layout.line(line, cursor, shape, &mark);
        let mut rows = layout.rows;
        // Only the part around the cursor of a line that does not fit.
        self.top = self.top.min(rows.len().saturating_sub(shape.rows));
        if row >= self.top + shape.rows {
            self.top = row + 1 - shape.rows;
        }
        self.top = self.top.min(row);
        if self.top > 0 {
            rows.drain(..self.top);
        }
        rows.truncate(shape.rows);
        if self.prompt != prompt {
            // The colors of a prompt go from one character to the next.
            self.prompt = prompt.to_vec();
            if let Some(first) = self.shown.first_mut() {
                let blank = Cell {
                    text: Text::new(b""),
                    width: 1,
                    marked: false,
                };
                first
                    .cells
                    .iter_mut()
                    .for_each(|cell| *cell = blank.clone());
            }
        }
        self.show(rows, out);
        self.move_to((row - self.top, column), out);
    }

    fn color(&self, marked: bool) -> &[u8] {
        match &self.colors[usize::from(!marked)] {
            Some(own) => own,
            None if marked => b"\x1b[7m",
            None => b"\x1b[27m",
        }
    }

    /// Write the rows that differ from those that show.
    fn show(&mut self, rows: Vec<Row>, out: &mut Vec<u8>) {
        let old = std::mem::take(&mut self.shown);
        let mut touched = false;
        for (i, row) in rows.iter().enumerate() {
            let before = old.get(i);
            let same = before.map_or(0, |old| {
                let pairs = old.cells.iter().zip(&row.cells);
                pairs.take_while(|(old, new)| old == new).count()
            });
            let same = if touched { 0 } else { same };
            touched = false;
            let had = before.map_or(0, Row::width);
            let new = i > self.made;
            if new || same < row.cells.len() {
                let column = row.cells[..same].iter().map(|cell| cell.width).sum();
                self.move_to((i, column), out);
                let mut marked = false;
                for cell in &row.cells[same..] {
                    if cell.marked != marked {
                        marked = cell.marked;
                        out.extend(self.color(marked));
                    }
                    out.extend(cell.text.bytes());
                }
                if marked {
                    out.extend(self.color(false));
                }
                self.cursor.1 = row.width();
            }
            let width = row.width();
            if width < had {
                self.move_to((i, width), out);
                out.extend(b"\x1b[K");
            }
            if width >= self.shape.columns && self.cursor == (i, width) {
                if row.wraps && i + 1 < rows.len() {
                    // The terminal goes to the next row only with more text.
                    // Text of the row itself loses nothing where the prompt
                    // did not start at the edge.
                    if rows[i + 1].cells.is_empty() {
                        out.extend(b" \r");
                    }
                    self.made = self.made.max(i + 1);
                    self.cursor = (i + 1, 0);
                    touched = true;
                } else {
                    out.push(b'\r');
                    self.cursor.1 = 0;
                }
            }
        }
        if old.len() > rows.len() {
            self.move_to((rows.len(), 0), out);
            out.extend(b"\x1b[J");
        }
        self.shown = rows;
    }

    /// Show the line in one row.
    fn draw_row(
        &mut self,
        prompt: &[u8],
        line: &[u8],
        cursor: usize,
        mark: Range<usize>,
        out: &mut Vec<u8>,
    ) {
        let columns = self.shape.columns - 1;
        let mut layout = self.layout(usize::MAX / 2);
        layout.prompt(prompt, self.shape.bytewise);
        // A newline has no row of its own here.
        let line: Vec<u8> = line
            .iter()
            .map(|&b| if b == b'\n' { b' ' } else { b })
            .collect();
        let mark = if self.shape.plain { 0..0 } else { mark };
        let (_, column) = layout.line(&line, cursor, self.shape, &mark);
        let third = (columns / 3).max(1);
        if column + 3 <= columns {
            self.left = 0;
        } else if column + 1 >= self.left + columns {
            self.left = column.saturating_sub(2 * third);
        } else if column <= self.left && self.left > 0 {
            self.left = column.saturating_sub(1) / third * third;
        }
        let mut row = Row::default();
        let (mut at, mut width) = (0, 0);
        let all = layout.rows.pop().unwrap_or_default().cells;
        let total: usize = all.iter().map(|cell| cell.width).sum();
        let sign = |text: &[u8]| Cell {
            text: Text::new(text),
            width: 1,
            marked: false,
        };
        for cell in all {
            let start = at;
            at += cell.width;
            if start < self.left || width + cell.width > columns {
                continue;
            }
            if start == self.left && self.left > 0 {
                row.cells.push(sign(b"<"));
                width += 1;
                continue;
            }
            width += cell.width;
            row.cells.push(cell);
        }
        if total > self.left + columns {
            if let Some(last) = row.cells.last_mut() {
                *last = sign(b">");
            }
        }
        let shown = std::mem::take(&mut self.shown).pop().unwrap_or_default();
        let pairs = shown.cells.iter().zip(&row.cells);
        let same = pairs.take_while(|(old, new)| old == new).count();
        if self.shape.plain {
            let before: usize = row.cells[..same].iter().map(|cell| cell.width).sum();
            let back = |from: usize, to: usize, row: &Row, out: &mut Vec<u8>| {
                if to < from {
                    out.extend(std::iter::repeat_n(8, from - to));
                } else {
                    let mut at = 0;
                    for cell in &row.cells {
                        if at >= from && at < to {
                            out.extend(cell.text.bytes());
                        }
                        at += cell.width;
                    }
                }
            };
            if same < row.cells.len() || same < shown.cells.len() {
                back(self.cursor.1, before, &row, out);
                for cell in &row.cells[same..] {
                    out.extend(cell.text.bytes());
                }
                let gone = shown.width().saturating_sub(row.width());
                out.extend(std::iter::repeat_n(b' ', gone));
                self.cursor.1 = row.width() + gone;
            }
            back(self.cursor.1, column - self.left, &row, out);
            self.cursor.1 = column - self.left;
            self.shown = vec![row];
            return;
        }
        self.shown = vec![shown];
        self.show(vec![row], out);
        self.move_to((0, column - self.left), out);
    }

    fn move_to(&mut self, (row, column): (usize, usize), out: &mut Vec<u8>) {
        let mut go = |count: usize, direction: char| {
            if count > 0 {
                out.extend(format!("\x1b[{count}{direction}").bytes());
            }
        };
        go(self.cursor.0.saturating_sub(row), 'A');
        go(row.min(self.made).saturating_sub(self.cursor.0), 'B');
        if row > self.made {
            // Only a newline makes the screen scroll.
            out.push(b'\r');
            out.extend(std::iter::repeat_n(b'\n', row - self.made));
            self.made = row;
            self.cursor.1 = 0;
        }
        let old = self.cursor.1;
        match old.saturating_sub(column) {
            0 => {}
            _ if column == 0 => out.push(b'\r'),
            back if back < 4 => out.extend(std::iter::repeat_n(8, back)),
            back => out.extend(format!("\x1b[{back}D").bytes()),
        }
        if column > old {
            out.extend(format!("\x1b[{}C", column - old).bytes());
        }
        self.cursor = (row, column);
    }

    /// Move the cursor to the row after the line, which stays.
    pub fn finish(&mut self, out: &mut Vec<u8>) {
        let last = self.shown.len().saturating_sub(1);
        let free = self.shown.last().is_some_and(|row| row.cells.is_empty());
        if !self.shape.plain {
            self.move_to((last, self.cursor.1), out);
        }
        // The row after a newline or a full row at the end of the line is free.
        out.extend(if free && last > 0 {
            &b"\r"[..]
        } else {
            b"\r\n"
        });
        self.begin(self.shape);
    }

    /// Go to the last row of the line, which stays, after text of this width at the cursor
    /// that is no part of it.
    pub fn leave(&mut self, width: usize, out: &mut Vec<u8>) {
        let wrapped = self.cursor.1 + width > self.shape.columns;
        let row = self.cursor.0 + usize::from(wrapped);
        for _ in row..self.shown.len().saturating_sub(1) {
            out.extend(b"\r\n");
        }
        self.begin(self.shape);
    }

    /// The cursor's row after the terminal wrapped the rows again, as terminals do in a new size.
    fn rewrapped(&self, columns: usize) -> usize {
        let (mut row, mut column) = (0, 0);
        for (i, shown) in self.shown.iter().enumerate() {
            let mut at = 0;
            for cell in &shown.cells {
                if (i, at) == self.cursor {
                    return row + usize::from(column + cell.width > columns);
                }
                if column + cell.width > columns {
                    (row, column) = (row + 1, 0);
                }
                column += cell.width;
                at += cell.width;
            }
            if i == self.cursor.0 {
                break;
            }
            if !shown.wraps {
                (row, column) = (row + 1, 0);
            }
        }
        row
    }

    /// Remove the rows from a screen that has this many columns now, for a new start in the same
    /// place.
    pub fn erase(&mut self, columns: usize, out: &mut Vec<u8>) {
        if self.shape.plain {
            out.extend(b"\r\n");
        } else {
            if columns > 0 && columns != self.shape.columns {
                self.cursor.0 = self.rewrapped(columns);
            }
            self.move_to((0, 0), out);
            out.extend(CLEAR);
        }
        self.begin(self.shape);
    }
}
