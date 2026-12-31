//! The lines of a text, in blocks, so that a line that comes or goes moves only those of its
//! block, and not all the lines after it.
use super::{
    folds::Folds,
    heard::{first_other, Heard},
    hunks::Hunks,
    Line,
};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    ops,
};

/// How many lines a block has when it is made, and the most that it can have.
const USUAL: usize = 128;
const MOST: usize = 2 * USUAL;

#[derive(Clone, Default)]
pub(crate) struct Lines {
    /// None of them is empty.
    blocks: Vec<Vec<Line>>,
    /// How many lines the blocks have, as a Fenwick tree: the entry of block n, counted from 1, is
    /// for it and those before it, as many blocks as the lowest bit of n says. So the block of
    /// a row is found, and an edit is counted, in a few steps, wherever the one before it was.
    /// It ends early when blocks came or went, and grows again as far as something looks.
    sizes: RefCell<Vec<usize>>,
    len: usize,
    /// How many lines and bytes there are before a block, for as many of the first blocks as
    /// something asked for since an edit. An edit takes away those of the blocks after it.
    starts: RefCell<Vec<(usize, usize)>>,
    /// The block that was looked at last, where most looks go, and its first row, from 0.
    last: Cell<(usize, usize)>,
    /// What is another text than in the file, and than in the copy for -r.
    pub since_file: Hunks,
    pub since_copy: Hunks,
    /// And than when its colors were looked up.
    pub since_painted: RefCell<Hunks>,
    /// The folds of each window that shows the text, or that did last. They go with the lines.
    pub folds: Vec<Folds>,
    /// Rows that lists outside of the text name: each one as they have it, and where it is now.
    anchors: Vec<(usize, usize)>,
    moved: bool,
    /// What changed, if a script listens.
    pub heard: Option<Heard>,
    /// The lines that go away do so one after the other, as with :g.
    pub singly: bool,
}

/// Lines went away at a row, counted from 0, and others came there. What names a line after
/// them goes with it. Measured: a line that is gone leaves its number to what named it.
/// So does one after the last line, `len` before that.
fn shift(anchors: &mut [(usize, usize)], [row, gone, come]: [usize; 3], len: usize) -> bool {
    let after = |now: &usize| *now > row + gone && *now <= len;
    let mut any = false;
    for (_, now) in anchors.iter_mut().filter(|(_, now)| after(now)) {
        *now = *now - gone + come;
        any = true;
    }
    any
}

impl Lines {
    /// Follow some rows, counted from 1, as well as those that are followed already.
    pub fn follow(&mut self, rows: Vec<usize>) {
        let rows = rows.into_iter().map(|row| (row, row));
        if rows.len() < 8 {
            // A script places many signs one at a time.
            for row in rows {
                if let Err(at) = self.anchors.binary_search(&row) {
                    self.anchors.insert(at, row);
                }
            }
            return;
        }
        self.anchors.extend(rows);
        self.anchors.sort_unstable();
        self.anchors.dedup();
    }
    /// Where the rows are that are somewhere else now. They are followed from there on.
    pub fn followed(&mut self) -> HashMap<usize, usize> {
        if !std::mem::take(&mut self.moved) {
            return HashMap::new();
        }
        let moved = self.anchors.iter().filter(|(was, now)| was != now);
        let moved = moved.copied().collect();
        self.anchors.iter_mut().for_each(|(was, now)| *was = *now);
        self.anchors.sort_unstable();
        self.anchors.dedup();
        moved
    }
    /// Take the rows that lists follow over from the text that this one takes the place of.
    pub fn inherit(&mut self, old: &mut Self) {
        self.anchors = std::mem::take(&mut old.anchors);
        self.moved = old.moved;
        // Measured: nobody is told of a text that is read.
        self.heard = old.heard.take().map(|_| Heard::default());
    }
    /// A block of lines goes to another place, whose row counts without it.
    pub fn lift(&mut self, at: usize, count: usize, to: usize) -> Vec<(usize, usize)> {
        let mut own = Vec::new();
        self.anchors.retain(|&(was, now)| {
            let inside = now > at && now <= at + count;
            own.extend(inside.then(|| (was, now - at + to)));
            !inside
        });
        self.moved |= !own.is_empty();
        own
    }
    pub fn drop_in(&mut self, own: Vec<(usize, usize)>) {
        self.anchors.extend(own);
        self.anchors.sort_unstable();
    }
    pub fn len(&self) -> usize {
        self.len
    }
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
    /// The block that has a row, and the row in it. The row after the last one is in the last
    /// block.
    fn find(&self, row: usize) -> (usize, usize) {
        let (mut block, mut start) = self.last.get();
        for _ in 0..2 {
            let Some(lines) = self.blocks.get(block) else {
                break;
            };
            let end = start + lines.len();
            if row >= start && (row < end || block + 1 == self.blocks.len()) {
                self.last.set((block, start));
                return (block, row - start);
            }
            (block, start) = (block + 1, end);
        }
        let count = self.blocks.len();
        let mut sizes = self.sizes.borrow_mut();
        if sizes.len() < count {
            self.count_to(&mut sizes, row);
        }
        (block, start) = (0, 0);
        let mut step = (count + 1).next_power_of_two() / 2;
        while step > 0 {
            if let Some(&lines) = sizes.get(block + step - 1) {
                if start + lines <= row {
                    (block, start) = (block + step, start + lines);
                }
            }
            step /= 2;
        }
        if block > 0 && block == count {
            block -= 1;
            start -= self.blocks[block].len();
        }
        self.last.set((block, start));
        (block, row - start)
    }
    pub fn get(&self, row: usize) -> Option<&Line> {
        if row >= self.len {
            return None;
        }
        let (block, at) = self.find(row);
        self.blocks[block].get(at)
    }
    pub fn last(&self) -> Option<&Line> {
        self.blocks.last()?.last()
    }
    pub fn iter(&self) -> impl Iterator<Item = &Line> {
        self.blocks.iter().flatten()
    }
    /// The lines of some rows, which have to be there.
    pub fn range(&self, rows: ops::Range<usize>) -> impl Iterator<Item = &Line> {
        assert!(rows.start <= rows.end && rows.end <= self.len);
        let (block, at) = self.find(rows.start);
        let blocks = self.blocks[block.min(self.blocks.len())..].iter();
        blocks.flatten().skip(at).take(rows.len())
    }

    /// Sum up the blocks before the first one for which something holds.
    fn sum_until(&self, holds: impl Fn(&(usize, usize)) -> bool) {
        let mut starts = self.starts.borrow_mut();
        let mut last = starts.last().copied().unwrap_or_default();
        if starts.is_empty() {
            starts.push(last);
        }
        while let Some(block) = self.blocks.get(starts.len() - 1).filter(|_| !holds(&last)) {
            last.0 += block.len();
            last.1 += block.iter().map(|line| line.text.len()).sum::<usize>();
            starts.push(last);
        }
    }
    /// How many bytes the lines before a row have, where each one ends with `end` more.
    pub fn bytes_before(&self, row: usize, end: usize) -> usize {
        let row = row.min(self.len);
        let (block, at) = self.find(row);
        let first = row - at;
        self.sum_until(|start| start.0 >= first);
        let before = self.starts.borrow().get(block).map_or(0, |start| start.1);
        let here = self.blocks.get(block).map_or(&[][..], |lines| &lines[..at]);
        before + here.iter().map(|line| line.text.len()).sum::<usize>() + row * end
    }
    /// The row that has a byte, counted from 0 as the row is, and which one it is there.
    pub fn at_byte(&self, byte: usize, end: usize) -> Option<(usize, usize)> {
        let past = |start: &(usize, usize)| start.1 + start.0 * end > byte;
        self.sum_until(past);
        let starts = self.starts.borrow();
        let block = starts.partition_point(|start| !past(start)) - 1;
        let (mut row, before) = starts[block];
        let mut left = byte - before - row * end;
        for line in self.blocks.get(block)? {
            let size = line.text.len() + end;
            if left < size {
                return Some((row, left));
            }
            (row, left) = (row + 1, left - size);
        }
        None
    }

    /// Put lines in the place of others, and return those. As Vec::splice.
    pub fn splice(&mut self, rows: ops::Range<usize>, insert: Vec<Line>) -> Vec<Line> {
        self.note(rows.start, rows.len(), insert.len());
        let (at, new) = (rows.start, insert.len());
        let old = self.exchange(rows, insert);
        if self.heard.is_some() {
            let col = match old.len() == 1 && new == 1 {
                true => first_other(&old[0].text, &self[at].text),
                false => 0,
            };
            if let Some(heard) = &mut self.heard {
                heard.add(at, old.len(), new, col);
            }
        }
        if !self.folds.is_empty() || !self.anchors.is_empty() && old.len() != new {
            self.move_folds(at, &old, new);
        }
        old
    }
    /// Lines came in the place of others. One that has the identity of another is that line with
    /// another text.
    fn move_folds(&mut self, at: usize, old: &[Line], new: usize) {
        let mut before = self.len + old.len() - new;
        if old.is_empty() {
            for folds in &mut self.folds {
                folds.insert(at, new);
                folds.change(at..at + new);
            }
            self.moved |= shift(&mut self.anchors, [at, 0, new], before);
            return;
        }
        let ids: Vec<_> = self.range(at..at + new).map(|line| line.id).collect();
        let mut folds = std::mem::take(&mut self.folds);
        let same = |(old, id): (&Line, &u64)| old.id == *id;
        if old.len() == new && old.iter().zip(&ids).all(same) {
            for folds in &mut folds {
                folds.change(at..at + new);
            }
            self.folds = folds;
            return;
        }
        let known: HashMap<u64, usize> = ids.iter().enumerate().map(|(n, id)| (*id, n)).collect();
        // How many of the lines that are here now have their place already.
        let (mut done, mut gone) = (0, 0);
        let mut turn = |row: usize, gone: usize, come: usize| {
            if self.singly && gone > 1 {
                // Each one leaves the number of the first of them.
                let within = self
                    .anchors
                    .iter_mut()
                    .filter(|(_, now)| (row + 2..=row + gone).contains(now));
                for (_, now) in within {
                    (*now, self.moved) = (row + 1, true);
                }
            }
            self.moved |= gone != come && shift(&mut self.anchors, [row, gone, come], before);
            before = before - gone + come;
            for folds in &mut folds {
                if gone > 0 {
                    folds.remove(row..row + gone);
                }
                if come > 0 {
                    folds.insert(row, come);
                }
            }
        };
        for line in old {
            match known.get(&line.id).filter(|&&n| n >= done) {
                Some(&n) => {
                    turn(at + done, gone, n - done);
                    (done, gone) = (n + 1, 0);
                }
                None => gone += 1,
            }
        }
        turn(at + done, gone, new - done);
        for folds in &mut folds {
            folds.change(at..at + new);
        }
        self.folds = folds;
    }
    /// The same, but the text counts as the one that it was.
    pub fn exchange(&mut self, rows: ops::Range<usize>, insert: Vec<Line>) -> Vec<Line> {
        assert!(rows.start <= rows.end && rows.end <= self.len);
        let (gone, new) = (rows.len(), insert.len());
        let (first, at) = self.find(rows.start);
        self.len = self.len - gone + new;
        if let Some(block) = self.blocks.get_mut(first) {
            let left = block.len() - gone.min(block.len());
            if at + gone <= block.len() && (1..=MOST).contains(&(left + new)) {
                let old = block.splice(at..at + gone, insert).collect();
                self.starts.get_mut().truncate(first + 1);
                if gone != new {
                    self.resize(first, new as isize - gone as isize);
                    self.join(first);
                }
                return old;
            }
        }
        let mut old = Vec::with_capacity(gone);
        let mut lines = Vec::new();
        let mut next = first;
        while let Some(block) = self.blocks.get_mut(next) {
            // The lines before the first one that goes stay, and so do those after the last.
            let from = if next == first { at } else { 0 };
            let to = (from + gone - old.len()).min(block.len());
            let mut block = std::mem::take(block);
            let after = block.split_off(to);
            old.extend(block.drain(from..));
            next += 1;
            if next == first + 1 {
                lines = block;
                lines.reserve(new + after.len());
            }
            if old.len() == gone {
                lines.extend(insert);
                lines.extend(after);
                self.put(first..next, lines);
                return old;
            }
        }
        // There was no line at all.
        self.put(0..0, insert);
        old
    }
    /// Some rows are others than in the file and in the copy.
    pub fn note(&mut self, at: usize, gone: usize, new: usize) {
        self.since_file.note(at, gone, new);
        self.since_copy.note(at, gone, new);
        self.since_painted.get_mut().note(at, gone, new);
    }
    /// Put lines in the place of some blocks.
    fn put(&mut self, blocks: ops::Range<usize>, lines: Vec<Line>) {
        let count = (lines.len() / USUAL).max(usize::from(!lines.is_empty()));
        let size = lines.len().div_ceil(count.max(1));
        let first = blocks.start;
        let mut lines = lines.into_iter();
        let new = (0..count).map(|_| lines.by_ref().take(size).collect());
        self.blocks.splice(blocks, new);
        self.count(first);
    }
    /// Make one block of two that have few lines.
    fn join(&mut self, at: usize) {
        for at in [at, at.saturating_sub(1)] {
            let sizes = [at, at + 1].map(|at| self.blocks.get(at).map_or(MOST, Vec::len));
            if sizes[0] + sizes[1] <= USUAL {
                let next = self.blocks.remove(at + 1);
                self.blocks[at].extend(next);
                self.count(at);
            }
        }
    }
    /// Lines came to a block, the one that was looked at last, or went away.
    fn resize(&mut self, block: usize, lines: isize) {
        let mut at = block + 1;
        let sizes = self.sizes.get_mut();
        while let Some(size) = sizes.get_mut(at - 1) {
            *size = size.wrapping_add_signed(lines);
            at += at & at.wrapping_neg();
        }
    }
    /// Forget the sums from a block on, because blocks came or went.
    fn count(&mut self, block: usize) {
        self.last.set((0, 0));
        self.starts.get_mut().truncate(block + 1);
        self.sizes.get_mut().truncate(block);
    }
    /// Count the lines of more blocks, up to the one that has a row.
    fn count_to(&self, sizes: &mut Vec<usize>, row: usize) {
        let mut rows = 0;
        let mut before = sizes.len();
        while before > 0 {
            rows += sizes[before - 1];
            before &= before - 1;
        }
        for (at, block) in self.blocks.iter().enumerate().skip(sizes.len()) {
            if rows > row {
                break;
            }
            rows += block.len();
            let mut size = block.len();
            let (mut before, first) = (at, (at + 1) & at);
            while before > first {
                size += sizes[before - 1];
                before &= before - 1;
            }
            sizes.push(size);
        }
    }
}

impl FromIterator<Line> for Lines {
    fn from_iter<T: IntoIterator<Item = Line>>(lines: T) -> Self {
        let mut all = Self::default();
        let mut lines = lines.into_iter();
        loop {
            let mut block = Vec::with_capacity(USUAL);
            block.extend(lines.by_ref().take(USUAL));
            if block.is_empty() {
                all.count(0);
                return all;
            }
            all.len += block.len();
            all.blocks.push(block);
        }
    }
}
impl ops::Index<usize> for Lines {
    type Output = Line;
    fn index(&self, row: usize) -> &Line {
        let (block, at) = self.find(row);
        &self.blocks[block][at]
    }
}
impl ops::IndexMut<usize> for Lines {
    fn index_mut(&mut self, row: usize) -> &mut Line {
        self.note(row, 1, 1);
        for folds in &mut self.folds {
            folds.change(row..row + 1);
        }
        let (block, at) = self.find(row);
        self.starts.get_mut().truncate(block + 1);
        &mut self.blocks[block][at]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each edit does what it does to a plain list, at every size of a block.
    #[test]
    fn blocks_hold_what_a_list_would() {
        let mut next = 0;
        let mut fresh = |count: usize| -> Vec<Line> {
            let ids = next..next + count as u64;
            next = ids.end;
            let line = |id: u64| Line {
                id,
                text: vec![b'x'; id as usize % 7].into(),
            };
            ids.map(line).collect()
        };
        let ids = |lines: &mut dyn Iterator<Item = &Line>| -> Vec<u64> {
            lines.map(|line| line.id).collect()
        };
        let start = fresh(3000);
        let mut list = start.clone();
        let mut lines: Lines = start.into_iter().collect();
        lines.since_copy.restart();
        let mut copy = list.clone();
        let mut seed = 7_usize;
        let mut random = |most: usize| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005) + 1;
            (seed >> 33) % most
        };
        for step in 0..4000 {
            let at = random(list.len() + 1);
            // Most edits are small, as those of :g are, and some take many blocks.
            let most = if step % 50 == 0 { 2500 } else { 3 };
            let gone = random(most).min(list.len() - at);
            let new = fresh(random(most));
            let old = lines.splice(at..at + gone, new.clone());
            let wanted: Vec<_> = list.splice(at..at + gone, new).collect();
            assert_eq!(ids(&mut old.iter()), ids(&mut wanted.iter()));
            assert_eq!(lines.len(), list.len());
            assert!(lines.blocks.iter().all(|b| (1..=MOST).contains(&b.len())));
            let row = random(list.len() + 1);
            assert_eq!(lines.get(row).map(|l| l.id), list.get(row).map(|l| l.id));
            let end = row + random(list.len() - row + 1);
            assert_eq!(
                ids(&mut lines.range(row..end)),
                ids(&mut list[row..end].iter())
            );
            if step % 3 == 0 {
                let sizes = list.iter().map(|line| line.text.len() + 2);
                let before = sizes.clone().take(row).sum::<usize>();
                assert_eq!(lines.bytes_before(row, 2), before);
                let there = (row < list.len()).then_some((row, 1));
                assert_eq!(lines.at_byte(before + 1, 2), there);
            }
            if step % 5 == 0 && row < list.len() {
                let text = vec![b'y'; random(9)];
                lines[row].text = text.clone().into();
                list[row].text = text.into();
            }
            // What is known to be another than in a copy makes the text out of the copy.
            if step % 200 < 10 {
                for hunk in lines.since_copy.get().unwrap() {
                    let new = lines.range(hunk.rows()).cloned();
                    copy.splice(hunk.at..hunk.at + hunk.old, new);
                }
                assert_eq!(ids(&mut copy.iter()), ids(&mut list.iter()));
                lines.since_copy.restart();
            }
        }
        assert_eq!(ids(&mut lines.iter()), ids(&mut list.iter()));
        lines.splice(0..list.len(), Vec::new());
        assert!(lines.is_empty() && lines.last().is_none() && lines.get(0).is_none());
        assert_eq!((lines.bytes_before(0, 1), lines.at_byte(0, 1)), (0, None));
        lines.splice(0..0, fresh(2));
        assert_eq!(lines.len(), 2);
    }
}
