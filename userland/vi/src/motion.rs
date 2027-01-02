//! The motions of POSIX.1-2024 vi, and those that Vim adds (its reference manual,
//! motion.txt). Where the two differ, Vim's are followed; tests/keys.py records them.
//! Rows use ex addresses. Columns are byte offsets at scalar or malformed-byte boundaries.
use crate::display::PLAIN;
use crate::edit::{Result, Visual, LAST, NOT_HERE};
use crate::operate::MOST_TEXT;
use crate::pairs::partner;
use bu_bytes::{ByteSlice, Unit};
use bu_lines::{classes::class, Pattern, Way};
use bu_screen::Key;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Pos {
    pub row: usize,
    pub col: usize,
}
impl Pos {
    pub fn new(row: usize, col: usize) -> Self {
        Self { row, col }
    }
}

/// What an operator takes of the text between the cursor and a motion's destination.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Shape {
    /// Up to the later end, without the character there.
    Exclusive,
    /// The character at the later end too.
    Inclusive,
    /// Whole lines.
    Lines,
    /// The columns between the two ends, on each line. Only a selection has this shape.
    Block,
}
use Shape::{Exclusive, Inclusive, Lines};

/// Where from its match a search goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Offset {
    /// Characters after the start of the match.
    Start(isize),
    /// Characters after its last one.
    End(isize),
    /// Whole lines.
    Line(isize),
}

impl Default for Offset {
    fn default() -> Self {
        Offset::Start(0)
    }
}

impl From<Way> for Offset {
    fn from(way: Way) -> Self {
        match (way.lines, way.end) {
            (true, _) => Offset::Line(way.count),
            (_, true) => Offset::End(way.count),
            _ => Offset::Start(way.count),
        }
    }
}
impl From<Offset> for Way {
    fn from(offset: Offset) -> Self {
        let (Offset::Start(count) | Offset::End(count) | Offset::Line(count)) = offset;
        Self {
            lines: matches!(offset, Offset::Line(_)),
            end: matches!(offset, Offset::End(_)),
            count,
        }
    }
}

impl Offset {
    /// Read an offset, and leave what follows it.
    fn parse(text: &mut &[u8]) -> Result<Self> {
        let kind = match text.first() {
            Some(b @ (b'e' | b's' | b'b')) => {
                *text = &text[1..];
                *b
            }
            _ => 0,
        };
        let negative = text.starts_with(b"-");
        let signed = negative || text.starts_with(b"+");
        if signed {
            *text = &text[1..];
        }
        let digits = text.iter().take_while(|b| b.is_ascii_digit()).count();
        let number = std::str::from_utf8(&text[..digits]).unwrap_or_default();
        let n = match number.parse::<isize>() {
            Ok(n) => n,
            Err(_) if digits > 0 => return Err("Count too large"),
            Err(_) => isize::from(signed),
        };
        let given = signed || digits > 0;
        *text = &text[digits..];
        let n = if negative { -n } else { n };
        Ok(match kind {
            b'e' => Offset::End(n),
            0 if given => Offset::Line(n),
            _ => Offset::Start(n),
        })
    }
}

/// A motion's keys. The first is 0 for a motion of one key.
pub type Keys = (u8, u8);

/// Whether a character combines with the one before it, and so is a part of it.
pub(crate) fn combines(unit: Unit) -> bool {
    unit.width() > 1 && PLAIN.cells(unit, 0) == 0
}

/// Where the next character starts, with those that combine as a part of their base.
pub fn next(line: &[u8], i: usize) -> usize {
    let mut end = i + line[i..].units().next().map_or(0, Unit::width);
    while line.get(end).is_some_and(|b| !b.is_ascii()) {
        match line[end..].units().next() {
            Some(unit) if combines(unit) => end += unit.width(),
            _ => break,
        }
    }
    end
}
pub fn prev(line: &[u8], i: usize) -> usize {
    let mut start = i;
    while let Some(unit) = line[..start].units().next_back() {
        start -= unit.width();
        if !combines(unit) {
            break;
        }
    }
    start
}
pub fn first(line: &[u8]) -> usize {
    line.iter()
        .position(|b| !blank(b))
        .unwrap_or_else(|| prev(line, line.len()))
}
/// Where the last character that is not blank starts.
fn last_text(line: &[u8]) -> usize {
    let end = line.iter().rposition(|b| !blank(b)).map_or(0, |at| at + 1);
    prev(line, end)
}

pub fn blank(byte: &u8) -> bool {
    matches!(byte, b' ' | b'\t')
}

/// The kinds of character that bound a word: a class of characters, or an empty line.
type Kind = u16;
pub const BLANK: Kind = 0;
const EMPTY: Kind = Kind::MAX;

// POSIX vi section/paragraph macros use pairs, with a padded space
// for a one-character macro at the end of the line.
fn macro_line(line: &[u8], names: &[u8]) -> bool {
    let [b'.', name, rest @ ..] = line else {
        return false;
    };
    let pair = [*name, rest.first().copied().unwrap_or(b' ')];
    names.chunks_exact(2).any(|s| s == pair)
}

/// Whether text ends a sentence: with a period, a question mark, or an exclamation mark,
/// and any closing marks after it.
fn terminator(mut text: &[u8]) -> bool {
    while let [prefix @ .., b')' | b']' | b'"' | b'\''] = text {
        text = prefix;
    }
    matches!(text.last(), Some(b'.' | b'!' | b'?'))
}

impl Visual {
    pub fn line(&self, row: usize) -> &[u8] {
        self.editor.buffer.line(row).unwrap_or_default()
    }
    pub fn end(&self) -> usize {
        self.editor.buffer.len().max(1)
    }
    /// The column where a command that goes to a line puts the cursor: Vim's reference
    /// manual, startofline.
    pub(crate) fn landing(&mut self, row: usize) -> usize {
        if self.editor.flag("startofline") {
            return first(self.line(row));
        }
        let rows = self.rows();
        let goal = self.goal.unwrap_or_else(|| self.goal_here(&rows));
        let (line, rows) = (self.line(row), self.rows_of(row));
        let past = self.anchor.is_some() && rows.place(line, line.len()).start <= goal;
        let col = if past {
            line.len()
        } else {
            rows.at_column(line, goal)
        };
        self.goal = Some(goal);
        col
    }
    /// Whether whichwrap lets a key go on in the line before or after.
    pub(crate) fn wraps(&self, key: u8) -> bool {
        self.editor.value("whichwrap").contains(&key)
    }
    /// Whether the cursor can be just past the end of a line: the option virtualedit.
    pub(crate) fn goes_past(&self) -> bool {
        self.edits_virtually(b"onemore")
    }
    /// Whether the option virtualedit has a word.
    fn edits_virtually(&self, word: &[u8]) -> bool {
        let words = self.editor.value("virtualedit");
        words.split(|&b| b == b',').any(|part| part == word)
    }
    /// Whether the corners of a block can be where no text is.
    pub(crate) fn frees_blocks(&self) -> bool {
        self.edits_virtually(b"block")
    }
    /// Whether the cursor can go where no text is.
    pub(crate) fn is_free(&self) -> bool {
        matches!(self.anchor, Some((_, Shape::Block))) && self.frees_blocks()
    }
    /// The place of a column of a line, and how far the column is past it, in a tab or after the
    /// end of the line.
    pub(crate) fn place_at(&self, row: usize, column: usize) -> (Pos, usize) {
        let (columns, line) = (self.columns(), self.line(row));
        let width = columns.width(line);
        if column >= width {
            return (Pos::new(row, line.len()), column - width);
        }
        let col = columns.at_column(line, column);
        let beyond = match line[col] {
            b'\t' => column - columns.width(&line[..col]),
            _ => 0,
        };
        (Pos::new(row, col), beyond)
    }
    /// How far the cursor is past its place.
    pub(crate) fn past_place(&self) -> usize {
        let here = self.outside[0].filter(|(p, _)| *p == self.pos && self.is_free());
        here.map_or(0, |(_, beyond)| beyond)
    }
    /// Go to a column, whether or not there is text, and return the place that is there.
    fn go_free(&mut self, row: usize, column: usize) -> Pos {
        // Measured: a line that goes on in the next row ends with its last row.
        let rows = self.rows();
        let whole = self.columns().width(self.line(row)).max(1);
        let last = match rows.wrap {
            true => whole.div_ceil(rows.width.max(1)) * rows.width.max(1) - 1,
            false => usize::MAX,
        };
        let place = self.place_at(row, column.min(last));
        self.arrival = Some(place);
        place.0
    }
    /// Go to the left or to the right by columns, and over a wide character at once.
    fn step_free(&mut self, back: bool, n: usize) -> Pos {
        let columns = self.columns();
        let line = self.line(self.pos.row);
        let here = columns.width(&line[..self.pos.col]) + self.past_place();
        // The columns where the cursor can be: each of a tab, and the first of another character.
        let stops = || {
            columns
                .cells_of(line)
                .map(|(i, start, cells)| match line[i] {
                    b'\t' => (start, cells),
                    _ => (start, cells.min(1)),
                })
        };
        let (mut before, mut count) = (0, 0_usize);
        for (start, cells) in stops() {
            before += here.saturating_sub(start).min(cells);
            count = count.saturating_add(cells);
        }
        let width = columns.width(line);
        let at = before + here.saturating_sub(width);
        let to = match back {
            true => at.saturating_sub(n),
            false => at.saturating_add(n).min(count.saturating_add(MOST_TEXT)),
        };
        let mut left = to;
        let found = stops().find_map(|(start, cells)| match left < cells {
            true => Some(start + left),
            false => {
                left -= cells;
                None
            }
        });
        let column = found.unwrap_or(width.saturating_add(left));
        self.go_free(self.pos.row, column)
    }
    pub fn clamp(&self, p: Pos, insert: bool) -> Pos {
        let row = p.row.clamp(1, self.end());
        let line = self.line(row);
        let mut col = p.col.min(if insert || self.goes_past() {
            line.len()
        } else {
            prev(line, line.len())
        });
        while !line.is_boundary(col) {
            col -= 1
        }
        Pos::new(row, col)
    }
    pub fn kind(&self, p: Pos, big: bool) -> Kind {
        match self.line(p.row)[p.col..].units().next() {
            None => EMPTY,
            Some(Unit::Scalar(c)) => match class(c) {
                BLANK => BLANK,
                _ if big => 1,
                kind => kind,
            },
            Some(Unit::Invalid(_)) => 1,
        }
    }
    /// The next or the previous character. An empty line counts as one.
    pub fn step(&self, p: Pos, back: bool) -> Option<Pos> {
        if back {
            if p.col > 0 {
                return Some(Pos::new(p.row, prev(self.line(p.row), p.col)));
            }
            if p.row > 1 {
                return Some(self.final_char(p.row - 1));
            }
        } else {
            let line = self.line(p.row);
            let col = next(line, p.col);
            if col < line.len() {
                return Some(Pos::new(p.row, col));
            }
            if p.row < self.end() {
                return Some(Pos::new(p.row + 1, 0));
            }
        }
        None
    }
    /// The last character of a line, also where the cursor can be after it.
    fn final_char(&self, row: usize) -> Pos {
        let line = self.line(row);
        Pos::new(row, prev(line, line.len()))
    }
    /// The last character of the text.
    fn last(&self) -> Pos {
        self.final_char(self.end())
    }
    /// Whether a word starts here. An empty line is a word.
    fn starts_word(&self, p: Pos, big: bool) -> bool {
        match self.kind(p, big) {
            EMPTY => true,
            BLANK => false,
            kind => {
                let before = Pos::new(p.row, prev(self.line(p.row), p.col));
                p.col == 0 || self.kind(before, big) != kind
            }
        }
    }
    /// Whether a word ends here.
    fn ends_word(&self, p: Pos, big: bool) -> bool {
        let kind = self.kind(p, big);
        let after = next(self.line(p.row), p.col);
        !matches!(kind, EMPTY | BLANK)
            && (after == self.line(p.row).len() || self.kind(Pos::new(p.row, after), big) != kind)
    }
    /// The next place in a direction where a word starts or ends.
    pub(crate) fn seek_word(&self, mut p: Pos, big: bool, back: bool, ends: bool) -> Option<Pos> {
        loop {
            p = self.step(p, back)?;
            let found = if ends {
                // Going back, `ge` stops at an empty line, which `e` passes over.
                self.ends_word(p, big) || back && self.kind(p, big) == EMPTY
            } else {
                self.starts_word(p, big)
            };
            if found {
                return Some(p);
            }
        }
    }

    /// The motions w, e, b, and ge, and with `big` those that only blanks bound.
    fn words(&mut self, keys: Keys, n: usize, op: Option<u8>) -> Result<(Pos, Shape)> {
        let big = keys.1.is_ascii_uppercase();
        let k = keys.1.to_ascii_lowercase();
        let back = k == b'b' || keys.0 == b'g';
        let ends = k == b'e';
        let mut p = self.pos;
        if k == b'e' && !back && self.passed && self.anchor.is_some_and(|(anchor, _)| anchor < p) {
            // Measured: the character before the cursor is where the selection ends.
            p.col = prev(self.line(p.row), p.col);
        }
        // "cw" on a word changes to its end, and leaves the blanks after it.
        if k == b'w' && op == Some(b'c') && !matches!(self.kind(p, big), EMPTY | BLANK) {
            let past = |p: Pos| match self.editor.closed_fold(p.row) {
                Some((_, last)) => Pos::new(last, prev(self.line(last), self.line(last).len())),
                None => p,
            };
            p = past(p);
            let n = n - usize::from(self.ends_word(p, big));
            for _ in 0..n {
                p = self
                    .seek_word(past(p), big, false, true)
                    .unwrap_or_else(|| self.last());
            }
            return Ok((p, Inclusive));
        }
        for left in (0..n).rev() {
            if let Some((first, last)) = self.editor.closed_fold(p.row).filter(|_| keys.0 == 0) {
                // It counts as an empty line.
                p = match back {
                    true => Pos::new(first, 0),
                    false => Pos::new(last, prev(self.line(last), self.line(last).len())),
                };
            }
            let Some(q) = self.seek_word(p, big, back, ends) else {
                let edge = if back { Pos::new(1, 0) } else { self.last() };
                if op.is_some() && k == b'w' {
                    if edge.col == 0 && self.line(edge.row).is_empty() && edge.row > p.row {
                        return Ok((edge, Exclusive));
                    }
                    // The last word goes up to the end of its line.
                    return Ok((edge, Inclusive));
                }
                if self.anchor.is_some() && (k == b'w' || !back && edge <= p) {
                    // A selection takes the end of the last line too.
                    let length = self.line(edge.row).len();
                    let end = if self.takes_end() { length } else { edge.col };
                    let stuck = k != b'w' || p == Pos::new(edge.row, end);
                    p = Pos::new(edge.row, length);
                    if stuck {
                        // Measured: the cursor goes there all the same.
                        self.pos = p;
                        return Err("No more words");
                    }
                    break;
                }
                let empty = self.line(1).is_empty() || self.editor.closed_fold(1).is_some();
                let stuck = ends || empty;
                if edge == self.pos && (back || op.is_none()) || back && stuck && edge == p {
                    self.pos = p;
                    return Err("No more words");
                }
                p = edge;
                break;
            };
            // The last word an operator takes ends where its line does.
            if left == 0 && k == b'w' && op.is_some() && q.row > p.row {
                let line = self.line(p.row);
                if line.is_empty() {
                    return Ok((Pos::new(p.row + 1, 0), Exclusive));
                }
                return Ok((Pos::new(p.row, prev(line, line.len())), Inclusive));
            }
            p = q;
        }
        // Measured: a selection goes back to the end of a word, and never past it.
        let takes = ends && !(back && op.is_none());
        Ok((p, if takes { Inclusive } else { Exclusive }))
    }

    pub fn find_char(
        &self,
        kind: u8,
        target: &[u8],
        n: usize,
        again: bool,
    ) -> Result<(Pos, Shape)> {
        let line = self.line(self.pos.row);
        let mut i = self.pos.col;
        let forward = matches!(kind, b'f' | b't');
        let step = |i: usize| {
            if forward {
                Some(next(line, i)).filter(|&i| i < line.len())
            } else {
                (i > 0).then(|| prev(line, i))
            }
        };
        let mut remaining = n.max(1);
        // Repeating t or T passes over the character that it stopped at.
        if again && n < 2 && matches!(kind, b't' | b'T') {
            if let Some(at) = step(i).filter(|&at| line[at..].starts_with(target)) {
                i = at;
            }
        }
        while remaining != 0 {
            i = step(i).ok_or("Character not found")?;
            if &line[i..next(line, i)] == target {
                remaining -= 1;
            }
        }
        let col = match kind {
            b't' => prev(line, i),
            b'T' => next(line, i),
            _ => i,
        };
        let shape = if forward { Inclusive } else { Exclusive };
        Ok((Pos::new(self.pos.row, col), shape))
    }

    /// Whether a section starts here, as the brace in the first column marks it.
    fn section(&self, row: usize, brace: u8) -> bool {
        let line = self.line(row);
        // ASCII FF and the literal brace are section starts even without macros.
        line.first().is_some_and(|&b| b == 12 || b == brace)
            || macro_line(line, self.editor.value("sections"))
    }

    fn paragraph(&self, row: usize) -> bool {
        let line = self.line(row);
        line.is_empty()
            || line.starts_with(b"\x0c")
            || macro_line(line, self.editor.value("paragraphs"))
            || macro_line(line, self.editor.value("sections"))
    }

    /// The motions ]], [[, ][, and [].
    fn sections(&self, keys: Keys, n: usize, op: Option<u8>) -> Result<(Pos, Shape)> {
        let back = keys.0 == b'[';
        let brace = if keys.0 == keys.1 { b'{' } else { b'}' };
        let mut row = self.pos.row;
        let ends = |row: usize| {
            let closed = op.is_some() && !back && brace == b'{';
            self.section(row, brace) || closed && self.line(row).starts_with(b"}")
        };
        for i in 0..n {
            if row == if back { 1 } else { self.end() } {
                if ends(row) && i + 1 == n {
                    // The first or the last line of the text can be a section's too.
                    continue;
                }
                if i > 0 || ends(row) {
                    return Err("No more sections");
                }
            }
            loop {
                if back {
                    if row <= 1 {
                        break;
                    }
                    row -= 1;
                } else {
                    if row >= self.end() {
                        if i + 1 < n {
                            return Err("No more sections");
                        }
                        // The rest of the text, and for an operator all of it.
                        let last = self.last();
                        return if op.is_some() && brace == b'{' {
                            Ok((last, Inclusive))
                        } else {
                            Ok((Pos::new(last.row, first(self.line(last.row))), Exclusive))
                        };
                    }
                    row += 1;
                }
                if self.section(row, brace) {
                    break;
                }
                // An operator with ]] also stops after a closing brace.
                if op.is_some() && !back && brace == b'{' && self.line(row).starts_with(b"}") {
                    row = (row + 1).min(self.end());
                    break;
                }
            }
        }
        Ok((Pos::new(row, first(self.line(row))), Exclusive))
    }

    /// The motions { and }.
    fn paragraphs(&self, back: bool, n: usize, op: Option<u8>) -> Result<(Pos, Shape)> {
        let mut row = self.pos.row;
        for left in (0..n).rev() {
            // Boundaries that touch the cursor's line are one with it.
            let mut inside = !self.paragraph(row);
            loop {
                if row == if back { 1 } else { self.end() } {
                    let edge = if back { Pos::new(1, 0) } else { self.last() };
                    if left > 0 || edge == self.pos && op.is_none() && !back {
                        return Err("No more paragraphs");
                    }
                    let shape = if back { Exclusive } else { Inclusive };
                    return Ok((edge, shape));
                }
                row = if back { row - 1 } else { row + 1 };
                if !self.paragraph(row) {
                    inside = true;
                } else if inside || !self.line(row).is_empty() {
                    break;
                }
            }
        }
        Ok((Pos::new(row, 0), Exclusive))
    }

    /// Whether a sentence starts at this character, which is not a blank.
    pub(crate) fn starts_sentence(&self, p: Pos) -> bool {
        let line = self.line(p.row);
        let before = &line[..p.col];
        match before.iter().rposition(|b| !blank(b)) {
            Some(last) => last + 1 < p.col && terminator(&before[..=last]),
            // The first text of a line follows the end of a line before it.
            None => {
                let mut row = p.row;
                loop {
                    if row == 1 {
                        return true;
                    }
                    row -= 1;
                    let above = self.line(row);
                    if self.paragraph(row) {
                        return true;
                    }
                    if let Some(last) = above.iter().rposition(|b| !blank(b)) {
                        return terminator(&above[..=last]);
                    }
                }
            }
        }
    }

    /// The motions ( and ).
    pub fn sentences(
        &self,
        mut p: Pos,
        back: bool,
        n: usize,
        op: Option<u8>,
    ) -> Result<(Pos, Shape)> {
        for left in (0..n).rev() {
            let start = p;
            let empty = |row: usize| self.line(row).is_empty();
            // From an empty line, the empty lines around it are passed over, and from the
            // blanks before a paragraph its first sentence.
            let mut skipping = empty(p.row);
            let line = self.line(p.row);
            let blanks = line.get(p.col).is_some_and(blank) && line[..p.col].iter().all(blank);
            let mut indent = !back && blanks && (p.row == 1 || empty(p.row - 1));
            loop {
                let Some(q) = self.step(p, back) else {
                    let moved = start != self.pos;
                    if left > 0 || p == start && (moved || !back && op.is_none()) {
                        return Err("No more sentences");
                    }
                    let shape = if back { Exclusive } else { Inclusive };
                    return Ok((p, shape));
                };
                p = q;
                if empty(p.row) {
                    if !skipping {
                        break;
                    }
                    continue;
                }
                skipping &= back;
                let line = self.line(p.row);
                if !blank(&line[p.col]) {
                    skipping = false;
                    if !std::mem::take(&mut indent) && self.starts_sentence(p) {
                        break;
                    }
                }
            }
        }
        if back && p.row == 1 && self.line(1)[..p.col].iter().all(blank) {
            // Measured: the first sentence of the text has its indent too.
            p.col = 0;
        }
        Ok((p, Exclusive))
    }

    /// Where a motion goes, and what an operator takes on the way.
    pub fn motion(&mut self, keys: Keys, count: usize, op: Option<u8>) -> Result<(Pos, Shape)> {
        if matches!(keys, (0, b'H' | b'M' | b'L')) {
            self.follow(self.pos);
        }
        let mut p = self.pos;
        let n = count.max(1);
        let line = self.line(p.row);
        let mut shape = Exclusive;
        // Those that whichwrap lets go on in the next line, as Backspace and Space do.
        let typed = match self.keys.last() {
            Some(Key::Modified(base, _)) => Some(&**base),
            key => key,
        };
        let arrow = matches!(typed, Some(Key::Left | Key::Right));
        let keys = match keys {
            (0, b'h') if self.wraps(if arrow { b'<' } else { b'h' }) => (0, 8),
            (0, b'l') if self.wraps(if arrow { b'>' } else { b'l' }) => (0, b' '),
            (0, 8) if !self.wraps(b'b') => (0, b'h'),
            (0, b' ') if !self.wraps(b's') => (0, b'l'),
            keys => keys,
        };
        if op.is_none() && self.is_free() {
            match keys {
                (0, b'h' | 8) if p.col > 0 || self.past_place() > 0 => {
                    return Ok((self.step_free(true, n), shape));
                }
                (0, b'l' | b' ') => return Ok((self.step_free(false, n), shape)),
                (0, b'|') => {
                    self.goal = Some(n - 1);
                    return Ok((self.go_free(p.row, n - 1), shape));
                }
                _ => {}
            }
        }
        match keys {
            (0, b'0') => p.col = 0,
            (b'g', b'0' | b'^' | b'm') => p = self.move_in_rows(keys.1, 1, false)?,
            (b'g', b'$') if n == 1 => {
                p = self.move_in_rows(b'$', 1, false)?;
                shape = Inclusive;
            }
            (b'g', b'j' | b'k') if self.editor.flag("wrap") && !self.is_free() => {
                p = self.move_in_rows(keys.1, n, op.is_some())?;
            }
            (0, b'^') => p.col = first(line),
            (0, b'|') => {
                let rows = self.rows_of(p.row);
                p.col = match self.anchor {
                    // Measured: a selection can have the end of the line.
                    Some(_) if rows.place(line, line.len()).start < n => line.len(),
                    _ => rows.at_column(line, n - 1),
                };
                if op.is_none() {
                    self.goal = Some(n - 1);
                }
            }
            (b'g', b'M') => {
                // The middle of the line, or a percentage of it.
                let part = if count == 0 { 50 } else { count.min(100) };
                let rows = self.rows_of(p.row);
                let width = rows.place(line, line.len()).start;
                p.col = rows.at_column(line, width.saturating_mul(part) / 100);
            }
            (0, b'%') if count > 0 => {
                if count > 100 {
                    return Err("No such percentage");
                }
                p.row = (self.end() * count).div_ceil(100);
                p.col = self.landing(p.row);
                shape = Lines;
            }
            (0, b'%') => {
                let lines;
                (p, lines) = self.matching()?;
                shape = if lines { Lines } else { Inclusive };
            }
            (b'[', b'(' | b'{') | (b']', b')' | b'}') => {
                // With fewer than n around the cursor, the outermost.
                let found = self.outermost(p, &[keys.1], partner(keys.1), keys.0 == b'[', n, true);
                p = found.ok_or("No matching delimiter")?.0;
            }
            (b'[' | b']', b'#' | b'*' | b'/') => {
                p = self.enclosing(keys.1, keys.0 == b'[', n)?;
                shape = if keys.1 == b'#' { Lines } else { Exclusive };
            }
            (b'[' | b']', b'[' | b']') => (p, shape) = self.sections(keys, n, op)?,
            (b'[' | b']', b'm' | b'M') => p = self.methods(keys.0 == b'[', keys.1 == b'M', n)?,
            (b'[' | b']', b'\'' | b'`') => {
                let lines = keys.1 == b'\'';
                p = self.next_mark(keys.0 == b'[', lines, n);
                shape = if lines { Lines } else { Exclusive };
            }
            (0, b'{' | b'}') => (p, shape) = self.paragraphs(keys.1 == b'{', n, op)?,
            (0, b'(' | b')') => (p, shape) = self.sentences(p, keys.1 == b'(', n, op)?,
            (b'g', b'o') => {
                let (text, byte) = (&self.editor.buffer, n - 1);
                let last = self.end();
                let past = || (last, byte - text.bytes_before(last));
                let (row, col) = text.line_at_byte(byte).unwrap_or_else(past);
                p = self.clamp(Pos::new(row, col), false);
            }
            // ASCII BS, LF, CR, SO, and DLE are the POSIX vi aliases for
            // h, j, +, j, and k respectively.
            (0, b'h') => {
                // An operator takes nothing at the start of a line, and "ch" inserts there.
                if p.col == 0 && op.is_none() {
                    return Err("Start of line");
                }
                for _ in 0..n.min(p.col) {
                    p.col = prev(line, p.col);
                }
            }
            (0, b'l') => {
                // An operator, or a selection, can take the last character.
                let end = if op.is_some() || self.takes_end() || self.goes_past() {
                    line.len()
                } else {
                    prev(line, line.len())
                };
                if p.col >= end && op.is_none() {
                    return Err("End of line");
                }
                for _ in 0..n.min(line.len()) {
                    p.col = next(line, p.col).min(end);
                }
            }
            // Backspace and Space go on to the line before and after.
            (0, 8) => {
                // Only a deletion or a change takes the end of the line above.
                let ends = matches!(op, Some(b'd' | b'c'));
                self.exact = ends;
                for i in 0..n {
                    if p.col > 0 {
                        p.col = prev(self.line(p.row), p.col);
                    } else if p.row > 1 {
                        p.row -= 1;
                        let above = self.line(p.row);
                        p.col = if ends {
                            above.len()
                        } else {
                            prev(above, above.len())
                        };
                    } else if i == 0 && op.is_none() {
                        return Err("Start of buffer");
                    } else {
                        break;
                    }
                }
            }
            (0, b' ') => {
                for i in 0..n {
                    let line = self.line(p.row);
                    let after = next(line, p.col);
                    let ends = op.is_some() || self.takes_end();
                    if after < line.len() || ends && p.col < line.len() {
                        p.col = after;
                    } else if p.row < self.end() {
                        p = Pos::new(p.row + 1, 0);
                    } else if op.is_some() {
                        p.col = line.len();
                        break;
                    } else if i == 0 {
                        return Err("End of buffer");
                    } else {
                        break;
                    }
                }
            }
            (0 | b'g', b'$') => {
                if n > 1 && p.row == self.end() && keys.0 == 0 {
                    return Err("No more lines");
                }
                let beyond = n - 1 > self.end() - p.row;
                p.row = p.row.saturating_add(n - 1).min(self.end());
                let line = self.line(p.row);
                p.col = prev(line, line.len());
                if self.anchor.is_some() {
                    // A selection takes the end of the line too.
                    p.col = line.len();
                }
                self.goal = Some(usize::MAX);
                shape = Inclusive;
                if beyond && keys.0 != 0 && op.is_some() {
                    // The cursor goes there, and the operator does nothing.
                    self.pos = p;
                    return Err("No more lines");
                }
            }
            (b'g', b'_') => {
                if n > 1 && p.row == self.end() {
                    return Err("No more lines");
                }
                p.row = p.row.saturating_add(n - 1).min(self.end());
                p.col = last_text(self.line(p.row));
                shape = Inclusive;
            }
            (0, 2 | 4 | 5 | 6 | 21 | 25) if op.is_none() => {
                p = self.scroll_screen(keys.1, count)?
            }
            (0 | b'g', b'j' | b'k') | (0, 10 | 14 | 16) => {
                let up = matches!(keys.1, b'k' | 16);
                let beyond;
                (p.row, beyond) = self.lines_away(up, n)?;
                let rows = self.rows();
                let goal = self.goal.unwrap_or_else(|| self.goal_here(&rows));
                let (line, rows) = (self.line(p.row), self.rows_of(p.row));
                p.col = rows.at_column(line, goal);
                // Measured: after $ it stays on the last character.
                let past = self.goes_past() && goal != usize::MAX;
                let past = self.anchor.is_some() || past;
                if past && rows.place(line, line.len()).start <= goal {
                    // A selection takes the end of a shorter line too.
                    p.col = line.len();
                }
                if op.is_none() && self.is_free() && goal != usize::MAX {
                    p = self.go_free(p.row, goal);
                }
                self.goal = Some(goal);
                if keys.0 == 0 {
                    shape = Lines;
                } else if beyond && op.is_some() {
                    self.pos = p;
                    return Err("No more lines");
                }
            }
            (0, b'+' | b'-' | b'G' | 13 | b'_' | b'H' | b'M' | b'L') | (b'g', b'g') => {
                shape = Lines;
                p.row = match keys.1 {
                    b'G' if count == 0 => self.end(),
                    b'g' | b'G' => n,
                    b'_' if n == 1 => p.row,
                    b'_' => self.lines_away(false, n - 1)?.0,
                    b'H' => {
                        let row = self.editor.below(self.top, n - 1).min(self.bottom());
                        op.map_or_else(|| self.within(row), |_| row)
                    }
                    b'L' => {
                        let row = self.editor.above(self.bottom(), n - 1).max(self.top);
                        let row = op.map_or_else(|| self.within(row), |_| row);
                        self.editor.fold_end(row)
                    }
                    b'M' => self.middle(),
                    key => self.lines_away(key == b'-', n)?.0,
                }
                .clamp(1, self.end());
                if matches!(keys.1, b'g' | b'G' | b'H' | b'M' | b'L') {
                    p.col = self.landing(p.row);
                } else if keys.1 != b'_' || op != Some(b'y') {
                    p.col = first(self.line(p.row));
                }
            }
            (LAST, b'G') => {
                p.row = if count == 0 {
                    self.end()
                } else {
                    n.min(self.end())
                };
                let line = self.line(p.row);
                p.col = match self.anchor {
                    Some(_) => line.len(),
                    None => prev(line, line.len()),
                };
                shape = Inclusive;
            }
            (0, b'w' | b'W' | b'e' | b'E' | b'b' | b'B') | (b'g', b'e' | b'E') => {
                (p, shape) = self.words(keys, n, op)?;
            }
            (0, b'n' | b'N') => {
                let back = self.backward ^ (keys.1 == b'N');
                (p, shape) = self.search_from(p, &[], back, n)?;
            }
            (0 | b'g', b'*' | b'#') => {
                let pattern = self.word_pattern(keys.0 == 0)?;
                self.backward = keys.1 == b'#';
                self.offset = Offset::default();
                // The search starts at the word, not inside it.
                let from = self.word_start();
                if op.is_none() {
                    self.pos = from;
                }
                p = self.search_from(from, &pattern, self.backward, n)?.0;
                self.keep_patterns();
            }
            (b'g', b';' | b',') => {
                let back = keys.1 == b';';
                p = self.go_to_change(if back { n as isize } else { -(n as isize) })?;
            }
            (b'[' | b']', b's' | b'S' | b'r') => p = self.mistake(keys, n)?,
            (b'[' | b']', b'c') => {
                for _ in 0..n {
                    let next = self.editor.next_change(p.row, keys.0 == b']');
                    // As many as there are, if the count is too large.
                    p.row = next
                        .or((p.row != self.pos.row).then_some(p.row))
                        .ok_or("No more lines")?;
                }
                p.col = 0;
                shape = Shape::Lines;
            }
            (b'z', b'j' | b'k') | (b'[' | b']', b'z') => {
                // As many as there are, if the count is too large.
                let next = |row| match keys.1 {
                    b'z' => self.editor.fold_edge(row, keys.0 == b']'),
                    key => self.editor.next_fold(row, key == b'j'),
                };
                p.row = next(p.row).ok_or("No more lines")?;
                for _ in 1..n {
                    p.row = next(p.row).unwrap_or(p.row);
                }
                // Measured: the first column, and what goes on from there has the old one.
                p.col = 0;
                self.goal = Some(self.goal.unwrap_or_else(|| self.goal_here(&self.rows())));
            }
            (b'g', b'd' | b'D') => {
                (p, shape) = self.declaration(keys.1 == b'd')?;
                self.editor.sought = None;
            }
            (b'g', b'n' | b'N') => return self.next_match(keys.1 == b'N', op.is_some()),
            _ => return Err(NOT_HERE),
        }
        Ok((p, shape))
    }

    /// The line so many rows of the screen down or up, or the last one there, and whether the
    /// count was too large. A closed fold is one row.
    fn lines_away(&self, up: bool, n: usize) -> Result<(usize, bool)> {
        let (editor, row) = (&self.editor, self.pos.row);
        if up {
            if editor.fold_start(row) == 1 {
                return Err("No more lines");
            }
            let above = editor.above(row, n);
            return Ok((above.max(1), above == 0));
        }
        let end = self.end();
        if editor.fold_end(row) >= end {
            return Err("No more lines");
        }
        let below = editor.below(row, n);
        Ok((editor.fold_start(below.min(end)), below > end))
    }

    /// The nth place with a lowercase mark before or after the cursor, or the last one there
    /// is. By lines, those of the cursor's own line do not count.
    fn next_mark(&self, back: bool, lines: bool, n: usize) -> Pos {
        let marks = (b'a'..=b'z').filter_map(|name| self.editor.buffer.marked(name).ok());
        let mut places: Vec<Pos> = marks
            .map(|(row, col)| match lines {
                true => Pos::new(row, 0),
                false => self.clamp(Pos::new(row, col), false),
            })
            .filter(|p| match (back, lines) {
                (true, true) => p.row < self.pos.row,
                (true, false) => *p < self.pos,
                (false, true) => p.row > self.pos.row,
                (false, false) => *p > self.pos,
            })
            .collect();
        places.sort_unstable();
        places.dedup();
        if back {
            places.reverse();
        }
        let p = places.get(n - 1).or(places.last()).unwrap_or(&self.pos);
        let col = if lines {
            first(self.line(p.row))
        } else {
            p.col
        };
        Pos::new(p.row, col)
    }

    /// The match at the cursor, or the one after it, and with N the one before. It becomes the selection,
    /// or the text that an operator takes.
    fn next_match(&mut self, back: bool, operating: bool) -> Result<(Pos, Shape)> {
        self.locate();
        let re = self.editor.pattern(b"", None)?;
        let mut found = None;
        // One that has started counts in both directions.
        let mut offset = 0;
        while let Some((at, to, after)) = self.match_in(&re, self.pos.row, offset, true)? {
            if to >= self.pos {
                found = Some(at).filter(|&at| at <= self.pos);
                break;
            }
            offset = after;
        }
        let start = match found {
            Some(at) => at,
            // Measured: no message says that there is none.
            None => (self.search_with(&re, self.pos, back, false, 1)).or(Err("No character"))?,
        };
        let (_, end, _) = self
            .match_in(&re, start.row, start.col, true)?
            .ok_or("Pattern not found")?;
        if operating || !back && self.anchor.is_none() {
            self.pos = start;
        }
        if operating {
        } else if self.anchor.is_none() {
            let mut anchor = if back { end } else { start };
            if back && self.leaves_end() {
                anchor.col = next(self.line(anchor.row), anchor.col);
            }
            self.anchor = Some((anchor, Inclusive));
        }
        Ok((if back && !operating { start } else { end }, Inclusive))
    }

    /// Where the word at or after the cursor on its line starts: one that * looks for.
    fn word_start(&self) -> Pos {
        let row = self.pos.row;
        let line = self.line(row);
        let kind = |col| self.kind(Pos::new(row, col), false);
        let after = |wanted: &dyn Fn(Kind) -> bool| {
            line[self.pos.col..]
                .unit_indices()
                .map(|(i, _)| self.pos.col + i)
                .find(|&col| wanted(kind(col)))
        };
        let mut col = after(&|k| k > 1)
            .or_else(|| after(&|k| k > 0))
            .unwrap_or(self.pos.col);
        while col > 0 && kind(prev(line, col)) == kind(col) {
            col = prev(line, col);
        }
        Pos::new(row, col)
    }

    /// The pattern for the word under the cursor, and with `whole` for that word alone.
    /// Whether one of the steps of a search passes the end of the text.
    fn goes_around(&self, re: &Pattern, from: Pos, back: bool, n: usize) -> bool {
        let mut at = from;
        (1..n).any(|_| {
            let Ok(found) = self.search_with(re, at, back, false, 1) else {
                return false;
            };
            let before = std::mem::replace(&mut at, found);
            if back {
                found >= before
            } else {
                found <= before
            }
        })
    }

    fn word_pattern(&self, whole: bool) -> Result<Vec<u8>> {
        let Pos { row, col } = self.word_start();
        let line = self.line(row);
        let kind = self.kind(Pos::new(row, col), false);
        if matches!(kind, BLANK | EMPTY) {
            return Err("No string under the cursor");
        }
        let mut end = col;
        while end < line.len() && self.kind(Pos::new(row, end), false) == kind {
            end = next(line, end);
        }
        let mut pattern = Vec::new();
        for &b in &line[col..end] {
            let special: &[u8] = if self.editor.flag("magic") {
                br"\.*$^~[]"
            } else {
                br"\$^"
            };
            if special.contains(&b) {
                pattern.push(b'\\');
            }
            pattern.push(b);
        }
        if whole && kind > 1 {
            // \< and \> are not between two scripts, as * is.
            let bounded = |at: usize| self.kind(Pos::new(row, at), false) <= 1;
            if col == 0 || bounded(prev(line, col)) {
                pattern.splice(..0, *br"\<");
            }
            if end == line.len() || bounded(end) {
                pattern.extend(br"\>");
            }
        }
        Ok(pattern)
    }

    /// Put the pattern of a command in the search history. Measured: a command line leaves
    /// only its last one there.
    pub(crate) fn keep_patterns(&mut self) {
        if let Some(pattern) = self.editor.sought.take() {
            self.prompt.remember(b'/', &pattern);
        }
    }

    /// The line typed after / or ?: a pattern, and where from its match to go. Vim's
    /// reference manual, search-offset.
    pub(crate) fn search_line(
        &mut self,
        kind: u8,
        mut line: &[u8],
        mut n: usize,
        mut from: Pos,
    ) -> Result<(Pos, Shape)> {
        let mut kind = kind;
        loop {
            let mut rest = line;
            let (pattern, closed) = self.editor.pattern_field(&mut rest, kind)?;
            if closed || !pattern.is_empty() {
                self.offset = Offset::parse(&mut rest)?;
            }
            self.backward = kind == b'?';
            let found = self.search_from(from, &pattern, self.backward, n)?;
            match rest {
                [b';', next @ (b'/' | b'?'), tail @ ..] => {
                    (kind, line, from, n) = (*next, tail, found.0, 1);
                }
                [b';', ..] => return Err("Only a search goes after ;"),
                // Measured: Vim takes no notice of other text.
                _ => {
                    self.editor.sought = None;
                    return Ok(found);
                }
            }
        }
    }

    /// Search with the last offset. A search goes on from its match, not from where the
    /// offset led.
    fn search_from(
        &mut self,
        from: Pos,
        pattern: &[u8],
        back: bool,
        n: usize,
    ) -> Result<(Pos, Shape)> {
        self.unlit = false;
        self.locate();
        let re = self.editor.pattern(pattern, None)?;
        let sign = if back { b'?' } else { b'/' };
        let mut echo = [&[sign], self.editor.last_pattern()].concat();
        // Measured: b shows as s, and + and - without a number as +1 and +-1.
        let shown = match self.offset {
            Offset::Start(0) => String::new(),
            Offset::Start(n) => format!("s{n:+}"),
            Offset::End(0) => "e".to_owned(),
            Offset::End(n) => format!("e{n:+}"),
            Offset::Line(n) => format!("+{n}"),
        };
        if !shown.is_empty() {
            echo.push(sign);
            echo.extend(shown.bytes());
        }
        if !self.silent {
            self.say(echo);
        }
        self.typed = true;
        let offset = self.offset;
        let ends = matches!(offset, Offset::End(_));
        // The search starts where the cursor would be without the offset, which can be
        // before the text or after it.
        let mut from = from;
        if let Some((first, last)) = self.editor.closed_fold(from.row) {
            from = match back {
                true => Pos::new(first, 0),
                false => Pos::new(last, self.line(last).len()),
            };
        }
        if let Offset::Start(n) | Offset::End(n) = offset {
            for _ in 0..n.unsigned_abs() {
                match self.step(from, n > 0) {
                    Some(p) => from = p,
                    None if n > 0 => from = Pos::new(0, 0),
                    None => from = Pos::new(from.row, usize::MAX),
                }
                if from.row == 0 || from.col == usize::MAX {
                    break;
                }
            }
        }
        let found = self.search_with(&re, from, back, ends, n)?;
        let short = |letter| self.editor.value("shortmess").contains(&letter);
        let silent = short(b's');
        let counts = !short(b'S') && !self.silent && self.message.starts_with(&[sign]);
        // What has to be beyond the cursor.
        let there = match ends {
            true => self.match_in(&re, found.row, found.col, true)?,
            false => None,
        };
        let there = there.map_or(found, |(_, end, _)| end);
        match back {
            _ if silent || counts || self.search_start.is_some() => {}
            // Measured: more than one step says so for any of them.
            true if there >= from || self.goes_around(&re, from, true, n) => {
                self.say("search hit TOP, continuing at BOTTOM");
            }
            false if there <= from || self.goes_around(&re, from, false, n) => {
                self.say("search hit BOTTOM, continuing at TOP");
            }
            _ => {}
        }
        if counts {
            // A W tells that the search went around the end of the text to another match.
            let around = (there < from) != back && there != from && !silent;
            let around = if around { "W " } else { "" };
            self.counted = around.to_owned() + &self.count_matches(&re, found);
        }
        Ok(match offset {
            Offset::Start(n) => (self.shifted(found, n), Exclusive),
            Offset::End(n) => {
                let hit = re.find_from(&self.editor.buffer, found.row, found.col);
                let mut end = hit.ok().flatten().map_or(found, |hit| {
                    let to = hit.to();
                    Pos::new(to.row, to.col)
                });
                if end.col == 0 && end.row > found.row {
                    // The end of a line is the last character of the match.
                    end = Pos::new(end.row - 1, self.line(end.row - 1).len());
                }
                let line = self.line(end.row);
                let end = Pos::new(end.row, prev(line, end.col)).max(found);
                (self.shifted(end, n), Inclusive)
            }
            Offset::Line(n) => {
                let row = found.row.saturating_add_signed(n).clamp(1, self.end());
                (Pos::new(row, 0), Lines)
            }
        })
    }

    /// The place some characters on in its line, or back.
    fn shifted(&self, mut p: Pos, n: isize) -> Pos {
        let line = self.line(p.row);
        for _ in 0..n.unsigned_abs() {
            p.col = if n < 0 {
                prev(line, p.col)
            } else {
                next(line, p.col)
            };
        }
        p
    }

    /// Tell the editor where the cursor is and what is selected, which a pattern can name.
    pub(crate) fn locate(&mut self) {
        self.editor.buffer.focus(self.pos.row);
        self.editor.cursor = self.pos.col;
        self.editor.area = self.selected_area();
    }

    /// The next match in a line: where it is, which is its start, or with `ends` its last
    /// character, and where to look for the one after it.
    fn match_in(
        &self,
        re: &Pattern,
        row: usize,
        from: usize,
        ends: bool,
    ) -> Result<Option<(Pos, Pos, usize)>> {
        let Some(hit) = re.find_from(&self.editor.buffer, row, from)? else {
            return Ok(None);
        };
        let place = |row: usize, col: usize| {
            // The end of the text, and the end of a line, are where the last character is.
            let row = row.min(self.end());
            let line = self.line(row);
            let col = col.min(line.len());
            let past = col > 0 && col == line.len();
            Pos::new(row, if past { prev(line, col) } else { col })
        };
        let (start, end) = (hit.from(), hit.to());
        let at = place(start.row, start.col);
        let line = self.line(row);
        let after = if end.row > row {
            line.len() + 1
        } else if end.col > start.col {
            end.col
        } else if end.col < line.len() {
            next(line, end.col)
        } else {
            line.len() + 1
        };
        let to = if !ends {
            at
        } else if end.col == 0 && end.row > start.row {
            let row = end.row - 1;
            place(row, self.line(row).len())
        } else {
            let line = self.line(end.row);
            Pos::new(end.row, prev(line, end.col.min(line.len()))).max(at)
        };
        Ok(Some((at, to, after)))
    }

    /// Which match a search went to, and of how many: Vim's reference manual, shortmess.
    fn count_matches(&self, re: &Pattern, here: Pos) -> String {
        const MOST: usize = 99;
        let start = std::time::Instant::now();
        let (mut all, mut own) = (0, 0);
        for row in 1..=self.end() {
            let mut offset = 0;
            while let Ok(Some((at, _, after))) = self.match_in(re, row, offset, false) {
                all += 1;
                own += usize::from(at <= here);
                offset = after;
                if all > MOST || offset > self.line(row).len() {
                    break;
                }
            }
            if all > MOST {
                break;
            }
            // Nobody waits for the count of a long text.
            if row % 64 == 0 && start.elapsed().as_millis() > 20 {
                return "[?/??]".to_owned();
            }
        }
        match (own, all) {
            (MOST.., _) if own > MOST => format!("[>{MOST}/>{MOST}]"),
            (_, MOST..) if all > MOST => format!("[{own}/>{MOST}]"),
            _ => format!("[{own}/{all}]"),
        }
    }

    /// Where the nth match of a pattern in a direction starts. With `ends` its last
    /// character is what has to be beyond the cursor. As in Vim, the matches of a line are
    /// found one after the other, and none starts inside another.
    pub(crate) fn search_with(
        &self,
        re: &Pattern,
        from: Pos,
        back: bool,
        ends: bool,
        count: usize,
    ) -> Result<Pos> {
        let wrap = self.editor.flag("wrapscan");
        let mut p = from;
        let mut start = p;
        for _ in 0..count {
            let mut found = None;
            let mut row = p.row.max(1);
            // After wrapping, the starting line counts once more, up to the cursor.
            let visits = if wrap {
                self.end() + 1
            } else if back {
                p.row
            } else {
                self.end() - row + 1
            };
            for visit in 0..visits {
                let width = self.line(row).len();
                let mut offset = 0;
                while offset <= width {
                    let Some((at, to, after)) = self.match_in(re, row, offset, ends)? else {
                        break;
                    };
                    let beyond = if back { to < p } else { to > p };
                    if visit > 0 || beyond {
                        found = Some((at, to));
                        if !back {
                            break;
                        }
                    } else if back {
                        break;
                    }
                    offset = after;
                }
                if found.is_some() {
                    break;
                }
                row = if back {
                    if row == 1 {
                        self.end()
                    } else {
                        row - 1
                    }
                } else {
                    row % self.end() + 1
                };
            }
            (start, p) = found.ok_or(match (wrap, back) {
                (true, _) => "Pattern not found",
                (_, true) => "Hit the top",
                _ => "Hit the bottom",
            })?;
        }
        Ok(start)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bu_lines::{Editor, Options};

    fn visual(lines: &[&[u8]]) -> Visual {
        let mut v = Visual::new(Editor::new(Options {
            ex: true,
            ..Default::default()
        }));
        v.editor
            .buffer
            .edit(0, 0, lines.iter().map(|&s| s.into()).collect())
            .unwrap();
        v
    }

    fn go(v: &mut Visual, key: u8, count: usize) -> Pos {
        v.motion((0, key), count, None).unwrap().0
    }

    #[test]
    fn a_pair_is_found_past_malformed_bytes() {
        let mut v = visual(&[b" \xff(a(", b")b) "]);
        assert_eq!(
            v.motion((0, b'%'), 0, Some(b'd')),
            Ok((Pos::new(2, 2), Inclusive))
        );
        v.pos = Pos::new(2, 2);
        assert_eq!(go(&mut v, b'%', 0), Pos::new(1, 2));
    }

    #[test]
    fn scrolling_keeps_the_cursor_on_the_screen() {
        let mut v = visual(&[b"a", b" b", b"c", b"d", b"e", b"f"]);
        v.frame(5, 40);
        v.pos = go(&mut v, 5, 1);
        assert_eq!((v.top, v.pos), (2, Pos::new(2, 0)));
        assert_eq!(go(&mut v, b'M', 0), Pos::new(3, 0));
        assert_eq!(go(&mut v, b'L', 2), Pos::new(4, 0));
    }

    #[test]
    fn a_column_counts_the_cells_of_a_tab() {
        let mut v = visual(&[b"a\t\xff"]);
        v.editor
            .command(b"set tabstop=4", &mut &b""[..], &mut Vec::new())
            .unwrap();
        assert_eq!(go(&mut v, b'|', 5), Pos::new(1, 2));
        v.editor
            .command(b"set list", &mut &b""[..], &mut Vec::new())
            .unwrap();
        // Vim shows <ff> for the byte.
        assert_eq!(crate::display::bare(&v.frame(3, 40).0[0]), b"a^I<ff>$");
    }
}
