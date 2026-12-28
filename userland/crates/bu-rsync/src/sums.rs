//! The sums of blocks and of whole files.
use crate::plan::{Agreed, Sum};
use bu_hash::Digest;

/// The sum that can roll on by a byte: the low half adds the bytes, and the high half adds the low
/// ones as they grow. A byte counts as a number from -128 to 127.
pub fn rolling(block: &[u8]) -> u32 {
    let (mut low, mut high) = (0_u32, 0_u32);
    for byte in block {
        low = low.wrapping_add(*byte as i8 as u32);
        high = high.wrapping_add(low);
    }
    low & 0xffff | high << 16
}

/// `None` for the sums that this crate cannot make yet.
fn sum(kind: Sum, parts: &[&[u8]]) -> Option<Vec<u8>> {
    let mut digest: Box<dyn Digest> = match kind {
        Sum::OldMd4 | Sum::Md4 => return Some(bu_ntlm::md4(&parts.concat()).to_vec()),
        Sum::Md5 => bu_hash::new("md5", None)?,
        Sum::Sha1 => bu_hash::new("sha1", None)?,
        Sum::None => return Some(vec![0]),
        Sum::Xxh64 | Sum::Xxh3 | Sum::Xxh128 => return None,
    };
    for part in parts {
        digest.update(part);
    }
    Some(digest.finish())
}

/// The strong sum of a block, of which a head's `strong` bytes are sent.
pub fn strong(a: &Agreed, block: &[u8]) -> Option<Vec<u8>> {
    let seed = a.seed.to_le_bytes();
    match a.sum {
        Sum::OldMd4 | Sum::Md4 => sum(a.sum, &[block, &seed]),
        Sum::Md5 if a.seed_last => sum(a.sum, &[block, &seed]),
        _ => sum(a.sum, &[&seed, block]),
    }
}

/// The sum that follows the data of a file.
pub fn whole(a: &Agreed, data: &[u8]) -> Option<Vec<u8>> {
    match a.sum {
        Sum::OldMd4 => sum(a.sum, &[&a.seed.to_le_bytes(), data]),
        _ => sum(a.sum, &[data]),
    }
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
    use super::{block_length, strong_length};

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
