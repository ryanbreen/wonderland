//! The middle of a shortest script, found from the pairs of equal rows.
//!
//! The search of Myers takes time that grows with the square of the number of edits. Another
//! way is to give each pair of equal rows its rank: the length of the longest common
//! subsequence that ends with the pair.
//!
//! - Hunt and Szymanski, [A Fast Algorithm for Computing Longest Common
//!   Subsequences](https://doi.org/10.1145/359581.359603), Communications of the ACM 20
//!   (1977), need a few steps for each pair. There are few pairs when most rows occur once,
//!   also when their blocks have moved.
//! - Crochemore, Iliopoulos, Pinzon, and Reid, [A fast and practical bit-vector algorithm for
//!   the Longest Common Subsequence problem](https://doi.org/10.1016/S0020-0190(01)00182-X),
//!   Information Processing Letters 80 (2001), do 64 pairs of rows in one step, equal or not.
//!   This is for the rows that occur often, such as those with a brace alone.
//! - Ukkonen, [Algorithms for Approximate String
//!   Matching](https://doi.org/10.1016/S0019-9958(85)80046-2), Information and Control 64
//!   (1985), shows that only a band of diagonals matters, as wide as the edits are many.
//!
//! The ranks say how far each diagonal can be reached with d edits. Take a pair of rank l
//! that has x and y unmatched rows before it on the two sides. A path of d edits, u of them
//! deletions, can pass the pair when x <= u and y <= d - u. On the diagonal 2u - d it then
//! ends at row l + u at least, and the highest such l gives the furthest end. So the split
//! here is the one that `frontiers` finds when it goes as deep as it takes: the first
//! diagonal, in its order, on which the paths from the two ends meet.

const NONE: u32 = u32::MAX;

/// What is known of the number of edits between two sides.
#[derive(Clone, Copy)]
pub(crate) struct Edits {
    /// They are at most this many.
    pub most: usize,
    /// They are as many.
    pub exact: bool,
}
pub(crate) enum Found {
    Split(Split),
    /// No row of one side is on the other.
    Nothing,
    /// The rows that are on both sides make too many pairs.
    Crowd,
}
/// A split of both sides, and what is known of the two parts.
pub(crate) struct Split {
    pub at: (usize, usize),
    pub parts: [Option<Edits>; 2],
}
impl Split {
    pub fn new(at: (usize, usize), edits: [isize; 2], exact: bool) -> Self {
        let parts = edits.map(|most| {
            Some(Edits {
                most: most as usize,
                exact,
            })
        });
        Self { at, parts }
    }
    /// Whether a shortest script goes through it.
    pub fn exact(&self) -> bool {
        self.parts[0].is_some_and(|edits| edits.exact)
    }
}

/// Memory for the search, which one comparison uses again and again.
#[derive(Default)]
pub(crate) struct Memory {
    /// The kinds of the rows of each side, from the start and from the end.
    rows: [Vec<u32>; 4],
    /// For each kind of row, how often each side has it.
    counts: Vec<[u32; 2]>,
    places: Places,
    bits: Bits,
    /// The pairs of the kinds that make few.
    few: Pairs,
    /// All pairs in a band.
    forward: Pairs,
    backward: Pairs,
}
/// Where the second side has the rows of a kind.
#[derive(Default)]
struct Places {
    /// For each kind, the place to begin with, or for one with a mask the number of the mask.
    start: Vec<u32>,
    /// For each place, the one that follows it here.
    next: Vec<u32>,
}
#[derive(Default)]
struct Pairs {
    /// The unmatched rows on each side before a pair, and the rank of the pair.
    pairs: Vec<[u32; 3]>,
    /// The highest rank.
    kept: usize,
    /// For each rank, the least row of the second side that a pair of this rank has.
    least: Vec<u32>,
}
#[derive(Default)]
struct Bits {
    /// A bit for each row of the second side. It is clear where a rank begins.
    ranks: Vec<u64>,
    /// How many bits of each word are clear.
    clear: Vec<u32>,
    /// For each kind of row that occurs often, a bit for each of its places.
    masks: Vec<u64>,
    /// The same for the kind at hand if it does not, and the words that have a bit of it.
    mask: Vec<u64>,
    touched: Vec<usize>,
}

impl Memory {
    /// Split two sides whose first rows differ and whose last rows differ. The split is
    /// exact if that takes no more than about `steps` steps, and those taken are subtracted.
    /// A step goes over 64 rows of `b`, or comes to one pair, or notes it.
    pub fn split(
        &mut self,
        a: &[usize],
        b: &[usize],
        kinds: usize,
        known: Option<Edits>,
        steps: &mut usize,
    ) -> Found {
        if self.counts.len() < kinds {
            self.counts.resize(kinds, [0; 2]);
            self.places.start.resize(kinds, NONE);
        }
        for (side, rows) in [a, b].into_iter().enumerate() {
            let [there, back] = &mut self.rows[2 * side..][..2] else {
                unreachable!("two for each side");
            };
            there.clear();
            back.clear();
            there.extend(rows.iter().map(|&id| id as u32));
            back.extend(there.iter().rev());
            for &id in rows {
                self.counts[id][side] += 1;
            }
        }
        let found = self.divide(a.len(), b.len(), known, steps);
        for &id in a.iter().chain(b) {
            self.counts[id] = [0; 2];
        }
        found
    }
    fn divide(&mut self, n: usize, m: usize, known: Option<Edits>, steps: &mut usize) -> Found {
        // The pairs of a kind of row are ranked one by one if all such kinds make no more
        // than this many for each row. Those with the fewest pairs come first.
        const FEW: usize = 2;
        // All pairs are if they are no more than this many for each row, and take fewer steps
        // so than 64 rows at a time. One pair counts as this many steps.
        const MOST: usize = 8;
        const PAIR: usize = 2;
        // The pairs, by how many their kind has: up to 1, 2, 4, and so on.
        let mut sizes = [0usize; usize::BITS as usize];
        for &id in &self.rows[0] {
            let [one, two] = self.counts[id as usize].map(|n| n as usize);
            if two > 0 {
                sizes[(one * two).next_power_of_two().ilog2() as usize] += two;
            }
        }
        let mut limit = 0;
        let mut total = 0;
        for (power, pairs) in sizes.into_iter().enumerate().filter(|(_, n)| *n > 0) {
            total += pairs;
            if total > FEW * (n + m) {
                break;
            }
            limit = 1 << power;
        }
        let every: usize = sizes.iter().sum();
        let mut all = every <= FEW * (n + m);
        let [a, _, b, _] = &self.rows;
        self.few
            .rank(a, b, making(&self.counts, limit), &mut self.places);
        if !all {
            // The others can only add to what these keep.
            let most = n + m - 2 * self.few.kept;
            let known = known.filter(|known| known.most <= most);
            let known = known.unwrap_or(Edits { most, exact: false });
            let one_way = PAIR * every;
            let less = one_way < n * Band::new(n, m, known.most).words(m);
            if every <= MOST * (n + m) && less && 2 * one_way <= *steps {
                *steps -= 2 * one_way;
                all = true;
                limit = usize::MAX;
                let [a, _, b, _] = &self.rows;
                self.few
                    .rank(a, b, making(&self.counts, limit), &mut self.places);
            } else if let Some(split) = self.dense(n, m, known, steps) {
                return Found::Split(split);
            }
        }
        if !all {
            // The kinds that make few pairs say where the blocks have gone, if there are
            // enough of them. One line alone can have come from anywhere. So a script
            // through the pair may have to leave out this many rows more for each of them.
            const EDITS: usize = 16;
            let at = self.few.anchor(n, m);
            let least = at.0.abs_diff(at.1) + (n - at.0).abs_diff(m - at.1);
            if self.few.kept == 0 || EDITS * self.few.kept < least - n.abs_diff(m) {
                return Found::Crowd;
            }
            let parts = [None; 2];
            return Found::Split(Split { at, parts });
        }
        if self.few.kept == 0 {
            return Found::Nothing;
        }
        let [_, a_back, _, b_back] = &self.rows;
        let takes = making(&self.counts, limit);
        self.backward.rank(a_back, b_back, takes, &mut self.places);
        Found::Split(middle(&self.few, &self.backward, n, m))
    }
    /// Split with all of the pairs, unless that takes too many steps.
    fn dense(&mut self, n: usize, m: usize, known: Edits, steps: &mut usize) -> Option<Split> {
        // Without room for all of the edits that there may be, the edits that a first try
        // allows for, and how much more the next one does.
        const FIRST: usize = 1024;
        const GROWTH: usize = 4;
        let [a, a_back, b, b_back] = &self.rows;
        let mut wide = known;
        if !known.exact && 2 * n * Band::new(n, m, known.most).words(m) > *steps {
            wide.most = known.most.min(n.abs_diff(m) + FIRST);
        }
        let mut rank = |pairs: &mut Pairs, a, b, half, edits: Edits, steps: &mut usize| {
            *steps = steps.checked_sub(n * Band::new(n, m, edits.most).words(m))?;
            let (bits, places) = (&mut self.bits, &mut self.places);
            let complete = pairs.rank_all(a, b, &self.counts, half, edits, steps, bits, places)?;
            Some((n + m - 2 * pairs.kept, complete))
        };
        // When the band has room for all of the edits found in it, they are the fewest.
        let most = loop {
            let half = wide.most.div_ceil(2);
            let (edits, complete) = rank(&mut self.forward, a, b, half, wide, steps)?;
            if edits <= wide.most && complete {
                break edits;
            }
            let exact = edits <= wide.most;
            let mut most = edits.min(known.most);
            if !exact {
                // A band for more edits must leave as many steps for the way back.
                let room = (*steps / (2 * n)).saturating_sub(2).saturating_mul(64);
                most = most.min(wide.most * GROWTH).min(room);
                if most <= wide.most {
                    return None;
                }
            }
            wide = Edits { most, exact };
        };
        let edits = Edits { most, exact: true };
        rank(&mut self.backward, a_back, b_back, most / 2, edits, steps)?;
        Some(middle(&self.forward, &self.backward, n, m))
    }
}

/// Whether a kind of row is on both sides and makes no more than `limit` pairs.
fn making(counts: &[[u32; 2]], limit: usize) -> impl Fn(u32) -> bool + '_ {
    move |id| {
        let [one, two] = counts[id as usize].map(|n| n as usize);
        one > 0 && two > 0 && one * two <= limit
    }
}

/// The diagonals that a path with so many edits can use.
struct Band {
    least: isize,
    most: isize,
}
impl Band {
    fn new(n: usize, m: usize, edits: usize) -> Self {
        let delta = n as isize - m as isize;
        // On diagonal k, a path has at least |k| edits before it and |delta - k| after it.
        let spare = (edits as isize - delta.abs()) / 2;
        Self {
            least: delta.min(0) - spare,
            most: delta.max(0) + spare,
        }
    }
    /// The words that the band takes of one row, at most.
    fn words(&self, m: usize) -> usize {
        ((self.most - self.least) as usize / 64 + 2).min(m / 64 + 1)
    }
}

impl Pairs {
    /// Rank the pairs of the kinds that `takes` lets in, one by one.
    fn rank(&mut self, a: &[u32], b: &[u32], takes: impl Fn(u32) -> bool, places: &mut Places) {
        let Places { start, next } = places;
        self.pairs.clear();
        self.least.clear();
        next.clear();
        for (j, &id) in b.iter().enumerate() {
            next.push(if takes(id) {
                std::mem::replace(&mut start[id as usize], j as u32)
            } else {
                NONE
            });
        }
        // The rank of the pair before, less one. Rows in the same order follow each other.
        let mut near = 0;
        for (i, &id) in a.iter().enumerate() {
            if !takes(id) {
                continue;
            }
            // From the last place to the first, so that none sees another one of this row.
            let mut j = start[id as usize];
            while j != NONE {
                let least = &mut self.least;
                let fits = |rank: usize| {
                    rank <= least.len()
                        && (rank == 0 || least[rank - 1] < j)
                        && least.get(rank).is_none_or(|&n| n >= j)
                };
                if fits(near + 1) {
                    near += 1;
                } else if !fits(near) {
                    near = least.partition_point(|&n| n < j);
                }
                let l = near as u32;
                // One with the same rank and the same row there makes a later one useless.
                if least.get(near) != Some(&j) {
                    self.pairs.push([i as u32 - l, j - l, l + 1]);
                }
                match least.get_mut(near) {
                    Some(n) => *n = j,
                    None => least.push(j),
                }
                j = next[j as usize];
            }
        }
        for &id in b {
            start[id as usize] = NONE;
        }
        self.kept = self.least.len();
    }
    /// The pair nearest to the middle, of the pairs in a longest common subsequence. What is
    /// before and after it stays whole.
    fn anchor(&self, n: usize, m: usize) -> (usize, usize) {
        let mut rank = self.kept as u32;
        let mut end = u32::MAX;
        let mut row = u32::MAX;
        let mut best = (usize::MAX, (0, 0));
        for &[x, y, l] in self.pairs.iter().rev() {
            let (i, j) = (x + l - 1, y + l - 1);
            if l != rank || i >= row || j >= end {
                continue;
            }
            (rank, row, end) = (l - 1, i, j);
            let at = (i as usize, j as usize);
            best = best.min(((2 * (at.0 + at.1)).abs_diff(n + m), at));
        }
        best.1
    }
    /// Rank the pairs of all kinds in a band, 64 rows of `b` at a time. Leave out those that
    /// another one of their rank makes useless, and those with too many unmatched rows
    /// before them for a path of `d` edits. When `edits` are not exact, too many can be left
    /// of them to keep, and the result is false.
    #[allow(clippy::too_many_arguments)]
    fn rank_all(
        &mut self,
        a: &[u32],
        b: &[u32],
        counts: &[[u32; 2]],
        d: usize,
        edits: Edits,
        steps: &mut usize,
        bits: &mut Bits,
        places: &mut Places,
    ) -> Option<bool> {
        let Places { start, next } = places;
        let words = b.len() / 64 + 1;
        // More places than this have a mask, which takes a bit for each row. So there are
        // at most 256 masks.
        let often = (b.len() / 256).max(32) as u32;
        let band = Band::new(a.len(), b.len(), edits.most);
        // Of more pairs than this, only those stay that a path of `d` edits needs. They are
        // at most `d` and one.
        let room = 8 * (a.len() + b.len());
        bits.reset(words);
        next.clear();
        next.resize(b.len(), NONE);
        for (j, &id) in b.iter().enumerate().rev() {
            let [one, two] = counts[id as usize];
            let start = &mut start[id as usize];
            if one > 0 && two > often {
                if *start == NONE {
                    *start = (bits.masks.len() / words) as u32;
                    bits.masks.resize(bits.masks.len() + words, 0);
                }
                bits.masks[*start as usize * words + j / 64] |= 1 << (j % 64);
            } else if one > 0 {
                next[j] = std::mem::replace(start, j as u32);
            }
        }
        self.pairs.clear();
        let mut wanted = Wanted {
            d,
            pairs: &mut self.pairs,
        };
        let mut complete = true;
        let mut rest = Some(std::mem::take(steps));
        // The pairs in the band since the last count.
        let mut seen = 0;
        let mut kept = 0;
        // The words before the band, and their clear bits.
        let mut first = 0;
        let mut passed = 0;
        for (i, &id) in a.iter().enumerate() {
            if i % 64 == 0 {
                let mut rank = passed;
                let mut near = (first..words).any(|w| {
                    let near = wanted.near(i as u32, w, rank);
                    rank += bits.clear[w];
                    near
                });
                // The rest is only about the number of edits.
                near |= !edits.exact;
                if !near {
                    break;
                }
                let pairs = wanted.pairs.len() - kept + std::mem::take(&mut seen);
                rest = rest.and_then(|n| n.checked_sub(pairs));
                if rest.is_none() {
                    break;
                }
                if edits.exact && wanted.pairs.len() > room {
                    let ranks = reach(wanted.pairs, d);
                    wanted.pairs.clear();
                    let ranks = ranks.iter().enumerate().filter(|(_, &l)| l > 0);
                    let pairs = ranks.map(|(u, &l)| [u as u32, (d - u) as u32, l]);
                    wanted.pairs.extend(pairs);
                }
                complete &= wanted.pairs.len() <= room;
                if !complete {
                    // Only the number of edits is of use now.
                    wanted.pairs.clear();
                    wanted.d = 0;
                }
                kept = wanted.pairs.len();
            }
            let two = counts[id as usize][1];
            let from = (i as isize - band.most).max(0) as usize / 64;
            let to = i as isize - band.least;
            if two == 0 || to < 0 || from >= words {
                continue;
            }
            let to = (to as usize).min(b.len() - 1) / 64;
            while first < from {
                passed += bits.clear[first];
                first += 1;
            }
            let mut rank = passed;
            let mut j = start[id as usize];
            if two > often {
                let ranks = bits.ranks[from..=to].iter_mut();
                let clear = &mut bits.clear[from..=to];
                let masks = &bits.masks[j as usize * words..][from..=to];
                let mut carry = false;
                for (w, ((ranks, clear), &mask)) in (from..).zip(ranks.zip(clear).zip(masks)) {
                    carry = wanted.place(ranks, clear, mask, carry, (i as u32, w, rank));
                    rank += *clear;
                }
                continue;
            }
            // The band never comes back to the places before it.
            while j != NONE && (j as usize) < 64 * from {
                j = next[j as usize];
            }
            start[id as usize] = j;
            while j != NONE && j as usize / 64 <= to {
                let w = j as usize / 64;
                bits.mask[w] |= 1 << (j % 64);
                if bits.touched.last() != Some(&w) {
                    bits.touched.push(w);
                }
                j = next[j as usize];
                seen += 1;
            }
            // Only words with a pair change, and those that a carry reaches.
            let mut counted = from;
            for begin in bits.touched.drain(..) {
                let mut carry = false;
                for w in begin..=to {
                    let mask = std::mem::take(&mut bits.mask[w]);
                    if mask == 0 && !carry {
                        break;
                    }
                    rank += bits.clear[counted..w].iter().sum::<u32>();
                    counted = w;
                    let (ranks, clear) = (&mut bits.ranks[w], &mut bits.clear[w]);
                    carry = wanted.place(ranks, clear, mask, carry, (i as u32, w, rank));
                }
            }
        }
        for &id in b {
            start[id as usize] = NONE;
        }
        self.kept = if edits.exact {
            (a.len() + b.len() - edits.most) / 2
        } else {
            bits.clear.iter().sum::<u32>() as usize
        };
        *steps = rest?;
        Some(complete)
    }
}
/// For each number of deletions, up to `d`, the highest rank of a pair that a path of `d`
/// edits can pass.
fn reach(pairs: &[[u32; 3]], d: usize) -> Vec<u32> {
    // Sort the pairs by rank, the highest first.
    let fits = |p: &&[u32; 3]| (p[0] + p[1]) as usize <= d;
    let highest = pairs.iter().map(|p| p[2]).max().unwrap_or(0);
    let mut starts = vec![0u32; highest as usize];
    for p in pairs.iter().filter(fits) {
        starts[p[2] as usize - 1] += 1;
    }
    let mut sum = 0;
    for n in starts.iter_mut().rev() {
        sum += std::mem::replace(n, sum);
    }
    let mut sorted = vec![[0u32; 3]; sum as usize];
    for &[x, y, l] in pairs.iter().filter(fits) {
        let at = &mut starts[l as usize - 1];
        sorted[*at as usize] = [x, d as u32 - y, l];
        *at += 1;
    }
    // Each takes the places that no higher one has. `next` leads to the next free one.
    let mut ranks = vec![0u32; d + 1];
    let mut next: Vec<u32> = (0..=d as u32 + 1).collect();
    for [first, last, l] in sorted {
        let mut u = free(&mut next, first);
        while u <= last {
            ranks[u as usize] = l;
            next[u as usize] = u + 1;
            u = free(&mut next, u + 1);
        }
    }
    ranks
}
fn free(next: &mut [u32], mut u: u32) -> u32 {
    while next[u as usize] != u {
        let after = next[next[u as usize] as usize];
        next[u as usize] = after;
        u = after;
    }
    u
}

impl Bits {
    fn reset(&mut self, words: usize) {
        self.ranks.clear();
        self.ranks.resize(words, !0);
        self.clear.clear();
        self.clear.resize(words, 0);
        self.mask.clear();
        self.mask.resize(words, 0);
        self.masks.clear();
        self.touched.clear();
    }
}
/// The pairs with at most `d` unmatched rows before them.
struct Wanted<'a> {
    d: usize,
    pairs: &'a mut Vec<[u32; 3]>,
}
impl Wanted<'_> {
    /// Whether word `w` can have one in row `i` or in a later one, if `rank` bits are clear
    /// before it. A path that comes to it later passes this row, and the number of its
    /// unmatched rows there changes by one from place to place.
    #[inline(always)]
    fn near(&self, i: u32, w: usize, rank: u32) -> bool {
        i as usize + 64 * w <= self.d + 2 * rank as usize + 64
    }
    /// Add the pairs that row `i` has in word `w`, which has `rank` clear bits before it. Note
    /// where ranks begin, and return the carry for the next word.
    #[inline(always)]
    fn place(
        &mut self,
        ranks: &mut u64,
        clear: &mut u32,
        mask: u64,
        carry: bool,
        (i, w, rank): (u32, usize, u32),
    ) -> bool {
        let old = *ranks;
        let (sum, over) = old.overflowing_add(old & mask);
        let (sum, more) = sum.overflowing_add(u64::from(carry));
        let new = sum | (old & !mask);
        *ranks = new;
        *clear = new.count_zeros();
        let mut begin = old & !new;
        if begin != 0 && self.near(i, w, rank) {
            while begin != 0 {
                let bit = begin.trailing_zeros();
                begin &= begin - 1;
                // The clear bits up to this one, less itself.
                let l = rank + (!new & ((1 << bit) - 1)).count_ones();
                let (x, y) = (i - l, 64 * w as u32 + bit - l);
                if (x + y) as usize <= self.d {
                    self.pairs.push([x, y, l + 1]);
                }
            }
        }
        over | more
    }
}

/// Where the paths from both ends meet, each with half of the edits.
fn middle(forward: &Pairs, backward: &Pairs, n: usize, m: usize) -> Split {
    let edits = n + m - 2 * forward.kept;
    // `frontiers` takes turns, and begins at the start. So the last step of an odd number is
    // from the start, and that of an even one is from the end.
    let from_end = edits % 2 == 0;
    let (d, other) = (edits.div_ceil(2), edits / 2);
    let (mine, theirs) = if from_end {
        (backward, forward)
    } else {
        (forward, backward)
    };
    let (mine, theirs) = (reach(&mine.pairs, d), reach(&theirs.pairs, other));
    let (n, m, d, other) = (n as isize, m as isize, d as isize, other as isize);
    // The furthest row on diagonal `k` after `d` edits.
    let end = |ranks: &[u32], d: isize, k: isize| {
        let u = (d + k) / 2;
        (ranks[u as usize] as isize + u).min(n).min(m + k)
    };
    let delta = n - m;
    for step in (-d..=d).step_by(2) {
        let k = if from_end { step } else { -step };
        let opposite = delta - k;
        if k > n || k < -m || opposite.abs() > other {
            continue;
        }
        let x = end(&mine, d, k);
        if x + end(&theirs, other, opposite) >= n {
            let y = x - k;
            return if from_end {
                Split::new(((n - x) as usize, (m - y) as usize), [other, d], true)
            } else {
                Split::new((x as usize, y as usize), [d, other], true)
            };
        }
    }
    unreachable!("the paths of a script meet")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::frontiers;

    /// The parts of a split and the edits of each, which are the fewest.
    type Parts = ((usize, usize), [Option<(usize, bool)>; 2]);
    fn parts(split: Split) -> Parts {
        let edits = |part: Option<Edits>| part.map(|edits| (edits.most, edits.exact));
        (split.at, split.parts.map(edits))
    }

    /// Both ways to find the middle must agree, also among equally short scripts. Rows of 2
    /// to 9 kinds make many pairs, and those of up to 400 kinds make few.
    #[test]
    fn splits_where_the_frontiers_meet() {
        let mut seed = 7u32;
        let mut below = |n: usize| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed >> 8) as usize % n
        };
        let mut memory = Memory::default();
        let mut ranked = [0; 2];
        for round in 0..3000 {
            let kinds = [2, 3, 9, 60, 400][round % 5];
            let size = [12, 90, 300][round % 3];
            let mut row = |_| below(kinds);
            let mut a: Vec<_> = (0..size).map(&mut row).collect();
            let mut b: Vec<_> = (0..size).map(&mut row).collect();
            if round % 2 == 0 {
                // A block that has moved, with changes.
                b = a.clone();
                b.rotate_left(below(size));
                for _ in 0..size / 20 {
                    b[below(size)] = below(kinds);
                }
            }
            a.truncate(size - below(size / 2));
            // The ends differ, as they do in a search.
            a.splice(0..0, [kinds]);
            a.push(kinds);
            let limit = (a.len() + b.len()).div_ceil(2);
            let wanted = frontiers(&a, &b, limit).ok().map(parts);
            let mut steps = usize::MAX;
            match memory.split(&a, &b, kinds + 1, None, &mut steps) {
                Found::Split(split) => {
                    ranked[usize::from(steps < usize::MAX)] += 1;
                    assert_eq!(Some(parts(split)), wanted, "round {round}");
                }
                Found::Nothing => assert!(!a.iter().any(|id| b.contains(id))),
                Found::Crowd => panic!("round {round} ended early"),
            }
        }
        assert!(ranked[0] > 500 && ranked[1] > 500, "{ranked:?}");
    }

    /// A row can have a pair in every word of the band, and more, so each pair counts too.
    #[test]
    fn pairs_take_steps() {
        const ROWS: usize = 6000;
        let mut a: Vec<_> = (0..ROWS).map(|i| i * i % 199 % 187).collect();
        let mut b: Vec<_> = (0..ROWS).map(|i| i * i * i % 193 % 187).collect();
        a.push(187);
        b.push(188);
        a.insert(0, 187);
        b.insert(0, 188);
        let left = |steps: usize| {
            let mut left = steps;
            let found = Memory::default().split(&a, &b, 189, None, &mut left);
            (matches!(found, Found::Split(split) if split.exact()), left)
        };
        // The words of two ways, there and back.
        let words = 2 * a.len() * (b.len() / 64 + 1);
        assert_eq!(left(words + 1000).0, false);
        let (exact, rest) = left(usize::MAX);
        assert!(exact && usize::MAX - rest > words + 1000);
    }

    /// Without steps to take, there is a split if some kind of row makes few pairs.
    #[test]
    fn a_split_without_steps() {
        let mut memory = Memory::default();
        let braces = [[1; 40], [0; 40]].concat();
        let other = [[2; 40], [0; 40], [3; 40]].concat();
        let found = memory.split(&braces, &other, 4, None, &mut 0);
        assert!(matches!(found, Found::Crowd));
        let [mut a, mut b] = [braces, other];
        a[50] = 4;
        b[90] = 4;
        let Found::Split(split) = memory.split(&a, &b, 5, None, &mut 0) else {
            panic!("no split");
        };
        assert!(!split.exact() && split.at == (50, 90));
        // One row that has come from far away is no place to split.
        b[90] = 0;
        b[1] = 4;
        let found = memory.split(&a, &b, 5, None, &mut 0);
        assert!(matches!(found, Found::Crowd));
    }
}
