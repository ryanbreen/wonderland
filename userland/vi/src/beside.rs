//! Scrolling where rows stand for the lines that only another text has: Vim's reference manual,
//! diff.txt. Each of these rows scrolls by itself, so the first row of a window is a line and how
//! many of the rows above it show.
use crate::{
    edit::{Result, Visual},
    motion::Pos,
};

/// A place between two rows: that above a line, and above some of the rows on top of it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Edge {
    row: usize,
    fill: usize,
}

impl Edge {
    /// Whether it is further up than another one.
    fn is_above(self, other: Self) -> bool {
        self.row < other.row || self.row == other.row && self.fill > other.fill
    }
}

impl Visual {
    /// Whether some lines of the other texts are missing in this one, and rows show that.
    pub(crate) fn has_missing(&self) -> bool {
        self.editor.has_fillers()
    }
    /// All rows for missing lines on top of a line, as far as a window has room for them.
    fn all_missing(&self, row: usize) -> usize {
        match self.editor.closed_fold(row) {
            Some(fold) if fold.0 < row => 0,
            _ => self.editor.fillers(row).min(self.height.saturating_sub(1)),
        }
    }
    /// How many rows the text of a line has.
    fn text_rows_of(&self, row: usize) -> usize {
        self.tall(row) - self.missing_above(row)
    }
    /// The place where the window starts.
    pub(crate) fn top_edge(&self) -> Edge {
        let (row, fill) = (self.top, self.missing_above(self.top));
        Edge { row, fill }
    }
    pub(crate) fn set_edge(&mut self, edge: Edge) {
        self.top = edge.row.max(1);
        self.filled = Some((self.top, edge.fill));
        self.skip = 0;
    }
    /// One line or one missing line up, and how many rows that is.
    fn rise(&self, from: Edge) -> Option<(Edge, usize)> {
        let Edge { row, fill } = from;
        if fill < self.all_missing(row) {
            return Some((
                Edge {
                    row,
                    fill: fill + 1,
                },
                1,
            ));
        }
        let row = Some(self.line_above(row)).filter(|row| *row > 0)?;
        Some((Edge { row, fill: 0 }, self.text_rows_of(row)))
    }
    /// The same down. The end is the place after the last line.
    fn sink(&self, from: Edge) -> Option<(Edge, usize)> {
        let Edge { row, fill } = from;
        if fill > 0 {
            return Some((
                Edge {
                    row,
                    fill: fill - 1,
                },
                1,
            ));
        }
        if row > self.end() {
            return None;
        }
        let rows = self.text_rows_of(row);
        let row = self.line_below(row);
        let fill = self.all_missing(row);
        Some((Edge { row, fill }, rows))
    }
    /// As far up as some rows go, and how many of them there were.
    fn risen(&self, mut from: Edge, room: usize) -> (Edge, usize) {
        let mut used = 0;
        while let Some((next, rows)) = self.rise(from).filter(|(_, rows)| used + rows <= room) {
            (from, used) = (next, used + rows);
        }
        (from, used)
    }
    fn sunk(&self, mut from: Edge, room: usize) -> (Edge, usize) {
        let mut used = 0;
        while let Some((next, rows)) = self.sink(from).filter(|(_, rows)| used + rows <= room) {
            (from, used) = (next, used + rows);
        }
        (from, used)
    }
    /// The places right above a line and right below it.
    fn edges(&self, row: usize) -> (Edge, Edge) {
        let next = self.line_below(row);
        let fill = self.all_missing(next);
        (Edge { row, fill: 0 }, Edge { row: next, fill })
    }
    /// The place where a window starts that shows the end of the text.
    fn last_edge(&self) -> Edge {
        let after = Edge {
            row: self.end() + 1,
            fill: 0,
        };
        self.risen(after, self.height.max(1)).0
    }
    /// The one that has a line in the middle. Empty rows after the text count for zz, and
    /// `most` is for a long way, where a last line that fits on either side goes below.
    fn middle_edge(&self, row: usize, open: bool, above_first: bool, most: bool) -> Edge {
        let (mut low, mut high) = self.edges(row);
        let (mut above, mut below) = (0, 0);
        let mut used = self.text_rows_of(row);
        loop {
            // The rows above the first line stay hidden.
            let up = (low.row > 1).then(|| self.rise(low)).flatten();
            let down = self.sink(high).or(open.then_some((high, 1)));
            let goes_down = above > below || above == below && !above_first;
            let (next, rows, goes_down) = match (up, down) {
                (_, Some((next, rows))) if goes_down || up.is_none() => (next, rows, true),
                (Some((next, rows)), _) => (next, rows, false),
                _ => return low,
            };
            used += rows;
            let most = most && down.is_some();
            if used + usize::from(most && !goes_down && above == below) > self.height {
                return low;
            }
            match goes_down {
                true => (high, below) = (next, below + rows),
                false => (low, above) = (next, above + rows),
            }
        }
    }

    /// The place where a window starts that has some rows above a line. Measured: the missing
    /// lines right above it count, and those further up only if they are enough.
    fn raised_edge(&self, row: usize, around: usize) -> Edge {
        let mut low = row;
        let mut above = 0;
        while above < around || low == row && around > 0 {
            let next = self.line_above(low);
            if next == 0 {
                break;
            }
            if low == row {
                above = self.all_missing(row);
            }
            above += self.text_rows_of(next);
            low = next;
            if above + self.all_missing(low) >= around {
                break;
            }
        }
        let most = (self.height.saturating_sub(1) / 2).saturating_sub(above);
        let fill = match low {
            low if low == row || low == 1 => 0,
            low => self.all_missing(low).min(most),
        };
        Edge { row: low, fill }
    }

    /// Scroll as little as brings the cursor into view, or put it in the middle if it is far
    /// away.
    pub(crate) fn follow_rows(&mut self, here: Pos, around: usize) {
        let height = self.height.max(1);
        let row = here.row;
        let top = self.top_edge();
        if std::mem::take(&mut self.middle) {
            return self.set_edge(self.middle_edge(row, false, false, false));
        }
        let (above, below) = self.edges(row);
        let mut first = self.risen(above, around).0;
        if first.row == 1 {
            // Missing lines before the first line are not in the way.
            first.fill = 0;
        }
        if first.is_above(top) {
            let away = match row < top.row {
                true => around + self.lines(row, top.row).take(height).count(),
                false => around.saturating_sub(self.lines(top.row, row).count()),
            };
            let far = away > (height / 2).saturating_sub(2).max(1);
            return self.set_edge(match far {
                true => self.middle_edge(row, false, false, false),
                false => self.raised_edge(row, around),
            });
        }
        let last = self.sunk(below, around).0;
        let least = self.risen(last, height).0;
        if !top.is_above(least) {
            return self.set_edge(top);
        }
        // The window moves no further than it must if it has room for the rows down to the line,
        // and for as many below it.
        let mut bottom = self.sunk(top, height).0;
        let near = self.lines(bottom.row, row).take(height + 1).count() <= height;
        // Measured: the missing lines above the first line that are scrolled away count too.
        let mut hidden = match top.row {
            1 => 0,
            _ => self.all_missing(top.row) - top.fill,
        };
        while bottom.is_above(above) && hidden <= height {
            let Some((next, rows)) = self.sink(bottom) else {
                break;
            };
            (bottom, hidden) = (next, hidden + rows);
        }
        let far = hidden * 2 + self.text_rows_of(row) > height;
        let most = match around {
            0 => !near,
            _ => hidden + around > height,
        };
        self.set_edge(match far {
            true => self.middle_edge(row, false, around > 0 || near, most),
            false => least,
        });
    }

    /// Ctrl-B, D, E, F, U, and Y. Returns the line where the cursor goes.
    pub(crate) fn scroll_rows(&mut self, key: u8, n: usize, distance: usize) -> Result<usize> {
        const NO_MORE: &str = "No more lines";
        let height = self.height.max(1);
        let row = self.editor.fold_start(self.pos.row);
        let top = self.top_edge();
        let last = self.editor.fold_start(self.end());
        let lowest = Edge { row: last, fill: 0 };
        let page = self
            .editor
            .num("window")
            .min(height)
            .saturating_sub(2)
            .max(1);
        let limited = |edge: Edge, most: Edge| if most.is_above(edge) { most } else { edge };
        let (edge, row) = match key {
            5 | 25 => {
                let mut edge = top;
                for _ in 0..n.min(self.editor.buffer.len().max(1) * 2 + height) {
                    let next = if key == 5 {
                        self.sink(edge)
                    } else {
                        self.rise(edge)
                    };
                    match next {
                        Some((next, _)) if !lowest.is_above(next) => edge = next,
                        _ => break,
                    }
                }
                (edge, row)
            }
            4 => {
                let most = self.last_edge();
                let most = if most.is_above(top) { top } else { most };
                let (there, used) = self.sunk(top, distance);
                let far = if most.is_above(there) { distance } else { used };
                if row == last {
                    return Err(NO_MORE);
                }
                (
                    limited(there, most),
                    self.sunk(self.edges(row).0, far).0.row,
                )
            }
            21 => {
                if row == 1 && self.rise(top).is_none() {
                    return Err(NO_MORE);
                }
                let (there, used) = self.risen(top, distance);
                let far = if used < distance { distance } else { used };
                (there, self.risen(self.edges(row).0, far).0.row)
            }
            6 => {
                let mut edge = top;
                for _ in 0..n.min(self.end()) {
                    edge = limited(self.sunk(edge, page).0, lowest);
                }
                (edge, edge.row)
            }
            _ => {
                let mut edge = top;
                for _ in 0..n.min(self.end()) {
                    edge = self.risen(edge, page).0;
                }
                (edge, usize::MAX)
            }
        };
        if edge == top && matches!(key, 2 | 5 | 6 | 25) {
            return Err(NO_MORE);
        }
        self.set_edge(edge);
        let row = match row {
            usize::MAX => self.bottom(),
            row => row.clamp(1, last),
        };
        Ok(self.within(row))
    }

    /// zt, zz, and zb, with what scrolloff keeps around the line.
    pub(crate) fn place_row(&mut self, key: u8, row: usize, around: usize) {
        let (above, below) = self.edges(row);
        let edge = match key {
            // Measured: the missing lines right above it count, and none of those further up.
            b't' => match self.all_missing(row) {
                own if own >= around => Edge { row, fill: around },
                own => {
                    let (mut low, mut above) = (row, own);
                    while above < around && self.line_above(low) > 0 {
                        low = self.line_above(low);
                        above += self.text_rows_of(low);
                    }
                    Edge { row: low, fill: 0 }
                }
            },
            b'z' => self.middle_edge(row, true, false, false),
            _ => self.risen(self.sunk(below, around).0, self.height.max(1)).0,
        };
        let edge = match above.is_above(edge) {
            true => above,
            false => edge,
        };
        self.set_edge(edge);
    }
}
