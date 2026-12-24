//! DES encryption of one block (FIPS 46-3), for the oldest form of NTLM.
//! The tables count bits from 1 at the left, as the standard does.

const START: [u8; 64] = [
    58, 50, 42, 34, 26, 18, 10, 2, 60, 52, 44, 36, 28, 20, 12, 4, 62, 54, 46, 38, 30, 22, 14, 6,
    64, 56, 48, 40, 32, 24, 16, 8, 57, 49, 41, 33, 25, 17, 9, 1, 59, 51, 43, 35, 27, 19, 11, 3, 61,
    53, 45, 37, 29, 21, 13, 5, 63, 55, 47, 39, 31, 23, 15, 7,
];
const END: [u8; 64] = [
    40, 8, 48, 16, 56, 24, 64, 32, 39, 7, 47, 15, 55, 23, 63, 31, 38, 6, 46, 14, 54, 22, 62, 30,
    37, 5, 45, 13, 53, 21, 61, 29, 36, 4, 44, 12, 52, 20, 60, 28, 35, 3, 43, 11, 51, 19, 59, 27,
    34, 2, 42, 10, 50, 18, 58, 26, 33, 1, 41, 9, 49, 17, 57, 25,
];
const WIDEN: [u8; 48] = [
    32, 1, 2, 3, 4, 5, 4, 5, 6, 7, 8, 9, 8, 9, 10, 11, 12, 13, 12, 13, 14, 15, 16, 17, 16, 17, 18,
    19, 20, 21, 20, 21, 22, 23, 24, 25, 24, 25, 26, 27, 28, 29, 28, 29, 30, 31, 32, 1,
];
const MIX: [u8; 32] = [
    16, 7, 20, 21, 29, 12, 28, 17, 1, 15, 23, 26, 5, 18, 31, 10, 2, 8, 24, 14, 32, 27, 3, 9, 19,
    13, 30, 6, 22, 11, 4, 25,
];
const KEY: [u8; 56] = [
    57, 49, 41, 33, 25, 17, 9, 1, 58, 50, 42, 34, 26, 18, 10, 2, 59, 51, 43, 35, 27, 19, 11, 3, 60,
    52, 44, 36, 63, 55, 47, 39, 31, 23, 15, 7, 62, 54, 46, 38, 30, 22, 14, 6, 61, 53, 45, 37, 29,
    21, 13, 5, 28, 20, 12, 4,
];
const ROUND: [u8; 48] = [
    14, 17, 11, 24, 1, 5, 3, 28, 15, 6, 21, 10, 23, 19, 12, 4, 26, 8, 16, 7, 27, 20, 13, 2, 41, 52,
    31, 37, 47, 55, 30, 40, 51, 45, 33, 48, 44, 49, 39, 56, 34, 53, 46, 42, 50, 36, 29, 32,
];
const SHIFTS: [u32; 16] = [1, 1, 2, 2, 2, 2, 2, 2, 1, 2, 2, 2, 2, 2, 2, 1];
/// Each box has four rows of 16 numbers, a digit each.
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

/// The bits of a number `size` bits wide that a table picks, in its order.
fn pick(value: u64, size: u32, table: &[u8]) -> u64 {
    table
        .iter()
        .fold(0, |out, at| out << 1 | value >> (size - u32::from(*at)) & 1)
}

pub(crate) fn encrypt(key: [u8; 8], block: [u8; 8]) -> [u8; 8] {
    const HALF: u64 = (1 << 28) - 1;
    let key = pick(u64::from_be_bytes(key), 64, &KEY);
    let (mut one, mut two) = (key >> 28, key & HALF);
    let turn = |half: u64, by: u32| (half << by | half >> (28 - by)) & HALF;
    let text = pick(u64::from_be_bytes(block), 64, &START);
    let (mut left, mut right) = (text >> 32, text & 0xffff_ffff);
    for shift in SHIFTS {
        (one, two) = (turn(one, shift), turn(two, shift));
        let mixed = pick(right, 32, &WIDEN) ^ pick(one << 28 | two, 56, &ROUND);
        let boxed = BOXES.iter().enumerate().fold(0, |out, (at, rows)| {
            let six = mixed >> (42 - 6 * at) & 63;
            let row = rows[(six >> 4 & 2 | six & 1) as usize];
            out << 4 | row >> (60 - 4 * (six >> 1 & 15)) & 15
        });
        (left, right) = (right, left ^ pick(boxed, 32, &MIX));
    }
    pick(right << 32 | left, 64, &END).to_be_bytes()
}

/// The known answers of NIST SP 800-17: the first of its tables for a plain
/// text, a key, a permutation, and a substitution.
#[test]
fn published_vectors() {
    for (key, text, want) in [
        (
            0x0101_0101_0101_0101u64,
            0x8000_0000_0000_0000u64,
            0x95f8_a5e5_dd31_d900u64,
        ),
        (0x8001_0101_0101_0101, 0, 0x95a8_d728_13da_a94d),
        (0x1046_9134_8998_0131, 0, 0x88d5_5e54_f54c_97b4),
        (
            0x7ca1_1045_4a1a_6e57,
            0x01a1_d6d0_3977_6742,
            0x690f_5b0d_9a26_939b,
        ),
    ] {
        let found = encrypt(key.to_be_bytes(), text.to_be_bytes());
        assert_eq!(u64::from_be_bytes(found), want);
    }
}
