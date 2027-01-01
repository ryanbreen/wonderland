//! AES in Galois/Counter Mode (SP 800-38D) with nonces of 96 bits.
//!
//! GHASH is computed as POLYVAL, which is the same sum with its bits in the
//! usual order (RFC 8452 appendix A). An element is a number whose bit `i` is
//! the coefficient of x^i. Where the processor has no instruction for the
//! products, ordinary ones stand in for them, so nothing here looks a secret up
//! in a table or branches on one.
use super::{aes::Aes, ct_eq};

pub struct Gcm {
    aes: Aes,
    /// The key of the hash, and its next seven powers.
    powers: [u128; 8],
}

impl Gcm {
    pub fn new(aes: Aes) -> Self {
        let mut key = [0; 16];
        aes.encrypt_block(&mut key);
        // x times the key, modulo x^128 + x^127 + x^126 + x^121 + 1.
        let key = u128::from_be_bytes(key);
        let over = (key >> 127).wrapping_neg();
        let key = key << 1 ^ (over & (0xc2 << 120 | 1));
        let mut powers = [key; 8];
        for i in 1..8 {
            powers[i] = dot(powers[i - 1], key);
        }
        Self { aes, powers }
    }

    /// Encrypt one block, as QUIC does to hide a header.
    pub fn block(&self, block: &mut [u8; 16]) {
        self.aes.encrypt_block(block);
    }

    /// Encrypt data. The result is the tag of that, and of what goes with it.
    pub fn seal(&self, nonce: &[u8; 12], aad: &[u8], data: &mut [u8]) -> [u8; 16] {
        if let Some(keys) = self.aes.own() {
            return keys.seal(&self.powers, nonce, aad, data);
        }
        self.xor(nonce, data);
        self.tag(nonce, aad, data)
    }

    /// Decrypt data that has this tag. If it has another one, nothing of it is left.
    pub fn open(&self, nonce: &[u8; 12], aad: &[u8], data: &mut [u8], tag: &[u8]) -> bool {
        let own = match self.aes.own() {
            Some(keys) => keys.open(&self.powers, nonce, aad, data),
            None => {
                let own = self.tag(nonce, aad, data);
                self.xor(nonce, data);
                own
            }
        };
        let good = ct_eq(&own, tag);
        if !good {
            data.fill(0);
        }
        good
    }

    /// Encrypt or decrypt, which are the same.
    fn xor(&self, nonce: &[u8; 12], data: &mut [u8]) {
        // The first block of the stream is for the tag.
        for (i, chunk) in data.chunks_mut(64).enumerate() {
            let mut blocks = [[0; 16]; 4];
            for (j, b) in blocks.iter_mut().enumerate() {
                b[..12].copy_from_slice(nonce);
                b[12..].copy_from_slice(&((i * 4 + j + 2) as u32).to_be_bytes());
            }
            self.aes.encrypt_blocks(&mut blocks);
            for (b, k) in chunk.iter_mut().zip(blocks.as_flattened()) {
                *b ^= k;
            }
        }
    }

    /// The tag of what is encrypted, and of what goes with it.
    fn tag(&self, nonce: &[u8; 12], aad: &[u8], data: &[u8]) -> [u8; 16] {
        let mut state = 0;
        for part in [aad, data] {
            let (blocks, rest) = part.as_chunks::<16>();
            state = self.digest(state, blocks);
            if !rest.is_empty() {
                let mut last = [0; 16];
                last[..rest.len()].copy_from_slice(rest);
                state = self.digest(state, &[last]);
            }
        }
        let mut sizes = [0; 16];
        sizes[..8].copy_from_slice(&(aad.len() as u64 * 8).to_be_bytes());
        sizes[8..].copy_from_slice(&(data.len() as u64 * 8).to_be_bytes());
        state = self.digest(state, &[sizes]);
        let mut block = [0; 16];
        block[..12].copy_from_slice(nonce);
        block[15] = 1;
        self.aes.encrypt_block(&mut block);
        (state ^ u128::from_be_bytes(block)).to_be_bytes()
    }

    /// The tag of what is not encrypted alone (GMAC, SP 800-38D section 6.4), with a nonce of any
    /// length but none (section 7.1).
    pub fn code(&self, nonce: &[u8], text: &[u8]) -> [u8; 16] {
        if let Ok(nonce) = nonce.try_into() {
            return self.seal(nonce, text, &mut []);
        }
        let own = u128::from_be_bytes(self.seal(&[0; 12], text, &mut []));
        let mut first = [0; 16];
        first[15] = 1;
        self.aes.encrypt_block(&mut first);
        // The first block of the stream is a digest of the nonce here.
        let mut blocks = Vec::new();
        for part in nonce.chunks(16) {
            let mut block = [0; 16];
            block[..part.len()].copy_from_slice(part);
            blocks.push(block);
        }
        blocks.push((nonce.len() as u128 * 8).to_be_bytes());
        let mut other = self.digest(0, &blocks).to_be_bytes();
        self.aes.encrypt_block(&mut other);
        (own ^ u128::from_be_bytes(first) ^ u128::from_be_bytes(other)).to_be_bytes()
    }

    fn digest(&self, state: u128, blocks: &[[u8; 16]]) -> u128 {
        blocks.iter().fold(state, |state, block| {
            dot(state ^ u128::from_be_bytes(*block), self.powers[0])
        })
    }
}

/// The lower half of the product of two polynomials over GF(2). Each factor is
/// cut into four with three zeros between the bits, so that the carries of an
/// ordinary product stay out of the bits that count. The last column alone can
/// have sixteen ones, whose carry leaves the word.
fn lower(a: u64, b: u64) -> u64 {
    const EVERY: u64 = 0x1111_1111_1111_1111;
    let a: [u64; 4] = std::array::from_fn(|i| a & EVERY << i);
    let b: [u64; 4] = std::array::from_fn(|i| b & EVERY << i);
    (0..4).fold(0, |sum, k| {
        let column = (0..4).fold(0, |sum, i| sum ^ a[i].wrapping_mul(b[(4 + k - i) % 4]));
        sum | column & EVERY << k
    })
}
/// The whole product.
fn product(a: u64, b: u64) -> u128 {
    let upper = lower(a.reverse_bits(), b.reverse_bits()).reverse_bits() >> 1;
    u128::from(upper) << 64 | u128::from(lower(a, b))
}
/// The product of two elements and x^-128 (RFC 8452 section 3).
fn dot(a: u128, b: u128) -> u128 {
    let (a0, a1, b0, b1) = (a as u64, (a >> 64) as u64, b as u64, (b >> 64) as u64);
    let (low, high) = (product(a0, b0), product(a1, b1));
    let across = product(a0 ^ a1, b0 ^ b1) ^ low ^ high;
    let mut low = low ^ across << 64;
    // Montgomery reduction: add the multiple of the modulus that clears the lowest
    // 64 bits, twice, and leave them out.
    for _ in 0..2 {
        let own = u128::from(low as u64) << 64;
        low = low.rotate_left(64) ^ own >> 1 ^ own >> 2 ^ own >> 7;
    }
    low ^ high ^ across >> 64
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bytes(hex: &str) -> Vec<u8> {
        crate::bytes(hex)
    }
    /// The product of SP 800-38D section 6.3, bit by bit as it is written there.
    fn multiplied(x: [u8; 16], y: [u8; 16]) -> [u8; 16] {
        let (x, mut v) = (u128::from_be_bytes(x), u128::from_be_bytes(y));
        let mut z = 0;
        for i in 0..128 {
            if x >> (127 - i) & 1 == 1 {
                z ^= v;
            }
            v = v >> 1 ^ if v & 1 == 1 { 0xe1 << 120 } else { 0 };
        }
        z.to_be_bytes()
    }
    fn sides(key: &[u8]) -> [Gcm; 2] {
        [Aes::new(key), Aes::plain(key)].map(Gcm::new)
    }

    /// The test cases 1 to 4 and 13 to 16 of the GCM submission to NIST, appendix
    /// B, and three with keys of 192 bits (7 to 9).
    #[test]
    fn published_vectors() {
        let key = "feffe9928665731c6d6a8f9467308308feffe9928665731c6d6a8f9467308308";
        let nonce = "cafebabefacedbaddecaf888";
        let plain = concat!(
            "d9313225f88406e5a55909c5aff5269a86a7a9531534f7da2e4c303d8a318a72",
            "1c3c0c95956809532fcf0e2449a6b525b16aedf5aa0de657ba637b391aafd255"
        );
        let aad = "feedfacedeadbeeffeedfacedeadbeefabaddad2";
        let zeros = "0".repeat(64);
        for (size, key, nonce, aad, plain, secret, tag) in [
            (
                16,
                &zeros[..],
                &zeros[..24],
                "",
                "",
                "",
                "58e2fccefa7e3061367f1d57a4e7455a",
            ),
            (
                16,
                &zeros,
                &zeros[..24],
                "",
                &zeros[..32],
                "0388dace60b6a392f328c2b971b2fe78",
                "ab6e47d42cec13bdf53a67b21257bddf",
            ),
            (
                16,
                key,
                nonce,
                "",
                plain,
                concat!(
                    "42831ec2217774244b7221b784d0d49ce3aa212f2c02a4e035c17e2329aca12e",
                    "21d514b25466931c7d8f6a5aac84aa051ba30b396a0aac973d58e091473f5985"
                ),
                "4d5c2af327cd64a62cf35abd2ba6fab4",
            ),
            (
                16,
                key,
                nonce,
                aad,
                &plain[..120],
                concat!(
                    "42831ec2217774244b7221b784d0d49ce3aa212f2c02a4e035c17e2329aca12e",
                    "21d514b25466931c7d8f6a5aac84aa051ba30b396a0aac973d58e091"
                ),
                "5bc94fbc3221a5db94fae95ae7121a47",
            ),
            (
                24,
                &zeros,
                &zeros[..24],
                "",
                "",
                "",
                "cd33b28ac773f74ba00ed1f312572435",
            ),
            (
                24,
                &zeros,
                &zeros[..24],
                "",
                &zeros[..32],
                "98e7247c07f0fe411c267e4384b0f600",
                "2ff58d80033927ab8ef4d4587514f0fb",
            ),
            (
                24,
                key,
                nonce,
                "",
                plain,
                concat!(
                    "3980ca0b3c00e841eb06fac4872a2757859e1ceaa6efd984628593b40ca1e19c",
                    "7d773d00c144c525ac619d18c84a3f4718e2448b2fe324d9ccda2710acade256"
                ),
                "9924a7c8587336bfb118024db8674a14",
            ),
            (
                32,
                &zeros,
                &zeros[..24],
                "",
                "",
                "",
                "530f8afbc74536b9a963b4f1c4cb738b",
            ),
            (
                32,
                &zeros,
                &zeros[..24],
                "",
                &zeros[..32],
                "cea7403d4d606b6e074ec5d3baf39d18",
                "d0d1c8a799996bf0265b98b5d48ab919",
            ),
            (
                32,
                key,
                nonce,
                "",
                plain,
                concat!(
                    "522dc1f099567d07f47f37a32a84427d643a8cdcbfe5c0c97598a2bd2555d1aa",
                    "8cb08e48590dbb3da7b08b1056828838c5f61e6393ba7a0abcc9f662898015ad"
                ),
                "b094dac5d93471bdec1a502270e3cc6c",
            ),
            (
                32,
                key,
                nonce,
                aad,
                &plain[..120],
                concat!(
                    "522dc1f099567d07f47f37a32a84427d643a8cdcbfe5c0c97598a2bd2555d1aa",
                    "8cb08e48590dbb3da7b08b1056828838c5f61e6393ba7a0abcc9f662"
                ),
                "76fc6ece0f4e1768cddf8853bb2d551b",
            ),
        ] {
            let nonce = bytes(nonce).try_into().unwrap();
            for gcm in sides(&bytes(key)[..size]) {
                let mut data = bytes(plain);
                let (aad, tag) = (bytes(aad), bytes(tag));
                assert_eq!(gcm.seal(&nonce, &aad, &mut data)[..], tag);
                assert_eq!(data, bytes(secret));
                let mut other = data.clone();
                assert!(gcm.open(&nonce, &aad, &mut data, &tag));
                assert_eq!(data, bytes(plain));
                // Nothing comes out with another tag.
                assert!(!gcm.open(&nonce, &aad, &mut other, &[0; 16]));
                assert_eq!(other, vec![0; plain.len() / 2]);
            }
        }
    }

    /// Both ways to compute it agree with each other, and with the plain reading
    /// of the hash, for every size of the last part.
    #[test]
    fn both_paths_agree() {
        let random = |size: usize| {
            let mut out = vec![0; size];
            bu_sys::random_bytes(&mut out).unwrap();
            out
        };
        for round in 0..1200usize {
            let size = match round {
                0..=1100 => round,
                _ => usize::from(u16::from_le_bytes(random(2).try_into().unwrap())) % 20000,
            };
            let key = random([16, 24, 32][round % 3]);
            let nonce = random(12).try_into().unwrap();
            let (aad, plain) = (random(round % 37), random(size));
            let made = sides(&key).map(|gcm| {
                let mut data = plain.clone();
                let tag = gcm.seal(&nonce, &aad, &mut data);
                let mut back = data.clone();
                assert!(gcm.open(&nonce, &aad, &mut back, &tag));
                assert_eq!(back, plain);
                (data, tag)
            });
            assert_eq!(made[0], made[1], "{size} {key:?}");

            let aes = Aes::plain(&key);
            let (mut h, mut sum) = ([0; 16], [0; 16]);
            aes.encrypt_block(&mut h);
            let sizes = [aad.len() as u64 * 8, size as u64 * 8].map(u64::to_be_bytes);
            for part in [&aad, &made[0].0, sizes.as_flattened()] {
                for block in part.chunks(16) {
                    sum.iter_mut().zip(block).for_each(|(b, own)| *b ^= own);
                    sum = multiplied(sum, h);
                }
            }
            let mut first = [&nonce[..], &[0, 0, 0, 1]].concat().try_into().unwrap();
            aes.encrypt_block(&mut first);
            sum.iter_mut().zip(first).for_each(|(b, own)| *b ^= own);
            assert_eq!(made[0].1, sum, "{size}");
        }
    }
}
