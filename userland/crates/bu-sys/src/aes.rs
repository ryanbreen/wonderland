//! AES (FIPS 197) and the multiplication of GCM (SP 800-38D) with the
//! processor's own instructions, which take the same time for any data.
//!
//! The functions are inline, so the caller compiles them at its own
//! optimization level.

/// Sixteen bytes, as they are in memory.
pub type Block = [u8; 16];

/// The round keys of FIPS 197 section 5.2, on a processor that has the
/// instructions. There are 11, 13, or 15.
pub struct Keys(Vec<Block>);

// Each target has the functions called below, in a module named `own`. The
// rest of the module is the same everywhere. A `V` holds sixteen bytes.
macro_rules! shared {
    ($features:literal) => {
        use super::Block;

        /// The round keys, and the number of rounds.
        #[inline]
        #[target_feature(enable = $features)]
        fn loaded(keys: &[Block]) -> ([V; 15], usize) {
            let mut out = [from(0); 15];
            for (own, key) in out.iter_mut().zip(keys) {
                *own = from(u128::from_le_bytes(*key));
            }
            (out, (keys.len() - 1).min(14))
        }

        #[inline]
        #[target_feature(enable = $features)]
        pub(super) fn blocks(keys: &[Block], blocks: &mut [Block], decrypt: bool) {
            let (mut keys, rounds) = loaded(keys);
            if decrypt {
                keys[..=rounds].reverse();
                // The equivalent inverse cipher of FIPS 197 section 5.3.5.
                for key in &mut keys[1..rounds] {
                    *key = unmixed(*key);
                }
            }
            for group in blocks.chunks_mut(8) {
                let mut lanes = [from(0); 8];
                for (lane, block) in lanes.iter_mut().zip(group.iter()) {
                    *lane = from(u128::from_le_bytes(*block));
                }
                let lanes = if decrypt {
                    decrypted(&keys, rounds, lanes)
                } else {
                    encrypted(&keys, rounds, lanes)
                };
                for (block, lane) in group.iter_mut().zip(lanes) {
                    *block = to(lane).to_le_bytes();
                }
            }
        }

        #[inline]
        #[target_feature(enable = $features)]
        pub(super) fn counter(keys: &[Block], nonce: &[u8; 12], first: u32, data: &mut [u8]) {
            let (keys, rounds) = loaded(keys);
            let mut start = [0; 16];
            start[..12].copy_from_slice(nonce);
            let start = u128::from_le_bytes(start);
            let mut count = first;
            let mut stream = || {
                let mut lanes = [from(0); 8];
                for lane in &mut lanes {
                    *lane = from(start | u128::from(count.to_be()) << 96);
                    count = count.wrapping_add(1);
                }
                encrypted(&keys, rounds, lanes)
            };
            let (groups, rest) = data.as_chunks_mut::<128>();
            for group in groups {
                let stream = stream();
                for (block, lane) in group.as_chunks_mut::<16>().0.iter_mut().zip(stream) {
                    let sum = xor(from(u128::from_le_bytes(*block)), lane);
                    *block = to(sum).to_le_bytes();
                }
            }
            if !rest.is_empty() {
                let stream = stream();
                for (part, lane) in rest.chunks_mut(16).zip(stream) {
                    for (byte, own) in part.iter_mut().zip(to(lane).to_le_bytes()) {
                        *byte ^= own;
                    }
                }
            }
        }

        // The halves of a product, and what belongs across the two.
        #[inline]
        #[target_feature(enable = $features)]
        fn grown([low, across, high]: [V; 3], a: V, b: V) -> [V; 3] {
            let cross = crossed(a, b);
            [
                xor(low, lows(a, b)),
                xor(across, cross),
                xor(high, highs(a, b)),
            ]
        }

        /// POLYVAL (RFC 8452 section 3) of whole blocks in the byte order of
        /// GCM, from a state on.
        #[inline]
        #[target_feature(enable = $features)]
        pub(super) fn digest(powers: &[u128; 8], state: u128, blocks: &[Block]) -> u128 {
            let mut own = [from(0); 8];
            // The first block of eight takes the highest power.
            for (own, power) in own.iter_mut().rev().zip(powers) {
                *own = from(*power);
            }
            let mut state = from(state);
            // The part of the modulus above its lowest 64 bits.
            let fold = from(0xc200_0000_0000_0000);
            let mut take = |group: &[Block], powers: &[V]| {
                let mut sum = [from(0); 3];
                let mut before = state;
                for (block, power) in group.iter().zip(powers) {
                    let block = reversed(from(u128::from_le_bytes(*block)));
                    sum = grown(sum, xor(block, before), *power);
                    before = from(0);
                }
                let [low, across, high] = sum;
                let (up, down) = split(across);
                let (low, high) = (xor(low, up), xor(high, down));
                // Montgomery reduction: each step clears the lowest 64 bits.
                let low = xor(swapped(low), lows(low, fold));
                let low = xor(swapped(low), lows(low, fold));
                state = xor(low, high);
            };
            let (groups, rest) = blocks.as_chunks::<8>();
            for group in groups {
                take(group, &own);
            }
            if !rest.is_empty() {
                take(rest, &own[8 - rest.len()..]);
            }
            to(state)
        }
    };
}

#[cfg(target_arch = "aarch64")]
mod own {
    use core::arch::aarch64::*;

    type V = uint8x16_t;
    shared!("neon,aes");

    #[inline]
    #[target_feature(enable = "neon")]
    fn from(x: u128) -> V {
        vcombine_u8(vcreate_u8(x as u64), vcreate_u8((x >> 64) as u64))
    }
    #[inline]
    #[target_feature(enable = "neon")]
    fn to(x: V) -> u128 {
        let x = vreinterpretq_u64_u8(x);
        u128::from(vgetq_lane_u64::<0>(x)) | u128::from(vgetq_lane_u64::<1>(x)) << 64
    }
    #[inline]
    #[target_feature(enable = "neon")]
    fn xor(a: V, b: V) -> V {
        veorq_u8(a, b)
    }
    /// The two halves in the other order.
    #[inline]
    #[target_feature(enable = "neon")]
    fn swapped(x: V) -> V {
        vextq_u8::<8>(x, x)
    }
    #[inline]
    #[target_feature(enable = "neon")]
    fn reversed(x: V) -> V {
        swapped(vrev64q_u8(x))
    }
    /// The low half moved up, and the high half moved down.
    #[inline]
    #[target_feature(enable = "neon")]
    fn split(x: V) -> (V, V) {
        let zero = vdupq_n_u8(0);
        (vextq_u8::<8>(zero, x), vextq_u8::<8>(x, zero))
    }
    #[inline]
    #[target_feature(enable = "neon,aes")]
    fn lows(a: V, b: V) -> V {
        let (a, b) = (vreinterpretq_p64_u8(a), vreinterpretq_p64_u8(b));
        let product = vmull_p64(vgetq_lane_p64::<0>(a), vgetq_lane_p64::<0>(b));
        vreinterpretq_u8_p128(product)
    }
    #[inline]
    #[target_feature(enable = "neon,aes")]
    fn highs(a: V, b: V) -> V {
        let product = vmull_high_p64(vreinterpretq_p64_u8(a), vreinterpretq_p64_u8(b));
        vreinterpretq_u8_p128(product)
    }
    #[inline]
    #[target_feature(enable = "neon,aes")]
    fn crossed(a: V, b: V) -> V {
        let a = swapped(a);
        xor(lows(a, b), highs(a, b))
    }
    /// InvMixColumns.
    #[inline]
    #[target_feature(enable = "neon,aes")]
    fn unmixed(x: V) -> V {
        vaesimcq_u8(x)
    }
    #[inline]
    #[target_feature(enable = "neon,aes")]
    fn encrypted(keys: &[V; 15], rounds: usize, mut lanes: [V; 8]) -> [V; 8] {
        // One instruction adds a key first, and then does the other steps.
        for key in &keys[..rounds - 1] {
            for lane in &mut lanes {
                *lane = vaesmcq_u8(vaeseq_u8(*lane, *key));
            }
        }
        for lane in &mut lanes {
            *lane = xor(vaeseq_u8(*lane, keys[rounds - 1]), keys[rounds]);
        }
        lanes
    }
    #[inline]
    #[target_feature(enable = "neon,aes")]
    fn decrypted(keys: &[V; 15], rounds: usize, mut lanes: [V; 8]) -> [V; 8] {
        for key in &keys[..rounds - 1] {
            for lane in &mut lanes {
                *lane = vaesimcq_u8(vaesdq_u8(*lane, *key));
            }
        }
        for lane in &mut lanes {
            *lane = xor(vaesdq_u8(*lane, keys[rounds - 1]), keys[rounds]);
        }
        lanes
    }
}

#[cfg(target_arch = "x86_64")]
mod own {
    use core::arch::x86_64::*;

    type V = __m128i;
    shared!("aes,pclmulqdq,ssse3");

    #[inline]
    #[target_feature(enable = "sse2")]
    fn from(x: u128) -> V {
        _mm_set_epi64x((x >> 64) as i64, x as i64)
    }
    #[inline]
    #[target_feature(enable = "sse2")]
    fn to(x: V) -> u128 {
        let high = _mm_cvtsi128_si64(_mm_unpackhi_epi64(x, x)) as u64;
        u128::from(_mm_cvtsi128_si64(x) as u64) | u128::from(high) << 64
    }
    #[inline]
    #[target_feature(enable = "sse2")]
    fn xor(a: V, b: V) -> V {
        _mm_xor_si128(a, b)
    }
    /// The two halves in the other order.
    #[inline]
    #[target_feature(enable = "sse2")]
    fn swapped(x: V) -> V {
        _mm_shuffle_epi32::<0x4e>(x)
    }
    #[inline]
    #[target_feature(enable = "ssse3")]
    fn reversed(x: V) -> V {
        let order = _mm_set_epi8(0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15);
        _mm_shuffle_epi8(x, order)
    }
    /// The low half moved up, and the high half moved down.
    #[inline]
    #[target_feature(enable = "sse2")]
    fn split(x: V) -> (V, V) {
        (_mm_slli_si128::<8>(x), _mm_srli_si128::<8>(x))
    }
    #[inline]
    #[target_feature(enable = "pclmulqdq")]
    fn lows(a: V, b: V) -> V {
        _mm_clmulepi64_si128::<0x00>(a, b)
    }
    #[inline]
    #[target_feature(enable = "pclmulqdq")]
    fn highs(a: V, b: V) -> V {
        _mm_clmulepi64_si128::<0x11>(a, b)
    }
    #[inline]
    #[target_feature(enable = "pclmulqdq")]
    fn crossed(a: V, b: V) -> V {
        let one = _mm_clmulepi64_si128::<0x01>(a, b);
        xor(one, _mm_clmulepi64_si128::<0x10>(a, b))
    }
    /// InvMixColumns.
    #[inline]
    #[target_feature(enable = "aes")]
    fn unmixed(x: V) -> V {
        _mm_aesimc_si128(x)
    }
    #[inline]
    #[target_feature(enable = "aes")]
    fn encrypted(keys: &[V; 15], rounds: usize, mut lanes: [V; 8]) -> [V; 8] {
        for lane in &mut lanes {
            *lane = xor(*lane, keys[0]);
        }
        for key in &keys[1..rounds] {
            for lane in &mut lanes {
                *lane = _mm_aesenc_si128(*lane, *key);
            }
        }
        for lane in &mut lanes {
            *lane = _mm_aesenclast_si128(*lane, keys[rounds]);
        }
        lanes
    }
    #[inline]
    #[target_feature(enable = "aes")]
    fn decrypted(keys: &[V; 15], rounds: usize, mut lanes: [V; 8]) -> [V; 8] {
        for lane in &mut lanes {
            *lane = xor(*lane, keys[0]);
        }
        for key in &keys[1..rounds] {
            for lane in &mut lanes {
                *lane = _mm_aesdec_si128(*lane, *key);
            }
        }
        for lane in &mut lanes {
            *lane = _mm_aesdeclast_si128(*lane, keys[rounds]);
        }
        lanes
    }
}

/// Whether the processor has the instructions.
pub fn ready() -> bool {
    #[cfg(target_arch = "aarch64")]
    let ready = std::arch::is_aarch64_feature_detected!("neon")
        // Rust's name for it covers the carry-less multiplication too.
        && std::arch::is_aarch64_feature_detected!("aes");
    #[cfg(target_arch = "x86_64")]
    let ready = std::arch::is_x86_feature_detected!("aes")
        && std::arch::is_x86_feature_detected!("pclmulqdq")
        && std::arch::is_x86_feature_detected!("ssse3");
    ready
}

impl Keys {
    /// None where the processor lacks an instruction.
    #[inline]
    pub fn new(rounds: Vec<Block>) -> Option<Self> {
        assert!(matches!(rounds.len(), 11 | 13 | 15));
        ready().then_some(Self(rounds))
    }

    /// Encrypt independent blocks in place.
    #[inline]
    pub fn encrypt(&self, blocks: &mut [Block]) {
        // SAFETY: own::blocks is safe code whose one requirement is the
        // features that ready detected, without which there is no Keys. Core has
        // no safe way to reach these instructions.
        unsafe { own::blocks(&self.0, blocks, false) }
    }

    /// Decrypt independent blocks in place.
    #[inline]
    pub fn decrypt(&self, blocks: &mut [Block]) {
        // SAFETY: as in encrypt.
        unsafe { own::blocks(&self.0, blocks, true) }
    }

    /// Add the key stream of GCM's counter mode (SP 800-38D section 6.5), whose
    /// first block has this count.
    #[inline]
    pub fn counter(&self, nonce: &[u8; 12], first: u32, data: &mut [u8]) {
        // SAFETY: as in encrypt.
        unsafe { own::counter(&self.0, nonce, first, data) }
    }

    /// Carry POLYVAL (RFC 8452 section 3) on over blocks whose bytes are in the
    /// order of GHASH. The first of the `powers` is the key itself, and each one
    /// is the product of the one before it and the key.
    #[inline]
    pub fn digest(&self, powers: &[u128; 8], state: u128, blocks: &[Block]) -> u128 {
        // SAFETY: as in encrypt.
        unsafe { own::digest(powers, state, blocks) }
    }
}
