//! SHA-1 and SHA-2 compression (FIPS 180-4) with the instructions that processors have for them.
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
        // SAFETY: [A47] arm::sha1 is safe code whose one requirement is the feature detected above,
        // which covers SHA-1 too.
        unsafe { arm::sha1(state, k, blocks) };
        return true;
    }
    #[cfg(target_arch = "x86_64")]
    if is_x86_feature_detected!("sha") && is_x86_feature_detected!("sse4.1") {
        // SAFETY: [A47] x86::sha1 is safe code whose one requirement is the features detected
        // above.
        unsafe { x86::sha1(state, blocks) };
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
        // SAFETY: [A47] as in sha1.
        unsafe { arm::sha256(state, k, blocks) };
        return true;
    }
    #[cfg(target_arch = "x86_64")]
    if is_x86_feature_detected!("sha") && is_x86_feature_detected!("sse4.1") {
        // SAFETY: [A47] x86::sha256 is safe code whose one requirement is the features detected
        // above.
        unsafe { x86::sha256(state, k, blocks) };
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
        // SAFETY: [A47] arm::sha512 is safe code whose one requirement is the feature detected
        // above. Rust's name for it covers SHA-512 too.
        unsafe { arm::sha512(state, k, blocks) };
        return true;
    }
    let _ = (state, k, blocks);
    false
}

/// For x86-64 processors with AVX2 and BMI2. The schedule of a block (section 6.1.2, step 1, and
/// its like) does not depend on the blocks before it, so a group of blocks has theirs made side by
/// side, one word of each block in a vector. `rounds` is the caller's own code. It runs the rounds
/// of one block on the state: it gets a few words of the schedules, with the constants added, of
/// which the first in each row is this block's, and which part of the schedule they are. The
/// schedules of the next group are made between its calls, so that the processor does both at once.
///
/// The functions run all of `groups` and say so, or change nothing and give false.
macro_rules! together {
    ($name:ident, $word:ty, $state:literal, $blocks:literal, $width:literal, $rounds:literal, $constants:literal, $part:literal) => {
        #[inline(always)]
        pub fn $name(
            state: &mut [$word; $state],
            k: &[$word; $constants],
            groups: &[[[u8; $width]; $blocks]],
            rounds: impl Fn(&mut [$word; $state], &[[$word; $blocks]; $part], usize),
        ) -> bool {
            #[cfg(target_arch = "x86_64")]
            if crate::newer::is_newer() {
                // SAFETY: [A47] the function is safe code whose one requirement is the features
                // detected above.
                unsafe { x86::$name(state, k, groups, rounds) };
                return true;
            }
            let _ = (state, k, groups, rounds);
            false
        }
    };
}
together!(sha1_together, u32, 5, 8, 64, 80, 4, 5);
together!(sha256_together, u32, 8, 8, 64, 64, 64, 8);
together!(sha512_together, u64, 8, 4, 128, 80, 80, 8);

#[cfg(target_arch = "x86_64")]
mod x86 {
    use crate::Settled;
    use core::arch::x86_64::*;

    trait Words {
        fn load(&self) -> __m256i;
        fn store(&mut self, v: __m256i);
    }
    macro_rules! words {
        ($($array:ty)*) => {$(
            impl Words for $array {
                #[inline(always)]
                fn load(&self) -> __m256i {
                    // SAFETY: [A48 I8] it reads the 32 bytes of the array, at any alignment. Only
                    // the functions below use it, which need a processor with AVX2.
                    unsafe { _mm256_loadu_si256(self.as_ptr().cast()) }
                }
                #[inline(always)]
                fn store(&mut self, v: __m256i) {
                    // SAFETY: [A48 I8] as in load, and it writes them.
                    unsafe { _mm256_storeu_si256(self.as_mut_ptr().cast(), v) }
                }
            }
        )*};
    }
    words!([u8; 32] [u32; 8] [u64; 4]);

    /// The first sixteen words of eight blocks, one word of each block in a vector.
    #[inline]
    #[target_feature(enable = "avx2")]
    fn first32(mut w: [&mut [u32; 8]; 16], blocks: &[[u8; 64]; 8]) {
        let turn = _mm256_broadcastsi128_si256(_mm_setr_epi8(
            3, 2, 1, 0, 7, 6, 5, 4, 11, 10, 9, 8, 15, 14, 13, 12,
        ));
        for (half, w) in w.as_chunks_mut::<8>().0.iter_mut().enumerate() {
            let row = |lane: usize| {
                let bytes = &blocks[lane].as_chunks::<32>().0[half];
                _mm256_shuffle_epi8(bytes.load(), turn)
            };
            let pairs = |a, b| {
                let (a, b) = (row(a), row(b));
                (_mm256_unpacklo_epi32(a, b), _mm256_unpackhi_epi32(a, b))
            };
            let fours = |a: usize| {
                let ((a, b), (c, d)) = (pairs(a, a + 1), pairs(a + 2, a + 3));
                [
                    _mm256_unpacklo_epi64(a, c),
                    _mm256_unpackhi_epi64(a, c),
                    _mm256_unpacklo_epi64(b, d),
                    _mm256_unpackhi_epi64(b, d),
                ]
            };
            let (low, high) = (fours(0), fours(4));
            for t in 0..4 {
                w[t].store(_mm256_permute2x128_si256::<0x20>(low[t], high[t]));
                w[t + 4].store(_mm256_permute2x128_si256::<0x31>(low[t], high[t]));
            }
        }
    }

    /// The first sixteen words of four blocks, likewise.
    #[inline]
    #[target_feature(enable = "avx2")]
    fn first64(mut w: [&mut [u64; 4]; 16], blocks: &[[u8; 128]; 4]) {
        let turn = _mm256_broadcastsi128_si256(_mm_setr_epi8(
            7, 6, 5, 4, 3, 2, 1, 0, 15, 14, 13, 12, 11, 10, 9, 8,
        ));
        for (part, w) in w.as_chunks_mut::<4>().0.iter_mut().enumerate() {
            let row = |lane: usize| {
                let bytes = &blocks[lane].as_chunks::<32>().0[part];
                _mm256_shuffle_epi8(bytes.load(), turn)
            };
            let [a, b, c, d] = [row(0), row(1), row(2), row(3)];
            let (low, high) = (_mm256_unpacklo_epi64(a, b), _mm256_unpacklo_epi64(c, d));
            w[0].store(_mm256_permute2x128_si256::<0x20>(low, high));
            w[2].store(_mm256_permute2x128_si256::<0x31>(low, high));
            let (low, high) = (_mm256_unpackhi_epi64(a, b), _mm256_unpackhi_epi64(c, d));
            w[1].store(_mm256_permute2x128_si256::<0x20>(low, high));
            w[3].store(_mm256_permute2x128_si256::<0x31>(low, high));
        }
    }

    /// Sixteen bytes of a block, as they are in memory.
    #[inline]
    #[target_feature(enable = "sse2")]
    fn quarter(block: &[u8; 64], part: usize) -> __m128i {
        let half = |at: usize| i64::from_le_bytes(block.as_chunks().0[at]);
        _mm_set_epi64x(half(2 * part + 1), half(2 * part))
    }

    // The words in the places where the instructions want them: the first of four is the top one.
    // The manual calls the state A, B, C, and so on, and so does this.

    #[target_feature(enable = "sha,sse4.1")]
    pub(super) fn sha1(state: &mut [u32; 5], blocks: &[u8]) {
        let turn = _mm_setr_epi8(15, 14, 13, 12, 11, 10, 9, 8, 7, 6, 5, 4, 3, 2, 1, 0);
        let [a, b, c, d, e] = state.map(u32::cast_signed);
        let mut abcd = _mm_set_epi32(a, b, c, d);
        // E, to which the next four words get added.
        let mut e = _mm_set_epi32(e, 0, 0, 0);
        for block in blocks.as_chunks().0 {
            let first = (abcd, e);
            let mut w = [0, 1, 2, 3].map(
                #[inline(always)]
                |part| _mm_shuffle_epi8(quarter(block, part), turn),
            );
            let mut sum = _mm_add_epi32(e, w[0]);
            macro_rules! rounds {
                ($function:literal) => {
                    for _ in 0..5 {
                        let before = abcd;
                        abcd = _mm_sha1rnds4_epu32::<$function>(abcd, sum);
                        let far = _mm_xor_si128(_mm_sha1msg1_epu32(w[0], w[1]), w[2]);
                        w = [w[1], w[2], w[3], _mm_sha1msg2_epu32(far, w[3])];
                        sum = _mm_sha1nexte_epu32(before, w[0]);
                    }
                };
            }
            rounds!(0);
            rounds!(1);
            rounds!(2);
            rounds!(3);
            // What the last step added to E is a word that no round uses.
            e = _mm_add_epi32(_mm_sub_epi32(sum, w[0]), first.1);
            abcd = _mm_add_epi32(abcd, first.0);
        }
        *state = [
            _mm_extract_epi32::<3>(abcd),
            _mm_extract_epi32::<2>(abcd),
            _mm_extract_epi32::<1>(abcd),
            _mm_extract_epi32::<0>(abcd),
            _mm_extract_epi32::<3>(e),
        ]
        .map(i32::cast_unsigned);
    }

    #[target_feature(enable = "sha,sse4.1")]
    pub(super) fn sha256(state: &mut [u32; 8], k: &[u32; 64], blocks: &[u8]) {
        let turn = _mm_setr_epi8(3, 2, 1, 0, 7, 6, 5, 4, 11, 10, 9, 8, 15, 14, 13, 12);
        let [a, b, c, d, e, f, g, h] = state.map(u32::cast_signed);
        let mut abef = _mm_set_epi32(a, b, e, f);
        let mut cdgh = _mm_set_epi32(c, d, g, h);
        for block in blocks.as_chunks().0 {
            let first = (abef, cdgh);
            let mut w = [0, 1, 2, 3].map(
                #[inline(always)]
                |part| _mm_shuffle_epi8(quarter(block, part), turn),
            );
            for k in k.as_chunks().0 {
                let [i, j, l, m] = k.map(u32::cast_signed);
                let sum = _mm_add_epi32(w[0], _mm_setr_epi32(i, j, l, m));
                // Two rounds make A, B, E, and F, and those before are then C, D, G, and H.
                cdgh = _mm_sha256rnds2_epu32(cdgh, abef, sum);
                abef = _mm_sha256rnds2_epu32(abef, cdgh, _mm_shuffle_epi32::<0b1110>(sum));
                let far = _mm_add_epi32(
                    _mm_sha256msg1_epu32(w[0], w[1]),
                    _mm_alignr_epi8::<4>(w[3], w[2]),
                );
                w = [w[1], w[2], w[3], _mm_sha256msg2_epu32(far, w[3])];
            }
            abef = _mm_add_epi32(abef, first.0);
            cdgh = _mm_add_epi32(cdgh, first.1);
        }
        *state = [
            _mm_extract_epi32::<3>(abef),
            _mm_extract_epi32::<2>(abef),
            _mm_extract_epi32::<3>(cdgh),
            _mm_extract_epi32::<2>(cdgh),
            _mm_extract_epi32::<1>(abef),
            _mm_extract_epi32::<0>(abef),
            _mm_extract_epi32::<1>(cdgh),
            _mm_extract_epi32::<0>(cdgh),
        ]
        .map(i32::cast_unsigned);
    }

    macro_rules! turned {
        ($x:expr, $n:literal, 32) => {
            _mm256_or_si256(
                _mm256_srli_epi32::<$n>($x),
                _mm256_slli_epi32::<{ 32 - $n }>($x),
            )
        };
        ($x:expr, $n:literal, 64) => {
            _mm256_or_si256(
                _mm256_srli_epi64::<$n>($x),
                _mm256_slli_epi64::<{ 64 - $n }>($x),
            )
        };
    }

    macro_rules! three {
        ($a:expr, $b:expr, $c:expr) => {
            _mm256_xor_si256(_mm256_xor_si256($a, $b), $c)
        };
    }

    // The word after the first sixteen of `w`.

    #[inline]
    #[target_feature(enable = "avx2")]
    fn next1(w: [&[u32; 8]; 16]) -> __m256i {
        let x = three!(w[13].load(), w[8].load(), w[2].load());
        turned!(_mm256_xor_si256(x, w[0].load()), 31, 32)
    }

    #[inline]
    #[target_feature(enable = "avx2")]
    fn next256(w: [&[u32; 8]; 16]) -> __m256i {
        let (x, y) = (w[1].load(), w[14].load());
        let x = three!(
            turned!(x, 7, 32),
            turned!(x, 18, 32),
            _mm256_srli_epi32::<3>(x)
        );
        let y = three!(
            turned!(y, 17, 32),
            turned!(y, 19, 32),
            _mm256_srli_epi32::<10>(y)
        );
        let far = _mm256_add_epi32(w[0].load(), w[9].load());
        _mm256_add_epi32(_mm256_add_epi32(far, x), y)
    }

    #[inline]
    #[target_feature(enable = "avx2")]
    fn next512(w: [&[u64; 4]; 16]) -> __m256i {
        // Turns each word by eight places.
        let bytes = _mm256_broadcastsi128_si256(_mm_setr_epi8(
            1, 2, 3, 4, 5, 6, 7, 0, 9, 10, 11, 12, 13, 14, 15, 8,
        ));
        let (x, y) = (w[1].load(), w[14].load());
        let x = three!(
            turned!(x, 1, 64),
            _mm256_shuffle_epi8(x, bytes),
            _mm256_srli_epi64::<7>(x)
        );
        let y = three!(
            turned!(y, 19, 64),
            turned!(y, 61, 64),
            _mm256_srli_epi64::<6>(y)
        );
        let far = _mm256_add_epi64(w[0].load(), w[9].load());
        _mm256_add_epi64(_mm256_add_epi64(far, x), y)
    }

    // The rounds of a block are $turns turns of a loop. The decoded instructions of one turn fit
    // into the 1,536 places that these processors keep for them, and a whole block's do not. A
    // turn has the parts listed, and after some of them makes words of the next group: $each in
    // all, so that the blocks of this group make all but the first sixteen.
    macro_rules! together {
        ($name:ident, $word:ty, $state:literal, $blocks:literal, $width:literal, $rounds:literal,
         $constants:literal, $part:literal, $turns:literal, $each:literal, [$($at:literal $(: $($made:literal)+)?),*],
         $first:ident, $next:ident, $sum:expr) => {
            #[target_feature(enable = "avx2,bmi1,bmi2,lzcnt,popcnt")]
            pub(super) fn $name(
                state: &mut [$word; $state],
                k: &[$word; $constants],
                groups: &[[[u8; $width]; $blocks]],
                rounds: impl Fn(&mut [$word; $state], &[[$word; $blocks]; $part], usize),
            ) {
                /// One word of each block of the group that is being made.
                #[derive(Clone, Copy)]
                #[repr(align(32))]
                struct Row {
                    w: [$word; $blocks],
                    k: [$word; $blocks],
                    keyed: [$word; $blocks],
                }

                /// The rounds of a block, whose words are the first of each of `own`, and the
                /// words of the next group from the seventeenth of `rows` on. A function of its
                /// own with few arguments, so that what it works on has the registers.
                #[inline(never)]
                #[target_feature(enable = "avx2,bmi1,bmi2,lzcnt,popcnt")]
                fn block(
                    state: &mut [$word; $state],
                    own: &[[$word; $blocks]; $rounds],
                    rows: &mut [Row; 16 + $each * $turns],
                    rounds: &impl Fn(&mut [$word; $state], &[[$word; $blocks]; $part], usize),
                ) {
                    let before = *state;
                    for turn in 0..$turns {
                        let own: &[_; $rounds / $turns] = own[$rounds / $turns * turn..].first_chunk().unwrap();
                        let own: &[_; $rounds / $turns / $part] = own.as_chunks().0.try_into().unwrap();
                        let rows: &mut [_; 16 + $each] = rows[$each * turn..].first_chunk_mut().unwrap();
                        $(
                        rounds(state, &own[$at], $at);
                        $($(
                            let new = $next(rows[$made..].first_chunk::<16>().unwrap().each_ref().map(|row| &row.w));
                            let row = &mut rows[16 + $made];
                            row.w.store(new);
                            row.keyed.store($sum(new, row.k.load()));
                        )+)?
                        )*
                    }
                    for (sum, value) in state.iter_mut().zip(before) {
                        *sum = sum.wrapping_add(value).settled();
                    }
                }

                let Some(first) = groups.first() else {
                    return;
                };
                let zero = [0; $blocks];
                let mut rows: [Row; $rounds] = std::array::from_fn(|t| Row {
                    w: zero,
                    k: [k[t / ($rounds / $constants)]; $blocks],
                    keyed: zero,
                });
                // The words of the group whose rounds run, with the constants. The last row stays
                // empty, and gives the later blocks as many places as the first.
                let mut own = [zero; $rounds + 1];
                let start = |rows: &mut [Row; $rounds], blocks| {
                    let rows = rows.first_chunk_mut().unwrap();
                    $first(rows.each_mut().map(|row| &mut row.w), blocks);
                    for row in rows {
                        row.keyed.store($sum(row.w.load(), row.k.load()));
                    }
                };
                start(&mut rows, first);
                for t in 16..$rounds {
                    let new = $next(rows[t - 16..].first_chunk::<16>().unwrap().each_ref().map(|row| &row.w));
                    let row = &mut rows[t];
                    row.w.store(new);
                    row.keyed.store($sum(new, row.k.load()));
                }
                for at in 0..groups.len() {
                    for (own, row) in own.iter_mut().zip(&rows) {
                        own.store(row.keyed.load());
                    }
                    let own = own.as_flattened();
                    let own = |lane: usize| -> &[[$word; $blocks]; $rounds] {
                        own[lane..].as_chunks().0.first_chunk().unwrap()
                    };
                    if let Some(after) = groups.get(at + 1) {
                        start(&mut rows, after);
                        for lane in 0..$blocks {
                            let rows = rows[$each * $turns * lane..].first_chunk_mut().unwrap();
                            block(state, own(lane), rows, &rounds);
                        }
                    } else {
                        for lane in 0..$blocks {
                            let before = *state;
                            for (part, words) in own(lane).as_chunks().0.iter().enumerate() {
                                rounds(state, words, part);
                            }
                            for (sum, value) in state.iter_mut().zip(before) {
                                *sum = sum.wrapping_add(value);
                            }
                        }
                    }
                }
                crate::wipe(own.as_flattened_mut());
                for row in &mut rows {
                    crate::wipe(&mut row.w);
                    crate::wipe(&mut row.keyed);
                }
            }
        };
    }
    together!(sha1_together, u32, 5, 8, 64, 80, 4, 5, 1, 8,
        [0: 0, 1, 2: 1, 3, 4: 2, 5, 6: 3, 7, 8: 4, 9, 10: 5, 11, 12: 6, 13, 14: 7, 15],
        first32, next1, _mm256_add_epi32);
    together!(sha256_together, u32, 8, 8, 64, 64, 64, 8, 2, 3,
        [0: 0, 1: 1, 2: 2, 3],
        first32, next256, _mm256_add_epi32);
    together!(sha512_together, u64, 8, 4, 128, 80, 80, 8, 2, 8,
        [0: 0 1, 1: 2 3, 2: 4, 3: 5 6, 4: 7],
        first64, next512, _mm256_add_epi64);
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

    #[inline]
    #[target_feature(enable = "neon")]
    fn pair(words: &[u64; 2]) -> uint64x2_t {
        // SAFETY: [A48] it reads the two words of the array.
        unsafe { vld1q_u64(words.as_ptr()) }
    }

    /// Sixteen bytes of a block, as they are in memory.
    #[inline]
    #[target_feature(enable = "neon")]
    fn load(block: &[u8], part: usize) -> uint8x16_t {
        let bytes: &[u8; 16] = &block.as_chunks().0[part];
        // SAFETY: [A48] it reads the 16 bytes of the array, at any alignment.
        unsafe { vld1q_u8(bytes.as_ptr()) }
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
        // E is A of four rounds before, turned, and the E of the block before. The first is ready
        // late, and stays in its vector, because a move to another register takes long. The
        // second is ready early, and gets into the rounds with the first word.
        let zero = vdupq_n_u32(0);
        let mut before = vsetq_lane_u32::<0>(state[4].rotate_left(2), zero);
        let mut early = 0u32;
        for block in blocks.chunks_exact(64) {
            let first = abcd;
            let mut e = vsha1h_u32(vgetq_lane_u32::<0>(before));
            let mut more = vsetq_lane_u32::<0>(early, zero);
            early = early.wrapping_add(e);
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
                        before = abcd;
                        abcd = $step(abcd, e, vaddq_u32(vaddq_u32(w[0], k), more));
                        e = vsha1h_u32(vgetq_lane_u32::<0>(before));
                        more = zero;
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
        }
        state[..4].copy_from_slice(&words(abcd));
        state[4] = vsha1h_u32(vgetq_lane_u32::<0>(before)).wrapping_add(early);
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
            for k in k.as_chunks::<16>().0 {
                // Two rounds. The words, and the parts of the state, change places by name only.
                macro_rules! rounds {
                    ($($t:literal)*) => {$(
                        let [ab, cd, ef, gh] = s;
                        let sum = vaddq_u64(w[$t], pair(&k.as_chunks().0[$t]));
                        let sum = vaddq_u64(vextq_u64::<1>(sum, sum), gh);
                        let one =
                            vsha512hq_u64(sum, vextq_u64::<1>(ef, gh), vextq_u64::<1>(cd, ef));
                        s = [vsha512h2q_u64(one, cd, ab), ab, vaddq_u64(cd, one), ef];
                        w[$t] = vsha512su1q_u64(
                            vsha512su0q_u64(w[$t], w[($t + 1) % 8]),
                            w[($t + 7) % 8],
                            vextq_u64::<1>(w[($t + 4) % 8], w[($t + 5) % 8]),
                        );
                    )*};
                }
                rounds!(0 1 2 3 4 5 6 7);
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
