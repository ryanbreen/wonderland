//! Sixteen bytes that the processor works on at once. Every processor of its kind has what is
//! used here.

/// The bodies are calls of what every processor of the kind has, on values alone.
macro_rules! given {
    ($(fn $name:ident($($value:ident: $kind:ty),*) -> $out:ty $body:block)*) => {
        $(#[inline(always)]
        #[allow(unused_unsafe)]
        pub fn $name($($value: $kind),*) -> $out {
            // SAFETY: NEON on arm64 and SSE2 on x86-64 are a part of the architecture, and Rust's
            // targets for both have them on [A47]. None of the calls takes an address.
            unsafe { $body }
        })*
    };
}

#[cfg(target_arch = "aarch64")]
mod machine {
    use std::arch::aarch64::*;
    pub type Lane = uint8x16_t;
    macro_rules! signed {
        ($call:ident $one:ident $other:ident) => {
            vreinterpretq_u8_s8($call(
                vreinterpretq_s8_u8($one),
                vreinterpretq_s8_u8($other),
            ))
        };
    }
    given! {
        fn join(low: u64, high: u64) -> Lane {
            vcombine_u8(vcreate_u8(low), vcreate_u8(high))
        }
        fn halves(own: Lane) -> [u64; 2] {
            let own = vreinterpretq_u64_u8(own);
            [vgetq_lane_u64::<0>(own), vgetq_lane_u64::<1>(own)]
        }
        fn all(value: u8) -> Lane {
            vdupq_n_u8(value)
        }
        fn far(one: Lane, other: Lane) -> Lane {
            vabdq_u8(one, other)
        }
        fn half(own: Lane) -> Lane {
            vshrq_n_u8::<1>(own)
        }
        fn plus(one: Lane, other: Lane) -> Lane {
            vqaddq_u8(one, other)
        }
        fn most(one: Lane, other: Lane) -> Lane {
            vmaxq_u8(one, other)
        }
        fn is_at_most(one: Lane, other: Lane) -> Lane {
            vcleq_u8(one, other)
        }
        fn and(one: Lane, other: Lane) -> Lane {
            vandq_u8(one, other)
        }
        fn or(one: Lane, other: Lane) -> Lane {
            vorrq_u8(one, other)
        }
        fn without(one: Lane, other: Lane) -> Lane {
            vbicq_u8(one, other)
        }
        fn turned(own: Lane) -> Lane {
            veorq_u8(own, vdupq_n_u8(0x80))
        }
        fn add(one: Lane, other: Lane) -> Lane {
            signed!(vqaddq_s8 one other)
        }
        fn take(one: Lane, other: Lane) -> Lane {
            signed!(vqsubq_s8 one other)
        }
        fn eighth(own: Lane) -> Lane {
            vreinterpretq_u8_s8(vshrq_n_s8::<3>(vreinterpretq_s8_u8(own)))
        }
        fn part(own: Lane, share: i8) -> Lane {
            let (own, share) = (vreinterpretq_s8_u8(own), vdup_n_s8(share));
            let part = |own| {
                let product = vaddq_s16(vmull_s8(own, share), vdupq_n_s16(63));
                vqshrn_n_s16::<7>(product)
            };
            vreinterpretq_u8_s8(vcombine_s8(part(vget_low_s8(own)), part(vget_high_s8(own))))
        }
    }
}

#[cfg(target_arch = "x86_64")]
mod machine {
    use std::arch::x86_64::*;
    pub type Lane = __m128i;
    given! {
        fn join(low: u64, high: u64) -> Lane {
            _mm_set_epi64x(high as i64, low as i64)
        }
        fn halves(own: Lane) -> [u64; 2] {
            let high = _mm_unpackhi_epi64(own, own);
            [own, high].map(|own| _mm_cvtsi128_si64(own) as u64)
        }
        fn all(value: u8) -> Lane {
            _mm_set1_epi8(value as i8)
        }
        fn far(one: Lane, other: Lane) -> Lane {
            _mm_or_si128(_mm_subs_epu8(one, other), _mm_subs_epu8(other, one))
        }
        fn half(own: Lane) -> Lane {
            _mm_and_si128(_mm_srli_epi16::<1>(own), all(0x7f))
        }
        fn plus(one: Lane, other: Lane) -> Lane {
            _mm_adds_epu8(one, other)
        }
        fn most(one: Lane, other: Lane) -> Lane {
            _mm_max_epu8(one, other)
        }
        fn is_at_most(one: Lane, other: Lane) -> Lane {
            _mm_cmpeq_epi8(_mm_min_epu8(one, other), one)
        }
        fn and(one: Lane, other: Lane) -> Lane {
            _mm_and_si128(one, other)
        }
        fn or(one: Lane, other: Lane) -> Lane {
            _mm_or_si128(one, other)
        }
        fn without(one: Lane, other: Lane) -> Lane {
            _mm_andnot_si128(other, one)
        }
        fn turned(own: Lane) -> Lane {
            _mm_xor_si128(own, all(0x80))
        }
        fn add(one: Lane, other: Lane) -> Lane {
            _mm_adds_epi8(one, other)
        }
        fn take(one: Lane, other: Lane) -> Lane {
            _mm_subs_epi8(one, other)
        }
        fn eighth(own: Lane) -> Lane {
            // There is no such shift for bytes: the sign goes on by hand.
            let own = _mm_and_si128(_mm_srli_epi16::<3>(own), all(0x1f));
            _mm_sub_epi8(_mm_xor_si128(own, all(0x10)), all(0x10))
        }
        fn part(own: Lane, share: i8) -> Lane {
            let share = _mm_set1_epi16(share.into());
            let part = |doubled| {
                let product = _mm_mullo_epi16(_mm_srai_epi16::<8>(doubled), share);
                _mm_srai_epi16::<7>(_mm_add_epi16(product, _mm_set1_epi16(63)))
            };
            _mm_packs_epi16(
                part(_mm_unpacklo_epi8(own, own)),
                part(_mm_unpackhi_epi8(own, own)),
            )
        }
    }
}

/// Sixteen bytes. Where a byte tells whether something is so, all of its bits do.
#[derive(Clone, Copy)]
pub struct Lane(machine::Lane);
macro_rules! two {
    ($($(#[$text:meta])* $name:ident)*) => {
        $($(#[$text])* #[inline(always)]
        pub fn $name(self, other: Self) -> Self {
            Self(machine::$name(self.0, other.0))
        })*
    };
}
macro_rules! one {
    ($($(#[$text:meta])* $name:ident)*) => {
        $($(#[$text])* #[inline(always)]
        pub fn $name(self) -> Self {
            Self(machine::$name(self.0))
        })*
    };
}
impl Lane {
    #[inline(always)]
    pub fn new(low: [u8; 8], high: [u8; 8]) -> Self {
        Self(machine::join(
            u64::from_le_bytes(low),
            u64::from_le_bytes(high),
        ))
    }
    #[inline(always)]
    pub fn all(value: u8) -> Self {
        Self(machine::all(value))
    }
    #[inline(always)]
    pub fn halves(self) -> [[u8; 8]; 2] {
        machine::halves(self.0).map(u64::to_le_bytes)
    }
    #[inline(always)]
    pub fn has_none(self) -> bool {
        machine::halves(self.0) == [0; 2]
    }
    two! {
        /// How far two numbers are from each other.
        far
        /// The sum, or 255.
        plus
        /// The larger one.
        most
        is_at_most
        and
        or
        /// The bits that the other one lacks.
        without
        /// The sum of numbers with a sign, or the nearest one that there is.
        add
        /// The same for the difference.
        take
    }
    one! {
        half
        /// The same number with a sign, less 128, and the other way round.
        turned
        /// The eighth of a number with a sign.
        eighth
    }
    /// SHARE 128ths of a number with a sign, rounded.
    #[inline(always)]
    pub fn part(self, share: i8) -> Self {
        Self(machine::part(self.0, share))
    }
}

#[test]
fn lanes_do_as_numbers_do() {
    let mut random = 7u64;
    let mut next = || {
        random = random.wrapping_mul(0xd134_2543_de82_ef95).wrapping_add(1);
        (random ^ random >> 32).to_le_bytes()
    };
    let mut some = || (next(), next());
    for _ in 0..300 {
        let ((a, b), (c, d)) = (some(), some());
        let (one, other) = (Lane::new(a, b), Lane::new(c, d));
        let check = |lane: Lane, own: &dyn Fn(u8, u8) -> u8| {
            let new = lane.halves().concat();
            let pairs = a.iter().chain(&b).zip(c.iter().chain(&d));
            for (new, (one, other)) in new.iter().zip(pairs) {
                assert_eq!(*new, own(*one, *other), "{one} {other}");
            }
        };
        let is = |is: bool| if is { 255 } else { 0 };
        check(one.far(other), &u8::abs_diff);
        check(one.plus(other), &u8::saturating_add);
        check(one.most(other), &u8::max);
        check(one.is_at_most(other), &|a, b| is(a <= b));
        check(one.and(other), &|a, b| a & b);
        check(one.or(other), &|a, b| a | b);
        check(one.without(other), &|a, b| a & !b);
        check(one.add(other), &|a, b| {
            (a as i8).saturating_add(b as i8) as u8
        });
        check(one.take(other), &|a, b| {
            (a as i8).saturating_sub(b as i8) as u8
        });
        check(one.half(), &|a, _| a / 2);
        check(one.turned(), &|a, _| a ^ 0x80);
        check(one.eighth(), &|a, _| (a as i8 >> 3) as u8);
        for share in [9, 18, 27] {
            let part =
                |own: u8, _| ((i32::from(own as i8) * i32::from(share) + 63) >> 7) as i8 as u8;
            check(one.part(share), &part);
        }
        assert!(!one.has_none() && one.without(one).has_none() && !Lane::all(1).has_none());
    }
}
