//! Tables of three levels over the code points: the first two hold offsets,
//! where zero stands for a part without values, and the third the values.
use std::collections::HashMap;

pub struct Table {
    /// The bits of a code point that select in the second and third level.
    second_bits: u32,
    third_bits: u32,
    /// The value of a code point that nothing names.
    default: u32,
    first: Vec<u32>,
    second: Vec<u32>,
    third: Vec<u32>,
}

const NONE: u32 = u32::MAX;

impl Table {
    pub fn new(second_bits: u32, third_bits: u32, default: u32) -> Self {
        Self {
            second_bits,
            third_bits,
            default,
            first: Vec::new(),
            second: Vec::new(),
            third: Vec::new(),
        }
    }
    /// A table of values.
    pub fn values(default: u32) -> Self {
        Self::new(9, 7, default)
    }
    /// A table of bits.
    pub fn bits() -> Self {
        Self::new(7, 4, 0)
    }

    pub fn slot(&mut self, index: u32) -> &mut u32 {
        let part = |n: u32, bits: u32| (n & ((1 << bits) - 1)) as usize;
        let high = (index >> (self.second_bits + self.third_bits)) as usize;
        if high >= self.first.len() {
            self.first.resize(high + 1, NONE);
        }
        if self.first[high] == NONE {
            self.first[high] = self.second.len() as u32;
            self.second
                .resize(self.second.len() + (1 << self.second_bits), NONE);
        }
        let at = self.first[high] as usize + part(index >> self.third_bits, self.second_bits);
        if self.second[at] == NONE {
            self.second[at] = self.third.len() as u32;
            self.third
                .resize(self.third.len() + (1 << self.third_bits), self.default);
        }
        &mut self.third[self.second[at] as usize + part(index, self.third_bits)]
    }
    pub fn set_bit(&mut self, c: u32) {
        *self.slot(c >> 5) |= 1 << (c & 31);
    }

    /// Keep one of each block, in the order they came, and point to it.
    fn merge(blocks: &[u32], size: usize, index: &mut [u32]) -> Vec<u32> {
        let mut seen: HashMap<&[u32], u32> = HashMap::new();
        let mut kept = Vec::new();
        let moved: Vec<u32> = blocks
            .chunks_exact(size)
            .map(|block| {
                *seen.entry(block).or_insert_with(|| {
                    let at = kept.len() as u32;
                    kept.extend(block);
                    at
                })
            })
            .collect();
        for at in index.iter_mut().filter(|at| **at != NONE) {
            *at = moved[*at as usize / size];
        }
        kept
    }

    /// The table as words, with its values as bytes when `narrow`. `shift`
    /// is the number of bits that one value stands for.
    pub fn encode(mut self, shift: u32, narrow: bool, big: bool) -> Vec<u8> {
        let third = Self::merge(&self.third, 1 << self.third_bits, &mut self.second);
        let second = Self::merge(&self.second, 1 << self.second_bits, &mut self.first);
        let low = shift + self.third_bits;
        let from_second = 20 + 4 * self.first.len() as u32;
        let from_third = from_second + 4 * second.len() as u32;
        let size = if narrow { 1 } else { 4 };
        let head = [
            low + self.second_bits,
            self.first.len() as u32,
            low,
            (1 << self.second_bits) - 1,
            (1 << self.third_bits) - 1,
        ];
        let point = |at: &u32, from: u32, size: u32| match *at {
            NONE => 0,
            at => from + size * at,
        };
        let words = head
            .into_iter()
            .chain(self.first.iter().map(|at| point(at, from_second, 4)))
            .chain(second.iter().map(|at| point(at, from_third, size)));
        let order = |n: u32| {
            if big {
                n.to_be_bytes()
            } else {
                n.to_le_bytes()
            }
        };
        let mut out: Vec<u8> = words.flat_map(order).collect();
        if narrow {
            out.extend(third.iter().map(|&n| n as u8));
        } else {
            out.extend(third.into_iter().flat_map(order));
        }
        out
    }
}
