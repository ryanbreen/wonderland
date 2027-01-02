//! The columns that a line's characters take on the screen.
use crate::coded;
use bu_bytes::{ByteSlice, Unit};
use std::cell::RefCell;

/// Where tabs go to. Vim's reference manual, tabstop and vartabstop.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Stops {
    /// So many columns apart, and at least one.
    Every(usize),
    /// Apart by each distance of a list in turn, and from then on by the last one.
    Apart(&'static Distances),
}

#[derive(Debug, PartialEq)]
pub struct Distances {
    /// The stop after each of them.
    stops: Vec<usize>,
    last: usize,
    widest: usize,
}
thread_local! {
    /// The values that an option had so far. Each list stays for good, so that a copy of it is
    /// as small as a number.
    static APART: RefCell<Vec<(Vec<u8>, &'static Distances)>> = const { RefCell::new(Vec::new()) };
}

impl Stops {
    pub const EIGHT: Self = Self::Every(8);

    /// The stops that a value of vartabstop names, if it names any.
    pub(crate) fn named(value: &[u8]) -> Option<Self> {
        let known = |all: &Vec<(Vec<u8>, &'static Distances)>| {
            let mut all = all.iter().rev();
            all.find(|(text, _)| text == value).map(|(_, list)| *list)
        };
        if let Some(list) = APART.with_borrow(known) {
            return Some(Self::Apart(list));
        }
        let number = |part| std::str::from_utf8(part).ok()?.parse().ok();
        let apart = value.split(|&b| b == b',').map(number);
        let mut apart: Vec<usize> = apart.collect::<Option<_>>()?;
        if apart.contains(&0) {
            return None;
        }
        // The last distance goes on, so that one more of it is the same list.
        while apart.len() > 1 && apart[apart.len() - 2] == apart[apart.len() - 1] {
            apart.pop();
        }
        if let [step] = apart[..] {
            return Some(Self::Every(step));
        }
        let mut stop: usize = 0;
        let add = |wide: &usize| {
            stop = stop.saturating_add(*wide);
            stop
        };
        let list: &'static Distances = Box::leak(Box::new(Distances {
            stops: apart.iter().map(add).collect(),
            last: *apart.last()?,
            widest: *apart.iter().max()?,
        }));
        APART.with_borrow_mut(|all| all.push((value.to_vec(), list)));
        Some(Self::Apart(list))
    }

    /// The stop at a column or before it, and the one after it. `at` is how many stops of a list
    /// were not after the column that was asked for before this one, from where the look goes on.
    fn around(self, col: usize, at: &mut usize) -> (usize, usize) {
        let (from, step) = match self {
            Self::Every(step) => (0, step),
            Self::Apart(Distances { stops, last, .. }) => {
                if *at > 0 && stops[*at - 1] > col {
                    *at = self.before(col);
                }
                while stops.get(*at).is_some_and(|stop| *stop <= col) {
                    *at += 1;
                }
                let from = at.checked_sub(1).map_or(0, |before| stops[before]);
                if let Some(stop) = stops.get(*at) {
                    return (from, *stop);
                }
                (from, *last)
            }
        };
        let step = step.max(1);
        let start = from + (col - from) / step * step;
        (start, start.saturating_add(step))
    }
    /// How many stops of a list are not after a column.
    fn before(self, col: usize) -> usize {
        match self {
            Self::Every(_) => 0,
            Self::Apart(list) => list.stops.partition_point(|stop| *stop <= col),
        }
    }
    /// The same for a column alone.
    fn around_one(self, col: usize) -> (usize, usize) {
        self.around(col, &mut self.before(col))
    }
    /// The last stop that is not after a column.
    pub fn back(self, col: usize) -> usize {
        self.around_one(col).0
    }
    /// The first stop after a column.
    pub fn after(self, col: usize) -> usize {
        self.around_one(col).1
    }
    /// How far apart the stops around a column are.
    pub fn apart(self, col: usize) -> usize {
        let (start, end) = self.around_one(col);
        end - start
    }
    /// The most columns that a tab can have.
    pub fn widest(self) -> usize {
        match self {
            Self::Every(step) => step,
            Self::Apart(list) => list.widest,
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

/// The cells of the characters of a line, one after the other.
pub struct Along {
    columns: Columns,
    /// Where a list of stops is read on.
    at: usize,
}

impl Along {
    pub fn cells(&mut self, unit: Unit, col: usize) -> usize {
        match unit {
            Unit::Scalar(' '..='~') => 1,
            _ if coded(unit).is_some() => 4,
            Unit::Scalar('\t') if !self.columns.list => match self.columns.tabstop {
                Stops::Every(step) => step - col % step,
                stops => stops.around(col, &mut self.at).1 - col,
            },
            Unit::Scalar(c) if c.is_ascii_control() => 2,
            Unit::Scalar(c) => crate::width_of(c).max(0) as usize,
            Unit::Invalid(_) => 4,
        }
    }
}

impl Columns {
    /// For characters from a column on.
    pub fn along(self, col: usize) -> Along {
        Along {
            columns: self,
            at: self.tabstop.before(col),
        }
    }
    /// The cells of one character. Those of a line are for [`Along`].
    pub fn cells(self, unit: Unit, col: usize) -> usize {
        self.along(col).cells(unit, col)
    }
    /// Each character's offset, column, and cells.
    pub fn cells_of(self, line: &[u8]) -> impl Iterator<Item = (usize, usize, usize)> + '_ {
        let (mut col, mut along): (usize, _) = (0, self.along(0));
        line.unit_indices().map(move |(i, unit)| {
            let cells = along.cells(unit, col);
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
        let mut along = self.along(column);
        let add = |col: usize, u| col.saturating_add(along.cells(u, col));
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
        for (i, start, cells) in self.cells_of(line) {
            if start.saturating_add(cells) > goal {
                return i;
            }
        }
        line.len() - line.units().next_back().map_or(0, Unit::width)
    }
}
