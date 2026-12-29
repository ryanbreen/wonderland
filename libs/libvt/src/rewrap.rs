//! The main screen and its history in another size: a line that was wrapped is wrapped again, as wide
//! as the screen is now.
use super::{grid::Grid, Cell, SavedCursor, SPACER, WRAPS};
use alloc::{collections::VecDeque, vec::Vec};

/// A row and a column. `full` says that the graphic there filled the row, and the next one begins another.
#[derive(Clone, Copy, Default)]
struct Place {
    row: usize,
    column: usize,
    full: bool,
}

/// What a change of the size has to do with.
pub(super) struct Screen<'a> {
    pub history: &'a mut VecDeque<Vec<Cell>>,
    /// Rows of the history that only a change of the size put there, at its end.
    pub lifted: &'a mut usize,
    pub cells: &'a mut Grid,
    /// Rows for which the screen has no place, below its last one.
    pub below: &'a mut Vec<Vec<Cell>>,
    pub cursor: &'a mut SavedCursor,
    pub saved: &'a mut SavedCursor,
    pub view_offset: &'a mut usize,
}

impl Screen<'_> {
    /// Change the size from `old_cols` columns. The rows that hold text and the cursor stay on the screen if
    /// they fit. If not, the first ones go to the history, until the cursor is in the first row, and what
    /// is still too much waits below. With more room, that comes back first, and then the end of the history.
    pub(super) fn resize(self, old_cols: usize, cols: usize, rows: usize, wide_cells: bool) {
        let old_rows = self.cells.len() / old_cols;
        let top = self.history.len();
        let cursor_row = self.cursor.y as usize;
        let last = if self.below.is_empty() {
            let text = self.cells.chunks_exact(old_cols).rposition(|row| !row.iter().all(Cell::is_blank));
            text.map_or(cursor_row, |last| last.max(cursor_row))
        } else {
            old_rows - 1
        };
        let mut text = core::mem::take(self.history);
        text.extend(self.cells.chunks_exact(old_cols).take(last + 1).map(<[Cell]>::to_vec));
        text.extend(self.below.drain(..));

        let at = |row, column| Place { row, column, full: false };
        // The rows that count: the first of the screen, its last one with text, the first that was lifted, and
        // the first that the view shows. Then the saved cursor, if its row is there, and the cursor.
        let saved_row = usize::try_from(top as isize + self.saved.y).ok().filter(|&row| row < text.len());
        let full = |cursor: &SavedCursor| cursor.pending_wrap && cursor.autowrap;
        let mut places = [
            at(top, 0),
            at(top + last, usize::MAX),
            at(top - *self.lifted, 0),
            at(top - *self.view_offset, 0),
            Place { row: saved_row.unwrap_or(0), column: self.saved.x, full: full(self.saved) },
            Place { row: top + cursor_row, column: self.cursor.x, full: full(self.cursor) },
        ];
        if cols != old_cols { text = wrap(&text, cols, wide_cells, &mut places); }
        let [new_top, mut new_last, lifted, view, saved, cursor] = places;
        // Past the text of the last row, the cursor can be in a row that only it needs.
        new_last.row = new_last.row.max(cursor.row);

        let used = new_last.row + 1 - new_top.row;
        let up = used.saturating_sub(rows).min(cursor.row - new_top.row);
        let risen = rows.saturating_sub(used).min(text.len() - 1 - new_last.row);
        // A taller screen takes as many rows back as it is taller. A wider one takes those that a narrower one
        // lifted, or, if it was full, as many as its text needs less now.
        let taller = rows.saturating_sub(old_rows).saturating_sub(risen);
        let wider = if *self.lifted != 0 { new_top.row - lifted.row }
            else if last + 1 == old_rows { old_rows.saturating_sub(used) }
            else { 0 };
        let down = (taller + wider).min(rows.saturating_sub(used + risen)).min(new_top.row);
        let first = new_top.row + up - down;

        *self.below = text.split_off(text.len().min(first + rows)).into();
        let mut cells: Vec<Cell> = Vec::with_capacity(cols * rows);
        for row in text.drain(first..) { cells.extend(row); }
        cells.resize(cols * rows, Cell::blank());
        *self.cells = cells.into();
        *self.history = text;
        *self.lifted = first.saturating_sub(lifted.row);
        // Someone who looks at the history goes on looking at the same rows.
        if *self.view_offset != 0 { *self.view_offset = first.saturating_sub(view.row); }
        self.saved.y = match saved_row {
            Some(_) => saved.row as isize - first as isize,
            None => self.saved.y + top as isize + new_last.row as isize - (top + last) as isize - first as isize,
        };
        if saved_row.is_some() { (self.saved.x, self.saved.pending_wrap) = (saved.column, saved.full); }
        (self.cursor.x, self.cursor.y, self.cursor.pending_wrap) = (cursor.column, (cursor.row - first) as isize, cursor.full);
    }
}

/// Wrap the lines of `rows` at `cols` columns, and say where the `places` are then. The last of them is the
/// cursor, up to which a line has text even if that is only spaces.
fn wrap(rows: &VecDeque<Vec<Cell>>, cols: usize, wide_cells: bool, places: &mut [Place; 6]) -> VecDeque<Vec<Cell>> {
    let mut wrapped = VecDeque::with_capacity(rows.len());
    let mut line: Vec<Cell> = Vec::new();
    let old = *places;
    // Where each place is in its line.
    let mut within = [None; 6];
    for (number, row) in rows.iter().enumerate() {
        let start = line.len();
        let end = row.last().copied().unwrap_or(Cell::blank());
        let goes_on = end.flags & WRAPS != 0;
        // What follows the text to the end of the row is no text, whether a program erased it or wrote spaces.
        let filled = |cell: &Cell| cell.is_plain_space() && cell.bg == end.bg;
        let length = if goes_on { row.len() - usize::from(end.flags & SPACER != 0) }
            else { row.iter().rposition(|cell| !filled(cell)).map_or(0, |last| last + 1) };
        line.extend(&row[..length]);
        if let Some(last) = line[start..].last_mut() { last.flags &= !WRAPS; }
        for (within, place) in within.iter_mut().zip(&old).filter(|(_, place)| place.row == number) {
            let column = if place.column == usize::MAX { length.saturating_sub(1) } else { place.column + usize::from(place.full) };
            *within = Some(start + if goes_on { column.min(length) } else { column });
        }
        if goes_on && number + 1 < rows.len() { continue; }

        let fill = Cell { bg: end.bg, ..Cell::blank() };
        let fill = if goes_on || !end.is_plain_space() { Cell::blank() } else { fill };
        if let Some(cursor) = within[5] { line.resize(line.len().max(cursor), fill); }
        let mut new: Vec<Cell> = Vec::with_capacity(cols);
        for (index, &cell) in line.iter().enumerate() {
            let mut cell = cell;
            let wide = wide_cells && cell.is_wide();
            if wide && cols == 1 { cell.cut_wide(); }
            if new.len() == cols || wide && cols > 1 && new.len() + 1 == cols {
                if new.len() < cols { new.push(Cell { flags: SPACER, ..Cell::blank() }); }
                new[cols - 1].flags |= WRAPS;
                wrapped.push_back(core::mem::replace(&mut new, Vec::with_capacity(cols)));
            }
            for (place, _) in places.iter_mut().zip(&within).filter(|(_, within)| **within == Some(index)) {
                *place = Place { row: wrapped.len(), column: new.len(), full: false };
            }
            new.push(cell);
        }
        for (place, within) in places.iter_mut().zip(&mut within) {
            if let Some(past) = within.take().and_then(|within| within.checked_sub(line.len())) {
                let column = new.len() + past;
                *place = Place { row: wrapped.len(), column: column.min(cols - 1), full: past == 0 && column == cols };
            }
        }
        new.resize(cols, fill);
        wrapped.push_back(new);
        line.clear();
    }
    wrapped
}
