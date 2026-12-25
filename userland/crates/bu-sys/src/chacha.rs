//! ChaCha20 (RFC 8439 section 2.4), four blocks at a time, with the vector
//! instructions that every processor of a target has.
//!
//! The function is inline, so the caller compiles it at its own optimization
//! level.

// Each target has the functions called below. A `V` holds the same word of four
// blocks.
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

        /// Add the stream to L groups of four blocks. `each` gets the parts of `before`
        /// or, without that, of the groups as they were, a few blocks at a time between
        /// the rounds.
        #[inline]
        #[target_feature(enable = $features)]
        fn some<const L: usize>(
            input: &[u32; 16],
            first: u32,
            before: Option<&[[u8; 256]]>,
            groups: &mut [[u8; 256]],
            each: &mut impl FnMut(&[[u8; 16]]),
        ) {
            let mut start = [[words([0; 4]); L]; 16];
            for (slot, word) in start.iter_mut().zip(input) {
                *slot = [words([*word; 4]); L];
            }
            for (i, slot) in start[12].iter_mut().enumerate() {
                let base = first.wrapping_add(4 * i as u32);
                *slot = words([0, 1, 2, 3].map(|i| base.wrapping_add(i)));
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
    };
}

#[cfg(all(target_arch = "aarch64", target_feature = "neon"))]
mod own {
    use super::Order;
    use core::arch::aarch64::*;

    type V = uint32x4_t;
    /// This target has 32 registers for them.
    const WIDE: usize = 2;
    shared!("neon");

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
        // SAFETY: own::groups is safe code whose one requirement is a feature
        // that the whole program is compiled for, as the conditions here say.
        // Core has no safe way to reach these instructions, and the compiler
        // does not find them in plain loops.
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
