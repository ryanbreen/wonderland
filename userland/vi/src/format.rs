//! gq and gw put the lines of paragraphs within the option textwidth. Vim's reference
//! manual, change.txt (formatting) and fo-table.
use crate::edit::{Result, Text, Visual};
use crate::motion::{blank, first, Pos};
use bu_lines::{
    comments::{numbered, After, Comments, Leader},
    Columns,
};

/// What comes before the text of a line: its indent, and the marks of a comment, of a
/// quotation, or of an item in a list.
struct Head {
    marks: Option<Leader>,
    /// The indent and the marks, with the blanks after them.
    bytes: usize,
    /// Where the text of an item of a numbered list starts.
    item: Option<usize>,
}

impl Head {
    fn of(line: &[u8], comments: Option<&Comments>, numbers: bool, code: bool) -> Self {
        let marks = comments.and_then(|comments| comments.leader(line, false));
        let blanks = line.iter().take_while(|b| blank(b)).count();
        let bytes = marks.as_ref().map_or(blanks, |leader| leader.bytes);
        let trailing = || comments.filter(|_| code)?.trailing(line, true);
        Self {
            bytes,
            item: numbered(line, bytes).filter(|_| numbers),
            marks: marks.or_else(trailing),
        }
    }
    /// Whether the marks come after other text.
    fn is_trailing(&self) -> bool {
        self.marks
            .as_ref()
            .is_some_and(|leader| leader.bytes > self.bytes)
    }
}

/// Whether one space follows a period, which the letter p of formatoptions keeps in a line.
pub(crate) fn ends_short(before: &[u8], after: &[u8]) -> bool {
    before.ends_with(b".") && after.starts_with(b" ") && !after.get(1).is_some_and(blank)
}

impl Visual {
    /// Format whole lines, and leave the cursor at the last of them, or with `stay` where
    /// it was.
    pub(crate) fn format(&mut self, from: usize, to: usize, stay: bool) -> Result<()> {
        // The word that the cursor is in, by its number, and how far in it.
        let mut place = None;
        let width = match self.editor.num("textwidth") {
            0 => self.width().saturating_sub(1).clamp(1, 79),
            width => width,
        };
        let mut out: Vec<Text> = Vec::new();
        let comments = self.editor.formats(b'q').then(|| self.editor.comments());
        let numbers = self.editor.formats(b'n');
        // A paragraph goes on after a blank at the end of a line.
        let goes = self.editor.formats(b'w');
        let code = self.indents_code() && !self.editor.formats(b'/');
        let head = |line: &[u8]| Head::of(line, comments.as_ref(), numbers, code);
        let mut row = from;
        while row <= to {
            let line = self.line(row);
            let mut heads = vec![head(line)];
            let empty = |line: &[u8], head: &Head| line[head.bytes..].is_empty();
            if empty(line, &heads[0]) {
                out.push(line.into());
                row += 1;
                continue;
            }
            let mut last = row;
            while last < to {
                let next = self.line(last + 1);
                let after = head(next);
                let before = &heads[heads.len() - 1];
                let goes_on = match &comments {
                    _ if goes && !self.line(last).last().is_some_and(blank) => false,
                    _ if before.is_trailing() || after.is_trailing() => false,
                    None => true,
                    Some(comments) => {
                        let (one, two) = (before.marks.as_ref(), after.marks.as_ref());
                        comments.go_on(self.line(last), one, two)
                    }
                };
                if !goes_on || after.item.is_some() || empty(next, &after) {
                    break;
                }
                heads.push(after);
                last += 1;
            }
            let found = self.fill(row, &heads, comments.as_ref(), width, &mut out);
            place = place.or(found.filter(|_| stay));
            row = last + 1;
        }
        let before = self.end();
        let count = to + 1 - from;
        let same = out.len() == count
            && out
                .iter()
                .enumerate()
                .all(|(i, line)| self.line(from + i) == line.as_ref());
        let last = from + out.len().saturating_sub(1);
        let back = self.origin;
        self.editor.buffer.return_to(back.row, back.col);
        if same {
            self.editor.buffer.touch(from);
        } else {
            self.editor.buffer.edit(from - 1, count, out)?;
        }
        self.pos = match stay {
            true => {
                let place = place.map(|at: Pos| Pos::new(from + at.row, at.col));
                self.clamp(place.unwrap_or(self.origin), false)
            }
            false => Pos::new(last, first(self.line(last))),
        };
        self.goal = None;
        let changed = self.end().abs_diff(before);
        if changed > self.editor.num("report") {
            let what = if self.end() > before { "more" } else { "fewer" };
            self.tell(format!("{changed} {what} lines"));
        }
        Ok(())
    }

    /// Fill lines with the text of a paragraph. Returns where in them the character is that
    /// the cursor was at when the operator was typed.
    fn fill(
        &self,
        from: usize,
        heads: &[Head],
        comments: Option<&Comments>,
        width: usize,
        out: &mut Vec<Text>,
    ) -> Option<Pos> {
        let columns = Columns {
            list: false,
            ..self.columns()
        };
        let head = &heads[0];
        let line = self.line(from);
        // Measured: the indent of a paragraph is made again, of tabs or without them.
        let indented = |start: &[u8]| {
            let count = start.iter().take_while(|b| blank(b)).count();
            let blanks = self.editor.gap(0, columns.width(&start[..count]));
            [&blanks[..], &start[count..]].concat()
        };
        let start = &line[..head.bytes];
        // The lines after the first have the same marks, and with autoindent its indent.
        let mut next = match (&head.marks, comments) {
            (Some(marks), _) if head.is_trailing() => {
                let blanks = self.editor.gap(0, columns.width(&line[..marks.at]));
                [&blanks[..], &line[marks.at..marks.bytes]].concat()
            }
            (Some(marks), Some(comments)) => {
                match comments.after(start, marks, false, self.editor.flag("autoindent")) {
                    After::Marks(marks, _) => marks,
                    _ => start.to_vec(),
                }
            }
            _ if self.editor.formats(b'2') && heads.len() > 1 => {
                self.line(from + 1)[..heads[1].bytes].to_vec()
            }
            _ if self.editor.flag("autoindent") => start.to_vec(),
            _ => Vec::new(),
        };
        next = indented(&next);
        if let Some(item) = head.item {
            let blanks = columns.width(&line[..item]);
            let blanks = blanks.saturating_sub(columns.width(&next));
            next.extend(vec![b' '; blanks]);
        }
        // Each word with the blanks before it.
        let mut words: Vec<(&[u8], &[u8])> = Vec::new();
        let mut blanks = &b""[..];
        // The word that has the cursor, and how far in it that is.
        let mut cursor = None;
        for (row, head) in (from..).zip(heads) {
            let line = self.line(row);
            let mut rest = &line[head.bytes..];
            // Blanks between two words and at the end of a line stay, and one space goes
            // between two lines without any.
            let last = words.last().filter(|_| blanks.is_empty());
            if let Some((word, _)) = last.filter(|(word, _)| self.editor.parts(word, rest)) {
                let ends = matches!(word.last(), Some(b'.' | b'!' | b'?'));
                let twice = ends && self.editor.flag("joinspaces");
                blanks = if twice { b"  " } else { b" " };
            }
            while !rest.is_empty() {
                let length = rest.iter().take_while(|b| !blank(b)).count();
                let at = line.len() - rest.len();
                if row == self.origin.row && (at..).contains(&self.origin.col) {
                    cursor = Some((words.len(), self.origin.col - at));
                }
                words.push((&rest[..length], blanks));
                rest = &rest[length..];
                let gap = rest.iter().take_while(|b| blank(b)).count();
                (blanks, rest) = rest.split_at(gap);
            }
        }
        let mut line = match self.editor.flag("preserveindent") {
            true => start.to_vec(),
            false => indented(start),
        };
        let mut alone = true;
        let mut place = None;
        let lone = self.editor.formats(b'1');
        let sentences = self.editor.formats(b'p');
        let goes = self.editor.formats(b'w');
        // Whether a word stays in the line of the one before it.
        let stays = |number: usize| {
            let Some((word, gap)) = words.get(number) else {
                return false;
            };
            let before = number
                .checked_sub(1)
                .map_or(&b""[..], |before| words[before].0);
            // A word of one letter goes with the word after it.
            let alone = lone && before.len() == 1;
            let short = || sentences && ends_short(before, &[gap, &word[..]].concat());
            number > 0 && (gap.is_empty() || alone || short())
        };
        for (number, &(word, gap)) in words.iter().enumerate() {
            let mut end = columns.width_from(gap, columns.width(&line)) + columns.width(word);
            let mut last = number;
            while stays(last + 1) && end <= width {
                last += 1;
                end = columns.width_from(words[last].1, end) + columns.width(words[last].0);
            }
            if !alone && end > width && !stays(number) {
                if goes {
                    line.extend_from_slice(gap);
                }
                out.push(std::mem::replace(&mut line, next.clone()).into());
                if head.marks.is_some() && head.item.is_none() && next.iter().all(blank) {
                    // Measured: blanks that stand for the marks of the first line are an
                    // indent for the line after them, which only autoindent keeps.
                    next.truncate(if self.editor.flag("autoindent") {
                        next.len()
                    } else {
                        0
                    });
                }
                alone = true;
            }
            if !alone {
                line.extend_from_slice(gap);
            }
            if let Some((_, within)) = cursor.filter(|(at, _)| *at == number) {
                place = Some(Pos::new(out.len(), line.len() + within));
            }
            line.extend_from_slice(word);
            alone = false;
        }
        line.extend_from_slice(blanks);
        out.push(line.into());
        place
    }
}
