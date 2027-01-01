//! Poly1305 one-time authenticator (RFC 8439 section 2.5).
//!
//! The sum is kept in words of 64 bits, the last of which holds the few bits
//! above 2^128. Blocks are processed with the same operations whatever their
//! contents, and the final reduction selects between h and h - p with a
//! mask rather than a branch, so timing depends only on the message length.

use bu_sys::poly1305 as wide;

const CLAMP: u128 = 0x0fff_fffc_0fff_fffc_0fff_fffc_0fff_ffff;

pub struct Poly1305 {
    r: [u64; 2],
    s: u128,
    h: [u64; 3],
    /// Powers of r, for four blocks at a time, once there was a part long enough for that.
    powers: Option<wide::Powers>,
}

impl Poly1305 {
    /// The key is r and then s.
    pub fn new(key: &[u8; 32]) -> Self {
        let half = |at: usize| u128::from_le_bytes(*key[at..].first_chunk().unwrap());
        let r = half(0) & CLAMP;
        Self {
            r: [r as u64, (r >> 64) as u64],
            s: half(16),
            h: [0; 3],
            powers: None,
        }
    }

    /// Add whole blocks of the message.
    #[inline]
    pub fn whole(&mut self, blocks: &[[u8; 16]]) {
        let mut rest = blocks;
        if blocks.len() >= 16 && wide::is_wide() {
            let powers = self.powers.get_or_insert_with(|| {
                let first = [self.r[0], self.r[1], 0];
                let mut next = Self {
                    h: first,
                    powers: None,
                    ..*self
                };
                wide::powers(std::array::from_fn(|i| {
                    if i > 0 {
                        // Zero plus the power before, times r.
                        next.blocks(&[[0; 16]], 0);
                    }
                    next.h
                }))
            });
            let fours;
            (fours, rest) = blocks.as_chunks();
            wide::add(&mut self.h, powers, fours);
        }
        self.blocks(rest, 1);
    }

    /// Add blocks, each with the bit `top` above its last byte.
    #[inline]
    fn blocks(&mut self, blocks: &[[u8; 16]], top: u64) {
        let product = |a: u64, b: u64| u128::from(a).wrapping_mul(u128::from(b));
        let [r0, r1] = self.r;
        // The lowest two bits of r1 are clear, and 2^130 is 5 modulo p. So 2^128
        // times r1 is five times a quarter of it.
        let s1 = r1.wrapping_add(r1 >> 2);
        let [mut h0, mut h1, mut h2] = self.h;
        for block in blocks {
            let m = u128::from_le_bytes(*block);
            let d0 = u128::from(h0).wrapping_add(u128::from(m as u64));
            let d1 = u128::from(h1).wrapping_add(m >> 64).wrapping_add(d0 >> 64);
            (h0, h1) = (d0 as u64, d1 as u64);
            h2 = h2.wrapping_add((d1 >> 64) as u64).wrapping_add(top);

            // h2 stays below 8, and r0, r1, and s1 below 2^61, so no sum is
            // too large for its word.
            let d0 = product(h0, r0).wrapping_add(product(h1, s1));
            let d1 = product(h0, r1).wrapping_add(product(h1, r0));
            let d1 = d1.wrapping_add(product(h2, s1)).wrapping_add(d0 >> 64);
            let d2 = h2.wrapping_mul(r0).wrapping_add((d1 >> 64) as u64);
            // What is above 2^130 comes back five times.
            let over = (d2 >> 2).wrapping_add(d2 & !3);
            let d0 = u128::from(d0 as u64).wrapping_add(u128::from(over));
            let d1 = u128::from(d1 as u64).wrapping_add(d0 >> 64);
            (h0, h1) = (d0 as u64, d1 as u64);
            h2 = (d2 & 3).wrapping_add((d1 >> 64) as u64);
        }
        self.h = [h0, h1, h2];
    }

    /// Add a part of the message that ends with a whole block, or whose last block
    /// is filled up with zeros, as RFC 8439 section 2.8 has it.
    pub fn padded(&mut self, part: &[u8]) {
        let (blocks, rest) = part.as_chunks::<16>();
        self.whole(blocks);
        if !rest.is_empty() {
            let mut last = [0; 16];
            last[..rest.len()].copy_from_slice(rest);
            self.blocks(&[last], 1);
        }
    }

    /// Add the last part of the message, which can end anywhere.
    pub fn last(&mut self, part: &[u8]) {
        let (blocks, rest) = part.as_chunks::<16>();
        self.whole(blocks);
        if !rest.is_empty() {
            let mut last = [0; 16];
            last[..rest.len()].copy_from_slice(rest);
            last[rest.len()] = 1;
            self.blocks(&[last], 0);
        }
    }

    pub fn finish(self) -> [u8; 16] {
        let [h0, h1, h2] = self.h;
        let h = u128::from(h0) | u128::from(h1) << 64;
        // h + 5 has a bit at 2^130 or above if h is p or more. Then that sum is
        // h - p, but for the bits that the tag leaves out.
        let (g, carry) = h.overflowing_add(5);
        let above = h2.wrapping_add(u64::from(carry)) >> 2;
        let use_g = std::hint::black_box(u128::from(above & 1).wrapping_neg());
        ((h & !use_g) | (g & use_g))
            .wrapping_add(self.s)
            .to_le_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bytes;

    /// The tag of a message of any size (RFC 8439 section 2.5.1).
    fn tag(key: &[u8], message: &[u8]) -> [u8; 16] {
        let mut mac = Poly1305::new(key.try_into().unwrap());
        mac.last(message);
        mac.finish()
    }

    /// RFC 8439 section 2.5.2, and those of appendix A.3 that reach the edges of
    /// the arithmetic (7 to 10).
    #[test]
    fn examples_of_rfc_8439() {
        for (r, s, message, want) in [
            (
                "85d6be7857556d337f4452fe42d506a8",
                "0103808afb0db2fd4abff6af4149f51b",
                "43727970746f6772617068696320466f72756d2052657365617263682047726f7570",
                "a8061dc1305136c6c22b8baf0c0127a9",
            ),
            (
                "02000000000000000000000000000000",
                "00000000000000000000000000000000",
                "ffffffffffffffffffffffffffffffff",
                "03000000000000000000000000000000",
            ),
            (
                "02000000000000000000000000000000",
                "ffffffffffffffffffffffffffffffff",
                "02000000000000000000000000000000",
                "03000000000000000000000000000000",
            ),
            (
                "01000000000000000000000000000000",
                "00000000000000000000000000000000",
                concat!(
                    "fffffffffffffffffffffffffffffffff0ffffffffffffffffffffffffffffff",
                    "11000000000000000000000000000000"
                ),
                "05000000000000000000000000000000",
            ),
            (
                "01000000000000000000000000000000",
                "00000000000000000000000000000000",
                concat!(
                    "fffffffffffffffffffffffffffffffffbfefefefefefefefefefefefefefefe",
                    "01010101010101010101010101010101"
                ),
                "00000000000000000000000000000000",
            ),
            (
                "02000000000000000000000000000000",
                "00000000000000000000000000000000",
                "fdffffffffffffffffffffffffffffff",
                "faffffffffffffffffffffffffffffff",
            ),
            (
                "01000000000000000400000000000000",
                "00000000000000000000000000000000",
                concat!(
                    "e33594d7505e43b900000000000000003394d7505e4379cd0100000000000000",
                    "0000000000000000000000000000000001000000000000000000000000000000"
                ),
                "14000000000000005500000000000000",
            ),
        ] {
            let key = [bytes(r), bytes(s)].concat();
            assert_eq!(tag(&key, &bytes(message))[..], bytes(want), "{message}");
        }
    }

    /// Four blocks side by side give the same tag as one after the other, from any sum before, with
    /// every number of blocks up to 69 and a second part after that.
    #[test]
    fn both_ways_agree() {
        for round in 0..210usize {
            let mut random = vec![0; 32 + 24 + 16 * (round % 70)];
            bu_sys::random_bytes(&mut random).unwrap();
            match round / 70 {
                0 => random.fill(255),
                // Runs of ones carry the farthest.
                1 => random
                    .iter_mut()
                    .filter(|b| **b % 3 > 0)
                    .for_each(|b| *b = 255),
                _ => {}
            }
            let (key, rest) = random.split_at(32);
            let (first, blocks) = rest.split_at(24);
            let blocks = blocks.as_chunks::<16>().0;
            let mut h: [u64; 3] =
                std::array::from_fn(|i| u64::from_le_bytes(*first[8 * i..].first_chunk().unwrap()));
            // The modulus and its neighbors, which a sum can be before it ends.
            match round % 7 {
                0..5 => h = [u64::MAX - 7 + round as u64 % 7, u64::MAX, 3],
                _ => h[2] &= 7,
            }
            let [mut one, mut two] = [(); 2].map(|()| {
                let mut own = Poly1305::new(key.try_into().unwrap());
                own.h = h;
                own
            });
            for _ in 0..2 {
                one.whole(blocks);
                two.blocks(blocks, 1);
            }
            assert_eq!(one.finish(), two.finish(), "{round}");
        }
    }

    /// The same as arithmetic with bytes, digit by digit.
    #[test]
    fn against_long_multiplication() {
        // Both numbers and the results have their lowest digit first.
        fn reduced(mut x: Vec<u32>) -> Vec<u32> {
            for _ in 0..3 {
                // 2^130 is 5, so 2^136 is 320.
                while x.len() > 17 {
                    let high = x.split_off(17);
                    for (i, digit) in high.into_iter().enumerate() {
                        x[i] += 320 * digit;
                    }
                }
                let mut carry = 0;
                for digit in &mut x {
                    carry += *digit;
                    *digit = carry & 255;
                    carry >>= 8;
                }
                while carry > 0 {
                    x.push(carry & 255);
                    carry >>= 8;
                }
            }
            let over = x[16] >> 2;
            x[16] &= 3;
            x[0] += 5 * over;
            for i in 0..16 {
                x[i + 1] += x[i] >> 8;
                x[i] &= 255;
            }
            x
        }
        for round in 0..200u8 {
            let mut random = vec![0; 32 + usize::from(round)];
            bu_sys::random_bytes(&mut random).unwrap();
            if round % 3 == 0 {
                random[..32].fill(255);
                random[32..].iter_mut().for_each(|b| *b |= 0xfe);
            }
            let (key, message) = random.split_at(32);
            let r = u128::from_le_bytes(key[..16].try_into().unwrap()) & CLAMP;
            let r = r.to_le_bytes();
            let mut h = vec![0u32; 17];
            for block in message.chunks(16) {
                for (digit, byte) in h.iter_mut().zip(block.iter().chain(&[1])) {
                    *digit += u32::from(*byte);
                }
                let mut product = vec![0; 33];
                for (i, a) in h.iter().enumerate() {
                    for (j, b) in r.iter().enumerate() {
                        product[i + j] += a * u32::from(*b);
                    }
                }
                h = reduced(product);
            }
            // Take p away if that leaves something.
            let mut less = h.clone();
            less[0] += 5;
            for i in 0..16 {
                less[i + 1] += less[i] >> 8;
                less[i] &= 255;
            }
            if less[16] > 3 {
                h = less;
            }
            let h: Vec<u8> = h[..16].iter().map(|digit| *digit as u8).collect();
            let h = u128::from_le_bytes(h.try_into().unwrap());
            let s = u128::from_le_bytes(key[16..].try_into().unwrap());
            assert_eq!(
                tag(key, message),
                h.wrapping_add(s).to_le_bytes(),
                "{round}"
            );
        }
    }
}
