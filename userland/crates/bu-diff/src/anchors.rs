//! Two other ways to choose the lines that stay, for texts in which a shortest script pairs
//! lines that say little. Bram Cohen described the first one as "patience diff": lines that each
//! text has once hold the comparison together, and what is between two of them is compared in the
//! same way. The second one also takes lines that are there a few times, the rarest first, with
//! all lines around them that are the same: the documentation of git-diff(1) calls it an
//! extension of the first one "to support low-occurrence common elements". Which of several runs
//! it takes was found by random texts in vim 9.1 as a black box.
use super::rows::Id;
use std::ops::Range;

/// What holds a comparison together.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Anchors {
    /// Nothing: the script is a short one.
    #[default]
    None,
    /// The lines that each side has once.
    Once,
    /// The lines that are there the fewest times.
    Rare,
}

/// More copies of a line than that make it no anchor.
const MANY: u32 = 64;

/// What is known of the rows of a part, by the number of the row. Only what a part has is ever
/// written, and it is taken back after it.
struct Seen {
    counts: [Vec<u32>; 2],
    /// Where the row is first, from 1.
    first: [Vec<u32>; 2],
    /// Where the same row is after that, from 1, for each row of the first side.
    after: Vec<u32>,
}

pub(crate) struct Search<'a> {
    pub a: &'a [Id],
    pub b: &'a [Id],
    pub kinds: usize,
    pub anchors: Anchors,
}

type Part = (Range<usize>, Range<usize>);

impl Search<'_> {
    /// Tell the pairs of rows that stay, and hand over the parts that have no anchor but may
    /// have rows in common.
    pub fn run(&self, retain: &mut impl FnMut(usize, usize), rest: &mut Vec<Part>) {
        let (a, b) = (self.a, self.b);
        let mut seen = Seen {
            counts: [vec![0; self.kinds], vec![0; self.kinds]],
            first: [vec![0; self.kinds], vec![0; self.kinds]],
            after: vec![0; a.len()],
        };
        // Each part passes its rows a few times. Texts whose parts hardly get smaller end so.
        let mut steps = 64 * (a.len() + b.len()) + (1 << 20);
        // Measured: the rows next to an anchor stay if they are the same, before the others
        // count. At the ends of the texts, and with the rarest rows, that is not so.
        let grows = self.anchors == Anchors::Once;
        let mut pending = vec![(0..a.len(), 0..b.len(), [false; 2])];
        while let Some((mut l, mut r, near)) = pending.pop() {
            while near[0] && !l.is_empty() && !r.is_empty() && a[l.start] == b[r.start] {
                retain(l.start, r.start);
                (l.start, r.start) = (l.start + 1, r.start + 1);
            }
            while near[1] && !l.is_empty() && !r.is_empty() && a[l.end - 1] == b[r.end - 1] {
                (l.end, r.end) = (l.end - 1, r.end - 1);
                retain(l.end, r.end);
            }
            if l.is_empty() || r.is_empty() {
                continue;
            }
            let cost = l.len() + r.len();
            if steps < cost {
                rest.push((l, r));
                continue;
            }
            steps -= cost;
            seen.enter(a, b, &l, &r);
            let found = match self.anchors {
                Anchors::Rare => self.rarest(&seen, &l, &r, &mut steps),
                _ => self.unique(&seen, &l, &r),
            };
            seen.leave(a, b, &l, &r);
            if found.is_empty() {
                rest.push((l, r));
                continue;
            }
            let (mut i, mut j) = (l.start, r.start);
            let mut after = near[0];
            for (own, other, count) in found {
                (0..count).for_each(|n| retain(own + n, other + n));
                pending.push((i..own, j..other, [after, grows]));
                (i, j) = (own + count, other + count);
                after = grows;
            }
            pending.push((i..l.end, j..r.end, [after, near[1]]));
        }
    }

    /// The rows that each side has once, as far as they are in the same order in both.
    fn unique(
        &self,
        seen: &Seen,
        l: &Range<usize>,
        r: &Range<usize>,
    ) -> Vec<(usize, usize, usize)> {
        let once = |row: Id| seen.counts.iter().all(|counts| counts[row as usize] == 1);
        let pairs: Vec<(usize, usize)> = (l.clone())
            .filter(|&at| once(self.a[at]))
            .map(|at| (at, seen.first[1][self.a[at] as usize] as usize - 1))
            .collect();
        debug_assert!(pairs.iter().all(|pair| r.contains(&pair.1)));
        // The longest run that grows on both sides: for each length the pair that ends it first.
        let mut ends: Vec<usize> = Vec::new();
        let mut before = vec![usize::MAX; pairs.len()];
        for (at, pair) in pairs.iter().enumerate() {
            let place = ends.partition_point(|&end| pairs[end].1 < pair.1);
            if place > 0 {
                before[at] = ends[place - 1];
            }
            match ends.get_mut(place) {
                Some(end) => *end = at,
                None => ends.push(at),
            }
        }
        let mut kept = Vec::with_capacity(ends.len());
        let mut at = ends.last().copied().unwrap_or(usize::MAX);
        while let Some(&(own, other)) = pairs.get(at) {
            kept.push((own, other, 1));
            at = before[at];
        }
        kept.reverse();
        kept
    }

    /// The longest run of rows that both sides have, among those with the rarest row.
    fn rarest(
        &self,
        seen: &Seen,
        l: &Range<usize>,
        r: &Range<usize>,
        steps: &mut usize,
    ) -> Vec<(usize, usize, usize)> {
        let (a, b) = (self.a, self.b);
        let copies = |row: Id| seen.counts[0][row as usize];
        let mut best: Option<(usize, usize, usize)> = None;
        let mut rarest = MANY;
        let mut j = r.start;
        while j < r.end {
            let mut next = j + 1;
            let count = copies(b[j]);
            let mut place = match count {
                0 => 0,
                count if count > rarest => 0,
                _ => seen.first[0][b[j] as usize] as usize,
            };
            while place > 0 && *steps > 0 {
                let mut own = place - 1;
                let mut other = j;
                let mut least = count;
                while own > l.start && other > r.start && a[own - 1] == b[other - 1] {
                    (own, other) = (own - 1, other - 1);
                    least = least.min(copies(a[own]));
                }
                let mut end = j + 1;
                let mut from = place;
                while from < l.end && end < r.end && a[from] == b[end] {
                    least = least.min(copies(a[from]));
                    (from, end) = (from + 1, end + 1);
                }
                let length = end - other;
                *steps = steps.saturating_sub(length);
                if best.is_none_or(|best| length > best.2) || least < rarest {
                    best = Some((own, other, length));
                    rarest = least;
                }
                next = next.max(end);
                place = seen.after[place - 1] as usize;
            }
            j = next;
        }
        best.into_iter().collect()
    }
}

impl Seen {
    fn enter(&mut self, a: &[Id], b: &[Id], l: &Range<usize>, r: &Range<usize>) {
        for (side, rows, part) in [(0, a, l), (1, b, r)] {
            for at in part.clone().rev() {
                let row = rows[at] as usize;
                self.counts[side][row] += 1;
                let next = std::mem::replace(&mut self.first[side][row], at as u32 + 1);
                if side == 0 {
                    self.after[at] = next;
                }
            }
        }
    }
    fn leave(&mut self, a: &[Id], b: &[Id], l: &Range<usize>, r: &Range<usize>) {
        for (side, rows, part) in [(0, a, l), (1, b, r)] {
            for &row in &rows[part.clone()] {
                (
                    self.counts[side][row as usize],
                    self.first[side][row as usize],
                ) = (0, 0);
            }
        }
    }
}
