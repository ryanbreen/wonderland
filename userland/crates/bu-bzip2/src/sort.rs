//! The Burrows-Wheeler transform of a block (Tsai §2.2.1.2): the last bytes of its rotations,
//! in sorted order.
//!
//! Long blocks take the way of Itoh and Tanaka, "An Efficient Method for in Memory Construction
//! of Suffix Arrays" (1999), with the narrower choice of rotations of later work. A rotation is
//! small if it sorts before the one that starts a byte later, and large otherwise. Only the small
//! ones followed by a large one, here called stars and about a third of all, are sorted by their
//! bytes. Two passes over the array put all others in their places, because a rotation follows
//! from the one that starts a byte later. Stars that share many bytes are told apart by the
//! order of the stars after them, which doubles the length compared at each round (Larsson and
//! Sadakane, "Faster Suffix Sorting", 2007).
//!
//! Short blocks, and stars that repeat too much, take a circular variant of induced sorting
//! after Nong, Zhang, and Chan, "Two Efficient Algorithms for Linear Time Suffix Array
//! Construction" (2011). Position 0 follows the last symbol, so the sort needs no sentinel.

const VACANT: u32 = 0;
// Blocks have at most 900,000 positions. Reserve the high bit for the
// type of the preceding rotation while inducing the order.
const PREV_S: u32 = 1 << 31;

/// The bits of a position. Above it, an entry of the array has the byte before the rotation.
const PLACE: u32 = 20;
const _: () = assert!(9 * super::UNIT < 1 << PLACE);
/// The bits of a star's number in a key. Above it, a key has five bytes of the text, or a rank.
const STAR: u32 = 24;
const NUMBER: u64 = (1 << STAR) - 1;
const PIECE: usize = 5;
/// Blocks shorter than this do not repay a table of all pairs of bytes.
const SHORT: usize = 10_000;

/// The memory of the sort, for one block after another.
#[derive(Default)]
pub struct Sorter {
    /// The byte before the first, the block, and the bytes after the last.
    ring: Vec<u8>,
    stars: Vec<u32>,
    keys: Vec<u64>,
    ranks: Vec<u32>,
    array: Vec<u32>,
    pairs: Vec<u32>,
    /// The result: the last byte of each rotation.
    pub last: Vec<u8>,
}

impl Sorter {
    /// Fill `last`, and return the row of the block itself, and which bytes the block has.
    pub fn transform(&mut self, block: &[u8]) -> (usize, [bool; 256]) {
        if block.len() >= SHORT {
            if let Some(result) = self.two_stage(block) {
                return result;
            }
        }
        let mut origin = 0;
        self.last.clear();
        for pos in rotations(block, 256) {
            if pos == 0 {
                origin = self.last.len();
            }
            self.last.push(block[predecessor(pos, block.len())]);
        }
        let mut used = [false; 256];
        for &byte in block {
            used[usize::from(byte)] = true;
        }
        (origin, used)
    }

    /// None if all bytes are the same.
    fn two_stage(&mut self, block: &[u8]) -> Option<(usize, [bool; 256])> {
        let n = block.len();
        let different = *block.iter().find(|&&byte| byte != block[0])?;
        self.ring.clear();
        self.ring.push(block[n - 1]);
        self.ring.extend_from_slice(block);
        self.ring.extend(block.iter().cycle().take(8));
        self.array.resize(n, 0);
        self.last.resize(n, 0);

        // Count the pairs, and find the stars from the last to the first.
        self.pairs.clear();
        self.pairs.resize(1 << 16, 0);
        self.stars.resize(n / 2 + 2, 0);
        let mut equal = [0u32; 256];
        let mut count = 0;
        let (mut next, mut next_small) = (block[0], block[0] < different);
        for (i, &byte) in block.iter().enumerate().rev() {
            // No branch, because nothing predicts the order of two bytes.
            let small = byte < next || (byte == next) & next_small;
            self.pairs[usize::from(byte) << 8 | usize::from(next)] += 1;
            equal[usize::from(byte)] += u32::from((byte == next) & small);
            self.stars[count] = i as u32;
            count += usize::from(small & !next_small);
            (next, next_small) = (byte, small);
        }
        self.stars.truncate(count);
        self.stars.reverse();

        // Each byte has its large rotations first, then the small ones by their second byte, and
        // among those of one pair the stars first: they are followed by a large rotation.
        let mut heads = [0; 257];
        let mut smalls = [0; 256];
        let mut tails = vec![0u32; 1 << 16];
        let mut firsts = vec![0u32; 1 << 16];
        let mut at = 0;
        for byte in 0..256 {
            heads[byte] = at;
            let row = &self.pairs[byte << 8..][..256];
            at += row[..=byte].iter().sum::<u32>() - equal[byte];
            smalls[byte] = at;
            for (second, &pairs) in row.iter().enumerate().skip(byte) {
                firsts[byte << 8 | second] = at;
                at += if second == byte { equal[byte] } else { pairs };
                tails[second << 8 | byte] = at;
            }
        }
        heads[256] = at;

        self.sort_stars(n);
        for key in &self.keys {
            let place = self.stars[(key & NUMBER) as usize];
            let [before, first, second] = *self.ring[place as usize..].first_chunk().unwrap();
            let slot = &mut firsts[usize::from(first) << 8 | usize::from(second)];
            self.array[*slot as usize] = place | u32::from(before) << PLACE;
            *slot += 1;
        }
        let used = std::array::from_fn(|byte| heads[byte] < heads[byte + 1]);
        Some((self.induce(&heads, &smalls, &mut tails), used))
    }

    /// Put the rotations that are neither stars nor sorted yet in their places.
    fn induce(&mut self, starts: &[u32; 257], smalls: &[u32; 256], tails: &mut [u32]) -> usize {
        let n = self.last.len() as u32;
        let (array, ring) = (&mut self.array[..], &self.ring[..=n as usize]);
        // The rotation a byte earlier than an entry's.
        let earlier = |entry: u32| {
            let place = entry & ((1 << PLACE) - 1);
            let place = if place == 0 { n - 1 } else { place - 1 };
            place | u32::from(ring[place as usize]) << PLACE
        };
        // A small rotation sorts before the one after it. So go from the last to the first, over
        // small ones only, and what is needed is always there.
        for byte in (0..256).rev() {
            let tails: &mut [u32; 256] = tails[byte << 8..].first_chunk_mut().unwrap();
            for i in (smalls[byte]..starts[byte + 1]).rev() {
                let entry = array[i as usize];
                let before = (entry >> PLACE) as usize;
                if before <= byte {
                    let tail = &mut tails[before & 255];
                    *tail -= 1;
                    array[*tail as usize] = earlier(entry);
                }
            }
        }
        // A large one sorts after it, or is equal to it for a while.
        let mut heads: [u32; 256] = *starts.first_chunk().unwrap();
        let mut origin = 0;
        for byte in 0..256 {
            let parts = [
                (starts[byte]..smalls[byte], 0),
                (smalls[byte]..starts[byte + 1], 1),
            ];
            for (part, more) in parts {
                for i in part {
                    let entry = array[i as usize];
                    let before = (entry >> PLACE) as usize;
                    self.last[i as usize] = before as u8;
                    if entry & ((1 << PLACE) - 1) == 0 {
                        origin = i as usize;
                    }
                    if before >= byte + more {
                        let head = &mut heads[before & 255];
                        array[*head as usize] = earlier(entry);
                        *head += 1;
                    }
                }
            }
        }
        origin
    }

    /// Leave the numbers of the stars in `keys`, in the order of their rotations.
    fn sort_stars(&mut self, n: usize) {
        let text = &self.ring[1..];
        let stars = &self.stars[..];
        // Two bytes by counting, and the next ones by comparison.
        let pairs = &mut self.pairs;
        pairs.fill(0);
        let word = |place: usize| u64::from_be_bytes(*text[place..].first_chunk().unwrap());
        for &star in stars {
            pairs[(word(star as usize) >> 48) as usize] += 1;
        }
        let mut sum = 0;
        for pair in pairs.iter_mut() {
            (*pair, sum) = (sum, sum + *pair);
        }
        self.keys.resize(stars.len(), 0);
        for (number, &star) in stars.iter().enumerate() {
            let word = word(star as usize);
            let slot = &mut pairs[(word >> 48) as usize];
            self.keys[*slot as usize] = (word << 16) & !NUMBER | number as u64;
            *slot += 1;
        }
        let mut ties = Vec::new();
        let mut start = 0;
        for &end in pairs.iter() {
            let end = end as usize;
            if end - start > 1 {
                self.keys[start..end].sort_unstable();
                for (from, to) in equals(&self.keys[start..end]) {
                    ties.push((start + from, start + to, 2 + PIECE));
                }
            }
            start = end;
        }

        // Stars with the same bytes so far. The steps to the next star tell whether these bytes
        // reach past it. Two whose bytes do have the next star at the same distance, or else the
        // nearer one is followed by a large rotation where the other is followed by a small one
        // that starts with the same byte, and so the nearer one is first.
        let steps = |number: usize| match stars.get(number + 1) {
            Some(next) => (next - stars[number]) as usize,
            None => n + stars[0] as usize - stars[number] as usize,
        };
        let mut groups = Vec::new();
        while let Some((start, end, depth)) = ties.pop() {
            let keys = &mut self.keys[start..end];
            for key in &mut *keys {
                let number = *key & NUMBER;
                *key = (steps(number as usize).min(depth - 1) as u64) << STAR | number;
            }
            keys.sort_unstable();
            let far = keys.partition_point(|key| (key >> STAR) as usize + 2 <= depth);
            for (from, to) in equals(&keys[..far]) {
                groups.push((start + from, start + to));
            }
            let (start, keys) = (start + far, &mut keys[far..]);
            if keys.len() < 2 {
                continue;
            }
            for key in &mut *keys {
                let number = *key & NUMBER;
                let mut place = stars[number as usize] as usize + depth % n;
                if place >= n {
                    place -= n;
                }
                *key = word(place) >> (64 - 8 * PIECE) << STAR | number;
            }
            keys.sort_unstable();
            for (from, to) in equals(keys) {
                ties.push((start + from, start + to, depth + PIECE));
            }
        }
        if !groups.is_empty() {
            self.sort_groups(groups);
        }
    }

    /// Order the stars that `keys` has side by side in each of these groups, and that all have
    /// the next star at the same distance.
    fn sort_groups(&mut self, mut groups: Vec<(usize, usize)>) {
        let (keys, count) = (&mut self.keys[..], self.stars.len());
        // The rank of a star is the place where its group starts.
        self.ranks.resize(count, 0);
        for (rank, key) in keys.iter().enumerate() {
            self.ranks[(key & NUMBER) as usize] = rank as u32;
        }
        for &(start, end) in &groups {
            for key in &keys[start..end] {
                self.ranks[(key & NUMBER) as usize] = start as u32;
            }
        }
        let mut budget = 16 * count;
        let mut ahead = 1;
        let mut order = Vec::new();
        // Stars that are equal all the way around may stay in any order.
        while !groups.is_empty() && ahead < count {
            let work = groups.iter().map(|(start, end)| end - start).sum();
            let Some(left) = budget.checked_sub(work) else {
                let order = rotations(&self.ranks, count);
                for (key, number) in keys.iter_mut().zip(order) {
                    *key = number.into();
                }
                return;
            };
            budget = left;
            // A passage that comes again gives a group for each of its stars. Take the last
            // first: once its order is known, each group before it needs only the next one.
            order.clear();
            order.extend(groups.drain(..).map(|(start, end)| {
                (keys[start] & NUMBER) << 40 | (start as u64) << 20 | end as u64
            }));
            order.sort_unstable();
            for group in order.iter().rev() {
                let (start, end) = (
                    (group >> 20 & 0xf_ffff) as usize,
                    (group & 0xf_ffff) as usize,
                );
                let keys = &mut keys[start..end];
                for key in &mut *keys {
                    let number = *key & NUMBER;
                    let mut other = number as usize + ahead;
                    if other >= count {
                        other -= count;
                    }
                    *key = u64::from(self.ranks[other]) << STAR | number;
                }
                keys.sort_unstable();
                let mut from = 0;
                for part in keys.chunk_by(|a, b| a >> STAR == b >> STAR) {
                    for key in part {
                        self.ranks[(key & NUMBER) as usize] = (start + from) as u32;
                    }
                    if part.len() > 1 {
                        groups.push((start + from, start + from + part.len()));
                    }
                    from += part.len();
                }
            }
            ahead *= 2;
        }
    }
}

/// Where sorted keys are equal but for their numbers.
fn equals(keys: &[u64]) -> impl Iterator<Item = (usize, usize)> + '_ {
    let mut at = 0;
    std::iter::from_fn(move || {
        let same = |pair: &[u64]| (pair[0] ^ pair[1]) >> STAR == 0;
        let start = at + keys[at..].windows(2).position(same)?;
        let more = keys[start + 1..]
            .windows(2)
            .take_while(|pair| same(pair))
            .count();
        at = start + 2 + more;
        Some((start, at))
    })
}

fn predecessor(pos: u32, n: usize) -> usize {
    if pos == 0 {
        n - 1
    } else {
        pos.wrapping_sub(1) as usize
    }
}

struct Buckets<'a, T> {
    text: &'a [T],
    lms: Vec<bool>,
    ends: Vec<u32>,
}
impl<T: Copy + Ord + Into<u32>> Buckets<'_, T> {
    // Place leftmost S (LMS) rotations at bucket tails. The forward pass
    // induces their L predecessors, and the reverse pass induces S.
    // On equal symbols the predecessor inherits the current type, so
    // the comparison is strict for L and inclusive for S.
    fn induce(&self, seeds: &[u32]) -> Vec<u32> {
        // Complement tagged indices until the final visit to each slot.
        // This keeps the zero-filled workspace distinct from rotation 0.
        let mut sa = vec![VACANT; self.text.len()];
        let mut cursor = self.ends.clone();
        for &s in seeds.iter().rev() {
            let tail = &mut cursor[self.text[s as usize].into() as usize];
            *tail -= 1;
            sa[*tail as usize] = !s;
        }
        cursor[0] = 0;
        cursor[1..].copy_from_slice(&self.ends[..self.ends.len() - 1]);
        for i in 0..sa.len() {
            // LMS seeds have L predecessors. Skip vacancies and S predecessors.
            if !sa[i] < PREV_S {
                let p = predecessor(!sa[i], sa.len());
                let q = predecessor(p as u32, sa.len());
                let head = &mut cursor[self.text[p].into() as usize];
                sa[*head as usize] = !(p as u32 | (u32::from(self.text[q] < self.text[p]) << 31));
                *head += 1;
            }
        }
        cursor.copy_from_slice(&self.ends);
        for i in (0..sa.len()).rev() {
            // An S rotation sorts before its successor, so the reverse
            // scan fills its slot before visiting it. Strip the tag here.
            debug_assert_ne!(sa[i], VACANT);
            sa[i] = !sa[i];
            if sa[i] >= PREV_S {
                sa[i] &= !PREV_S;
                let p = predecessor(sa[i], sa.len());
                let q = predecessor(p as u32, sa.len());
                let tail = &mut cursor[self.text[p].into() as usize];
                *tail -= 1;
                sa[*tail as usize] = !(p as u32 | (u32::from(self.text[q] <= self.text[p]) << 31));
            }
        }
        sa
    }

    // Compare from one LMS boundary through the next, including both.
    fn equal(&self, mut a: usize, mut b: usize) -> bool {
        loop {
            if self.text[a] != self.text[b] {
                return false;
            }
            a = if a + 1 == self.text.len() { 0 } else { a + 1 };
            b = if b + 1 == self.text.len() { 0 } else { b + 1 };
            if self.lms[a] || self.lms[b] {
                return self.lms[a] && self.lms[b] && self.text[a] == self.text[b];
            }
        }
    }
}

fn rotations<T: Copy + Ord + Into<u32>>(text: &[T], alphabet: usize) -> Vec<u32> {
    let n = text.len();
    // The final run's type depends on the first unequal symbol after
    // wrapping. A constant ring has no LMS positions and its rotations tie.
    let Some(&different) = text.iter().find(|&&v| v != text[n - 1]) else {
        return (0..n as u32).rev().collect();
    };
    let mut ends = vec![0; alphabet];
    let mut lms = vec![false; n];
    let mut positions = Vec::with_capacity(n / 2);
    let mut small = text[n - 1] < different;
    for i in (0..n).rev() {
        ends[text[i].into() as usize] += 1;
        let p = predecessor(i as u32, n);
        let prev_small = text[p] < text[i] || (text[p] == text[i] && small);
        if small && !prev_small {
            lms[i] = true;
            positions.push(i as u32);
        }
        small = prev_small;
    }
    positions.reverse();
    for i in 1..alphabet {
        ends[i] += ends[i - 1];
    }
    let buckets = Buckets { text, lms, ends };
    let mut order = buckets.induce(&positions);
    // Compact in place. A non-boundary leaves the write cursor in place
    // for the next rotation to overwrite.
    let mut count = 0;
    for i in 0..n {
        let pos = order[i];
        order[count] = pos;
        count += usize::from(buckets.lms[pos as usize]);
    }
    order.truncate(count);
    // Two boundaries cannot be adjacent, so half-size indexing is unique.
    let mut names = vec![0; n.div_ceil(2)];
    let mut name = 0u32;
    for pair in order.windows(2) {
        if !buckets.equal(pair[0] as usize, pair[1] as usize) {
            name += 1;
        }
        names[pair[1] as usize / 2] = name;
    }
    if name as usize + 1 != positions.len() {
        drop(order);
        let reduced: Vec<_> = positions.iter().map(|&p| names[p as usize / 2]).collect();
        drop(names);
        order = rotations(&reduced, name as usize + 1);
        for index in &mut order {
            *index = positions[*index as usize];
        }
    }
    buckets.induce(&order)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn random(len: usize, values: u32) -> Vec<u8> {
        let mut seed = 1u32;
        std::iter::repeat_with(|| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            (seed >> 8) % values
        })
        .map(|value| (value * 255 / (values - 1)) as u8)
        .take(len)
        .collect()
    }

    /// Both ways to sort give the same bytes, and a row that is the block. Equal rotations may
    /// come in any order, so the rows need not be the same.
    fn check(sorter: &mut Sorter, block: &[u8], name: &str) {
        let order = rotations(block, 256);
        let before = |pos: u32| block[predecessor(pos, block.len())];
        let expected: Vec<_> = order.iter().map(|&pos| before(pos)).collect();
        let (origin, used) = sorter.two_stage(block).unwrap();
        assert!(sorter.last == expected, "{name}");
        let start = order[origin] as usize;
        assert!(block[start..] == block[..block.len() - start], "{name}");
        assert!(block[..start] == block[block.len() - start..], "{name}");
        for (byte, used) in used.into_iter().enumerate() {
            assert_eq!(used, block.contains(&(byte as u8)), "{name}");
        }
    }

    #[test]
    fn two_stages_match_induced_sort() {
        // One sorter for all, because its memory is used again.
        let mut sorter = Sorter::default();
        let mut block = random(100_000, 256);
        check(&mut sorter, &block, "random");
        // A tie across the seam.
        block.copy_within(99_996.., 100);
        block.copy_within(..4, 104);
        check(&mut sorter, &block, "tied");
        check(&mut sorter, &random(50_000, 2), "two values");
        check(&mut sorter, &random(1000, 3).repeat(60), "periodic");
        // Long passages that come again, whole and cut short.
        let part = random(20_000, 200);
        check(
            &mut sorter,
            &[&part[..], b"x", &part, &part[3..15_000], b"y", &part[1..]].concat(),
            "passages",
        );
        // One other byte in a long run, at each end and inside.
        for at in [0, 1, 25_000, 49_999] {
            let mut run = vec![7; 50_000];
            run[at] = 9;
            check(&mut sorter, &run, "run below");
            run[at] = 5;
            check(&mut sorter, &run, "run above");
        }
        // The words of Fibonacci and Thue and Morse have repeats of every length.
        let (mut a, mut b) = (vec![1u8], vec![1u8, 0]);
        while b.len() < 60_000 {
            (a, b) = (b.clone(), [b, a].concat());
        }
        check(&mut sorter, &b, "Fibonacci");
        let morse: Vec<_> = (0..1u32 << 16)
            .map(|i| (i.count_ones() % 2) as u8)
            .collect();
        check(&mut sorter, &morse, "Morse");
        // As long as a block can be, so that places need all their bits.
        check(&mut sorter, &random(9 * crate::UNIT, 5), "longest");
    }

    #[test]
    fn rotations_match_explicit_sort() {
        // Cover wraparound runs, repeated rotations, and both byte extremes.
        let mut sorter = Sorter::default();
        for len in 1..=9 {
            for mut word in 0..3usize.pow(len) {
                let block: Vec<_> = (0..len)
                    .map(|_| {
                        let byte = [0, 1, 255][word % 3];
                        word /= 3;
                        byte
                    })
                    .collect();
                let n = block.len();
                let twice = block.repeat(2);
                let mut rotations: Vec<_> = (0..n).collect();
                rotations.sort_by_key(|&i| &twice[i..i + n]);
                let expected: Vec<_> = rotations.iter().map(|&i| twice[i + n - 1]).collect();
                let (origin, _) = sorter.transform(&block);
                assert_eq!(sorter.last, expected, "{block:?}");
                let start = rotations[origin];
                assert_eq!(&twice[start..start + n], block, "{block:?}");
                if len <= 6 && block.iter().any(|&byte| byte != block[0]) {
                    check(&mut sorter, &block, "short");
                }
            }
        }
    }
}
