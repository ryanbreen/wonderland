//! Sums of Poly1305 (RFC 8439 section 2.5) with AVX2: four of them side by side, each over every
//! fourth block.
//!
//! A sum goes to the next of its blocks with a product by the fourth power of r. At the end each
//! one takes the power that its last block is away from the end, and they come together. A number
//! is in five parts of 26 bits, so that the products of two parts leave room to add them up.

/// The first four powers of r, in the order of `fours`: for each part, those of the powers 4, 2,
/// 3, and 1.
pub type Powers = [[u64; 4]; 5];

/// Whether `add` is there.
#[inline(always)]
pub fn is_wide() -> bool {
    #[cfg(target_arch = "x86_64")]
    return crate::newer::is_newer();
    #[cfg(not(target_arch = "x86_64"))]
    false
}

/// The parts of a number of three words, of which the last is below 8.
#[inline]
fn parts([low, high, top]: [u64; 3]) -> [u64; 5] {
    const PART: u64 = (1 << 26) - 1;
    [
        low & PART,
        low >> 26 & PART,
        (low >> 52 | high << 12) & PART,
        high >> 14 & PART,
        high >> 40 | top << 24,
    ]
}

/// The powers 1, 2, 3, and 4 of r, as numbers of three words.
pub fn powers([one, two, three, four]: [[u64; 3]; 4]) -> Powers {
    let all = [four, two, three, one].map(parts);
    std::array::from_fn(|part| std::array::from_fn(|lane| all[lane][part]))
}

/// Add whole blocks, four at a time, to the sum `h`. Call it only where `is_wide` says so.
pub fn add(h: &mut [u64; 3], powers: &Powers, blocks: &[[[u8; 16]; 4]]) {
    assert!(is_wide());
    #[cfg(target_arch = "x86_64")]
    if let Some((first, others)) = blocks.split_first() {
        // SAFETY: fours is safe code whose one requirement is AVX2, which is_newer found.
        *h = unsafe { wide::fours(*h, powers, first, others) };
    }
    #[cfg(not(target_arch = "x86_64"))]
    let _ = (h, powers, blocks, parts([0; 3]));
}

#[cfg(target_arch = "x86_64")]
mod wide {
    use super::{parts, Powers};
    use core::arch::x86_64::*;

    type V = __m256i;

    #[inline]
    #[target_feature(enable = "avx2")]
    fn vector(words: [u64; 4]) -> V {
        let [a, b, c, d] = words.map(|word| word as i64);
        _mm256_setr_epi64x(a, b, c, d)
    }

    /// The parts of four blocks, in the order 0, 2, 1, and 3, with the bit above each.
    #[inline]
    #[target_feature(enable = "avx2")]
    fn read(blocks: &[[u8; 16]; 4]) -> [V; 5] {
        let bytes = blocks.as_flattened();
        // SAFETY: there are 64 bytes, and the address may be any.
        let (near, far) = unsafe {
            (
                _mm256_loadu_si256(bytes.as_ptr().cast()),
                _mm256_loadu_si256(bytes[32..].as_ptr().cast()),
            )
        };
        let (low, high) = (
            _mm256_unpacklo_epi64(near, far),
            _mm256_unpackhi_epi64(near, far),
        );
        let part = _mm256_set1_epi64x((1 << 26) - 1);
        let middle = _mm256_or_si256(_mm256_srli_epi64::<52>(low), _mm256_slli_epi64::<12>(high));
        [
            _mm256_and_si256(low, part),
            _mm256_and_si256(_mm256_srli_epi64::<26>(low), part),
            _mm256_and_si256(middle, part),
            _mm256_and_si256(_mm256_srli_epi64::<14>(high), part),
            _mm256_or_si256(_mm256_srli_epi64::<40>(high), _mm256_set1_epi64x(1 << 24)),
        ]
    }

    /// The five parts of a factor, and then five times the upper four of them.
    #[inline]
    #[target_feature(enable = "avx2")]
    fn factor(r: [V; 5]) -> [V; 9] {
        let five = |x| _mm256_add_epi64(x, _mm256_slli_epi64::<2>(x));
        let [a, b, c, d, e] = r;
        [a, b, c, d, e, five(b), five(c), five(d), five(e)]
    }

    /// The products of the lower halves of each 64 bits, with the vector of `r` at this place. The
    /// compiler has an intrinsic for it, but takes three products where it does not know that the
    /// upper halves of `x` are zero.
    #[inline]
    #[target_feature(enable = "avx2")]
    fn times<const AT: usize>(x: V, r: &[V; 9]) -> V {
        const { assert!(AT < 9) }
        let out: V;
        // SAFETY: the instruction is one of AVX2, which the function requires, and reads one of the
        // nine vectors.
        unsafe {
            core::arch::asm!(
                "vpmuludq {out}, {x}, [{r} + 32 * {at}]",
                out = lateout(ymm_reg) out,
                x = in(ymm_reg) x,
                r = in(reg) r,
                at = const AT,
                options(pure, readonly, nostack, preserves_flags)
            );
        }
        out
    }

    /// The products of all parts, and what is at 2^130 or above five times at the bottom.
    #[inline]
    #[target_feature(enable = "avx2")]
    fn product([a, b, c, d, e]: [V; 5], r: &[V; 9]) -> [V; 5] {
        let add = |a, b| _mm256_add_epi64(a, b);
        let sum = |a, b, c, d, e| add(add(add(a, b), add(c, d)), e);
        [
            sum(
                times::<0>(a, r),
                times::<8>(b, r),
                times::<7>(c, r),
                times::<6>(d, r),
                times::<5>(e, r),
            ),
            sum(
                times::<1>(a, r),
                times::<0>(b, r),
                times::<8>(c, r),
                times::<7>(d, r),
                times::<6>(e, r),
            ),
            sum(
                times::<2>(a, r),
                times::<1>(b, r),
                times::<0>(c, r),
                times::<8>(d, r),
                times::<7>(e, r),
            ),
            sum(
                times::<3>(a, r),
                times::<2>(b, r),
                times::<1>(c, r),
                times::<0>(d, r),
                times::<8>(e, r),
            ),
            sum(
                times::<4>(a, r),
                times::<3>(b, r),
                times::<2>(c, r),
                times::<1>(d, r),
                times::<0>(e, r),
            ),
        ]
    }

    /// Parts of little more than 26 bits again.
    #[inline]
    #[target_feature(enable = "avx2")]
    fn carried([mut a, mut b, mut c, mut d, mut e]: [V; 5]) -> [V; 5] {
        let part = _mm256_set1_epi64x((1 << 26) - 1);
        let over = |x| _mm256_srli_epi64::<26>(x);
        let own = |x| _mm256_and_si256(x, part);
        let add = |a, b| _mm256_add_epi64(a, b);
        // Two carries go along, from the first part and from the fourth one.
        (b, a) = (add(b, over(a)), own(a));
        (e, d) = (add(e, over(d)), own(d));
        (c, b) = (add(c, over(b)), own(b));
        let top = over(e);
        (a, e) = (add(a, add(top, _mm256_slli_epi64::<2>(top))), own(e));
        (d, c) = (add(d, over(c)), own(c));
        (b, a) = (add(b, over(a)), own(a));
        (e, d) = (add(e, over(d)), own(d));
        [a, b, c, d, e]
    }

    #[target_feature(enable = "avx2")]
    pub fn fours(
        h: [u64; 3],
        powers: &Powers,
        first: &[[u8; 16]; 4],
        others: &[[[u8; 16]; 4]],
    ) -> [u64; 3] {
        let add = |a, b| _mm256_add_epi64(a, b);
        // No map: it stands outside of this function, and so calls the vectors.
        let [a, b, c, d, e] = powers;
        let last = [vector(*a), vector(*b), vector(*c), vector(*d), vector(*e)];
        let same = |x: V| _mm256_broadcastq_epi64(_mm256_castsi256_si128(x));
        let fourth = [
            same(last[0]),
            same(last[1]),
            same(last[2]),
            same(last[3]),
            same(last[4]),
        ];
        let (fourth, last) = (factor(fourth), factor(last));
        let mut sum = read(first);
        for (own, part) in sum.iter_mut().zip(parts(h)) {
            *own = add(*own, vector([part, 0, 0, 0]));
        }
        for four in others {
            let next = read(four);
            let [a, b, c, d, e] = carried(product(sum, &fourth));
            sum = [
                add(a, next[0]),
                add(b, next[1]),
                add(c, next[2]),
                add(d, next[3]),
                add(e, next[4]),
            ];
        }
        let [mut a, mut b, mut c, mut d, mut e] = {
            let [a, b, c, d, e] = product(sum, &last);
            let total = |x: V| {
                let two =
                    _mm_add_epi64(_mm256_castsi256_si128(x), _mm256_extracti128_si256::<1>(x));
                _mm_cvtsi128_si64(_mm_add_epi64(two, _mm_unpackhi_epi64(two, two))) as u64
            };
            [total(a), total(b), total(c), total(d), total(e)]
        };
        // The sums are below 2^62, and a carry is below 2^36.
        const PART: u64 = (1 << 26) - 1;
        b = b.wrapping_add(a >> 26);
        c = c.wrapping_add(b >> 26);
        d = d.wrapping_add(c >> 26);
        e = e.wrapping_add(d >> 26);
        a = (a & PART).wrapping_add((e >> 26).wrapping_mul(5));
        b = (b & PART).wrapping_add(a >> 26);
        let low = u128::from(a & PART)
            .wrapping_add(u128::from(b) << 26)
            .wrapping_add(u128::from(c & PART) << 52)
            .wrapping_add(u128::from(d & PART) << 78);
        let (low, over) = low.overflowing_add(u128::from(e & PART) << 104);
        [
            low as u64,
            (low >> 64) as u64,
            ((e & PART) >> 24).wrapping_add(over.into()),
        ]
    }
}
