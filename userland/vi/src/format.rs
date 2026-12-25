//! gq and gw put the lines of paragraphs within the option textwidth. Vim's reference
//! manual, change.txt (formatting) and fo-table.
use crate::edit::{Result, Text, Visual};
use crate::motion::{blank, first, Pos};
use bu_lines::Columns;

/// What comes before the text of a line: its indent, and the marks of a comment, of a
/// quotation, or of an item in a list.
#[derive(Clone, Default, PartialEq)]
struct Leader {
    /// The indent and the marks, with the blanks after them.
    bytes: usize,
    marks: Vec<u8>,
    /// The marks are only on the first line, and the next have blanks in their place.
    item: bool,
}

impl Leader {
    fn of(line: &[u8]) -> Self {
        let blanks = |from: usize| line[from..].iter().take_while(|b| blank(b)).count();
        let mut at = blanks(0);
        let mut marks = Vec::new();
        loop {
            let rest = &line[at..];
            let after = |n: usize| rest.get(n).is_none_or(blank);
            let length = match rest {
                [b'/', b'/', ..] => 2,
                [b'%' | b'>', ..] => 1,
                [b'#', ..] if after(1) => 1,
                [b'-', ..] if after(1) && rest.len() > 1 && marks.is_empty() => {
                    marks.push(b'-');
                    let bytes = at + 1 + blanks(at + 1);
                    return Self {
                        bytes,
                        marks,
                        item: true,
                    };
                }
                _ => break,
            };
            marks.extend_from_slice(&rest[..length]);
            at += length;
            at += blanks(at);
            if rest[0] != b'>' {
                // Only quotations are inside one another.
                break;
            }
        }
        Self {
            bytes: at,
            marks,
            item: false,
        }
    }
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
        let mut row = from;
        while row <= to {
            let line = self.line(row);
            let leader = Leader::of(line);
            let empty = |line: &[u8], leader: &Leader| line[leader.bytes..].is_empty();
            if empty(line, &leader) {
                out.push(line.into());
                row += 1;
                continue;
            }
            let mut last = row;
            while last < to {
                let next = self.line(last + 1);
                let after = Leader::of(next);
                let goes_on = if leader.item {
                    after.marks.is_empty()
                } else {
                    after.marks == leader.marks && !after.item
                };
                if !goes_on || empty(next, &after) {
                    break;
                }
                last += 1;
            }
            let found = self.fill(row, last, &leader, width, &mut out);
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
            self.say(format!("{changed} {what} lines"));
        }
        Ok(())
    }

    /// Fill lines with the text of a paragraph. Returns where in them the character is that
    /// the cursor was at when the operator was typed.
    fn fill(
        &self,
        from: usize,
        to: usize,
        leader: &Leader,
        width: usize,
        out: &mut Vec<Text>,
    ) -> Option<Pos> {
        let columns = Columns {
            list: false,
            ..self.columns()
        };
        let start = &self.line(from)[..leader.bytes];
        // The lines after the first have the same marks, and with autoindent its indent.
        let indents = self.editor.flag("autoindent") || !leader.marks.is_empty();
        let next = if leader.item {
            let blanks = columns.width(start);
            self.editor.gap(0, blanks)
        } else if indents {
            start.to_vec()
        } else {
            Vec::new()
        };
        // Each word with the blanks before it.
        let mut words: Vec<(&[u8], &[u8])> = Vec::new();
        let mut blanks = &b""[..];
        // The word that has the cursor, and how far in it that is.
        let mut cursor = None;
        for row in from..=to {
            let line = self.line(row);
            let mut rest = &line[Leader::of(line).bytes..];
            // Blanks between two words and at the end of a line stay, and one space goes
            // between two lines without any.
            if let Some((word, _)) = words.last().filter(|_| blanks.is_empty()) {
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
        let mut line = start.to_vec();
        let mut alone = true;
        let mut place = None;
        for (number, (word, gap)) in words.into_iter().enumerate() {
            let end = columns.width_from(gap, columns.width(&line)) + columns.width(word);
            if !alone && end > width {
                out.push(std::mem::replace(&mut line, next.clone()).into());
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
