//! Processor instructions selected at run time.
//!
//! `fold` is generic over the polynomial, so each caller compiles its own
//! copy at its own optimization level.

/// Intel SDM volume 2A, CPUID. The caller selects a supported leaf and subleaf.
#[cfg(target_arch = "x86_64")]
pub fn cpuid(leaf: u32, index: u32) -> std::arch::x86_64::CpuidResult {
    // SAFETY: CPUID is available at user privilege on Breenix x86-64.
    unsafe { std::arch::x86_64::__cpuid_count(leaf, index) }
}

/// The lines of the first caches, for instructions and for data, in bytes: CTR_EL0 of the
/// Arm Architecture Reference Manual, which has the smallest line of each kind as a
/// logarithm of 4-byte words. Linux lets every process read it.
#[cfg(all(target_os = "linux", target_arch = "aarch64"))]
pub fn cache_lines() -> [u64; 2] {
    let types: u64;
    // SAFETY: the instruction reads one register, which Linux emulates where the processor
    // would trap, and touches neither memory nor flags.
    unsafe {
        std::arch::asm!("mrs {}, ctr_el0", out(reg) types, options(nomem, nostack, preserves_flags));
    }
    [types & 15, types >> 16 & 15].map(|words| 4 << words)
}

/// The words that are folded side by side. A product takes several cycles, and a processor can
/// start one or more in each.
const LANES: usize = 8;
const STRIDE: usize = 16 * LANES;
/// Shorter inputs go to the caller's tables.
const LEAST: usize = 64;

// x^n modulo the polynomial, bit-reflected. The product of two reflected
// words is one place short of 128 bits, so folding a 16-byte word over d
// bits takes x^(d + 63) for its first half and x^(d - 1) for its second.
// For CRC-32 the reflected polynomial occupies the low 32 bits. The
// first 32 shifts move the seed to bit 31, giving the corresponding
// powers x^(d + 31) and x^(d - 33) for the narrower remainder.
const fn power(poly: u64, n: usize) -> u64 {
    let mut r = 1 << 63;
    let mut i = 0;
    while i < n {
        r = (r >> 1) ^ if r & 1 != 0 { poly } else { 0 };
        i += 1;
    }
    r
}
// The power for the first half is the lower one of the pair.
const fn keys(poly: u64, bytes: usize) -> u128 {
    power(poly, 8 * bytes + 63) as u128 | (power(poly, 8 * bytes - 1) as u128) << 64
}

// The same for a word whose top bit is its first. No place gets lost, and the first half is the
// high one, so the powers are x^d and x^(d + 64). Only for CRC-32.
#[cfg(target_arch = "x86_64")]
const fn high_keys(poly: u64, bytes: usize) -> u128 {
    let poly = (poly as u32).reverse_bits();
    let mut r = 1u32;
    let mut far = 0;
    let mut i = 0;
    while i < 8 * bytes + 64 {
        if i == 8 * bytes {
            far = r;
        }
        r = (r << 1) ^ if r >> 31 != 0 { poly } else { 0 };
        i += 1;
    }
    far as u128 | (r as u128) << 64
}

// Written out for each lane, so that all of them stay in registers.
macro_rules! lanes {
    ($x:ident, $first:ident, $group:ident, $groups:ident, $part:ident, $step:ident, $far:ident,
     $near:ident; $($lane:literal)*) => {
        let mut lanes = [$first $(, $part($group, $lane))*];
        for group in $groups {
            lanes[0] = $step(lanes[0], $far, $part(group, 0));
            $(lanes[$lane] = $step(lanes[$lane], $far, $part(group, $lane));)*
        }
        $x = lanes[0];
        $($x = $step($x, $near, lanes[$lane]);)*
    };
}

// One body for both instruction sets and both orders of the bits. Each
// supplies the powers, the conversions, turn(x), which puts the bits of a word
// from memory in their places and back, and step(x, keys, y), which folds x
// forward and adds y.
macro_rules! folded {
    ($seed:ident, $bytes:ident, $far:ident, $near:ident, $load:expr, $store:expr, $turn:expr, $step:expr) => {{
        let (load, store, turn, step) = ($load, $store, $turn, $step);
        let (far, near) = (load($far), load($near));
        let (groups, _) = $bytes.as_chunks::<STRIDE>();
        let first = u128::from_le_bytes(*$bytes.first_chunk().unwrap());
        let first = turn(load(first ^ u128::from($seed)));
        let (mut x, mut done) = (first, 16);
        if let Some((group, groups)) = groups.split_first() {
            let part = |group: &[u8; STRIDE], lane: usize| {
                turn(load(u128::from_le_bytes(group.as_chunks().0[lane])))
            };
            lanes!(x, first, group, groups, part, step, far, near; 1 2 3 4 5 6 7);
            done = STRIDE * (1 + groups.len());
        }
        let (words, rest) = $bytes[done..].as_chunks();
        for bytes in words {
            x = step(x, near, turn(load(u128::from_le_bytes(*bytes))));
        }
        (store(turn(x)).to_le_bytes(), rest)
    }};
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "pclmulqdq,ssse3")]
fn multiply<const POLY: u64, const HIGH: bool>(seed: u64, bytes: &[u8]) -> ([u8; 16], &[u8]) {
    use core::arch::x86_64::*;
    let (far, near) = const {
        if HIGH {
            (high_keys(POLY, STRIDE), high_keys(POLY, 16))
        } else {
            (keys(POLY, STRIDE), keys(POLY, 16))
        }
    };
    let back = _mm_setr_epi8(15, 14, 13, 12, 11, 10, 9, 8, 7, 6, 5, 4, 3, 2, 1, 0);
    folded!(
        seed,
        bytes,
        far,
        near,
        |w: u128| _mm_set_epi64x((w >> 64) as i64, w as i64),
        |x: __m128i| {
            let half = |x| u128::from(_mm_cvtsi128_si64(x) as u64);
            half(x) | half(_mm_unpackhi_epi64(x, x)) << 64
        },
        |x: __m128i| if HIGH { _mm_shuffle_epi8(x, back) } else { x },
        |x: __m128i, k: __m128i, y: __m128i| _mm_xor_si128(
            _mm_xor_si128(
                _mm_clmulepi64_si128::<0x00>(x, k),
                _mm_clmulepi64_si128::<0x11>(x, k)
            ),
            y
        )
    )
}

// These processors turn the bits of each byte in one instruction, and what
// comes out is a word of the reflected kind.
#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon,aes")]
fn multiply<const POLY: u64, const HIGH: bool>(seed: u64, bytes: &[u8]) -> ([u8; 16], &[u8]) {
    use core::arch::aarch64::*;
    let (far, near) = const { (keys(POLY, STRIDE), keys(POLY, 16)) };
    folded!(
        seed,
        bytes,
        far,
        near,
        |w: u128| vreinterpretq_u64_p128(w),
        |x: uint64x2_t| vreinterpretq_p128_u64(x),
        |x: uint64x2_t| if HIGH {
            vreinterpretq_u64_u8(vrbitq_u8(vreinterpretq_u8_u64(x)))
        } else {
            x
        },
        |x: uint64x2_t, k: uint64x2_t, y: uint64x2_t| {
            let (x, k) = (vreinterpretq_p64_u64(x), vreinterpretq_p64_u64(k));
            let low = vmull_p64(vgetq_lane_p64::<0>(x), vgetq_lane_p64::<0>(k));
            let high = vmull_high_p64(x, k);
            veorq_u64(
                veorq_u64(vreinterpretq_u64_p128(low), vreinterpretq_u64_p128(high)),
                y,
            )
        }
    )
}

/// Fold the complete 16-byte words of `bytes` into one by carry-less
/// multiplication. `POLY` is the bit-reflected polynomial and `state` is XORed
/// into the first eight bytes. The result has the same remainder as the folded
/// input. Return it with the unread suffix. A short input or a processor
/// without the instruction gives no result.
pub fn fold<const POLY: u64>(state: u64, bytes: &[u8]) -> Option<([u8; 16], &[u8])> {
    run::<POLY, false>(state, bytes)
}

/// The same for a CRC-32 that takes the highest bit of each byte first. `POLY` is bit-reflected
/// all the same, and `state` is as such a CRC keeps it.
pub fn fold_high<const POLY: u64>(state: u32, bytes: &[u8]) -> Option<([u8; 16], &[u8])> {
    run::<POLY, true>(state.swap_bytes().into(), bytes)
}

fn run<const POLY: u64, const HIGH: bool>(seed: u64, bytes: &[u8]) -> Option<([u8; 16], &[u8])> {
    if bytes.len() < LEAST || folds_with().is_none() {
        return None;
    }
    // SAFETY: multiply is safe code whose one requirement is the features that
    // folds_with found. Core has no safe carry-less multiply, and the tables
    // are several times slower.
    #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
    return Some(unsafe { multiply::<POLY, HIGH>(seed, bytes) });
    #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
    None
}

/// The usual name of the instruction that [`fold`] and [`fold_high`] use, if this processor has it.
#[inline]
pub fn folds_with() -> Option<&'static str> {
    #[cfg(target_arch = "x86_64")]
    if std::arch::is_x86_feature_detected!("pclmulqdq")
        && std::arch::is_x86_feature_detected!("ssse3")
    {
        return Some("pclmul");
    }
    #[cfg(target_arch = "aarch64")]
    if std::arch::is_aarch64_feature_detected!("neon")
        && std::arch::is_aarch64_feature_detected!("aes")
    {
        return Some("vmull");
    }
    None
}
