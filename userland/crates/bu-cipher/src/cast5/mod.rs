//! CAST-128 with a key of 16 bytes (RFC 2144), for old files that nobody would write today. Its
//! tables are read by secret bytes, so the time that it takes can tell something about them.
mod boxes;
use boxes::BOXES;

/// The masks and the turns of the 16 rounds.
pub struct Cast5([(u32, u32); 16]);
impl Drop for Cast5 {
    fn drop(&mut self) {
        bu_sys::wipe(&mut self.0);
    }
}
/// The value of a table for a byte.
fn at(table: usize, byte: u8) -> u32 {
    BOXES[table - 1][usize::from(byte)]
}
/// Four bytes from `own`, changed by five others.
fn mixed(own: &[u8; 16], from: usize, by: [u8; 5], last: usize) -> [u8; 4] {
    let word = own[from..from + 4]
        .iter()
        .fold(0, |n, b| n << 8 | u32::from(*b));
    (word ^ at(5, by[0]) ^ at(6, by[1]) ^ at(7, by[2]) ^ at(8, by[3]) ^ at(last, by[4]))
        .to_be_bytes()
}
impl Cast5 {
    pub fn new(key: &[u8; 16]) -> Self {
        let mut x = *key;
        let mut z = [0; 16];
        let mut all = [0; 32];
        // Section 2.4: each half of the 32 subkeys comes from two changes there and two back.
        for half in all.chunks_exact_mut(16) {
            for (n, four) in half.chunks_exact_mut(4).enumerate() {
                if n % 2 == 0 {
                    let by = [x[13], x[15], x[12], x[14], x[8]];
                    z[..4].copy_from_slice(&mixed(&x, 0, by, 7));
                    let by = [z[0], z[2], z[1], z[3], x[10]];
                    z[4..8].copy_from_slice(&mixed(&x, 8, by, 8));
                    let by = [z[7], z[6], z[5], z[4], x[9]];
                    z[8..12].copy_from_slice(&mixed(&x, 12, by, 5));
                    let by = [z[10], z[9], z[11], z[8], x[11]];
                    z[12..].copy_from_slice(&mixed(&x, 4, by, 6));
                } else {
                    let by = [z[5], z[7], z[4], z[6], z[0]];
                    x[..4].copy_from_slice(&mixed(&z, 8, by, 7));
                    let by = [x[0], x[2], x[1], x[3], z[2]];
                    x[4..8].copy_from_slice(&mixed(&z, 0, by, 8));
                    let by = [x[7], x[6], x[5], x[4], z[1]];
                    x[8..12].copy_from_slice(&mixed(&z, 4, by, 5));
                    let by = [x[10], x[9], x[11], x[8], z[3]];
                    x[12..].copy_from_slice(&mixed(&z, 12, by, 6));
                }
                let own = if n % 2 == 0 { &z } else { &x };
                // Which bytes each subkey takes, the last one from the table of its place.
                let places: [[usize; 5]; 4] = match n {
                    0 => [
                        [8, 9, 7, 6, 2],
                        [10, 11, 5, 4, 6],
                        [12, 13, 3, 2, 9],
                        [14, 15, 1, 0, 12],
                    ],
                    1 => [
                        [3, 2, 12, 13, 8],
                        [1, 0, 14, 15, 13],
                        [7, 6, 8, 9, 3],
                        [5, 4, 10, 11, 7],
                    ],
                    2 => [
                        [3, 2, 12, 13, 9],
                        [1, 0, 14, 15, 12],
                        [7, 6, 8, 9, 2],
                        [5, 4, 10, 11, 6],
                    ],
                    _ => [
                        [8, 9, 7, 6, 3],
                        [10, 11, 5, 4, 7],
                        [12, 13, 3, 2, 8],
                        [14, 15, 1, 0, 13],
                    ],
                };
                for (table, (out, places)) in (5..).zip(four.iter_mut().zip(places)) {
                    let [a, b, c, d, e] = places.map(|at| own[at]);
                    *out = at(5, a) ^ at(6, b) ^ at(7, c) ^ at(8, d) ^ at(table, e);
                }
            }
        }
        let own = Self(std::array::from_fn(|n| (all[n], all[16 + n] & 31)));
        bu_sys::wipe(&mut x);
        bu_sys::wipe(&mut z);
        bu_sys::wipe(&mut all);
        own
    }
    /// One round function (section 2.2).
    fn round(&self, n: usize, d: u32) -> u32 {
        let (mask, turn) = self.0[n];
        let i = match n % 3 {
            0 => mask.wrapping_add(d),
            1 => mask ^ d,
            _ => mask.wrapping_sub(d),
        };
        let [a, b, c, d] = i.rotate_left(turn).to_be_bytes();
        let [a, b, c, d] = [at(1, a), at(2, b), at(3, c), at(4, d)];
        match n % 3 {
            0 => (a ^ b).wrapping_sub(c).wrapping_add(d),
            1 => a.wrapping_sub(b).wrapping_add(c) ^ d,
            _ => (a.wrapping_add(b) ^ c).wrapping_sub(d),
        }
    }
    fn run(&self, block: &mut [u8], rounds: impl Iterator<Item = usize>) {
        let Ok(own) = <[u8; 8]>::try_from(&*block) else {
            return;
        };
        let whole = u64::from_be_bytes(own);
        let (mut left, mut right) = ((whole >> 32) as u32, whole as u32);
        for n in rounds {
            (left, right) = (right, left ^ self.round(n, right));
        }
        block[..4].copy_from_slice(&right.to_be_bytes());
        block[4..].copy_from_slice(&left.to_be_bytes());
    }
    /// A block of 8 bytes in place.
    pub fn encrypt(&self, block: &mut [u8]) {
        self.run(block, 0..16);
    }
    pub fn decrypt(&self, block: &mut [u8]) {
        self.run(block, (0..16).rev());
    }
}

/// RFC 2144 appendix B.1.
#[test]
fn published_vectors() {
    let key = super::bytes("0123456712345678234567893456789a");
    let own = Cast5::new(&key[..].try_into().unwrap());
    let plain = super::bytes("0123456789abcdef");
    let mut block = plain.clone();
    own.encrypt(&mut block);
    assert_eq!(block, super::bytes("238b4fe5847e44b2"));
    own.decrypt(&mut block);
    assert_eq!(block, plain);
}
