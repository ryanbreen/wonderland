//! The columns that a line's characters take on the screen.
use crate::coded;
use bu_bytes::{ByteSlice, Unit};

/// POSIX.1-2024 ex, tabstop and list. As in Vim, list only changes how a tab and the end of
/// a line look.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Columns {
    pub tabstop: usize,
    pub list: bool,
}

impl Columns {
    pub fn cells(self, unit: Unit, col: usize) -> usize {
        match unit {
            Unit::Scalar(' '..='~') => 1,
            _ if coded(unit).is_some() => 4,
            Unit::Scalar('\t') if !self.list => self.tabstop - col % self.tabstop,
            Unit::Scalar(c) if c.is_ascii_control() => 2,
            Unit::Scalar(c) => bu_locale::wcwidth(c).max(0) as usize,
            Unit::Invalid(_) => 4,
        }
    }
    /// Each character's offset, column, and cells.
    pub fn cells_of(self, line: &[u8]) -> impl Iterator<Item = (usize, usize, usize)> + '_ {
        let mut col: usize = 0;
        line.unit_indices().map(move |(i, unit)| {
            let cells = self.cells(unit, col);
            let start = col;
            col = col.saturating_add(cells);
            (i, start, cells)
        })
    }
    /// The offset of the character at a column, and how many cells are missing up to the
    /// column: those from the start of a wide character, or after the end of the line.
    pub fn reach(self, line: &[u8], column: usize) -> (usize, usize) {
        let mut end = 0;
        for (i, start, cells) in self.cells_of(line) {
            end = start.saturating_add(cells);
            if end > column {
                return (i, column.saturating_sub(start));
            }
        }
        (line.len(), column.saturating_sub(end))
    }
    pub fn width(self, line: &[u8]) -> usize {
        self.width_from(line, 0)
    }
    /// The column after some text that starts at a column.
    pub fn width_from(self, text: &[u8], column: usize) -> usize {
        let add = |col: usize, u| col.saturating_add(self.cells(u, col));
        text.units().fold(column, add)
    }
    // POSIX vi, display cursor column. Command mode rests on the final cell of a tab.
    pub fn column(self, line: &[u8], offset: usize) -> usize {
        let start = self.width(&line[..offset]);
        let span = match line[offset..].units().next() {
            Some(tab @ Unit::Scalar('\t')) => self.cells(tab, start),
            _ => 1,
        };
        start.saturating_add(span.saturating_sub(1))
    }
    pub fn at_column(self, line: &[u8], goal: usize) -> usize {
        let mut col: usize = 0;
        for (i, unit) in line.unit_indices() {
            col = col.saturating_add(self.cells(unit, col));
            if col > goal {
                return i;
            }
        }
        line.len() - line.units().next_back().map_or(0, Unit::width)
    }
}
