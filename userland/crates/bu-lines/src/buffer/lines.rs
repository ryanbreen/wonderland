//! The lines of a text, in blocks, so that a line that comes or goes moves only those of its
//! block, and not all the lines after it.
use super::{hunks::Hunks, Line};
use std::{cell::Cell, ops};

/// How many lines a block has when it is made, and the most that it can have.
const USUAL: usize = 128;
const MOST: usize = 2 * USUAL;

#[derive(Clone, Default)]
pub(crate) struct Lines {
    /// None of them is empty.
    blocks: Vec<Vec<Line>>,
    /// The row of the first line of each block, from 0. From one block on they lack how many
    /// lines came in the edits so far, or have as many too many, so that an edit close to the
    /// last one does not have to count all blocks after it.
    starts: Vec<usize>,
    late: usize,
    lack: isize,
    len: usize,
    /// The block that was looked at last, where most looks go.
    last: Cell<usize>,
    /// What is another text than in the file, and than in the copy for -r.
    pub since_file: Hunks,
    pub since_copy: Hunks,
}

impl Lines {
    pub fn len(&self) -> usize {
        self.len
    }
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
    fn start(&self, block: usize) -> Option<usize> {
        let start = *self.starts.get(block)?;
        Some(match block < self.late {
            true => start,
            false => start.wrapping_add_signed(self.lack),
        })
    }
    /// The block that has a row, and the row in it. The row after the last one is in the last
    /// block.
    fn find(&self, row: usize) -> (usize, usize) {
        let has = |block: usize| {
            let next = self.start(block + 1);
            self.start(block).is_some_and(|start| start <= row) && next.is_none_or(|n| row < n)
        };
        let mut block = self.last.get();
        if !has(block) {
            block += 1;
        }
        if !has(block) {
            let (right, late) = self.starts.split_at(self.late);
            let late = late.partition_point(|&s| s.wrapping_add_signed(self.lack) <= row);
            let before = match late {
                0 => right.partition_point(|&start| start <= row),
                late => right.len() + late,
            };
            block = before.saturating_sub(1);
        }
        self.last.set(block);
        (block, row - self.start(block).unwrap_or(0))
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

    /// Put lines in the place of others, and return those. As Vec::splice.
    pub fn splice(&mut self, rows: ops::Range<usize>, insert: Vec<Line>) -> Vec<Line> {
        self.note(rows.start, rows.len(), insert.len());
        self.exchange(rows, insert)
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
                if gone != new {
                    self.come(first, new as isize - gone as isize);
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
    }
    /// Put lines in the place of some blocks.
    fn put(&mut self, blocks: ops::Range<usize>, lines: Vec<Line>) {
        let count = (lines.len() / USUAL).max(usize::from(!lines.is_empty()));
        let size = lines.len().div_ceil(count.max(1));
        self.part(blocks.end);
        // The block after these starts where they end.
        let start = self.start(blocks.start).unwrap_or(0);
        let next = self.start(blocks.end).unwrap_or(start);
        self.lack += (start + lines.len()) as isize - next as isize;
        let starts = (0..count).map(|at| start + at * size);
        self.starts.splice(blocks.clone(), starts);
        self.late = blocks.start + count;
        let mut lines = lines.into_iter();
        let new = (0..count).map(|_| lines.by_ref().take(size).collect());
        self.blocks.splice(blocks, new);
    }
    /// Make one block of two that have few lines.
    fn join(&mut self, at: usize) {
        for at in [at, at.saturating_sub(1)] {
            let sizes = [at, at + 1].map(|at| self.blocks.get(at).map_or(MOST, Vec::len));
            if sizes[0] + sizes[1] <= USUAL {
                self.part(at + 1);
                let next = self.blocks.remove(at + 1);
                self.blocks[at].extend(next);
                self.starts.remove(at + 1);
            }
        }
    }
    /// Lines came to a block, or went away.
    fn come(&mut self, block: usize, lines: isize) {
        self.part(block + 1);
        self.lack += lines;
    }
    /// Make the starts right up to a block, and those from it on the late ones.
    fn part(&mut self, block: usize) {
        for start in self.starts.iter_mut().take(block).skip(self.late) {
            *start = start.wrapping_add_signed(self.lack);
        }
        for start in self.starts.iter_mut().take(self.late).skip(block) {
            *start = start.wrapping_add_signed(-self.lack);
        }
        self.late = block;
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
                return all;
            }
            all.starts.push(all.len);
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
        let (block, at) = self.find(row);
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
                text: Default::default(),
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
        lines.splice(0..0, fresh(2));
        assert_eq!(lines.len(), 2);
    }
}
