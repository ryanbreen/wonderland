//! Products of long numbers, which are limbs of 64 bits with the lowest first.
//!
//! Four limbs of one factor at a time go over the other one. Each step has two sums with their
//! own carries, the low halves of its products and the high ones. The compiler keeps no carry in
//! the flags from one limb to the next, and takes about one and a half times as long.
//!
//! An x86-64 processor with room for it takes eight limbs at a time where the length allows that,
//! as it does for RSA. The eight products of a row then need no limb of the sum from memory but
//! one.

/// Add `b` times `m` to `a`, which has four limbs more than `b`, and a carry of zero or one to the
/// four of them. What is left over is such a carry.
#[inline(always)]
pub fn add_rows(a: &mut [u64], b: &[u64], m: &[u64; 4], carry: u64) -> u64 {
    assert!(a.len() == b.len() + 4);
    #[cfg(target_arch = "aarch64")]
    if !b.is_empty() {
        return machine::add_rows(a, b, m, carry);
    }
    let (row, above) = a.split_at_mut(b.len());
    let more = add_four_products(row, b, m);
    above
        .iter_mut()
        .zip(more)
        .fold(carry, |carry, (own, more)| {
            let (sum, one) = own.overflowing_add(more);
            let (sum, two) = sum.overflowing_add(carry);
            *own = sum;
            u64::from(one | two)
        })
}

/// Add `b` times `m` to `a`, which has as many limbs as `b`, and give the four limbs above them.
fn add_four_products(a: &mut [u64], b: &[u64], m: &[u64; 4]) -> [u64; 4] {
    assert!(a.len() == b.len());
    if b.is_empty() {
        return [0; 4];
    }
    #[cfg(target_arch = "x86_64")]
    if crate::four::is_quick() {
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
    in_rust(a, b, m)
}

/// The product of `a` and `b`, eight limbs at a time, if the processor and both lengths allow for
/// that. `out` has as many limbs as both, which are zero.
#[inline(always)]
pub fn in_eights(out: &mut [u64], a: &[u64], b: &[u64]) -> bool {
    assert!(out.len() == a.len() + b.len());
    #[cfg(target_arch = "x86_64")]
    if let (true, (a @ [_, ..], []), (b, [])) =
        (crate::four::is_quick(), a.as_chunks(), b.as_chunks())
    {
        for (i, m) in (0..).step_by(8).zip(b) {
            machine::add_eights(&mut out[i..i + 8 * a.len() + 8], a, Ok(m), 0);
        }
        return true;
    }
    false
}

/// Add such multiples of the odd number `m` to `a`, which has twice as many limbs, that its lower
/// half is zero, and give the carry above it. The factor is -1/m modulo 2^64. The lower half is not
/// written as zeros. This too is for eight limbs at a time, or nothing happens.
#[inline(always)]
pub fn clear_eights(a: &mut [u64], m: &[u64], factor: u64) -> Option<u64> {
    assert!(a.len() == 2 * m.len());
    #[cfg(target_arch = "x86_64")]
    if let (true, (m @ [_, ..], [])) = (crate::four::is_quick(), m.as_chunks()) {
        let mut top = 0;
        for i in (0..8 * m.len()).step_by(8) {
            top = machine::add_eights(&mut a[i..i + 8 * m.len() + 8], m, Err(factor), top);
        }
        return Some(top);
    }
    let _ = (a, m, factor);
    None
}

/// The square of `a`. `out` has twice as many limbs, which are zero.
#[inline(always)]
pub fn square(out: &mut [u64], a: &[u64]) {
    assert!(out.len() == 2 * a.len());
    #[cfg(target_arch = "x86_64")]
    if let (true, (eights @ [_, ..], [])) = (crate::four::is_quick(), a.as_chunks()) {
        for (m, out) in eights.iter().zip(out.as_chunks_mut().0) {
            machine::between_eight(m, out);
        }
        let mut carry = 0;
        for (i, m) in eights.iter().enumerate().take(eights.len() - 1) {
            let out = &mut out[16 * i + 8..8 * (i + eights.len()) + 8];
            carry = machine::add_eights(out, &eights[i + 1..], Ok(m), carry);
        }
        for own in &mut out[2 * a.len() - 8..] {
            let (sum, over) = own.overflowing_add(carry);
            (*own, carry) = (sum, over.into());
        }
        return machine::double_and_add_squares(out, a);
    }
    let fours = a.as_chunks::<4>().0;
    // The products of limbs in two different fours.
    let mut carry = 0;
    for (i, m) in (0..).step_by(4).zip(fours) {
        let b = &a[i + 4..];
        if !b.is_empty() {
            carry = add_rows(&mut out[2 * i + 4..2 * i + 8 + b.len()], b, m, carry);
        }
    }
    // All of those count twice, and then come the squares.
    let (mut bit, mut carry) = (0, 0);
    for (own, part) in out.chunks_mut(8).zip(a.chunks(4)) {
        let m = std::array::from_fn(|i| part.get(i).map_or(0, |limb| *limb));
        for word in &mut *own {
            (*word, bit) = (*word << 1 | bit, *word >> 63);
        }
        for (own, square) in own.iter_mut().zip(crate::four::square(&m)) {
            let (sum, one) = own.overflowing_add(square);
            let (sum, two) = sum.overflowing_add(carry);
            *own = sum;
            carry = u64::from(one | two);
        }
    }
}

/// Three steps with a carry from one limb to the next, for two numbers of the same length: the sum
/// goes to `out`, or the difference, or only what is left over is of interest. That is one or zero.
#[derive(Clone, Copy)]
pub enum Chain {
    Add,
    Subtract,
    Compare,
}
#[inline(always)]
pub fn chain(kind: Chain, out: &mut [u64], a: &[u64], b: &[u64]) -> u64 {
    assert!(a.len() == b.len() && (out.len() == a.len() || matches!(kind, Chain::Compare)));
    #[cfg(target_arch = "x86_64")]
    if !cfg!(miri) && a.len() % 4 == 0 && !a.is_empty() {
        return machine::chain(kind, out, a, b);
    }
    let mut carry = false;
    for (i, (a, b)) in a.iter().zip(b).enumerate() {
        let (sum, one, two);
        if let Chain::Add = kind {
            (sum, one) = a.overflowing_add(*b);
            (out[i], two) = sum.overflowing_add(carry.into());
        } else {
            (sum, one) = a.overflowing_sub(*b);
            let (less, other) = sum.overflowing_sub(carry.into());
            two = other;
            if let Chain::Subtract = kind {
                out[i] = less;
            }
        }
        carry = one | two;
    }
    carry.into()
}

#[cfg(target_arch = "aarch64")]
mod machine {
    use std::arch::asm;

    #[inline(always)]
    pub fn add_rows(a: &mut [u64], b: &[u64], m: &[u64; 4], carry: u64) -> u64 {
        assert!(!b.is_empty() && a.len() == b.len() + 4);
        let [m0, m1, m2, m3] = *m;
        let over;
        // SAFETY: each step reads one limb of b and one of a, writes that one, and goes to the
        // next. There are as many steps as b has limbs, and not none. a has four limbs more, which
        // are read and written at the end.
        unsafe {
            asm!(
                "2:",
                "ldr {y}, [{b}], #8",
                "ldr {x}, [{a}]",
                "mul {l0}, {y}, {m0}",
                "mul {l1}, {y}, {m1}",
                "mul {l2}, {y}, {m2}",
                "mul {l3}, {y}, {m3}",
                "umulh {h0}, {y}, {m0}",
                "umulh {h1}, {y}, {m1}",
                "umulh {h2}, {y}, {m2}",
                "umulh {h3}, {y}, {m3}",
                "adds {l0}, {l0}, {t0}",
                "adcs {l1}, {l1}, {t1}",
                "adcs {l2}, {l2}, {t2}",
                "adcs {l3}, {l3}, {t3}",
                "adc {h3}, {h3}, xzr",
                "adds {l0}, {l0}, {x}",
                "adcs {t0}, {l1}, {h0}",
                "adcs {t1}, {l2}, {h1}",
                "adcs {t2}, {l3}, {h2}",
                "adc {t3}, {h3}, xzr",
                "str {l0}, [{a}], #8",
                "sub {n}, {n}, #1",
                "cbnz {n}, 2b",
                "ldp {l0}, {l1}, [{a}]",
                "ldp {l2}, {l3}, [{a}, #16]",
                // The carry is zero or one, and only one is not below one.
                "cmp {carry}, #1",
                "adcs {l0}, {l0}, {t0}",
                "adcs {l1}, {l1}, {t1}",
                "adcs {l2}, {l2}, {t2}",
                "adcs {l3}, {l3}, {t3}",
                "cset {n}, cs",
                "stp {l0}, {l1}, [{a}]",
                "stp {l2}, {l3}, [{a}, #16]",
                a = inout(reg) a.as_mut_ptr() => _,
                b = inout(reg) b.as_ptr() => _,
                n = inout(reg) b.len() as u64 => over,
                carry = in(reg) carry,
                m0 = in(reg) m0, m1 = in(reg) m1, m2 = in(reg) m2, m3 = in(reg) m3,
                t0 = inout(reg) 0u64 => _, t1 = inout(reg) 0u64 => _,
                t2 = inout(reg) 0u64 => _, t3 = inout(reg) 0u64 => _,
                l0 = out(reg) _, l1 = out(reg) _, l2 = out(reg) _, l3 = out(reg) _,
                h0 = out(reg) _, h1 = out(reg) _, h2 = out(reg) _, h3 = out(reg) _,
                x = out(reg) _, y = out(reg) _,
                options(nostack)
            );
        }
        over
    }
}

#[cfg(target_arch = "x86_64")]
mod machine {
    use super::Chain;
    use std::arch::asm;

    #[inline(always)]
    pub fn chain(kind: Chain, out: &mut [u64], a: &[u64], b: &[u64]) -> u64 {
        let mut carry = 0u64;
        macro_rules! limbs {
            ($step:literal $($store:literal)?) => {
                // SAFETY: each step reads four limbs of a and b, which have as many fours as there
                // are steps, and not none. It writes as many of out, which is as long, unless it
                // only compares. Neither lea nor dec changes the carry.
                unsafe {
                    asm!(
                        "xor {l0:e}, {l0:e}",
                        "2:",
                        "mov {l0}, [{a}]",
                        "mov {l1}, [{a} + 8]",
                        "mov {l2}, [{a} + 16]",
                        "mov {l3}, [{a} + 24]",
                        concat!($step, " {l0}, [{b}]"),
                        concat!($step, " {l1}, [{b} + 8]"),
                        concat!($step, " {l2}, [{b} + 16]"),
                        concat!($step, " {l3}, [{b} + 24]"),
                        $(
                            concat!($store, " [{out}], {l0}"),
                            concat!($store, " [{out} + 8], {l1}"),
                            concat!($store, " [{out} + 16], {l2}"),
                            concat!($store, " [{out} + 24], {l3}"),
                            "lea {out}, [{out} + 32]",
                        )?
                        "lea {a}, [{a} + 32]",
                        "lea {b}, [{b} + 32]",
                        "dec {n}",
                        "jnz 2b",
                        "adc {carry}, {carry}",
                        "/* {out} */",
                        out = inout(reg) out.as_mut_ptr() => _,
                        a = inout(reg) a.as_ptr() => _,
                        b = inout(reg) b.as_ptr() => _,
                        n = inout(reg) a.len() / 4 => _,
                        carry = inout(reg) carry,
                        l0 = out(reg) _, l1 = out(reg) _, l2 = out(reg) _, l3 = out(reg) _,
                        options(nostack)
                    );
                }
            };
        }
        match kind {
            Chain::Add => limbs!("adc" "mov"),
            Chain::Subtract => limbs!("sbb" "mov"),
            Chain::Compare => limbs!("sbb"),
        }
        carry
    }

    /// The start of a row of eight, which takes a limb of m and adds one of a, and that of one whose
    /// product clears the lowest limb of its own and takes the place of it.
    macro_rules! adding {
        ($at:literal $t0:literal $t8:literal) => {
            concat!(
                "mov rdx, [rsp + 8]\n mov rdx, [rdx + ",
                $at,
                "]\n",
                "xor ",
                $t8,
                ", ",
                $t8,
                "\n",
                "adox ",
                $t0,
                ", [rdi + ",
                $at,
                "]\n",
            )
        };
    }
    macro_rules! clearing {
        ($at:literal $t0:literal $t8:literal) => {
            concat!(
                "mov rdx, ",
                $t0,
                "\n imul rdx, [rsp + 16]\n",
                "xor ",
                $t8,
                ", ",
                $t8,
                "\n",
                "mov [rdi + ",
                $at,
                "], rdx\n",
            )
        };
    }
    macro_rules! row_of_eight {
        ($start:ident $at:literal $t0:literal $t1:literal $t2:literal $t3:literal $t4:literal
         $t5:literal $t6:literal $t7:literal $t8:literal $($store:literal)?) => {
            concat!(
                $start!($at $t0 $t8),
                "mulx rcx, rax, [rsi]\n adcx ", $t0, ", rax\n adox ", $t1, ", rcx\n",
                $($store, " [rdi + ", $at, "], ", $t0, "\n",)?
                "mulx rcx, rax, [rsi + 8]\n adcx ", $t1, ", rax\n adox ", $t2, ", rcx\n",
                "mulx rcx, rax, [rsi + 16]\n adcx ", $t2, ", rax\n adox ", $t3, ", rcx\n",
                "mulx rcx, rax, [rsi + 24]\n adcx ", $t3, ", rax\n adox ", $t4, ", rcx\n",
                "mulx rcx, rax, [rsi + 32]\n adcx ", $t4, ", rax\n adox ", $t5, ", rcx\n",
                "mulx rcx, rax, [rsi + 40]\n adcx ", $t5, ", rax\n adox ", $t6, ", rcx\n",
                "mulx rcx, rax, [rsi + 48]\n adcx ", $t6, ", rax\n adox ", $t7, ", rcx\n",
                "mulx rcx, rax, [rsi + 56]\n adcx ", $t7, ", rax\n adox ", $t8, ", rcx\n",
                "adc ", $t8, ", 0\n",
            )
        };
    }
    /// Eight rows, each of which starts one limb further on than the one before. The names of the
    /// limbs start from the first again after that.
    macro_rules! eight_rows {
        ($start:ident $($store:literal)?) => {
            concat!(
                row_of_eight!($start "0" "r8" "r9" "r10" "r11" "r12" "r13" "r14" "r15" "rbp" $($store)?),
                row_of_eight!($start "8" "r9" "r10" "r11" "r12" "r13" "r14" "r15" "rbp" "r8" $($store)?),
                row_of_eight!($start "16" "r10" "r11" "r12" "r13" "r14" "r15" "rbp" "r8" "r9" $($store)?),
                row_of_eight!($start "24" "r11" "r12" "r13" "r14" "r15" "rbp" "r8" "r9" "r10" $($store)?),
                row_of_eight!($start "32" "r12" "r13" "r14" "r15" "rbp" "r8" "r9" "r10" "r11" $($store)?),
                row_of_eight!($start "40" "r13" "r14" "r15" "rbp" "r8" "r9" "r10" "r11" "r12" $($store)?),
                row_of_eight!($start "48" "r14" "r15" "rbp" "r8" "r9" "r10" "r11" "r12" "r13" $($store)?),
                row_of_eight!($start "56" "r15" "rbp" "r8" "r9" "r10" "r11" "r12" "r13" "r14" $($store)?),
                "mov r15, r14\n mov r14, r13\n mov r13, r12\n mov r12, r11\n",
                "mov r11, r10\n mov r10, r9\n mov r9, r8\n mov r8, rbp\n",
                "add rdi, 64\n add rsi, 64\n",
            )
        };
    }

    /// Add `b` times `m` to `a`, with eight limbs more than `b`, and a carry to those. With a
    /// factor in place of `m`, the limbs of that are the lowest of `a` itself: each of the first
    /// eight rows finds the one that makes the next limb of `a` zero, and puts it there.
    ///
    /// The registers have names here, as the ninth limb of a row is in the frame pointer, which the
    /// compiler would give to another one. The stack has what is needed between the rows alone.
    #[inline(always)]
    pub fn add_eights(a: &mut [u64], b: &[[u64; 8]], m: Result<&[u64; 8], u64>, carry: u64) -> u64 {
        assert!(!b.is_empty() && a.len() == 8 * b.len() + 8);
        let mut top = carry.wrapping_neg();
        let (t, at) = (std::array::from_fn(|i| a[i]), a.as_mut_ptr());
        let (m, factor, t) = match m {
            Ok(m) => (m.as_ptr(), 0, [0; 8]),
            Err(factor) => (at.cast_const(), factor, t),
        };
        // SAFETY: each step reads eight limbs of b, and reads and writes eight of a. There are as
        // many steps as b has eights, and not none. a has eight limbs more, for the end. The factor
        // is an odd number if there is one, and then m is the first eight limbs of a, which the
        // first step writes. Else it is eight limbs to read. What goes on the stack is taken off
        // it, and the frame pointer is what it was. The processor has the instructions, as the
        // caller found.
        unsafe {
            asm!(
                "push rbp",
                "push {top}",
                "push rax",
                "push rdx",
                "push rcx",
                "cmp qword ptr [rsp + 16], 0",
                "je 2f",
                eight_rows!(clearing),
                "jmp 3f",
                "2:",
                eight_rows!(adding "mov"),
                "3:",
                "dec qword ptr [rsp]",
                "jnz 2b",
                "add rsp, 24",
                "pop {top}",
                "pop rbp",
                "add {top}, {top}",
                "adc r8, [rdi]",
                "adc r9, [rdi + 8]",
                "adc r10, [rdi + 16]",
                "adc r11, [rdi + 24]",
                "adc r12, [rdi + 32]",
                "adc r13, [rdi + 40]",
                "adc r14, [rdi + 48]",
                "adc r15, [rdi + 56]",
                "sbb {top}, {top}",
                "mov [rdi], r8",
                "mov [rdi + 8], r9",
                "mov [rdi + 16], r10",
                "mov [rdi + 24], r11",
                "mov [rdi + 32], r12",
                "mov [rdi + 40], r13",
                "mov [rdi + 48], r14",
                "mov [rdi + 56], r15",
                top = inout(reg) top,
                inout("rdi") at => _,
                inout("rsi") b.as_ptr() => _,
                inout("rcx") b.len() => _,
                inout("rdx") m => _,
                inout("rax") factor => _,
                inout("r8") t[0] => _, inout("r9") t[1] => _,
                inout("r10") t[2] => _, inout("r11") t[3] => _,
                inout("r12") t[4] => _, inout("r13") t[5] => _,
                inout("r14") t[6] => _, inout("r15") t[7] => _,
            );
        }
        top & 1
    }

    /// The products of two different limbs of `m`, in the places 1 to 14.
    #[inline(always)]
    pub fn between_eight(m: &[u64; 8], out: &mut [u64; 16]) {
        macro_rules! row {
            ($at:literal $top:literal, $($b:literal $low:literal $high:literal),+;
             $($place:literal $done:literal),+) => {
                concat!(
                    "mov rdx, [{m} + ", $at, "]\n",
                    "xor ", $top, ", ", $top, "\n",
                    $(
                        "mulx {h}, {l}, [{m} + ", $b, "]\n",
                        "adcx ", $low, ", {l}\n",
                        "adox ", $high, ", {h}\n",
                    )+
                    "adc ", $top, ", 0\n",
                    $("mov [{out} + ", $place, "], ", $done, "\n",)+
                )
            };
        }
        // SAFETY: m has the eight limbs that are read, and out the fourteen that are written. The
        // processor has the instructions, as the caller found.
        unsafe {
            asm!(
                // A limb has the register with its place modulo eight.
                row!("0" "{t0}", "8" "{t1}" "{t2}", "16" "{t2}" "{t3}", "24" "{t3}" "{t4}",
                    "32" "{t4}" "{t5}", "40" "{t5}" "{t6}", "48" "{t6}" "{t7}", "56" "{t7}" "{t0}";
                    "8" "{t1}", "16" "{t2}"),
                row!("8" "{t1}", "16" "{t3}" "{t4}", "24" "{t4}" "{t5}", "32" "{t5}" "{t6}",
                    "40" "{t6}" "{t7}", "48" "{t7}" "{t0}", "56" "{t0}" "{t1}";
                    "24" "{t3}", "32" "{t4}"),
                row!("16" "{t2}", "24" "{t5}" "{t6}", "32" "{t6}" "{t7}", "40" "{t7}" "{t0}",
                    "48" "{t0}" "{t1}", "56" "{t1}" "{t2}"; "40" "{t5}", "48" "{t6}"),
                row!("24" "{t3}", "32" "{t7}" "{t0}", "40" "{t0}" "{t1}", "48" "{t1}" "{t2}",
                    "56" "{t2}" "{t3}"; "56" "{t7}", "64" "{t0}"),
                row!("32" "{t4}", "40" "{t1}" "{t2}", "48" "{t2}" "{t3}", "56" "{t3}" "{t4}";
                    "72" "{t1}", "80" "{t2}"),
                row!("40" "{t5}", "48" "{t3}" "{t4}", "56" "{t4}" "{t5}"; "88" "{t3}", "96" "{t4}"),
                row!("48" "{t6}", "56" "{t5}" "{t6}"; "104" "{t5}", "112" "{t6}"),
                m = in(reg) m, out = in(reg) out,
                t0 = out(reg) _, t1 = inout(reg) 0u64 => _, t2 = inout(reg) 0u64 => _,
                t3 = inout(reg) 0u64 => _, t4 = inout(reg) 0u64 => _, t5 = inout(reg) 0u64 => _,
                t6 = inout(reg) 0u64 => _, t7 = inout(reg) 0u64 => _,
                l = out(reg) _, h = out(reg) _, out("rdx") _,
                options(nostack)
            );
        }
    }

    /// Twice `a`, and the square of each limb of `b` at twice its place.
    #[inline(always)]
    pub fn double_and_add_squares(a: &mut [u64], b: &[u64]) {
        assert!(a.len() == 2 * b.len() && !b.is_empty());
        // SAFETY: each step reads one limb of b, and reads and writes two of a, which has twice as
        // many. There are as many steps as b has limbs, and not none. The processor has the
        // instructions, as the caller found.
        unsafe {
            asm!(
                "xor {l:e}, {l:e}",
                "2:",
                "mov rdx, [{b}]",
                "mulx {h}, {l}, rdx",
                "mov {x}, [{a}]",
                "mov {y}, [{a} + 8]",
                "adcx {x}, {x}",
                "adox {x}, {l}",
                "adcx {y}, {y}",
                "adox {y}, {h}",
                "mov [{a}], {x}",
                "mov [{a} + 8], {y}",
                "lea {a}, [{a} + 16]",
                "lea {b}, [{b} + 8]",
                // Neither changes a carry.
                "lea rcx, [rcx - 1]",
                "jrcxz 3f",
                "jmp 2b",
                "3:",
                a = inout(reg) a.as_mut_ptr() => _,
                b = inout(reg) b.as_ptr() => _,
                inout("rcx") b.len() => _,
                x = out(reg) _, y = out(reg) _, l = out(reg) _, h = out(reg) _,
                out("rdx") _,
                options(nostack)
            );
        }
    }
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

/// All of them do the same as sums of one limb at a time.
#[test]
fn the_loops_agree() {
    let mut seed = 1u64;
    let mut next = |round: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        // Runs of ones take carries the farthest.
        match round {
            0 => u64::MAX,
            _ => [seed, u64::MAX, 0][(seed >> 60) as usize % 3],
        }
    };
    // Add a product and a carry to a limb, and give the next carry.
    let step = |a: &mut u64, x: u64, y: u64, carry: u64| {
        let sum = u128::from(x) * u128::from(y) + u128::from(*a) + u128::from(carry);
        *a = sum as u64;
        (sum >> 64) as u64
    };
    for len in (0..20).chain([24, 32, 63, 100]) {
        for round in 0..if cfg!(miri) { 3 } else { 40 } {
            let mut limbs = |len: usize| -> Vec<u64> { (0..len).map(|_| next(round)).collect() };
            let (b, m, a) = (limbs(len), limbs(4), limbs(len + 4));
            let m = m.try_into().unwrap();
            let first = round as u64 & 1;
            let mut plain = a.clone();
            let (row, above) = plain.split_at_mut(len);
            let more = in_rust(row, &b, &m);
            let mut carry = first;
            for (own, more) in above.iter_mut().zip(more) {
                carry = step(own, more, 1, carry);
            }
            let mut own = a.clone();
            assert_eq!(
                (add_rows(&mut own, &b, &m, first), &own),
                (carry, &plain),
                "{len}"
            );
            let mut own = a[..len].to_vec();
            assert_eq!(
                (add_four_products(&mut own, &b, &m), &own[..]),
                (more, {
                    let mut row = a[..len].to_vec();
                    in_rust(&mut row, &b, &m);
                    &row.clone()[..]
                })
            );

            let mut plain = vec![0; 2 * len];
            for (i, m) in b.iter().enumerate() {
                let mut carry = 0;
                for (own, b) in plain[i..].iter_mut().zip(&b) {
                    carry = step(own, *b, *m, carry);
                }
                plain[i + len] = carry;
            }
            let mut own = vec![0; 2 * len];
            square(&mut own, &b);
            assert_eq!(own, plain, "{len}");
            let mut own = vec![0; 2 * len];
            assert!(!in_eights(&mut own, &b, &b) || own == plain, "{len}");

            // As much as makes the lower half zero, one limb at a time.
            let odd: Vec<u64> = (0..).zip(&b).map(|(i, b)| b | u64::from(i == 0)).collect();
            let first = odd.first().map_or(1, |odd| *odd);
            let factor = (0..6).fold(1u64, |own, _| {
                own.wrapping_mul(2u64.wrapping_sub(first.wrapping_mul(own)))
            });
            let factor = factor.wrapping_neg();
            let mut own = limbs(2 * len);
            let (mut plain, mut top) = (own.clone(), 0);
            for i in 0..len {
                let quotient = plain[i].wrapping_mul(factor);
                let mut carry = 0;
                for (own, b) in plain[i..].iter_mut().zip(&odd) {
                    carry = step(own, *b, quotient, carry);
                }
                top = step(&mut plain[i + len], carry, 1, top);
            }
            let ours = clear_eights(&mut own, &odd, factor);
            assert!(
                ours.is_none_or(|ours| ours == top && own[len..] == plain[len..]),
                "{len}"
            );

            let (a, b) = (limbs(len), limbs(len));
            let b = if round % 5 == 1 { a.clone() } else { b };
            let (mut sum, mut carry) = (a.clone(), 0);
            sum.iter_mut()
                .zip(&b)
                .for_each(|(own, b)| carry = step(own, *b, 1, carry));
            let mut own = vec![0; len];
            assert_eq!(
                (chain(Chain::Add, &mut own, &a, &b), &own),
                (carry, &sum),
                "{len}"
            );
            // What goes away from a sum leaves the other number, and the same above it.
            let mut own = vec![0; len];
            assert_eq!(
                (chain(Chain::Subtract, &mut own, &sum, &b), &own),
                (carry, &a),
                "{len}"
            );
            assert_eq!(chain(Chain::Compare, &mut [], &sum, &b), carry, "{len}");
        }
    }
}
