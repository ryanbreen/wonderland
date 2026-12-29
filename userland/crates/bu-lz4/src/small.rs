//! Level 1 for blocks of less than 64 KiB that stand alone, as programs put them in packets.
use crate::block::{common, word, LAST, LEAST, STEP, TAIL};

/// The table has 2 to the power of `BITS` places.
const BITS: u32 = 13;
/// A length this long goes on in the bytes that follow the token.
const MORE: usize = 15;
/// So many tries without a match make each next step a byte longer.
const CALM: u32 = 6;

/// Packs blocks that know nothing of one another, without a frame around them.
pub struct Blocks {
    /// Where each start was last, by its hash. An empty place says 0, where another start can be, so what is
    /// there has to be looked at in any case.
    table: Box<[u16; 1 << BITS]>,
}
impl Default for Blocks {
    fn default() -> Self {
        Self { table: Box::new([0; 1 << BITS]) }
    }
}
fn slot(word: u32) -> usize {
    (word.wrapping_mul(0x9e37_79b1) >> (32 - BITS)) as usize
}
/// The output, with room behind what is written.
struct Room<'a> {
    bytes: &'a mut [u8],
    at: usize,
}
impl Room<'_> {
    fn byte(&mut self, byte: u8) {
        self.bytes[self.at] = byte;
        self.at += 1;
    }
    fn longer(&mut self, count: usize) {
        if let Some(mut rest) = count.checked_sub(MORE) {
            while rest >= 255 {
                self.byte(255);
                rest -= 255;
            }
            self.byte(rest as u8);
        }
    }
    /// The token, and the bytes of DATA from FROM to TO, behind which more follow.
    #[inline(always)]
    fn literals(&mut self, data: &[u8], from: usize, to: usize, low: usize) {
        let count = to - from;
        self.byte((count.min(MORE) << 4 | low) as u8);
        if let (true, Some(step)) = (count < MORE, data[from..].first_chunk::<STEP>()) {
            // A whole step takes less time than so many bytes.
            self.bytes[self.at..self.at + STEP].copy_from_slice(step);
        } else {
            self.longer(count);
            self.bytes[self.at..self.at + count].copy_from_slice(&data[from..to]);
        }
        self.at += count;
    }
}
impl Blocks {
    /// Put DATA, which has less than 65,536 bytes, behind OUT as one block.
    pub fn pack(&mut self, data: &[u8], out: &mut Vec<u8>) {
        assert!(data.len() < 1 << 16, "a small block");
        let start = out.len();
        // Nothing makes a block longer than its literals, a token, and the bytes of their length.
        out.resize(start + data.len() + data.len() / 255 + 2 * STEP, 0);
        let mut to = Room { bytes: &mut out[start..], at: 0 };
        let table = &mut *self.table;
        table.fill(0);
        let mut anchor = 0;
        if let Some(last) = data.len().checked_sub(LAST + 1) {
            let end = data.len() - TAIL;
            let mut at = 1;
            let mut pace = 1_usize << CALM;
            while at <= last {
                let here = word(data, at);
                let entry = &mut table[slot(here)];
                let mut early = usize::from(std::mem::replace(entry, at as u16));
                if word(data, early) != here {
                    at += pace >> CALM;
                    pace += 1;
                    continue;
                }
                let mut length = LEAST + common(data, early + LEAST, at + LEAST, end);
                while at > anchor && early > 0 && data[early - 1] == data[at - 1] {
                    early -= 1;
                    at -= 1;
                    length += 1;
                }
                let more = length - LEAST;
                to.literals(data, anchor, at, more.min(MORE));
                let distance = (at - early) as u16;
                to.bytes[to.at..to.at + 2].copy_from_slice(&distance.to_le_bytes());
                to.at += 2;
                to.longer(more);
                at += length;
                anchor = at;
                pace = 1 << CALM;
                if at <= last {
                    table[slot(word(data, at - 2))] = (at - 2) as u16;
                }
            }
        }
        to.literals(data, anchor, data.len(), 0);
        let end = start + to.at;
        out.truncate(end);
    }
}

#[cfg(test)]
mod tests {
    use super::Blocks;
    use crate::block::Window;

    #[test]
    fn blocks_of_each_size_come_back() {
        let mut blocks = Blocks::default();
        let mut window = Window::new(1 << 16, false);
        let mut seed = 1_u32;
        let mut next = move || {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            seed >> 16
        };
        // Noise, a run, words from a few letters, and records with a number in each.
        let noise: Vec<u8> = (0..70_000).map(|_| next() as u8).collect();
        let words: Vec<u8> = (0..70_000).map(|_| b"etaoin  "[next() as usize % 8]).collect();
        let records: Vec<u8> = (0..70_000_usize).map(|n| if n % 16 < 2 { noise[n] } else { b"name=, value=;. "[n % 16] }).collect();
        for data in [&noise, &words, &records, &vec![b'a'; 70_000]] {
            for size in (0..40).chain([270, 271, 300, 4_096, 16_302, 65_535]) {
                let mut packed = b"ahead".to_vec();
                blocks.pack(&data[..size], &mut packed);
                assert!(packed.len() <= 5 + size + size / 255 + 16);
                assert!(window.expand(&packed[5..]) == Ok(&data[..size]), "{size}");
            }
        }
    }
}
