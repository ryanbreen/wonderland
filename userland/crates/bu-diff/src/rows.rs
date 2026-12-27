//! Splitting a file into its rows, and a hash that is quick for them.
use crate::Line;
use bu_bytes::find_byte;
use std::hash::{BuildHasher, RandomState};

/// The lines of a file, each with its newline.
pub fn split_lines(text: &[u8]) -> Vec<&[u8]> {
    let mut lines = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        let end = find_byte(rest, b'\n').map_or(rest.len(), |at| at + 1);
        let (line, after) = rest.split_at(end);
        lines.push(line);
        rest = after;
    }
    lines
}

/// Number the lines of two files, so that two have the same number when their keys are the same, and
/// count the numbers.
pub fn number<'a, L: AsRef<[u8]> + PartialEq>(
    files: [&'a [L]; 2],
    key: impl Fn(&'a L) -> Line<'a>,
) -> (Vec<usize>, usize) {
    let hash = RowHash::new();
    // Slots for the numbers, by the hash of the key. At least half of them stay free, and
    // the search for one goes on to the next.
    let mut slots = vec![FREE; (2 * (files[0].len() + files[1].len())).next_power_of_two()];
    let last = slots.len() - 1;
    // The first line with each number, and the hash of its key.
    let mut firsts: Vec<(&L, u64)> = Vec::new();
    let mut next = 0;
    let numbers = files.into_iter().flatten().map(|line| {
        // The lines of the second file are mostly in the order of the first one. Such a line
        // needs no hash.
        if !firsts.get(next).is_some_and(|(first, _)| *first == line) {
            let row = key(line);
            let sum = hash.of(&row);
            let mut at = sum as usize & last;
            next = loop {
                let Some((first, other)) = firsts.get(slots[at]) else {
                    slots[at] = firsts.len();
                    firsts.push((line, sum));
                    break firsts.len() - 1;
                };
                if *other == sum && key(first) == row {
                    break slots[at];
                }
                at = (at + 1) & last;
            };
        }
        next += 1;
        next - 1
    });
    let numbers = numbers.collect();
    (numbers, firsts.len())
}
const FREE: usize = usize::MAX;

/// A hash of rows with two secrets of this run, so that nobody can write a file whose rows
/// all meet.
struct RowHash([u64; 2]);

impl RowHash {
    fn new() -> Self {
        let state = RandomState::new();
        Self([state.hash_one(0), state.hash_one(1)])
    }
    fn of(&self, row: &[u8]) -> u64 {
        let word = |part: &[u8]| {
            let mut word = [0; 8];
            word[..part.len()].copy_from_slice(part);
            u64::from_le_bytes(word)
        };
        // Both halves of a product depend on every bit of each factor.
        let mix = |sum: u64, x: u64, y: u64| {
            let product = u128::from(x ^ sum) * u128::from(y ^ self.0[1]);
            product as u64 ^ (product >> 64) as u64
        };
        let mut sum = mix(self.0[0], row.len() as u64, 0);
        let mut parts = row.chunks_exact(16);
        for part in &mut parts {
            sum = mix(sum, word(&part[..8]), word(&part[8..]));
        }
        let rest = parts.remainder();
        if !rest.is_empty() {
            let (x, y) = rest.split_at(rest.len().min(8));
            sum = mix(sum, word(x), word(y));
        }
        sum
    }
}
