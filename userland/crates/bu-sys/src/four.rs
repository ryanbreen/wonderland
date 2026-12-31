//! Products of numbers of four limbs of 64 bits, the lowest first, and what is left of them modulo
//! an odd number after a division by 2^256 (Montgomery). That is the arithmetic of the elliptic
//! curves of 256 bits. The modulus of P-384, with six limbs, is here too.
//!
//! Each step adds four low halves of products, and then the four high ones, with the carries in
//! the flags. The compiler keeps them in registers, and takes about twice as long. No instruction
//! here has a time that depends on the numbers, and there is no branch and no address. Other
//! processors than those with aarch64 have the same in Rust.

/// a * b.
#[inline(always)]
pub fn product(a: &[u64; 4], b: &[u64; 4]) -> [u64; 8] {
    #[cfg(target_arch = "aarch64")]
    return machine::product(a, b);
    #[cfg(not(target_arch = "aarch64"))]
    in_rust::product(a, b)
}

/// a * a.
#[inline(always)]
pub fn square(a: &[u64; 4]) -> [u64; 8] {
    #[cfg(target_arch = "aarch64")]
    return machine::square(a);
    #[cfg(not(target_arch = "aarch64"))]
    in_rust::square(a)
}

/// t / 2^256 modulo m, for t below 2^256 times m. The factor is -1/m modulo 2^64.
#[inline(always)]
pub fn lowered(t: &[u64; 8], m: &[u64; 4], factor: u64) -> [u64; 4] {
    #[cfg(target_arch = "aarch64")]
    return machine::lowered(t, m, factor);
    #[cfg(not(target_arch = "aarch64"))]
    in_rust::lowered(t, m, factor)
}

/// The same for the modulus of P-256, which is 2^256 - 2^224 + 2^192 + 2^96 - 1. Its factor is
/// one, and its multiples take shifts.
#[inline(always)]
pub fn lowered_p256(t: &[u64; 8]) -> [u64; 4] {
    #[cfg(target_arch = "aarch64")]
    return machine::lowered_p256(t);
    #[cfg(not(target_arch = "aarch64"))]
    in_rust::lowered_p256(t)
}

/// a * b modulo 2^256.
#[inline(always)]
pub fn low_product(a: &[u64; 4], b: &[u64; 4]) -> [u64; 4] {
    #[cfg(target_arch = "aarch64")]
    return machine::low_product(a, b);
    #[cfg(not(target_arch = "aarch64"))]
    in_rust::low_product(a, b)
}

/// t / 2^384 modulo that of P-384, 2^384 - 2^128 - 2^96 + 2^32 - 1, for t below 2^384 times that.
#[inline(always)]
pub fn lowered_p384(t: &[u64; 12]) -> [u64; 6] {
    #[cfg(target_arch = "aarch64")]
    return machine::lowered_p384(t);
    #[cfg(not(target_arch = "aarch64"))]
    in_rust::lowered_p384(t)
}

#[cfg(target_arch = "aarch64")]
mod machine {
    use std::arch::asm;

    #[inline(always)]
    pub fn product(a: &[u64; 4], b: &[u64; 4]) -> [u64; 8] {
        let mut r = [0u64; 8];
        // The products of all of `a` with one limb of `b`, which come on top of what is there.
        macro_rules! row {
            ($b:literal $r0:literal $r1:literal $r2:literal $r3:literal $r4:literal) => {
                concat!(
                    "mul {l0}, {a0}, ", $b, "\n mul {l1}, {a1}, ", $b, "\n",
                    "mul {l2}, {a2}, ", $b, "\n mul {l3}, {a3}, ", $b, "\n",
                    "adds ", $r0, ", ", $r0, ", {l0}\n adcs ", $r1, ", ", $r1, ", {l1}\n",
                    "adcs ", $r2, ", ", $r2, ", {l2}\n adcs ", $r3, ", ", $r3, ", {l3}\n",
                    "adc ", $r4, ", xzr, xzr\n",
                    "umulh {l0}, {a0}, ", $b, "\n umulh {l1}, {a1}, ", $b, "\n",
                    "umulh {l2}, {a2}, ", $b, "\n umulh {l3}, {a3}, ", $b, "\n",
                    "adds ", $r1, ", ", $r1, ", {l0}\n adcs ", $r2, ", ", $r2, ", {l1}\n",
                    "adcs ", $r3, ", ", $r3, ", {l2}\n adc ", $r4, ", ", $r4, ", {l3}\n",
                )
            };
        }
        // SAFETY: the instructions read and write nothing but these registers and the flags.
        unsafe {
            asm!(
                "mul {r0}, {a0}, {b0}",
                "mul {r1}, {a1}, {b0}",
                "mul {r2}, {a2}, {b0}",
                "mul {r3}, {a3}, {b0}",
                "umulh {l0}, {a0}, {b0}",
                "umulh {l1}, {a1}, {b0}",
                "umulh {l2}, {a2}, {b0}",
                "umulh {r4}, {a3}, {b0}",
                "adds {r1}, {r1}, {l0}",
                "adcs {r2}, {r2}, {l1}",
                "adcs {r3}, {r3}, {l2}",
                "adc {r4}, {r4}, xzr",
                row!("{b1}" "{r1}" "{r2}" "{r3}" "{r4}" "{r5}"),
                row!("{b2}" "{r2}" "{r3}" "{r4}" "{r5}" "{r6}"),
                row!("{b3}" "{r3}" "{r4}" "{r5}" "{r6}" "{r7}"),
                a0 = in(reg) a[0], a1 = in(reg) a[1], a2 = in(reg) a[2], a3 = in(reg) a[3],
                b0 = in(reg) b[0], b1 = in(reg) b[1], b2 = in(reg) b[2], b3 = in(reg) b[3],
                r0 = out(reg) r[0], r1 = out(reg) r[1], r2 = out(reg) r[2], r3 = out(reg) r[3],
                r4 = out(reg) r[4], r5 = out(reg) r[5], r6 = out(reg) r[6], r7 = out(reg) r[7],
                l0 = out(reg) _, l1 = out(reg) _, l2 = out(reg) _, l3 = out(reg) _,
                options(pure, nomem, nostack),
            );
        }
        r
    }

    #[inline(always)]
    pub fn square(a: &[u64; 4]) -> [u64; 8] {
        let mut r = [0u64; 8];
        // SAFETY: the instructions read and write nothing but these registers and the flags.
        unsafe {
            asm!(
                // The products of two different limbs.
                "mul {r1}, {a0}, {a1}",
                "mul {r2}, {a0}, {a2}",
                "mul {r3}, {a0}, {a3}",
                "umulh {l0}, {a0}, {a1}",
                "umulh {l1}, {a0}, {a2}",
                "umulh {r4}, {a0}, {a3}",
                "mul {l2}, {a1}, {a2}",
                "umulh {l3}, {a1}, {a2}",
                "mul {l4}, {a1}, {a3}",
                "umulh {r5}, {a1}, {a3}",
                "mul {l5}, {a2}, {a3}",
                "umulh {r6}, {a2}, {a3}",
                "adds {r2}, {r2}, {l0}",
                "adcs {r3}, {r3}, {l1}",
                "adc {r4}, {r4}, xzr",
                "adds {r3}, {r3}, {l2}",
                "adcs {r4}, {r4}, {l3}",
                "adc {r5}, {r5}, xzr",
                "adds {r4}, {r4}, {l4}",
                "adcs {r5}, {r5}, {l5}",
                "adc {r6}, {r6}, xzr",
                // Twice those, and the squares of the limbs.
                "mul {r0}, {a0}, {a0}",
                "umulh {l0}, {a0}, {a0}",
                "mul {l1}, {a1}, {a1}",
                "umulh {l2}, {a1}, {a1}",
                "mul {l3}, {a2}, {a2}",
                "umulh {l4}, {a2}, {a2}",
                "mul {l5}, {a3}, {a3}",
                "adds {r1}, {r1}, {r1}",
                "adcs {r2}, {r2}, {r2}",
                "adcs {r3}, {r3}, {r3}",
                "adcs {r4}, {r4}, {r4}",
                "adcs {r5}, {r5}, {r5}",
                "adcs {r6}, {r6}, {r6}",
                "umulh {r7}, {a3}, {a3}",
                "adc {r7}, {r7}, xzr",
                "adds {r1}, {r1}, {l0}",
                "adcs {r2}, {r2}, {l1}",
                "adcs {r3}, {r3}, {l2}",
                "adcs {r4}, {r4}, {l3}",
                "adcs {r5}, {r5}, {l4}",
                "adcs {r6}, {r6}, {l5}",
                "adc {r7}, {r7}, xzr",
                a0 = in(reg) a[0], a1 = in(reg) a[1], a2 = in(reg) a[2], a3 = in(reg) a[3],
                r0 = out(reg) r[0], r1 = out(reg) r[1], r2 = out(reg) r[2], r3 = out(reg) r[3],
                r4 = out(reg) r[4], r5 = out(reg) r[5], r6 = out(reg) r[6], r7 = out(reg) r[7],
                l0 = out(reg) _, l1 = out(reg) _, l2 = out(reg) _, l3 = out(reg) _,
                l4 = out(reg) _, l5 = out(reg) _,
                options(pure, nomem, nostack),
            );
        }
        r
    }

    #[inline(always)]
    pub fn lowered(t: &[u64; 8], m: &[u64; 4], factor: u64) -> [u64; 4] {
        let [mut t0, mut t1, mut t2, mut t3, t4, t5, t6, t7] = *t;
        // Add the multiple of m that clears the lowest limb, which the carry of that sum stands for,
        // and leave that limb out. What remains is still below 2^256.
        macro_rules! round {
            ($t0:literal $t1:literal $t2:literal $t3:literal) => {
                concat!(
                    "mul {q}, ", $t0, ", {f}\n",
                    "mul {l1}, {q}, {m1}\n mul {l2}, {q}, {m2}\n mul {l3}, {q}, {m3}\n",
                    "cmp ", $t0, ", #1\n",
                    "umulh {l0}, {q}, {m0}\n",
                    "adcs ", $t1, ", ", $t1, ", {l1}\n adcs ", $t2, ", ", $t2, ", {l2}\n",
                    "adcs ", $t3, ", ", $t3, ", {l3}\n",
                    "umulh {l1}, {q}, {m1}\n umulh {l2}, {q}, {m2}\n umulh {l3}, {q}, {m3}\n",
                    "adc ", $t0, ", xzr, xzr\n",
                    "adds ", $t1, ", ", $t1, ", {l0}\n adcs ", $t2, ", ", $t2, ", {l1}\n",
                    "adcs ", $t3, ", ", $t3, ", {l2}\n adc ", $t0, ", ", $t0, ", {l3}\n",
                )
            };
        }
        // SAFETY: the instructions read and write nothing but these registers and the flags.
        unsafe {
            asm!(
                round!("{t0}" "{t1}" "{t2}" "{t3}"),
                round!("{t1}" "{t2}" "{t3}" "{t0}"),
                round!("{t2}" "{t3}" "{t0}" "{t1}"),
                round!("{t3}" "{t0}" "{t1}" "{t2}"),
                "adds {t0}, {t0}, {t4}",
                "adcs {t1}, {t1}, {t5}",
                "adcs {t2}, {t2}, {t6}",
                "adcs {t3}, {t3}, {t7}",
                "adc {q}, xzr, xzr",
                // Less the modulus, unless that is below zero.
                "subs {l0}, {t0}, {m0}",
                "sbcs {l1}, {t1}, {m1}",
                "sbcs {l2}, {t2}, {m2}",
                "sbcs {l3}, {t3}, {m3}",
                "sbcs {q}, {q}, xzr",
                "csel {t0}, {l0}, {t0}, cs",
                "csel {t1}, {l1}, {t1}, cs",
                "csel {t2}, {l2}, {t2}, cs",
                "csel {t3}, {l3}, {t3}, cs",
                t0 = inout(reg) t0, t1 = inout(reg) t1, t2 = inout(reg) t2, t3 = inout(reg) t3,
                t4 = in(reg) t4, t5 = in(reg) t5, t6 = in(reg) t6, t7 = in(reg) t7,
                m0 = in(reg) m[0], m1 = in(reg) m[1], m2 = in(reg) m[2], m3 = in(reg) m[3],
                f = in(reg) factor, q = out(reg) _,
                l0 = out(reg) _, l1 = out(reg) _, l2 = out(reg) _, l3 = out(reg) _,
                options(pure, nomem, nostack),
            );
        }
        [t0, t1, t2, t3]
    }

    #[inline(always)]
    pub fn lowered_p256(t: &[u64; 8]) -> [u64; 4] {
        let [mut t0, mut t1, mut t2, mut t3, t4, t5, t6, t7] = *t;
        macro_rules! round {
            ($t0:literal $t1:literal $t2:literal $t3:literal) => {
                concat!(
                    "lsl {l0}, ", $t0, ", #32\n lsr {l1}, ", $t0, ", #32\n",
                    "subs {l2}, ", $t0, ", {l0}\n sbc {l3}, ", $t0, ", {l1}\n",
                    "adds ", $t1, ", ", $t1, ", {l0}\n adcs ", $t2, ", ", $t2, ", {l1}\n",
                    "adcs ", $t3, ", ", $t3, ", {l2}\n adc ", $t0, ", {l3}, xzr\n",
                )
            };
        }
        // SAFETY: the instructions read and write nothing but these registers and the flags.
        unsafe {
            asm!(
                round!("{t0}" "{t1}" "{t2}" "{t3}"),
                round!("{t1}" "{t2}" "{t3}" "{t0}"),
                round!("{t2}" "{t3}" "{t0}" "{t1}"),
                round!("{t3}" "{t0}" "{t1}" "{t2}"),
                "adds {t0}, {t0}, {t4}",
                "adcs {t1}, {t1}, {t5}",
                "adcs {t2}, {t2}, {t6}",
                "adcs {t3}, {t3}, {t7}",
                "adc {q}, xzr, xzr",
                "subs {l0}, {t0}, {m0}",
                "sbcs {l1}, {t1}, {m1}",
                "sbcs {l2}, {t2}, xzr",
                "sbcs {l3}, {t3}, {m3}",
                "sbcs {q}, {q}, xzr",
                "csel {t0}, {l0}, {t0}, cs",
                "csel {t1}, {l1}, {t1}, cs",
                "csel {t2}, {l2}, {t2}, cs",
                "csel {t3}, {l3}, {t3}, cs",
                t0 = inout(reg) t0, t1 = inout(reg) t1, t2 = inout(reg) t2, t3 = inout(reg) t3,
                t4 = in(reg) t4, t5 = in(reg) t5, t6 = in(reg) t6, t7 = in(reg) t7,
                m0 = in(reg) u64::MAX, m1 = in(reg) u64::MAX >> 32, m3 = in(reg) 0xffff_ffff_0000_0001u64,
                q = out(reg) _,
                l0 = out(reg) _, l1 = out(reg) _, l2 = out(reg) _, l3 = out(reg) _,
                options(pure, nomem, nostack),
            );
        }
        [t0, t1, t2, t3]
    }

    #[inline(always)]
    pub fn low_product(a: &[u64; 4], b: &[u64; 4]) -> [u64; 4] {
        let mut r = [0u64; 4];
        // SAFETY: the instructions read and write nothing but these registers and the flags.
        unsafe {
            asm!(
                "mul {r0}, {a0}, {b0}",
                "umulh {r1}, {a0}, {b0}",
                "mul {l0}, {a1}, {b0}",
                "umulh {r2}, {a1}, {b0}",
                "mul {l1}, {a2}, {b0}",
                "umulh {r3}, {a2}, {b0}",
                "adds {r1}, {r1}, {l0}",
                "mul {l2}, {a0}, {b1}",
                "adcs {r2}, {r2}, {l1}",
                "umulh {l0}, {a0}, {b1}",
                "madd {r3}, {a3}, {b0}, {r3}",
                "adc {r3}, {r3}, xzr",
                "mul {l1}, {a1}, {b1}",
                "umulh {l3}, {a1}, {b1}",
                "adds {r1}, {r1}, {l2}",
                "adcs {r2}, {r2}, {l0}",
                "adc {r3}, {r3}, {l3}",
                "mul {l2}, {a0}, {b2}",
                "umulh {l0}, {a0}, {b2}",
                "adds {r2}, {r2}, {l1}",
                "madd {l0}, {a2}, {b1}, {l0}",
                "adc {r3}, {r3}, {l0}",
                "madd {l3}, {a1}, {b2}, xzr",
                "adds {r2}, {r2}, {l2}",
                "madd {l3}, {a0}, {b3}, {l3}",
                "adc {r3}, {r3}, {l3}",
                a0 = in(reg) a[0], a1 = in(reg) a[1], a2 = in(reg) a[2], a3 = in(reg) a[3],
                b0 = in(reg) b[0], b1 = in(reg) b[1], b2 = in(reg) b[2], b3 = in(reg) b[3],
                r0 = out(reg) r[0], r1 = out(reg) r[1], r2 = out(reg) r[2], r3 = out(reg) r[3],
                l0 = out(reg) _, l1 = out(reg) _, l2 = out(reg) _, l3 = out(reg) _,
                options(pure, nomem, nostack),
            );
        }
        r
    }

    #[inline(always)]
    pub fn lowered_p384(t: &[u64; 12]) -> [u64; 6] {
        let [mut t0, mut t1, mut t2, mut t3, mut t4, mut t5, ..] = *t;
        // The multiple q of the modulus clears the lowest limb: q is that times 2^32 + 1. It is
        // q * 2^384 less q * (2^128 + 2^96 - 2^32 + 1), and the limbs of the latter above the
        // lowest one are v.
        macro_rules! round {
            ($t0:literal $t1:literal $t2:literal $t3:literal $t4:literal $t5:literal) => {
                concat!(
                    "add {q}, ", $t0, ", ", $t0, ", lsl #32\n",
                    "lsr {v1}, {q}, #32\n lsl {v0}, {q}, #32\n",
                    "cmp {v0}, {q}\n sbc {h}, {v1}, xzr\n",
                    "cmp ", $t0, ", #1\n adc {h}, {h}, xzr\n",
                    "adds {v1}, {v1}, {q}\n adc {v2}, xzr, xzr\n",
                    "subs {v0}, {v0}, {h}\n sbcs {v1}, {v1}, xzr\n sbc {v2}, {v2}, xzr\n",
                    "subs ", $t1, ", ", $t1, ", {v0}\n sbcs ", $t2, ", ", $t2, ", {v1}\n",
                    "sbcs ", $t3, ", ", $t3, ", {v2}\n sbcs ", $t4, ", ", $t4, ", xzr\n",
                    "sbcs ", $t5, ", ", $t5, ", xzr\n sbc ", $t0, ", {q}, xzr\n",
                )
            };
        }
        // SAFETY: the instructions read and write nothing but these registers and the flags.
        unsafe {
            asm!(
                round!("{t0}" "{t1}" "{t2}" "{t3}" "{t4}" "{t5}"),
                round!("{t1}" "{t2}" "{t3}" "{t4}" "{t5}" "{t0}"),
                round!("{t2}" "{t3}" "{t4}" "{t5}" "{t0}" "{t1}"),
                round!("{t3}" "{t4}" "{t5}" "{t0}" "{t1}" "{t2}"),
                round!("{t4}" "{t5}" "{t0}" "{t1}" "{t2}" "{t3}"),
                round!("{t5}" "{t0}" "{t1}" "{t2}" "{t3}" "{t4}"),
                "adds {t0}, {t0}, {t6}",
                "adcs {t1}, {t1}, {t7}",
                "adcs {t2}, {t2}, {t8}",
                "adcs {t3}, {t3}, {t9}",
                "adcs {t4}, {t4}, {t10}",
                "adcs {t5}, {t5}, {t11}",
                "adc {q}, xzr, xzr",
                // Less the modulus, unless that is below zero. Its limbs are 2^32 - 1, and all
                // the ones above that but 32 and one.
                "mov {l3}, #0xffffffff",
                "subs {v0}, {t0}, {l3}",
                "mvn {l3}, {l3}",
                "sbcs {v1}, {t1}, {l3}",
                "mov {l3}, #-2",
                "sbcs {v2}, {t2}, {l3}",
                "mov {l3}, #-1",
                "sbcs {h}, {t3}, {l3}",
                "sbcs {l4}, {t4}, {l3}",
                "sbcs {l3}, {t5}, {l3}",
                "sbcs {q}, {q}, xzr",
                "csel {t0}, {v0}, {t0}, cs",
                "csel {t1}, {v1}, {t1}, cs",
                "csel {t2}, {v2}, {t2}, cs",
                "csel {t3}, {h}, {t3}, cs",
                "csel {t4}, {l4}, {t4}, cs",
                "csel {t5}, {l3}, {t5}, cs",
                t0 = inout(reg) t0, t1 = inout(reg) t1, t2 = inout(reg) t2, t3 = inout(reg) t3,
                t4 = inout(reg) t4, t5 = inout(reg) t5,
                t6 = in(reg) t[6], t7 = in(reg) t[7], t8 = in(reg) t[8], t9 = in(reg) t[9],
                t10 = in(reg) t[10], t11 = in(reg) t[11],
                q = out(reg) _, h = out(reg) _, v0 = out(reg) _, v1 = out(reg) _,
                v2 = out(reg) _, l3 = out(reg) _, l4 = out(reg) _,
                options(pure, nomem, nostack),
            );
        }
        [t0, t1, t2, t3, t4, t5]
    }
}

#[cfg(any(test, not(target_arch = "aarch64")))]
mod in_rust {
    /// a + b * c + d, the lower half first. It fits.
    fn step(a: u64, b: u64, c: u64, d: u64) -> (u64, u64) {
        let sum = (u128::from(b) * u128::from(c))
            .wrapping_add(u128::from(a))
            .wrapping_add(u128::from(d));
        (sum as u64, (sum >> 64) as u64)
    }
    #[inline(always)]
    pub fn product(a: &[u64; 4], b: &[u64; 4]) -> [u64; 8] {
        let mut out = [0; 8];
        for i in 0..4 {
            let mut carry = 0;
            for j in 0..4 {
                (out[i + j], carry) = step(out[i + j], a[j], b[i], carry);
            }
            out[i + 4] = carry;
        }
        out
    }
    #[inline(always)]
    pub fn square(a: &[u64; 4]) -> [u64; 8] {
        // The products of two different limbs, once.
        let mut out = [0; 8];
        for i in 0..4 {
            let mut carry = 0;
            for j in i + 1..4 {
                (out[i + j], carry) = step(out[i + j], a[i], a[j], carry);
            }
            out[i + 4] = carry;
        }
        // Twice that, and the squares of the limbs.
        let (mut bit, mut carry) = (0, 0u128);
        for i in 0..4 {
            let square = u128::from(a[i]) * u128::from(a[i]);
            for (at, part) in [(2 * i, square as u64), (2 * i + 1, (square >> 64) as u64)] {
                let twice = out[at] << 1 | bit;
                bit = out[at] >> 63;
                let sum = u128::from(twice)
                    .wrapping_add(u128::from(part))
                    .wrapping_add(carry);
                out[at] = sum as u64;
                carry = sum >> 64;
            }
        }
        out
    }
    /// The lower half of a number and what is above it, less the modulus unless that is negative.
    fn reduced<const N: usize>(low: [u64; N], top: u64, m: &[u64; N]) -> [u64; N] {
        let mut less = [0; N];
        let mut borrow = 0;
        for i in 0..N {
            let own = u128::from(low[i])
                .wrapping_sub(u128::from(m[i]))
                .wrapping_sub(u128::from(borrow));
            (less[i], borrow) = (own as u64, (own >> 64) as u64 & 1);
        }
        // Opaque, so that no branch comes of it.
        let mask = std::hint::black_box((borrow & (top ^ 1)).wrapping_neg());
        std::array::from_fn(|i| less[i] ^ (less[i] ^ low[i]) & mask)
    }
    #[inline(always)]
    pub fn lowered(t: &[u64; 8], m: &[u64; 4], factor: u64) -> [u64; 4] {
        let mut t = *t;
        let mut top = 0;
        for i in 0..4 {
            let q = t[i].wrapping_mul(factor);
            let mut carry = 0;
            for j in 0..4 {
                (t[i + j], carry) = step(t[i + j], q, m[j], carry);
            }
            (t[i + 4], top) = step(t[i + 4], 1, carry, top);
        }
        reduced([t[4], t[5], t[6], t[7]], top, m)
    }
    #[inline(always)]
    pub fn lowered_p256(t: &[u64; 8]) -> [u64; 4] {
        const TOP: u64 = 0xffff_ffff_0000_0001;
        let mut own = [t[0], t[1], t[2], t[3]];
        let mut carry = 0;
        let add = |a: u64, b: u64, c: u64| {
            let sum = u128::from(a)
                .wrapping_add(u128::from(b))
                .wrapping_add(u128::from(c));
            (sum as u64, (sum >> 64) as u64)
        };
        for next in &t[4..] {
            let q = own[0];
            let top = u128::from(q) * u128::from(TOP);
            let c;
            (own[0], c) = add(own[1], q << 32, 0);
            let (word, c) = add(own[2], q >> 32, c);
            own[1] = word;
            let (word, c) = add(own[3], top as u64, c);
            own[2] = word;
            // The upper half is below 2^64 - 1, so it takes the carry in.
            (own[3], carry) = add(*next, ((top >> 64) as u64).wrapping_add(c), carry);
        }
        reduced(own, carry, &[u64::MAX, u64::MAX >> 32, 0, TOP])
    }
    #[inline(always)]
    pub fn low_product(a: &[u64; 4], b: &[u64; 4]) -> [u64; 4] {
        let mut out = [0; 4];
        for i in 0..4 {
            let mut carry = 0;
            for j in 0..4 - i {
                (out[i + j], carry) = step(out[i + j], a[j], b[i], carry);
            }
        }
        out
    }
    #[inline(always)]
    pub fn lowered_p384(t: &[u64; 12]) -> [u64; 6] {
        const M: [u64; 6] = [u64::MAX >> 32, u64::MAX << 32, u64::MAX - 1, u64::MAX, u64::MAX, u64::MAX];
        let mut t = *t;
        let mut top = 0;
        for i in 0..6 {
            let q = t[i].wrapping_add(t[i] << 32);
            let mut carry = 0;
            for j in 0..6 {
                (t[i + j], carry) = step(t[i + j], q, M[j], carry);
            }
            (t[i + 6], top) = step(t[i + 6], 1, carry, top);
        }
        reduced(std::array::from_fn(|i| t[i + 6]), top, &M)
    }
}

#[test]
fn both_ways_agree() {
    let mut seed = 1u64;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        // Runs of ones take carries the farthest.
        [seed, u64::MAX, 0][(seed >> 60) as usize % 3]
    };
    const P256: [u64; 4] = [u64::MAX, u64::MAX >> 32, 0, 0xffff_ffff_0000_0001];
    for _ in 0..5000 {
        let mut m = [(); 4].map(|()| next());
        m[0] |= 1;
        let factor = (0..6)
            .fold(1u64, |own, _| own.wrapping_mul(2u64.wrapping_sub(m[0].wrapping_mul(own))))
            .wrapping_neg();
        // A number below 2^256 times one below the modulus is below what goes in.
        let [a, b] = [(); 2].map(|()| [(); 4].map(|()| next()));
        assert_eq!(product(&a, &b), in_rust::product(&a, &b));
        assert_eq!(square(&a), in_rust::square(&a));
        assert_eq!(square(&a), product(&a, &a));
        assert_eq!(low_product(&a, &b), product(&a, &b)[..4]);
        assert_eq!(in_rust::low_product(&a, &b), product(&a, &b)[..4]);
        // The highest limb is far enough below that of the modulus.
        let mut t = [(); 12].map(|()| next());
        t[11] = t[11].min(u64::MAX - 1);
        assert_eq!(lowered_p384(&t), in_rust::lowered_p384(&t));
        for (m, factor) in [(m, factor), (P256, 1)] {
            let b = lowered(&in_rust::product(&a, &[1, 0, 0, 0]), &m, factor);
            let t = product(&a, &b);
            let own = lowered(&t, &m, factor);
            assert_eq!(own, in_rust::lowered(&t, &m, factor));
            if m == P256 {
                assert_eq!(own, lowered_p256(&t));
                assert_eq!(own, in_rust::lowered_p256(&t));
            }
        }
    }
}
