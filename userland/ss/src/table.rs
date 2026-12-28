//! Aligned columns. Every row is kept until the last one is known, and each
//! column is as wide as its widest cell. On a terminal the rest of its width is
//! shared out among the columns. ss(8).
use std::io::{self, Write};

pub const COLUMNS: usize = 10;
/// The columns that an option shows or hides.
#[derive(Clone, Copy)]
pub enum Column {
    Kind = 0,
    State = 1,
    Received = 2,
    Sent = 3,
    Process = 8,
}
/// The heading of each column. The last one has everything the detail options
/// add. Its cells start with their own blank, or with a line break.
const HEADINGS: [&str; COLUMNS] = [
    "Netid",
    "State",
    "Recv-Q",
    "Send-Q",
    "Local Address",
    ":Port",
    "Peer Address",
    ":Port",
    "Process",
    "",
];
/// Whether a column is set apart from the one before it by a blank.
const APART: [bool; COLUMNS] = [
    false, true, true, true, true, false, true, false, false, false,
];
const RIGHT: [bool; COLUMNS] = [
    false, false, false, false, true, false, true, false, false, false,
];

/// The cells of a list of rows, one after another in one piece of text.
#[derive(Default)]
pub struct Rows {
    /// The text so far. What is added to it belongs to the next cell.
    pub text: Vec<u8>,
    /// Where each cell ends.
    ends: Vec<usize>,
}
impl Rows {
    /// End a cell. Each row has COLUMNS of them.
    pub fn end(&mut self) {
        self.ends.push(self.text.len())
    }
    pub fn put(&mut self, cell: impl AsRef<[u8]>) {
        self.text.extend(cell.as_ref());
        self.end()
    }
    pub fn is_empty(&self) -> bool {
        self.ends.is_empty()
    }
    fn rows(&self) -> impl Iterator<Item = [&[u8]; COLUMNS]> {
        let mut start = 0;
        self.ends.chunks_exact(COLUMNS).map(move |ends| {
            let mut row = [&[][..]; COLUMNS];
            for (cell, &end) in row.iter_mut().zip(ends) {
                *cell = &self.text[start..end];
                start = end
            }
            row
        })
    }
}

/// Prints rows as they come. A column grows as wide as its widest cell so
/// far, and the heading goes before the first rows.
pub struct Printer {
    shown: [bool; COLUMNS],
    heading: bool,
    width: [usize; COLUMNS],
    /// The columns of the terminal, or what COLUMNS says for a file or a pipe.
    room: Option<usize>,
}
impl Printer {
    pub fn new(shown: [bool; COLUMNS], heading: bool, room: Option<usize>) -> Self {
        Self {
            shown,
            heading,
            width: [0; COLUMNS],
            room,
        }
    }
    /// The widths that fill the room. A column that does not fit begins another
    /// line of the screen. The columns of a line get equal shares of what is left of
    /// it, and the last ones get one more each until nothing is left.
    fn filled(&self) -> [usize; COLUMNS] {
        let mut width = self.width;
        let Some(room) = self.room else { return width };
        let mut fill = |line: &[usize], used: usize| {
            let left = room.saturating_sub(used);
            for (i, &column) in line.iter().rev().enumerate() {
                width[column] += left / line.len() + usize::from(i < left % line.len())
            }
        };
        let shown = (0..COLUMNS).filter(|&i| self.shown[i] && self.width[i] > 0);
        let mut shown = shown.peekable();
        let first = shown.peek().copied();
        // The place where a column begins that no blank sets apart, not even one of its
        // own, belongs to the line before it.
        let lent = |i: usize| usize::from(!APART[i] && i < Column::Process as usize);
        let (mut line, mut used) = (vec![], 0);
        while let Some(i) = shown.next() {
            let mut need = self.width[i] + usize::from(APART[i] && Some(i) != first);
            let after = shown.peek().map_or(0, |&next| lent(next));
            if used + need + after > room && !line.is_empty() {
                fill(&line, used + lent(i));
                line.clear();
                need -= lent(i);
                used = 0
            }
            line.push(i);
            used += need
        }
        if !line.is_empty() {
            fill(&line, used)
        }
        width
    }
    pub fn print(&mut self, rows: &Rows, w: &mut dyn Write) -> io::Result<()> {
        let mut heading = HEADINGS.map(str::as_bytes);
        if !self.shown[Column::Process as usize] {
            heading[Column::Process as usize] = b""
        }
        let heading = Some(heading).filter(|_| self.heading);
        self.heading = false;
        let count = rows.ends.len() / COLUMNS + usize::from(heading.is_some());
        for (i, row) in heading.into_iter().chain(rows.rows()).enumerate() {
            // The very last cell has nothing after it to line up.
            let last = i + 1 == count && self.room.is_none();
            let cells = self.width.iter_mut().zip(row);
            for (w, cell) in cells.take(COLUMNS - usize::from(last)) {
                *w = cell.len().max(*w)
            }
        }
        let width = self.filled();
        let mut line = vec![];
        for row in heading.into_iter().chain(rows.rows()) {
            for (i, cell) in row.iter().enumerate().filter(|(i, _)| self.shown[*i]) {
                if APART[i] && !line.is_empty() {
                    line.push(b' ')
                }
                let pad = width[i].saturating_sub(cell.len());
                if RIGHT[i] {
                    line.resize(line.len() + pad, b' ');
                    line.extend(*cell)
                } else {
                    line.extend(*cell);
                    line.resize(line.len() + pad, b' ')
                }
            }
            line.push(b'\n');
            w.write_all(&line)?;
            line.clear()
        }
        Ok(())
    }
}
