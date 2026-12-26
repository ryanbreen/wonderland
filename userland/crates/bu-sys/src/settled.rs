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
                    // SAFETY: [local] the text is only a comment. The number stays in the register
                    // that it came in, and nothing else is touched.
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

#[test]
fn settled_numbers_are_the_same() {
    for x in [0, 1, u64::MAX, 0x0123_4567_89ab_cdef] {
        assert_eq!(x.settled(), x);
        assert_eq!((x as u32).settled(), x as u32);
    }
}
