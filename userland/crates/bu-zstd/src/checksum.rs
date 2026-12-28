//! Streaming XXH64, seed zero (draft-josefsson-xxhash-00, section 4).
const A: u64 = 11400714785074694791;
const B: u64 = 14029467366897019727;
const C: u64 = 1609587929392839161;
const D: u64 = 9650029242287828579;
const E: u64 = 2870177450012600261;
fn round(a: u64, v: u64) -> u64 {
    a.wrapping_add(v.wrapping_mul(B))
        .rotate_left(31)
        .wrapping_mul(A)
}
fn word(b: &[u8]) -> u64 {
    u64::from_le_bytes(b[..8].try_into().unwrap())
}
#[inline(always)]
fn stripe(v: [u64; 4], b: &[u8; 32]) -> [u64; 4] {
    let words = b.as_chunks::<8>().0;
    std::array::from_fn(|i| round(v[i], u64::from_le_bytes(words[i])))
}
/// The checksum of a frame, as far as it was read.
pub struct Hash {
    v: [u64; 4],
    n: u64,
    /// The last bytes, fewer than 32, that wait for more.
    tail: [u8; 32],
}
impl Default for Hash {
    fn default() -> Self {
        Self::new()
    }
}
impl Hash {
    pub fn new() -> Self {
        Self {
            v: [A.wrapping_add(B), B, 0, A.wrapping_neg()],
            n: 0,
            tail: [0; 32],
        }
    }
    pub fn add(&mut self, mut b: &[u8]) {
        let waiting = self.n as usize % 32;
        self.n = self.n.wrapping_add(b.len() as u64);
        if waiting != 0 {
            let more = b.len().min(32 - waiting);
            self.tail[waiting..][..more].copy_from_slice(&b[..more]);
            b = &b[more..];
            if waiting + more < 32 {
                return;
            }
            self.v = stripe(self.v, &self.tail);
        }
        let (stripes, rest) = b.as_chunks::<32>();
        self.v = stripes.iter().fold(self.v, stripe);
        self.tail[..rest.len()].copy_from_slice(rest);
    }
    pub fn finish(self) -> u32 {
        let mut h = E;
        if self.n >= 32 {
            h = 0;
            for (a, r) in self.v.into_iter().zip([1, 7, 12, 18]) {
                h = h.wrapping_add(a.rotate_left(r))
            }
            for a in self.v {
                h = (h ^ round(0, a)).wrapping_mul(A).wrapping_add(D)
            }
        }
        h = h.wrapping_add(self.n);
        let mut b = &self.tail[..self.n as usize % 32];
        while b.len() >= 8 {
            h = (h ^ round(0, word(b)))
                .rotate_left(27)
                .wrapping_mul(A)
                .wrapping_add(D);
            b = &b[8..]
        }
        if b.len() >= 4 {
            h = (h ^ (u32::from_le_bytes(b[..4].try_into().unwrap()) as u64).wrapping_mul(A))
                .rotate_left(23)
                .wrapping_mul(B)
                .wrapping_add(C);
            b = &b[4..]
        }
        for &x in b {
            h = (h ^ (x as u64).wrapping_mul(E))
                .rotate_left(11)
                .wrapping_mul(A)
        }
        h = (h ^ (h >> 33)).wrapping_mul(B);
        h = (h ^ (h >> 29)).wrapping_mul(C);
        (h ^ (h >> 32)) as u32
    }
}
