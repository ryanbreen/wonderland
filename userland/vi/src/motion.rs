//! The motions of POSIX.1-2024 vi, and those that Vim adds (its reference manual,
//! motion.txt). Where the two differ, Vim's are followed; tests/keys.py records them.
//! Rows use ex addresses. Columns are byte offsets at scalar or malformed-byte boundaries.
use crate::edit::{Result, Visual, NOT_HERE};
use bu_bytes::{ByteSlice, Unit};
use bu_lines::{classes::class, Pattern};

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

pub fn next(line: &[u8], i: usize) -> usize {
    i + line[i..].units().next().map_or(0, Unit::width)
}
pub fn prev(line: &[u8], i: usize) -> usize {
    i - line[..i].units().next_back().map_or(0, Unit::width)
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
const BLANK: Kind = 0;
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

/// The other delimiter of a pair.
fn partner(b: u8) -> u8 {
    match b {
        b'(' => b')',
        b')' => b'(',
        b'[' => b']',
        b']' => b'[',
        b'{' => b'}',
        b'}' => b'{',
        b'<' => b'>',
        _ => b'<',
    }
}

impl Visual {
    pub fn line(&self, row: usize) -> &[u8] {
        self.editor.buffer.line(row).unwrap_or_default()
    }
    pub fn end(&self) -> usize {
        self.editor.buffer.len().max(1)
    }
    pub fn clamp(&self, p: Pos, insert: bool) -> Pos {
        let row = p.row.clamp(1, self.end());
        let line = self.line(row);
        let mut col = p.col.min(if insert {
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
                return Some(self.clamp(Pos::new(p.row - 1, usize::MAX), false));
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
    /// The last character of the text.
    fn last(&self) -> Pos {
        self.clamp(Pos::new(self.end(), usize::MAX), false)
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
    fn seek_word(&self, mut p: Pos, big: bool, back: bool, ends: bool) -> Option<Pos> {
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
        // "cw" on a word changes to its end, and leaves the blanks after it.
        if k == b'w' && op == Some(b'c') && !matches!(self.kind(p, big), EMPTY | BLANK) {
            let n = n - usize::from(self.ends_word(p, big));
            for _ in 0..n {
                p = self
                    .seek_word(p, big, false, true)
                    .unwrap_or_else(|| self.last());
            }
            return Ok((p, Inclusive));
        }
        for left in (0..n).rev() {
            let Some(q) = self.seek_word(p, big, back, ends) else {
                let edge = if back { Pos::new(1, 0) } else { self.last() };
                if op.is_some() && k == b'w' {
                    if edge.col == 0 && self.line(edge.row).is_empty() && edge.row > p.row {
                        return Ok((edge, Exclusive));
                    }
                    // The last word goes up to the end of its line.
                    return Ok((edge, Inclusive));
                }
                if self.anchor.is_some() && (k == b'w' || !back && edge == p) {
                    // A selection takes the end of the last line too.
                    p = Pos::new(edge.row, self.line(edge.row).len());
                    break;
                }
                let stuck = ends || self.line(1).is_empty();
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
        Ok((p, if ends { Inclusive } else { Exclusive }))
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

    /// The delimiter that pairs with the first one at or after the cursor on its line.
    fn matching(&self) -> Result<Pos> {
        let mut p = self.pos;
        let line = self.line(p.row);
        p.col += line[p.col..]
            .iter()
            .position(|b| b"()[]{}".contains(b))
            .ok_or("No delimiter")?;
        let start = line[p.col];
        let back = matches!(start, b')' | b']' | b'}');
        self.unmatched(p, partner(start), back, 1)
            .ok_or("No matching delimiter")
    }

    /// The nth delimiter in a direction that has no partner between it and here.
    pub fn unmatched(&self, p: Pos, wanted: u8, back: bool, n: usize) -> Option<Pos> {
        self.outermost(p, wanted, back, n)
            .and_then(|(p, left)| (left == 0).then_some(p))
    }

    /// The last of up to n delimiters that have no partner between them and here, and how
    /// many are missing.
    fn outermost(&self, mut p: Pos, wanted: u8, back: bool, n: usize) -> Option<(Pos, usize)> {
        let other = partner(wanted);
        let mut depth = 0;
        let mut found = None;
        let mut left = n;
        while left > 0 {
            let Some(q) = self.step(p, back) else { break };
            p = q;
            match self.line(p.row).get(p.col) {
                Some(&b) if b == other => depth += 1,
                Some(&b) if b == wanted && depth > 0 => depth -= 1,
                Some(&b) if b == wanted => {
                    left -= 1;
                    found = Some(p);
                }
                _ => (),
            }
        }
        found.map(|p| (p, left))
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
                    if left > 0 || edge == self.pos && op.is_none() {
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
            let mut indent = !back && blanks && p.row > 1 && empty(p.row - 1);
            loop {
                let Some(q) = self.step(p, back) else {
                    if left > 0 || p == start && (op.is_none() || start != self.pos) {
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
        Ok((p, Exclusive))
    }

    /// How many lines scrolloff keeps in view above and below the cursor.
    fn around(&self) -> usize {
        let most = self.height.saturating_sub(1) / 2;
        self.editor.num("scrolloff").min(most)
    }

    /// The nearest line that the cursor can be on where the screen is now. The first line
    /// and the last one need no others around them.
    fn within(&self, row: usize) -> usize {
        let (around, bottom) = (self.around(), self.bottom());
        let low = if self.top == 1 { 1 } else { self.top + around };
        let high = match bottom == self.end() {
            true => bottom,
            false => bottom.saturating_sub(around),
        };
        row.min(high).max(low).min(bottom)
    }

    fn bottom(&self) -> usize {
        (self.top + self.height.saturating_sub(1)).min(self.end())
    }

    /// Scroll as little as brings a line into view, or put it in the middle if it is far
    /// away. Measured: how far that is, and where the middle is.
    pub(crate) fn follow(&mut self, here: Pos) {
        let height = self.height.max(1);
        let end = self.end();
        let around = self.around();
        let above = here.row.saturating_sub(around).max(1);
        let below = (here.row + around).min(end);
        let bottom = self.top + height - 1;
        // The last line can be alone on the screen.
        let alone = self.top == end && here.row == end;
        if above < self.top && !alone {
            self.top = if self.top - above > (height / 2).saturating_sub(2).max(1) {
                here.row.saturating_sub((height - 1) / 2).max(1)
            } else {
                above
            };
        } else if below > bottom {
            let lines = below - bottom;
            self.top = if lines > height.div_ceil(2) {
                let middle = if lines <= height + 1 {
                    height
                } else {
                    height - 1
                } / 2;
                let last = (end + 1).saturating_sub(height).max(1);
                here.row.saturating_sub(middle).clamp(1, last)
            } else {
                self.top + lines
            };
        }
    }

    /// The commands after z. The count before z is a line, and the dispatcher takes the
    /// size of the window that can follow it.
    pub fn reposition(&mut self, key: u8, count: usize) -> Result<()> {
        self.follow(self.pos);
        let span = self.height.saturating_sub(1);
        let mut row = match count {
            0 => self.pos.row,
            _ => count.min(self.end()),
        };
        let top = match key {
            10 | 13 | b't' => row,
            b'.' | b'z' => row.saturating_sub(span / 2),
            b'-' | b'b' => row.saturating_sub(span),
            b'+' => {
                if count == 0 {
                    row = (self.top + span + 1).min(self.end());
                }
                row
            }
            b'^' => {
                // The line above the window, or above the one that ends with the count's line.
                row = match count {
                    0 => self.top.saturating_sub(1),
                    _ => row.saturating_sub(span),
                }
                .max(1);
                row.saturating_sub(span)
            }
            _ => return Err("Invalid z command"),
        };
        self.top = top.max(1);
        let line = self.line(row);
        let col = match key {
            // These keep the column.
            b't' | b'z' | b'b' if row == self.pos.row => self.pos.col,
            b't' | b'z' | b'b' => {
                let columns = self.columns();
                let goal = columns.column(self.line(self.pos.row), self.pos.col);
                columns.at_column(line, goal)
            }
            _ => first(line),
        };
        self.pos = Pos::new(row, col);
        self.goal = None;
        Ok(())
    }

    // ASCII Ctrl-B/F (pages), D/U (scroll count), E/Y (lines).
    fn scroll_screen(&mut self, key: u8, count: usize) -> Result<Pos> {
        self.say("");
        self.follow(self.pos);
        let height = self.height.max(1);
        let end = self.end();
        let n = count.max(1);
        let mut row = self.pos.row;
        match key {
            5 | 25 => {
                let top = match key {
                    5 => self.top.saturating_add(n).min(end),
                    _ => self.top.saturating_sub(n).max(1),
                };
                if top == self.top {
                    return Err("No more lines");
                }
                let columns = self.columns();
                let goal = self
                    .goal
                    .unwrap_or_else(|| columns.column(self.line(row), self.pos.col));
                self.goal = Some(goal);
                self.top = top;
                let there = self.within(row);
                if there == row {
                    return Ok(self.pos);
                }
                return Ok(Pos::new(there, columns.at_column(self.line(there), goal)));
            }
            4 | 21 => {
                if row == if key == 4 { end } else { 1 } {
                    return Err("No more lines");
                }
                if count != 0 {
                    // The next Ctrl-D and Ctrl-U go as far.
                    self.editor.command(
                        format!("set scroll={}", count.min(height)).as_bytes(),
                        &mut std::io::empty(),
                        &mut std::io::sink(),
                    )?;
                }
                let distance = match self.editor.num("scroll") {
                    0 => (height / 2).max(1),
                    set => set.min(height),
                };
                if key == 4 {
                    row = (row + distance).min(end);
                    let last = (end + 1).saturating_sub(height).max(self.top);
                    self.top = (self.top + distance).min(last);
                } else {
                    row = row.saturating_sub(distance).max(1);
                    self.top = self.top.saturating_sub(distance).max(1);
                }
                row = self.within(row);
            }
            _ => {
                // Two lines of the last page stay in view.
                let page = height.saturating_sub(2).max(1);
                if self.top == if key == 6 { end } else { 1 } {
                    return Err("No more lines");
                }
                if key == 6 {
                    // From the last full page it goes to the last line.
                    let last = self.top + height > end;
                    let top = self.top.saturating_add(page.saturating_mul(n));
                    self.top = if last { end } else { top.min(end) };
                    row = self.top;
                } else {
                    // Measured: from past the last full page, the empty rows count too.
                    let page = page + (self.top + 2).saturating_sub(end);
                    self.top = self.top.saturating_sub(page.saturating_mul(n)).max(1);
                    row = self.bottom();
                }
                row = self.within(row);
            }
        }
        Ok(Pos::new(row, first(self.line(row))))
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
        match keys {
            (0 | b'g', b'0') => p.col = 0,
            (0 | b'g', b'^') => p.col = first(line),
            (0, b'|') => p.col = self.columns().at_column(line, n - 1),
            (b'g', b'm') => p.col = self.columns().at_column(line, self.width() / 2),
            (0, b'%') if count > 0 => {
                if count > 100 {
                    return Err("No such percentage");
                }
                p.row = (self.end() * count).div_ceil(100);
                p.col = first(self.line(p.row));
                shape = Lines;
            }
            (0, b'%') => {
                p = self.matching()?;
                shape = Inclusive;
            }
            (b'[', b'(' | b'{') | (b']', b')' | b'}') => {
                // With fewer than n around the cursor, the outermost.
                let found = self.outermost(p, keys.1, keys.0 == b'[', n);
                p = found.ok_or("No matching delimiter")?.0;
            }
            (b'[' | b']', b'[' | b']') => (p, shape) = self.sections(keys, n, op)?,
            (0, b'{' | b'}') => (p, shape) = self.paragraphs(keys.1 == b'{', n, op)?,
            (0, b'(' | b')') => (p, shape) = self.sentences(p, keys.1 == b'(', n, op)?,
            (b'g', b'o') => {
                let mut left = n - 1;
                p = Pos::new(1, 0);
                while left > self.line(p.row).len() && p.row < self.end() {
                    left -= self.line(p.row).len() + 1;
                    p.row += 1;
                }
                p = self.clamp(Pos::new(p.row, left), false);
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
                let end = if op.is_some() || self.anchor.is_some() {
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
                    if after < line.len() || op.is_some() && p.col < line.len() {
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
                if p.row == if up { 1 } else { self.end() } {
                    return Err("No more lines");
                }
                let beyond = n > if up { p.row - 1 } else { self.end() - p.row };
                p.row = if up {
                    p.row.saturating_sub(n).max(1)
                } else {
                    p.row.saturating_add(n).min(self.end())
                };
                let columns = self.columns();
                let goal = self.goal.unwrap_or_else(|| columns.column(line, p.col));
                let line = self.line(p.row);
                p.col = columns.at_column(line, goal);
                if self.anchor.is_some() && columns.width(line) <= goal {
                    // A selection takes the end of a shorter line too.
                    p.col = line.len();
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
                let edge = match keys.1 {
                    b'-' => 1,
                    b'+' | 13 => self.end(),
                    b'_' if n > 1 => self.end(),
                    _ => 0,
                };
                if p.row == edge {
                    return Err("No more lines");
                }
                p.row = match keys.1 {
                    b'G' if count == 0 => self.end(),
                    b'g' | b'G' => n,
                    b'-' => p.row.saturating_sub(n),
                    b'_' => p.row.saturating_add(n - 1),
                    b'H' => {
                        let row = self.top.saturating_add(n - 1).min(self.bottom());
                        op.map_or_else(|| self.within(row), |_| row)
                    }
                    b'L' => {
                        let row = self.bottom().saturating_sub(n - 1).max(self.top);
                        op.map_or_else(|| self.within(row), |_| row)
                    }
                    b'M' => self.top + self.bottom().saturating_sub(self.top) / 2,
                    _ => p.row.saturating_add(n),
                }
                .clamp(1, self.end());
                if keys.1 != b'_' || op != Some(b'y') {
                    p.col = first(self.line(p.row));
                }
            }
            (0, b'w' | b'W' | b'e' | b'E' | b'b' | b'B') | (b'g', b'e' | b'E') => {
                (p, shape) = self.words(keys, n, op)?;
            }
            (0, b'n' | b'N') => {
                let back = self.backward ^ (keys.1 == b'N');
                let from = self.behind(p, back);
                (p, shape) = self.search_from(from, &[], back, n)?;
            }
            (0 | b'g', b'*' | b'#') => {
                let pattern = self.word_pattern(keys.0 == 0)?;
                self.backward = keys.1 == b'#';
                self.offset = Offset::default();
                self.offset_text.clear();
                // The search starts at the word, not inside it.
                let from = self.word_start();
                if op.is_none() {
                    self.pos = from;
                }
                p = self.search_from(from, &pattern, self.backward, n)?.0;
            }
            (0, 15 | 9) => {
                (p, shape) = (
                    self.jump(if keys.1 == 15 {
                        n as isize
                    } else {
                        -(n as isize)
                    })?,
                    Exclusive,
                )
            }
            (b'g', b';' | b',') => {
                let back = keys.1 == b';';
                p = self.go_to_change(if back { n as isize } else { -(n as isize) })?;
            }
            (b'g', b'n' | b'N') => return self.next_match(keys.1 == b'N', op.is_some()),
            _ => return Err(NOT_HERE),
        }
        Ok((p, shape))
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
            None => self.search_with(&re, self.pos, back, false, 1)?,
        };
        let (_, end, _) = self
            .match_in(&re, start.row, start.col, true)?
            .ok_or("Pattern not found")?;
        if operating {
            self.pos = start;
        } else if self.anchor.is_none() {
            self.anchor = Some((if back { end } else { start }, Inclusive));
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
    fn word_pattern(&self, whole: bool) -> Result<Vec<u8>> {
        let Pos { row, col } = self.word_start();
        let line = self.line(row);
        let kind = self.kind(Pos::new(row, col), false);
        if matches!(kind, BLANK | EMPTY) {
            return Err("No word under the cursor");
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

    /// The line typed after / or ?: a pattern, and where from its match to go. Vim's
    /// reference manual, search-offset.
    pub(crate) fn search_line(
        &mut self,
        kind: u8,
        mut line: &[u8],
        mut n: usize,
    ) -> Result<(Pos, Shape)> {
        let mut kind = kind;
        let mut from = self.behind(self.pos, kind == b'?');
        loop {
            let mut rest = line;
            let (pattern, closed) = self.editor.pattern_field(&mut rest, kind)?;
            if closed || !pattern.is_empty() {
                let text = rest;
                self.offset = Offset::parse(&mut rest)?;
                self.offset_text = text[..text.len() - rest.len()].to_vec();
            }
            self.backward = kind == b'?';
            let found = self.search_from(from, &pattern, self.backward, n)?;
            match rest {
                [b';', next @ (b'/' | b'?'), tail @ ..] => {
                    (kind, line, from, n) = (*next, tail, found.0, 1);
                }
                [] => return Ok(found),
                _ => return Err("Text after the search"),
            }
        }
    }

    /// Where a search starts. After an offset in lines, the whole line that it led to is
    /// behind the search.
    fn behind(&self, from: Pos, back: bool) -> Pos {
        let line = self.line(from.row);
        match self.offset {
            Offset::Line(lines) if lines >= 0 && !back => {
                Pos::new(from.row, prev(line, line.len()))
            }
            Offset::Line(lines) if lines <= 0 && back => Pos::new(from.row, 0),
            _ => from,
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
        if !self.offset_text.is_empty() {
            echo.push(sign);
            echo.extend_from_slice(&self.offset_text);
        }
        self.say(echo);
        let offset = self.offset;
        let ends = matches!(offset, Offset::End(_));
        // The search starts where the cursor would be without the offset, which can be
        // before the text or after it.
        let mut from = from;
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
        match back {
            true if found > from || found == from && !ends => {
                self.say("search hit TOP, continuing at BOTTOM");
            }
            false if found < from && !ends || found == from => {
                self.say("search hit BOTTOM, continuing at TOP");
            }
            _ => {}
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
        v.frame(5, 40, None);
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
        assert_eq!(v.frame(3, 40, None).0[0], b"a^I<ff>$");
    }
}
