//! Level 1, 2, and the --fast levels: the last place of each start is the only one to try.
use crate::block::{common, finish, long, sequence, word, LAST, LEAST, TAIL};
use crate::WINDOW;


/// The table has 2 to the power of `BITS` places.
pub struct Finder<const BITS: u32> {
    /// Places by the hash of five bytes, counted from the start of the input.
    table: Vec<u32>,
    /// How far apart the places are that it tries, before any without a match. The unit
    /// is 1 by 2 to the power of `calm`, and each one without a match adds one unit.
    pace: usize,
    calm: u32,
    /// Whether to look for a longer match one place later.
    careful: bool,
}

#[inline(always)]
fn slot<const BITS: u32>(data: &[u8], at: usize) -> usize {
    // Fibonacci hashing of the five bytes that the shift leaves.
    ((long(data, at) << 24).wrapping_mul(0x9e37_79b9_7f4a_7c15) >> (64 - BITS)) as usize
}

impl<const BITS: u32> Finder<BITS> {
    pub fn new(level: i32) -> Self {
        // zstd(1), --fast: 1 is the least of them, and as fast as level 1 here.
        let calm = if level < 2 { 6 } else { 8 };
        let pace = (level.min(-1).unsigned_abs().min(65537) as usize) << calm;
        Self {
            table: vec![0; 1 << BITS],
            pace,
            calm,
            careful: level >= 2,
        }
    }

    pub fn pack(&mut self, data: &[u8], start: usize, base: u32, out: &mut Vec<u8>) {
        let table = &mut self.table[..1 << BITS];
        let mut anchor = start;
        let mut at = start;
        if let Some(last) = data.len().checked_sub(LAST).filter(|&last| last >= start) {
            let end = data.len() - TAIL;
            let mut pace = self.pace;
            while at <= last {
                let entry = &mut table[slot::<BITS>(data, at)];
                let place = base.wrapping_add(at as u32);
                let mut distance = place.wrapping_sub(*entry) as usize;
                *entry = place;
                let near = distance.wrapping_sub(1) < WINDOW && distance <= at;
                if !near || word(data, at - distance) != word(data, at) {
                    at += pace >> self.calm;
                    pace += 1;
                    continue;
                }
                let mut length = LEAST + common(data, at - distance + LEAST, at + LEAST, end);
                if self.careful && at < last {
                    let entry = &mut table[slot::<BITS>(data, at + 1)];
                    let place = place.wrapping_add(1);
                    let other = place.wrapping_sub(*entry) as usize;
                    *entry = place;
                    if other.wrapping_sub(1) < WINDOW && other <= at + 1 {
                        let longer = common(data, at + 1 - other, at + 1, end);
                        if longer > length + 1 {
                            (length, distance, at) = (longer, other, at + 1);
                        }
                    }
                }
                let mut early = at - distance;
                while at > anchor && early > 0 && data[early - 1] == data[at - 1] {
                    early -= 1;
                    at -= 1;
                    length += 1;
                }
                sequence(out, &data[anchor..at], length, distance);
                at += length;
                anchor = at;
                pace = self.pace;
                if at <= last {
                    table[slot::<BITS>(data, at - 2)] = base.wrapping_add(at as u32 - 2);
                }
            }
        }
        finish(out, &data[anchor..]);
    }
}
