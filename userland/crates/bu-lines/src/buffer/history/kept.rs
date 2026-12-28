//! The history as bytes, for the option undofile.
//
// A number is in groups of 7 bits, the lowest first, each but the last with the top bit set.
// First come the lines that stay the same line when a change is undone: how many there are,
// and for each its row in the text, or 0. Then the version of the text, and the fields of
// History and of its changes in their order.
use super::{Branch, Buffer, Change, Edit, History, Line};
use std::collections::HashMap;

/// More changes than anybody makes.
const MOST: usize = 1 << 24;

fn put(out: &mut Vec<u8>, mut number: usize) {
    while number > 127 {
        out.push(number as u8 | 128);
        number >>= 7;
    }
    out.push(number as u8);
}

struct Reader<'a>(&'a [u8]);
impl<'a> Reader<'a> {
    fn number(&mut self) -> Option<usize> {
        let (mut number, mut shift) = (0, 0);
        loop {
            let (&b, rest) = self.0.split_first()?;
            self.0 = rest;
            let part = usize::from(b & 127).checked_shl(shift)?;
            if part >> shift != usize::from(b & 127) {
                return None;
            }
            number |= part;
            shift += 7;
            if b < 128 {
                return Some(number);
            }
        }
    }
    fn bytes(&mut self, count: usize) -> Option<&'a [u8]> {
        let (taken, rest) = self.0.split_at_checked(count)?;
        self.0 = rest;
        Some(taken)
    }
    fn many<T>(&mut self, mut each: impl FnMut(&mut Self) -> Option<T>) -> Option<Vec<T>> {
        (0..self.number()?).map(|_| each(self)).collect()
    }
}

/// The numbers that lines have in the bytes, by what identifies them in the text.
type Numbers = HashMap<u64, usize>;

fn write_changes(out: &mut Vec<u8>, changes: &[Change], lines: &Numbers) {
    put(out, changes.len());
    for change in changes {
        let place = change.place.map_or((0, 0), |(row, col)| (row + 1, col));
        let flags = [change.exact, change.partial, change.lossy, change.whole];
        let flags = flags
            .iter()
            .rev()
            .fold(0, |all, &on| all * 2 + usize::from(on));
        for number in [
            flags,
            change.dot,
            place.0,
            place.1,
            change.text.map_or(0, |text| text + 1),
            change.version as usize,
            change.time as usize,
            change.number,
            change.saved,
            change.edits.len(),
        ] {
            put(out, number);
        }
        for edit in &change.edits {
            put(out, edit.at);
            put(out, edit.remove);
            put(out, usize::from(edit.moves));
            put(out, edit.insert.len());
            for line in &edit.insert {
                put(out, lines[&line.id]);
                put(out, line.text.len());
                out.extend_from_slice(&line.text);
            }
        }
    }
}

fn read_change(data: &mut Reader, version: impl Fn(usize) -> u64, ids: &[u64]) -> Option<Change> {
    let flags = data.number()?;
    let mut change = Change {
        exact: flags & 1 != 0,
        partial: flags & 2 != 0,
        lossy: flags & 4 != 0,
        whole: flags & 8 != 0,
        dot: data.number()?,
        ..Change::default()
    };
    let place = (data.number()?, data.number()?);
    change.place = place.0.checked_sub(1).map(|row| (row, place.1));
    change.text = data.number()?.checked_sub(1);
    change.version = version(data.number()?);
    change.time = data.number()? as u64;
    change.number = data.number()?;
    change.saved = data.number()?;
    change.edits = data.many(|data| {
        Some(Edit {
            at: data.number()?,
            remove: data.number()?,
            moves: data.number()? != 0,
            insert: data.many(|data| {
                let id = *ids.get(data.number()?)?;
                let length = data.number()?;
                let text = data.bytes(length)?.into();
                Some(Line { id, text })
            })?,
        })
    })?;
    Some(change)
}

impl History {
    /// Whether each change fits a text of some lines, and the numbers are those of a history.
    /// A file can have anything in it.
    fn fits(&self, lines: usize) -> bool {
        // How many lines a text has after the edits of a change, which are turned around.
        let turned = |lines: usize, change: &Change| {
            change.edits.iter().rev().try_fold(lines, |lines, edit| {
                let end = edit.at.checked_add(edit.remove)?;
                (end <= lines).then(|| lines - edit.remove + edit.insert.len())
            })
        };
        if [self.made, self.writes, self.write]
            .iter()
            .any(|&n| n > MOST)
            || self
                .ways()
                .flat_map(|(_, changes)| changes)
                .any(|change| change.saved > self.writes)
        {
            return false;
        }
        let mut sizes = HashMap::new();
        sizes.insert(self.state(), lines);
        let mut now = Some(lines);
        for (at, change) in self.undo.iter().enumerate().rev() {
            let before = at
                .checked_sub(1)
                .map_or(self.base, |at| self.undo[at].number);
            now = now.and_then(|lines| turned(lines, change));
            let Some(lines) = now.filter(|_| before < change.number && change.number <= self.made)
            else {
                return false;
            };
            sizes.insert(before, lines);
        }
        let mut on = |mut from: usize, changes: &[Change]| {
            changes.iter().rev().all(|change| {
                let lines = sizes.get(&from).and_then(|&lines| turned(lines, change));
                let free = from < change.number && change.number <= self.made;
                let Some(lines) = lines.filter(|_| free && !sizes.contains_key(&change.number))
                else {
                    return false;
                };
                sizes.insert(change.number, lines);
                from = change.number;
                true
            })
        };
        // A branch starts from a lower number than it has, so this order has each start first.
        let mut branches: Vec<_> = self.branches.iter().collect();
        branches.sort_unstable_by_key(|branch| branch.from);
        on(self.state(), &self.redo) && branches.iter().all(|b| on(b.from, &b.changes))
    }
}

impl Buffer {
    /// The changes of the text, if there are any, for `with_changes`.
    pub(crate) fn kept_changes(&mut self) -> Option<Vec<u8>> {
        self.end_loan();
        self.settle();
        let history = &self.history;
        let ways = || history.ways().flat_map(|(_, changes)| changes);
        ways().next()?;
        let mut lines = Numbers::new();
        for line in ways().flat_map(|c| &c.edits).flat_map(|e| &e.insert) {
            let next = lines.len();
            lines.entry(line.id).or_insert(next);
        }
        let mut rows = vec![0; lines.len()];
        for (row, line) in self.lines.iter().enumerate() {
            if let Some(&number) = lines.get(&line.id) {
                rows[number] = row + 1;
            }
        }
        let mut out = Vec::new();
        put(&mut out, rows.len());
        rows.iter().for_each(|&row| put(&mut out, row));
        put(&mut out, self.version as usize);
        write_changes(&mut out, &history.undo, &lines);
        write_changes(&mut out, &history.redo, &lines);
        put(&mut out, history.branches.len());
        for branch in &history.branches {
            put(&mut out, branch.from);
            write_changes(&mut out, &branch.changes, &lines);
        }
        for number in [history.base, history.made, history.writes, history.write] {
            put(&mut out, number);
        }
        Some(out)
    }
    /// Take the changes that the same text had. Returns whether they could be read.
    pub(crate) fn with_changes(&mut self, data: &[u8]) -> bool {
        self.end_loan();
        let mut data = Reader(data);
        let Some(history) = self.read_history(&mut data) else {
            return false;
        };
        let fits = data.0.is_empty() && history.fits(self.lines.len());
        if fits {
            self.history = history;
        }
        fits
    }
    fn read_history(&mut self, data: &mut Reader) -> Option<History> {
        let rows = data.many(Reader::number)?;
        let mut ids = Vec::with_capacity(rows.len());
        for row in rows {
            self.clock += 1;
            ids.push(match row {
                0 => self.clock,
                row => self.lines.get(row - 1)?.id,
            });
        }
        // The versions of the texts before the changes get numbers that are not in use here.
        let (now, clock, current) = (self.version, self.clock, data.number()?);
        let top = std::cell::Cell::new(clock);
        let version = |number: usize| {
            if number == current {
                return now;
            }
            let number = clock + number.min(1 << 40) as u64 + 1;
            top.set(top.get().max(number));
            number
        };
        let changes = |data: &mut Reader| data.many(|data| read_change(data, version, &ids));
        let history = History {
            undo: changes(data)?,
            redo: changes(data)?,
            branches: data.many(|data| {
                Some(Branch {
                    from: data.number()?,
                    changes: changes(data)?,
                })
            })?,
            base: data.number()?,
            made: data.number()?,
            writes: data.number()?,
            write: data.number()?,
            ..History::default()
        };
        self.clock = top.get();
        Some(history)
    }
}
