//! Which blocks are in use while a filesystem is laid out, as runs, so that a
//! large one takes no more memory than the few things on it need.
use std::{collections::BTreeMap, ops::Range};

/// Runs of blocks in use, by their first block. No two of them touch.
pub(super) struct Space {
    runs: BTreeMap<usize, usize>,
    end: usize,
    /// Blocks of a cluster. Runs are of whole ones.
    ratio: usize,
}
impl Space {
    pub(super) fn new(end: usize, ratio: usize) -> Self {
        Self {
            runs: BTreeMap::new(),
            end,
            ratio,
        }
    }
    /// Have what is in use take whole clusters of so many blocks from now on.
    pub(super) fn join(&mut self, ratio: usize) {
        if ratio > 1 {
            let runs = std::mem::take(&mut self.runs);
            self.ratio = ratio;
            for (start, end) in runs {
                self.mark(start, end - start);
            }
        }
    }
    pub(super) fn ratio(&self) -> usize {
        self.ratio
    }
    pub(super) fn mark(&mut self, start: usize, count: usize) {
        if count == 0 {
            return;
        }
        let mut end = (start + count).next_multiple_of(self.ratio);
        let mut start = start - start % self.ratio;
        if let Some((&first, &last)) = self.runs.range(..=start).next_back() {
            if last >= start {
                start = first;
                end = end.max(last);
            }
        }
        while let Some((&first, &last)) = self.runs.range(start..=end).next() {
            end = end.max(last);
            self.runs.remove(&first);
        }
        self.runs.insert(start, end);
    }
    /// The first free run at a block or after it.
    pub(super) fn free(&self, at: usize) -> Option<Range<usize>> {
        let at = at - at % self.ratio;
        let start = match self.runs.range(..=at).next_back() {
            Some((_, &end)) if end > at => end,
            _ => at,
        };
        let end = self
            .runs
            .range(start..)
            .next()
            .map_or(self.end, |(&next, _)| next);
        (start < end).then_some(start..end)
    }
    /// The first place at a block or after it with this many free blocks.
    pub(super) fn room(&self, mut at: usize, count: usize) -> Option<usize> {
        loop {
            let run = self.free(at)?;
            if run.len() >= count {
                return Some(run.start);
            }
            at = run.end;
        }
    }
    /// The parts of a range that are in use.
    pub(super) fn within(&self, range: Range<usize>) -> impl Iterator<Item = Range<usize>> + '_ {
        let before = self
            .runs
            .range(..range.start)
            .next_back()
            .filter(|&(_, &end)| end > range.start);
        before
            .into_iter()
            .chain(self.runs.range(range.clone()))
            .map(move |(&start, &end)| start.max(range.start)..end.min(range.end))
    }
    pub(super) fn used(&self, range: Range<usize>) -> usize {
        self.within(range).map(|run| run.len()).sum()
    }
    /// Take the first free run at a block or after it, or from the start if there
    /// is none, up to a number of blocks.
    pub(super) fn take_run(&mut self, at: usize, most: usize) -> Option<Range<usize>> {
        let run = self.free(at).or_else(|| self.free(0))?;
        let run = run.start..run.end.min(run.start + most);
        self.mark(run.start, run.len());
        Some(run)
    }
    /// Take free blocks one after the other, each with a cluster of its own.
    pub(super) fn take(&mut self, mut at: usize, count: usize) -> Option<Vec<usize>> {
        let mut blocks = Vec::with_capacity(count);
        while blocks.len() < count {
            let most = if self.ratio == 1 {
                count - blocks.len()
            } else {
                1
            };
            let run = self.take_run(at, most)?;
            at = run.end;
            blocks.extend(run);
        }
        Some(blocks)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_join_and_wrap() {
        let mut space = Space::new(20, 1);
        space.mark(0, 2);
        space.mark(5, 3);
        space.mark(2, 1);
        assert_eq!(space.free(0), Some(3..5));
        assert_eq!(space.free(6), Some(8..20));
        assert_eq!(space.room(0, 4), Some(8));
        assert_eq!(space.used(1..7), 4);
        space.mark(3, 2);
        assert_eq!(space.runs.len(), 1);
        space.mark(9, 1);
        assert_eq!(space.take(18, 4), Some(vec![18, 19, 8, 10]));
        assert_eq!(space.take(0, 99), None);
    }
    #[test]
    fn clusters_are_in_use_as_a_whole() {
        let mut space = Space::new(32, 1);
        space.mark(1, 2);
        space.mark(9, 1);
        space.join(4);
        assert_eq!(space.used(0..32), 8);
        assert_eq!(space.take(0, 2), Some(vec![4, 12]));
        assert_eq!(space.take_run(17, 5), Some(16..21));
        assert_eq!(space.free(20), Some(24..32));
    }
}
