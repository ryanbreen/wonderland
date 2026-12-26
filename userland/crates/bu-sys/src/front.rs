//! Move to front: a list of up to 256 bytes in which the one just used goes to the first place, as
//! bzip2 keeps it.
//!
//! There are two versions. `Words` is plain Rust, eight bytes at a time. `Vectors` has sixteen,
//! and one instruction of the processor puts any of the first sixteen in front. [`best`] runs its
//! caller's loop with the one for this processor. Everything is inline, so that the loop is
//! compiled as one piece, at the caller's optimization level.

/// Such a list. The bytes in front are taken out for the time of a loop, so that they stay in a
/// register: between `top` and `put`, the list lacks them.
///
/// Only ranks below the alphabet's length mean anything. A list may hold zeros past its end, which
/// come after the real one.
pub trait Front {
    type Top;
    fn new(alphabet: &[u8]) -> Self;
    fn top(&self) -> Self::Top;
    fn put(&mut self, top: Self::Top);
    /// Move the byte at a rank below 256 to the front, and return it.
    fn decode(&mut self, top: &mut Self::Top, rank: usize) -> u8;
}

/// A loop that works with either version.
pub trait Task {
    type Output;
    fn run<F: Front>(self) -> Self::Output;
}

/// Run a loop with the best version for this processor.
#[inline]
pub fn best<T: Task>(task: T) -> T::Output {
    #[cfg(target_arch = "x86_64")]
    {
        // `Vectors` needs SSSE3, which is a part of AVX2. The rest is for the caller's loop.
        #[target_feature(enable = "avx2,bmi1,bmi2,lzcnt,popcnt")]
        fn compiled<T: Task>(task: T) -> T::Output {
            task.run::<Vectors>()
        }
        if crate::newer::is_newer() {
            // SAFETY: [A47] the processor has all features that `compiled` asks for, by this test.
            return unsafe { compiled(task) };
        }
    }
    #[cfg(target_arch = "aarch64")]
    return task.run::<Vectors>();
    #[allow(unreachable_code)]
    task.run::<Words>()
}

/// Ranks go from the low byte of a word to its high one.
struct Words([u64; 32]);

impl Words {
    /// The word with its bytes up to the one at `shift` moved up by one, and `below` under them.
    #[inline(always)]
    fn insert(word: u64, below: u64, shift: u32) -> u64 {
        let keep = 0xffff_ffff_ffff_ff00 << shift;
        (word & keep) | (((word << 8) | below) & !keep)
    }
}

impl Front for Words {
    type Top = u64;

    #[inline]
    fn new(alphabet: &[u8]) -> Self {
        let mut words = [0; 32];
        for (i, &byte) in alphabet.iter().enumerate() {
            words[i / 8] |= u64::from(byte) << (8 * (i % 8));
        }
        Self(words)
    }

    #[inline(always)]
    fn top(&self) -> u64 {
        self.0[0]
    }

    #[inline(always)]
    fn put(&mut self, top: u64) {
        self.0[0] = top;
    }

    #[inline(always)]
    fn decode(&mut self, top: &mut u64, rank: usize) -> u8 {
        let shift = (rank % 8 * 8) as u32;
        if rank < 8 {
            let byte = (*top >> shift) as u8;
            *top = Self::insert(*top, byte.into(), shift);
            return byte;
        }
        let (whole, rest) = self.0[1..].split_at_mut(rank / 8 - 1);
        let byte = (rest[0] >> shift) as u8;
        let mut below = *top >> 56;
        *top = *top << 8 | u64::from(byte);
        for word in whole {
            let next = *word >> 56;
            *word = *word << 8 | below;
            below = next;
        }
        rest[0] = Self::insert(rest[0], below, shift);
        byte
    }
}

#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
use vectors::Vectors;

#[cfg(any(target_arch = "aarch64", target_arch = "x86_64"))]
mod vectors {
    const WIDE: usize = 16;
    type Ranks = [u8; WIDE];

    /// For each rank below sixteen, where the byte of each place comes from when the one with
    /// that rank goes in front.
    static PROMOTE: [Ranks; WIDE] = {
        let mut from = [[0; WIDE]; WIDE];
        let mut at = 0;
        while at < WIDE * WIDE {
            let (rank, place) = (at / WIDE, at % WIDE);
            from[rank][place] = match place {
                0 => rank as u8,
                _ if place <= rank => place as u8 - 1,
                _ => place as u8,
            };
            at += 1;
        }
        from
    };
    /// For each rank below sixteen, ones in the places after it, which keep their bytes.
    static KEEP: [Ranks; WIDE] = {
        let mut keep = [[0; WIDE]; WIDE];
        let mut at = 0;
        while at < WIDE * WIDE {
            keep[at / WIDE][at % WIDE] = if at % WIDE > at / WIDE { 0xff } else { 0 };
            at += 1;
        }
        keep
    };

    /// The instructions of x86-64. Those of SSE2 are in every such processor, and `permute` and
    /// `shifted` need SSSE3, which `best` looks for before anything can make a `Vectors`.
    #[cfg(target_arch = "x86_64")]
    mod one {
        use std::arch::x86_64::*;
        pub type Vector = __m128i;

        #[inline(always)]
        pub fn load(ranks: &[u8; 16]) -> Vector {
            // SAFETY: [A48] it reads the sixteen bytes of the array, at any alignment.
            unsafe { _mm_loadu_si128(ranks.as_ptr().cast()) }
        }
        #[inline(always)]
        pub fn store(v: Vector, ranks: &mut [u8; 16]) {
            // SAFETY: [A48] it writes the sixteen bytes of the array, at any alignment.
            unsafe { _mm_storeu_si128(ranks.as_mut_ptr().cast(), v) }
        }
        /// The byte in every place.
        #[inline(always)]
        pub fn all(byte: u8) -> Vector {
            // SAFETY: [local] SSE2, and no memory.
            unsafe { _mm_set1_epi8(byte as i8) }
        }
        #[inline(always)]
        pub fn first(v: Vector) -> u8 {
            // SAFETY: [local] SSE2, and no memory.
            unsafe { _mm_cvtsi128_si32(v) as u8 }
        }
        /// Each place gets the byte at the place that `from` names.
        #[inline(always)]
        pub fn permute(v: Vector, from: Vector) -> Vector {
            // SAFETY: [A47 I8] SSSE3 (see above), and no memory.
            unsafe { _mm_shuffle_epi8(v, from) }
        }
        /// The last byte of `before`, then all of `v` but its last.
        #[inline(always)]
        pub fn shifted(before: Vector, v: Vector) -> Vector {
            // SAFETY: [A47 I8] SSSE3 (see above), and no memory.
            unsafe { _mm_alignr_epi8::<15>(v, before) }
        }
        /// `v` where `keep` has ones, and `other` elsewhere.
        #[inline(always)]
        pub fn choose(keep: Vector, v: Vector, other: Vector) -> Vector {
            // SAFETY: [local] SSE2, and no memory.
            unsafe { _mm_or_si128(_mm_and_si128(keep, v), _mm_andnot_si128(keep, other)) }
        }
    }

    /// The same with NEON, which every ARM64 processor has.
    #[cfg(target_arch = "aarch64")]
    mod one {
        use std::arch::aarch64::*;
        pub type Vector = uint8x16_t;

        #[inline(always)]
        pub fn load(ranks: &[u8; 16]) -> Vector {
            // SAFETY: [A48] it reads the sixteen bytes of the array, at any alignment.
            unsafe { vld1q_u8(ranks.as_ptr()) }
        }
        #[inline(always)]
        pub fn store(v: Vector, ranks: &mut [u8; 16]) {
            // SAFETY: [A48] it writes the sixteen bytes of the array, at any alignment.
            unsafe { vst1q_u8(ranks.as_mut_ptr(), v) }
        }
        #[inline(always)]
        pub fn all(byte: u8) -> Vector {
            // SAFETY: [local] NEON, and no memory.
            unsafe { vdupq_n_u8(byte) }
        }
        #[inline(always)]
        pub fn first(v: Vector) -> u8 {
            // SAFETY: [local] NEON, and no memory.
            unsafe { vgetq_lane_u8::<0>(v) }
        }
        #[inline(always)]
        pub fn permute(v: Vector, from: Vector) -> Vector {
            // SAFETY: [local] NEON, and no memory.
            unsafe { vqtbl1q_u8(v, from) }
        }
        #[inline(always)]
        pub fn shifted(before: Vector, v: Vector) -> Vector {
            // SAFETY: [local] NEON, and no memory.
            unsafe { vextq_u8::<15>(before, v) }
        }
        #[inline(always)]
        pub fn choose(keep: Vector, v: Vector, other: Vector) -> Vector {
            // SAFETY: [local] NEON, and no memory.
            unsafe { vbslq_u8(keep, v, other) }
        }
    }
    use one::*;

    pub struct Vectors([Ranks; 256 / WIDE]);

    impl super::Front for Vectors {
        type Top = Vector;

        #[inline]
        fn new(alphabet: &[u8]) -> Self {
            let mut all = [[0; WIDE]; 256 / WIDE];
            all.as_flattened_mut()[..alphabet.len()].copy_from_slice(alphabet);
            Self(all)
        }

        #[inline(always)]
        fn top(&self) -> Vector {
            load(&self.0[0])
        }

        #[inline(always)]
        fn put(&mut self, top: Vector) {
            store(top, &mut self.0[0]);
        }

        #[inline(always)]
        fn decode(&mut self, top: &mut Vector, rank: usize) -> u8 {
            if rank < WIDE {
                *top = permute(*top, load(&PROMOTE[rank]));
                return first(*top);
            }
            // The bytes up to the rank move up by one, sixteen at a time.
            let (whole, rest) = self.0[1..].split_at_mut(rank / WIDE - 1);
            let byte = rest[0][rank % WIDE];
            let mut before = *top;
            *top = shifted(all(byte), before);
            for ranks in whole {
                let v = load(ranks);
                store(shifted(before, v), ranks);
                before = v;
            }
            let v = load(&rest[0]);
            store(
                choose(load(&KEEP[rank % WIDE]), v, shifted(before, v)),
                &mut rest[0],
            );
            byte
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Both ways through a list, beside a plain one, for ranks that cross every boundary.
    struct Check(usize);
    impl Task for Check {
        type Output = ();
        fn run<F: Front>(self) {
            let len = self.0;
            // Some lists have the zero that also fills the end, and some do not.
            let mut plain: Vec<u8> = (0..len).map(|i| (i * 167 + len) as u8).collect();
            let mut list = F::new(&plain);
            let mut seed = 1u32;
            let random = std::iter::repeat_with(|| {
                seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                // Low ranks more often, as in real data.
                ((seed >> 8) as usize % len) >> (seed >> 28)
            });
            for ranks in [
                (0..len).collect(),
                (0..len).rev().collect(),
                random.take(5000).collect::<Vec<_>>(),
            ] {
                // A loop may stop anywhere.
                for ranks in ranks.chunks(7) {
                    let mut top = list.top();
                    for &rank in ranks {
                        assert_eq!(list.decode(&mut top, rank), plain[rank], "{len} {rank}");
                        plain[..=rank].rotate_right(1);
                    }
                    list.put(top);
                }
            }
        }
    }

    #[test]
    fn both_versions_match_a_plain_list() {
        for len in (1..=34).chain([63, 64, 65, 127, 128, 129, 240, 241, 255, 256]) {
            Check(len).run::<Words>();
            best(Check(len));
        }
    }

    #[test]
    fn ranks_past_the_alphabet_stay_in_the_list() {
        // Damaged data can ask for any rank. Both versions give the zeros past the end.
        struct Any;
        impl Task for Any {
            type Output = Vec<u8>;
            fn run<F: Front>(self) -> Vec<u8> {
                let mut list = F::new(&[7, 9]);
                let mut top = list.top();
                let found = (0..256)
                    .rev()
                    .map(|rank| list.decode(&mut top, rank))
                    .collect();
                list.put(top);
                found
            }
        }
        assert_eq!(best(Any), Any.run::<Words>());
    }
}
