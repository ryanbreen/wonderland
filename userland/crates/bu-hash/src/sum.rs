//! The two sums of sum(1), which cksum has too.
use crate::Digest;

/// The sum of BSD: 16 bits, turned right by one before each byte is added.
#[derive(Default)]
pub struct Bsd(u16);

impl Digest for Bsd {
    fn update(&mut self, data: &[u8]) {
        self.0 = data.iter().fold(self.0, |sum, &byte| {
            sum.rotate_right(1).wrapping_add(byte.into())
        });
    }
    fn finish(self: Box<Self>) -> Vec<u8> {
        self.0.to_be_bytes().to_vec()
    }
}

/// The sum of System V: all bytes in 32 bits, whose halves are added at the end.
#[derive(Default)]
pub struct Sysv(u32);

impl Digest for Sysv {
    fn update(&mut self, data: &[u8]) {
        // Eight bytes at once, as two times four in places of 16 bits. A place holds the sums of
        // so many words, and no more.
        const WORDS: usize = 0xffff / (2 * 0xff);
        const EVEN: u64 = 0x00ff_00ff_00ff_00ff;
        let (words, rest) = data.as_chunks();
        let sum = &mut self.0;
        bu_sys::newer(
            #[inline(always)]
            || {
                for words in words.chunks(WORDS) {
                    let places = words.iter().fold(0u64, |places, word| {
                        let word = u64::from_le_bytes(*word);
                        places
                            .wrapping_add(word & EVEN)
                            .wrapping_add(word >> 8 & EVEN)
                    });
                    for shift in [0, 16, 32, 48] {
                        *sum = sum.wrapping_add((places >> shift) as u32 & 0xffff);
                    }
                }
            },
        );
        for &byte in rest {
            *sum = sum.wrapping_add(byte.into());
        }
    }
    fn finish(self: Box<Self>) -> Vec<u8> {
        let mut sum = self.0;
        while sum > 0xffff {
            sum = (sum & 0xffff) + (sum >> 16);
        }
        (sum as u16).to_be_bytes().to_vec()
    }
}

#[test]
fn sums_of_single_bytes() {
    let mut x = 1u32;
    let random: Vec<u8> = std::iter::repeat_with(|| {
        x = x.wrapping_mul(1664525).wrapping_add(1013904223);
        (x >> 24) as u8
    })
    .take(70_000)
    .collect();
    // All ones fill the places of 16 bits as far as they go.
    for text in [random, vec![0xff; 70_000]] {
        for start in 0..9 {
            for size in [0, 1, 7, 8, 9, 31, 1023, 1024, 1025, 2049, 69_990] {
                let text = &text[start..start + size];
                for name in ["bsd", "sysv"] {
                    let mut whole = crate::new(name, None).unwrap();
                    whole.update(text);
                    let mut bytes = crate::new(name, None).unwrap();
                    text.chunks(1).for_each(|byte| bytes.update(byte));
                    assert_eq!(whole.finish(), bytes.finish(), "{name} {start} {size}");
                }
                let sum: u32 = text.iter().map(|&byte| u32::from(byte)).sum();
                let halves = (sum & 0xffff) + (sum >> 16);
                let halves = (halves & 0xffff) + (halves >> 16);
                let mut whole = Box::new(Sysv::default());
                whole.update(text);
                assert_eq!(whole.finish(), (halves as u16).to_be_bytes());
            }
        }
    }
}
