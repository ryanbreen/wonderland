//! Splitting a file into its rows, and a hash that is quick for them.
use crate::Line;
use bu_bytes::{count_byte, find_byte, same};
use std::hash::{BuildHasher, RandomState};

/// The lines of a file, each with its newline.
pub fn split_lines(text: &[u8]) -> Vec<&[u8]> {
    lines(text, |line| line)
}

/// The same, with something made of each line.
pub fn lines<'a, T>(text: &'a [u8], make: impl Fn(&'a [u8]) -> T) -> Vec<T> {
    let mut lines = Vec::with_capacity(count_byte(text, b'\n') + 1);
    let mut rest = text;
    while !rest.is_empty() {
        let end = find_byte(rest, b'\n').map_or(rest.len(), |at| at + 1);
        let (line, after) = rest.split_at(end);
        lines.push(make(line));
        rest = after;
    }
    lines
}

/// The number of a kind of row.
pub type Id = u32;

/// Number the lines of two files, so that two have the same number when their keys are the same, and
/// count the numbers.
pub fn number<'a, L: AsRef<[u8]>>(
    [left, right]: [&'a [L]; 2],
    key: impl Fn(&'a L) -> Line<'a>,
) -> ([Vec<Id>; 2], usize) {
    // Lines are counted in 32 bits from here on. So many take 100 GiB of memory before this.
    assert!(
        left.len().max(right.len()) < Id::MAX as usize / 2,
        "too many lines"
    );
    let mut kinds = Kinds {
        key,
        hash: RowHash::new(),
        slots: vec![FREE; left.len().next_power_of_two().max(1024)],
        firsts: Vec::new(),
    };
    // Where the first file has the first line of each of its kinds.
    let mut places = Vec::new();
    let one = left.iter().enumerate().map(|(at, line)| {
        let id = kinds.of(line);
        if id as usize == places.len() {
            places.push(at as u32);
        }
        id
    });
    let one: Vec<_> = one.collect();
    // The lines of the second file are mostly in the order of the first one. Such a line
    // needs no hash.
    let mut next = 0;
    let two = right.iter().map(|line| {
        let expected = left.get(next).zip(one.get(next));
        next += 1;
        match expected {
            Some((other, id)) if same(other.as_ref(), line.as_ref()) => *id,
            _ => {
                let id = kinds.of(line);
                if let Some(place) = places.get(id as usize) {
                    next = *place as usize + 1;
                }
                id
            }
        }
    });
    let two = two.collect();
    let count = kinds.firsts.len();
    ([one, two], count)
}

/// The kinds of the rows seen so far.
struct Kinds<'a, L, K> {
    key: K,
    hash: RowHash,
    /// The numbers, by the hash of the key, each with the high half of that hash. At least half
    /// of the slots stay free, and the search for one goes on to the next.
    slots: Vec<u64>,
    /// The first line with each number, and the hash of its key.
    firsts: Vec<(&'a L, u64)>,
}
const FREE: u64 = u64::MAX;
const HIGH: u64 = !(u32::MAX as u64);

impl<'a, L, K: Fn(&'a L) -> Line<'a>> Kinds<'a, L, K> {
    fn of(&mut self, line: &'a L) -> Id {
        if 2 * self.firsts.len() >= self.slots.len() {
            self.grow();
        }
        let row = (self.key)(line);
        let sum = self.hash.of(&row);
        let last = self.slots.len() - 1;
        let mut at = sum as usize & last;
        loop {
            let slot = self.slots[at];
            if slot == FREE {
                let id = self.firsts.len() as Id;
                self.slots[at] = sum & HIGH | u64::from(id);
                self.firsts.push((line, sum));
                return id;
            }
            let id = slot as Id;
            if (slot ^ sum) & HIGH == 0 && same(&(self.key)(self.firsts[id as usize].0), &row) {
                return id;
            }
            at = (at + 1) & last;
        }
    }
    fn grow(&mut self) {
        let last = 2 * self.slots.len() - 1;
        self.slots.clear();
        self.slots.resize(last + 1, FREE);
        for (id, (_, sum)) in (0u64..).zip(&self.firsts) {
            let mut at = *sum as usize & last;
            while self.slots[at] != FREE {
                at = (at + 1) & last;
            }
            self.slots[at] = sum & HIGH | id;
        }
    }
}

/// A hash of rows with two secrets of this run, so that nobody can write a file whose rows
/// all meet.
struct RowHash([u64; 2]);

impl RowHash {
    fn new() -> Self {
        let state = RandomState::new();
        Self([state.hash_one(0), state.hash_one(1)])
    }
    fn of(&self, row: &[u8]) -> u64 {
        // Both halves of a product depend on every bit of each factor.
        let mix = |sum: u64, x: u64, y: u64| {
            let product = u128::from(x ^ sum) * u128::from(y ^ self.0[1]);
            product as u64 ^ (product >> 64) as u64
        };
        let two = |part: &[u8; 16]| {
            let both = u128::from_le_bytes(*part);
            (both as u64, (both >> 64) as u64)
        };
        let mut sum = mix(self.0[0], row.len() as u64, 0);
        if let Some(last) = row.last_chunk::<16>() {
            let mut parts = row.chunks_exact(16);
            for part in &mut parts {
                if let Some(part) = part.first_chunk() {
                    let (x, y) = two(part);
                    sum = mix(sum, x, y);
                }
            }
            // The last part can hold some of the one before it again.
            if !parts.remainder().is_empty() {
                let (x, y) = two(last);
                sum = mix(sum, x, y);
            }
        } else if !row.is_empty() {
            let mut room = [0; 16];
            bu_bytes::copy(&mut room[..row.len()], row);
            let (x, y) = two(&room);
            sum = mix(sum, x, y);
        }
        sum
    }
}
