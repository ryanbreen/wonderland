//! Unkeyed sequential BLAKE2b, RFC 7693 §§2–3.
use crate::sha::IV512;

pub(super) const SIGMA: [[usize; 16]; 10] = [
    [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15],
    [14, 10, 4, 8, 9, 15, 13, 6, 1, 12, 0, 2, 11, 7, 5, 3],
    [11, 8, 12, 0, 5, 2, 15, 13, 10, 14, 3, 6, 7, 1, 9, 4],
    [7, 9, 3, 1, 13, 12, 11, 14, 2, 6, 5, 10, 4, 0, 15, 8],
    [9, 0, 5, 7, 2, 4, 10, 15, 14, 1, 11, 12, 6, 8, 3, 13],
    [2, 12, 6, 10, 0, 11, 8, 3, 4, 13, 7, 5, 15, 14, 1, 9],
    [12, 5, 1, 15, 14, 13, 4, 10, 0, 7, 6, 3, 9, 2, 8, 11],
    [13, 11, 7, 14, 12, 1, 3, 9, 5, 0, 15, 4, 8, 6, 2, 10],
    [6, 15, 14, 9, 11, 3, 0, 8, 12, 2, 13, 7, 1, 4, 10, 5],
    [10, 2, 8, 4, 7, 6, 1, 5, 15, 11, 9, 14, 3, 12, 13, 0],
];

/// Four of G at once, one in each column (section 3.1).
#[inline(always)]
fn mix([a, b, c, d]: &mut [[u64; 4]; 4], x: [u64; 4], y: [u64; 4]) {
    fn add(a: [u64; 4], b: [u64; 4]) -> [u64; 4] {
        std::array::from_fn(|i| a[i].wrapping_add(b[i]))
    }
    fn turn(a: [u64; 4], b: [u64; 4], by: u32) -> [u64; 4] {
        std::array::from_fn(|i| (a[i] ^ b[i]).rotate_right(by))
    }
    for (words, r, s) in [(x, 32, 24), (y, 16, 63)] {
        *a = add(add(*a, words), *b);
        *d = turn(*d, *a, r);
        *c = add(*c, *d);
        *b = turn(*b, *c, s);
    }
}

/// F of section 3.2 for each block. `bytes` counts all bytes up to the end of the first.
fn compress(h: &mut [u64; 8], blocks: &[[u8; 128]], bytes: u128, last: bool) {
    bu_sys::newer(
        #[inline(always)]
        || {
            for (at, block) in blocks.iter().enumerate() {
                one(h, block, bytes + 128 * at as u128, last);
            }
        },
    );
}

#[inline(always)]
fn one(h: &mut [u64; 8], block: &[u8; 128], bytes: u128, last: bool) {
    let m: [u64; 16] = std::array::from_fn(|i| u64::from_le_bytes(block.as_chunks().0[i]));
    let mut v = [[0; 4]; 4];
    v.as_flattened_mut()[..8].copy_from_slice(h);
    v.as_flattened_mut()[8..].copy_from_slice(&IV512);
    v[3][0] ^= bytes as u64;
    v[3][1] ^= (bytes >> 64) as u64;
    if last {
        v[3][2] = !v[3][2];
    }
    macro_rules! rounds {
        ($($r:literal)*) => {$(
            let s = const { &SIGMA[$r] };
            mix(
                &mut v,
                [m[s[0]], m[s[2]], m[s[4]], m[s[6]]],
                [m[s[1]], m[s[3]], m[s[5]], m[s[7]]],
            );
            // The diagonals become columns, and go back.
            let [a, [e, f, g, h], [i, j, k, l], [m0, n, o, p]] = v;
            v = [a, [f, g, h, e], [k, l, i, j], [p, m0, n, o]];
            mix(
                &mut v,
                [m[s[8]], m[s[10]], m[s[12]], m[s[14]]],
                [m[s[9]], m[s[11]], m[s[13]], m[s[15]]],
            );
            let [a, [f, g, h, e], [k, l, i, j], [p, m0, n, o]] = v;
            v = [a, [e, f, g, h], [i, j, k, l], [m0, n, o, p]];
        )*};
    }
    rounds!(0 1 2 3 4 5 6 7 8 9 0 1);
    for (i, h) in h.iter_mut().enumerate() {
        *h ^= v[i / 4][i % 4] ^ v[2 + i / 4][i % 4];
    }
}

pub(super) struct Blake {
    h: [u64; 8],
    bytes: u128,
    block: [u8; 128],
    used: usize,
    output: usize,
}

impl Blake {
    pub(super) fn new(output: usize) -> Self {
        let mut h = IV512;
        h[0] ^= 0x01010000 | output as u64;
        Self {
            h,
            bytes: 0,
            block: [0; 128],
            used: 0,
            output,
        }
    }
}

impl crate::Digest for Blake {
    fn update(&mut self, mut data: &[u8]) {
        // Keep even a full block until another byte proves it is nonfinal.
        if self.used + data.len() > 128 {
            if self.used > 0 {
                let (first, rest) = data.split_at(128 - self.used);
                self.block[self.used..].copy_from_slice(first);
                self.bytes += 128;
                compress(&mut self.h, &[self.block], self.bytes, false);
                self.used = 0;
                data = rest;
            }
            let (blocks, _) = data[..data.len().saturating_sub(1)].as_chunks();
            compress(&mut self.h, blocks, self.bytes + 128, false);
            self.bytes += 128 * blocks.len() as u128;
            data = &data[128 * blocks.len()..];
        }
        self.block[self.used..self.used + data.len()].copy_from_slice(data);
        self.used += data.len();
    }
    fn finish(mut self: Box<Self>) -> Vec<u8> {
        self.block[self.used..].fill(0);
        self.bytes += self.used as u128;
        compress(&mut self.h, &[self.block], self.bytes, true);
        self.h
            .into_iter()
            .flat_map(u64::to_le_bytes)
            .take(self.output)
            .collect()
    }
}
