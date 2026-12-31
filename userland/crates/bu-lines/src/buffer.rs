//! POSIX ed numbers lines from 1 and uses address 0 for insertion at the start.
//! Marks and global selections follow line identities as offsets change.
use super::{format::Form, journal::Source, syntax::own::Rules, syntax::Painted, Result, ADDRESS};
use history::{Change, Edit, History};
pub(crate) use lines::Lines;
use properties::Step;
use std::{
    cell::RefCell,
    collections::{BTreeMap, HashMap, HashSet},
    rc::Rc,
};

pub(crate) mod folds;
pub(crate) mod heard;
pub(crate) mod history;
pub(crate) mod hunks;
mod lines;
pub(crate) mod properties;
mod text;

pub use text::Text;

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
pub struct Buffer {
    pub(crate) lines: Lines,
    /// The lines that went away since the global command that runs started.
    gone: Option<HashSet<u64>>,
    pub(crate) dot: usize,
    pub(crate) registers: BTreeMap<u8, (Rc<Vec<Text>>, RegisterShape)>,
    place: Option<(usize, usize)>,
    /// Undoing goes there if the change reaches it, and not only to its first line.
    exact: bool,
    columns: BTreeMap<u8, usize>,
    pub(crate) marks: BTreeMap<u8, u64>,
    /// Where a screen editor's changes were: their lines and columns.
    pub changes: Vec<(u64, usize)>,
    /// The lines that lists of places name, each with the one that took its place when it
    /// went away.
    heirs: HashMap<u64, Option<u64>>,
    /// The option undolevels, if it was set.
    pub(crate) levels: Option<isize>,
    pub(crate) clock: u64,
    version: u64,
    /// How often the text changed, also back to one that it was: b:changedtick.
    ticks: u64,
    saved: u64,
    /// The option buftype says that nobody saves it, so that its changes are no loss.
    pub(crate) passing: bool,
    /// A program that runs writes the text.
    pub(crate) busy: bool,
    /// It came from a file, or is in one. Its changes are a loss, whatever buftype says.
    pub(crate) filed: bool,
    /// The form of its file, and what it was when that was read or written.
    pub(crate) form: Form,
    saved_form: Form,
    /// Other versions of the text that count as saved, because :set nomodified said so.
    waived: Vec<u64>,
    /// A last line without an end stays so in the file.
    pub(crate) keeps_end: bool,
    /// What the options were that binary changed: textwidth, wrapmargin, and expandtab.
    pub(crate) before_binary: Option<(usize, usize, bool)>,
    partial: bool,
    /// Some bytes of the file are not in the text, because ++bad= said so when it was read.
    pub(crate) lossy: bool,
    /// The file that `lines.since_file` compares the text with.
    pub(crate) source: Option<Source>,
    /// The identity of the one empty line that an empty text has while a command runs. It is
    /// among the lines, but it is no part of the text, which stays empty and has no change,
    /// until something is done to it.
    lent: Option<u64>,
    pending: Change,
    /// What the command that runs changed, put in, or copied, for the marks [ and ].
    span: Option<[(usize, usize); 2]>,
    /// While this is set every change is a part of one, whose edits up to a number of all that
    /// were made are known.
    held: Option<u64>,
    /// How many edits were made. Those of a line that is typed count too, which are kept as one.
    altered: u64,
    /// Whether the next edit is a part of another change than the one that has started.
    apart: bool,
    /// The version of the text whose last change has set the marks [ and ].
    marked: u64,
    /// The version for which the marks [ and ] are there already.
    ended: u64,
    /// The change that ends next leaves no mark and no place in the list of changes, as after
    /// :keepjumps, or not the marks [ and ], as after :lockmarks.
    pub unnoted: bool,
    pub(crate) locked: bool,
    /// Which of the edits of that change count for the mark and the list, where a command line
    /// has others too.
    pub(crate) noted: (usize, Option<usize>),
    /// The mark . goes to the first line that the command that runs changes, not to the last.
    first: bool,
    history: History,
    /// Where comments, strings, and the like go on from one line to the next.
    pub(crate) painted: RefCell<Painted>,
    /// Whether a line may have properties, and how often they came or went by themselves.
    propertied: bool,
    /// Whether one may be a text that is shown and is not a part of the line.
    floating: bool,
    marked_again: u64,
    /// Where the change that comes next probably is.
    near: Option<(usize, usize)>,
    /// The rules of the user's own for that.
    pub(crate) rules: Option<Rc<Rules>>,
}

impl Buffer {
    pub fn current(&self) -> usize {
        self.dot
    }
    pub fn len(&self) -> usize {
        match self.lent {
            Some(_) => 0,
            None => self.lines.len(),
        }
    }
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
    /// The number of the last line that a command can name, which an empty text has too.
    pub(crate) fn rows(&self) -> usize {
        self.lines.len()
    }
    pub fn revision(&self) -> u64 {
        self.version
    }
    /// A number that only grows, with each change, each undo, and each redo.
    pub(crate) fn ticks(&self) -> u64 {
        self.ticks
    }
    pub fn modified(&self) -> bool {
        let (mut form, saved) = (self.form, self.saved_form);
        if !self.keeps_end {
            form.open = saved.open;
        }
        let same = self.version == self.saved || self.waived.contains(&self.version);
        self.busy || (self.filed || !self.passing) && (!same || form != saved)
    }
    /// How many bytes end a line in the file.
    pub fn end(&self) -> usize {
        self.form.ends.end()
    }
    pub fn line(&self, n: usize) -> Option<&[u8]> {
        self.lines.get(n.checked_sub(1)?).map(|l| l.text.as_ref())
    }
    /// How many bytes of the file are before a line.
    pub fn bytes_before(&self, n: usize) -> usize {
        self.lines.bytes_before(n.saturating_sub(1), self.end())
    }
    /// The line that has a byte of the file, counted from 0, and which one it is in the line.
    pub fn line_at_byte(&self, byte: usize) -> Option<(usize, usize)> {
        let (row, at) = self.lines.at_byte(byte, self.end())?;
        Some((row + 1, at))
    }
    /// A line to keep. Its text never changes: a change puts another one in its place.
    pub fn shared_line(&self, n: usize) -> Option<&Text> {
        self.lines.get(n.checked_sub(1)?).map(|l| &l.text)
    }
    pub fn line_id(&self, n: usize) -> Option<u64> {
        let id = self.lines.get(n.checked_sub(1)?).map(|l| l.id);
        id.filter(|_| self.lent.is_none())
    }
    pub fn bytes(&self) -> Vec<u8> {
        self.range(1, self.len())
    }
    pub(crate) fn mark_recovered(&mut self) {
        self.clock += 1;
        self.version = self.clock;
    }
    /// The text is in no file, though nothing has changed it.
    pub(crate) fn unsaved(&mut self) {
        self.waived.retain(|&version| version != self.version);
        if self.saved == self.version {
            // No version of the text has this number, so no undo comes to it.
            self.saved = u64::MAX;
        }
    }
    /// The text counts as saved, though its file has another one. Undoing its changes comes to
    /// what the file has as well.
    pub(crate) fn waive(&mut self) {
        if self.modified() {
            self.waived.push(self.version);
        }
        self.keep_form();
    }
    /// What the text is compared with to say whether it has changes.
    pub(crate) fn what_is_saved(&self) -> (u64, Vec<u64>, Form) {
        (self.saved, self.waived.clone(), self.saved_form)
    }
    pub(crate) fn save_as(&mut self, saved: (u64, Vec<u64>, Form)) {
        (self.saved, self.waived, self.saved_form) = saved;
    }
    pub(crate) fn saved(&mut self) {
        self.saved = self.version;
        self.waived.clear();
        self.keep_form();
    }
    /// The text is what a file has.
    pub(crate) fn is_in(&mut self, source: Source) {
        self.source = Some(source);
        self.lines.since_file.restart();
    }
    /// Take an empty text for one empty line, as Vim does, while a command runs.
    pub(crate) fn lend(&mut self) {
        if self.lines.is_empty() {
            let line = self.fresh(vec![Text::from(&b""[..])]);
            self.lent = line.first().map(|line| line.id);
            self.lines.exchange(0..0, line);
            self.dot = 1;
        }
    }
    /// The line is a part of the text from now on, because something is done to it.
    fn own(&mut self) {
        if self.lent.take().is_none() {
            return;
        }
        if self.pending.edits.is_empty() {
            self.start_change();
            self.pending.dot = 0;
        }
        self.lines.note(0, 0, 1);
        self.pending.edits.push(Edit {
            at: 0,
            remove: 1,
            insert: Vec::new(),
            moves: false,
        });
    }
    /// The command is done. If nothing was done to the line, it goes, with its marks.
    pub(crate) fn end_loan(&mut self) {
        if let Some(lent) = self.lent.take() {
            self.lines.exchange(0..1, Vec::new());
            // A command can have asked for the folds meanwhile.
            self.lines
                .folds
                .iter_mut()
                .for_each(|folds| folds.remove(0..1));
            self.marks.retain(|_, id| *id != lent);
            self.dot = 0;
        }
    }
    /// Put lines in and take lines out for a program that writes the text. No undo has that, and
    /// it is no change.
    pub(crate) fn put_apart(&mut self, at: usize, remove: usize, lines: Vec<Text>) {
        self.end_loan();
        let count = lines.len();
        let insert = self.fresh(lines);
        let old = self.lines.exchange(at..at + remove, insert);
        let gone: HashSet<_> = old.iter().map(|line| line.id).collect();
        self.marks.retain(|_, id| !gone.contains(id));
        for folds in &mut self.lines.folds {
            if remove > 0 {
                folds.remove(at..at + remove);
            }
        }
        if self.dot > at + remove {
            self.dot = self.dot - remove + count;
        }
        self.dot = self.dot.clamp(1, self.lines.len().max(1));
    }
    /// The form is the one of the file.
    pub(crate) fn keep_form(&mut self) {
        self.saved_form = self.form;
    }
    pub(crate) fn range(&self, lo: usize, hi: usize) -> Vec<u8> {
        let mut bytes = Vec::new();
        for (n, line) in (lo..=hi).zip(self.lines.range(lo - 1..hi)) {
            bytes.extend_from_slice(&line.text);
            if n != self.len() || !self.partial {
                bytes.push(b'\n')
            }
        }
        bytes
    }
    pub(crate) fn load(&mut self, data: impl Into<Vec<u8>>, partial: bool) {
        let data = data.into();
        let heard = self.lines.heard.take().map(|_| heard::Heard::default());
        *self = Self {
            clock: self.clock,
            ticks: self.ticks + u64::from(self.ticks > 0 || !data.is_empty()),
            levels: self.levels,
            keeps_end: self.keeps_end,
            before_binary: self.before_binary,
            registers: std::mem::take(&mut self.registers),
            ..Self::default()
        };
        let mut id = self.clock;
        self.lines = Text::lines(data)
            .map(|text| {
                id += 1;
                Line { id, text }
            })
            .collect();
        self.lines.heard = heard;
        self.clock = id;
        self.dot = self.len();
        self.partial = partial;
    }
    pub(crate) fn fresh(&mut self, lines: Vec<Text>) -> Vec<Line> {
        lines
            .into_iter()
            .map(|mut text| {
                // Measured: a line that is copied or moved leaves its properties behind.
                text.set_properties(Vec::new());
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
    /// Remember what takes the place of a line, because a list of places names it.
    pub fn follow_line(&mut self, id: u64) {
        self.heirs.entry(id).or_insert(None);
    }
    /// The line that a list of places means: the one that it names, or what took its place.
    /// This looks at no other lines, because in a long text that would cost every change.
    pub fn heir(&self, mut id: u64) -> u64 {
        for _ in 0..self.heirs.len() {
            match self.heirs.get(&id) {
                Some(Some(next)) => id = *next,
                _ => break,
            }
        }
        id
    }
    /// Give the lines of lists that went away the ones in their place, or after them, and
    /// forget what took the place of lines that are back.
    pub(crate) fn keep_places(&mut self, at: usize, count: usize, old: &[Line]) {
        let mut heirs = Vec::new();
        for (row, line) in old.iter().enumerate() {
            if let Some(heir) = self.heirs.get_mut(&line.id) {
                let place = at + row.min(count.saturating_sub(1));
                let new = self.lines.get(place).or(self.lines.last());
                if let Some(new) = new.filter(|new| new.id != line.id) {
                    *heir = Some(new.id);
                    heirs.push(new.id);
                }
            }
        }
        for id in heirs {
            self.follow_line(id);
        }
        for line in self.lines.range(at..at + count) {
            if let Some(heir) = self.heirs.get_mut(&line.id) {
                *heir = None;
            }
        }
    }
    /// Where a line is, which is probably close to a place. This looks farther and farther
    /// from there.
    pub fn position_near(&self, id: u64, near: usize) -> Option<usize> {
        let len = self.rows();
        let near = near.saturating_sub(1).min(len);
        let (mut start, mut end) = (near, near);
        let mut reach = 8;
        while (start, end) != (0, len) {
            let (first, last) = (near.saturating_sub(reach), len.min(near + reach));
            for part in [end..last, first..start] {
                let from = part.start;
                if let Some(at) = self.lines.range(part).position(|l| l.id == id) {
                    return Some(from + at + 1);
                }
            }
            (start, end) = (first, last);
            reach *= 2;
        }
        None
    }
    pub(crate) fn check(&self, lo: usize, hi: usize) -> Result<()> {
        if lo == 0 || lo > hi || hi > self.rows() {
            Err(ADDRESS)
        } else {
            Ok(())
        }
    }
    pub(crate) fn yank(&mut self, lo: usize, hi: usize, reg: Option<u8>, deleted: bool) {
        if !deleted {
            self.span_lines(lo, hi);
        }
        let lines = self.lines.range(lo - 1..hi);
        let text = lines.map(|l| l.text.clone()).collect();
        self.store(reg, text, RegisterShape::Lines, deleted.then_some(true));
    }
    pub(crate) fn replace(&mut self, at: usize, remove: usize, lines: Vec<Text>) {
        self.replace_at(at, remove, lines, None);
    }
    /// The same with the properties of the lines, for the bytes that took the place of others.
    /// Without any, comparing the lines tells.
    pub(crate) fn replace_at(
        &mut self,
        at: usize,
        remove: usize,
        lines: Vec<Text>,
        steps: Option<&[Step]>,
    ) {
        let mut insert = self.fresh(lines);
        if let Some(steps) = steps {
            self.keep_properties(at, remove, &mut insert, steps);
        }
        // Marks and vi U both follow the first line across in-place edits.
        if remove != 0 && !insert.is_empty() {
            insert[0].id = self.lines[at].id;
        }
        self.splice(at, remove, insert)
    }
    /// Put lines in the place of others so that each takes the place of one, with its marks.
    pub(crate) fn replace_each(&mut self, at: usize, remove: usize, lines: Vec<Text>) {
        let insert = self.fresh(lines);
        self.put_each(at, remove, insert);
    }
    fn put_each(&mut self, at: usize, remove: usize, mut insert: Vec<Line>) {
        for (new, old) in insert.iter_mut().zip(self.lines.range(at..at + remove)) {
            new.id = old.id;
        }
        self.splice(at, remove, insert)
    }
    /// Keep what an undo has to bring back, before the first edit of a change.
    fn start_change(&mut self) {
        if self.pending.edits.is_empty() {
            self.pending.dot = self.dot;
            self.pending.place = self.place;
            self.pending.exact = self.exact;
            self.pending.version = self.version;
            self.pending.partial = self.partial;
            self.pending.lossy = self.lossy;
        }
    }
    // Record only displaced lines. Replaying the inverse in reverse order
    // builds redo without retaining a buffer snapshot for each keystroke.
    pub(crate) fn splice(&mut self, at: usize, remove: usize, mut insert: Vec<Line>) {
        if remove == 0 && insert.is_empty() {
            return;
        }
        if remove == 0 {
            self.go_on(at, &mut insert);
        }
        self.part();
        self.own();
        self.start_change();
        self.alter();
        if at + remove == self.len() && (remove == 0 || insert.is_empty()) {
            self.partial = false
        }
        let count = insert.len();
        let old = self.lines.splice(at..at + remove, insert);
        if count == 0 {
            self.seam(at, false);
        }
        self.miss(at, count, &old);
        self.keep_selection(at, count, &old);
        if !self.heirs.is_empty() {
            self.keep_places(at, count, &old);
        }
        self.pending.edits.push(Edit {
            at,
            remove: count,
            insert: old,
            moves: false,
        });
        self.dot = if count == 0 {
            (at + 1).min(self.len())
        } else {
            at + count
        };
    }
    /// Take some lines out, and put them in after `to` of the others.
    pub(crate) fn relocate(&mut self, at: usize, count: usize, to: usize) {
        let mut block: Vec<_> = self.lines.range(at..at + count).cloned().collect();
        for line in &mut block {
            line.text.set_properties(Vec::new());
        }
        // The ends of the last selection go along, as all marks do.
        let ends = b"<>".map(|key| self.marks.get(&key).copied());
        let selection = self.pending.selection;
        let gap = to + if to < at { 0 } else { count };
        let folds = self.lines.folds.iter_mut();
        let folds: Vec<_> = folds.map(|f| f.lift(&(at..at + count), gap)).collect();
        let anchors = self.lines.lift(at, count, to);
        self.splice(at, count, vec![]);
        self.splice(to, 0, block);
        for (window, folds) in self.lines.folds.iter_mut().zip(folds) {
            window.put(to, folds);
        }
        self.lines.drop_in(anchors);
        for (key, end) in b"<>".iter().zip(ends) {
            end.map(|id| self.marks.insert(*key, id));
        }
        self.pending.selection = selection;
        for edit in self.pending.edits.iter_mut().rev().take(2) {
            edit.moves = true;
        }
    }
    /// Watch which lines go away from now on, or stop that. A line that is searched for and is
    /// gone would cost a look at every other one.
    pub(crate) fn watch(&mut self, on: bool) {
        self.gone = on.then(HashSet::new);
    }
    /// Whether a line went away since then.
    pub(crate) fn is_gone(&self, id: u64) -> bool {
        self.gone.as_ref().is_some_and(|gone| gone.contains(&id))
    }
    /// Note the lines that went away in an edit, and those that came back.
    fn miss(&mut self, at: usize, count: usize, old: &[Line]) {
        let Some(gone) = &mut self.gone else { return };
        if let ([old], 1) = (old, count) {
            if old.id == self.lines[at].id {
                return;
            }
        }
        gone.extend(old.iter().map(|line| line.id));
        for line in self.lines.range(at..at + count) {
            gone.remove(&line.id);
        }
    }
    /// Take lines out of the text as one edit. They come in the order that they have in it,
    /// from a row on. With `registers` the last ones go where deleted lines go.
    pub(crate) fn remove_lines(&mut self, ids: &[u64], near: usize, registers: bool) {
        let first = ids.first().and_then(|&id| self.position_near(id, near));
        let Some(at) = first.map(|row| row - 1) else {
            return;
        };
        let mut left = ids.iter().peekable();
        let (mut kept, mut gone, mut end) = (Vec::new(), Vec::new(), at);
        while let Some((id, line)) = left.peek().zip(self.lines.get(end)) {
            if line.id == **id {
                left.next();
                // With the place of the line that comes in its place.
                gone.push((line.clone(), at + kept.len()));
            } else {
                kept.push(line.clone());
            }
            end += 1;
        }
        self.part();
        self.own();
        if registers {
            // More than nine would push the first ones out again.
            for (line, _) in &gone[gone.len().saturating_sub(9)..] {
                let text = vec![line.text.clone()];
                self.store(None, text, RegisterShape::Lines, Some(true));
            }
        }
        self.start_change();
        self.alter();
        let count = kept.len();
        self.lines.singly = true;
        let old = self.lines.splice(at..end, kept);
        self.lines.singly = false;
        let ends = b"<>".map(|key| self.mark_of(key));
        for (Line { id, .. }, place) in gone {
            let Some(new) = self.lines.get(place).or(self.lines.last()) else {
                break;
            };
            let new = new.id;
            for (key, end) in b"<>".iter().zip(ends) {
                if end.is_some_and(|(marked, _)| marked == id) {
                    self.pending.selection.get_or_insert(ends);
                    self.marks.insert(*key, new);
                }
            }
            if let Some(heir) = self.heirs.get_mut(&id) {
                *heir = Some(new);
                self.follow_line(new);
            }
        }
        self.pending.edits.push(Edit {
            at,
            remove: count,
            insert: old,
            moves: false,
        });
        self.dot = (at + count + 1).min(self.len());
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
    pub(crate) fn alter(&mut self) {
        self.altered += 1;
        self.ticks += 1;
        self.clock += 1;
        self.version = self.clock;
    }
    /// Screen edits use zero-based splice offsets just like Vec::splice.
    /// Consecutive replacements of the line being typed need only its
    /// original version for undo, even for a long insertion. Each line that comes in takes
    /// the place of one that goes away, as far as there are any.
    pub fn edit(&mut self, at: usize, remove: usize, lines: Vec<Text>) -> Result<()> {
        if at > self.rows() || remove > self.rows() - at {
            return Err(ADDRESS);
        }
        self.own();
        let mut lines = self.fresh(lines);
        self.keep_properties(at, remove, &mut lines, &[]);
        if remove == 1
            && lines.len() == 1
            && self
                .pending
                .edits
                .last()
                .is_some_and(|e| e.at == at && e.remove == 1)
        {
            let new = std::mem::take(&mut lines[0].text);
            let col = heard::first_other(&self.lines[at].text, &new);
            if let Some(heard) = &mut self.lines.heard {
                heard.add(at, 1, 1, col);
            }
            self.lines[at].text = new;
            self.dot = at + 1;
            self.alter();
        } else {
            let count = lines.len();
            self.put_each(at, remove, lines);
            if remove > 0 && count > 0 {
                self.seam(at, false);
                self.seam(at + count, false);
            }
        }
        Ok(())
    }
    /// Give a line a step in the undo history, though its text stays as it is.
    pub fn touch(&mut self, line: usize) {
        self.touch_lines(line, line);
    }
    /// The same for the lines of a range.
    pub fn touch_lines(&mut self, lo: usize, hi: usize) {
        let Some(at) = lo.checked_sub(1) else { return };
        if at <= hi && hi <= self.len() {
            let lines = self.lines.range(at..hi);
            let lines: Vec<_> = lines.map(|line| line.text.clone()).collect();
            let version = self.version;
            let _ = self.edit(at, lines.len(), lines);
            self.version = version;
        }
    }
    pub fn focus(&mut self, line: usize) {
        self.dot = line.max(1).min(self.rows());
    }
    pub fn mark(&mut self, key: u8, row: usize, col: usize) -> Result<()> {
        self.check(row, row)?;
        self.marks.insert(key, self.lines[row - 1].id);
        self.columns.insert(key, col);
        Ok(())
    }
    /// Whether the last change reached the end of the text, so that no line moved for it.
    pub fn ends_changed(&self) -> bool {
        let last = self.last_change().and_then(|change| change.edits.last());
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
    /// The rows and the columns of all marks.
    pub(crate) fn mark_rows(&self) -> Vec<(u8, usize, usize)> {
        let rows = self.rows_of(self.marks.values().copied());
        let marks = self.marks.iter();
        marks
            .filter_map(|(&key, id)| Some((key, *rows.get(id)?, self.column(key))))
            .collect()
    }
    /// Put marks in the rows where they were. One whose row is not there any more goes.
    pub(crate) fn put_rows(&mut self, marks: &[(u8, usize, usize)]) {
        for &(key, row, col) in marks {
            if self.mark(key, row, col).is_err() {
                self.marks.remove(&key);
            }
        }
    }
    pub(crate) fn forget_marks(&mut self, which: impl Fn(u8) -> bool) {
        self.marks.retain(|name, _| !which(*name));
    }
    pub(crate) fn column(&self, key: u8) -> usize {
        self.columns.get(&key).copied().unwrap_or(0)
    }
    pub fn marked(&self, key: u8) -> Result<(usize, usize)> {
        if let b'<' | b'>' = key {
            // Measured: the one of the two that comes first is always <.
            if let (Ok(from), Ok(to)) = (self.placed(b'<'), self.placed(b'>')) {
                return Ok(if key == b'<' {
                    from.min(to)
                } else {
                    from.max(to)
                });
            }
        }
        self.placed(key)
    }
    fn placed(&self, key: u8) -> Result<(usize, usize)> {
        let Some(id) = self.marks.get(&key) else {
            return match key {
                // These are there from the start.
                b'\'' | b'"' | b'[' if !self.is_empty() => Ok((1, 0)),
                b']' if !self.is_empty() => Ok((self.len(), 0)),
                b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' => Err("Unset mark"),
                b'\'' | b'"' | b'[' | b']' | b'<' | b'>' | b'^' | b'.' => Err("Unset mark"),
                _ => Err("Unknown mark"),
            };
        };
        Ok((self.position(*id).ok_or("Deleted mark")?, self.column(key)))
    }
    /// Remember where the cursor is. Undoing the change that starts next returns to it.
    pub fn place(&mut self, row: usize, col: usize) {
        (self.place, self.exact) = (Some((row, col)), false);
    }
    /// Undoing the change that starts next goes to a place, if that is one of the lines that it
    /// reaches or the one below them.
    pub fn return_to(&mut self, row: usize, col: usize) {
        (self.place, self.exact) = (Some((row, col)), true);
    }
    /// For the change that starts next the cursor is at the start of the line that :g is at.
    pub(crate) fn place_global(&mut self, row: usize) {
        match self.place {
            Some(_) if self.exact => self.place = Some((row, 0)),
            Some((0, _)) => self.place = Some((0, 0)),
            _ => (),
        }
    }
    /// Put the mark . where the command that runs next makes its first change, and not where
    /// it makes its last one.
    pub fn mark_first(&mut self, on: bool) {
        self.first = on;
    }
    /// Undoing the change that starts next goes to the first line that it reaches: to its
    /// first column, or else to its first text.
    pub fn place_there(&mut self, first_column: bool) {
        (self.place, self.exact) = (first_column.then_some((0, 0)), false);
    }
    /// Put text that was yanked or deleted in the registers. POSIX ex and vi, Buffers, and
    /// Vim's reference manual, registers: a large deletion goes to 1, and moves 1 to 9 on.
    /// Text that no register is named for goes to 0 if it was yanked, and to - if it was a
    /// small deletion. `deleted` says whether it was a deletion, and a large one. An
    /// uppercase name appends, _ keeps nothing, and " follows the register last filled.
    pub fn store(
        &mut self,
        register: Option<u8>,
        data: Vec<Text>,
        mut shape: RegisterShape,
        deleted: Option<bool>,
    ) {
        if register == Some(b'_') {
            return;
        }
        let mut data = Rc::new(data);
        if deleted == Some(true) {
            // A named register takes a large deletion too.
            let mut moved = Some((data.clone(), shape));
            for key in b'1'..=b'9' {
                moved = match (moved, self.registers.get_mut(&key)) {
                    (Some(new), Some(old)) => Some(std::mem::replace(old, new)),
                    (Some(new), None) => self.registers.insert(key, new),
                    (None, _) => self.registers.remove(&key),
                };
            }
        }
        let name = register.unwrap_or(match deleted {
            None => b'0',
            Some(false) => b'-',
            Some(true) => b'1',
        });
        if name.is_ascii_uppercase() {
            if let Some((mut all, before)) = self.registers.remove(&name.to_ascii_lowercase()) {
                // This one shares the text, and gets it back below. A command of :g adds a line
                // many times, and must not copy all of them each time.
                self.registers.remove(&b'"');
                let old = Rc::make_mut(&mut all);
                let mut new = Rc::unwrap_or_clone(data);
                let chars = RegisterShape::Chars;
                if (before, shape) == (chars, chars) && !old.is_empty() && !new.is_empty() {
                    // Only pieces of lines share the line where they meet.
                    let end = old.pop().unwrap_or_default();
                    old.push([end.as_ref(), new.remove(0).as_ref()].concat().into());
                } else {
                    shape = RegisterShape::Lines;
                }
                old.extend(new);
                data = all;
            }
        }
        self.registers.insert(b'"', (data.clone(), shape));
        // It is in register 1 already.
        if (name, deleted) != (b'1', Some(true)) {
            let name = name.to_ascii_lowercase();
            self.registers.insert(name, (data, shape));
        }
    }
    /// Fill one register and no other, as recording a macro does.
    pub fn set_register(&mut self, name: u8, data: Vec<Text>, mut shape: RegisterShape) {
        let key = name.to_ascii_lowercase();
        let mut data = data;
        if name.is_ascii_uppercase() {
            if let Some((old, before)) = self.registers.remove(&key) {
                let mut old = Rc::unwrap_or_clone(old);
                if (before, shape) != (RegisterShape::Chars, RegisterShape::Chars) {
                    shape = RegisterShape::Lines;
                } else if !data.is_empty() {
                    let end = old.pop().unwrap_or_default();
                    old.push([end.as_ref(), data.remove(0).as_ref()].concat().into());
                }
                old.extend(data);
                data = old;
            }
        }
        self.registers.insert(key, (Rc::new(data), shape));
    }
    pub fn register(&self, name: u8) -> Option<(&[Text], RegisterShape)> {
        let (data, shape) = self.registers.get(&name.to_ascii_lowercase())?;
        Some((data, *shape))
    }
    /// Set the marks [ and ] for the command that has run, though the change goes on.
    pub(crate) fn mark_ends(&mut self) {
        if let Some(edit) = self.pending.edits.last() {
            if ![self.marked, self.ended].contains(&self.version) {
                let lines = [edit.at + 1, edit.at + edit.remove.max(1)].map(|row| (row, 0));
                let span = self.span.take();
                self.mark_span(span.or(Some(lines)));
                self.ended = self.version;
            }
        }
    }
    /// The change that was just made leaves the marks [ and ] as they are.
    pub(crate) fn leave_ends(&mut self) {
        self.ended = self.version;
    }
    pub fn finish(&mut self) -> bool {
        let span = self.span.take();
        let (from, to) = std::mem::take(&mut self.noted);
        let Some(edit) = self.pending.edits.last() else {
            self.mark_span(span);
            return false;
        };
        // Without more to go by, the lines that an edit put in are what changed. Nothing is
        // new when the commands of a file have finished one by one.
        let new = self.marked != self.version;
        let ends = [edit.at + 1, edit.at + edit.remove.max(1)];
        let marks = new && self.ended != self.version;
        let ends = marks.then(|| ends.map(|row| (row, 0)));
        self.marked = self.version;
        self.mark_span(span.or(ends));
        let edits = &self.pending.edits;
        let edits = &edits[..to.unwrap_or(edits.len()).min(edits.len())];
        let edits = &edits[from.min(edits.len())..];
        let Some(edit) = (if self.first {
            edits.iter().min_by_key(|edit| edit.at)
        } else {
            edits.last()
        })
        .or(self.pending.edits.last()) else {
            return false;
        };
        // The mark . is where the last change was. A screen editor sets its column.
        let unnoted = self.unnoted;
        if new && !unnoted && self.version != self.pending.version {
            let _ = self.mark(b'.', (edit.at + 1).min(self.len()), 0);
        }
        if let Some(known) = &mut self.held {
            return std::mem::replace(known, self.altered) < self.altered;
        }
        self.close();
        true
    }
    /// Say whether the next edit starts another change, which is not sure to come.
    pub fn set_apart(&mut self, on: bool) {
        self.apart = on;
    }
    fn part(&mut self) {
        if std::mem::take(&mut self.apart) {
            self.settle();
        }
    }
    /// Finish the change that has started, also while others are held together with it. What
    /// is undone or counted next starts with it.
    pub fn settle(&mut self) {
        self.finish();
        if self.held.is_some() && !self.pending.edits.is_empty() {
            self.close();
            self.held = Some(self.altered);
        }
    }
    /// How many edits the change that has started has.
    pub(crate) fn edits(&self) -> usize {
        self.pending.edits.len()
    }
    /// Where the change that has started worked so far.
    pub(crate) fn worked(&self) -> Option<[(usize, usize); 2]> {
        let last = self.pending.edits.last();
        let lines = |edit: &Edit| [edit.at + 1, edit.at + edit.remove.max(1)].map(|row| (row, 0));
        self.span.or(last.map(lines))
    }
    pub(crate) fn work_again(&mut self, span: Option<[(usize, usize); 2]>) {
        self.span = span;
    }
    /// Say where the command that runs worked, from its first character to its last.
    pub fn span(&mut self, from: (usize, usize), to: (usize, usize)) {
        self.span = Some([from, to]);
    }
    /// Where the command that runs said that it worked.
    pub fn spanned(&self) -> Option<[(usize, usize); 2]> {
        self.span
    }
    /// Say which lines the command that runs worked on.
    pub fn span_lines(&mut self, lo: usize, hi: usize) {
        let end = self.line(hi).map_or(0, <[u8]>::len);
        self.span((lo, 0), (hi, end));
    }
    fn mark_span(&mut self, span: Option<[(usize, usize); 2]>) {
        if std::mem::take(&mut self.locked) {
            return;
        }
        for (key, (row, col)) in b"[]".iter().zip(span.into_iter().flatten()) {
            let _ = self.mark(*key, row.min(self.len()), col);
        }
    }
    /// Make the changes that follow a part of the one that has started, or stop that.
    /// Returns whether they were before.
    pub fn hold(&mut self, on: bool) -> bool {
        let edits = on.then_some(self.altered);
        std::mem::replace(&mut self.held, edits).is_some()
    }
    pub fn is_held(&self) -> bool {
        self.held.is_some()
    }
}
