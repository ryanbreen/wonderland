//! RIPEMD-160, from "RIPEMD-160: A Strengthened Version of RIPEMD" by Dobbertin, Bosselaers, and
//! Preneel (1996). It is here for what OpenPGP signed and named with it.
use crate::Digest;

#[derive(Clone)]
pub(super) struct Ripemd {
    state: [u32; 5],
    block: [u8; 64],
    bytes: u64,
}
impl Ripemd {
    pub(super) fn new() -> Self {
        Self {
            state: [0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476, 0xc3d2e1f0],
            block: [0; 64],
            bytes: 0,
        }
    }
}
impl Digest for Ripemd {
    fn update(&mut self, mut data: &[u8]) {
        let used = self.bytes as usize % 64;
        self.bytes = self.bytes.wrapping_add(data.len() as u64);
        if used > 0 {
            let n = data.len().min(64 - used);
            self.block[used..used + n].copy_from_slice(&data[..n]);
            if used + n < 64 {
                return;
            }
            compress(&mut self.state, &self.block);
            data = &data[n..];
        }
        let (blocks, rest) = data.as_chunks();
        for block in blocks {
            compress(&mut self.state, block);
        }
        self.block[..rest.len()].copy_from_slice(rest);
    }
    fn finish(mut self: Box<Self>) -> Vec<u8> {
        let bits = self.bytes.wrapping_mul(8).to_le_bytes();
        let used = self.bytes as usize % 64;
        let zeros = (119 - used) % 64;
        self.update(&[&[0x80], &[0; 64][..zeros], &bits].concat());
        self.state.into_iter().flat_map(u32::to_le_bytes).collect()
    }
    fn twin(&self) -> Option<Box<dyn Digest>> {
        Some(Box::new(self.clone()))
    }
}

/// The word of the message and the rotation of each step, for the two lines.
const WORDS: [[u8; 80]; 2] = [
    [
        0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 7, 4, 13, 1, 10, 6, 15, 3, 12, 0, 9,
        5, 2, 14, 11, 8, 3, 10, 14, 4, 9, 15, 8, 1, 2, 7, 0, 6, 13, 11, 5, 12, 1, 9, 11, 10, 0, 8,
        12, 4, 13, 3, 7, 15, 14, 5, 6, 2, 4, 0, 5, 9, 7, 12, 2, 10, 14, 1, 3, 8, 11, 6, 15, 13,
    ],
    [
        5, 14, 7, 0, 9, 2, 11, 4, 13, 6, 15, 8, 1, 10, 3, 12, 6, 11, 3, 7, 0, 13, 5, 10, 14, 15, 8,
        12, 4, 9, 1, 2, 15, 5, 1, 3, 7, 14, 6, 9, 11, 8, 12, 2, 10, 0, 4, 13, 8, 6, 4, 1, 3, 11,
        15, 0, 5, 12, 2, 13, 9, 7, 10, 14, 12, 15, 10, 4, 1, 5, 8, 7, 6, 2, 13, 14, 0, 3, 9, 11,
    ],
];
const TURNS: [[u8; 80]; 2] = [
    [
        11, 14, 15, 12, 5, 8, 7, 9, 11, 13, 14, 15, 6, 7, 9, 8, 7, 6, 8, 13, 11, 9, 7, 15, 7, 12,
        15, 9, 11, 7, 13, 12, 11, 13, 6, 7, 14, 9, 13, 15, 14, 8, 13, 6, 5, 12, 7, 5, 11, 12, 14,
        15, 14, 15, 9, 8, 9, 14, 5, 6, 8, 6, 5, 12, 9, 15, 5, 11, 6, 8, 13, 12, 5, 12, 13, 14, 11,
        8, 5, 6,
    ],
    [
        8, 9, 9, 11, 13, 15, 15, 5, 7, 7, 8, 11, 14, 14, 12, 6, 9, 13, 15, 7, 12, 8, 9, 11, 7, 7,
        12, 7, 6, 15, 13, 11, 9, 7, 15, 11, 8, 6, 6, 14, 12, 13, 5, 14, 13, 13, 7, 5, 15, 5, 8, 11,
        14, 14, 6, 14, 6, 9, 12, 9, 12, 5, 15, 8, 8, 5, 12, 9, 12, 5, 14, 6, 8, 13, 6, 5, 15, 13,
        11, 11,
    ],
];
const PLUS: [[u32; 5]; 2] = [
    [0, 0x5a827999, 0x6ed9eba1, 0x8f1bbcdc, 0xa953fd4e],
    [0x50a28be6, 0x5c4dd124, 0x6d703ef3, 0x7a6d76e9, 0],
];

fn compress(state: &mut [u32; 5], block: &[u8; 64]) {
    let words = block.as_chunks().0;
    let lines = [0, 1].map(|line| {
        let [mut a, mut b, mut c, mut d, mut e] = *state;
        for step in 0..80 {
            let round = step / 16;
            let mixed = match if line == 0 { round } else { 4 - round } {
                0 => b ^ c ^ d,
                1 => b & c | !b & d,
                2 => (b | !c) ^ d,
                3 => b & d | c & !d,
                _ => b ^ (c | !d),
            };
            let word = u32::from_le_bytes(words[usize::from(WORDS[line][step])]);
            let sum = a.wrapping_add(mixed).wrapping_add(word);
            let sum = sum.wrapping_add(PLUS[line][round]);
            let next = sum.rotate_left(TURNS[line][step].into()).wrapping_add(e);
            (a, e, d, c, b) = (e, d, c.rotate_left(10), b, next);
        }
        [a, b, c, d, e]
    });
    let own = *state;
    for (i, to) in state.iter_mut().enumerate() {
        let (left, right) = (lines[0][(i + 2) % 5], lines[1][(i + 3) % 5]);
        *to = own[(i + 1) % 5].wrapping_add(left).wrapping_add(right);
    }
}
