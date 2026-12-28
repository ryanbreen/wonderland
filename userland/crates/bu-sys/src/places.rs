//! Where a byte is in a text, 64 bytes at a time. This finds the ends of lines, words, and
//! fields, which are often so near each other that a search from each to the next one costs more
//! than what is done with them.

/// The number of bytes in a block, and of bits in the answer for it.
pub const BLOCK: usize = 64;

/// Which bytes of a block are `byte`: the lowest bit stands for the first of them.
#[inline(always)]
pub fn in_block(block: &[u8; BLOCK], byte: u8) -> u64 {
    #[cfg(target_arch = "x86_64")]
    {
        use std::arch::x86_64::*;
        let mut bits = 0;
        let mut i = 0;
        while i < 4 {
            // SAFETY: SSE2 is in every processor of this kind. The load reads 16 of the 64 bytes
            // of the block, from i * 16 on with i below 4, at any alignment.
            let mask = unsafe {
                let part = _mm_loadu_si128(block.as_ptr().add(i * 16).cast());
                _mm_movemask_epi8(_mm_cmpeq_epi8(part, _mm_set1_epi8(byte as i8)))
            };
            bits |= u64::from(mask as u16) << (i * 16);
            i += 1;
        }
        bits
    }
    #[cfg(target_arch = "aarch64")]
    {
        use std::arch::aarch64::*;
        const BITS: [u8; 16] = [1, 2, 4, 8, 16, 32, 64, 128, 1, 2, 4, 8, 16, 32, 64, 128];
        // SAFETY: NEON is in every processor of this kind. The loads read the 16 bytes of `BITS`
        // and the 64 bytes of the block, at any alignment.
        unsafe {
            let (wanted, bits) = (vdupq_n_u8(byte), vld1q_u8(BITS.as_ptr()));
            let parts = vld1q_u8_x4(block.as_ptr());
            // Each byte that is found leaves its bit, and three rounds of sums of neighbors
            // gather eight of them in a byte.
            let one = vandq_u8(vceqq_u8(parts.0, wanted), bits);
            let two = vandq_u8(vceqq_u8(parts.1, wanted), bits);
            let three = vandq_u8(vceqq_u8(parts.2, wanted), bits);
            let four = vandq_u8(vceqq_u8(parts.3, wanted), bits);
            let sums = vpaddq_u8(vpaddq_u8(one, two), vpaddq_u8(three, four));
            vgetq_lane_u64::<0>(vreinterpretq_u64_u8(vpaddq_u8(sums, sums)))
        }
    }
    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    plain(block, byte)
}

#[cfg(any(test, not(any(target_arch = "x86_64", target_arch = "aarch64"))))]
fn plain(block: &[u8; BLOCK], byte: u8) -> u64 {
    let bits = block.iter().enumerate();
    bits.fold(0, |all, (i, &b)| all | u64::from(b == byte) << i)
}

/// How often `byte` is in `text`.
pub fn count(text: &[u8], byte: u8) -> usize {
    // A place of a vector counts up to 255 blocks before it is added to the sum.
    const MOST: usize = 255 * BLOCK;
    let (blocks, rest) = text.as_chunks::<BLOCK>();
    let part = |part: &[[u8; BLOCK]]| -> usize {
        #[cfg(target_arch = "x86_64")]
        {
            use std::arch::x86_64::*;
            // SAFETY: SSE2 is in every processor of this kind. Each load reads 16 of the 64 bytes
            // of a block, at any alignment.
            unsafe {
                let (wanted, zero) = (_mm_set1_epi8(byte as i8), _mm_setzero_si128());
                let mut sums = zero;
                for block in part {
                    let at = block.as_ptr().cast::<__m128i>();
                    let found = |i| _mm_cmpeq_epi8(_mm_loadu_si128(at.add(i)), wanted);
                    let mut here = zero;
                    // A place that is found is -1.
                    here = _mm_sub_epi8(here, _mm_add_epi8(found(0), found(1)));
                    here = _mm_sub_epi8(here, _mm_add_epi8(found(2), found(3)));
                    sums = _mm_add_epi64(sums, _mm_sad_epu8(here, zero));
                }
                (_mm_cvtsi128_si64(sums) + _mm_cvtsi128_si64(_mm_srli_si128::<8>(sums))) as usize
            }
        }
        #[cfg(target_arch = "aarch64")]
        {
            use std::arch::aarch64::*;
            // SAFETY: NEON is in every processor of this kind. Each load reads the 64 bytes of a
            // block, at any alignment.
            unsafe {
                let wanted = vdupq_n_u8(byte);
                let mut sums = [vdupq_n_u8(0); 4];
                for block in part {
                    let parts = vld1q_u8_x4(block.as_ptr());
                    // A place that is found is -1.
                    sums[0] = vsubq_u8(sums[0], vceqq_u8(parts.0, wanted));
                    sums[1] = vsubq_u8(sums[1], vceqq_u8(parts.1, wanted));
                    sums[2] = vsubq_u8(sums[2], vceqq_u8(parts.2, wanted));
                    sums[3] = vsubq_u8(sums[3], vceqq_u8(parts.3, wanted));
                }
                sums.iter().map(|&sum| usize::from(vaddlvq_u8(sum))).sum()
            }
        }
        #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
        part.iter()
            .map(|block| in_block(block, byte).count_ones() as usize)
            .sum()
    };
    let whole: usize = blocks.chunks(MOST / BLOCK).map(part).sum();
    whole + rest.iter().filter(|&&b| b == byte).count()
}

/// The places of `byte` in `text`, in order.
#[inline(always)]
pub fn each(text: &[u8], byte: u8, mut found: impl FnMut(usize)) {
    let mut all = |mut bits: u64, start: usize| {
        while bits != 0 {
            found(start + bits.trailing_zeros() as usize);
            bits &= bits - 1;
        }
    };
    let (blocks, rest) = text.as_chunks::<BLOCK>();
    for (i, block) in blocks.iter().enumerate() {
        all(in_block(block, byte), i * BLOCK);
    }
    if !rest.is_empty() {
        let mut last = [!byte; BLOCK];
        last[..rest.len()].copy_from_slice(rest);
        all(in_block(&last, byte), text.len() - rest.len());
    }
}

/// The number of places that `pair_in` looks at.
pub const PAIRS: usize = 16;

/// Where `one` is in a part of a text with `other` right behind it. The place of the lowest bit
/// that is set, divided by `PAIR_BITS`, is the first of them.
#[inline(always)]
pub fn pair_in(part: &[u8; PAIRS + 1], one: u8, other: u8) -> u64 {
    #[cfg(target_arch = "x86_64")]
    {
        use std::arch::x86_64::*;
        // SAFETY: SSE2 is in every processor of this kind. The loads read 16 of the 17 bytes, from
        // the first and from the second on, at any alignment.
        let mask = unsafe {
            let at = part.as_ptr();
            let first = _mm_cmpeq_epi8(_mm_loadu_si128(at.cast()), _mm_set1_epi8(one as i8));
            let next = _mm_loadu_si128(at.add(1).cast());
            let second = _mm_cmpeq_epi8(next, _mm_set1_epi8(other as i8));
            _mm_movemask_epi8(_mm_and_si128(first, second))
        };
        u64::from(mask as u16)
    }
    #[cfg(target_arch = "aarch64")]
    {
        use std::arch::aarch64::*;
        // SAFETY: NEON is in every processor of this kind. The loads read 16 of the 17 bytes, from
        // the first and from the second on, at any alignment.
        let mask = unsafe {
            let at = part.as_ptr();
            let first = vceqq_u8(vld1q_u8(at), vdupq_n_u8(one));
            let second = vceqq_u8(vld1q_u8(at.add(1)), vdupq_n_u8(other));
            // Half of each byte is left, so that all of them fit.
            let half = vshrn_n_u16::<4>(vreinterpretq_u16_u8(vandq_u8(first, second)));
            vget_lane_u64::<0>(vreinterpret_u64_u8(half))
        };
        mask & (u64::MAX / 15)
    }
    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    {
        let pairs = part.windows(2).enumerate();
        pairs.fold(0, |all, (i, w)| {
            all | u64::from(w == [one, other]) << i
        })
    }
}

/// How many bits of the answer of `pair_in` stand for a place.
pub const PAIR_BITS: u32 = if cfg!(target_arch = "aarch64") { 4 } else { 1 };

#[test]
fn pairs_are_found_where_both_bytes_are() {
    for one in 0..PAIRS {
        for two in 0..PAIRS {
            let mut part = [b'b'; PAIRS + 1];
            part[one] = b'a';
            part[two] = b'a';
            let mut bits = pair_in(&part, b'a', b'b');
            for i in (0..PAIRS).filter(|&i| part[i] == b'a' && part[i + 1] == b'b') {
                assert_eq!((bits.trailing_zeros() / PAIR_BITS) as usize, i);
                bits &= bits - 1;
            }
            assert_eq!(bits, 0);
        }
    }
}

#[test]
fn places_are_those_of_a_plain_search() {
    let mut state = 11u32;
    for len in [0, 1, 15, 63, 64, 65, 127, 128, 200, 1000] {
        let text: Vec<u8> = (0..len)
            .map(|_| {
                state = state.wrapping_mul(1_103_515_245).wrapping_add(12345);
                [b'\n', b'\n' | 0x80, 0, 255][(state >> 16) as usize % 4]
            })
            .collect();
        for byte in [b'\n', b'\n' | 0x80, 0, 255, 7] {
            let mut found = Vec::new();
            each(&text, byte, |at| found.push(at));
            let plain: Vec<_> = (0..len).filter(|&i| text[i] == byte).collect();
            assert_eq!(found, plain, "{byte} in {len}");
            assert_eq!(count(&text, byte), plain.len(), "{byte} in {len}");
        }
        for block in text.as_chunks::<BLOCK>().0 {
            assert_eq!(in_block(block, 0), self::plain(block, 0));
        }
    }
    let long = vec![7; 300 * BLOCK + 5];
    assert_eq!((count(&long, 7), count(&long, 8)), (long.len(), 0));
}
