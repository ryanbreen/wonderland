//! DES and Triple DES (FIPS 46-3 and NIST SP 800-67), only to open private keys
//! that older programs locked with it, and to check passwords that crypt(3)
//! hashed with it. Each S-box is read as a whole, so that no key bit picks an
//! address.

/// The rows of each S-box, with a hexadecimal digit for each column.
const BOXES: [[u64; 4]; 8] = [
    [
        0xe4d1_2fb8_3a6c_5907,
        0x0f74_e2d1_a6cb_9538,
        0x41e8_d62b_fc97_3a50,
        0xfc82_4917_5b3e_a06d,
    ],
    [
        0xf18e_6b34_972d_c05a,
        0x3d47_f28e_c01a_69b5,
        0x0e7b_a4d1_58c6_932f,
        0xd8a1_3f42_b67c_05e9,
    ],
    [
        0xa09e_63f5_1dc7_b428,
        0xd709_346a_285e_cbf1,
        0xd649_8f30_b12c_5ae7,
        0x1ad0_6987_4fe3_b52c,
    ],
    [
        0x7de3_069a_1285_bc4f,
        0xd8b5_6f03_472c_1ae9,
        0xa690_cb7d_f13e_5284,
        0x3f06_a1d8_945b_c72e,
    ],
    [
        0x2c41_7ab6_853f_d0e9,
        0xeb2c_47d1_50fa_3986,
        0x421b_ad78_f9c5_630e,
        0xb8c7_1e2d_6f09_a453,
    ],
    [
        0xc1af_9268_0d34_e75b,
        0xaf42_7c95_61de_0b38,
        0x9ef5_28c3_704a_1db6,
        0x432c_95fa_be17_608d,
    ],
    [
        0x4b2e_f08d_3c97_5a61,
        0xd0b7_491a_e35c_2f86,
        0x14bd_c37e_af68_0592,
        0x6bd8_14a7_950f_e23c,
    ],
    [
        0xd284_6fb1_a93e_50c7,
        0x1fd8_a374_c56b_0e92,
        0x7b41_9ce2_06ad_f358,
        0x21e7_4a8d_fc90_356b,
    ],
];
/// The permutation P.
const MIX: [u8; 32] = [
    16, 7, 20, 21, 29, 12, 28, 17, 1, 15, 23, 26, 5, 18, 31, 10, 2, 8, 24, 14, 32, 27, 3, 9, 19,
    13, 30, 6, 22, 11, 4, 25,
];
/// The permuted choices PC-1 and PC-2.
const FIRST: [u8; 56] = [
    57, 49, 41, 33, 25, 17, 9, 1, 58, 50, 42, 34, 26, 18, 10, 2, 59, 51, 43, 35, 27, 19, 11, 3, 60,
    52, 44, 36, 63, 55, 47, 39, 31, 23, 15, 7, 62, 54, 46, 38, 30, 22, 14, 6, 61, 53, 45, 37, 29,
    21, 13, 5, 28, 20, 12, 4,
];
const SECOND: [u8; 48] = [
    14, 17, 11, 24, 1, 5, 3, 28, 15, 6, 21, 10, 23, 19, 12, 4, 26, 8, 16, 7, 27, 20, 13, 2, 41, 52,
    31, 37, 47, 55, 30, 40, 51, 45, 33, 48, 44, 49, 39, 56, 34, 53, 46, 42, 50, 36, 29, 32,
];

/// The bits of `x` that `places` lists. The first of its `width` bits is 1.
fn pick(x: u64, width: u8, places: impl IntoIterator<Item = u8>) -> u64 {
    let bits = places.into_iter().map(|at| (x >> (width - at)) & 1);
    bits.fold(0, |all, bit| (all << 1) | bit)
}
/// The function f of a half and a round key. Each bit of `swap`, which has 24,
/// exchanges a bit of the first half of the expanded text with the one 24
/// places after it. It is 0 in plain DES.
fn round(half: u32, key: u64, swap: u64) -> u32 {
    let mut out = 0;
    // Six bits of the half for each box, of which two belong to its neighbors.
    let wide = (0..8).fold(0, |all, i| {
        (all << 6) | u64::from(half.rotate_left(4 * i + 5) & 63)
    });
    let differ = (wide ^ (wide >> 24)) & swap;
    let mixed = wide ^ differ ^ (differ << 24) ^ key;
    for (i, rows) in (0u32..).zip(BOXES) {
        let six = (mixed >> (42 - 6 * i)) & 63;
        let row = ((six >> 4) & 2) | (six & 1);
        let line = (0..).zip(rows).fold(0, |line, (at, word)| {
            line | (word & ((at ^ row).wrapping_sub(1) >> 63).wrapping_neg())
        });
        let digit = (line >> (60 - 4 * ((six >> 1) & 15))) & 15;
        out = (out << 4) | digit;
    }
    pick(out, 32, MIX) as u32
}
struct Des([u64; 16]);
impl Des {
    fn new(key: &[u8]) -> Self {
        let key = key.iter().fold(0, |all, &b| (all << 8) | u64::from(b));
        let mut halves = pick(key, 64, FIRST);
        Self(std::array::from_fn(|i| {
            let by = if matches!(i, 0 | 1 | 8 | 15) { 1 } else { 2 };
            const LOW: u64 = (1 << 28) - 1;
            let turn = |half: u64| ((half << by) | (half >> (28 - by))) & LOW;
            halves = (turn(halves >> 28) << 28) | turn(halves & LOW);
            pick(halves, 56, SECOND)
        }))
    }
    fn run(&self, block: u64, back: bool) -> u64 {
        self.repeat(block, back, 0, 1)
    }
    /// Encrypt or decrypt what the last time gave, `times` times. The last
    /// permutation of one time and the first of the next cancel out.
    fn repeat(&self, block: u64, back: bool, swap: u64, times: u32) -> u64 {
        let starts = [58, 60, 62, 64, 57, 59, 61, 63u8];
        let first = starts
            .into_iter()
            .flat_map(|at| (0..8).map(move |i| at - 8 * i));
        let mixed = pick(block, 64, first);
        let (mut left, mut right) = ((mixed >> 32) as u32, mixed as u32);
        for _ in 0..times {
            for i in 0..16 {
                let key = self.0[if back { 15 - i } else { i }];
                (left, right) = (right, left ^ round(right, key, swap));
            }
            (left, right) = (right, left);
        }
        let ends = [40, 8, 48, 16, 56, 24, 64, 32u8];
        let last = (0..8).flat_map(|i| ends.into_iter().map(move |at| at - i));
        pick((u64::from(left) << 32) | u64::from(right), 64, last)
    }
}

/// The DES of crypt(3): `block` encrypted `times` times, one on top of the
/// other. If bit `i` of the salt is set, counted from the lowest, bits `i` and
/// `i + 24` of the expanded text change places. Traditional salts have 12 bits,
/// and BSDI's have 24.
pub fn salted(key: u64, block: u64, salt: u32, times: u32) -> u64 {
    let swap = u64::from(salt.reverse_bits() >> 8);
    let mut des = Des::new(&key.to_be_bytes());
    let out = des.repeat(block, false, swap, times);
    bu_sys::wipe(&mut des.0);
    out
}

/// Triple DES with three keys.
pub struct Triple([Des; 3]);
impl Triple {
    /// `key` has 24 bytes.
    pub fn new(key: &[u8]) -> Self {
        Self(std::array::from_fn(|i| Des::new(&key[8 * i..8 * i + 8])))
    }
    pub fn decrypt(&self, block: &mut [u8]) {
        let [a, b, c] = &self.0;
        let text = block.iter().fold(0, |all, &b| (all << 8) | u64::from(b));
        let text = a.run(b.run(c.run(text, true), false), true);
        block.copy_from_slice(&text.to_be_bytes());
    }
    pub fn encrypt(&self, block: &mut [u8]) {
        let [a, b, c] = &self.0;
        let text = block.iter().fold(0, |all, &b| (all << 8) | u64::from(b));
        let text = c.run(b.run(a.run(text, false), true), false);
        block.copy_from_slice(&text.to_be_bytes());
    }
}

/// A worked example that much of the literature uses, and the one of NIST SP
/// 800-67 appendix B.
#[test]
fn published_vectors() {
    let des = Des::new(&0x1334_5779_9bbc_dff1u64.to_be_bytes());
    let (plain, secret) = (0x0123_4567_89ab_cdef, 0x85e8_1354_0f0a_b405);
    assert_eq!(des.run(plain, false), secret);
    assert_eq!(des.run(secret, true), plain);
    let keys = [
        0x0123_4567_89ab_cdefu64,
        0x2345_6789_abcd_ef01,
        0x4567_89ab_cdef_0123,
    ];
    let triple = Triple::new(&keys.map(u64::to_be_bytes).concat());
    let secret = [
        0xa826_fd8c_e53b_855fu64,
        0xcce2_1c81_1225_6fe6,
        0x68d5_c05d_d9b6_b900,
    ];
    let mut text = secret.map(u64::to_be_bytes).concat();
    text.chunks_exact_mut(8)
        .for_each(|block| triple.decrypt(block));
    assert_eq!(text, b"The qufck brown fox jump");
    text.chunks_exact_mut(8)
        .for_each(|block| triple.encrypt(block));
    assert_eq!(text, secret.map(u64::to_be_bytes).concat());
}
