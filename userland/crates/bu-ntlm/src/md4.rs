//! The MD4 digest of RFC 1320. It is broken, and NTLM and old rsync programs are the only reasons for it.

const ROUNDS: [(u32, [usize; 16], [u32; 4]); 3] = [
    (
        0,
        [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15],
        [3, 7, 11, 19],
    ),
    (
        0x5a82_7999,
        [0, 4, 8, 12, 1, 5, 9, 13, 2, 6, 10, 14, 3, 7, 11, 15],
        [3, 5, 9, 13],
    ),
    (
        0x6ed9_eba1,
        [0, 8, 4, 12, 2, 10, 6, 14, 1, 9, 5, 13, 3, 11, 7, 15],
        [3, 9, 11, 15],
    ),
];

/// The MD4 digest of a text.
pub fn md4(text: &[u8]) -> [u8; 16] {
    let mut sum = Md4::default();
    sum.add(text);
    sum.finish()
}

/// The sum of a text that comes in parts.
#[derive(Clone)]
pub struct Md4 {
    state: [u32; 4],
    length: u64,
    /// The bytes of a block that is not full yet.
    held: [u8; 64],
}
impl Default for Md4 {
    fn default() -> Self {
        Self { state: [0x6745_2301, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476], length: 0, held: [0; 64] }
    }
}
impl Md4 {
    pub fn add(&mut self, mut data: &[u8]) {
        let waiting = self.length as usize % 64;
        self.length = self.length.wrapping_add(data.len() as u64);
        if waiting > 0 {
            let (part, rest) = data.split_at(data.len().min(64 - waiting));
            self.held[waiting..][..part.len()].copy_from_slice(part);
            data = rest;
            if waiting + part.len() < 64 {
                return;
            }
            let held = self.held;
            self.block(&held);
        }
        let (blocks, rest) = data.as_chunks::<64>();
        for block in blocks {
            self.block(block);
        }
        self.held[..rest.len()].copy_from_slice(rest);
    }
    pub fn finish(mut self) -> [u8; 16] {
        let bits = self.length.wrapping_mul(8).to_le_bytes();
        let used = self.length as usize % 64;
        let zeros = if used < 56 { 56 - used } else { 120 - used };
        let mut end = [0; 64];
        end[0] = 0x80;
        self.add(&end[..zeros]);
        self.add(&bits);
        let mut out = [0; 16];
        for (part, word) in out.chunks_exact_mut(4).zip(self.state) {
            part.copy_from_slice(&word.to_le_bytes());
        }
        out
    }
    fn block(&mut self, block: &[u8; 64]) {
        let words = block.as_chunks::<4>().0;
        let [mut a, mut b, mut c, mut d] = self.state;
        for (round, (add, order, shifts)) in ROUNDS.iter().enumerate() {
            for (step, word) in order.iter().enumerate() {
                let mix = match round {
                    0 => b & c | !b & d,
                    1 => b & c | b & d | c & d,
                    _ => b ^ c ^ d,
                };
                let sum = a
                    .wrapping_add(mix)
                    .wrapping_add(u32::from_le_bytes(words[*word]))
                    .wrapping_add(*add);
                (a, d, c, b) = (d, c, b, sum.rotate_left(shifts[step % 4]));
            }
        }
        for (own, new) in self.state.iter_mut().zip([a, b, c, d]) {
            *own = own.wrapping_add(new);
        }
    }
}

/// RFC 1320 section A.5.
#[test]
fn published_vectors() {
    let digits = "1234567890".repeat(8);
    for (text, want) in [
        ("", 0x31d6cfe0d16ae931b73c59d7e0c089c0u128),
        ("a", 0xbde52cb31de33e46245e05fbdbd6fb24),
        ("abc", 0xa448017aaf21d8525fc10ae87aa6729d),
        ("message digest", 0xd9130a8164549fe818874806e1c7014b),
        (
            "abcdefghijklmnopqrstuvwxyz",
            0xd79e1c308aa5bbcdeea8ed63df412da9,
        ),
        (
            "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789",
            0x043f8582f241db351ce627e153e7f0e4,
        ),
        (&digits, 0xe33b4ddc9c38f2199c3e7b164fcc0536),
    ] {
        assert_eq!(md4(text.as_bytes()), want.to_be_bytes(), "{text}");
    }
}
