//! Numbers of four limbs of 64 bits, the lowest first, modulo 2^256 - 38. That is twice the prime of
//! Curve25519 (RFC 7748), so a number that is right here is right modulo the prime as well. All
//! numbers of four limbs count, and what comes out is one of them.
//!
//! This is for x86-64 processors whose products keep the carries of two sums (see `four`). Limbs of
//! 51 bits, which need no carries, are quicker elsewhere. The time does not depend on the numbers.
use crate::four::{is_quick, machine as four};

/// One of them. There is none where the processor lacks the instructions, so no step asks again.
#[derive(Clone, Copy)]
pub struct Number([u64; 4]);

impl Number {
    /// The number of these limbs, if this processor is one for it.
    pub fn new(limbs: [u64; 4]) -> Option<Self> {
        is_quick().then_some(Self(limbs))
    }
    /// A small number beside one that is there.
    pub fn small(&self, limb: u64) -> Self {
        Self([limb, 0, 0, 0])
    }
    pub fn limbs(&mut self) -> &mut [u64; 4] {
        &mut self.0
    }
    #[inline(always)]
    pub fn times(&self, other: &Self) -> Self {
        Self(machine::folded(&four::product(&self.0, &other.0)))
    }
    #[inline(always)]
    pub fn squared(&self) -> Self {
        Self(machine::folded(&four::square(&self.0)))
    }
    /// A multiple for a factor below 2^58, and another number.
    #[inline(always)]
    pub fn scaled(&self, factor: u64, more: &Self) -> Self {
        Self(machine::sum(&self.0, factor, &more.0))
    }
    #[inline(always)]
    pub fn plus(&self, other: &Self) -> Self {
        Self(machine::plus(&self.0, &other.0))
    }
    #[inline(always)]
    pub fn minus(&self, other: &Self) -> Self {
        Self(machine::minus(&self.0, &other.0))
    }
}

mod machine {
    use std::arch::asm;

    #[inline(always)]
    pub fn folded(t: &[u64; 8]) -> [u64; 4] {
        let [mut t0, mut t1, mut t2, mut t3, t4, t5, t6, t7] = *t;
        // SAFETY: the instructions read and write nothing but these registers and the flags. The
        // processor has them, by the numbers that there are.
        unsafe {
            asm!(
                // 2^256 is 38, and so the upper half counts that often.
                "xor {z:e}, {z:e}",
                "mulx {h}, {l}, {t4}",
                "adcx {t0}, {l}",
                "adox {t1}, {h}",
                "mulx {h}, {l}, {t5}",
                "adcx {t1}, {l}",
                "adox {t2}, {h}",
                "mulx {h}, {l}, {t6}",
                "adcx {t2}, {l}",
                "adox {t3}, {h}",
                "mulx {h}, {l}, {t7}",
                "adcx {t3}, {l}",
                "adox {h}, {z}",
                "adcx {h}, {z}",
                // What is above is at most 38. If its multiple gives a carry, the lowest limb is
                // small after it, and takes another 38 without one.
                "imul {h}, rdx",
                "add {t0}, {h}",
                "adc {t1}, 0",
                "adc {t2}, 0",
                "adc {t3}, 0",
                "cmovc {z}, rdx",
                "add {t0}, {z}",
                t0 = inout(reg) t0, t1 = inout(reg) t1, t2 = inout(reg) t2, t3 = inout(reg) t3,
                t4 = in(reg) t4, t5 = in(reg) t5, t6 = in(reg) t6, t7 = in(reg) t7,
                l = out(reg) _, h = out(reg) _, z = out(reg) _,
                inout("rdx") 38u64 => _,
                options(pure, nomem, nostack),
            );
        }
        [t0, t1, t2, t3]
    }

    #[inline(always)]
    pub fn sum(a: &[u64; 4], factor: u64, b: &[u64; 4]) -> [u64; 4] {
        let [mut t0, mut t1, mut t2, mut t3] = *b;
        // SAFETY: as in folded, with the four limbs of a.
        unsafe {
            asm!(
                "xor {z:e}, {z:e}",
                "mulx {h}, {l}, [{a}]",
                "adcx {t0}, {l}",
                "adox {t1}, {h}",
                "mulx {h}, {l}, [{a} + 8]",
                "adcx {t1}, {l}",
                "adox {t2}, {h}",
                "mulx {h}, {l}, [{a} + 16]",
                "adcx {t2}, {l}",
                "adox {t3}, {h}",
                "mulx {h}, {l}, [{a} + 24]",
                "adcx {t3}, {l}",
                "adox {h}, {z}",
                "adcx {h}, {z}",
                // What is above is at most the factor, and 38 times that fits a limb.
                "mov {l:e}, 38",
                "imul {h}, {l}",
                "add {t0}, {h}",
                "adc {t1}, 0",
                "adc {t2}, 0",
                "adc {t3}, 0",
                "cmovc {z}, {l}",
                "add {t0}, {z}",
                t0 = inout(reg) t0, t1 = inout(reg) t1, t2 = inout(reg) t2, t3 = inout(reg) t3,
                a = in(reg) a.as_ptr(), l = out(reg) _, h = out(reg) _, z = out(reg) _,
                inout("rdx") factor => _,
                options(pure, readonly, nostack),
            );
        }
        [t0, t1, t2, t3]
    }

    // The sum is `add`, or the difference `sub`, and what passes the top comes back as 38, twice.
    macro_rules! either {
        ($name:ident $first:literal $next:literal) => {
            #[inline(always)]
            pub fn $name(a: &[u64; 4], b: &[u64; 4]) -> [u64; 4] {
                let [mut t0, mut t1, mut t2, mut t3] = *a;
                // SAFETY: the instructions read the four limbs of b, and write nothing but these
                // registers and the flags.
                unsafe {
                    asm!(
                        "xor {z:e}, {z:e}",
                        "mov {l:e}, 38",
                        concat!($first, " {t0}, [{b}]"),
                        concat!($next, " {t1}, [{b} + 8]"),
                        concat!($next, " {t2}, [{b} + 16]"),
                        concat!($next, " {t3}, [{b} + 24]"),
                        "cmovnc {l}, {z}",
                        concat!($first, " {t0}, {l}"),
                        concat!($next, " {t1}, 0"),
                        concat!($next, " {t2}, 0"),
                        concat!($next, " {t3}, 0"),
                        "cmovnc {l}, {z}",
                        concat!($first, " {t0}, {l}"),
                        t0 = inout(reg) t0, t1 = inout(reg) t1,
                        t2 = inout(reg) t2, t3 = inout(reg) t3,
                        b = in(reg) b.as_ptr(), l = out(reg) _, z = out(reg) _,
                        options(pure, readonly, nostack),
                    );
                }
                [t0, t1, t2, t3]
            }
        };
    }
    either!(plus "add" "adc");
    either!(minus "sub" "sbb");
}

#[cfg(test)]
mod in_rust {
    /// A number and a carry of less than 2^64, which counts 38 times.
    fn over(mut t: [u64; 4], carry: u64) -> [u64; 4] {
        let mut carry = u128::from(carry).wrapping_mul(38);
        for own in &mut t {
            carry = carry.wrapping_add((*own).into());
            *own = carry as u64;
            carry >>= 64;
        }
        // The lowest limb is small if there is one more.
        t[0] = t[0].wrapping_add((carry as u64).wrapping_mul(38));
        t
    }
    pub fn folded(t: &[u64; 8]) -> [u64; 4] {
        let [t0, t1, t2, t3, above @ ..] = *t;
        sum(&above, 38, &[t0, t1, t2, t3])
    }
    pub fn sum(a: &[u64; 4], factor: u64, b: &[u64; 4]) -> [u64; 4] {
        let (mut out, mut carry) = ([0; 4], 0u128);
        for i in 0..4 {
            let own = u128::from(a[i]).wrapping_mul(factor.into());
            let own = own.wrapping_add(b[i].into()).wrapping_add(carry);
            (out[i], carry) = (own as u64, own >> 64);
        }
        over(out, carry as u64)
    }
    pub fn plus(a: &[u64; 4], b: &[u64; 4]) -> [u64; 4] {
        sum(a, 1, b)
    }
    pub fn minus(a: &[u64; 4], b: &[u64; 4]) -> [u64; 4] {
        // 2^256 - 1 - b is 37 - b here, so the rest to zero is 2^256 - 75.
        let less = sum(&b.map(|limb| !limb), 1, a);
        sum(&less, 1, &[u64::MAX - 74, u64::MAX, u64::MAX, u64::MAX])
    }
}

#[test]
fn both_ways_agree() {
    /// The least number that is the same modulo the prime.
    fn least(mut a: [u64; 4]) -> [u64; 4] {
        // 2^255 is 19.
        for _ in 0..2 {
            let above = a[3] >> 63;
            a[3] &= u64::MAX >> 1;
            a = in_rust::sum(&[above, 0, 0, 0], 19, &a);
        }
        let more = in_rust::sum(&[1, 0, 0, 0], 19, &a);
        if more[3] >> 63 == 1 {
            a = more;
            a[3] &= u64::MAX >> 1;
        }
        a
    }
    let mut seed = 1u64;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        // Runs of ones take carries the farthest.
        [seed, u64::MAX, 0][(seed >> 60) as usize % 3]
    };
    const PRIME: [u64; 4] = [u64::MAX - 18, u64::MAX, u64::MAX, u64::MAX >> 1];
    const TWICE: [u64; 4] = [u64::MAX - 37, u64::MAX, u64::MAX, u64::MAX];
    let edges = [PRIME, TWICE].map(|own| {
        // The neighbors of each.
        [1u64.wrapping_neg(), 0, 1].map(|by| [own[0].wrapping_add(by), own[1], own[2], own[3]])
    });
    let ends = [
        [0; 4],
        [1, 0, 0, 0],
        [37, 0, 0, 0],
        [38, 0, 0, 0],
        [u64::MAX; 4],
    ];
    let edges = [edges.as_flattened(), &ends].concat();
    assert!([PRIME, TWICE].iter().all(|own| least(*own) == [0; 4]));
    let Some(one) = Number::new([1, 0, 0, 0]) else {
        return;
    };
    assert_eq!(one.small(5).0, [5, 0, 0, 0]);
    for round in 0..5000 {
        let random = [(); 2].map(|()| [(); 4].map(|()| next()));
        let (i, j) = (round % edges.len(), round / edges.len());
        let [a, b] = match edges.get(j) {
            Some(b) => [edges[i], *b],
            None => random,
        };
        let t = [(); 8].map(|()| next());
        let t = if round % 2 == 0 {
            t
        } else {
            [a, b].concat().try_into().unwrap()
        };
        assert_eq!(machine::folded(&t), in_rust::folded(&t));
        let [x, y] = [a, b].map(Number);
        assert_eq!(
            x.times(&y).0,
            in_rust::folded(&crate::four::in_rust::product(&a, &b))
        );
        assert_eq!(x.squared().0, x.times(&x).0);
        for factor in [0, 1, 9, 121_665, (1 << 58) - 1] {
            assert_eq!(x.scaled(factor, &y).0, in_rust::sum(&a, factor, &b));
        }
        assert_eq!(least(x.plus(&y).0), least(in_rust::plus(&a, &b)));
        let less = x.minus(&y);
        assert_eq!(least(less.0), least(in_rust::minus(&a, &b)));
        assert_eq!(least(less.plus(&y).0), least(a));
    }
}
