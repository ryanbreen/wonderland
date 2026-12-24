//! SHA-1 and SHA-2 compression (FIPS 180-4) with the ARMv8 instructions.
//!
//! Each function runs the whole blocks of `blocks` and says whether it did.
//! Without the instructions it changes nothing, and the caller's own code
//! does the work. The caller passes its round constants.
//!
//! Each is inline, so the caller compiles it at its own optimization level.

/// Section 6.1.2, with K of section 4.2.1.
#[inline]
pub fn sha1(state: &mut [u32; 5], k: &[u32; 4], blocks: &[u8]) -> bool {
    #[cfg(target_arch = "aarch64")]
    if std::arch::is_aarch64_feature_detected!("sha2") {
        // SAFETY: arm::sha1 is safe code whose one requirement is the
        // feature detected above, which covers SHA-1 too. Core has no safe
        // way to reach these instructions.
        unsafe { arm::sha1(state, k, blocks) };
        return true;
    }
    let _ = (state, k, blocks);
    false
}

/// Section 6.2.2, with K of section 4.2.2.
#[inline]
pub fn sha256(state: &mut [u32; 8], k: &[u32; 64], blocks: &[u8]) -> bool {
    #[cfg(target_arch = "aarch64")]
    if std::arch::is_aarch64_feature_detected!("sha2") {
        // SAFETY: as in sha1.
        unsafe { arm::sha256(state, k, blocks) };
        return true;
    }
    let _ = (state, k, blocks);
    false
}

/// Section 6.4.2, with K of section 4.2.3.
#[inline]
pub fn sha512(state: &mut [u64; 8], k: &[u64; 80], blocks: &[u8]) -> bool {
    #[cfg(target_arch = "aarch64")]
    if std::arch::is_aarch64_feature_detected!("sha3") {
        // SAFETY: arm::sha512 is safe code whose one requirement is the
        // feature detected above. Rust's name for it covers SHA-512 too.
        unsafe { arm::sha512(state, k, blocks) };
        return true;
    }
    let _ = (state, k, blocks);
    false
}

#[cfg(target_arch = "aarch64")]
mod arm {
    use core::arch::aarch64::*;

    #[inline]
    #[target_feature(enable = "neon")]
    fn four([a, b, c, d]: [u32; 4]) -> uint32x4_t {
        let pair = |x: u32, y: u32| vcreate_u32(u64::from(x) | u64::from(y) << 32);
        vcombine_u32(pair(a, b), pair(c, d))
    }

    #[inline]
    #[target_feature(enable = "neon")]
    fn words(x: uint32x4_t) -> [u32; 4] {
        [
            vgetq_lane_u32::<0>(x),
            vgetq_lane_u32::<1>(x),
            vgetq_lane_u32::<2>(x),
            vgetq_lane_u32::<3>(x),
        ]
    }

    #[inline]
    #[target_feature(enable = "neon")]
    fn two(a: u64, b: u64) -> uint64x2_t {
        vcombine_u64(vcreate_u64(a), vcreate_u64(b))
    }

    /// Sixteen bytes of a block, as they are in memory.
    #[inline]
    #[target_feature(enable = "neon")]
    fn load(block: &[u8], part: usize) -> uint8x16_t {
        let half = |at: usize| vcreate_u8(u64::from_le_bytes(block[at..][..8].try_into().unwrap()));
        vcombine_u8(half(16 * part), half(16 * part + 8))
    }

    #[inline]
    #[target_feature(enable = "neon")]
    fn load32(block: &[u8], part: usize) -> uint32x4_t {
        vreinterpretq_u32_u8(vrev32q_u8(load(block, part)))
    }

    #[inline]
    #[target_feature(enable = "neon")]
    fn load64(block: &[u8], part: usize) -> uint64x2_t {
        vreinterpretq_u64_u8(vrev64q_u8(load(block, part)))
    }

    #[inline]
    #[target_feature(enable = "neon,sha2")]
    pub(super) fn sha1(state: &mut [u32; 5], k: &[u32; 4], blocks: &[u8]) {
        let mut abcd = four(*state.first_chunk().unwrap());
        let mut e = state[4];
        for block in blocks.chunks_exact(64) {
            let (first, last) = (abcd, e);
            let mut w = [
                load32(block, 0),
                load32(block, 1),
                load32(block, 2),
                load32(block, 3),
            ];
            macro_rules! rounds {
                ($step:ident, $k:expr) => {
                    let k = vdupq_n_u32($k);
                    for _ in 0..5 {
                        let next = vsha1h_u32(vgetq_lane_u32::<0>(abcd));
                        abcd = $step(abcd, e, vaddq_u32(w[0], k));
                        e = next;
                        let new = vsha1su1q_u32(vsha1su0q_u32(w[0], w[1], w[2]), w[3]);
                        w = [w[1], w[2], w[3], new];
                    }
                };
            }
            rounds!(vsha1cq_u32, k[0]);
            rounds!(vsha1pq_u32, k[1]);
            rounds!(vsha1mq_u32, k[2]);
            rounds!(vsha1pq_u32, k[3]);
            abcd = vaddq_u32(abcd, first);
            e = e.wrapping_add(last);
        }
        state[..4].copy_from_slice(&words(abcd));
        state[4] = e;
    }

    #[inline]
    #[target_feature(enable = "neon,sha2")]
    pub(super) fn sha256(state: &mut [u32; 8], k: &[u32; 64], blocks: &[u8]) {
        let mut abcd = four(*state.first_chunk().unwrap());
        let mut efgh = four(*state.last_chunk().unwrap());
        for block in blocks.chunks_exact(64) {
            let first = (abcd, efgh);
            let mut w = [
                load32(block, 0),
                load32(block, 1),
                load32(block, 2),
                load32(block, 3),
            ];
            for k in k.chunks_exact(4) {
                let sum = vaddq_u32(w[0], four(*k.first_chunk().unwrap()));
                let next = vsha256hq_u32(abcd, efgh, sum);
                efgh = vsha256h2q_u32(efgh, abcd, sum);
                abcd = next;
                let new = vsha256su1q_u32(vsha256su0q_u32(w[0], w[1]), w[2], w[3]);
                w = [w[1], w[2], w[3], new];
            }
            abcd = vaddq_u32(abcd, first.0);
            efgh = vaddq_u32(efgh, first.1);
        }
        state[..4].copy_from_slice(&words(abcd));
        state[4..].copy_from_slice(&words(efgh));
    }

    #[inline]
    #[target_feature(enable = "neon,sha3")]
    pub(super) fn sha512(state: &mut [u64; 8], k: &[u64; 80], blocks: &[u8]) {
        let [a, b, c, d, e, f, g, h] = *state;
        let mut s = [two(a, b), two(c, d), two(e, f), two(g, h)];
        for block in blocks.chunks_exact(128) {
            let first = s;
            let mut w = [
                load64(block, 0),
                load64(block, 1),
                load64(block, 2),
                load64(block, 3),
                load64(block, 4),
                load64(block, 5),
                load64(block, 6),
                load64(block, 7),
            ];
            for k in k.chunks_exact(2) {
                let [ab, cd, ef, gh] = s;
                let sum = vaddq_u64(w[0], two(k[0], k[1]));
                let sum = vaddq_u64(vextq_u64::<1>(sum, sum), gh);
                let one = vsha512hq_u64(sum, vextq_u64::<1>(ef, gh), vextq_u64::<1>(cd, ef));
                s = [vsha512h2q_u64(one, cd, ab), ab, vaddq_u64(cd, one), ef];
                let new = vsha512su1q_u64(
                    vsha512su0q_u64(w[0], w[1]),
                    w[7],
                    vextq_u64::<1>(w[4], w[5]),
                );
                w = [w[1], w[2], w[3], w[4], w[5], w[6], w[7], new];
            }
            for (now, then) in s.iter_mut().zip(first) {
                *now = vaddq_u64(*now, then);
            }
        }
        for (pair, x) in state.chunks_exact_mut(2).zip(s) {
            pair[0] = vgetq_lane_u64::<0>(x);
            pair[1] = vgetq_lane_u64::<1>(x);
        }
    }
}
