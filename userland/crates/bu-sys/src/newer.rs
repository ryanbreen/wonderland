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
    #[cfg(target_arch = "x86_64")]
    {
        #[target_feature(enable = "avx2,bmi1,bmi2,lzcnt,popcnt")]
        fn compiled<R>(work: impl FnOnce() -> R) -> R {
            work()
        }
        if is_newer() {
            // SAFETY: the processor has all features that `compiled` asks for, by the test above.
            // Beyond that, it is an ordinary safe function.
            return unsafe { compiled(work) };
        }
    }
    work()
}

/// Bring the item at `at` into the cache, if there is one, while the program goes on.
#[cfg(target_arch = "x86_64")]
#[inline(always)]
pub fn fetch<T>(items: &[T], at: usize) {
    use std::arch::x86_64::{_mm_prefetch, _MM_HINT_T0};
    // SAFETY: the instruction is a hint. It gives the program nothing that it read, and never
    // faults, whatever the address is. `wrapping_add` makes that address without a claim that it
    // is inside of `items`. Every x86-64 processor has the instruction.
    unsafe { _mm_prefetch::<_MM_HINT_T0>(items.as_ptr().wrapping_add(at).cast()) }
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[cfg(target_arch = "x86_64")]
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
