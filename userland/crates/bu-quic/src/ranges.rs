//! Sets of numbers that come mostly in runs, such as those of packets.

/// Runs in order, each from its first number to the one after its last. No two
/// of them touch.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Ranges(Vec<(u64, u64)>);
impl Ranges {
    pub(crate) fn iter(&self) -> impl DoubleEndedIterator<Item = (u64, u64)> + '_ {
        self.0.iter().copied()
    }
    pub(crate) fn len(&self) -> usize {
        self.0.len()
    }
    pub(crate) fn first(&self) -> Option<(u64, u64)> {
        self.0.first().copied()
    }

    /// The first run that ends after this number.
    fn after(&self, number: u64) -> usize {
        self.0.partition_point(|run| run.1 <= number)
    }
    pub(crate) fn has(&self, number: u64) -> bool {
        self.0
            .get(self.after(number))
            .is_some_and(|run| run.0 <= number)
    }
    /// Add the numbers from `start` to before `end`.
    pub(crate) fn add(&mut self, start: u64, end: u64) {
        if start >= end {
            return;
        }
        // New numbers mostly follow the last ones.
        if let Some(last) = self.0.last_mut().filter(|last| last.1 == start) {
            last.1 = end;
            return;
        }
        let from = self.0.partition_point(|run| run.1 < start);
        let to = self.0.partition_point(|run| run.0 <= end);
        let whole = match self.0.get(from..to) {
            Some([first, .., last]) => (first.0.min(start), last.1.max(end)),
            Some([only]) => (only.0.min(start), only.1.max(end)),
            _ => (start, end),
        };
        self.0.splice(from..to, [whole]);
    }
    /// Take out the numbers from `start` to before `end`.
    pub(crate) fn remove(&mut self, start: u64, end: u64) {
        let from = self.after(start);
        let to = self.0.partition_point(|run| run.0 < end);
        if from >= to || start >= end {
            return;
        }
        let (first, last) = (self.0[from], self.0[to - 1]);
        let left = [(first.0, start), (end, last.1)];
        self.0
            .splice(from..to, left.into_iter().filter(|run| run.0 < run.1));
    }
    /// Take out the run with the smallest numbers.
    pub(crate) fn drop_first(&mut self) {
        if !self.0.is_empty() {
            self.0.remove(0);
        }
    }
}

#[test]
fn like_a_plain_set() {
    use std::collections::BTreeSet;
    let (mut runs, mut plain) = (Ranges::default(), BTreeSet::new());
    let mut seed = 1u64;
    for step in 0..3000 {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        let (start, count) = (seed >> 33 & 63, seed >> 50 & 7);
        if step % 3 == 0 {
            runs.remove(start, start + count);
            plain.retain(|n| !(start..start + count).contains(n));
        } else {
            runs.add(start, start + count);
            plain.extend(start..start + count);
        }
        let flat: Vec<u64> = runs.iter().flat_map(|(a, b)| a..b).collect();
        assert_eq!(flat, plain.iter().copied().collect::<Vec<_>>());
        assert!(runs.0.windows(2).all(|two| two[0].1 < two[1].0));
        assert!((0..80).all(|n| runs.has(n) == plain.contains(&n)));
    }
}
