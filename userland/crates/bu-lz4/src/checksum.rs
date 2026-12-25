//! Streaming XXH32 with a seed of zero, from the "xxHash fast digest algorithm"
//! specification (0.1.1).
const A: u32 = 0x9e37_79b1;
const B: u32 = 0x85eb_ca77;
const C: u32 = 0xc2b2_ae3d;
const D: u32 = 0x27d4_eb2f;
const E: u32 = 0x1656_67b1;

fn round(lane: u32, word: u32) -> u32 {
    lane.wrapping_add(word.wrapping_mul(B))
        .rotate_left(13)
        .wrapping_mul(A)
}

pub struct Hash {
    lanes: [u32; 4],
    count: u64,
    /// The last bytes, fewer than 16, that wait for more.
    tail: [u8; 16],
}
impl Hash {
    pub fn new() -> Self {
        Self {
            lanes: [A.wrapping_add(B), B, 0, A.wrapping_neg()],
            count: 0,
            tail: [0; 16],
        }
    }
    pub fn add(&mut self, mut bytes: &[u8]) {
        let waiting = self.count as usize % 16;
        self.count += bytes.len() as u64;
        if waiting != 0 {
            let more = bytes.len().min(16 - waiting);
            self.tail[waiting..][..more].copy_from_slice(&bytes[..more]);
            bytes = &bytes[more..];
            if waiting + more < 16 {
                return;
            }
            let tail = self.tail;
            self.stripes(&[tail]);
        }
        let (stripes, rest) = bytes.as_chunks();
        self.stripes(stripes);
        self.tail[..rest.len()].copy_from_slice(rest);
    }
    fn stripes(&mut self, stripes: &[[u8; 16]]) {
        let mut lanes = self.lanes;
        for stripe in stripes {
            let words = stripe.as_chunks().0;
            for (lane, word) in lanes.iter_mut().zip(words) {
                *lane = round(*lane, u32::from_le_bytes(*word));
            }
        }
        self.lanes = lanes;
    }
    pub fn finish(&self) -> u32 {
        let [a, b, c, d] = self.lanes;
        let mut sum = if self.count < 16 {
            E
        } else {
            (a.rotate_left(1))
                .wrapping_add(b.rotate_left(7))
                .wrapping_add(c.rotate_left(12))
                .wrapping_add(d.rotate_left(18))
        };
        sum = sum.wrapping_add(self.count as u32);
        let (words, bytes) = self.tail[..self.count as usize % 16].as_chunks();
        for word in words {
            sum = sum
                .wrapping_add(u32::from_le_bytes(*word).wrapping_mul(C))
                .rotate_left(17)
                .wrapping_mul(D);
        }
        for &byte in bytes {
            sum = sum
                .wrapping_add(u32::from(byte).wrapping_mul(E))
                .rotate_left(11)
                .wrapping_mul(A);
        }
        sum = (sum ^ sum >> 15).wrapping_mul(B);
        sum = (sum ^ sum >> 13).wrapping_mul(C);
        sum ^ sum >> 16
    }
}

pub fn of(bytes: &[u8]) -> u32 {
    let mut hash = Hash::new();
    hash.add(bytes);
    hash.finish()
}
