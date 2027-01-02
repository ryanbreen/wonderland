//! Where the characters of a line are on the screen, and which lines the screen shows.
//! Vim's reference manual, options.txt (wrap, linebreak, showbreak, display, and scrolloff)
//! and scroll.txt.
use crate::beyond::Inside;
use crate::edit::{Result, Text, Visual};
use crate::motion::{blank, first, next, prev, Pos};
use bu_bytes::{ByteSlice, Unit};
use bu_lines::Columns;
use std::rc::Rc;

/// How the screen lays a line out. A line that is folded goes on for as many rows as it
/// needs, and its columns count on from one row to the next.
#[derive(Clone, PartialEq)]
pub(crate) struct Rows {
    pub columns: Columns,
    /// The columns of a row that are for text.
    pub width: usize,
    pub wrap: bool,
    /// Whether linebreak breaks a line after a byte.
    breaks: Option<[bool; 256]>,
    /// What showbreak puts at the start of the rows after the first, and its cells.
    pub mark: Vec<u8>,
    marked: usize,
    indents: Option<Indents>,
    /// The texts inside the line that are not a part of it.
    pub inside: Vec<Inside>,
}

/// The rows that a line needs in a layout, with or without a mark at its end.
pub(crate) struct Measured {
    line: Text,
    rows: Rc<Rows>,
    ends: bool,
    tall: usize,
}

/// The layout of the lines, and what it was made from.
pub(crate) struct LaidOut {
    rows: Rc<Rows>,
    /// Whether list marks the ends of the lines.
    ends: bool,
    basis: (u64, bool, usize, usize, bool, bool),
}

/// Where one character is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Place {
    /// Its offset in the line.
    pub at: usize,
    /// Its first column.
    pub start: usize,
    /// How many cells it has.
    pub cells: usize,
    /// The column after it, and after the blanks that linebreak adds.
    pub end: usize,
}

fn is_plain(b: &u8) -> bool {
    matches!(b, b' '..=b'~')
}

/// How many characters of one cell a text starts with.
fn plain(text: &[u8]) -> usize {
    const STEP: usize = 64;
    let whole = text
        .chunks_exact(STEP)
        .take_while(|part| part.iter().fold(true, |all, b| all & is_plain(b)))
        .count()
        * STEP;
    whole + text[whole..].iter().take_while(|b| is_plain(b)).count()
}

/// How breakindent moves the rows of a line after its first one to the indent of the line.
#[derive(Clone, Copy, PartialEq)]
struct Indents {
    shift: isize,
    /// The columns that stay for the text.
    least: usize,
    /// The indent of all lines, if it is not 0.
    column: usize,
    /// Whether showbreak comes before the indent.
    mark_first: bool,
}

impl Rows {
    /// The layout of text that is not in a file, on one row.
    pub fn plain(width: usize) -> Self {
        Self {
            columns: crate::display::PLAIN,
            width,
            wrap: false,
            breaks: None,
            mark: Vec::new(),
            marked: 0,
            indents: None,
            inside: Vec::new(),
        }
    }

    /// The cells before the text in the rows of a line after its first one.
    pub fn marked(&self, line: &[u8]) -> usize {
        self.marked + self.indent(line)
    }
    fn indent(&self, line: &[u8]) -> usize {
        let Some(how) = self.indents.filter(|_| self.wrap) else {
            return 0;
        };
        let room = self.width.saturating_sub(how.least);
        if how.column > 0 {
            return how.column.min(room);
        }
        let blanks = line.iter().take_while(|b| matches!(b, b' ' | b'\t'));
        let indent = self.columns.width(&line[..blanks.count()]);
        let indent = indent.saturating_add_signed(how.shift);
        // Measured: the mark is a part of the indent if it comes first.
        let mark = if how.mark_first { self.marked } else { 0 };
        indent.saturating_sub(mark).min(room)
    }
    /// What these rows of a line start with.
    pub fn lead(&self, line: &[u8]) -> Vec<u8> {
        let mark = if self.marked > 0 { &self.mark[..] } else { b"" };
        let blanks = vec![b' '; self.indent(line)];
        match self.indents {
            Some(how) if !how.mark_first => [&blanks, mark].concat(),
            _ => [mark, &blanks].concat(),
        }
    }

    /// What fills the last cell of a row where a wide character does not fit.
    pub fn filler(&self) -> &'static [u8] {
        if self.breaks.is_some() {
            b" "
        } else {
            b">"
        }
    }

    /// Whether a line has nothing but its characters: no blanks or marks between them.
    fn is_simple(&self, line: &[u8]) -> bool {
        let folds = self.wrap && (self.breaks.is_some() || self.marked(line) > 0);
        !folds && self.inside.is_empty()
    }

    /// Whether a line is so short that one row has it, with any mark at its end.
    fn is_short(&self, line: &[u8]) -> bool {
        if line.len() >= self.width {
            return false;
        }
        let tabs = line.iter().filter(|&&b| b == b'\t').count();
        let wide = tabs.saturating_mul(self.columns.tabstop.widest().max(2) - 1);
        line.iter()
            .fold(true, |all, b| all & (is_plain(b) | (*b == b'\t')))
            && wide.saturating_add(line.len()) < self.width
    }

    /// The place of each character from an offset on whose column is known.
    fn places<'a>(
        &'a self,
        line: &'a [u8],
        from: usize,
        mut col: usize,
    ) -> impl Iterator<Item = (Place, Unit)> + 'a {
        let width = self.width.max(1);
        let marked = self.marked(line);
        let mut along = self.columns.along(col);
        let lead = self.breaks.as_ref().map_or(0, |breaks| {
            let is_break = |b: &&u8| breaks[usize::from(**b)];
            line.iter().take_while(is_break).count()
        });
        line[from..].unit_indices().map(move |(at, unit)| {
            let at = from + at;
            if !self.inside.is_empty() {
                let before = |own: &Inside| own.at == at;
                col = self.over_inside(col, marked, before);
            }
            let start = self.start(col, marked);
            // Marks count for the places that a tab goes to, but not the one right before it.
            let first = self.wrap && start > width && start % width == marked;
            let marks = if first { marked } else { 0 };
            let cells = along.cells(unit, start - marks);
            // A character that combines stays with the one before it.
            let mut start = if cells == 0 { col } else { start };
            let wide = cells == 2 && matches!(unit, Unit::Scalar(c) if !c.is_ascii());
            if self.wrap && wide && start % width == width - 1 {
                // It does not fit, and goes to the next row whole.
                start += 1 + marked;
            }
            let mut end = start.saturating_add(cells);
            if self.wrap && cells > 0 {
                end += ((end - 1) / width - start / width) * marked;
                end = self.broken(line, lead, at + unit.width(), (start, end));
            }
            col = end;
            (
                Place {
                    at,
                    start,
                    cells,
                    end,
                },
                unit,
            )
        })
    }

    /// The column after the texts that stand at some place in the line.
    fn over_inside(&self, col: usize, marked: usize, stands: impl Fn(&Inside) -> bool) -> usize {
        let width = self.width.max(1);
        let all = self
            .inside
            .iter()
            .filter(|own| own.cells > 0 && stands(own));
        all.fold(col, |col, own| {
            let start = self.start(col, marked);
            let end = start.saturating_add(own.cells);
            match self.wrap {
                true => end + ((end - 1) / width - start / width) * marked,
                false => end,
            }
        })
    }
    /// Where a character goes after a column: past the mark at the start of a row.
    fn start(&self, col: usize, marked: usize) -> usize {
        let begins = self.wrap && col > 0 && col.is_multiple_of(self.width);
        col + if begins { marked } else { 0 }
    }

    /// The end of a character's cells. With linebreak, the last character before a word that
    /// does not fit in the row takes the rest of the row. The line starts with `lead` bytes
    /// that can come before a word.
    fn broken(
        &self,
        line: &[u8],
        lead: usize,
        after: usize,
        (start, end): (usize, usize),
    ) -> usize {
        let Some(breaks) = &self.breaks else {
            return end;
        };
        let is_break = |b: &u8| breaks[usize::from(*b)];
        let ends = after > 0 && is_break(&line[after - 1]);
        if !ends || line.get(after).is_none_or(is_break) || end.is_multiple_of(self.width) {
            return end;
        }
        let row = (end.max(start + 1) - 1) / self.width;
        let edge = (row + 1) * self.width;
        if after <= lead {
            // The first word stays where it is.
            return end;
        }
        let (mut col, mut ended) = (end, false);
        let mut along = self.columns.along(end);
        for (i, unit) in line[after..].unit_indices() {
            // Measured: what comes after the word up to the next one has to fit as well.
            let ends = is_break(&line[after + i]);
            if ended && !ends {
                break;
            }
            ended = ends;
            col += along.cells(unit, col);
            if col > edge {
                return edge;
            }
        }
        end
    }

    /// Start from a place as far on as is simple to find: at a column or before it, and at
    /// an offset or before it.
    fn skip(&self, line: &[u8], col: usize, at: usize) -> usize {
        if !self.is_simple(line) {
            return 0;
        }
        plain(&line[..at.min(line.len()).min(col)]).saturating_sub(1)
    }

    /// The characters from the one before a column on.
    pub fn from<'a>(
        &'a self,
        line: &'a [u8],
        col: usize,
    ) -> impl Iterator<Item = (Place, Unit)> + 'a {
        let start = self.skip(line, col, usize::MAX);
        self.places(line, start, start)
    }

    /// Where the character at an offset is, or the end of the line.
    pub fn place(&self, line: &[u8], offset: usize) -> Place {
        let start = self.skip(line, usize::MAX, offset);
        let mut end = start;
        for (place, _) in self.places(line, start, start) {
            if place.at >= offset {
                return place;
            }
            end = place.end;
        }
        // Measured: the end of a line is before a text that stands there.
        let start = self.start(end, self.marked(line));
        Place {
            at: line.len(),
            start,
            cells: 1,
            end: start + 1,
        }
    }

    /// The column where the cursor rests in command mode: the last cell of a tab, and the
    /// first of any other character.
    pub fn column(&self, line: &[u8], offset: usize) -> usize {
        let place = self.place(line, offset);
        let tab = line[place.at..].starts_with(b"\t") && !self.columns.list;
        place.start + if tab { place.cells.max(1) - 1 } else { 0 }
    }

    /// The character at a column, or the last one.
    pub fn at_column(&self, line: &[u8], goal: usize) -> usize {
        let mut last = 0;
        for (place, _) in self.from(line, goal) {
            // A character that combines is part of the one before it.
            if place.cells > 0 {
                last = place.at;
            }
            if place.end > goal {
                break;
            }
        }
        last
    }

    /// The column after the texts at the end of a line.
    fn over_end(&self, line: &[u8], end: usize, marked: usize) -> usize {
        match self.inside.is_empty() {
            true => end,
            false => self.over_inside(end, marked, |own| own.at >= line.len()),
        }
    }
    /// The column after a line, with the mark that list puts there.
    fn end(&self, line: &[u8], ends: bool) -> usize {
        let start = self.skip(line, usize::MAX, usize::MAX);
        let last = self.places(line, start, start).last();
        let end = last.map_or(0, |(place, _)| place.end);
        self.over_end(line, end, self.marked(line)) + usize::from(ends)
    }
}

impl Visual {
    /// The columns before the text: the sign of a command line, those of the folds and of
    /// signcolumn, and the line's number.
    pub(crate) fn margin(&self) -> usize {
        let sign = usize::from(self.line_sign().is_some());
        sign + self.fold_width() + self.sign_width() + self.number_width()
    }

    /// The columns that show the folds.
    pub(crate) fn fold_width(&self) -> usize {
        self.editor.num("foldcolumn").min(self.width() - 1)
    }

    /// The columns for signs in front of the numbers.
    pub(crate) fn sign_width(&self) -> usize {
        let shows = match self.editor.value("signcolumn") {
            b"yes" => true,
            b"no" => false,
            b"number" if self.has_numbers() => false,
            _ => self.editor.has_signs(),
        };
        match shows {
            true => 2.min(self.width() - 1 - self.fold_width()),
            false => 0,
        }
    }
    fn has_numbers(&self) -> bool {
        self.editor.numbered() || self.editor.flag("relativenumber")
    }
    /// Whether signs take the place of numbers.
    pub(crate) fn signs_for_numbers(&self) -> bool {
        self.editor.value("signcolumn") == b"number"
            && self.has_numbers()
            && self.editor.has_signs()
    }

    pub(crate) fn number_width(&self) -> usize {
        if !self.has_numbers() {
            return 0;
        }
        let least = self.editor.num("numberwidth");
        let digits = self.end().to_string().len();
        let room = self.width() - 1 - self.fold_width() - self.sign_width();
        let digits = digits.max(if self.signs_for_numbers() { 2 } else { 1 });
        (digits + 1).max(least).min(room)
    }

    pub(crate) fn rows(&self) -> Rc<Rows> {
        self.laid_out().0
    }

    /// The layout of the lines, and whether list marks their ends. One key asks for it many
    /// times, so it stays until something that it depends on is another.
    fn laid_out(&self) -> (Rc<Rows>, bool) {
        let basis = (
            self.editor.options_version(),
            self.editor.numbered(),
            self.end().ilog10() as usize,
            self.width(),
            self.line_sign().is_some(),
            self.editor.has_signs(),
        );
        let mut layout = self.lines_laid.borrow_mut();
        let known = layout.take().filter(|layout| layout.basis == basis);
        let known = known.unwrap_or_else(|| LaidOut {
            rows: Rc::new(self.lay_out()),
            ends: self.editor.flag("list") && self.list_chars().eol.is_some(),
            basis,
        });
        let known = layout.insert(known);
        (known.rows.clone(), known.ends)
    }

    fn lay_out(&self) -> Rows {
        let wrap = self.editor.flag("wrap");
        let mark = self.editor.value("showbreak").to_vec();
        let width = (self.width() - self.margin()).max(1);
        let marked = self.columns().width(&mark);
        let marked = if wrap && marked < width { marked } else { 0 };
        let breaks = self.editor.flag("linebreak").then(|| {
            let mut breaks = [false; 256];
            for &b in self.editor.value("breakat") {
                breaks[usize::from(b)] = true;
            }
            breaks
        });
        let indents = self.editor.flag("breakindent").then(|| {
            let mut indents = Indents {
                shift: 0,
                least: 20,
                column: 0,
                mark_first: false,
            };
            for part in self.editor.value("breakindentopt").split(|&b| b == b',') {
                let number = |start: &[u8]| {
                    let number = std::str::from_utf8(part.strip_prefix(start)?).ok()?;
                    number.parse::<isize>().ok()
                };
                let size = |start| number(start).map(isize::unsigned_abs);
                indents.shift = number(b"shift:").unwrap_or(indents.shift);
                indents.least = size(b"min:").unwrap_or(indents.least);
                indents.column = size(b"column:").unwrap_or(indents.column);
                indents.mark_first |= part == b"sbr";
            }
            indents
        });
        Rows {
            inside: Vec::new(),
            indents,
            columns: self.columns(),
            width,
            wrap,
            breaks,
            mark,
            marked,
        }
    }

    /// How many rows the screen goes down for another first line, or up if it is negative.
    pub(crate) fn rows_since(&self, top: usize) -> isize {
        let (low, high) = (self.top.min(top), self.top.max(top));
        let most = self.height + 1;
        let lines = self.lines(low, high).take(most);
        let rows: usize = lines.map(|row| self.tall(row).min(most)).sum();
        let rows = rows.min(most) as isize;
        if self.top < top {
            -rows
        } else {
            rows
        }
    }

    /// The lines from one up to another that have a row on the screen: the first of a closed fold,
    /// and all that are in none.
    pub(crate) fn lines(&self, from: usize, to: usize) -> impl Iterator<Item = usize> + '_ {
        let mut next = from;
        std::iter::from_fn(move || {
            let row = next;
            next = self.line_below(row);
            (row < to).then_some(row)
        })
    }
    /// The next one of those below a line, which can be past the end.
    pub(crate) fn line_below(&self, row: usize) -> usize {
        self.editor.below(row, 1)
    }
    /// And the one above it, or 0.
    pub(crate) fn line_above(&self, row: usize) -> usize {
        self.editor.above(row, 1)
    }

    /// How many rows a line has on the screen.
    pub(crate) fn tall(&self, row: usize) -> usize {
        self.tall_in(row, &self.laid_out())
    }
    fn tall_in(&self, row: usize, laid: &(Rc<Rows>, bool)) -> usize {
        self.text_tall(row, laid) + self.missing_above(row)
    }
    /// How many times the text of a line goes on in another row.
    fn folds_of(&self, row: usize) -> usize {
        let laid = self.laid_out();
        let tall = self.text_tall(row, &laid);
        if !self.editor.buffer.has_virtual() || tall == 1 {
            return tall - 1;
        }
        let rows = self.with_inside(&laid.0, row);
        let end = rows.end(self.line(row), laid.1);
        (tall - self.texts_above(row) - self.tail(&rows, row, end).1).max(1) - 1
    }
    /// The same without the rows for lines that only another text has.
    fn text_tall(&self, row: usize, (rows, ends): &(Rc<Rows>, bool)) -> usize {
        let ends = *ends;
        let line = self.editor.buffer.shared_line(row);
        if self.editor.buffer.has_virtual() {
            let own = line.filter(|line| !line.properties().is_empty());
            if let Some(line) = own.filter(|_| self.editor.closed_fold(row).is_none()) {
                let rows = &self.with_inside(rows, row);
                let end = rows.end(line, ends);
                let tall = match rows.wrap {
                    true => end.max(1).div_ceil(rows.width),
                    false => 1,
                };
                return tall + self.tail(rows, row, end).1 + self.texts_above(row);
            }
        }
        let Some(line) = line.filter(|line| rows.wrap && !rows.is_short(line)) else {
            return 1;
        };
        if self.editor.closed_fold(row).is_some() {
            return 1;
        }
        // One key asks for this several times, and 1 MB takes 10 ms with linebreak.
        let mut last = self.measured.borrow_mut();
        let known = |m: &&Measured| m.line.is(line) && Rc::ptr_eq(&m.rows, rows) && m.ends == ends;
        if let Some(known) = last.as_ref().filter(known) {
            return known.tall;
        }
        let tall = rows.end(line, ends).max(1).div_ceil(rows.width);
        *last = Some(Measured {
            line: line.clone(),
            rows: rows.clone(),
            ends,
            tall,
        });
        tall
    }

    /// The motions g0, g^, gm, and g$, which go to a place in the cursor's row, and gj and
    /// gk, which go to another row.
    pub(crate) fn move_in_rows(&mut self, key: u8, n: usize, operating: bool) -> Result<Pos> {
        let mut rows = self.rows_of(self.pos.row);
        let mut p = self.pos;
        let place = rows.place(self.line(p.row), p.col);
        let (width, fold) = match rows.wrap {
            true => (rows.width, place.start / rows.width),
            false => (rows.width, 0),
        };
        let begin = match rows.wrap {
            true => fold * width,
            false => self.left,
        };
        let line = self.line(p.row);
        match key {
            b'0' | b'^' => {
                p.col = rows.at_column(line, begin);
                if fold > 0 && rows.place(line, p.col).start < begin {
                    p.col = next(line, p.col);
                }
                if key == b'^' {
                    let text = line[p.col..].iter().position(|b| !blank(b));
                    p.col = text.map_or(prev(line, line.len()), |at| p.col + at);
                }
                return Ok(p);
            }
            b'm' => {
                p.col = rows.at_column(line, begin + width / 2);
                return Ok(p);
            }
            b'$' => {
                let goal = begin + width - 1;
                p.col = rows.at_column(line, goal);
                // The last row can end before the window does.
                self.goal = Some(goal.min(rows.place(line, p.col).end - 1));
                return Ok(p);
            }
            _ => {}
        }
        let up = key == b'k';
        let ends = self.goal == Some(usize::MAX);
        let goal = self.goal.unwrap_or_else(|| self.goal_here(&rows));
        let across = match ends {
            true => width - 1,
            false => goal % width,
        };
        let mut fold = fold;
        let mut beyond = false;
        let mut last = self.folds_of(p.row);
        for step in 0..n {
            if up && fold > 0 {
                fold -= 1;
            } else if !up && fold < last {
                fold += 1;
            } else {
                let next = match up {
                    true => self.editor.above(p.row, 1),
                    false => self.editor.below(p.row, 1),
                };
                if next == 0 || next > self.end() {
                    if step == 0 {
                        return Err("No more lines");
                    }
                    beyond = true;
                    break;
                }
                p.row = next;
                last = self.folds_of(p.row);
                rows = self.rows_of(p.row);
                fold = if up { last } else { 0 };
            }
        }
        let goal = fold * width + across;
        let line = self.line(p.row);
        // showbreak can be where the cursor would go, which still remembers its own column.
        let after = fold * width + if fold > 0 { rows.marked(line) } else { 0 };
        p.col = rows.at_column(line, goal.max(after));
        if self.anchor.is_some() && rows.place(line, line.len()).start <= goal {
            // A selection takes the end of a shorter line too.
            p.col = line.len();
        }
        self.goal = Some(if ends { usize::MAX } else { goal });
        if beyond && operating {
            // The cursor goes there, and the operator does nothing.
            self.pos = p;
            return Err("No more lines");
        }
        Ok(p)
    }

    /// The row of the screen where the cursor is in its line, from 0.
    pub(crate) fn row_in_line(&self, here: Pos) -> usize {
        let rows = self.rows_of(here.row);
        let down = match rows.wrap && self.editor.closed_fold(here.row).is_none() {
            true => rows.place(self.line(here.row), here.col).start / rows.width,
            false => 0,
        };
        down + self.texts_above(here.row)
    }

    /// Go down from a line over whole lines that have at most some rows together. Returns
    /// the line after them.
    pub(crate) fn over(&self, from: usize, room: usize) -> usize {
        let (mut row, mut used) = (from, 0);
        let laid = self.laid_out();
        while row <= self.end() {
            used += self.tall_in(row, &laid);
            if used > room {
                break;
            }
            row = self.line_below(row);
        }
        row
    }

    /// Go up from a line over whole lines above it that have at most some rows together.
    pub(crate) fn under(&self, from: usize, room: usize) -> usize {
        let (mut row, mut used) = (from, 0);
        let laid = self.laid_out();
        while self.line_above(row) > 0 {
            let above = self.line_above(row);
            used += self.tall_in(above, &laid);
            if used > room {
                break;
            }
            row = above;
        }
        row
    }

    /// How many rows scrolloff keeps in view above and below the cursor.
    fn around(&self) -> usize {
        // Measured: a selection that the mouse dragged needs none.
        let most = if self.mouse.pulled {
            0
        } else {
            self.height / 2
        };
        self.editor.num("scrolloff").min(most)
    }

    /// The nearest line that the cursor can be on where the screen is now. The first line
    /// and the last one need no others around them.
    pub(crate) fn within(&self, row: usize) -> usize {
        let (around, bottom) = (self.around(), self.bottom());
        let (mut low, mut high) = (self.top, bottom);
        // The rows for missing lines on top of a line are above it too.
        let mut used = self.missing_above(low);
        let above = around.min(self.height.saturating_sub(1) / 2);
        while self.top > 1 && self.line_below(low) <= self.end() && used < above {
            used += self.tall(low);
            low = self.line_below(low);
            used += self.missing_above(low);
        }
        // Those for the line after the last one show as far as they fit.
        let next = self.line_below(bottom);
        used = match next <= self.end() && self.editor.has_fillers() {
            true => {
                let left = self.height.saturating_sub(self.between(self.top, next));
                left.min(self.missing_above(next))
            }
            false => 0,
        };
        while self.line_below(bottom) <= self.end() && high > self.top && used < around {
            used += self.tall(high);
            high = self.line_above(high);
        }
        if low <= high {
            // A line in a closed fold is as good as the first one.
            let start = self.editor.fold_start(row);
            let near = start.clamp(low, high);
            return if near == start { row } else { near };
        }
        // Not both fit: the first line that has the most rows on its shorter side.
        let shorter = |row: usize| {
            let below = self.between(self.line_below(row), bottom + 1);
            self.between(self.top, row).min(below)
        };
        let lines: Vec<_> = self.lines(high, low.min(bottom) + 1).collect();
        lines
            .into_iter()
            .rev()
            .max_by_key(|&row| shorter(row))
            .unwrap_or(bottom)
    }

    /// The line in the middle of those on the screen, by their rows.
    pub(crate) fn middle(&self) -> usize {
        let bottom = self.bottom();
        let mut half = self.between(self.top, bottom + 1).saturating_sub(1) / 2;
        let mut row = self.top;
        while row < bottom && half >= self.tall(row) {
            half -= self.tall(row);
            row = self.line_below(row);
        }
        row
    }

    /// The last line that the screen shows whole.
    pub(crate) fn bottom(&self) -> usize {
        let last = self.over(self.top, self.height) - 1;
        self.editor.fold_start(last).max(self.top)
    }

    /// The same, with all lines of a closed fold.
    pub(crate) fn last_shown(&self) -> usize {
        self.editor.fold_end(self.bottom())
    }

    /// The line at the top of the screen that puts another in the middle. Lines go around it
    /// as long as they fit, on the side that has fewer rows.
    fn centered(&self, row: usize, above_first: bool, end: usize, most: bool) -> usize {
        let (mut low, mut high) = (row, row);
        let (mut above, mut below) = (0, 0);
        let mut used = self.tall(row);
        loop {
            let down = match above.cmp(&below) {
                std::cmp::Ordering::Less => false,
                std::cmp::Ordering::Equal => !above_first,
                std::cmp::Ordering::Greater => true,
            };
            let last = self.line_below(high) > end;
            let down = low == 1 || down && !last;
            if down && last {
                return low;
            }
            let next = if down {
                self.line_below(high)
            } else {
                self.line_above(low)
            };
            let more = if next > self.end() {
                1
            } else {
                self.tall(next)
            };
            used += more;
            // Measured: after a long way, a last line that would fit on either side goes below.
            if used + usize::from(most && !down && above == below) > self.height {
                return low;
            }
            if down {
                high = next;
                below += more;
            } else {
                low = next;
                above += more;
            }
        }
    }

    /// Whether the window has room for the lines from `bottom` + 1 to `row`, and for as many
    /// lines below `row`. If it does, the window moves no further than it must to show `row`.
    fn reaches(&self, row: usize, bottom: usize) -> bool {
        let mut used = self.tall(row);
        let (mut low, mut high) = (self.line_above(row), self.line_below(row));
        while low > bottom {
            used += self.tall(low);
            used += if high > self.end() {
                1
            } else {
                self.tall(high)
            };
            if used > self.height {
                return false;
            }
            (low, high) = (self.line_above(low), self.line_below(high));
        }
        true
    }

    /// Go up from a line until scrolloff has its rows above it, with as many lines below.
    /// Returns the line, and whether all of them fit in the window.
    fn upward(&self, row: usize) -> (usize, bool) {
        let around = self.around();
        let (mut low, mut high) = (row, row);
        let (mut above, mut used) = (0, self.tall(row));
        while above < around && low > 1 {
            let more = self.tall(self.line_above(low));
            used += more;
            above += more;
            if used > self.height {
                return (low, false);
            }
            low = self.line_above(low);
            if above > around {
                break;
            }
            if self.line_below(high) <= self.end() {
                high = self.line_below(high);
                used += self.tall(high);
            }
            if used > self.height {
                return (low, false);
            }
        }
        (low, true)
    }

    /// The same for the rows below a line. Returns the last line.
    fn downward(&self, row: usize) -> (usize, bool) {
        let (mut low, mut high) = (row, row);
        let (mut below, mut used) = (0, self.tall(row));
        while below < self.around() && self.line_below(high) <= self.end() {
            let more = self.tall(self.line_below(high));
            used += more;
            if low > 1 {
                low = self.line_above(low);
                used += self.tall(low);
            }
            if used > self.height {
                return (high, false);
            }
            below += more;
            high = self.line_below(high);
        }
        (high, true)
    }

    /// Lines around one in pairs, below it first, until that side has its rows. Returns the
    /// first line, the last one, and whether they fit.
    fn paired(&self, row: usize, around: usize) -> (usize, usize, bool) {
        let (mut low, mut high) = (row, row);
        let (mut below, mut used) = (0, self.tall(row));
        while below < around && self.line_below(high) <= self.end() {
            let next = self.line_below(high);
            let more = self.tall(next);
            used += more;
            below += more;
            if used > self.height {
                return (low, high, false);
            }
            if below >= around {
                return (low, next, true);
            }
            if low > 1 {
                used += self.tall(self.line_above(low));
                if used > self.height {
                    return (low, high, false);
                }
                low = self.line_above(low);
            }
            high = next;
        }
        (low, high, true)
    }

    /// The first line of those around one in pairs, above it first.
    fn raised(&self, row: usize) -> usize {
        let around = self.around();
        let (mut low, mut high) = (row, row);
        let (mut above, mut used) = (0, self.tall(row));
        while above < around && low > 1 {
            let more = self.tall(self.line_above(low));
            used += more;
            above += more;
            if used > self.height {
                break;
            }
            if above < around && self.line_below(high) <= self.end() {
                high = self.line_below(high);
                used += self.tall(high);
                if used > self.height {
                    break;
                }
            }
            low = self.line_above(low);
        }
        low
    }

    /// The rows from one line up to another, or a height that is too much.
    pub(crate) fn between(&self, from: usize, to: usize) -> usize {
        let lines = self.lines(from, to).take(self.height + 1);
        let laid = self.laid_out();
        lines.map(|row| self.tall_in(row, &laid)).sum()
    }

    /// Scroll as little as brings the cursor into view, or put it in the middle if it is
    /// far away. Measured on lines of all heights: how far that is, where the middle is, and
    /// what comes first when the lines around the cursor do not all fit.
    pub(crate) fn follow(&mut self, here: Pos) {
        let height = self.height.max(1);
        let end = self.end();
        if self.top > end {
            // Measured: a text that has become that short ends at the bottom of the screen.
            self.top = self.under(end + 1, height);
            let around = self.around();
            if self.top > 1 && here.row < self.top + around {
                self.top = self.centered(here.row, false, end, false);
            }
        }
        self.top = self.editor.fold_start(self.top.max(1));
        let here = Pos::new(self.editor.fold_start(here.row), here.col);
        let around = self.around();
        let tall = self.text_tall(here.row, &self.laid_out());
        if tall > height {
            // The line has the screen for itself, and scrolls in it.
            let row = self.row_in_line(here);
            if self.top != here.row {
                (self.top, self.skip) = (here.row, 0);
            }
            // Measured: on the way down, the rows above the screen count twice for scrolloff.
            let more = (row + around + 1).saturating_sub(height + 2 * self.skip);
            let least = (row + 1).saturating_sub(height).max(self.skip + more);
            self.skip = least
                .min(
                    row.saturating_sub(around)
                        .max(row + 1 - height.min(row + 1)),
                )
                .min(tall - height);
            return;
        }
        self.skip = 0;
        if self.scrolled == Some((self.top, here.row)) || self.settled == Some(self.view(here.row))
        {
            return;
        }
        if self.has_missing() {
            self.follow_rows(here, around);
            self.settled = Some(self.view(here.row));
            return;
        }
        match std::mem::take(&mut self.middle) {
            true => self.top = self.centered(here.row, false, end, false),
            false => {
                let top = self.top;
                self.uncover(here);
                self.scroll_more(top, here);
            }
        }
        self.settled = Some(self.view(here.row));
    }

    /// Scroll as far as scrolljump wants, where the cursor made the text move a little.
    fn scroll_more(&mut self, before: usize, here: Pos) {
        let least = self.editor.num("scrolljump") as isize;
        let least = match usize::try_from(least) {
            Ok(rows) => rows,
            // Below 0 it is a part of the window in percent.
            Err(_) => self.height * least.unsigned_abs().min(100) / 100,
        };
        if least < 2 || self.top == before {
            return;
        }
        let around = self.around();
        // Measured: half of the rows, or all of them on the way up, come beyond the cursor.
        if self.top > before {
            let beyond = around
                .max((least - 1) / 2)
                .min(self.height.saturating_sub(1));
            let last = self.under(self.end() + 1, self.height);
            let most = self.under(here.row, self.height / 2).min(last);
            let next = self.under(self.line_below(here.row), self.height - beyond);
            let far = self.editor.below(before, least);
            self.top = next.max(far).min(most).max(self.top);
        } else {
            let most = self.over(self.line_below(here.row), around);
            let most = self.under(most, self.height).max(1);
            let next = self.under(here.row, around.max(least - 1));
            self.top = next
                .min(self.editor.above(before, least))
                .max(most)
                .min(self.top);
        }
    }

    /// What decides which line is at the top of the screen.
    fn view(&self, row: usize) -> [usize; 9] {
        let rows = self.rows();
        let revision = self.editor.buffer.revision() as usize;
        let wrap = usize::from(rows.wrap);
        let around = self.around();
        [
            self.top,
            row,
            revision,
            self.height,
            rows.width,
            wrap,
            around,
            self.editor.folds_version(),
            self.editor.compared_version(),
        ]
    }

    /// Scroll to a line that does not have what scrolloff wants around it.
    fn uncover(&mut self, here: Pos) {
        let (height, end, around) = (self.height.max(1), self.end(), self.around());
        let above = self.top > 1 && self.between(self.top, here.row) < around;
        if here.row < self.top || above {
            let (low, fits) = self.upward(here.row);
            let away = match here.row < self.top {
                true => around + self.lines(here.row, self.top).take(height).count(),
                false => around.saturating_sub(self.lines(self.top, here.row).count()),
            };
            let far = away > (height / 2).saturating_sub(2).max(1);
            self.top = match far || !fits {
                true => self.centered(here.row, false, end, false),
                false => low,
            };
            return;
        }
        // Measured: a scrolloff of more than half the window keeps the cursor in the middle.
        let wanted = if self.mouse.pulled {
            0
        } else {
            self.editor.num("scrolloff")
        };
        let middle = wanted > height / 2;
        let around = match middle {
            true => wanted,
            false => around,
        };
        if middle && self.top == 1 && 2 * self.between(1, here.row) == height {
            // Measured: the lower one of the two rows in the middle does too at the start.
            return;
        }
        let below = self.between(self.line_below(here.row), end + 1).min(around);
        if self.between(self.top, here.row + 1) + below <= height {
            // Measured: such a window stays full at the end of the text too.
            let least = wanted.min(height.saturating_sub(below + self.tall(here.row)));
            if middle && self.top > 1 && self.between(self.top, here.row) < least {
                self.top = self.under(here.row, least);
            }
            return;
        }
        let (low, high, fits) = match middle {
            true => self.paired(here.row, around),
            false => {
                let (high, fits) = self.downward(here.row);
                (here.row, high, fits)
            }
        };
        let bottom = self.over(self.top, height) - 1;
        let hidden = self.between(bottom + 1, here.row);
        let far = !self.reaches(here.row, bottom);
        self.top = if middle && !fits {
            low
        } else if far {
            let lines = self.lines(bottom + 1, here.row);
            let near = lines.take(height + 1).count() <= height;
            let most = if around > 0 {
                hidden + around > height
            } else {
                !near
            };
            self.centered(here.row, around > 0 || near, end, most)
        } else if fits {
            let next = self.line_below(high);
            self.under(next, height).max(self.top).min(here.row)
        } else if high <= bottom {
            self.top
        } else {
            self.raised(here.row)
        };
    }

    /// The commands after z. The count before z is a line, and the dispatcher takes the
    /// size of the window that can follow it.
    pub fn reposition(&mut self, key: u8, count: usize) -> Result<()> {
        if matches!(key, b's' | b'e' | b'l' | b'h' | b'L' | b'H') {
            self.shift_screen(key, count.max(1));
            return Ok(());
        }
        self.follow(self.pos);
        let height = self.height.max(1);
        let named = match count {
            0 => self.pos.row,
            _ => count.min(self.end()),
        };
        let start = self.editor.fold_start(named);
        let mut row = start;
        let kept = match key {
            10 | 13 | b't' => b't',
            b'.' | b'z' => b'z',
            b'-' | b'b' => b'b',
            _ => 0,
        };
        let by_rows = kept != 0 && self.has_missing();
        match key {
            _ if by_rows => self.place_row(kept, row, self.around()),
            10 | 13 | b't' => {
                self.top = match self.upward(row) {
                    (low, true) => low,
                    _ => row,
                }
            }
            // The rows after the last line count as lines too.
            b'.' | b'z' => self.top = self.centered(row, false, usize::MAX, false),
            b'-' | b'b' => self.top = self.under(self.line_below(self.downward(row).0), height),
            b'+' => {
                if count == 0 {
                    let below = self.line_below(self.bottom()).min(self.end());
                    row = self.editor.fold_start(below);
                }
                self.top = row;
            }
            b'^' => {
                // The line above the window, or above the one that ends with the count's line.
                row = match count {
                    0 => self.line_above(self.top).max(1),
                    _ => self.under(self.line_below(row), height),
                };
                self.top = self.under(self.line_below(row), height);
            }
            _ => return Err(crate::edit::NOT_HERE),
        }
        self.top = self.top.min(row);
        self.scrolled = None;
        let line = self.line(if row == start { named } else { row });
        let col = match key {
            // These keep the column.
            b't' | b'z' | b'b' if row == self.editor.fold_start(self.pos.row) => return Ok(()),
            b't' | b'z' | b'b' => {
                let goal = self.goal_here(&self.rows());
                self.rows_of(if row == start { named } else { row })
                    .at_column(line, goal)
            }
            _ => first(line),
        };
        self.pos = Pos::new(if row == start { named } else { row }, col);
        self.goal = None;
        Ok(())
    }

    /// Move the text sideways, where lines are not folded.
    pub(crate) fn shift_screen(&mut self, key: u8, n: usize) {
        let rows = self.rows();
        if rows.wrap {
            return;
        }
        self.scroll_sideways(&rows, self.pos);
        let rows = self.rows_of(self.pos.row);
        let line = self.line(self.pos.row);
        let place = rows.place(line, self.pos.col);
        let half = rows.width / 2;
        let left = match key {
            b's' => place.start,
            b'e' => place.end.saturating_sub(rows.width),
            b'l' => self.left + n,
            b'h' => self.left.saturating_sub(n),
            b'L' => self.left + n * half,
            _ => self.left.saturating_sub(n * half),
        };
        // The cursor stays in view, and in its line.
        let last = rows.place(line, prev(line, line.len())).start;
        let left = left.min(last);
        let col = if place.start < left {
            let at = rows.at_column(line, left);
            match rows.place(line, at).start < left {
                true => next(line, at),
                false => at,
            }
        } else if place.end > left + rows.width {
            let at = rows.at_column(line, left + rows.width - 1);
            match rows.place(line, at).end > left + rows.width {
                true => prev(line, at),
                false => at,
            }
        } else {
            place.at
        };
        self.left = left;
        if col != self.pos.col {
            self.pos.col = col;
            self.goal = None;
        }
    }

    /// Where lines are not folded, scroll sideways to the cursor.
    pub(crate) fn scroll_sideways(&mut self, rows: &Rows, here: Pos) {
        let line = self.line(here.row);
        let place = rows.place(line, here.col);
        let tab = line[place.at..].starts_with(b"\t") && !rows.columns.list;
        // The cursor is at the end of a tab, and at the start of any other character.
        let start = match tab && !self.inserting {
            true => place.end - 1,
            false => place.start,
        };
        let end = place.end.max(start + 1).min(start + rows.width);
        let step = self.editor.num("sidescroll");
        let off = self
            .editor
            .num("sidescrolloff")
            .min(rows.width.saturating_sub(1) / 2);
        let left = if start < self.left + off {
            self.left + off - start
        } else if end + off > self.left + rows.width {
            end + off - self.left - rows.width
        } else {
            return;
        };
        let forward = start >= self.left + off;
        self.left = if step == 0 || left >= rows.width / 2 {
            // Far away, or without sidescroll: the cursor goes to the middle.
            start.saturating_sub(rows.width / 2)
        } else if forward {
            self.left + left.max(step)
        } else {
            self.left.saturating_sub(left.max(step))
        };
    }

    // ASCII Ctrl-B/F (pages), D/U (scroll count), E/Y (lines).
    pub(crate) fn scroll_screen(&mut self, key: u8, count: usize) -> Result<Pos> {
        self.follow(self.pos);
        let height = self.height.max(1);
        let end = self.end();
        // The line of the last row.
        let last = self.editor.fold_start(end);
        let n = count.max(1);
        let before = self.top;
        let mut row = self.editor.fold_start(self.pos.row);
        let mut page = 0;
        if self.has_missing() {
            if count != 0 && matches!(key, 4 | 21) {
                self.set_distance(count.min(height))?;
            }
            let there = self.scroll_rows(key, n, self.distance())?;
            return Ok(match key {
                5 | 25 => self.rolled_to(there),
                _ => {
                    self.scrolled = Some((self.top, there));
                    Pos::new(there, self.landing(there))
                }
            });
        }
        match key {
            5 | 25 => {
                let top = match key {
                    5 => self.editor.below(self.top, n).min(last),
                    _ => self.editor.above(self.top, n).max(1),
                };
                if top == self.top {
                    return Err("No more lines");
                }
                self.top = top;
                return Ok(self.rolled_to(self.within(row)));
            }
            4 | 21 => {
                if row == if key == 4 { last } else { 1 } {
                    return Err("No more lines");
                }
                if count != 0 {
                    // The next Ctrl-D and Ctrl-U go as far.
                    self.set_distance(count.min(height))?;
                }
                let distance = self.distance();
                if key == 4 {
                    let there = self.over(self.top, distance).max(self.line_below(self.top));
                    let mut last = self.under(end + 1, height).max(self.top);
                    if self.editor.closed_fold(self.top).is_some()
                        && self.between(last, end + 1) == height
                    {
                        // Measured: from a closed fold on it goes one row further.
                        last = self.line_below(last);
                    }
                    self.top = there.min(last);
                    // Measured: the cursor goes as many rows as the text, or all of them
                    // where the text ends.
                    let far = if there > last {
                        distance
                    } else {
                        self.between(before, there)
                    };
                    row = self.over(row, far);
                } else {
                    let there = self.under(self.top, distance);
                    self.top = there.min(self.line_above(self.top)).max(1);
                    let far = match self.top {
                        1 => distance,
                        top => self.between(top, before),
                    };
                    let above = self.under(row, far);
                    row = match self.between(above, row) < far {
                        true => self.line_above(above).max(1),
                        false => above,
                    };
                }
                row = row.clamp(1, last);
                if self.around() > 0 {
                    row = self.within(row);
                    self.scrolled = Some((self.top, row));
                }
            }
            _ => {
                if self.top == if key == 6 { last } else { 1 } {
                    return Err("No more lines");
                }
                if key == 6 {
                    // From the last full page it goes to the last line.
                    let ends = self.bottom() == last;
                    for _ in 0..n.min(end) {
                        page = self.page(self.over(self.top, height), true);
                        let next = self.over(self.top, page).max(self.line_below(self.top));
                        self.top = next.min(last);
                    }
                    if ends {
                        self.top = last;
                    }
                    row = self.top;
                } else {
                    // Measured: from past the last full page, the empty rows count too.
                    let after = self.lines(self.line_below(self.top), end + 1);
                    let more = 2 - after.take(2).count();
                    for _ in 0..n.min(end) {
                        page = self.page(self.line_above(self.top), false) + more;
                        let next = self.under(self.top, page).min(self.line_above(self.top));
                        self.top = next.max(1);
                    }
                    row = self.bottom();
                }
                row = self.within(row);
                self.scrolled = Some((self.top, row));
            }
        }
        // Measured: folded lines keep the message on the screen on the way up, and on the
        // way down if the distance ends inside one of them.
        let folded = |row: usize| self.tall(row) > 1;
        let stays = match key {
            4 | 6 => {
                let distance = match key {
                    4 => self.distance(),
                    _ => page,
                };
                folded(self.top)
                    && self.over(before, distance) == self.top
                    && self.rows_since(before) < distance as isize
            }
            _ => self.lines(self.top, before).any(folded),
        };
        self.said |= stays;
        Ok(Pos::new(row, self.landing(row)))
    }

    fn set_distance(&mut self, rows: usize) -> Result<()> {
        let set = format!("set scroll={rows}");
        let mut out = std::io::sink();
        self.editor
            .command(set.as_bytes(), &mut std::io::empty(), &mut out)
    }
    /// The place of the cursor in the line that Ctrl-E or Ctrl-Y leaves it in.
    fn rolled_to(&mut self, row: usize) -> Pos {
        let rows = self.rows();
        let goal = self.goal.unwrap_or_else(|| self.goal_here(&rows));
        self.goal = Some(goal);
        self.scrolled = Some((self.top, row));
        let mut there = self.pos;
        if row != self.editor.fold_start(there.row) {
            let (line, rows) = (self.line(row), self.rows_of(row));
            let past = self.anchor.is_some() || self.inserting;
            let past = past && rows.place(line, line.len()).start <= goal;
            let col = if past {
                line.len()
            } else {
                rows.at_column(line, goal)
            };
            there = Pos::new(row, col);
        }
        self.windows.rolled = Some(there);
        there
    }

    /// How many rows Ctrl-F and Ctrl-B go. Two lines of the old page stay in view, or one or
    /// none where they are so tall that they would leave too little room. Measured: what
    /// counts are the first line outside the page and the three lines after it, on the way
    /// back into the page.
    fn page(&self, outside: usize, up: bool) -> usize {
        let height = self.editor.num("window").min(self.height.max(1));
        let mut line = outside;
        let [next, first, second, third] = [(); 4].map(|()| {
            let row = line;
            line = if up {
                self.line_above(row)
            } else {
                self.line_below(row)
            };
            match (1..=self.end()).contains(&row) {
                true => self.tall(row),
                false => 0,
            }
        });
        let fit = |rows: usize| rows + 2 <= height;
        let kept = if fit(next + first + second) && fit(first + second + third) {
            2
        } else if fit(next + first) && fit(first + second) {
            1
        } else {
            0
        };
        height.saturating_sub(kept).max(1)
    }

    /// How far Ctrl-D and Ctrl-U go.
    fn distance(&self) -> usize {
        let height = self.height.max(1);
        match self.editor.num("scroll") {
            0 => (height / 2).max(1),
            set => set.min(height),
        }
    }
}
