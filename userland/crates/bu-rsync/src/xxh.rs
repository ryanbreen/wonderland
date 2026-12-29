//! XXH64, XXH3, and XXH128, from "xxHash fast digest algorithm", version 0.2.0 of 29 June 2023, the
//! format's published specification (https://xxhash.com). The names of the steps are its names.
const P32_1: u64 = 0x9e37_79b1;
const P32_2: u64 = 0x85eb_ca77;
const P32_3: u64 = 0xc2b2_ae3d;
const P1: u64 = 0x9e37_79b1_85eb_ca87;
const P2: u64 = 0xc2b2_ae3d_27d4_eb4f;
const P3: u64 = 0x1656_67b1_9e37_79f9;
const P4: u64 = 0x85eb_ca77_c2b2_ae63;
const P5: u64 = 0x27d4_eb2f_1656_67c5;
const MX1: u64 = 0x1656_6791_9e37_79f9;
const MX2: u64 = 0x9fb2_1c65_1e98_df25;

const SECRET: [u8; 192] = [
    0xb8, 0xfe, 0x6c, 0x39, 0x23, 0xa4, 0x4b, 0xbe, 0x7c, 0x01, 0x81, 0x2c, 0xf7, 0x21, 0xad, 0x1c,
    0xde, 0xd4, 0x6d, 0xe9, 0x83, 0x90, 0x97, 0xdb, 0x72, 0x40, 0xa4, 0xa4, 0xb7, 0xb3, 0x67, 0x1f,
    0xcb, 0x79, 0xe6, 0x4e, 0xcc, 0xc0, 0xe5, 0x78, 0x82, 0x5a, 0xd0, 0x7d, 0xcc, 0xff, 0x72, 0x21,
    0xb8, 0x08, 0x46, 0x74, 0xf7, 0x43, 0x24, 0x8e, 0xe0, 0x35, 0x90, 0xe6, 0x81, 0x3a, 0x26, 0x4c,
    0x3c, 0x28, 0x52, 0xbb, 0x91, 0xc3, 0x00, 0xcb, 0x88, 0xd0, 0x65, 0x8b, 0x1b, 0x53, 0x2e, 0xa3,
    0x71, 0x64, 0x48, 0x97, 0xa2, 0x0d, 0xf9, 0x4e, 0x38, 0x19, 0xef, 0x46, 0xa9, 0xde, 0xac, 0xd8,
    0xa8, 0xfa, 0x76, 0x3f, 0xe3, 0x9c, 0x34, 0x3f, 0xf9, 0xdc, 0xbb, 0xc7, 0xc7, 0x0b, 0x4f, 0x1d,
    0x8a, 0x51, 0xe0, 0x4b, 0xcd, 0xb4, 0x59, 0x31, 0xc8, 0x9f, 0x7e, 0xc9, 0xd9, 0x78, 0x73, 0x64,
    0xea, 0xc5, 0xac, 0x83, 0x34, 0xd3, 0xeb, 0xc3, 0xc5, 0x81, 0xa0, 0xff, 0xfa, 0x13, 0x63, 0xeb,
    0x17, 0x0d, 0xdd, 0x51, 0xb7, 0xf0, 0xda, 0x49, 0xd3, 0x16, 0x55, 0x26, 0x29, 0xd4, 0x68, 0x9e,
    0x2b, 0x16, 0xbe, 0x58, 0x7d, 0x47, 0xa1, 0xfc, 0x8f, 0xf8, 0xb8, 0xd1, 0x7a, 0xd0, 0x31, 0xce,
    0x45, 0xcb, 0x3a, 0x8f, 0x95, 0x16, 0x04, 0x28, 0xaf, 0xd7, 0xfb, 0xca, 0xbb, 0x4b, 0x40, 0x7e,
];
/// A block has 16 stripes of 64 bytes.
const BLOCK: usize = 1024;

fn w64(b: &[u8], at: usize) -> u64 {
    b[at..].first_chunk().map_or(0, |b| u64::from_le_bytes(*b))
}
fn w32(b: &[u8], at: usize) -> u64 {
    b[at..].first_chunk().map_or(0, |b| u64::from(u32::from_le_bytes(*b)))
}
fn low(n: u64) -> u64 {
    n & 0xffff_ffff
}
/// Both halves of a product.
fn wide(a: u64, b: u64) -> (u64, u64) {
    let n = u128::from(a) * u128::from(b);
    (n as u64, (n >> 64) as u64)
}
fn folded(a: u64, b: u64) -> u64 {
    let (low, high) = wide(a, b);
    low ^ high
}
fn avalanche(mut x: u64) -> u64 {
    x ^= x >> 37;
    x = x.wrapping_mul(MX1);
    x ^ x >> 32
}
fn avalanche_64(mut x: u64) -> u64 {
    x ^= x >> 33;
    x = x.wrapping_mul(P2);
    x ^= x >> 29;
    x = x.wrapping_mul(P3);
    x ^ x >> 32
}

/// The low and the high half of XXH128, for up to 240 bytes.
fn short_128(d: &[u8], seed: u64) -> (u64, u64) {
    let (n, s) = (d.len(), &SECRET);
    match n {
        0 => (avalanche_64(seed ^ w64(s, 64) ^ w64(s, 72)), avalanche_64(seed ^ w64(s, 80) ^ w64(s, 88))),
        1..=3 => {
            let combined = combined(d);
            let turned = u64::from((combined as u32).swap_bytes().rotate_left(13));
            let low = (w32(s, 0) ^ w32(s, 4)).wrapping_add(seed) ^ combined;
            let high = (w32(s, 8) ^ w32(s, 12)).wrapping_sub(seed) ^ turned;
            (avalanche_64(low), avalanche_64(high))
        }
        4..=8 => {
            let combined = w32(d, 0) | w32(d, n - 4) << 32;
            let value = (w64(s, 16) ^ w64(s, 24)).wrapping_add(modified(seed)) ^ combined;
            let (mut low, mut high) = wide(value, P1.wrapping_add((n as u64) << 2));
            high = high.wrapping_add(low << 1);
            low ^= high >> 3;
            low ^= low >> 35;
            low = low.wrapping_mul(MX2);
            low ^= low >> 28;
            (low, avalanche(high))
        }
        9..=16 => {
            let (first, last) = (w64(d, 0), w64(d, n - 8));
            let one = (w64(s, 32) ^ w64(s, 40)).wrapping_sub(seed) ^ first ^ last;
            let two = (w64(s, 48) ^ w64(s, 56)).wrapping_add(seed) ^ last;
            let (mut a, mut b) = wide(one, P1);
            a = a.wrapping_add((n as u64 - 1) << 54);
            b = b.wrapping_add(two >> 32 << 32).wrapping_add(low(two).wrapping_mul(P32_2));
            a ^= b.swap_bytes();
            let (c, e) = wide(a, P2);
            (avalanche(c), avalanche(e.wrapping_add(b.wrapping_mul(P2))))
        }
        _ => {
            let mut acc = [(n as u64).wrapping_mul(P1), 0_u64];
            let mut two = |one: usize, other: usize, at: usize, seed: u64| {
                acc[0] = acc[0].wrapping_add(mix(d, one, at, seed)) ^ w64(d, other).wrapping_add(w64(d, other + 8));
                acc[1] = acc[1].wrapping_add(mix(d, other, at + 16, seed)) ^ w64(d, one).wrapping_add(w64(d, one + 8));
            };
            if n <= 128 {
                for i in (0..=(n - 1) >> 5).rev() {
                    two(i * 16, n - i * 16 - 16, i * 32, seed);
                }
            } else {
                for i in 0..4 {
                    two(i * 32, i * 32 + 16, i * 32, seed);
                }
                acc = acc.map(avalanche);
                let mut two = |one: usize, other: usize, at: usize, seed: u64| {
                    acc[0] = acc[0].wrapping_add(mix(d, one, at, seed)) ^ w64(d, other).wrapping_add(w64(d, other + 8));
                    acc[1] = acc[1].wrapping_add(mix(d, other, at + 16, seed)) ^ w64(d, one).wrapping_add(w64(d, one + 8));
                };
                for i in 4..n >> 5 {
                    two(i * 32, i * 32 + 16, (i - 4) * 32 + 3, seed);
                }
                two(n - 16, n - 32, 103, seed.wrapping_neg());
            }
            let low = acc[0].wrapping_add(acc[1]);
            let high = acc[0]
                .wrapping_mul(P1)
                .wrapping_add(acc[1].wrapping_mul(P4))
                .wrapping_add((n as u64).wrapping_sub(seed).wrapping_mul(P2));
            (avalanche(low), avalanche(high).wrapping_neg())
        }
    }
}
/// XXH3 of up to 240 bytes.
fn short_64(d: &[u8], seed: u64) -> u64 {
    let (n, s) = (d.len(), &SECRET);
    match n {
        0 => avalanche_64(seed ^ w64(s, 56) ^ w64(s, 64)),
        1..=3 => avalanche_64((w32(s, 0) ^ w32(s, 4)).wrapping_add(seed) ^ combined(d)),
        4..=8 => {
            let combined = w32(d, n - 4) | w32(d, 0) << 32;
            let mut x = (w64(s, 8) ^ w64(s, 16)).wrapping_sub(modified(seed)) ^ combined;
            x ^= x.rotate_left(49) ^ x.rotate_left(24);
            x = x.wrapping_mul(MX2);
            x ^= (x >> 35).wrapping_add(n as u64);
            x = x.wrapping_mul(MX2);
            x ^ x >> 28
        }
        9..=16 => {
            let low = (w64(s, 24) ^ w64(s, 32)).wrapping_add(seed) ^ w64(d, 0);
            let high = (w64(s, 40) ^ w64(s, 48)).wrapping_sub(seed) ^ w64(d, n - 8);
            avalanche((n as u64).wrapping_add(low.swap_bytes()).wrapping_add(high).wrapping_add(folded(low, high)))
        }
        _ => {
            let mut acc = (n as u64).wrapping_mul(P1);
            if n <= 128 {
                for i in (0..=(n - 1) >> 5).rev() {
                    acc = acc.wrapping_add(mix(d, i * 16, i * 32, seed));
                    acc = acc.wrapping_add(mix(d, n - i * 16 - 16, i * 32 + 16, seed));
                }
            } else {
                acc = avalanche((0..8).fold(acc, |acc, i| acc.wrapping_add(mix(d, i * 16, i * 16, seed))));
                acc = (8..n >> 4).fold(acc, |acc, i| acc.wrapping_add(mix(d, i * 16, (i - 8) * 16 + 3, seed)));
                acc = acc.wrapping_add(mix(d, n - 16, 119, seed));
            }
            avalanche(acc)
        }
    }
}
fn combined(d: &[u8]) -> u64 {
    let n = d.len();
    u64::from(u32::from_le_bytes([d[n - 1], n as u8, d[0], d[n >> 1]]))
}
fn modified(seed: u64) -> u64 {
    seed ^ u64::from((seed as u32).swap_bytes()) << 32
}
fn mix(d: &[u8], from: usize, at: usize, seed: u64) -> u64 {
    folded(
        w64(d, from) ^ w64(&SECRET, at).wrapping_add(seed),
        w64(d, from + 8) ^ w64(&SECRET, at + 8).wrapping_sub(seed),
    )
}

type Lanes = [u64; 8];
fn lanes(b: &[u8; 64]) -> Lanes {
    let words = b.as_chunks::<8>().0;
    std::array::from_fn(|i| u64::from_le_bytes(words[i]))
}
#[inline(always)]
fn accumulate(acc: &mut Lanes, stripe: &[u8; 64], key: &Lanes) {
    let stripe = lanes(stripe);
    for i in 0..8 {
        let value = stripe[i] ^ key[i];
        acc[i] = acc[i].wrapping_add(stripe[i ^ 1]).wrapping_add(low(value).wrapping_mul(value >> 32));
    }
}

/// The secret of a seed, cut as the stripes of a block need it.
#[derive(Clone)]
pub struct Key {
    seed: u64,
    secret: [u8; 192],
    stripes: [Lanes; 16],
    last: Lanes,
}
impl Key {
    pub fn new(seed: u64) -> Self {
        let mut secret = SECRET;
        for (i, word) in secret.as_chunks_mut::<8>().0.iter_mut().enumerate() {
            let n = u64::from_le_bytes(*word);
            *word = if i % 2 == 0 { n.wrapping_add(seed) } else { n.wrapping_sub(seed) }.to_le_bytes();
        }
        let at = |at: usize| secret[at..].first_chunk::<64>().map_or([0; 8], lanes);
        Self { seed, stripes: std::array::from_fn(|i| at(i * 8)), last: at(128), secret }
    }
    fn block(&self, acc: &mut Lanes, block: &[u8; BLOCK]) {
        for (stripe, key) in std::iter::zip(block.as_chunks::<64>().0, &self.stripes) {
            accumulate(acc, stripe, key);
        }
        for (a, key) in std::iter::zip(acc, &self.last) {
            *a = (*a ^ *a >> 47 ^ key).wrapping_mul(P32_1);
        }
    }
    fn merge(&self, acc: &Lanes, first: u64, at: usize) -> u64 {
        let sum = (0..4).fold(first, |sum, i| {
            let key = |j: usize| acc[i * 2 + j] ^ w64(&self.secret, at + i * 16 + j * 8);
            sum.wrapping_add(folded(key(0), key(1)))
        });
        avalanche(sum)
    }
    /// The last block, of 1 to 1,024 bytes, and the last 64 bytes of all N.
    fn end(&self, mut acc: Lanes, block: &[u8], tail: &[u8; 64], n: u64) -> (u64, u64) {
        let stripes = (block.len() - 1) / 64;
        for (stripe, key) in std::iter::zip(block.as_chunks::<64>().0, &self.stripes).take(stripes) {
            accumulate(&mut acc, stripe, key);
        }
        accumulate(&mut acc, tail, &self.secret[192 - 71..].first_chunk::<64>().map_or([0; 8], lanes));
        (self.merge(&acc, n.wrapping_mul(P1), 11), self.merge(&acc, !n.wrapping_mul(P2), 192 - 75))
    }
    /// Both halves of the sum of DATA. XXH3 is the first, but for short data, where it has steps of its own.
    fn sum(&self, data: &[u8]) -> (u64, u64) {
        let mut acc = START;
        let blocks = (data.len() - 1) / BLOCK;
        let (first, rest) = data.split_at(blocks * BLOCK);
        for block in first.as_chunks::<BLOCK>().0 {
            self.block(&mut acc, block);
        }
        self.end(acc, rest, data.last_chunk().unwrap_or(&[0; 64]), data.len() as u64)
    }
    pub fn xxh3(&self, data: &[u8]) -> [u8; 8] {
        if data.len() <= 240 { short_64(data, self.seed) } else { self.sum(data).0 }.to_le_bytes()
    }
    pub fn xxh128(&self, data: &[u8]) -> [u8; 16] {
        let (low, high) = if data.len() <= 240 { short_128(data, self.seed) } else { self.sum(data) };
        (u128::from(high) << 64 | u128::from(low)).to_le_bytes()
    }
}
const START: Lanes = [P32_3, P1, P2, P3, P4, P32_2, P5, P32_1];

/// XXH3 and XXH128 of data that comes in parts, with the seed 0.
pub struct Xxh3 {
    key: &'static Key,
    acc: Lanes,
    n: u64,
    /// The 64 bytes ahead of the block that waits, and its HELD bytes.
    held: Box<[u8; 64 + BLOCK]>,
    waiting: usize,
}
impl Default for Xxh3 {
    fn default() -> Self {
        static PLAIN: std::sync::LazyLock<Key> = std::sync::LazyLock::new(|| Key::new(0));
        Self { key: &PLAIN, acc: START, n: 0, held: Box::new([0; 64 + BLOCK]), waiting: 0 }
    }
}
impl Xxh3 {
    pub fn add(&mut self, mut data: &[u8]) {
        self.n = self.n.wrapping_add(data.len() as u64);
        // A block is mixed in only when more comes behind it, because the last one ends differently.
        while !data.is_empty() {
            if self.waiting == BLOCK {
                if let Some(block) = self.held[64..].first_chunk::<BLOCK>() {
                    self.key.block(&mut self.acc, block);
                }
                self.held.copy_within(BLOCK.., 0);
                self.waiting = 0;
            }
            if self.waiting == 0 && data.len() > BLOCK {
                let blocks = (data.len() - 1) / BLOCK;
                let (first, rest) = data.split_at(blocks * BLOCK);
                for block in first.as_chunks::<BLOCK>().0 {
                    self.key.block(&mut self.acc, block);
                }
                self.held[..64].copy_from_slice(&first[first.len() - 64..]);
                data = rest;
            }
            let (part, rest) = data.split_at(data.len().min(BLOCK - self.waiting));
            self.held[64 + self.waiting..][..part.len()].copy_from_slice(part);
            self.waiting += part.len();
            data = rest;
        }
    }
    fn end(&self) -> (u64, u64) {
        let all = &self.held[..64 + self.waiting];
        self.key.end(self.acc, &all[64..], all.last_chunk().unwrap_or(&[0; 64]), self.n)
    }
    pub fn xxh3(&self) -> [u8; 8] {
        if self.n <= 240 { short_64(&self.held[64..64 + self.waiting], 0) } else { self.end().0 }.to_le_bytes()
    }
    pub fn xxh128(&self) -> [u8; 16] {
        let (low, high) =
            if self.n <= 240 { short_128(&self.held[64..64 + self.waiting], 0) } else { self.end() };
        (u128::from(high) << 64 | u128::from(low)).to_le_bytes()
    }
}

fn round(acc: u64, lane: u64) -> u64 {
    acc.wrapping_add(lane.wrapping_mul(P2)).rotate_left(31).wrapping_mul(P1)
}
pub struct Xxh64 {
    seed: u64,
    acc: [u64; 4],
    n: u64,
    held: [u8; 32],
}
impl Xxh64 {
    pub fn new(seed: u64) -> Self {
        let first = seed.wrapping_add(P1).wrapping_add(P2);
        Self { seed, acc: [first, seed.wrapping_add(P2), seed, seed.wrapping_sub(P1)], n: 0, held: [0; 32] }
    }
    fn stripe(&mut self, stripe: &[u8; 32]) {
        let words = stripe.as_chunks::<8>().0;
        for (acc, word) in std::iter::zip(&mut self.acc, words) {
            *acc = round(*acc, u64::from_le_bytes(*word));
        }
    }
    pub fn add(&mut self, mut data: &[u8]) {
        let waiting = self.n as usize % 32;
        self.n = self.n.wrapping_add(data.len() as u64);
        if waiting > 0 {
            let (part, rest) = data.split_at(data.len().min(32 - waiting));
            self.held[waiting..][..part.len()].copy_from_slice(part);
            data = rest;
            if waiting + part.len() < 32 {
                return;
            }
            let held = self.held;
            self.stripe(&held);
        }
        let (stripes, rest) = data.as_chunks::<32>();
        for stripe in stripes {
            self.stripe(stripe);
        }
        self.held[..rest.len()].copy_from_slice(rest);
    }
    pub fn finish(&self) -> [u8; 8] {
        let mut x = self.seed.wrapping_add(P5);
        if self.n >= 32 {
            x = std::iter::zip(self.acc, [1, 7, 12, 18]).fold(0, |x: u64, (acc, n)| x.wrapping_add(acc.rotate_left(n)));
            x = self.acc.iter().fold(x, |x, acc| (x ^ round(0, *acc)).wrapping_mul(P1).wrapping_add(P4));
        }
        x = x.wrapping_add(self.n);
        let (words, mut rest) = self.held[..self.n as usize % 32].as_chunks::<8>();
        for word in words {
            x = (x ^ round(0, u64::from_le_bytes(*word))).rotate_left(27).wrapping_mul(P1).wrapping_add(P4);
        }
        if let Some((word, more)) = rest.split_first_chunk::<4>() {
            x = (x ^ u64::from(u32::from_le_bytes(*word)).wrapping_mul(P1)).rotate_left(23).wrapping_mul(P2).wrapping_add(P3);
            rest = more;
        }
        for byte in rest {
            x = (x ^ u64::from(*byte).wrapping_mul(P5)).rotate_left(11).wrapping_mul(P1);
        }
        avalanche_64(x).to_le_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::{Key, Xxh3, Xxh64};

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().rev().map(|b| format!("{b:02x}")).collect()
    }
    /// The sums of the bytes 0, 1, 2, ... of each length, that python3-xxhash made in Debian 13
    /// (reference/xxh.py): with the seed 0, whole and in parts, and with a seed below 0.
    #[test]
    fn sums_of_each_kind_of_length() {
        let data: Vec<u8> = (0..70_000_u32).map(|n| (n.wrapping_mul(2_654_435_761) >> 13) as u8).collect();
        let (zero, seed) = (Key::new(0), -559_038_737_i64 as u64);
        let seeded = Key::new(seed);
        for line in include_str!("../tests/xxh.txt").lines() {
            let words: Vec<&str> = line.split(' ').collect();
            let data = &data[..words[0].parse().expect("a length")];
            let (mut three, mut four) = (Xxh3::default(), Xxh64::new(0));
            for part in data.chunks(777) {
                three.add(part);
                four.add(part);
            }
            let mut other = Xxh64::new(seed);
            other.add(data);
            let ours = [
                hex(&four.finish()), hex(&three.xxh3()), hex(&three.xxh128()), hex(&zero.xxh3(data)), hex(&zero.xxh128(data)),
                hex(&other.finish()), hex(&seeded.xxh3(data)), hex(&seeded.xxh128(data)),
            ];
            let theirs = [words[1], words[2], words[3], words[2], words[3], words[4], words[5], words[6]];
            assert_eq!(ours, theirs, "{} bytes", data.len());
        }
    }
}
