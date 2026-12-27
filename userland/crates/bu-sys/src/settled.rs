//! Sums in the order in which they are written.
//!
//! The compiler puts the terms of a long sum in an order of its own, and may gather sums that have
//! nothing to do with each other into a vector. Where each step of a hash waits for the one
//! before, the term that is ready last has to come last, or the whole chain gets longer.

pub trait Settled: Sized {
    /// The same number, made before anything that uses it. It takes no instruction.
    fn settled(self) -> Self;
}

macro_rules! settled {
    ($($word:ty: $x86:literal $arm:literal)*) => {$(
        impl Settled for $word {
            #[inline(always)]
            fn settled(self) -> Self {
                #[cfg(any(target_arch = "x86_64", target_arch = "aarch64"))]
                {
                    let mut word = self;
                    // SAFETY: the text is only a comment. The number stays in the register that
                    // it came in, and nothing else is touched.
                    unsafe {
                        #[cfg(target_arch = "x86_64")]
                        std::arch::asm!($x86, inout(reg) word, options(pure, nomem, nostack, preserves_flags));
                        #[cfg(target_arch = "aarch64")]
                        std::arch::asm!($arm, inout(reg) word, options(pure, nomem, nostack, preserves_flags));
                    }
                    word
                }
                #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64")))]
                self
            }
        }
    )*};
}
settled!(u32: "/* {0:e} */" "/* {0:w} */" u64: "/* {0:r} */" "/* {0:x} */");
impl Settled for [u64; 9] {
    /// All of them are made before anything that uses one. It is for the products of long numbers,
    /// which the compiler would mix with their sums. Apple's processors then take 1.4 times as
    /// long.
    #[inline(always)]
    fn settled(self) -> Self {
        #[cfg(target_arch = "aarch64")]
        {
            let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h, mut i] = self;
            // SAFETY: the text is only a comment. The numbers stay in the registers that they
            // came in, and nothing else is touched.
            unsafe {
                std::arch::asm!(
                    "/* {0:x} {1:x} {2:x} {3:x} {4:x} {5:x} {6:x} {7:x} {8:x} */",
                    inout(reg) a, inout(reg) b, inout(reg) c, inout(reg) d, inout(reg) e,
                    inout(reg) f, inout(reg) g, inout(reg) h, inout(reg) i,
                    options(pure, nomem, nostack, preserves_flags),
                );
            }
            [a, b, c, d, e, f, g, h, i]
        }
        #[cfg(not(target_arch = "aarch64"))]
        self
    }
}

#[test]
fn settled_numbers_are_the_same() {
    for x in [0, 1, u64::MAX, 0x0123_4567_89ab_cdef] {
        assert_eq!(x.settled(), x);
        assert_eq!((x as u32).settled(), x as u32);
        let all: [u64; 9] = std::array::from_fn(|i| x.wrapping_mul(i as u64));
        assert_eq!(all.settled(), all);
    }
}
