//! Numbers for the rows of two files, and a hash that is quick for them.
use crate::lines::Rows;
use bu_bytes::same;
use std::hash::{BuildHasher, RandomState};

/// The number of a kind of row.
pub type Id = u32;

/// What rows are compared by: the rows themselves, or what options leave of them. Each has a
/// number: those of the first file come first.
pub trait Keys {
    fn key(&self, number: u32) -> &[u8];
    /// The number of the key of a row of the second file. Only the last one can be taken back.
    fn of_second(&mut self, at: usize) -> u32;
    fn take_back(&mut self) {}
}

/// The rows themselves.
pub struct Same<'a, R>(pub &'a R, pub &'a R);
impl<R: Rows> Keys for Same<'_, R> {
    #[inline(always)]
    fn key(&self, number: u32) -> &[u8] {
        let (at, first) = (number as usize, self.0.count());
        if at < first {
            self.0.row(at)
        } else {
            self.1.row(at - first)
        }
    }
    #[inline(always)]
    fn of_second(&mut self, at: usize) -> u32 {
        (self.0.count() + at) as u32
    }
}

/// Number the rows of two files, so that two have the same number when their keys are the same,
/// and count the numbers.
pub fn number(left: &impl Rows, right: &impl Rows, keys: impl Keys) -> ([Vec<Id>; 2], usize) {
    let lens = [left.count(), right.count()];
    // Rows are counted in 32 bits from here on. So many take 100 GiB of memory before this.
    assert!(
        lens[0].max(lens[1]) < Id::MAX as usize / 2,
        "too many lines"
    );
    let mut kinds = Kinds {
        keys,
        hash: RowHash::new(),
        slots: Vec::new(),
        shift: 0,
        firsts: Vec::new(),
    };
    // Most rows of most files occur once.
    kinds.resize((lens[0] + lens[0] / 2).next_power_of_two().max(1024));
    let mut one = Vec::with_capacity(lens[0]);
    let mut sums = [0; AHEAD];
    for start in (0..lens[0]).step_by(AHEAD) {
        let sums = &mut sums[..AHEAD.min(lens[0] - start)];
        for (at, sum) in (start..).zip(&mut *sums) {
            *sum = kinds.hash.of(kinds.keys.key(at as u32));
        }
        kinds.fetch(sums);
        for (at, sum) in (start..).zip(sums) {
            one.push(kinds.of(at as u32, *sum));
        }
    }
    // The rows of the second file are mostly in the order of the first one. Such a row
    // needs no hash.
    let mut two = Vec::with_capacity(lens[1]);
    let mut next = 0;
    for at in 0..lens[1] {
        let id = match one.get(next) {
            Some(id) if same(left.row(next), right.row(at)) => *id,
            _ => {
                let key = kinds.keys.of_second(at);
                let id = kinds.of(key, kinds.hash.of(kinds.keys.key(key)));
                let first = kinds.firsts[id as usize];
                if first != key {
                    kinds.keys.take_back();
                }
                if (first as usize) < lens[0] {
                    next = first as usize;
                }
                id
            }
        };
        next += 1;
        two.push(id);
    }
    let count = kinds.firsts.len();
    ([one, two], count)
}

/// How many rows of the first file get their hashes at once.
const AHEAD: usize = 64;

/// The kinds of the rows seen so far.
struct Kinds<K> {
    keys: K,
    hash: RowHash,
    /// Each has the high half of a hash, and below it one more than the number of its kind.
    /// At least half of the slots stay free, and the search for one goes on to the next.
    slots: Vec<u64>,
    /// What leaves as many of the high bits of a hash as the number of a slot has.
    shift: u32,
    /// The first key of each kind.
    firsts: Vec<u32>,
}
const FREE: u64 = 0;

impl<K: Keys> Kinds<K> {
    /// Look at the slots for these hashes. In a large table they are anywhere in memory, and
    /// the processor waits for all of them at once here, and not for one after the other.
    fn fetch(&self, sums: &[u64]) {
        let last = self.slots.len() - 1;
        let slots = sums
            .iter()
            .map(|sum| self.slots[(sum >> self.shift) as usize & last]);
        std::hint::black_box(slots.fold(0, |all, slot| all ^ slot));
    }
    /// The number of the kind of a key with this hash.
    #[inline(always)]
    fn of(&mut self, key: u32, sum: u64) -> Id {
        let half = sum >> 32 << 32;
        let last = self.slots.len() - 1;
        let mut at = (half >> self.shift) as usize;
        loop {
            let slot = self.slots[at & last];
            if slot == FREE {
                break;
            }
            let id = slot as Id - 1;
            if slot >> 32 == half >> 32
                && same(self.keys.key(self.firsts[id as usize]), self.keys.key(key))
            {
                return id;
            }
            at += 1;
        }
        let id = self.firsts.len() as Id;
        self.firsts.push(key);
        self.slots[at & last] = half | u64::from(id + 1);
        if 2 * self.firsts.len() > self.slots.len() {
            self.resize(2 * self.slots.len());
        }
        id
    }
    /// Go on with `len` slots, a power of two that the high half of a hash can count.
    #[cold]
    fn resize(&mut self, len: usize) {
        let before = std::mem::replace(&mut self.slots, vec![FREE; len]);
        self.shift = u64::BITS - len.ilog2();
        for slot in before.into_iter().filter(|&slot| slot != FREE) {
            let mut at = (slot >> self.shift) as usize;
            while self.slots[at & (len - 1)] != FREE {
                at += 1;
            }
            self.slots[at & (len - 1)] = slot;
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
    #[inline(always)]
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
