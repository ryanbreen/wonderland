//! Camellia with keys of 128, 192, and 256 bits (RFC 3713), for old suites of TLS. As with AES, no
//! address and no branch depends on a secret.
use super::aes;

/// How many blocks go through at once.
const WIDE: usize = 8;

/// All bytes of a word times the same linear map, given by what it makes of each bit.
fn map(word: u64, columns: [u8; 8]) -> u64 {
    let bit = |(at, column): (usize, u8)| (word >> at & 0x0101_0101_0101_0101) * u64::from(column);
    columns.into_iter().enumerate().map(bit).fold(0, |a, b| a ^ b)
}
/// Rotate those bytes of a word to the left by one bit where the mask is all ones.
fn turned(word: u64, mask: u64) -> u64 {
    let all = (word & 0x7f7f_7f7f_7f7f_7f7f) << 1 | word >> 7 & 0x0101_0101_0101_0101;
    word & !mask | all & mask
}

/// The S-boxes (section 2.4.1) on eight words. The first of them is an inversion in a field
/// between two maps, as that of AES is, so it is the one of AES between two others:
/// S1(x) = P(S(G(x) + 08)) + 11. S2 and S3 turn what comes out of it by a bit, and S4 what
/// goes in.
fn substitute(words: &mut [u64; WIDE]) {
    const G: [u8; 8] = [0x01, 0x19, 0xb1, 0xab, 0xa7, 0x93, 0x61, 0xd9];
    const P: [u8; 8] = [0x93, 0x95, 0x2f, 0x60, 0xb8, 0xd9, 0xa0, 0xa8];
    // S1, S2, S3, S4, S2, S3, S4, and S1, from the first byte on.
    const SECOND: u64 = 0x00ff_0000_ff00_0000;
    const THIRD: u64 = 0x0000_ff00_00ff_0000;
    const FOURTH: u64 = 0x0000_00ff_0000_ff00;
    let mut bytes = [0; 8 * WIDE];
    for (out, word) in bytes.as_chunks_mut::<8>().0.iter_mut().zip(&*words) {
        *out = (map(turned(*word, FOURTH), G) ^ 0x0808_0808_0808_0808).to_be_bytes();
    }
    aes::substitute(&mut bytes);
    for (word, own) in words.iter_mut().zip(bytes.as_chunks::<8>().0) {
        let own = map(u64::from_be_bytes(*own), P) ^ 0x1111_1111_1111_1111;
        // To the right by one is to the left by seven.
        *word = (0..7).fold(turned(own, SECOND), |own, _| turned(own, THIRD));
    }
}
/// The F-function (section 2.4.1).
fn mix(words: &[u64; WIDE], key: u64) -> [u64; WIDE] {
    // Which bytes of the result each byte goes into.
    const ROWS: [u64; 8] = [
        0x0101_0100_0100_0001,
        0x0001_0101_0101_0000,
        0x0100_0101_0001_0100,
        0x0101_0001_0000_0101,
        0x0001_0101_0001_0101,
        0x0100_0101_0100_0101,
        0x0101_0001_0101_0001,
        0x0101_0100_0101_0100,
    ];
    let mut own = words.map(|word| word ^ key);
    substitute(&mut own);
    own.map(|word| {
        let rows = word.to_be_bytes().into_iter().zip(ROWS);
        rows.fold(0, |all, (byte, row)| all ^ u64::from(byte) * row)
    })
}
/// The FL-function and its inverse (section 2.4.2).
fn there(word: u64, key: u64) -> u64 {
    let (high, low) = ((word >> 32) as u32, word as u32);
    let low = low ^ (high & (key >> 32) as u32).rotate_left(1);
    let high = high ^ (low | key as u32);
    u64::from(high) << 32 | u64::from(low)
}
fn back(word: u64, key: u64) -> u64 {
    let (high, low) = ((word >> 32) as u32, word as u32);
    let high = high ^ (low | key as u32);
    let low = low ^ (high & (key >> 32) as u32).rotate_left(1);
    u64::from(high) << 32 | u64::from(low)
}

/// The subkeys in the order of one direction.
struct Keys {
    /// Added before the first round, and after the last one.
    ends: [u64; 4],
    rounds: Vec<u64>,
    /// For the functions after every sixth round.
    between: Vec<u64>,
}
impl Keys {
    fn run(&self, blocks: &mut [[u8; 16]]) {
        for blocks in blocks.chunks_mut(WIDE) {
            let (mut left, mut right) = ([0; WIDE], [0; WIDE]);
            for (at, block) in blocks.iter().enumerate() {
                let both = u128::from_be_bytes(*block);
                left[at] = (both >> 64) as u64 ^ self.ends[0];
                right[at] = both as u64 ^ self.ends[1];
            }
            let add = |to: &mut [u64; WIDE], own: [u64; WIDE]| {
                to.iter_mut().zip(own).for_each(|(to, own)| *to ^= own);
            };
            for (at, six) in self.rounds.chunks(6).enumerate() {
                for pair in six.chunks(2) {
                    add(&mut right, mix(&left, pair[0]));
                    add(&mut left, mix(&right, pair[1]));
                }
                if let Some([one, other]) = self.between.get(2 * at..2 * at + 2) {
                    left = left.map(|word| there(word, *one));
                    right = right.map(|word| back(word, *other));
                }
            }
            for (at, block) in blocks.iter_mut().enumerate() {
                let front = u128::from(right[at] ^ self.ends[2]);
                *block = (front << 64 | u128::from(left[at] ^ self.ends[3])).to_be_bytes();
            }
        }
    }
}
impl Drop for Keys {
    fn drop(&mut self) {
        bu_sys::wipe(&mut self.ends);
        bu_sys::wipe(&mut self.rounds);
        bu_sys::wipe(&mut self.between);
    }
}

pub struct Camellia {
    seal: Keys,
    open: Keys,
}
impl Camellia {
    /// The key schedule (section 2.2) for a key of 16, 24, or 32 bytes.
    pub fn new(key: &[u8]) -> Self {
        const SIGMA: [u64; 6] = [
            0xa09e_667f_3bcc_908b,
            0xb67a_e858_4caa_73b2,
            0xc6ef_372f_e94f_82be,
            0x54ff_53a5_f1d3_6f1c,
            0x10e5_27fa_de68_2d1d,
            0xb056_88c2_b3e6_c1fd,
        ];
        let word = |at: usize| {
            let own = key.get(at..at + 8).and_then(|own| own.try_into().ok());
            own.map(u64::from_be_bytes)
        };
        // The half that a key of 24 bytes lacks is the one before it with every bit turned.
        let third = word(16).unwrap_or(0);
        let fourth = word(24).unwrap_or(if key.len() == 24 { !third } else { 0 });
        let both = |high: u64, low: u64| u128::from(high) << 64 | u128::from(low);
        let kl = both(word(0).unwrap_or(0), word(8).unwrap_or(0));
        let kr = both(third, fourth);
        // Two rounds with constants for keys.
        let rounds = |both: u128, at: usize| {
            let one = |word: u64, key: u64| {
                let mut words = [0; WIDE];
                words[0] = word;
                mix(&words, key)[0]
            };
            let (left, right) = ((both >> 64) as u64, both as u64);
            let right = right ^ one(left, SIGMA[at]);
            let left = left ^ one(right, SIGMA[at + 1]);
            u128::from(left) << 64 | u128::from(right)
        };
        let ka = rounds(rounds(kl ^ kr, 0) ^ kl, 2);
        let kb = rounds(ka ^ kr, 4);
        let pair = |from: u128, by: u32| {
            let own = from.rotate_left(by);
            [(own >> 64) as u64, own as u64]
        };
        let (first, last, rounds, between) = if key.len() == 16 {
            let split = [pair(ka, 45)[0], pair(kl, 60)[1]];
            let rounds = [
                pair(ka, 0),
                pair(kl, 15),
                pair(ka, 15),
                pair(kl, 45),
                split,
                pair(ka, 60),
                pair(kl, 94),
                pair(ka, 94),
                pair(kl, 111),
            ];
            let between = [pair(ka, 30), pair(kl, 77)].concat();
            (pair(kl, 0), pair(ka, 111), rounds.concat(), between)
        } else {
            let rounds = [
                pair(kb, 0),
                pair(kr, 15),
                pair(ka, 15),
                pair(kb, 30),
                pair(kl, 45),
                pair(ka, 45),
                pair(kr, 60),
                pair(kb, 60),
                pair(kl, 77),
                pair(kr, 94),
                pair(ka, 94),
                pair(kl, 111),
            ];
            let between = [pair(kr, 30), pair(kl, 60), pair(ka, 77)].concat();
            (pair(kl, 0), pair(kb, 111), rounds.concat(), between)
        };
        // Section 2.3.3: the same the other way round.
        let turned = |own: &[u64]| own.iter().rev().copied().collect::<Vec<_>>();
        Self {
            open: Keys {
                ends: [last[0], last[1], first[0], first[1]],
                rounds: turned(&rounds),
                between: turned(&between),
            },
            seal: Keys {
                ends: [first[0], first[1], last[0], last[1]],
                rounds,
                between,
            },
        }
    }
    pub fn encrypt_block(&self, block: &mut [u8; 16]) {
        self.seal.run(std::slice::from_mut(block));
    }
    pub fn decrypt_blocks(&self, blocks: &mut [[u8; 16]]) {
        self.open.run(blocks);
    }
}

/// The vectors of appendix A.
#[test]
fn published_vectors() {
    let text = crate::bytes("0123456789abcdeffedcba9876543210");
    for (more, want) in [
        ("", "67673138549669730857065648eabe43"),
        ("0011223344556677", "b4993401b3e996f84ee5cee7d79b09b9"),
        (
            "00112233445566778899aabbccddeeff",
            "9acc237dff16d76c20ef7c919e3a7509",
        ),
    ] {
        let own = Camellia::new(&[&text[..], &crate::bytes(more)].concat());
        let mut block: [u8; 16] = text[..].try_into().unwrap();
        own.encrypt_block(&mut block);
        assert_eq!(block[..], crate::bytes(want));
        let mut blocks = vec![block; WIDE + 3];
        own.decrypt_blocks(&mut blocks);
        assert!(blocks.iter().all(|block| block[..] == text));
    }
}
