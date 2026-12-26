//! What % and the commands with [ and ] find: the other delimiter of a pair, the other end of
//! a comment, and the other lines of a preprocessor conditional. Vim's reference manual,
//! motion.txt, % and [#, and options.txt, the flags % and M of cpoptions.
use crate::edit::{Result, Visual};
use crate::motion::{blank, first, Pos};
use bu_bytes::ByteSlice;
use bu_lines::settings::pairs;

const NONE: &str = "No matching delimiter";

/// The other delimiter of a pair.
pub fn partner(b: u8) -> &'static [u8] {
    match b {
        b'(' => b")",
        b')' => b"(",
        b'[' => b"]",
        b']' => b"[",
        b'{' => b"}",
        b'}' => b"{",
        b'<' => b">",
        _ => b"<",
    }
}

/// Whether a backslash takes away the meaning of what is at a column.
fn escaped(line: &[u8], col: usize) -> bool {
    let slashes = line[..col].iter().rev().take_while(|&&b| b == b'\\');
    slashes.count() % 2 == 1
}

/// How long a character constant that starts here is, such as '(' or '\''.
fn constant(text: &[u8]) -> Option<usize> {
    match text {
        [b'\'', b'\\', _, b'\'', ..] => Some(4),
        [b'\'', b, b'\'', ..] if *b != b'\\' => Some(3),
        _ => None,
    }
}

/// The parts of a line that a delimiter in it or a quotation mark can be in: calls a function
/// for each byte that is in no character constant, with its column.
fn plain_bytes(line: &[u8], mut each: impl FnMut(usize, u8)) {
    let mut at = 0;
    while let Some(&b) = line.get(at) {
        if let Some(width) = constant(&line[at..]).filter(|_| !escaped(line, at)) {
            at += width;
            continue;
        }
        each(at, b);
        at += 1;
    }
}

/// What a line of a preprocessor conditional is.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Condition {
    If,
    Else,
    End,
}

fn condition(line: &[u8]) -> Option<Condition> {
    let name = line[first(line)..].strip_prefix(b"#")?;
    let name = &name[name.iter().take_while(|b| blank(b)).count()..];
    // Measured: the start of the name is enough.
    if name.starts_with(b"if") {
        Some(Condition::If)
    } else if name.starts_with(b"else") || name.starts_with(b"elif") {
        Some(Condition::Else)
    } else if name.starts_with(b"endif") {
        Some(Condition::End)
    } else {
        None
    }
}

impl Visual {
    /// What pairs with the thing at the cursor: an end of a comment, a preprocessor
    /// conditional, or the first delimiter from there on. Returns whether whole lines are
    /// between them.
    pub(crate) fn matching(&self) -> Result<(Pos, bool)> {
        let p = self.pos;
        let line = self.line(p.row);
        let here = |back: usize, mark: &[u8]| {
            p.col >= back
                && line
                    .get(p.col - back..)
                    .is_some_and(|text| text.starts_with(mark))
        };
        if here(0, b"/*") || here(1, b"/*") && !here(0, b"*/") {
            let from = p.col + usize::from(here(0, b"/*")) + 1;
            let end = self.comment_end(Pos::new(p.row, from));
            return end.map(|end| (end, false)).ok_or(NONE);
        }
        if here(0, b"*/") || here(1, b"*/") {
            let star = Pos::new(p.row, p.col - usize::from(!here(0, b"*/")));
            let start = self.comment_start(star, false);
            return start.map(|start| (start, false)).ok_or(NONE);
        }
        let pairs = pairs(self.editor.value("matchpairs")).unwrap_or_default();
        let found = line[p.col..].unit_indices().find_map(|(at, unit)| {
            let mark = &line[p.col + at..][..unit.width()];
            let opens = pairs.iter().find(|pair| pair.0 == mark);
            let closes = || pairs.iter().find(|pair| pair.1 == mark);
            let pair = opens.map(|pair| (at, *pair, false));
            pair.or_else(|| closes().map(|pair| (at, (pair.1, pair.0), true)))
        });
        if let Some(kind) = condition(line) {
            if found.is_none() || p.col <= first(line) {
                let row = self.other_condition(p.row, kind).ok_or(NONE)?;
                return Ok((Pos::new(row, first(self.line(row))), true));
            }
        }
        let (at, pair, back) = found.ok_or("No delimiter")?;
        let p = Pos::new(p.row, p.col + at);
        let found = self.outermost(p, pair.1, pair.0, back, 1, true);
        found.map(|found| (found.0, false)).ok_or(NONE)
    }

    /// The nth delimiter in a direction that has no partner between it and here. Measured:
    /// for the start of a text object quotation marks have no meaning, and for its end they do.
    pub fn unmatched(&self, p: Pos, wanted: u8, back: bool, n: usize, quotes: bool) -> Option<Pos> {
        let found = self.outermost(p, &[wanted], partner(wanted), back, n, quotes);
        found.and_then(|(p, left)| (left == 0).then_some(p))
    }

    /// The last of up to n delimiters that have no partner between them and here, and how
    /// many are missing. If quotation marks count, from inside double quotes only the
    /// delimiters there do, and from elsewhere those outside of them.
    pub(crate) fn outermost(
        &self,
        p: Pos,
        wanted: &[u8],
        other: &[u8],
        back: bool,
        n: usize,
        quotes: bool,
    ) -> Option<(Pos, usize)> {
        let mut quoted = quotes && self.is_quoted(p);
        let line = self.line(p.row);
        let starts = |line: &[u8], col: usize| {
            let text = line.get(col..).unwrap_or_default();
            text.starts_with(wanted) || text.starts_with(other)
        };
        // Vim's reference manual, %: a delimiter after a backslash pairs with one like it.
        let slashed = starts(line, p.col) && escaped(line, p.col);
        let mut depth = 0;
        let mut found = None;
        let mut left = n;
        let mut row = p.row;
        loop {
            let line = self.line(row);
            let first = |mark: &[u8]| mark.first().copied().unwrap_or_default();
            let (a, b) = (first(wanted), first(other));
            if line.iter().any(|&byte| byte == a || byte == b) {
                let marks = match quotes {
                    true => self.marks_in(row, |col| starts(line, col)),
                    false => {
                        let cols = (0..line.len()).filter(|&col| starts(line, col));
                        cols.map(|col| (col, None)).collect()
                    }
                };
                let beyond = |col: usize| match (row == p.row, back) {
                    (true, true) => col < p.col,
                    (true, false) => col > p.col,
                    _ => true,
                };
                let marks: Vec<usize> = marks
                    .into_iter()
                    .filter(|&(col, inside)| {
                        beyond(col)
                            && inside.is_none_or(|inside| inside == quoted)
                            && escaped(line, col) == slashed
                    })
                    .map(|mark| mark.0)
                    .collect();
                let count = marks.len();
                for i in 0..count {
                    let col = marks[if back { count - 1 - i } else { i }];
                    if line[col..].starts_with(other) {
                        depth += 1;
                    } else if depth > 0 {
                        depth -= 1;
                    } else {
                        left -= 1;
                        found = Some((Pos::new(row, col), left));
                        if left == 0 {
                            return found;
                        }
                    }
                }
            }
            // A string ends with its line, but for a backslash there.
            if back {
                if row <= 1 {
                    return found;
                }
                row -= 1;
                quoted &= self.goes_on(row);
            } else {
                if row >= self.end() {
                    return found;
                }
                quoted &= self.goes_on(row);
                row += 1;
            }
        }
    }

    /// Whether the line after this one goes on where it ends.
    fn goes_on(&self, row: usize) -> bool {
        let line = self.line(row);
        line.last() == Some(&b'\\') && escaped(line, line.len())
    }

    /// Whether a place is inside double quotes.
    fn is_quoted(&self, p: Pos) -> bool {
        let marks = self.marks_in(p.row, |col| col == p.col);
        marks.first().and_then(|mark| mark.1).unwrap_or(false)
    }

    /// The columns of a line that a test picks, each with whether it is inside double quotes,
    /// or None if the quotation marks of the line make no pairs, so that they have no
    /// meaning.
    fn marks_in(&self, row: usize, pick: impl Fn(usize) -> bool) -> Vec<(usize, Option<bool>)> {
        // A string can go on from the lines before.
        let mut start = row;
        while start > 1 && self.goes_on(start - 1) && row - start < 100 {
            start -= 1;
        }
        let mut inside = false;
        let mut marks = Vec::new();
        for at in start..=row {
            let line = self.line(at);
            plain_bytes(line, |col, b| {
                if b == b'"' && !escaped(line, col) {
                    inside = !inside;
                } else if at == row && pick(col) {
                    marks.push((col, Some(inside)));
                }
            });
            if inside && !self.goes_on(at) {
                inside = false;
                marks.iter_mut().for_each(|mark| mark.1 = None);
            }
        }
        marks
    }

    /// The start or the end of the nth method before or after the cursor. A method is what
    /// is in braces in the outermost pair of braces, that of a class. Where there is no other
    /// method, it is the brace that starts or ends the class.
    pub(crate) fn methods(&self, back: bool, ends: bool, n: usize) -> Result<Pos> {
        let mut p = self.pos;
        for _ in 0..n {
            match self.method(p, back, ends) {
                Some(next) => p = next,
                // Measured: only backward some of them are better than none.
                None if back && p != self.pos => break,
                None => return Err(NONE),
            }
        }
        Ok(p)
    }

    fn method(&self, mut p: Pos, back: bool, ends: bool) -> Option<Pos> {
        // On a brace that ends something the cursor is in it for what is before, and out of
        // it for what comes after.
        let brace = self.line(p.row).get(p.col).copied();
        let opens = brace == Some(b'{') && !back;
        let closes = brace == Some(b'}') && !back;
        let mut around = Vec::new();
        let mut at = p;
        while let Some(open) = self.unmatched(at, b'{', true, 1, true) {
            around.push(open);
            at = open;
        }
        if closes && !around.is_empty() {
            around.remove(0);
        }
        around.reverse();
        around.extend(opens.then_some(p));
        if let Some(&own) = around.get(1) {
            // Out of the method that the cursor is in.
            if back && !ends {
                return Some(own);
            }
            p = if back {
                own
            } else {
                self.unmatched(own, b'}', false, 1, true)?
            };
            if !back && ends {
                return Some(p);
            }
        }
        let wanted = if back { b'}' } else { b'{' };
        let next = self.next_brace(p, back)?;
        let inside = !around.is_empty();
        if !inside || self.line(next.row)[next.col] != wanted || back == ends {
            return Some(next);
        }
        // The other end of the method that starts or ends there.
        self.unmatched(next, if back { b'{' } else { b'}' }, back, 1, true)
    }

    /// The first brace in a direction that is not in a string.
    fn next_brace(&self, p: Pos, back: bool) -> Option<Pos> {
        let find = |row: usize| {
            let line = self.line(row);
            if !line.iter().any(|b| matches!(b, b'{' | b'}')) {
                return None;
            }
            let marks = self.marks_in(row, |col| matches!(line[col], b'{' | b'}'));
            let mut cols = marks
                .into_iter()
                .filter(|&(_, inside)| inside != Some(true))
                .map(|mark| mark.0)
                .filter(|&col| match back {
                    true => row < p.row || col < p.col,
                    false => row > p.row || col > p.col,
                });
            let col = if back { cols.last() } else { cols.next() };
            col.map(|col| Pos::new(row, col))
        };
        match back {
            true => (1..=p.row).rev().find_map(find),
            false => (p.row..=self.end()).find_map(find),
        }
    }

    /// The first end of a comment from a place on: where its / is.
    fn comment_end(&self, p: Pos) -> Option<Pos> {
        (p.row..=self.end()).find_map(|row| {
            let from = if row == p.row { p.col } else { 0 };
            let text = self.line(row).get(from..)?;
            let at = text.windows(2).position(|pair| pair == b"*/")?;
            Some(Pos::new(row, from + at + 1))
        })
    }

    /// The start of the comment that ends before a place: the first /* after the end of the
    /// one before, because comments have no comments in them. Ends of comments between it and
    /// the place count, or are passed over.
    fn comment_start(&self, p: Pos, passes: bool) -> Option<Pos> {
        let mut found = None;
        for row in (1..=p.row).rev() {
            let line = self.line(row);
            let end = if row == p.row { p.col } else { line.len() };
            // Measured: one after // is none, unless the // is in a string.
            let mut inside = false;
            let slashes = line.windows(2).enumerate().position(|(at, pair)| {
                inside ^= pair[0] == b'"' && !escaped(line, at);
                pair == b"//" && !inside && (at == 0 || line[at - 1] != b'*')
            });
            let mut col = end;
            while col > 0 {
                col -= 1;
                let star = line[col] == b'*';
                if star && col > 0 && line[col - 1] == b'/' && (col < 2 || line[col - 2] != b'*') {
                    if slashes.is_none_or(|slashes| col < slashes) {
                        found = Some(Pos::new(row, col - 1));
                    }
                    col -= 1;
                } else if star && line.get(col + 1) == Some(&b'/') && (found.is_some() || !passes) {
                    return found;
                }
            }
        }
        found
    }

    /// The line of a preprocessor conditional that % goes to from another: the next one, or
    /// from the last one the first.
    fn other_condition(&self, row: usize, kind: Condition) -> Option<usize> {
        self.open_condition(row, kind == Condition::End, false)
    }

    /// The next line of the conditional around a line, in a direction.
    fn open_condition(&self, row: usize, back: bool, stops: bool) -> Option<usize> {
        let mut depth = 0usize;
        let mut rows = row;
        loop {
            rows = if back { rows - 1 } else { rows + 1 };
            if rows == 0 || rows > self.end() {
                return None;
            }
            let Some(kind) = condition(self.line(rows)) else {
                continue;
            };
            let (into, out) = match back {
                true => (Condition::End, Condition::If),
                false => (Condition::If, Condition::End),
            };
            if kind == into {
                depth += 1;
            } else if kind == out && depth > 0 {
                depth -= 1;
            } else if depth == 0 && (kind == out || !back || stops) {
                return Some(rows);
            }
        }
    }

    /// Go to the nth line of the conditionals around the cursor, for [# and ]#, or to the nth
    /// comment, for [*, [/, ]*, and ]/. With fewer than n, to the last one.
    pub(crate) fn enclosing(&self, key: u8, back: bool, n: usize) -> Result<Pos> {
        let mut p = self.pos;
        for _ in 0..n {
            let next = match key {
                b'#' => {
                    let row = self.open_condition(p.row, back, true);
                    row.map(|row| Pos::new(row, first(self.line(row))))
                }
                _ if back => self.comment_start(p, true),
                _ => self.comment_end(Pos::new(p.row, p.col + 1)),
            };
            let Some(next) = next else { break };
            p = next;
        }
        match p == self.pos {
            true => Err(NONE),
            false => Ok(p),
        }
    }
}
