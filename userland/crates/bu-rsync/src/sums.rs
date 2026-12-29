//! The sums of blocks and of whole files.
use crate::plan::{Agreed, Sum};
use crate::xxh::{Key, Xxh3, Xxh64};
use bu_hash::Digest;
use bu_ntlm::Md4;

/// The sum that can roll on by a byte: the low half adds the bytes, and the high half adds the low
/// ones as they grow. A byte counts as a number from -128 to 127.
pub fn rolling(block: &[u8]) -> u32 {
    const MANY: usize = 64;
    const WEIGHTS: [i16; MANY] = {
        let mut weights = [0; MANY];
        let mut i = 0;
        while i < MANY {
            weights[i] = (MANY - i) as i16;
            i += 1;
        }
        weights
    };
    let (mut low, mut high) = (0_u32, 0_u32);
    // Of many bytes at once, the first one is in all of the sums that the high half adds. No sum here can
    // leave its type, and the compiler makes vectors only of those that wrap.
    let (parts, rest) = block.as_chunks::<MANY>();
    for part in parts {
        let mut sum = 0_i16;
        let mut weighed = 0_i32;
        for (byte, weight) in std::iter::zip(part, &WEIGHTS) {
            let n = i16::from(*byte as i8);
            sum = sum.wrapping_add(n);
            weighed = weighed.wrapping_add(i32::from(n.wrapping_mul(*weight)));
        }
        high = high.wrapping_add(low.wrapping_mul(MANY as u32)).wrapping_add(weighed as u32);
        low = low.wrapping_add(i32::from(sum) as u32);
    }
    for byte in rest {
        low = low.wrapping_add(*byte as i8 as u32);
        high = high.wrapping_add(low);
    }
    low & 0xffff | high << 16
}

/// The sum of a file, as its data comes.
pub enum Running {
    None,
    Md4(Md4),
    /// MD5 or SHA-1.
    Digest(Box<dyn Digest>),
    Xxh64(Xxh64),
    /// XXH3 or XXH128.
    Xxh3(Xxh3, bool),
}
impl Running {
    /// The sum that follows the data of a file.
    pub fn whole(a: &Agreed) -> Self {
        let mut it = Self::new(a.sum);
        if a.sum == Sum::OldMd4 {
            it.add(&a.seed.to_le_bytes());
        }
        it
    }
    /// The plain sum of data, as --checksum compares it.
    pub fn new(kind: Sum) -> Self {
        let digest = |name| bu_hash::new(name, None).map_or(Self::None, Self::Digest);
        match kind {
            Sum::None => Self::None,
            Sum::OldMd4 | Sum::Md4 => Self::Md4(Md4::default()),
            Sum::Md5 => digest("md5"),
            Sum::Sha1 => digest("sha1"),
            Sum::Xxh64 => Self::Xxh64(Xxh64::new(0)),
            Sum::Xxh3 | Sum::Xxh128 => Self::Xxh3(Xxh3::default(), kind == Sum::Xxh128),
        }
    }
    pub fn add(&mut self, data: &[u8]) {
        match self {
            Self::None => {}
            Self::Md4(it) => it.add(data),
            Self::Digest(it) => it.update(data),
            Self::Xxh64(it) => it.add(data),
            Self::Xxh3(it, _) => it.add(data),
        }
    }
    pub fn finish(self) -> Vec<u8> {
        match self {
            Self::None => vec![0],
            Self::Md4(it) => it.finish().to_vec(),
            Self::Digest(it) => it.finish(),
            Self::Xxh64(it) => it.finish().to_vec(),
            Self::Xxh3(it, false) => it.xxh3().to_vec(),
            Self::Xxh3(it, true) => it.xxh128().to_vec(),
        }
    }
}

/// The strong sum of a block, of which a head's `strong` bytes are sent.
pub struct Strong {
    kind: Sum,
    seed: i32,
    seed_last: bool,
    key: Option<Key>,
}
impl Strong {
    pub fn new(a: &Agreed) -> Self {
        let key = matches!(a.sum, Sum::Xxh3 | Sum::Xxh128).then(|| Key::new(i64::from(a.seed) as u64));
        Self { kind: a.sum, seed: a.seed, seed_last: a.seed_last, key }
    }
    pub fn of(&self, block: &[u8]) -> Vec<u8> {
        match (&self.key, self.kind) {
            (Some(key), Sum::Xxh3) => return key.xxh3(block).to_vec(),
            (Some(key), _) => return key.xxh128(block).to_vec(),
            (None, Sum::Xxh64) => {
                let mut sum = Xxh64::new(i64::from(self.seed) as u64);
                sum.add(block);
                return sum.finish().to_vec();
            }
            _ => {}
        }
        let seed = self.seed.to_le_bytes();
        let last = matches!(self.kind, Sum::OldMd4 | Sum::Md4) || self.seed_last;
        let mut sum = Running::new(self.kind);
        for part in if last { [block, &seed] } else { [&seed, block] } {
            sum.add(part);
        }
        sum.finish()
    }
}

/// The sum of the whole of a file.
pub fn whole(a: &Agreed, data: &[u8]) -> Vec<u8> {
    let mut sum = Running::whole(a);
    sum.add(data);
    sum.finish()
}

/// The length of the blocks that a receiver cuts an old file of SIZE bytes into.
pub fn block_length(protocol: i32, size: u64) -> usize {
    let length = (size.isqrt() as usize / 8 * 8).max(700);
    if protocol >= 30 { length.min(1 << 17) } else { length }
}

/// How many bytes of the strong sums of blocks of BLOCK bytes are sent for an old file of SIZE bytes, if
/// the whole sum has ALL bytes. When a file is asked for again, it is all of them, and at most 16.
pub fn strong_length(size: u64, block: usize, all: usize) -> usize {
    let bits = (2 * size.max(1).ilog2() + 2).saturating_sub(block.max(1).ilog2() + 16);
    (bits as usize / 8).max(2).min(all).min(16)
}

#[cfg(test)]
mod tests {
    use super::{block_length, rolling, strong_length};

    #[test]
    fn many_bytes_at_once_are_the_same_as_one_by_one() {
        let bytes: Vec<u8> = (0..1000_u32).map(|n| (n * n >> 3) as u8).collect();
        for size in [0, 1, 63, 64, 65, 700, 1000] {
            let (mut low, mut high) = (0_u32, 0_u32);
            for byte in &bytes[..size] {
                low = low.wrapping_add(*byte as i8 as u32);
                high = high.wrapping_add(low);
            }
            assert_eq!(rolling(&bytes[..size]), low & 0xffff | high << 16, "{size}");
        }
    }

    /// What rsync chose for files of these sizes.
    #[test]
    fn the_lengths_of_blocks_and_sums() {
        for (size, block, strong) in [
            (1, 700, 2), (490_000, 700, 2), (490_001, 700, 2), (500_000, 704, 2), (512_656, 712, 2), (518_400, 720, 2),
            (529_983, 720, 2), (1_000_000, 1000, 2), (1_006_009, 1000, 2), (16_777_216, 4096, 2), (50_331_648, 7088, 3),
            (1_073_741_823, 32760, 3), (1_073_741_825, 32768, 3), (2_147_483_648, 46336, 4), (5_000_000_000, 70704, 4),
        ] {
            assert_eq!((block_length(32, size), strong_length(size, block, 16)), (block, strong), "{size}");
        }
        assert_eq!([27, 32].map(|p| block_length(p, 1 << 36)), [1 << 18, 1 << 17]);
        // With --block-size: the last size before each step, and the first behind it.
        for (block, size, strong) in [(1, 1 << 19, 3), (512, 1 << 24, 3), (512, 1 << 28, 4), (512, 1 << 32, 5), (7, 1 << 20, 3)] {
            assert_eq!([size - 1, size].map(|n| strong_length(n, block, 16)), [strong - 1, strong], "{block} {size}");
        }
    }
}
