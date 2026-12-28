//! Loops compiled twice: once for every x86-64 processor, and once for those since 2013 (Intel's
//! Haswell, AMD's Zen), which have shifts by any register and three operands in most
//! instructions. Which one runs is decided when the program does. The Rust code is the same.

/// Whether this processor has everything that [`newer`] is compiled for.
#[cfg(target_arch = "x86_64")]
#[inline]
pub(crate) fn is_newer() -> bool {
    use std::arch::is_x86_feature_detected as has;
    has!("avx2") && has!("bmi1") && has!("bmi2") && has!("lzcnt") && has!("popcnt")
}

/// Run `work` in its version for this processor. Only what is inline in `work` has two versions.
#[inline]
pub fn newer<R>(work: impl FnOnce() -> R) -> R {
    newer_of((), |()| work())
}

/// The same for a long function. The compiler keeps a single version of a long closure, but not of
/// a function that says `#[inline(always)]`.
#[inline]
pub fn newer_of<A, R>(args: A, work: impl FnOnce(A) -> R) -> R {
    #[cfg(target_arch = "x86_64")]
    {
        #[target_feature(enable = "avx2,bmi1,bmi2,lzcnt,popcnt")]
        fn compiled<A, R>(args: A, work: impl FnOnce(A) -> R) -> R {
            work(args)
        }
        if is_newer() {
            // SAFETY: the processor has all features that `compiled` asks for, by the test above.
            // Beyond that, it is an ordinary safe function.
            return unsafe { compiled(args, work) };
        }
    }
    work(args)
}

/// One bit for each of 16, 32, 48, or 64 bytes, which is set where the byte has the same `bits` as
/// `byte`.
#[inline(always)]
pub fn alike<const N: usize>(bytes: &[u8; N], byte: u8, bits: u8) -> u64 {
    const { assert!(N <= 64 && N.is_multiple_of(16)) }
    #[cfg(target_arch = "x86_64")]
    {
        use std::arch::x86_64::{
            _mm_and_si128, _mm_cmpeq_epi8, _mm_loadu_si128, _mm_movemask_epi8, _mm_set1_epi8,
        };
        let mut mask = 0;
        for (i, some) in bytes.as_chunks::<16>().0.iter().enumerate() {
            // SAFETY: `some` is 16 bytes, all of which the load reads, at any address. Every
            // x86-64 processor has these instructions.
            let same = unsafe {
                let some = _mm_loadu_si128(some.as_ptr().cast());
                let some = _mm_and_si128(some, _mm_set1_epi8(bits as i8));
                _mm_movemask_epi8(_mm_cmpeq_epi8(some, _mm_set1_epi8((byte & bits) as i8)))
            };
            mask |= u64::from(same as u16) << (16 * i);
        }
        mask
    }
    #[cfg(not(target_arch = "x86_64"))]
    alike_plain(bytes, byte, bits)
}

#[cfg(any(test, not(target_arch = "x86_64")))]
#[inline(always)]
fn alike_plain<const N: usize>(bytes: &[u8; N], byte: u8, bits: u8) -> u64 {
    const LOW: u64 = 0x0101_0101_0101_0101;
    let some = LOW * u64::from(bits);
    let mut mask = 0;
    for (i, eight) in bytes.as_chunks::<8>().0.iter().enumerate() {
        let x = (u64::from_le_bytes(*eight) ^ (LOW * u64::from(byte))) & some;
        // The top bit of each byte is clear only if the byte is zero.
        let y = (x & (0x7f * LOW)).wrapping_add(0x7f * LOW) | x | (0x7f * LOW);
        let bits = (!y >> 7).wrapping_mul(0x0102_0408_1020_4080) >> 56;
        mask |= bits << (8 * i);
    }
    mask
}

/// Bring the item at `at` into the cache, if there is one, while the program goes on.
#[inline(always)]
pub fn fetch<T>(items: &[T], at: usize) {
    let place = items.as_ptr().wrapping_add(at);
    // SAFETY: the instruction is a hint. It gives the program nothing that it read, and never
    // faults, whatever the address is. `wrapping_add` made that address without a claim that it
    // is inside of `items`. Every processor of the kind has the instruction.
    #[cfg(target_arch = "x86_64")]
    unsafe {
        use std::arch::x86_64::{_mm_prefetch, _MM_HINT_T0};
        _mm_prefetch::<_MM_HINT_T0>(place.cast())
    }
    // SAFETY: as above.
    #[cfg(target_arch = "aarch64")]
    unsafe {
        std::arch::asm!("prfm pldl1keep, [{}]", in(reg) place, options(nostack, preserves_flags))
    }
    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    let _ = place;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alike_bytes_are_found_as_by_the_plain_version() {
        let mut random = 1u64;
        for bits in [0, 1, 0x3f, 0x7f, 0x80, 0xff] {
            for _ in 0..500 {
                let bytes: [u8; 64] = std::array::from_fn(|_| {
                    random = random.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(11);
                    // Few values, so that many are alike, and the highest bit among them.
                    ((random >> 60) as u8 * 17) ^ ((random >> 58) as u8 & 0x40)
                });
                let byte = bytes[0];
                let one = bytes.iter().enumerate();
                let one = one
                    .map(|(i, b)| u64::from((b ^ byte) & bits == 0) << i)
                    .sum();
                assert_eq!(alike(&bytes, byte, bits), one);
                assert_eq!(alike_plain(&bytes, byte, bits), one);
                let half: &[u8; 16] = bytes.first_chunk().unwrap();
                assert_eq!(alike(half, byte, bits), one & 0xffff);
            }
        }
    }

    /// Shifts by any number, places of bits, and sums, which have other instructions there.
    #[inline(always)]
    fn work(words: &[u64]) -> (u64, u32) {
        words
            .iter()
            .fold((words.len() as u64, 0), |(sum, places), &word| {
                let n = (sum % 64) as u32;
                let low = word & !u64::MAX.wrapping_shl(n);
                let places =
                    places + word.leading_zeros() + low.trailing_zeros() + word.count_ones();
                (sum.rotate_left(n) ^ low.wrapping_shr(n / 2), places)
            })
    }

    #[test]
    fn both_versions_give_the_same() {
        let mut seed = 1u64;
        let words: Vec<_> = std::iter::repeat_with(|| {
            seed = seed.wrapping_mul(0x5851_f42d_4c95_7f2d).wrapping_add(1);
            // Zero, all ones, and everything between.
            [seed, 0, u64::MAX, seed >> (seed % 64)][seed as usize >> 7 & 3]
        })
        .take(1000)
        .collect();
        for from in 0..100 {
            for words in [&words[from..], &words[..from], &words[from..2 * from]] {
                assert_eq!(newer(|| work(words)), work(words));
            }
        }
    }

    #[test]
    fn anything_can_be_fetched() {
        let items = [1u32, 2, 3];
        for at in [0, 2, 3, 1 << 20, usize::MAX / 4, usize::MAX] {
            fetch(&items, at);
            fetch::<u32>(&[], at);
            fetch(&[(); 3], at);
        }
        assert_eq!(items, [1, 2, 3]);
    }
}
