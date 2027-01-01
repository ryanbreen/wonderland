//! ChaCha20 (RFC 8439 section 2.4), four blocks at a time, with the vector
//! instructions that every processor of a target has, or eight with AVX2.
//!
//! The function is inline, so the caller compiles it at its own optimization
//! level.

// Each target has the functions called below. A `V` holds the same word of as many
// blocks as `BLOCKS` says.
#[cfg(any(
    all(target_arch = "aarch64", target_feature = "neon"),
    all(target_arch = "x86_64", target_feature = "sse2")
))]
macro_rules! shared {
    ($features:literal) => {
        // Each step works on L vectors at once, as one step alone waits for the
        // one before it longer than it works.
        #[inline]
        #[target_feature(enable = $features)]
        fn mixed<const TURN: i32, const BACK: i32, const L: usize>(
            state: &mut [[V; L]; 16],
            a: usize,
            b: usize,
            d: usize,
        ) {
            for i in 0..L {
                state[a][i] = add(state[a][i], state[b][i]);
            }
            for i in 0..L {
                state[d][i] = turned::<TURN, BACK>(xor(state[d][i], state[a][i]));
            }
        }
        #[inline]
        #[target_feature(enable = $features)]
        fn quarter<const L: usize>(
            state: &mut [[V; L]; 16],
            a: usize,
            b: usize,
            c: usize,
            d: usize,
        ) {
            mixed::<16, 16, L>(state, a, b, d);
            mixed::<12, 20, L>(state, c, d, b);
            mixed::<8, 24, L>(state, a, b, d);
            mixed::<7, 25, L>(state, c, d, b);
        }

        /// Add the stream to L times as many blocks as a vector has words. `each` gets the
        /// parts of `before` or, without that, of the groups as they were, a few blocks at a
        /// time between the rounds.
        #[inline]
        #[target_feature(enable = $features)]
        pub(super) fn some<const L: usize>(
            input: &[u32; 16],
            first: u32,
            before: Option<&[[u8; 256]]>,
            groups: &mut [[u8; 256]],
            each: &mut impl FnMut(&[[u8; 16]]),
        ) {
            let mut start = [[every(0); L]; 16];
            for (slot, word) in start.iter_mut().zip(input) {
                *slot = [every(*word); L];
            }
            for (i, slot) in start[12].iter_mut().enumerate() {
                *slot = counted(first.wrapping_add((BLOCKS * i) as u32));
            }
            let mut state = start;
            let text = before.unwrap_or(groups).as_flattened().as_chunks::<16>().0;
            let mut parts = text.chunks(text.len().div_ceil(10).max(1));
            for _ in 0..10 {
                if let Some(part) = parts.next() {
                    each(part);
                }
                // Not a loop, so that the state stays in registers.
                quarter(&mut state, 0, 4, 8, 12);
                quarter(&mut state, 1, 5, 9, 13);
                quarter(&mut state, 2, 6, 10, 14);
                quarter(&mut state, 3, 7, 11, 15);
                quarter(&mut state, 0, 5, 10, 15);
                quarter(&mut state, 1, 6, 11, 12);
                quarter(&mut state, 2, 7, 8, 13);
                quarter(&mut state, 3, 4, 9, 14);
            }
            give(&state, &start, groups);
        }
    };
}

/// What those with vectors of four words have alike.
#[cfg(any(
    all(target_arch = "aarch64", target_feature = "neon"),
    all(target_arch = "x86_64", target_feature = "sse2")
))]
macro_rules! of_four {
    ($features:literal) => {
        const BLOCKS: usize = 4;

        #[inline]
        #[target_feature(enable = $features)]
        pub(super) fn groups(
            input: &[u32; 16],
            data: &mut [[u8; 256]],
            order: Order,
            each: &mut impl FnMut(&[[u8; 16]]),
        ) {
            let mut at = 0;
            // What went out last, and `each` has not had.
            let mut late = 0;
            while at < data.len() {
                let wide = if data.len() - at < WIDE { 1 } else { WIDE };
                let (done, rest) = data.split_at_mut(at);
                let before = match order {
                    Order::Before => None,
                    Order::After => Some(&done[at - late..]),
                };
                let first = input[12].wrapping_add(4 * at as u32);
                if wide == WIDE {
                    some::<WIDE>(input, first, before, &mut rest[..WIDE], each);
                } else {
                    some::<1>(input, first, before, &mut rest[..1], each);
                }
                (at, late) = (at + wide, wide);
            }
            if order == Order::After {
                each(data[at - late..].as_flattened().as_chunks().0);
            }
        }

        #[inline]
        #[target_feature(enable = $features)]
        fn every(word: u32) -> V {
            words([word; 4])
        }
        #[inline]
        #[target_feature(enable = $features)]
        fn counted(first: u32) -> V {
            words([0, 1, 2, 3].map(|i| first.wrapping_add(i)))
        }
        /// Add the sums of both states to the groups of blocks.
        #[inline]
        #[target_feature(enable = $features)]
        fn give<const L: usize>(
            state: &[[V; L]; 16],
            start: &[[V; L]; 16],
            groups: &mut [[u8; 256]],
        ) {
            for (i, group) in groups.iter_mut().enumerate() {
                for row in 0..4 {
                    let word = |at: usize| add(state[at][i], start[at][i]);
                    // No map: it stands outside of this function, and so calls the vectors.
                    let at = 4 * row;
                    let own = across([word(at), word(at + 1), word(at + 2), word(at + 3)]);
                    for (block, own) in own.into_iter().enumerate() {
                        let part = &mut group[64 * block + 16 * row..];
                        let part: &mut [u8; 16] = part.first_chunk_mut().unwrap();
                        *part = to(xor(from(u128::from_le_bytes(*part)), own)).to_le_bytes();
                    }
                }
            }
        }
    };
}

#[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
mod own {
    use super::Order;
    use core::arch::aarch64::*;

    type V = uint32x4_t;
    /// This target has 32 registers for them, and so for two groups at once.
    const WIDE: usize = 2;
    shared!("neon");
    of_four!("neon");

    #[inline]
    #[target_feature(enable = "neon")]
    fn from(x: u128) -> V {
        vcombine_u32(vcreate_u32(x as u64), vcreate_u32((x >> 64) as u64))
    }
    #[inline]
    #[target_feature(enable = "neon")]
    fn words([a, b, c, d]: [u32; 4]) -> V {
        let pair = |x: u32, y: u32| vcreate_u32(u64::from(x) | u64::from(y) << 32);
        vcombine_u32(pair(a, b), pair(c, d))
    }
    #[inline]
    #[target_feature(enable = "neon")]
    fn to(x: V) -> u128 {
        let x = vreinterpretq_u64_u32(x);
        u128::from(vgetq_lane_u64::<0>(x)) | u128::from(vgetq_lane_u64::<1>(x)) << 64
    }
    #[inline]
    #[target_feature(enable = "neon")]
    fn add(a: V, b: V) -> V {
        vaddq_u32(a, b)
    }
    #[inline]
    #[target_feature(enable = "neon")]
    fn xor(a: V, b: V) -> V {
        veorq_u32(a, b)
    }
    #[inline]
    #[target_feature(enable = "neon")]
    fn turned<const LEFT: i32, const RIGHT: i32>(x: V) -> V {
        if LEFT == 16 {
            return vreinterpretq_u32_u16(vrev32q_u16(vreinterpretq_u16_u32(x)));
        }
        if LEFT == 8 {
            const ORDER: u128 = 0x0e0d_0c0f_0a09_080b_0605_0407_0201_0003;
            let order = vreinterpretq_u8_u32(from(ORDER));
            return vreinterpretq_u32_u8(vqtbl1q_u8(vreinterpretq_u8_u32(x), order));
        }
        vsriq_n_u32::<RIGHT>(vshlq_n_u32::<LEFT>(x), x)
    }
    /// Rows from columns.
    #[inline]
    #[target_feature(enable = "neon")]
    fn across([a, b, c, d]: [V; 4]) -> [V; 4] {
        let wide = |a: V, b: V| (vreinterpretq_u64_u32(a), vreinterpretq_u64_u32(b));
        let (low, high) = (
            wide(vzip1q_u32(a, b), vzip1q_u32(c, d)),
            wide(vzip2q_u32(a, b), vzip2q_u32(c, d)),
        );
        [
            vreinterpretq_u32_u64(vzip1q_u64(low.0, low.1)),
            vreinterpretq_u32_u64(vzip2q_u64(low.0, low.1)),
            vreinterpretq_u32_u64(vzip1q_u64(high.0, high.1)),
            vreinterpretq_u32_u64(vzip2q_u64(high.0, high.1)),
        ]
    }
}

#[cfg(all(target_arch = "x86_64", target_feature = "sse2"))]
mod own {
    use super::Order;
    use core::arch::x86_64::*;

    type V = __m128i;
    /// This target has 16 registers for them.
    const WIDE: usize = 1;
    shared!("sse2");
    of_four!("sse2");

    #[inline]
    #[target_feature(enable = "sse2")]
    fn from(x: u128) -> V {
        _mm_set_epi64x((x >> 64) as i64, x as i64)
    }
    #[inline]
    #[target_feature(enable = "sse2")]
    fn words([a, b, c, d]: [u32; 4]) -> V {
        _mm_set_epi32(d as i32, c as i32, b as i32, a as i32)
    }
    #[inline]
    #[target_feature(enable = "sse2")]
    fn to(x: V) -> u128 {
        let high = _mm_cvtsi128_si64(_mm_unpackhi_epi64(x, x)) as u64;
        u128::from(_mm_cvtsi128_si64(x) as u64) | u128::from(high) << 64
    }
    #[inline]
    #[target_feature(enable = "sse2")]
    fn add(a: V, b: V) -> V {
        _mm_add_epi32(a, b)
    }
    #[inline]
    #[target_feature(enable = "sse2")]
    fn xor(a: V, b: V) -> V {
        _mm_xor_si128(a, b)
    }
    #[inline]
    #[target_feature(enable = "sse2")]
    fn turned<const LEFT: i32, const RIGHT: i32>(x: V) -> V {
        if LEFT == 16 {
            return _mm_shufflehi_epi16::<0xb1>(_mm_shufflelo_epi16::<0xb1>(x));
        }
        _mm_or_si128(_mm_slli_epi32::<LEFT>(x), _mm_srli_epi32::<RIGHT>(x))
    }
    /// Rows from columns.
    #[inline]
    #[target_feature(enable = "sse2")]
    fn across([a, b, c, d]: [V; 4]) -> [V; 4] {
        let (low, other) = (_mm_unpacklo_epi32(a, b), _mm_unpacklo_epi32(c, d));
        let (high, more) = (_mm_unpackhi_epi32(a, b), _mm_unpackhi_epi32(c, d));
        [
            _mm_unpacklo_epi64(low, other),
            _mm_unpackhi_epi64(low, other),
            _mm_unpacklo_epi64(high, more),
            _mm_unpackhi_epi64(high, more),
        ]
    }
}

/// Eight blocks at a time, with AVX2. Ordinary products get mulx along with it, which leaves the
/// flags to the sums.
#[cfg(all(target_arch = "x86_64", target_feature = "sse2"))]
mod eight {
    use super::{own::some as single, Order};
    use core::arch::x86_64::*;

    type V = __m256i;
    const BLOCKS: usize = 8;
    shared!("avx2");

    /// The hash has vectors of its own here, and so needs the registers. It goes over 4 KiB at a
    /// time, before the stream is added or after that.
    #[inline]
    #[target_feature(enable = "avx2")]
    pub(super) fn groups(
        input: &[u32; 16],
        data: &mut [[u8; 256]],
        order: Order,
        each: &mut impl FnMut(&[[u8; 16]]),
    ) {
        let mut first = input[12];
        for part in data.chunks_mut(16) {
            if order == Order::Before {
                each(part.as_flattened().as_chunks().0);
            }
            for own in part.chunks_mut(2) {
                if own.len() == 2 {
                    some::<1>(input, first, None, own, &mut |_| ());
                } else {
                    single::<1>(input, first, None, own, &mut |_| ());
                }
                first = first.wrapping_add(4 * own.len() as u32);
            }
            if order == Order::After {
                each(part.as_flattened().as_chunks().0);
            }
        }
    }

    #[inline]
    #[target_feature(enable = "avx2")]
    fn every(word: u32) -> V {
        _mm256_set1_epi32(word as i32)
    }
    #[inline]
    #[target_feature(enable = "avx2")]
    fn counted(first: u32) -> V {
        _mm256_add_epi32(every(first), _mm256_setr_epi32(0, 1, 2, 3, 4, 5, 6, 7))
    }
    #[inline]
    #[target_feature(enable = "avx2")]
    fn add(a: V, b: V) -> V {
        _mm256_add_epi32(a, b)
    }
    #[inline]
    #[target_feature(enable = "avx2")]
    fn xor(a: V, b: V) -> V {
        _mm256_xor_si256(a, b)
    }
    #[inline]
    #[target_feature(enable = "avx2")]
    fn turned<const LEFT: i32, const RIGHT: i32>(x: V) -> V {
        if LEFT != 16 && LEFT != 8 {
            return _mm256_or_si256(_mm256_slli_epi32::<LEFT>(x), _mm256_srli_epi32::<RIGHT>(x));
        }
        // The bytes of each word in another order. Two turns by 16 and 8 are one by 24, and one by
        // 16 is a shuffle of half words, and the compiler would take twice as many steps for that.
        #[repr(align(32))]
        struct Places([u8; 32]);
        static SIXTEEN: Places = places(2);
        static EIGHT: Places = places(3);
        const fn places(first: usize) -> Places {
            let (mut out, mut i) = ([0; 32], 0);
            while i < 32 {
                out[i] = (i % 16 / 4 * 4 + (i + first) % 4) as u8;
                i += 1;
            }
            Places(out)
        }
        let places = if LEFT == 16 { &SIXTEEN } else { &EIGHT };
        let out: V;
        // SAFETY: the instruction is one of AVX2, which the function requires, and reads the 32
        // bytes of the places, whose address it needs to be a multiple of 32.
        unsafe {
            core::arch::asm!(
                "vpshufb {out}, {x}, [{places}]",
                out = lateout(ymm_reg) out,
                x = in(ymm_reg) x,
                places = in(reg) places.0.as_ptr(),
                options(pure, readonly, nostack, preserves_flags)
            );
        }
        out
    }
    /// Rows from columns, in each half.
    #[inline]
    #[target_feature(enable = "avx2")]
    fn across([a, b, c, d]: [V; 4]) -> [V; 4] {
        let (low, other) = (_mm256_unpacklo_epi32(a, b), _mm256_unpacklo_epi32(c, d));
        let (high, more) = (_mm256_unpackhi_epi32(a, b), _mm256_unpackhi_epi32(c, d));
        [
            _mm256_unpacklo_epi64(low, other),
            _mm256_unpackhi_epi64(low, other),
            _mm256_unpacklo_epi64(high, more),
            _mm256_unpackhi_epi64(high, more),
        ]
    }
    /// Add the sums of both states to the groups, two for each vector of a word.
    #[inline]
    #[target_feature(enable = "avx2")]
    fn give<const L: usize>(state: &[[V; L]; 16], start: &[[V; L]; 16], groups: &mut [[u8; 256]]) {
        for (i, groups) in groups.chunks_exact_mut(2).enumerate() {
            let parts = groups.as_flattened_mut().as_chunks_mut::<32>().0;
            let word = |at: usize| add(state[at][i], start[at][i]);
            for half in 0..2 {
                let at = 8 * half;
                let one = across([word(at), word(at + 1), word(at + 2), word(at + 3)]);
                let two = across([word(at + 4), word(at + 5), word(at + 6), word(at + 7)]);
                for block in 0..4 {
                    // The lower halves are of the first four blocks, and the upper ones of the
                    // others.
                    let near = _mm256_permute2x128_si256::<0x20>(one[block], two[block]);
                    let far = _mm256_permute2x128_si256::<0x31>(one[block], two[block]);
                    for (at, own) in [(2 * block + half, near), (8 + 2 * block + half, far)] {
                        let part = &mut parts[at];
                        // SAFETY: a part has the 32 bytes that are read and written, at any
                        // address.
                        unsafe {
                            let old = _mm256_loadu_si256(part.as_ptr().cast());
                            _mm256_storeu_si256(part.as_mut_ptr().cast(), xor(old, own));
                        }
                    }
                }
            }
        }
    }
}

/// When a hash over what is encrypted gets it: from the data as it comes, or from
/// what goes out.
#[derive(Clone, Copy, PartialEq)]
pub enum Order {
    Before,
    After,
}

/// Add the key stream to groups of four blocks. `input` is the state of RFC 8439
/// section 2.3 for the first block. `each` gets all that is encrypted, in order, a few
/// blocks at a time: ordinary arithmetic on them runs beside that of the vectors.
/// Without vector instructions this changes nothing and says so.
#[inline]
pub fn groups(
    input: &[u32; 16],
    data: &mut [[u8; 256]],
    order: Order,
    mut each: impl FnMut(&[[u8; 16]]),
) -> bool {
    #[cfg(any(
        all(target_arch = "aarch64", target_feature = "neon"),
        all(target_arch = "x86_64", target_feature = "sse2")
    ))]
    {
        #[cfg(target_arch = "x86_64")]
        if crate::newer::is_newer() {
            // SAFETY: eight::groups is safe code whose one requirement is the features that
            // is_newer found.
            unsafe { eight::groups(input, data, order, &mut each) };
            return true;
        }
        // SAFETY: own::groups is safe code whose one requirement is a feature that the whole
        // program is compiled for, as the conditions here say.
        unsafe { own::groups(input, data, order, &mut each) };
        true
    }
    #[cfg(not(any(
        all(target_arch = "aarch64", target_feature = "neon"),
        all(target_arch = "x86_64", target_feature = "sse2")
    )))]
    {
        let _ = (input, data, order, &mut each);
        false
    }
}

/// Both widths add the same, and give the same to the hash in the same order, over every number of
/// groups and the counter's way round.
#[cfg(target_arch = "x86_64")]
#[test]
fn eight_blocks_are_twice_four() {
    if !crate::newer::is_newer() {
        return;
    }
    for count in 0..7 {
        for (order, first) in [(Order::Before, 5), (Order::After, u32::MAX - 9)] {
            let mut input = std::array::from_fn(|i| (i as u32 + 1).wrapping_mul(0x9e37_79b9));
            input[12] = first;
            let text: Vec<u8> = (0..256 * count).map(|i| (i * 7 + 1) as u8).collect();
            let text = text.as_chunks::<256>().0;
            let [mut one, mut two] = [(); 2].map(|()| (text.to_vec(), Vec::new()));
            // SAFETY: the processor has the features, by the test above and the target.
            unsafe {
                own::groups(&input, &mut one.0, order, &mut |part| {
                    one.1.extend_from_slice(part)
                });
                eight::groups(&input, &mut two.0, order, &mut |part| {
                    two.1.extend_from_slice(part)
                });
            }
            assert!(one == two, "{count}");
            let given = if order == Order::Before { text } else { &one.0 };
            assert!(one.1.as_flattened() == given.as_flattened(), "{count}");
        }
    }
}
