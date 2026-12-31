//! Unkeyed sequential BLAKE2s with 32 bytes, RFC 7693 sections 2 and 3.
use crate::{blake2b::SIGMA, sha::IV256, Digest};

pub(super) struct Blake {
    state: [u32; 8],
    block: [u8; 64],
    used: usize,
    bytes: u64,
}
impl Blake {
    pub(super) fn new() -> Self {
        let mut state = IV256;
        state[0] ^= 0x01010000 | 32;
        Self {
            state,
            block: [0; 64],
            used: 0,
            bytes: 0,
        }
    }
    fn compress(&mut self, block: &[u8; 64], last: bool) {
        let m: [u32; 16] = std::array::from_fn(|i| u32::from_le_bytes(block.as_chunks().0[i]));
        let mut v = [0; 16];
        v[..8].copy_from_slice(&self.state);
        v[8..].copy_from_slice(&IV256);
        v[12] ^= self.bytes as u32;
        v[13] ^= (self.bytes >> 32) as u32;
        if last {
            v[14] = !v[14];
        }
        let mut mix = |a: usize, b: usize, c: usize, d: usize, x: u32, y: u32| {
            for (word, first, second) in [(x, 16, 12), (y, 8, 7)] {
                v[a] = v[a].wrapping_add(v[b]).wrapping_add(word);
                v[d] = (v[d] ^ v[a]).rotate_right(first);
                v[c] = v[c].wrapping_add(v[d]);
                v[b] = (v[b] ^ v[c]).rotate_right(second);
            }
        };
        for s in &SIGMA {
            for i in 0..4 {
                mix(i, 4 + i, 8 + i, 12 + i, m[s[2 * i]], m[s[2 * i + 1]]);
            }
            for i in 0..4 {
                let (b, c, d) = (4 + (i + 1) % 4, 8 + (i + 2) % 4, 12 + (i + 3) % 4);
                mix(i, b, c, d, m[s[8 + 2 * i]], m[s[9 + 2 * i]]);
            }
        }
        for (i, own) in self.state.iter_mut().enumerate() {
            *own ^= v[i] ^ v[i + 8];
        }
    }
}
impl Digest for Blake {
    fn update(&mut self, mut data: &[u8]) {
        // Even a full block waits until another byte tells that it is not the last one.
        while self.used + data.len() > 64 {
            let (first, rest) = data.split_at(64 - self.used);
            self.block[self.used..].copy_from_slice(first);
            self.bytes += 64;
            let block = self.block;
            self.compress(&block, false);
            self.used = 0;
            data = rest;
        }
        self.block[self.used..][..data.len()].copy_from_slice(data);
        self.used += data.len();
    }
    fn finish(mut self: Box<Self>) -> Vec<u8> {
        self.block[self.used..].fill(0);
        self.bytes += self.used as u64;
        let block = self.block;
        self.compress(&block, true);
        self.state.into_iter().flat_map(u32::to_le_bytes).collect()
    }
}
