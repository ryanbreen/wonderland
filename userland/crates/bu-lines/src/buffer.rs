//! POSIX ed numbers lines from 1 and uses address 0 for insertion at the start.
//! Marks and global selections follow line identities as offsets change.
use super::{format::Format, Result, ADDRESS};
use std::{
    collections::BTreeMap,
    rc::Rc,
    time::{Duration, Instant},
};

pub(crate) type Text = Rc<[u8]>;
pub(crate) const OLDEST: &str = "Nothing to undo";
pub(crate) const NEWEST: &str = "Nothing to redo";

/// How a register's text goes back into the buffer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RegisterShape {
    /// Within a line.
    Chars,
    #[default]
    Lines,
    /// As columns, one piece on each line, with this display width.
    Block(usize),
}

#[derive(Clone)]
pub(crate) struct Line {
    pub id: u64,
    pub text: Text,
}

#[derive(Default)]
struct Change {
    dot: usize,
    /// Where a screen editor's cursor was before the change.
    place: Option<(usize, usize)>,
    edits: Vec<Edit>,
    version: u64,
    partial: bool,
    /// When it was finished.
    time: Option<Instant>,
    /// Its place among all changes, also those that were undone and lost.
    number: usize,
    /// It read the file again, so that all of the text is another.
    whole: bool,
    /// The ends of the last selection before the change, if it took a line of theirs.
    selection: Option<[Option<(u64, usize)>; 2]>,
}
/// What undoing some changes did, or redoing them.
pub(crate) struct Travel {
    pub place: (usize, Option<usize>),
    /// How many lines changed, though the text has as many as before.
    pub lines: usize,
    /// The number of the last change, and how long ago it was made.
    pub number: usize,
    pub ago: Duration,
}
/// A text with its history, from before its file was read again.
pub(crate) struct Past {
    text: Vec<Line>,
    dot: usize,
    version: u64,
    partial: bool,
    undo: Vec<Change>,
    made: usize,
}
struct Edit {
    at: usize,
    remove: usize,
    insert: Vec<Line>,
}

#[derive(Default)]
pub struct Buffer {
    /// How many changes were ever made.
    made: usize,
    pub(crate) lines: Vec<Line>,
    pub(crate) dot: usize,
    pub(crate) registers: BTreeMap<u8, (Vec<Text>, RegisterShape)>,
    place: Option<(usize, usize)>,
    columns: BTreeMap<u8, usize>,
    pub(crate) marks: BTreeMap<u8, u64>,
    /// Where a screen editor's changes were: their lines and columns.
    pub changes: Vec<(u64, usize)>,
    pub(crate) clock: u64,
    version: u64,
    saved: u64,
    /// How its lines end in its file, and how they did when that was read or written.
    pub(crate) format: Format,
    saved_format: Format,
    partial: bool,
    pending: Change,
    /// What the command that runs changed, put in, or copied, for the marks [ and ].
    span: Option<[(usize, usize); 2]>,
    /// While this is set every change is a part of one, whose edits up to a number are
    /// known.
    held: Option<usize>,
    /// The version of the text whose last change has set the marks [ and ].
    marked: u64,
    undo: Vec<Change>,
    redo: Vec<Change>,
}

impl Buffer {
    pub fn current(&self) -> usize {
        self.dot
    }
    pub fn len(&self) -> usize {
        self.lines.len()
    }
    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }
    pub fn revision(&self) -> u64 {
        self.version
    }
    pub fn modified(&self) -> bool {
        self.version != self.saved || self.format != self.saved_format
    }
    /// How many bytes end a line in the file.
    pub fn end(&self) -> usize {
        self.format.end()
    }
    pub fn line(&self, n: usize) -> Option<&[u8]> {
        self.lines.get(n.checked_sub(1)?).map(|l| l.text.as_ref())
    }
    /// A line to keep. Its text never changes: a change puts another one in its place.
    pub fn shared_line(&self, n: usize) -> Option<&Rc<[u8]>> {
        self.lines.get(n.checked_sub(1)?).map(|l| &l.text)
    }
    pub fn line_id(&self, n: usize) -> Option<u64> {
        self.lines.get(n.checked_sub(1)?).map(|l| l.id)
    }
    pub fn bytes(&self) -> Vec<u8> {
        self.range(1, self.len())
    }
    pub(crate) fn mark_recovered(&mut self) {
        self.clock += 1;
        self.version = self.clock;
    }
    pub(crate) fn saved(&mut self) {
        self.saved = self.version;
        self.keep_format();
    }
    /// The format is the one of the file.
    pub(crate) fn keep_format(&mut self) {
        self.saved_format = self.format;
    }
    pub(crate) fn range(&self, lo: usize, hi: usize) -> Vec<u8> {
        let mut bytes = Vec::new();
        for n in lo..=hi {
            bytes.extend_from_slice(&self.lines[n - 1].text);
            if n != self.len() || !self.partial {
                bytes.push(b'\n')
            }
        }
        bytes
    }
    pub(crate) fn load(&mut self, data: &[u8], partial: bool) {
        *self = Self {
            clock: self.clock,
            registers: std::mem::take(&mut self.registers),
            ..Self::default()
        };
        self.lines = self.fresh(split(data));
        self.dot = self.len();
        self.partial = partial;
    }
    /// What undo needs to go back to this text after the file is read again, if the text is
    /// not too long. Vim's reference manual, undoreload: 10000 lines.
    pub(crate) fn past(&mut self) -> Option<Past> {
        self.finish();
        (self.len() <= 10_000).then(|| Past {
            text: self.lines.clone(),
            dot: self.dot,
            version: self.version,
            partial: self.partial,
            undo: std::mem::take(&mut self.undo),
            made: self.made,
        })
    }
    /// Make reading this text one change of the text before.
    pub(crate) fn follow(&mut self, past: Past) {
        self.alter();
        self.saved();
        self.undo = past.undo;
        self.made = past.made;
        self.pending = Change {
            whole: true,
            place: Some((past.dot, 0)),
            dot: past.dot,
            version: past.version,
            partial: past.partial,
            edits: vec![Edit {
                at: 0,
                remove: self.len(),
                insert: past.text,
            }],
            ..Change::default()
        };
        self.close();
    }
    pub(crate) fn fresh(&mut self, lines: Vec<Text>) -> Vec<Line> {
        lines
            .into_iter()
            .map(|text| {
                self.clock += 1;
                Line {
                    id: self.clock,
                    text,
                }
            })
            .collect()
    }
    pub fn position(&self, id: u64) -> Option<usize> {
        self.lines.iter().position(|l| l.id == id).map(|i| i + 1)
    }
    /// Where a line is, which is probably at a place or after it.
    pub(crate) fn position_near(&self, id: u64, near: usize) -> Option<usize> {
        let start = near.saturating_sub(1).min(self.len());
        let found = self.lines[start..].iter().position(|l| l.id == id);
        found.map(|at| start + at + 1).or_else(|| self.position(id))
    }
    pub(crate) fn check(&self, lo: usize, hi: usize) -> Result<()> {
        if lo == 0 || lo > hi || hi > self.len() {
            Err(ADDRESS)
        } else {
            Ok(())
        }
    }
    pub(crate) fn yank(&mut self, lo: usize, hi: usize, reg: Option<u8>, deleted: bool) {
        if !deleted {
            self.span_lines(lo, hi);
        }
        let text: Vec<_> = self.lines[lo - 1..hi]
            .iter()
            .map(|l| l.text.clone())
            .collect();
        self.store(reg, text, RegisterShape::Lines, deleted.then_some(true));
    }
    pub(crate) fn replace(&mut self, at: usize, remove: usize, lines: Vec<Text>) {
        let mut insert = self.fresh(lines);
        // Marks and vi U both follow the first line across in-place edits.
        if remove != 0 && !insert.is_empty() {
            insert[0].id = self.lines[at].id;
        }
        self.splice(at, remove, insert)
    }
    // Record only displaced lines. Replaying the inverse in reverse order
    // builds redo without retaining a buffer snapshot for each keystroke.
    pub(crate) fn splice(&mut self, at: usize, remove: usize, insert: Vec<Line>) {
        if remove == 0 && insert.is_empty() {
            return;
        }
        if self.pending.edits.is_empty() {
            self.pending.dot = self.dot;
            self.pending.place = self.place;
            self.pending.version = self.version;
            self.pending.partial = self.partial;
            self.redo.clear();
        }
        self.alter();
        if at + remove == self.len() && (remove == 0 || insert.is_empty()) {
            self.partial = false
        }
        let count = insert.len();
        let old: Vec<Line> = self.lines.splice(at..at + remove, insert).collect();
        self.keep_selection(at, count, &old);
        self.pending.edits.push(Edit {
            at,
            remove: count,
            insert: old,
        });
        self.dot = if count == 0 {
            (at + 1).min(self.len())
        } else {
            at + count
        };
    }
    /// Move the ends of the last selection from lines that go away to those that come in
    /// their place, or to the line after them.
    fn keep_selection(&mut self, at: usize, count: usize, old: &[Line]) {
        let ends = b"<>".map(|key| self.mark_of(key));
        for (key, (id, _)) in b"<>"
            .iter()
            .zip(ends)
            .filter_map(|(k, end)| Some((k, end?)))
        {
            let Some(row) = old.iter().position(|line| line.id == id) else {
                continue;
            };
            let place = (at + row.min(count.saturating_sub(1))).min(self.len().max(1) - 1);
            if self.lines.get(place).is_none_or(|line| line.id == id) {
                continue;
            }
            self.pending.selection.get_or_insert(ends);
            self.marks.insert(*key, self.lines[place].id);
        }
    }
    /// The text is another than before. Each edit counts, also in one change, so that what
    /// compares revisions sees what every command of a line did.
    fn alter(&mut self) {
        self.clock += 1;
        self.version = self.clock;
    }
    /// Screen edits use zero-based splice offsets just like Vec::splice.
    /// Consecutive replacements of the line being typed need only its
    /// original version for undo, even for a long insertion.
    pub fn edit(&mut self, at: usize, remove: usize, lines: Vec<Rc<[u8]>>) -> Result<()> {
        if at > self.len() || remove > self.len() - at {
            return Err(ADDRESS);
        }
        if remove == 1
            && lines.len() == 1
            && self
                .pending
                .edits
                .last()
                .is_some_and(|e| e.at == at && e.remove == 1)
        {
            self.lines[at].text = lines[0].clone();
            self.dot = at + 1;
            self.alter();
        } else {
            self.replace(at, remove, lines);
        }
        Ok(())
    }
    /// Give a line a step in the undo history, though its text stays as it is.
    pub fn touch(&mut self, line: usize) {
        if let Some(text) = line.checked_sub(1).and_then(|at| self.lines.get(at)) {
            let text = text.text.clone();
            let version = self.version;
            let _ = self.edit(line - 1, 1, vec![text]);
            self.version = version;
        }
    }
    pub fn focus(&mut self, line: usize) {
        self.dot = line.max(1).min(self.len());
    }
    pub fn mark(&mut self, key: u8, row: usize, col: usize) -> Result<()> {
        self.check(row, row)?;
        self.marks.insert(key, self.lines[row - 1].id);
        self.columns.insert(key, col);
        Ok(())
    }
    /// Whether the last change reached the end of the text, so that no line moved for it.
    pub fn ends_changed(&self) -> bool {
        let last = self.undo.last().and_then(|change| change.edits.last());
        last.is_some_and(|edit| edit.at + edit.remove >= self.len())
    }
    /// What a mark is, to be put back later whatever happens to its line.
    pub fn mark_of(&self, key: u8) -> Option<(u64, usize)> {
        self.marks.get(&key).map(|id| (*id, self.column(key)))
    }
    pub fn put_mark(&mut self, key: u8, mark: Option<(u64, usize)>) {
        self.marks.remove(&key);
        if let Some((id, col)) = mark {
            self.marks.insert(key, id);
            self.columns.insert(key, col);
        }
    }
    pub(crate) fn forget_marks(&mut self, which: impl Fn(u8) -> bool) {
        self.marks.retain(|name, _| !which(*name));
    }
    pub(crate) fn column(&self, key: u8) -> usize {
        self.columns.get(&key).copied().unwrap_or(0)
    }
    pub fn marked(&self, key: u8) -> Result<(usize, usize)> {
        let Some(id) = self.marks.get(&key) else {
            return match key {
                // These are there from the start.
                b'\'' | b'"' | b'[' if !self.is_empty() => Ok((1, 0)),
                b']' if !self.is_empty() => Ok((self.len(), 0)),
                _ => Err("Unset mark"),
            };
        };
        Ok((self.position(*id).ok_or("Deleted mark")?, self.column(key)))
    }
    /// Remember where the cursor is. Undoing the change that starts next returns to it.
    pub fn place(&mut self, row: usize, col: usize) {
        self.place = Some((row, col));
    }
    /// Undoing the change that starts next goes to the first line that it reaches: to its
    /// first column, or else to its first text.
    pub fn place_there(&mut self, first_column: bool) {
        self.place = first_column.then_some((0, 0));
    }
    /// Put text that was yanked or deleted in the registers. POSIX ex and vi, Buffers, and
    /// Vim's reference manual, registers: a large deletion goes to 1, and moves 1 to 9 on.
    /// Text that no register is named for goes to 0 if it was yanked, and to - if it was a
    /// small deletion. `deleted` says whether it was a deletion, and a large one. An
    /// uppercase name appends, _ keeps nothing, and " follows the register last filled.
    pub fn store(
        &mut self,
        register: Option<u8>,
        mut data: Vec<Text>,
        mut shape: RegisterShape,
        deleted: Option<bool>,
    ) {
        if register == Some(b'_') {
            return;
        }
        if deleted == Some(true) {
            // A named register takes a large deletion too.
            for key in (b'2'..=b'9').rev() {
                if let Some(old) = self.registers.remove(&(key - 1)) {
                    self.registers.insert(key, old);
                }
            }
            self.registers.insert(b'1', (data.clone(), shape));
        }
        let name = register.unwrap_or(match deleted {
            None => b'0',
            Some(false) => b'-',
            Some(true) => b'1',
        });
        if name.is_ascii_uppercase() {
            if let Some((mut old, before)) = self.registers.remove(&name.to_ascii_lowercase()) {
                let chars = RegisterShape::Chars;
                if (before, shape) == (chars, chars) && !old.is_empty() && !data.is_empty() {
                    // Only pieces of lines share the line where they meet.
                    let end = old.pop().unwrap_or_default();
                    old.push([end.as_ref(), data.remove(0).as_ref()].concat().into());
                } else {
                    shape = RegisterShape::Lines;
                }
                old.extend(data);
                data = old;
            }
        }
        self.registers.insert(b'"', (data.clone(), shape));
        self.registers
            .insert(name.to_ascii_lowercase(), (data, shape));
    }
    /// Fill one register and no other, as recording a macro does.
    pub fn set_register(&mut self, name: u8, data: Vec<Text>, shape: RegisterShape) {
        let key = name.to_ascii_lowercase();
        let mut data = data;
        if name.is_ascii_uppercase() {
            if let Some((mut old, _)) = self.registers.remove(&key) {
                let end = old.pop().unwrap_or_default();
                if !data.is_empty() {
                    old.push([end.as_ref(), data.remove(0).as_ref()].concat().into());
                }
                old.extend(data);
                data = old;
            }
        }
        self.registers.insert(key, (data, shape));
    }
    pub fn register(&self, name: u8) -> Option<(&[Text], RegisterShape)> {
        let (data, shape) = self.registers.get(&name.to_ascii_lowercase())?;
        Some((data, *shape))
    }
    pub fn finish(&mut self) -> bool {
        let span = self.span.take();
        let Some(edit) = self.pending.edits.last() else {
            self.mark_span(span);
            return false;
        };
        // Without more to go by, the lines that an edit put in are what changed. Nothing is
        // new when the commands of a file have finished one by one.
        let ends = [edit.at + 1, edit.at + edit.remove.max(1)];
        let ends = (self.marked != self.version).then(|| ends.map(|row| (row, 0)));
        self.marked = self.version;
        self.mark_span(span.or(ends));
        let Some(edit) = self.pending.edits.last() else {
            return false;
        };
        // The mark . is where the last change was. A screen editor sets its column.
        if self.version != self.pending.version {
            let _ = self.mark(b'.', (edit.at + 1).min(self.len()), 0);
        }
        if let Some(known) = &mut self.held {
            let count = self.pending.edits.len();
            return std::mem::replace(known, count) < count;
        }
        self.close();
        true
    }
    fn close(&mut self) {
        self.pending.time = Some(Instant::now());
        self.made += 1;
        self.pending.number = self.made;
        self.undo.push(std::mem::take(&mut self.pending));
    }
    /// Finish the change that has started, also while others are held together with it. What
    /// is undone or counted next starts with it.
    pub(crate) fn settle(&mut self) {
        self.finish();
        if self.held.is_some() && !self.pending.edits.is_empty() {
            self.close();
            self.held = Some(0);
        }
    }
    /// Say where the command that runs worked, from its first character to its last.
    pub fn span(&mut self, from: (usize, usize), to: (usize, usize)) {
        self.span = Some([from, to]);
    }
    /// Say which lines the command that runs worked on.
    pub fn span_lines(&mut self, lo: usize, hi: usize) {
        let end = self.line(hi).map_or(0, <[u8]>::len);
        self.span((lo, 0), (hi, end));
    }
    fn mark_span(&mut self, span: Option<[(usize, usize); 2]>) {
        for (key, (row, col)) in b"[]".iter().zip(span.into_iter().flatten()) {
            let _ = self.mark(*key, row.min(self.len()), col);
        }
    }
    /// Make the changes that follow a part of the one that has started, or stop that.
    /// Returns whether they were before.
    pub fn hold(&mut self, on: bool) -> bool {
        let edits = on.then_some(self.pending.edits.len());
        std::mem::replace(&mut self.held, edits).is_some()
    }
    pub fn is_held(&self) -> bool {
        self.held.is_some()
    }
    /// Drop the history, which starts with the file and not before it.
    pub(crate) fn forget_changes(&mut self) {
        (self.undo, self.redo, self.made) = (vec![], vec![], 0);
    }
    /// How many changes were ever made.
    pub fn made(&self) -> usize {
        self.made
    }
    /// How many steps go to the change with a number, back or forward, or with 0 to the start.
    pub(crate) fn steps_to(&self, number: usize) -> Option<isize> {
        let after = |changes: &[Change]| changes.iter().rev().position(|c| c.number == number);
        if number == 0 {
            return Some(-(self.undo.len() as isize));
        }
        after(&self.undo)
            .map(|back| -(back as isize))
            .or_else(|| after(&self.redo).map(|on| on as isize + 1))
    }
    /// The number of the last change that is not undone, and how long ago it was made.
    pub(crate) fn last_change(&self) -> (usize, Duration) {
        let ago = |c: &Change| c.time.map_or(Duration::ZERO, |at| at.elapsed());
        self.undo
            .last()
            .map_or((0, Duration::ZERO), |c| (c.number, ago(c)))
    }
    /// How many steps go back by some time, or forward.
    pub(crate) fn changes_within(&self, back: bool, time: Duration, now: Instant) -> isize {
        if back {
            let recent = |c: &&Change| c.time.is_some_and(|at| now.duration_since(at) < time);
            return -(self.undo.iter().rev().take_while(recent).count() as isize);
        }
        let start = self.undo.last().and_then(|c| c.time);
        let soon = |c: &&Change| match (c.time, start) {
            (Some(at), Some(start)) => at.duration_since(start) <= time,
            _ => true,
        };
        self.redo.iter().rev().take_while(soon).count() as isize
    }
    /// Undo some changes, or redo them, as far as there are any.
    pub(crate) fn travel(&mut self, steps: isize) -> Result<Travel> {
        let mut done = Err(if steps < 0 { OLDEST } else { NEWEST });
        let mut lines = 0;
        let mut ends = None;
        for _ in 0..steps.unsigned_abs() {
            let next = if steps < 0 { self.undo() } else { self.redo() };
            let Ok(place) = next else {
                break;
            };
            let gone = if steps < 0 { &self.redo } else { &self.undo };
            let Some(change) = gone.last() else {
                break;
            };
            let first = change.edits.iter().map(|e| e.at + 1).min().unwrap_or(1);
            let last = change.edits.iter().map(|e| e.at + e.remove).max();
            ends = Some([(first, 0), (last.unwrap_or(1).max(first), 0)]);
            // The lines that moved count once, and not again where they were.
            let removed: usize = change.edits.iter().map(|edit| edit.remove).sum();
            lines += removed.max(1);
            done = Ok(Travel {
                place,
                lines,
                number: change.number,
                ago: change.time.map_or(Duration::ZERO, |at| at.elapsed()),
            });
        }
        self.mark_span(ends);
        done
    }
    fn reverse(&mut self, mut change: Change) -> Change {
        std::mem::swap(&mut self.dot, &mut change.dot);
        std::mem::swap(&mut self.version, &mut change.version);
        std::mem::swap(&mut self.partial, &mut change.partial);
        if let Some(ends) = &mut change.selection {
            let now = b"<>".map(|key| self.mark_of(key));
            for (key, end) in b"<>".iter().zip(std::mem::replace(ends, now)) {
                self.put_mark(*key, end);
            }
        }
        change.edits.reverse();
        for e in &mut change.edits {
            let count = e.insert.len();
            e.insert = self
                .lines
                .splice(e.at..e.at + e.remove, std::mem::take(&mut e.insert))
                .collect();
            e.remove = count;
        }
        change
    }
    /// Where to go after a change is undone or done again: to where the cursor was before
    /// it, if that is the first line that it reached or the one above, and otherwise to
    /// that first line.
    fn first_changed(change: &Change) -> (usize, Option<usize>) {
        let row = change.edits.iter().map(|e| e.at + 1).min().unwrap_or(1);
        match change.place {
            Some((0, col)) => (row, Some(col)),
            Some((line, _)) if change.whole => (line, None),
            Some((line, col)) if line == row || line + 1 == row => (line, Some(col)),
            _ => (row, None),
        }
    }
    pub fn undo(&mut self) -> Result<(usize, Option<usize>)> {
        self.settle();
        let change = self.undo.pop().ok_or(OLDEST)?;
        let inverse = self.reverse(change);
        let place = Self::first_changed(&inverse);
        self.redo.push(inverse);
        Ok(place)
    }
    pub fn redo(&mut self) -> Result<(usize, Option<usize>)> {
        self.settle();
        let change = self.redo.pop().ok_or(NEWEST)?;
        let inverse = self.reverse(change);
        let place = Self::first_changed(&inverse);
        self.undo.push(inverse);
        Ok(place)
    }
}
pub(crate) fn split(data: &[u8]) -> Vec<Text> {
    if data.is_empty() {
        return vec![];
    }
    data.strip_suffix(b"\n")
        .unwrap_or(data)
        .split(|&b| b == b'\n')
        .map(Text::from)
        .collect()
}
