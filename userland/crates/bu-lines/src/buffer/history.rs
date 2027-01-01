//! The changes of a text and the ways back through them. Vim's user manual, chapter 32:
//! changes that are undone before another change is made stay, as a branch, and each change
//! has a number. The text after a change is the state with that number, and the text before
//! all changes is state 0.
mod kept;
use super::{Buffer, Line, Lines, Result, NEWEST, OLDEST};
use crate::{editing::dictionary, value::Value};
use std::time::{SystemTime, UNIX_EPOCH};

/// How many branches that undotree() shows are inside each other.
const DEEPEST: usize = 200;

#[derive(Default)]
pub(super) struct Change {
    pub dot: usize,
    /// Where a screen editor's cursor was before the change.
    pub place: Option<(usize, usize)>,
    /// Undoing it goes there if it reaches that line, and not only to its first line.
    pub exact: bool,
    /// The first text of the line that undoing it went to.
    text: Option<usize>,
    pub edits: Vec<Edit>,
    pub version: u64,
    pub partial: bool,
    pub lossy: bool,
    /// When it was finished, in seconds.
    time: u64,
    /// Its place among all changes, from 1.
    number: usize,
    /// Which write of the file wrote the text after it, or 0.
    saved: usize,
    /// It read the file again, so that all of the text is another.
    pub whole: bool,
    /// The ends of the last selection before the change, if it took a line of theirs.
    pub selection: Option<[Option<(u64, usize)>; 2]>,
}
pub(super) struct Edit {
    pub at: usize,
    pub remove: usize,
    pub insert: Vec<Line>,
    /// It is one of the two steps that move lines.
    pub moves: bool,
}
/// Changes that were undone, with the one to do again first at the end.
struct Branch {
    /// The state that they start from.
    from: usize,
    changes: Vec<Change>,
}
#[derive(Default)]
pub(super) struct History {
    /// The way from state 0 to the text.
    undo: Vec<Change>,
    /// The way on from the text, as a branch has it.
    redo: Vec<Change>,
    branches: Vec<Branch>,
    /// The oldest state that there is a way back to: 0, or the last change that is forgotten.
    base: usize,
    /// How many changes were ever made.
    pub made: usize,
    /// The time of the change that was undone or done again last, if no other was made.
    moved: Option<u64>,
    /// How many changes were ever undone or done again.
    reversed: usize,
    /// The next change is a part of the last one: :undojoin.
    joins: bool,
    /// How many times the file was written, and which of them the text goes by.
    writes: usize,
    write: usize,
}
/// What undoing some changes did, or redoing them.
pub(crate) struct Travel {
    pub place: (usize, Option<usize>),
    /// How many lines changed, though the text has as many as before.
    pub lines: usize,
    /// Whether the last change was undone, and not done again.
    pub back: bool,
    /// The number of the last change, and when it was made.
    pub number: usize,
    pub time: u64,
}
/// The last change of a way through the history.
pub(crate) struct Leaf {
    pub number: usize,
    /// How many changes there are from state 0 to it.
    pub depth: usize,
    pub time: u64,
    pub saved: usize,
}

/// A text with its history, from before its file was read again.
pub(crate) struct Past {
    text: Vec<Line>,
    dot: usize,
    version: u64,
    partial: bool,
    lossy: bool,
    history: History,
}

/// The text on the other side of ed's undo, while a global command runs.
pub(crate) struct Side {
    text: Lines,
    dot: usize,
    version: u64,
    partial: bool,
}

pub(crate) fn now() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |time| time.as_secs())
}

impl History {
    /// The number of the state that the text is in.
    fn state(&self) -> usize {
        self.undo.last().map_or(self.base, |change| change.number)
    }
    /// Add a change that was made to the text, and forget old ones where there are too many.
    /// Vim's reference manual, undolevels. Measured: it keeps one more than the option says,
    /// or none if that is below 0.
    fn add(&mut self, mut change: Change, levels: isize) {
        self.set_aside();
        self.made += 1;
        (change.number, change.time) = (self.made, now());
        self.moved = None;
        let Ok(levels) = usize::try_from(levels) else {
            self.undo.clear();
            self.branches.clear();
            self.base = change.number;
            return;
        };
        self.forget(levels);
        self.undo.push(change);
    }
    /// Forget the oldest changes until there are not more than some.
    fn forget(&mut self, most: usize) {
        let branches = self.branches.iter().map(|branch| branch.changes.len());
        let mut count = self.undo.len() + branches.sum::<usize>();
        while count > most {
            if self.undo.is_empty() {
                // Measured: where all is undone, none of what was there stays.
                self.branches.clear();
                break;
            }
            // Another branch from the oldest state goes with all that starts from it, and
            // otherwise the first change does.
            let others = self.branches.iter().enumerate();
            let others = others.filter(|(_, branch)| branch.from == self.base);
            let first = |branch: &Branch| branch.changes.last().map_or(0, |change| change.number);
            match others.min_by_key(|(_, branch)| first(branch)) {
                Some((at, _)) => {
                    let mut gone = vec![self.branches.swap_remove(at)];
                    while let Some(branch) = gone.pop() {
                        count -= branch.changes.len();
                        for change in branch.changes {
                            let from = |other: &mut Branch| other.from == change.number;
                            gone.extend(self.branches.extract_if(.., from));
                        }
                    }
                }
                None => {
                    self.base = self.undo.remove(0).number;
                    count -= 1;
                }
            }
        }
    }
    /// Make a branch of the changes that can be done again.
    fn set_aside(&mut self) {
        if !self.redo.is_empty() {
            let (from, changes) = (self.state(), std::mem::take(&mut self.redo));
            self.branches.push(Branch { from, changes });
        }
    }
    /// The ways that there are: where each starts, and its changes from there on.
    fn ways(&self) -> impl Iterator<Item = (usize, impl DoubleEndedIterator<Item = &Change>)> {
        let line = [
            (self.base, &self.undo[..], &[][..]),
            (self.state(), &[], &self.redo[..]),
        ];
        let branches = self
            .branches
            .iter()
            .map(|b| (b.from, &[][..], &b.changes[..]));
        line.into_iter()
            .chain(branches)
            .map(|(from, on, back): (usize, &[Change], &[Change])| {
                (from, on.iter().chain(back.iter().rev()))
            })
    }
    /// The state before each change, by the number of the change.
    fn parents(&self) -> Vec<usize> {
        let mut parents = vec![self.base; self.made + 1];
        for (from, changes) in self.ways() {
            let mut from = from;
            for change in changes {
                parents[change.number] = from;
                from = change.number;
            }
        }
        parents
    }
    /// The change with the value that is closest to one, and the lower one of two. A value
    /// of 0 is none. Back, that is the first of the changes up to the state of the text with
    /// that value, and otherwise the last one of the later changes.
    fn closest(&self, back: bool, to: u64, value: impl Fn(&Change) -> u64) -> Option<usize> {
        let state = self.state();
        self.ways()
            .flat_map(|(_, changes)| changes)
            .filter(|c| (c.number <= state) == back && value(c) != 0)
            .min_by_key(|c| {
                (
                    value(c).abs_diff(to),
                    value(c),
                    if back { 0 } else { !0 } ^ c.number,
                )
            })
            .map(|c| c.number)
    }
    /// The state that some time goes back to, or on to, and the change that is closest to
    /// that time. Measured: the time counts from the change that was undone or done again
    /// last. Back, the closest change is undone too.
    fn by_time(&self, back: bool, seconds: u64) -> Option<(usize, usize)> {
        if back && self.made == 0 {
            return Some((0, 0));
        }
        let from = self.moved.unwrap_or_else(now);
        let to = if back {
            from.saturating_sub(seconds)
        } else {
            from.saturating_add(seconds)
        };
        let found = self.closest(back, to, |change| change.time)?;
        let to = if back { self.parents()[found] } else { found };
        Some((to, found))
    }
    /// The state that was written some writes of the file before, or after.
    fn by_writes(&self, back: bool, count: usize) -> Option<usize> {
        let own = self.undo.last().map_or(0, |change| change.saved);
        let to = if !back {
            self.write.saturating_add(count)
        } else if own == self.write {
            self.write.saturating_sub(count)
        } else {
            // The last write is one of them where the text has changed since.
            (self.write + 1).saturating_sub(count)
        };
        if to == 0 {
            return Some(self.base);
        }
        if to > self.writes {
            return Some(self.made);
        }
        let mut changes = self.ways().flat_map(|(_, changes)| changes);
        if let Some(change) = changes.find(|change| change.saved == to) {
            return Some(change.number);
        }
        // Another write of the same text has taken its place.
        let found = self.closest(back, to as u64, |change| change.saved as u64)?;
        Some(if back { self.parents()[found] } else { found })
    }
    /// The branches that start from a state, the newest first.
    fn branches_at(&self, state: usize) -> Vec<&Branch> {
        let mut all: Vec<_> = self.branches.iter().filter(|b| b.from == state).collect();
        let first = |branch: &&Branch| branch.changes.last().map_or(0, |change| change.number);
        all.sort_by_key(|branch| std::cmp::Reverse(first(branch)));
        all
    }
    /// The entries of undotree() for some changes, each after the one before it. `beside` are
    /// the other branches from where the first one starts.
    fn entries(&self, changes: &[&Change], beside: Option<&[&Branch]>, depth: usize) -> Vec<Value> {
        let mut state = self.base;
        let one = |(at, change): (usize, &&Change)| {
            let own;
            let others = match beside {
                Some(others) if at == 0 => others,
                _ => {
                    own = self.branches_at(state);
                    &own[..]
                }
            };
            state = change.number;
            let mut items: Vec<(&str, Value)> = vec![
                ("seq", change.number.into()),
                ("time", Value::Number(change.time as i64)),
            ];
            let one = || Value::Number(1);
            items.extend((change.number == self.made).then(|| ("newhead", one())));
            let next = self.redo.last().map(|next| next.number);
            items.extend((next == Some(change.number)).then(|| ("curhead", one())));
            items.extend((change.saved != 0).then(|| ("save", change.saved.into())));
            // Local bound for how deep branches can be inside each other.
            if let Some((first, rest)) = others.split_first().filter(|_| depth < DEEPEST) {
                let changes: Vec<_> = first.changes.iter().rev().collect();
                let entries = self.entries(&changes, Some(rest), depth + 1);
                items.push(("alt", entries.into()));
            }
            dictionary(items)
        };
        changes.iter().enumerate().map(one).collect()
    }
    /// The numbers and the times of the changes without what they changed.
    fn outline(&self) -> Self {
        let bare = |all: &[Change]| -> Vec<Change> {
            let own = |change: &Change| Change {
                time: change.time,
                number: change.number,
                saved: change.saved,
                ..Change::default()
            };
            all.iter().map(own).collect()
        };
        let branch = |branch: &Branch| Branch {
            from: branch.from,
            changes: bare(&branch.changes),
        };
        Self {
            undo: bare(&self.undo),
            redo: bare(&self.redo),
            branches: self.branches.iter().map(branch).collect(),
            ..*self
        }
    }
    fn leaves(&self) -> Vec<Leaf> {
        let parents = self.parents();
        let mut inner = vec![false; parents.len()];
        let mut depths = vec![0; parents.len()];
        for (number, &parent) in parents.iter().enumerate().skip(self.base + 1) {
            inner[parent] = true;
            depths[number] = depths[parent] + 1;
        }
        let mut leaves: Vec<Leaf> = self
            .ways()
            .flat_map(|(_, changes)| changes)
            .filter(|change| !inner[change.number])
            .map(|change| Leaf {
                number: change.number,
                depth: depths[change.number],
                time: change.time,
                saved: change.saved,
            })
            .collect();
        leaves.sort_unstable_by_key(|leaf| leaf.number);
        leaves
    }
}

impl Change {
    /// Where to go once the change is turned around, when the cursor's place before it counts
    /// for each step. Measured: the first step goes to its first line, and a later one to a
    /// line that is further up, if it brought lines back. A step that reaches that place, or a
    /// line next to it, goes there.
    fn reached(&self, (line, col): (usize, usize)) -> (usize, Option<usize>) {
        // Each step has a first line and how many lines it brought. Lines that move come in
        // before they go.
        let mut steps: Vec<_> = Vec::with_capacity(self.edits.len());
        for edit in &self.edits {
            let (at, count) = (edit.at, edit.remove);
            match steps.last_mut() {
                Some(last @ &mut (from, 0)) if edit.moves && count > 0 => {
                    let (at, from) = match at <= from {
                        true => (at, from + count),
                        false => (at + count, from),
                    };
                    *last = (at, count);
                    steps.push((from, 0));
                }
                _ => steps.push((at, count)),
            }
        }
        let mut to = None;
        for (at, count) in steps {
            let row = at + 1;
            if to.is_some_and(|(to, _)| to <= row) {
                continue;
            }
            if row <= line + 1 && line <= row + count {
                to = Some((line, Some(col)));
            } else if to.is_none() || count > 0 {
                to = Some((row, None));
            }
        }
        to.unwrap_or((1, None))
    }
    /// How many lines came back, once the change is turned around. In a change of a few steps
    /// a line that came back and went again with a later step does not count.
    fn came_back(&self) -> usize {
        if !(2..=64).contains(&self.edits.len()) {
            return self.edits.iter().map(|edit| edit.remove).sum();
        }
        // Where the lines that came back are now, each with how many they are.
        let mut back: Vec<(usize, usize)> = Vec::new();
        for edit in &self.edits {
            let end = edit.at + edit.insert.len();
            let mut kept = vec![(edit.at, edit.remove)];
            for (at, count) in back {
                kept.push((at, count.min(edit.at.saturating_sub(at))));
                let past = end.saturating_sub(at).min(count);
                let after = (at + past + edit.remove).saturating_sub(edit.insert.len());
                kept.push((after, count - past));
            }
            back = kept;
            back.retain(|part| part.1 > 0);
        }
        back.iter().map(|part| part.1).sum()
    }
}

impl Buffer {
    pub(super) fn close(&mut self) {
        let change = std::mem::take(&mut self.pending);
        if std::mem::take(&mut self.history.joins) && self.history.redo.is_empty() {
            if let Some(last) = self.history.undo.last_mut() {
                last.edits.extend(change.edits);
                (last.saved, last.time) = (change.saved, now());
                return;
            }
        }
        self.history.add(change, self.levels.unwrap_or(1000));
    }
    /// :undojoin, which makes the next change a part of the last one.
    pub(crate) fn join_changes(&mut self) -> Result<()> {
        if !self.history.redo.is_empty() {
            return Err("E790: undojoin is not allowed after undo");
        }
        self.history.joins = self.pending.edits.is_empty();
        Ok(())
    }
    /// What undotree() says.
    pub(crate) fn tree(&self) -> Value {
        // Measured: what the command that runs has changed so far counts as a change.
        let own;
        let history = match self.pending.edits.is_empty() || self.history.joins {
            true => &self.history,
            false => {
                let mut outline = self.history.outline();
                outline.add(Change::default(), self.levels.unwrap_or(1000));
                own = outline;
                &own
            }
        };
        let main = history.undo.iter().chain(history.redo.iter().rev());
        let main: Vec<_> = main.collect();
        let time = history.undo.last().map_or(0, |change| change.time);
        let synced = usize::from(self.pending.edits.is_empty());
        dictionary([
            ("seq_last", history.made.into()),
            ("seq_cur", history.state().into()),
            (
                "time_cur",
                Value::Number(history.moved.unwrap_or(time) as i64),
            ),
            ("save_last", history.writes.into()),
            ("save_cur", history.write.into()),
            ("synced", synced.into()),
            ("entries", history.entries(&main, None, 0).into()),
        ])
    }
    /// What undo needs to go back to this text after the file is read again, if the text has
    /// not too many lines. Below 0 there is no limit. Vim's reference manual, undoreload.
    pub(crate) fn past(&mut self, most: isize) -> Option<Past> {
        self.end_loan();
        // What a script changed before is a change of its own.
        self.settle();
        usize::try_from(most)
            .map_or(true, |most| self.len() <= most)
            .then(|| Past {
                text: self.lines.iter().cloned().collect(),
                dot: self.dot,
                version: self.version,
                partial: self.partial,
                lossy: self.lossy,
                history: std::mem::take(&mut self.history),
            })
    }
    /// Make reading this text one change of the text before, where the cursor had a place.
    pub(crate) fn follow(&mut self, past: Past, place: Option<(usize, usize)>) {
        // Measured: undoing it goes to the first line that is another, and if there is none to
        // where the cursor was.
        let pairs = self.lines.iter().zip(&past.text);
        let same = pairs.take_while(|(new, old)| new.text == old.text).count();
        let last = self.len().min(past.text.len());
        let row = (same + 1).min(last).max(1);
        let place = place.filter(|_| same == self.len().max(past.text.len()));
        self.alter();
        self.saved();
        self.history = past.history;
        self.pending = Change {
            whole: true,
            place: place.or(Some((row, 0))),
            dot: past.dot,
            version: past.version,
            partial: past.partial,
            lossy: past.lossy,
            edits: vec![Edit {
                at: 0,
                remove: self.len(),
                moves: false,
                insert: past.text,
            }],
            ..Change::default()
        };
        self.close();
    }
    /// The file has the text now.
    pub(crate) fn written(&mut self) {
        self.saved();
        self.lossy = false;
        let history = &mut self.history;
        history.writes += 1;
        history.write = history.writes;
        if !self.pending.edits.is_empty() {
            self.pending.saved = history.writes;
        } else if let Some(change) = history.undo.last_mut() {
            change.saved = history.writes;
        }
    }
    /// Undo what a global command of ed did so far, which started on line `dot`, or go back to
    /// the other side of an undo. Returns the side that was left.
    pub(crate) fn flip(&mut self, side: Option<Side>, dot: Option<usize>) -> Result<Side> {
        let dot = dot.filter(|_| side.is_some() || !self.pending.edits.is_empty());
        let dot = dot.ok_or(OLDEST)?;
        let left = Side {
            text: self.lines.clone(),
            dot: self.dot,
            version: self.version,
            partial: self.partial,
        };
        if let Some(side) = side {
            self.pending = Change::default();
            let mut old = std::mem::replace(&mut self.lines, side.text);
            self.lines.inherit(&mut old);
            self.dot = side.dot;
            self.version = side.version;
            self.ticks += 1;
            self.partial = side.partial;
        } else {
            self.pending.dot = dot;
            self.undo()?;
            self.forget_changes();
        }
        Ok(left)
    }
    /// End a global command of ed that started on line `dot`. Undoing it goes back to there,
    /// or if it undid something itself, to the other side of that. Without a line there is no
    /// way back.
    pub(crate) fn end_global(&mut self, side: Option<Side>, dot: Option<usize>) {
        if let Some(side) = side {
            self.pending = Change {
                dot: side.dot,
                version: side.version,
                partial: side.partial,
                edits: vec![Edit {
                    at: 0,
                    remove: self.len(),
                    moves: false,
                    insert: side.text.iter().cloned().collect(),
                }],
                ..Change::default()
            };
        } else if let Some(dot) = dot.filter(|_| !self.pending.edits.is_empty()) {
            self.pending.dot = dot;
        } else {
            self.pending = Change::default();
        }
    }
    /// Drop the history, which starts with the file and not before it.
    pub(crate) fn forget_changes(&mut self) {
        self.history = History::default();
    }
    /// How many changes were ever undone or done again.
    pub fn undone(&self) -> usize {
        self.history.reversed
    }
    /// A number that each change, each undo, and each redo makes another one.
    pub fn steps(&self) -> usize {
        self.history.made + self.history.reversed
    }
    /// How many changes were ever made.
    pub fn made(&self) -> usize {
        self.history.made
    }
    /// The change to undo next.
    pub(super) fn last_change(&self) -> Option<&Change> {
        self.history.undo.last()
    }
    pub(crate) fn state(&self) -> usize {
        match self.pending.edits.is_empty() || self.history.joins {
            true => self.history.state(),
            false => self.history.made + 1,
        }
    }
    /// Whether a change is still there.
    pub(crate) fn has_change(&self, number: usize) -> bool {
        number > self.history.base && self.nearest(number, true) == number
    }
    /// The state itself if there is a way to it, or the next one back or on that has one.
    pub(crate) fn nearest(&self, state: usize, back: bool) -> usize {
        let changes = || self.history.ways().flat_map(|(_, changes)| changes);
        let numbers = changes().map(|change| change.number);
        let base = self.history.base;
        match back {
            true => numbers.filter(|&n| n <= state).max().unwrap_or(base),
            false => numbers.filter(|&n| n >= state).min().unwrap_or(state),
        }
    }
    /// The option undolevels as 0: an undo takes back the undo before it.
    pub(crate) fn turns(&self) -> bool {
        self.levels == Some(0) && !self.history.redo.is_empty()
    }
    /// What a message names where nothing is undone: whether that comes after the text, and
    /// the number and the time of a change.
    pub(crate) fn beside(&self) -> (bool, usize, u64) {
        let history = &self.history;
        match (history.undo.last(), history.redo.last()) {
            (None, Some(next)) => (true, next.number, next.time),
            (last, next) => {
                let (number, time) = last.map_or((0, 0), |c| (c.number, c.time));
                (next.is_none(), number, time)
            }
        }
    }
    pub(crate) fn leaves(&self) -> Vec<Leaf> {
        self.history.leaves()
    }
    pub(crate) fn state_by_time(&self, back: bool, seconds: u64) -> Option<(usize, usize)> {
        self.history.by_time(back, seconds)
    }
    pub(crate) fn time_of(&self, number: usize) -> u64 {
        let mut changes = self.history.ways().flat_map(|(_, changes)| changes);
        let change = changes.find(|change| change.number == number);
        change.map_or(0, |change| change.time)
    }
    pub(crate) fn state_by_writes(&self, back: bool, count: usize) -> Option<usize> {
        self.history.by_writes(back, count)
    }
    /// Undo some changes, or redo them, as far as there are any on the way.
    pub(crate) fn travel(&mut self, steps: isize) -> Result<Travel> {
        let mut done = None;
        if self.levels == Some(0) && steps > 0 {
            return Err(NEWEST);
        }
        for _ in 0..steps.unsigned_abs() {
            let back = steps < 0 && !self.turns();
            if !self.walk(back, &mut done) {
                break;
            }
        }
        let none = if steps < 0 { OLDEST } else { NEWEST };
        let mut done = self.arrive(done).ok_or(none)?;
        done.back = steps < 0;
        Ok(done)
    }
    /// Go to a state that there is, over the one where its branch starts.
    pub(crate) fn go_to_state(&mut self, state: usize) -> Option<Travel> {
        let find = |changes: &[Change], state: usize| {
            // The numbers of a way back fall.
            changes
                .binary_search_by(|change| state.cmp(&change.number))
                .is_ok()
        };
        let base = self.history.base;
        let mut way = vec![];
        let mut next = state.max(base);
        let mut first = loop {
            let line = &self.history.undo;
            let past = line.binary_search_by_key(&next, |change| change.number);
            if next == base || past.is_ok() || find(&self.history.redo, next) {
                break next;
            }
            let mut branches = self.history.branches.iter();
            let from = branches.find(|branch| find(&branch.changes, next))?.from;
            way.push(next);
            next = from;
        };
        let mut done = None;
        loop {
            while self.state() != first {
                let back = first < self.state();
                if !self.walk(back, &mut done) {
                    // The next branch is for another text than this one.
                    return self.arrive(done);
                }
            }
            let Some(next) = way.pop() else {
                break;
            };
            let branches = &mut self.history.branches;
            let at = branches.iter().position(|b| find(&b.changes, next));
            let branch = at.map(|at| branches.swap_remove(at));
            self.history.set_aside();
            self.history.redo = branch.map_or(vec![], |branch| branch.changes);
            first = next;
        }
        self.arrive(done)
    }
    /// Undo one change, or redo it, and add that to what was done. Returns whether there was
    /// one.
    fn walk(&mut self, back: bool, done: &mut Option<Travel>) -> bool {
        self.end_loan();
        self.settle();
        let Ok(place) = (if back { self.back() } else { self.forward() }) else {
            return false;
        };
        let history = &self.history;
        let Some(change) = (if back { &history.redo } else { &history.undo }).last() else {
            return false;
        };
        // The lines that moved count once, and not again where they were.
        let removed = change.came_back();
        *done = Some(Travel {
            place,
            lines: done.as_ref().map_or(0, |done| done.lines) + removed.max(1),
            back,
            number: change.number,
            time: change.time,
        });
        true
    }
    /// Set the marks [ and ] to the lines of the last change.
    fn arrive(&mut self, done: Option<Travel>) -> Option<Travel> {
        let history = &self.history;
        let way = match &done {
            Some(done) if done.back => &history.redo,
            _ => &history.undo,
        };
        let ends = way.last().filter(|_| done.is_some()).map(|change| {
            let first = change.edits.iter().map(|e| e.at + 1).min().unwrap_or(1);
            let last = change.edits.iter().map(|e| e.at + e.remove).max();
            [(first, 0), (last.unwrap_or(1).max(first), 0)]
        });
        self.mark_span(ends);
        done
    }
    fn reverse(&mut self, mut change: Change) -> Change {
        self.history.joins = false;
        std::mem::swap(&mut self.dot, &mut change.dot);
        std::mem::swap(&mut self.version, &mut change.version);
        self.ticks += 1;
        std::mem::swap(&mut self.partial, &mut change.partial);
        std::mem::swap(&mut self.lossy, &mut change.lossy);
        if let Some(ends) = &mut change.selection {
            let now = b"<>".map(|key| self.mark_of(key));
            for (key, end) in b"<>".iter().zip(std::mem::replace(ends, now)) {
                self.put_mark(*key, end);
            }
        }
        change.edits.reverse();
        for e in &mut change.edits {
            let count = e.insert.len();
            let insert = std::mem::take(&mut e.insert);
            e.insert = self.lines.splice(e.at..e.at + e.remove, insert);
            if self.has_properties() {
                self.seam(e.at, true);
                self.seam(e.at + count, true);
            }
            self.miss(e.at, count, &e.insert);
            e.remove = count;
            if !self.heirs.is_empty() {
                self.keep_places(e.at, count, &e.insert);
            }
        }
        // Undoing and doing again are changes too for the mark . and the change list.
        if let Some(edit) = change.edits.last() {
            let _ = self.mark(b'.', (edit.at + 1).min(self.len()), 0);
        }
        self.history.reversed += 1;
        self.history.moved = Some(change.time);
        change
    }
    /// Where to go after a change is undone or done again: to where the cursor was before
    /// it, if that is the first line that it reached or the one above, and otherwise to
    /// that first line.
    fn first_changed(change: &Change) -> (usize, Option<usize>) {
        if let Some(place) = change.place.filter(|_| change.exact) {
            return change.reached(place);
        }
        let row = change.edits.iter().map(|e| e.at + 1).min().unwrap_or(1);
        match change.place {
            Some((0, col)) => (row, Some(col)),
            Some((line, col)) if change.whole => (line, Some(col)),
            Some((line, col)) if line == row || line + 1 == row => (line, Some(col)),
            _ => (row, None),
        }
    }
    pub fn undo(&mut self) -> Result<(usize, Option<usize>)> {
        self.end_loan();
        self.settle();
        match self.turns() {
            true => self.forward(),
            false => self.back(),
        }
    }
    fn back(&mut self) -> Result<(usize, Option<usize>)> {
        let change = self.history.undo.pop().ok_or(OLDEST)?;
        let mut inverse = self.reverse(change);
        let place = Self::first_changed(&inverse);
        inverse.text = inverse.place.is_none().then(|| {
            let line = self.line(place.0.min(self.len()));
            let text = line.into_iter().flatten();
            text.take_while(|b| matches!(b, b' ' | b'\t')).count()
        });
        if inverse.saved != 0 {
            self.history.write = inverse.saved - 1;
        }
        self.history.redo.push(inverse);
        Ok(place)
    }
    pub fn redo(&mut self) -> Result<(usize, Option<usize>)> {
        self.end_loan();
        self.settle();
        // Measured: only another undo takes the undo back then.
        if self.levels == Some(0) {
            return Err(NEWEST);
        }
        self.forward()
    }
    fn forward(&mut self) -> Result<(usize, Option<usize>)> {
        let change = self.history.redo.pop().ok_or(NEWEST)?;
        let inverse = self.reverse(change);
        let (row, col) = Self::first_changed(&inverse);
        let place = (row, col.or(inverse.text));
        if inverse.saved != 0 {
            self.history.write = inverse.saved;
        }
        self.history.undo.push(inverse);
        Ok(place)
    }
}
