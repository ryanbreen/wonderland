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
                *own = load(key);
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
                    *lane = load(block);
                }
                let lanes = if decrypt {
                    decrypted(&keys[..=rounds], lanes)
                } else {
                    encrypted(&keys[..=rounds], lanes)
                };
                for (block, lane) in group.iter_mut().zip(lanes) {
                    store(block, lane);
                }
            }
        }

        #[inline]
        #[target_feature(enable = $features)]
        pub(super) fn chained(keys: &[Block], last: &mut Block, blocks: &mut [Block]) {
            let (keys, rounds) = loaded(keys);
            let mut state = load(last);
            for block in blocks {
                [state] = encrypted(&keys[..=rounds], [xor(state, load(block))]);
                store(block, state);
            }
            store(last, state);
        }

        #[inline]
        #[target_feature(enable = $features)]
        pub(super) fn counter(keys: &[Block], nonce: &[u8; 12], first: u32, data: &mut [u8]) {
            let (keys, rounds) = loaded(keys);
            let keys = &keys[..=rounds];
            let start = started(nonce);
            let mut count = first;
            let (groups, rest) = data.as_chunks_mut::<128>();
            for group in groups {
                let stream = stream(keys, start, &mut count);
                for (block, own) in group.as_chunks_mut::<16>().0.iter_mut().zip(stream) {
                    store(block, xor(load(block), own));
                }
            }
            if !rest.is_empty() {
                let stream = stream(keys, start, &mut count);
                let mut whole = [0; 128];
                whole[..rest.len()].copy_from_slice(rest);
                for (block, own) in whole.as_chunks_mut::<16>().0.iter_mut().zip(stream) {
                    store(block, xor(load(block), own));
                }
                rest.copy_from_slice(&whole[..rest.len()]);
            }
        }

        /// The counter block of a nonce, with a count of zero.
        #[inline]
        #[target_feature(enable = $features)]
        fn started(nonce: &[u8; 12]) -> V {
            let mut start = [0; 16];
            start[..12].copy_from_slice(nonce);
            load(&start)
        }

        /// The next eight blocks of the key stream.
        #[inline]
        #[target_feature(enable = $features)]
        fn stream(keys: &[V], start: V, count: &mut u32) -> [V; 8] {
            encrypted(keys, eight_counted(start, count))
        }

        /// The first eight powers of the key of the hash, the highest first, and the
        /// two halves of each one added up.
        type Powers = [[V; 2]; 8];

        /// Carry POLYVAL (RFC 8452 section 3) on from a state, over at most eight
        /// blocks in the byte order of GCM. A product takes three multiplications of
        /// halves (Karatsuba), and all share one reduction (Gueron and Kounavis,
        /// "Intel Carry-Less Multiplication Instruction and its Usage for Computing
        /// the GCM Mode", 2010).
        #[inline]
        #[target_feature(enable = $features)]
        fn summed(powers: &Powers, state: V, blocks: &[V]) -> V {
            let mut sums = [from(0); 3];
            let first = powers.len() - blocks.len();
            // The state goes in with the first block, and so last: the next group
            // waits for what comes of it.
            for (i, block) in blocks.iter().enumerate().rev() {
                let block = reversed(*block);
                let block = if i == 0 { xor(block, state) } else { block };
                add_product(&mut sums, block, &powers[first + i]);
            }
            reduced(sums)
        }
        /// Add the product of a block and a power to the sums of the low halves, those
        /// across, and the high ones.
        #[inline]
        #[target_feature(enable = $features)]
        fn add_product([low, across, high]: &mut [V; 3], block: V, [power, both]: &[V; 2]) {
            *low = xor(*low, lows(block, *power));
            *high = xor(*high, highs(block, *power));
            *across = xor(*across, lows(xor(block, swapped(block)), *both));
        }
        #[inline]
        #[target_feature(enable = $features)]
        fn reduced([low, across, high]: [V; 3]) -> V {
            let (up, down) = split(xor(across, xor(low, high)));
            let (low, high) = (xor(low, up), xor(high, down));
            // Montgomery reduction: each step clears the lowest 64 bits, with the part
            // of the modulus above them.
            let fold = from(0xc200_0000_0000_0000);
            let low = xor(swapped(low), lows(low, fold));
            let low = xor(swapped(low), lows(low, fold));
            xor(low, high)
        }

        /// Encrypt or decrypt with GCM (SP 800-38D section 7), and hash each group of
        /// blocks while it is at hand. The result is the tag.
        #[inline]
        #[target_feature(enable = $features)]
        pub(super) fn sealed<const SEAL: bool>(
            keys: &[Block],
            powers: &[u128; 8],
            nonce: &[u8; 12],
            aad: &[u8],
            data: &mut [u8],
        ) -> Block {
            match keys.len() {
                11 => sized::<SEAL, 11>(keys, powers, nonce, aad, data),
                13 => sized::<SEAL, 13>(keys, powers, nonce, aad, data),
                _ => sized::<SEAL, 15>(keys, powers, nonce, aad, data),
            }
        }

        // With the number of keys known, no round needs a loop.
        #[inline]
        #[target_feature(enable = $features)]
        fn sized<const SEAL: bool, const KEYS: usize>(
            keys: &[Block],
            powers: &[u128; 8],
            nonce: &[u8; 12],
            aad: &[u8],
            data: &mut [u8],
        ) -> Block {
            let (keys, _) = loaded(keys);
            let keys = &keys[..KEYS];
            let mut own: Powers = [[from(0); 2]; 8];
            for (own, power) in own.iter_mut().rev().zip(powers) {
                let power = from(*power);
                *own = [power, xor(power, swapped(power))];
            }
            let powers = &own;
            let start = started(nonce);
            let [mask] = encrypted(keys, [counted(start, 1)]);
            let sizes = [aad.len(), data.len()].map(|size| (size as u64 * 8).to_be_bytes());
            let sizes = load(sizes.as_flattened().first_chunk().unwrap());

            let mut state = from(0);
            for part in aad.chunks(16) {
                let mut block = [0; 16];
                block[..part.len()].copy_from_slice(part);
                state = summed(powers, state, &[load(&block)]);
            }
            let mut count = 2;
            let (groups, rest) = data.as_chunks_mut::<128>();
            // What goes out is there for the hash one group late.
            let mut late: Option<[V; 8]> = None;
            for group in groups {
                let group = group.as_chunks_mut::<16>().0;
                let mut lanes;
                if ASIDE && !SEAL {
                    let mut text = [start; 8];
                    for (own, block) in text.iter_mut().zip(&*group) {
                        *own = load(block);
                    }
                    (lanes, state) =
                        both(keys, eight_counted(start, &mut count), powers, state, &text);
                } else if let Some(text) = &late {
                    (lanes, state) =
                        both(keys, eight_counted(start, &mut count), powers, state, text);
                } else {
                    lanes = stream(keys, start, &mut count);
                }
                for (block, lane) in group.iter_mut().zip(&mut lanes) {
                    let old = load(block);
                    let new = xor(old, *lane);
                    store(block, new);
                    *lane = if SEAL { new } else { old };
                }
                if !ASIDE {
                    state = summed(powers, state, &lanes);
                } else if SEAL {
                    late = Some(lanes);
                }
            }
            if let Some(text) = &late {
                state = summed(powers, state, text);
            }
            if !rest.is_empty() {
                let mut lanes = stream(keys, start, &mut count);
                let mut old = [0; 128];
                old[..rest.len()].copy_from_slice(rest);
                let mut new = [0; 128];
                let pairs = old.as_chunks::<16>().0.iter();
                for ((old, new), lane) in pairs.zip(new.as_chunks_mut().0).zip(&lanes) {
                    store(new, xor(load(old), *lane));
                }
                rest.copy_from_slice(&new[..rest.len()]);
                // The hash is over zeros after the end.
                new[rest.len()..].fill(0);
                let text = if SEAL { &new } else { &old };
                for (lane, block) in lanes.iter_mut().zip(text.as_chunks().0) {
                    *lane = load(block);
                }
                state = summed(powers, state, &lanes[..rest.len().div_ceil(16)]);
            }
            state = summed(powers, state, &[sizes]);
            let mut tag = [0; 16];
            store(&mut tag, xor(reversed(state), mask));
            tag
        }
    };
}

#[cfg(target_arch = "aarch64")]
mod own {
    use core::arch::aarch64::*;

    type V = uint8x16_t;
    /// Whether the hash goes along with the rounds. These processors look far enough ahead to do
    /// both at once as they are.
    const ASIDE: bool = false;
    shared!("neon,aes");

    #[inline]
    #[target_feature(enable = "neon,aes")]
    fn both(keys: &[V], lanes: [V; 8], powers: &Powers, state: V, text: &[V; 8]) -> ([V; 8], V) {
        (encrypted(keys, lanes), summed(powers, state, text))
    }
    /// The next eight counter blocks.
    #[inline]
    #[target_feature(enable = "neon")]
    fn eight_counted(start: V, count: &mut u32) -> [V; 8] {
        let mut lanes = [start; 8];
        for (i, lane) in lanes.iter_mut().enumerate() {
            *lane = counted(start, count.wrapping_add(i as u32));
        }
        *count = count.wrapping_add(8);
        lanes
    }

    #[inline]
    #[target_feature(enable = "neon")]
    fn from(x: u128) -> V {
        vcombine_u8(vcreate_u8(x as u64), vcreate_u8((x >> 64) as u64))
    }
    #[inline]
    #[target_feature(enable = "neon")]
    fn load(block: &Block) -> V {
        // SAFETY: the reference is good for the sixteen bytes that this reads, with
        // any alignment.
        unsafe { vld1q_u8(block.as_ptr()) }
    }
    #[inline]
    #[target_feature(enable = "neon")]
    fn store(block: &mut Block, x: V) {
        // SAFETY: the reference is good for the sixteen bytes that this writes, with
        // any alignment.
        unsafe { vst1q_u8(block.as_mut_ptr(), x) }
    }
    /// The block with a count in its last word, whose bytes are big-endian.
    #[inline]
    #[target_feature(enable = "neon")]
    fn counted(start: V, count: u32) -> V {
        let words = vreinterpretq_u32_u8(start);
        vreinterpretq_u8_u32(vsetq_lane_u32::<3>(count.to_be(), words))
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
    /// InvMixColumns.
    #[inline]
    #[target_feature(enable = "neon,aes")]
    fn unmixed(x: V) -> V {
        vaesimcq_u8(x)
    }
    #[inline]
    #[target_feature(enable = "neon,aes")]
    fn encrypted<const N: usize>(keys: &[V], mut lanes: [V; N]) -> [V; N] {
        let [keys @ .., before, last] = keys else {
            return lanes;
        };
        // One instruction adds a key first, and then does the other steps.
        for key in keys {
            for lane in &mut lanes {
                *lane = vaesmcq_u8(vaeseq_u8(*lane, *key));
            }
        }
        for lane in &mut lanes {
            *lane = xor(vaeseq_u8(*lane, *before), *last);
        }
        lanes
    }
    #[inline]
    #[target_feature(enable = "neon,aes")]
    fn decrypted(keys: &[V], mut lanes: [V; 8]) -> [V; 8] {
        let [keys @ .., before, last] = keys else {
            return lanes;
        };
        for key in keys {
            for lane in &mut lanes {
                *lane = vaesimcq_u8(vaesdq_u8(*lane, *key));
            }
        }
        for lane in &mut lanes {
            *lane = xor(vaesdq_u8(*lane, *before), *last);
        }
        lanes
    }
}

#[cfg(target_arch = "x86_64")]
mod own {
    use core::arch::x86_64::*;

    type V = __m128i;
    /// Whether the hash goes along with the rounds. A round of eight blocks keeps one part of the
    /// processor busy, and a product another one.
    const ASIDE: bool = true;
    shared!("aes,pclmulqdq,ssse3");

    /// Encrypt eight blocks, and carry the hash on over eight others.
    #[inline]
    #[target_feature(enable = "aes,pclmulqdq,ssse3")]
    fn both(
        keys: &[V],
        mut lanes: [V; 8],
        powers: &Powers,
        state: V,
        text: &[V; 8],
    ) -> ([V; 8], V) {
        let [first, keys @ .., last] = keys else {
            return (lanes, state);
        };
        for lane in &mut lanes {
            *lane = xor(*lane, *first);
        }
        // There are nine rounds or more between the first and the last.
        let mut sums = [from(0); 3];
        for (i, key) in keys.iter().enumerate() {
            for lane in &mut lanes {
                *lane = _mm_aesenc_si128(*lane, *key);
            }
            // The state goes in with the first block, and so last.
            if i < 8 {
                let block = reversed(text[7 - i]);
                let block = if i == 7 { xor(block, state) } else { block };
                add_product(&mut sums, block, &powers[7 - i]);
            }
        }
        for lane in &mut lanes {
            *lane = _mm_aesenclast_si128(*lane, *last);
        }
        (lanes, reduced(sums))
    }
    /// The next eight counter blocks.
    #[inline]
    #[target_feature(enable = "ssse3")]
    fn eight_counted(start: V, count: &mut u32) -> [V; 8] {
        // The last word as a number. The bytes before it stay where they are.
        let order = _mm_set_epi8(12, 13, 14, 15, 11, 10, 9, 8, 7, 6, 5, 4, 3, 2, 1, 0);
        let first = _mm_shuffle_epi8(counted(start, *count), order);
        let mut lanes = [first; 8];
        for (i, lane) in lanes.iter_mut().enumerate() {
            *lane = _mm_shuffle_epi8(
                _mm_add_epi32(first, _mm_set_epi32(i as i32, 0, 0, 0)),
                order,
            );
        }
        *count = count.wrapping_add(8);
        lanes
    }

    #[inline]
    #[target_feature(enable = "sse2")]
    fn from(x: u128) -> V {
        _mm_set_epi64x((x >> 64) as i64, x as i64)
    }
    #[inline]
    #[target_feature(enable = "sse2")]
    fn load(block: &Block) -> V {
        // SAFETY: the reference is good for the sixteen bytes that this reads, with
        // any alignment.
        unsafe { _mm_loadu_si128(block.as_ptr().cast()) }
    }
    #[inline]
    #[target_feature(enable = "sse2")]
    fn store(block: &mut Block, x: V) {
        // SAFETY: the reference is good for the sixteen bytes that this writes, with
        // any alignment.
        unsafe { _mm_storeu_si128(block.as_mut_ptr().cast(), x) }
    }
    /// The block with a count in its last word, whose bytes are big-endian. The word
    /// is zero before.
    #[inline]
    #[target_feature(enable = "sse2")]
    fn counted(start: V, count: u32) -> V {
        let count = _mm_cvtsi32_si128(count.to_be() as i32);
        xor(start, _mm_slli_si128::<12>(count))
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
    /// InvMixColumns.
    #[inline]
    #[target_feature(enable = "aes")]
    fn unmixed(x: V) -> V {
        _mm_aesimc_si128(x)
    }
    #[inline]
    #[target_feature(enable = "aes")]
    fn encrypted<const N: usize>(keys: &[V], mut lanes: [V; N]) -> [V; N] {
        let [first, keys @ .., last] = keys else {
            return lanes;
        };
        for lane in &mut lanes {
            *lane = xor(*lane, *first);
        }
        for key in keys {
            for lane in &mut lanes {
                *lane = _mm_aesenc_si128(*lane, *key);
            }
        }
        for lane in &mut lanes {
            *lane = _mm_aesenclast_si128(*lane, *last);
        }
        lanes
    }
    #[inline]
    #[target_feature(enable = "aes")]
    fn decrypted(keys: &[V], mut lanes: [V; 8]) -> [V; 8] {
        let [first, keys @ .., last] = keys else {
            return lanes;
        };
        for lane in &mut lanes {
            *lane = xor(*lane, *first);
        }
        for key in keys {
            for lane in &mut lanes {
                *lane = _mm_aesdec_si128(*lane, *key);
            }
        }
        for lane in &mut lanes {
            *lane = _mm_aesdeclast_si128(*lane, *last);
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
        // SAFETY: own::blocks is safe code whose one requirement is the features that
        // ready detected, without which there is no Keys.
        unsafe { own::blocks(&self.0, blocks, false) }
    }

    /// Decrypt independent blocks in place.
    #[inline]
    pub fn decrypt(&self, blocks: &mut [Block]) {
        // SAFETY: as in encrypt.
        unsafe { own::blocks(&self.0, blocks, true) }
    }

    /// Encrypt blocks in place in CBC mode (SP 800-38A section 6.2). `last` is the vector, or the
    /// encrypted block before them, and then the last one of them.
    #[inline]
    pub fn chain(&self, last: &mut Block, blocks: &mut [Block]) {
        // SAFETY: as in encrypt.
        unsafe { own::chained(&self.0, last, blocks) }
    }

    /// Add the key stream of GCM's counter mode (SP 800-38D section 6.5), whose
    /// first block has this count.
    #[inline]
    pub fn counter(&self, nonce: &[u8; 12], first: u32, data: &mut [u8]) {
        // SAFETY: as in encrypt.
        unsafe { own::counter(&self.0, nonce, first, data) }
    }

    /// Encrypt data with GCM (SP 800-38D section 7.1) and a nonce of 96 bits, whose
    /// tag is the result. The first of the `powers` is the key of POLYVAL (RFC 8452
    /// appendix A), and each one is the product of the one before it and the key.
    #[inline]
    pub fn seal(&self, powers: &[u128; 8], nonce: &[u8; 12], aad: &[u8], data: &mut [u8]) -> Block {
        // SAFETY: as in encrypt.
        unsafe { own::sealed::<true>(&self.0, powers, nonce, aad, data) }
    }

    /// Decrypt what `seal` made. The result is the tag that belongs to it. The data
    /// means nothing before the caller has compared that one.
    #[inline]
    pub fn open(&self, powers: &[u128; 8], nonce: &[u8; 12], aad: &[u8], data: &mut [u8]) -> Block {
        // SAFETY: as in encrypt.
        unsafe { own::sealed::<false>(&self.0, powers, nonce, aad, data) }
    }
}
