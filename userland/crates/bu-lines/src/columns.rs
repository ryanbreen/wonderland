//! The columns that a line's characters take on the screen.
use crate::coded;
use bu_bytes::{ByteSlice, Unit};
use std::cell::RefCell;

/// Where tabs go to. Vim's reference manual, tabstop and vartabstop.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Stops {
    /// So many columns apart, and at least one.
    Every(usize),
    /// Apart by each of these in turn, and from then on by the last one.
    Apart(&'static [usize]),
}

thread_local! {
    /// The lists of distances that an option had so far.
    static APART: RefCell<Vec<&'static [usize]>> = const { RefCell::new(Vec::new()) };
}

impl Stops {
    pub const EIGHT: Self = Self::Every(8);

    /// The stops that a value of vartabstop names, if it names any.
    pub(crate) fn named(value: &[u8]) -> Option<Self> {
        let number = |part| std::str::from_utf8(part).ok()?.parse().ok();
        let apart = value.split(|&b| b == b',').map(number);
        let apart: Vec<usize> = apart.collect::<Option<_>>()?;
        if apart.contains(&0) {
            return None;
        }
        Some(Self::Apart(APART.with_borrow_mut(|known| {
            match known.iter().find(|list| **list == apart) {
                Some(list) => list,
                None => {
                    // Each list stays for good, so that a copy of it is as small as a number.
                    known.push(apart.leak());
                    known[known.len() - 1]
                }
            }
        })))
    }

    /// The stop at a column or before it, and the one after it.
    fn around(self, col: usize) -> (usize, usize) {
        let (from, step) = match self {
            Self::Every(step) => (0, step),
            Self::Apart(list) => {
                let (mut from, mut step) = (0, 1);
                for &wide in list {
                    step = wide;
                    if col < from + step {
                        return (from, from + step);
                    }
                    from += step;
                }
                (from, step)
            }
        };
        let step = step.max(1);
        let start = from + (col - from) / step * step;
        (start, start.saturating_add(step))
    }
    /// The last stop that is not after a column.
    pub fn back(self, col: usize) -> usize {
        self.around(col).0
    }
    /// The first stop after a column.
    pub fn after(self, col: usize) -> usize {
        self.around(col).1
    }
    /// How far apart the stops around a column are.
    pub fn apart(self, col: usize) -> usize {
        let (start, end) = self.around(col);
        end - start
    }
    /// The most columns that a tab can have.
    pub fn widest(self) -> usize {
        match self {
            Self::Every(step) => step,
            Self::Apart(list) => list.iter().copied().max().unwrap_or(1),
        }
    }
}

/// POSIX.1-2024 ex, tabstop and list. As in Vim, list only changes how a tab and the end of
/// a line look.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Columns {
    pub tabstop: Stops,
    pub list: bool,
}

impl Columns {
    pub fn cells(self, unit: Unit, col: usize) -> usize {
        match unit {
            Unit::Scalar(' '..='~') => 1,
            _ if coded(unit).is_some() => 4,
            Unit::Scalar('\t') if !self.list => match self.tabstop {
                Stops::Every(step) => step - col % step,
                stops => stops.after(col) - col,
            },
            Unit::Scalar(c) if c.is_ascii_control() => 2,
            Unit::Scalar(c) => crate::width_of(c).max(0) as usize,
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
