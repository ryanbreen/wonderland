//! Adapted from Breenix libs/libbreenix/src/crypto/md5.rs.
//! Md5 message digest, specified in RFC 1321.
//! Provided for protocol interoperability.

use crate::Digest;
use bu_sys::Settled;

#[derive(Clone)]
pub struct Md5 {
    state: [u32; 4],
    buffer: [u8; 64],
    used: usize,
    length: u64,
}

impl Md5 {
    pub fn new() -> Self {
        Self {
            state: [0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476],
            buffer: [0; 64],
            used: 0,
            length: 0,
        }
    }

    pub fn digest(mut self) -> [u8; 16] {
        let bits = self.length.wrapping_mul(8).to_le_bytes();
        let mut padding = [0u8; 64];
        padding[0] = 0x80;
        let pad_len = if self.used < 56 {
            56 - self.used
        } else {
            120 - self.used
        };
        self.update(&padding[..pad_len]);
        self.update(&bits);
        let mut result = [0u8; 16];
        for (out, word) in result.chunks_exact_mut(4).zip(self.state) {
            out.copy_from_slice(&word.to_le_bytes());
        }
        result
    }
}

impl Default for Md5 {
    fn default() -> Self {
        Self::new()
    }
}

impl Digest for Md5 {
    fn update(&mut self, mut data: &[u8]) {
        self.length = self.length.wrapping_add(data.len() as u64);
        while !data.is_empty() {
            if self.used == 0 && data.len() >= 64 {
                let (blocks, rest) = data.as_chunks();
                compress(&mut self.state, blocks);
                data = rest;
                continue;
            }
            let count = (64 - self.used).min(data.len());
            self.buffer[self.used..self.used + count].copy_from_slice(&data[..count]);
            self.used += count;
            data = &data[count..];
            if self.used == 64 {
                compress(&mut self.state, &[self.buffer]);
                self.used = 0;
            }
        }
    }

    fn finish(self: Box<Self>) -> Vec<u8> {
        self.digest().to_vec()
    }
    fn twin(&self) -> Option<Box<dyn Digest>> {
        Some(Box::new(self.clone()))
    }
}

fn compress(state: &mut [u32; 4], blocks: &[[u8; 64]]) {
    const T: [u32; 64] = [
        0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613,
        0xfd469501, 0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193,
        0xa679438e, 0x49b40821, 0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d,
        0x02441453, 0xd8a1e681, 0xe7d3fbc8, 0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed,
        0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a, 0xfffa3942, 0x8771f681, 0x6d9d6122,
        0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70, 0x289b7ec6, 0xeaa127fa,
        0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665, 0xf4292244,
        0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
        0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb,
        0xeb86d391,
    ];
    let [mut a, mut b, mut c, mut d] = *state;
    for block in blocks {
        let words: &[[u8; 4]; 16] = block.as_chunks().0.try_into().unwrap();
        let before = [a, b, c, d];
        // Four steps give each register back its place. `b` is the result of the step before, and
        // comes last into each sum, so that the rest is ready when it is. No step can start
        // without the one before, so the length of that chain is all that counts.
        macro_rules! steps {
            ($first:expr, $times:expr, $plus:expr, $shifts:expr, $f:expr) => {
                for j in ($first..$first + 16).step_by(4) {
                    let at = |i: usize| {
                        u32::from_le_bytes(words[($times * i + $plus) % 16]).wrapping_add(T[i])
                    };
                    let f = $f;
                    a = f(a.wrapping_add(at(j)), b, c, d)
                        .rotate_left($shifts[0])
                        .wrapping_add(b);
                    d = f(d.wrapping_add(at(j + 1)), a, b, c)
                        .rotate_left($shifts[1])
                        .wrapping_add(a);
                    c = f(c.wrapping_add(at(j + 2)), d, a, b)
                        .rotate_left($shifts[2])
                        .wrapping_add(d);
                    b = f(b.wrapping_add(at(j + 3)), c, d, a)
                        .rotate_left($shifts[3])
                        .wrapping_add(c);
                }
            };
        }
        steps!(
            0,
            1,
            0,
            [7, 12, 17, 22],
            |sum: u32, b: u32, c: u32, d: u32| sum.settled().wrapping_add(d ^ (b & (c ^ d)))
        );
        steps!(
            16,
            5,
            1,
            [5, 9, 14, 20],
            |sum: u32, b: u32, c: u32, d: u32| sum
                .wrapping_add(c & !d)
                .settled()
                .wrapping_add(b & d)
        );
        steps!(
            32,
            3,
            5,
            [4, 11, 16, 23],
            |sum: u32, b: u32, c: u32, d: u32| sum.settled().wrapping_add(b ^ (c ^ d).settled())
        );
        steps!(
            48,
            7,
            0,
            [6, 10, 15, 21],
            |sum: u32, b: u32, c: u32, d: u32| sum.settled().wrapping_add(c ^ (b | !d))
        );
        a = a.wrapping_add(before[0]);
        b = b.wrapping_add(before[1]);
        c = c.wrapping_add(before[2]);
        d = d.wrapping_add(before[3]);
    }
    *state = [a, b, c, d];
}
