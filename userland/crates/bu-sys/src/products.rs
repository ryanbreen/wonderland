//! Products of long numbers, which are limbs of 64 bits with the lowest first.
//!
//! Four limbs of one factor at a time go over the other one. Each step has two sums with their
//! own carries, the low halves of its products and the high ones. The compiler keeps no carry in
//! the flags from one limb to the next, and takes about one and a half times as long.

/// Add `b` times `m` to `a`, which has as many limbs as `b`, and give the four limbs above them.
pub fn add_four_products(a: &mut [u64], b: &[u64], m: &[u64; 4]) -> [u64; 4] {
    assert!(a.len() == b.len());
    if b.is_empty() {
        return [0; 4];
    }
    #[cfg(target_arch = "x86_64")]
    if crate::newer::is_newer() && std::arch::is_x86_feature_detected!("adx") {
        let [mut t0, mut t1, mut t2, mut t3] = [0u64; 4];
        // SAFETY: the processor has the instructions, by the test above. The index goes from minus
        // the length to zero, and is added to the ends of both slices, which are of the same
        // length and not empty: each step reads one limb of either and writes one of `a`. `m`
        // has the four limbs that are read there.
        unsafe {
            std::arch::asm!(
                "2:
                 mov rdx, [{b} + 8*{i}]
                 xor {zero:e}, {zero:e}
                 mulx {h0}, {low}, [{m}]
                 adcx {low}, {t0}
                 adox {low}, [{a} + 8*{i}]
                 mov [{a} + 8*{i}], {low}
                 mulx {h1}, {t0}, [{m} + 8]
                 adcx {t0}, {t1}
                 adox {t0}, {h0}
                 mulx {h0}, {t1}, [{m} + 16]
                 adcx {t1}, {t2}
                 adox {t1}, {h1}
                 mulx {h1}, {t2}, [{m} + 24]
                 adcx {t2}, {t3}
                 adox {t2}, {h0}
                 mov {t3:e}, 0
                 adcx {t3}, {h1}
                 adox {t3}, {zero}
                 inc {i}
                 jnz 2b",
                a = in(reg) a.as_mut_ptr_range().end,
                b = in(reg) b.as_ptr_range().end,
                m = in(reg) m.as_ptr(),
                i = inout(reg) (b.len() as u64).wrapping_neg() => _,
                t0 = inout(reg) t0, t1 = inout(reg) t1, t2 = inout(reg) t2, t3 = inout(reg) t3,
                low = out(reg) _, h0 = out(reg) _, h1 = out(reg) _, zero = out(reg) _,
                out("rdx") _,
                options(nostack)
            );
        }
        return [t0, t1, t2, t3];
    }
    #[cfg(target_arch = "aarch64")]
    {
        let [mut t0, mut t1, mut t2, mut t3] = [0u64; 4];
        let [m0, m1, m2, m3] = *m;
        // SAFETY: each step reads one limb of `b` and one of `a`, writes that one, and goes to the
        // next. Both have as many as the count that is taken down to zero, and not none.
        unsafe {
            std::arch::asm!(
                "2:
                 ldr {y}, [{b}], #8
                 ldr {x}, [{a}]
                 mul {l0}, {y}, {m0}
                 mul {l1}, {y}, {m1}
                 mul {l2}, {y}, {m2}
                 mul {l3}, {y}, {m3}
                 umulh {h0}, {y}, {m0}
                 umulh {h1}, {y}, {m1}
                 umulh {h2}, {y}, {m2}
                 umulh {h3}, {y}, {m3}
                 adds {l0}, {l0}, {t0}
                 adcs {l1}, {l1}, {t1}
                 adcs {l2}, {l2}, {t2}
                 adcs {l3}, {l3}, {t3}
                 adc {h3}, {h3}, xzr
                 adds {l0}, {l0}, {x}
                 adcs {t0}, {l1}, {h0}
                 adcs {t1}, {l2}, {h1}
                 adcs {t2}, {l3}, {h2}
                 adc {t3}, {h3}, xzr
                 str {l0}, [{a}], #8
                 sub {n}, {n}, #1
                 cbnz {n}, 2b",
                a = inout(reg) a.as_mut_ptr() => _,
                b = inout(reg) b.as_ptr() => _,
                n = inout(reg) b.len() => _,
                m0 = in(reg) m0, m1 = in(reg) m1, m2 = in(reg) m2, m3 = in(reg) m3,
                t0 = inout(reg) t0, t1 = inout(reg) t1, t2 = inout(reg) t2, t3 = inout(reg) t3,
                l0 = out(reg) _, l1 = out(reg) _, l2 = out(reg) _, l3 = out(reg) _,
                h0 = out(reg) _, h1 = out(reg) _, h2 = out(reg) _, h3 = out(reg) _,
                x = out(reg) _, y = out(reg) _,
                options(nostack)
            );
        }
        return [t0, t1, t2, t3];
    }
    #[allow(unreachable_code)]
    in_rust(a, b, m)
}

/// The same for the processors without the instructions.
fn in_rust(a: &mut [u64], b: &[u64], m: &[u64; 4]) -> [u64; 4] {
    // A product of two limbs leaves room for two more.
    let step = |x: u64, y: u64, sum: u64, carry: u64| {
        let sum = (u128::from(x) * u128::from(y))
            .wrapping_add(u128::from(sum))
            .wrapping_add(u128::from(carry));
        (sum as u64, (sum >> 64) as u64)
    };
    let mut kept = [0; 4];
    for (x, &y) in a.iter_mut().zip(b) {
        let mut carry;
        (*x, carry) = step(y, m[0], *x, kept[0]);
        (kept[0], carry) = step(y, m[1], kept[1], carry);
        (kept[1], carry) = step(y, m[2], kept[2], carry);
        (kept[2], kept[3]) = step(y, m[3], kept[3], carry);
    }
    kept
}

#[test]
fn the_loops_agree() {
    let mut seed = 1u64;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        // Runs of ones take carries the farthest.
        [seed, u64::MAX, 0][(seed >> 60) as usize % 3]
    };
    for len in (0..20).chain([63, 100]) {
        for _ in 0..20 {
            let b: Vec<u64> = (0..len).map(|_| next()).collect();
            let mut a: Vec<u64> = (0..len).map(|_| next()).collect();
            let m = [next(), next(), next(), next()];
            let mut other = a.clone();
            let above = add_four_products(&mut a, &b, &m);
            assert_eq!(above, in_rust(&mut other, &b, &m), "{len}");
            assert_eq!(a, other, "{len}");
        }
        let (mut a, all) = (vec![u64::MAX; len], [u64::MAX; 4]);
        let mut other = a.clone();
        let above = add_four_products(&mut a, &vec![u64::MAX; len], &all);
        assert_eq!(above, in_rust(&mut other, &vec![u64::MAX; len], &all));
        assert_eq!(a, other);
    }
}
