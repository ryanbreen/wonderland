//! AES with keys of 128, 192, and 256 bits (FIPS 197), bitsliced and constant-time.
//!
//! A byte-oriented AES looks up its S-box by state and key bytes, so which
//! cache lines it touches depends on secrets. Here memory is indexed only
//! by loop positions, not by data. Four blocks are processed together as eight
//! 64-bit bit-planes: plane `i` holds bit `i` of the 64 bytes, and byte `k`
//! of the four blocks is bit `k` of each plane. SubBytes is then a Boolean
//! circuit evaluated on whole planes (the 113-gate circuit of Boyar and
//! Peralta, "A depth-16 circuit for the AES S-box", 2012), and ShiftRows
//! and MixColumns are fixed masks and shifts.
//!
//! # Column-major state layout
//!
//! ```text
//! state[0]  state[4]  state[8]  state[12]
//! state[1]  state[5]  state[9]  state[13]
//! state[2]  state[6]  state[10] state[14]
//! state[3]  state[7]  state[11] state[15]
//! ```
//!
//! Within a block, byte `r + 4c` is row `r` of column `c`, so in a plane a
//! block owns 16 bits, each column owns 4 of them and the row is the bit's
//! position within its group of 4.
//!
//! All of that is for processors without instructions for AES. `bu_sys::aes` has
//! the others.
use bu_sys::aes::Keys;

/// Eight bit-planes of four blocks.
type Planes = [u64; 8];

/// Round constants for key expansion (FIPS 197, Section 5.2). Index 0 is unused.
const RCON: [u8; 11] = [
    0x00, 0x01, 0x02, 0x04, 0x08, 0x10, 0x20, 0x40, 0x80, 0x1b, 0x36,
];

/// A 16-bit pattern repeated in each of the four blocks.
const fn lanes(pattern: u64) -> u64 {
    pattern * 0x0001_0001_0001_0001
}

/// Transpose an 8x8 bit matrix: bit `8 * row + col` moves to `8 * col + row`.
fn transpose8(mut x: u64) -> u64 {
    let t = (x ^ (x >> 7)) & 0x00aa_00aa_00aa_00aa;
    x ^= t ^ (t << 7);
    let t = (x ^ (x >> 14)) & 0x0000_cccc_0000_cccc;
    x ^= t ^ (t << 14);
    let t = (x ^ (x >> 28)) & 0x0000_0000_f0f0_f0f0;
    x ^= t ^ (t << 28);
    x
}

fn pack(bytes: &[u8; 64]) -> Planes {
    let mut planes = [0u64; 8];
    for (group, chunk) in bytes.chunks_exact(8).enumerate() {
        // Byte i of the transposed word holds bit i of each of the 8 bytes.
        let transposed = transpose8(u64::from_le_bytes(chunk.try_into().unwrap()));
        for (bit, plane) in planes.iter_mut().enumerate() {
            *plane |= ((transposed >> (8 * bit)) & 0xff) << (8 * group);
        }
    }
    planes
}

fn unpack(planes: &Planes) -> [u8; 64] {
    let mut bytes = [0u8; 64];
    for (group, chunk) in bytes.chunks_exact_mut(8).enumerate() {
        let mut transposed = 0;
        for (bit, plane) in planes.iter().enumerate() {
            transposed |= ((plane >> (8 * group)) & 0xff) << (8 * bit);
        }
        chunk.copy_from_slice(&transpose8(transposed).to_le_bytes());
    }
    bytes
}

/// SubBytes on each byte of the planes. U0 and S0 are the most
/// significant bits, as in the circuit's description.
fn sub_bytes(planes: &mut Planes) {
    let [u7, u6, u5, u4, u3, u2, u1, u0] = *planes;

    // Top linear transformation.
    let t1 = u0 ^ u3;
    let t2 = u0 ^ u5;
    let t3 = u0 ^ u6;
    let t4 = u3 ^ u5;
    let t5 = u4 ^ u6;
    let t6 = t1 ^ t5;
    let t7 = u1 ^ u2;
    let t8 = u7 ^ t6;
    let t9 = u7 ^ t7;
    let t10 = t6 ^ t7;
    let t11 = u1 ^ u5;
    let t12 = u2 ^ u5;
    let t13 = t3 ^ t4;
    let t14 = t6 ^ t11;
    let t15 = t5 ^ t11;
    let t16 = t5 ^ t12;
    let t17 = t9 ^ t16;
    let t18 = u3 ^ u7;
    let t19 = t7 ^ t18;
    let t20 = t1 ^ t19;
    let t21 = u6 ^ u7;
    let t22 = t7 ^ t21;
    let t23 = t2 ^ t22;
    let t24 = t2 ^ t10;
    let t25 = t20 ^ t17;
    let t26 = t3 ^ t16;
    let t27 = t1 ^ t12;

    // Shared non-linear middle: the inversion in GF(2^8).
    let m1 = t13 & t6;
    let m2 = t23 & t8;
    let m3 = t14 ^ m1;
    let m4 = t19 & u7;
    let m5 = m4 ^ m1;
    let m6 = t3 & t16;
    let m7 = t22 & t9;
    let m8 = t26 ^ m6;
    let m9 = t20 & t17;
    let m10 = m9 ^ m6;
    let m11 = t1 & t15;
    let m12 = t4 & t27;
    let m13 = m12 ^ m11;
    let m14 = t2 & t10;
    let m15 = m14 ^ m11;
    let m16 = m3 ^ m2;
    let m17 = m5 ^ t24;
    let m18 = m8 ^ m7;
    let m19 = m10 ^ m15;
    let m20 = m16 ^ m13;
    let m21 = m17 ^ m15;
    let m22 = m18 ^ m13;
    let m23 = m19 ^ t25;
    let m24 = m22 ^ m23;
    let m25 = m22 & m20;
    let m26 = m21 ^ m25;
    let m27 = m20 ^ m21;
    let m28 = m23 ^ m25;
    let m29 = m28 & m27;
    let m30 = m26 & m24;
    let m31 = m20 & m23;
    let m32 = m27 & m31;
    let m33 = m27 ^ m25;
    let m34 = m21 & m22;
    let m35 = m24 & m34;
    let m36 = m24 ^ m25;
    let m37 = m21 ^ m29;
    let m38 = m32 ^ m33;
    let m39 = m23 ^ m30;
    let m40 = m35 ^ m36;
    let m41 = m38 ^ m40;
    let m42 = m37 ^ m39;
    let m43 = m37 ^ m38;
    let m44 = m39 ^ m40;
    let m45 = m42 ^ m41;
    let m46 = m44 & t6;
    let m47 = m40 & t8;
    let m48 = m39 & u7;
    let m49 = m43 & t16;
    let m50 = m38 & t9;
    let m51 = m37 & t17;
    let m52 = m42 & t15;
    let m53 = m45 & t27;
    let m54 = m41 & t10;
    let m55 = m44 & t13;
    let m56 = m40 & t23;
    let m57 = m39 & t19;
    let m58 = m43 & t3;
    let m59 = m38 & t22;
    let m60 = m37 & t20;
    let m61 = m42 & t1;
    let m62 = m45 & t4;
    let m63 = m41 & t2;

    // Bottom linear transformation, including the affine constant.
    let l0 = m61 ^ m62;
    let l1 = m50 ^ m56;
    let l2 = m46 ^ m48;
    let l3 = m47 ^ m55;
    let l4 = m54 ^ m58;
    let l5 = m49 ^ m61;
    let l6 = m62 ^ l5;
    let l7 = m46 ^ l3;
    let l8 = m51 ^ m59;
    let l9 = m52 ^ m53;
    let l10 = m53 ^ l4;
    let l11 = m60 ^ l2;
    let l12 = m48 ^ m51;
    let l13 = m50 ^ l0;
    let l14 = m52 ^ m61;
    let l15 = m55 ^ l1;
    let l16 = m56 ^ l0;
    let l17 = m57 ^ l1;
    let l18 = m58 ^ l8;
    let l19 = m63 ^ l4;
    let l20 = l0 ^ l1;
    let l21 = l1 ^ l7;
    let l22 = l3 ^ l12;
    let l23 = l18 ^ l2;
    let l24 = l15 ^ l9;
    let l25 = l6 ^ l10;
    let l26 = l7 ^ l9;
    let l27 = l8 ^ l10;
    let l28 = l11 ^ l14;
    let l29 = l11 ^ l17;
    let s0 = l6 ^ l24;
    let s1 = !(l16 ^ l26);
    let s2 = !(l19 ^ l28);
    let s3 = l6 ^ l21;
    let s4 = l20 ^ l22;
    let s5 = l25 ^ l29;
    let s6 = !(l13 ^ l27);
    let s7 = !(l6 ^ l23);

    *planes = [s7, s6, s5, s4, s3, s2, s1, s0];
}

/// ShiftRows: row `r` of each block rotates left by `r` columns.
fn shift_rows(planes: &mut Planes) {
    for plane in planes.iter_mut() {
        let x = *plane;
        *plane = (x & lanes(0x1111))
            | ((x & lanes(0x2220)) >> 4)
            | ((x & lanes(0x0002)) << 12)
            | ((x & lanes(0x4400)) >> 8)
            | ((x & lanes(0x0044)) << 8)
            | ((x & lanes(0x8000)) >> 12)
            | ((x & lanes(0x0888)) << 4);
    }
}

/// Row `r` of each column takes the value of row `r + 1`.
fn rotate_rows1(x: u64) -> u64 {
    ((x >> 1) & lanes(0x7777)) | ((x << 3) & lanes(0x8888))
}

/// Row `r` of each column takes the value of row `r + 2`.
fn rotate_rows2(x: u64) -> u64 {
    ((x >> 2) & lanes(0x3333)) | ((x << 2) & lanes(0xcccc))
}

/// MixColumns. With t[r] = s[r] ^ s[r+1], each output row is
/// {02}t[r] ^ s[r+1] ^ t[r+2], which equals
/// {02}s[r] ^ {03}s[r+1] ^ s[r+2] ^ s[r+3] (FIPS 197, Section 5.1.3).
fn mix_columns(planes: &mut Planes) {
    let s = *planes;
    let mut t = [0u64; 8];
    for i in 0..8 {
        t[i] = s[i] ^ rotate_rows1(s[i]);
    }
    // Multiplication by {02}: shift up one bit and reduce by x^8 = x^4 + x^3 + x + 1.
    let doubled = [
        t[7],
        t[0] ^ t[7],
        t[1],
        t[2] ^ t[7],
        t[3] ^ t[7],
        t[4],
        t[5],
        t[6],
    ];
    for i in 0..8 {
        planes[i] = doubled[i] ^ rotate_rows1(s[i]) ^ rotate_rows2(t[i]);
    }
}

fn add_round_key(planes: &mut Planes, round_key: &Planes) {
    for (plane, key) in planes.iter_mut().zip(round_key) {
        *plane ^= key;
    }
}

/// The inverse of the affine map of the S-box (FIPS 197, Section 5.3.2).
fn unmap(planes: &mut Planes) {
    let y = *planes;
    for (i, plane) in planes.iter_mut().enumerate() {
        *plane = y[(i + 2) % 8] ^ y[(i + 5) % 8] ^ y[(i + 7) % 8];
    }
    planes[0] = !planes[0];
    planes[2] = !planes[2];
}
/// InvSubBytes. The S-box is an inversion and then a map, so to undo the map
/// before and after the S-box leaves the inversion that its inverse needs.
fn unsub_bytes(planes: &mut Planes) {
    unmap(planes);
    sub_bytes(planes);
    unmap(planes);
}

/// Apply the S-box to each byte.
pub fn substitute(bytes: &mut [u8; 64]) {
    let mut planes = pack(bytes);
    sub_bytes(&mut planes);
    *bytes = unpack(&planes);
}
/// The same for a key-schedule word.
pub fn sub_word(word: u32) -> u32 {
    let mut bytes = [0u8; 64];
    bytes[..4].copy_from_slice(&word.to_le_bytes());
    substitute(&mut bytes);
    u32::from_le_bytes(bytes[..4].try_into().unwrap())
}

/// FIPS 197 Section 5.2 for a key of 16, 24, or 32 bytes.
fn expanded(key: &[u8]) -> Vec<[u8; 16]> {
    let nk = key.len() / 4;
    assert!(matches!(key.len(), 16 | 24 | 32));
    let total = 4 * (nk + 7);
    let mut words = [0u32; 60];
    for (word, chunk) in words.iter_mut().zip(key.chunks_exact(4)) {
        *word = u32::from_le_bytes(chunk.try_into().unwrap());
    }
    for i in nk..total {
        let mut temp = words[i - 1];
        if i % nk == 0 {
            // RotWord moves byte 0 to byte 3; bytes are little-endian here.
            temp = sub_word(temp.rotate_right(8)) ^ RCON[i / nk] as u32;
        } else if nk > 6 && i % nk == 4 {
            temp = sub_word(temp);
        }
        words[i] = words[i - nk] ^ temp;
    }
    let mut round_keys = vec![[0u8; 16]; nk + 7];
    for (round, round_key) in round_keys.iter_mut().enumerate() {
        for (column, chunk) in round_key.chunks_exact_mut(4).enumerate() {
            chunk.copy_from_slice(&words[4 * round + column].to_le_bytes());
        }
    }
    round_keys
}

/// Each round key repeated in the four block positions.
fn round_key_planes(round_keys: &[[u8; 16]]) -> Vec<Planes> {
    let planes = round_keys.iter().map(|round_key| {
        let mut bytes = [0u8; 64];
        for block in bytes.chunks_exact_mut(16) {
            block.copy_from_slice(round_key);
        }
        pack(&bytes)
    });
    planes.collect()
}

/// Encrypt four blocks in place with the given round keys.
fn encrypt4(round_keys: &[Planes], blocks: &mut [u8; 64]) {
    let rounds = round_keys.len() - 1;
    let mut state = pack(blocks);
    add_round_key(&mut state, &round_keys[0]);
    for round_key in &round_keys[1..rounds] {
        sub_bytes(&mut state);
        shift_rows(&mut state);
        mix_columns(&mut state);
        add_round_key(&mut state, round_key);
    }
    sub_bytes(&mut state);
    shift_rows(&mut state);
    add_round_key(&mut state, &round_keys[rounds]);
    *blocks = unpack(&state);
}

/// Decrypt four blocks in place, with the steps of `encrypt4` undone. ShiftRows
/// and MixColumns each come back to the start when done four times, so three
/// more of them undo one.
fn decrypt4(round_keys: &[Planes], blocks: &mut [u8; 64]) {
    let mut state = pack(blocks);
    for (round, round_key) in round_keys.iter().enumerate().rev() {
        add_round_key(&mut state, round_key);
        if round == 0 {
            break;
        }
        if round < round_keys.len() - 1 {
            (0..3).for_each(|_| mix_columns(&mut state));
        }
        (0..3).for_each(|_| shift_rows(&mut state));
        unsub_bytes(&mut state);
    }
    *blocks = unpack(&state);
}

/// Work on any number of blocks, four at a time.
fn many(four: fn(&[Planes], &mut [u8; 64]), round_keys: &[Planes], blocks: &mut [[u8; 16]]) {
    for group in blocks.chunks_mut(4) {
        let mut bytes = [0u8; 64];
        for (slot, block) in bytes.chunks_exact_mut(16).zip(group.iter()) {
            slot.copy_from_slice(block);
        }
        four(round_keys, &mut bytes);
        for (block, slot) in group.iter_mut().zip(bytes.chunks_exact(16)) {
            block.copy_from_slice(slot);
        }
    }
}

/// The AES block cipher.
pub enum Aes {
    /// With the processor's instructions.
    Own(Keys),
    Plain(Vec<Planes>),
}

impl Aes {
    /// AES-128, AES-192, or AES-256, for a key of 16, 24, or 32 bytes.
    pub fn new(key: &[u8]) -> Self {
        Keys::new(expanded(key)).map_or_else(|| Self::plain(key), Self::Own)
    }
    /// The same, without instructions that a processor may lack.
    pub fn plain(key: &[u8]) -> Self {
        Self::Plain(round_key_planes(&expanded(key)))
    }
    /// The keys for the processor's instructions, if it has them.
    pub fn own(&self) -> Option<&Keys> {
        match self {
            Self::Own(keys) => Some(keys),
            Self::Plain(_) => None,
        }
    }

    /// Encrypt a single 16-byte block in place.
    pub fn encrypt_block(&self, block: &mut [u8; 16]) {
        self.encrypt_blocks(core::slice::from_mut(block));
    }

    /// Encrypt several independent blocks in place.
    pub fn encrypt_blocks(&self, blocks: &mut [[u8; 16]]) {
        match self {
            Self::Own(keys) => keys.encrypt(blocks),
            Self::Plain(planes) => many(encrypt4, planes, blocks),
        }
    }

    /// Decrypt several independent blocks in place.
    pub fn decrypt_blocks(&self, blocks: &mut [[u8; 16]]) {
        match self {
            Self::Own(keys) => keys.decrypt(blocks),
            Self::Plain(planes) => many(decrypt4, planes, blocks),
        }
    }

    /// Encrypt blocks in place in CBC mode (SP 800-38A section 6.2). `last` is the vector, or the
    /// encrypted block before them, and then the last one of them.
    pub fn chain(&self, last: &mut [u8; 16], blocks: &mut [[u8; 16]]) {
        if let Self::Own(keys) = self {
            return keys.chain(last, blocks);
        }
        for block in blocks {
            block.iter_mut().zip(*last).for_each(|(own, other)| *own ^= other);
            self.encrypt_block(block);
            *last = *block;
        }
    }

    /// Counter mode with a counter of 128 bits (SP 800-38A section 6.5), over whole
    /// blocks. It encrypts and decrypts, and leaves the counter for what follows.
    pub fn count(&self, counter: &mut u128, data: &mut [u8]) {
        if let Self::Own(keys) = self {
            let mut rest = data;
            while !rest.is_empty() {
                // The instructions count in the last 32 bits alone.
                let low = *counter as u32;
                let most = 16 * ((1 << 32) - u64::from(low));
                let size = most.min(rest.len() as u64) as usize;
                let (part, after) = rest.split_at_mut(size);
                let block = counter.to_be_bytes();
                keys.counter(&std::array::from_fn(|i| block[i]), low, part);
                *counter = counter.wrapping_add(size.div_ceil(16) as u128);
                rest = after;
            }
            return;
        }
        for chunk in data.chunks_mut(64) {
            let mut blocks: [_; 4] =
                std::array::from_fn(|i| counter.wrapping_add(i as u128).to_be_bytes());
            self.encrypt_blocks(&mut blocks);
            for (byte, key) in chunk.iter_mut().zip(blocks.as_flattened()) {
                *byte ^= key;
            }
            *counter = counter.wrapping_add(chunk.len().div_ceil(16) as u128);
        }
    }
}

/// SP 800-38A section F.5.1, with and without the processor's instructions, and a
/// counter whose last 32 bits go round.
#[test]
fn counts_blocks() {
    let bytes = crate::bytes;
    let key = bytes("2b7e151628aed2a6abf7158809cf4f3c");
    let plain = bytes(concat!(
        "6bc1bee22e409f96e93d7e117393172aae2d8a571e03ac9c9eb76fac45af8e51",
        "30c81c46a35ce411e5fbc1191a0a52eff69f2445df4f9b17ad2b417be66c3710",
    ));
    let want = bytes(concat!(
        "874d6191b620e3261bef6864990db6ce9806f66b7970fdff8617187bb9fffdff",
        "5ae4df3edbd5d35e5b4f09020db03eab1e031dda2fbe03d1792170a0f3009cee",
    ));
    let start = 0xf0f1_f2f3_f4f5_f6f7_f8f9_fafb_fcfd_feff;
    for aes in [Aes::new(&key), Aes::plain(&key)] {
        let (mut counter, mut data) = (start, plain.clone());
        // In two parts, as packets come.
        let (one, two) = data.split_at_mut(16);
        aes.count(&mut counter, one);
        aes.count(&mut counter, two);
        assert_eq!((data, counter), (want.clone(), start + 4));

        let begin = (7 << 64) - 3;
        let (mut counter, mut data) = (begin, vec![0; 96]);
        aes.count(&mut counter, &mut data);
        for (i, own) in data.chunks(16).enumerate() {
            let mut block = (begin + i as u128).to_be_bytes();
            aes.encrypt_block(&mut block);
            assert_eq!(own, block);
        }
    }
}

/// SP 800-38A section F.2.1, with and without the processor's instructions.
#[test]
fn chains_blocks() {
    let bytes = crate::bytes;
    let key = bytes("2b7e151628aed2a6abf7158809cf4f3c");
    let plain = bytes(concat!(
        "6bc1bee22e409f96e93d7e117393172aae2d8a571e03ac9c9eb76fac45af8e51",
        "30c81c46a35ce411e5fbc1191a0a52eff69f2445df4f9b17ad2b417be66c3710",
    ));
    let want = bytes(concat!(
        "7649abac8119b246cee98e9b12e9197d5086cb9b507219ee95db113a917678b2",
        "73bed6b8e3c1743b7116e69e222295163ff1caa1681fac09120eca307586e1a7",
    ));
    for aes in [Aes::new(&key), Aes::plain(&key)] {
        let mut last = std::array::from_fn(|i| i as u8);
        let mut data = plain.clone();
        // In two parts, as packets come.
        let (one, two) = data.as_chunks_mut().0.split_at_mut(1);
        aes.chain(&mut last, one);
        aes.chain(&mut last, two);
        assert_eq!((&data[..], &data[48..]), (&want[..], &last[..]));
    }
}

/// FIPS 197 appendix C, both ways, with and without the processor's instructions,
/// and for more blocks than one pass has.
#[test]
fn published_vectors() {
    let key: [u8; 32] = std::array::from_fn(|i| i as u8);
    let plain: [u8; 16] = std::array::from_fn(|i| 17 * i as u8);
    for (size, secret) in [
        (16, 0x69c4_e0d8_6a7b_0430_d8cd_b780_70b4_c55au128),
        (24, 0xdda9_7ca4_864c_dfe0_6eaf_70a0_ec0d_7191),
        (32, 0x8ea2_b7ca_5167_45bf_eafc_4990_4b49_6089),
    ] {
        for aes in [Aes::new(&key[..size]), Aes::plain(&key[..size])] {
            let mut blocks = [plain; 9];
            aes.encrypt_blocks(&mut blocks);
            assert_eq!(blocks, [secret.to_be_bytes(); 9]);
            aes.decrypt_blocks(&mut blocks);
            assert_eq!(blocks, [plain; 9]);
        }
    }
}
