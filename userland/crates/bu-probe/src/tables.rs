//! The partition tables of other computers, by the marks and sums that blkid(8) asks for.
use crate::{formats::be32, signature, Signature};

/// The kinds of tables. When a disk has the marks of several, the first one counts.
pub(crate) const ORDER: [&str; 9] =
    ["aix", "sgi", "sun", "dos", "PMBR", "gpt", "mac", "ultrix", "atari"];
pub(crate) fn rank(kind: &str) -> Option<usize> {
    ORDER.iter().position(|own| *own == kind)
}

/// The tables in the first bytes B of a device with SIZE bytes.
pub(crate) fn find(b: &[u8], size: u64) -> Vec<Signature> {
    let first = &b[..512];
    let mut out = Vec::new();
    // "IBMA" in EBCDIC.
    if first.starts_with(&[0xc9, 0xc2, 0xd4, 0xc1]) {
        out.push(signature("aix", 0, &first[..4]));
    }
    // The words of a volume header add up to nothing, and those of a Sun label cancel out.
    let sum = (0..128).fold(0u32, |all, i| all.wrapping_add(be32(first, 4 * i)));
    if first.starts_with(&[0x0b, 0xe5, 0xa9, 0x41]) && sum == 0 {
        out.push(signature("sgi", 0, &first[..4]));
    }
    let all = first.chunks_exact(2).fold([0; 2], |all, w| [all[0] ^ w[0], all[1] ^ w[1]]);
    if first[508..510] == [0xda, 0xbe] && all == [0; 2] {
        out.push(signature("sun", 508, &first[508..510]));
    }
    // The label of Ultrix ends the first 16 KiB. Its next word is 1 when it is in use.
    if let Some(label) = b.get(16312..16320).filter(|l| **l == [0x57, 0x29, 3, 0, 1, 0, 0, 0]) {
        out.push(signature("ultrix", 16312, &label[..3]));
    }
    atari(first, size / 512, &mut out);
    out
}

/// A root sector of an Atari has no mark, so all of it has to make sense: how large the disk is,
/// where its bad sectors are listed, and an entry that is in use.
fn atari(b: &[u8], sectors: u64, out: &mut Vec<Signature>) {
    let within = |at: usize, end: u64| {
        let [start, count] = [at, at + 4].map(|i| u64::from(be32(b, i)));
        start > 0 && count > 0 && start + count <= end
    };
    let whole = u64::from(be32(b, 450));
    if whole == 0 || whole > sectors || b[502..510] != [0; 8] && !within(502, whole) {
        return;
    }
    for at in [454, 466, 478, 490] {
        let is_named = b[at + 1..at + 4].iter().all(u8::is_ascii_alphanumeric);
        if b[at] & 1 == 1 && is_named && within(at + 4, whole) {
            out.push(signature("atari", at as u64, &b[at..at + 4]));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn atari_with(at: usize, bytes: &[u8]) -> usize {
        let mut b = [0; 512];
        b[450..454].copy_from_slice(&1000u32.to_be_bytes());
        b[454..466].copy_from_slice(b"\x01GEM\0\0\0\x02\0\0\x03\0");
        b[at..at + bytes.len()].copy_from_slice(bytes);
        find(&b, 512_000).len()
    }

    #[test]
    fn a_table_without_a_mark_has_to_make_sense() {
        assert_eq!(atari_with(0, b""), 1);
        assert_eq!(atari_with(466, b"\x81123\0\0\0\x01\0\0\x03\xe7"), 2);
        // No disk is that large, and nothing is at sector 0, past the end, or without a name.
        let wrong: [(usize, &[u8]); 7] = [
            (450, &1001u32.to_be_bytes()),
            (450, &[0; 4]),
            (454, b"\0"),
            (455, b"G M"),
            (458, &[0; 4]),
            (462, &1000u32.to_be_bytes()),
            (502, b"\0\0\0\x05"),
        ];
        for (at, bytes) in wrong {
            assert_eq!(atari_with(at, bytes), 0, "{at}");
        }
    }

    #[test]
    fn a_sum_that_is_wrong_is_no_table() {
        let mut b = [0; 512];
        b[..4].copy_from_slice(&[0x0b, 0xe5, 0xa9, 0x41]);
        assert!(find(&b, 512).is_empty());
        b[508..].copy_from_slice(&0x0be5_a941u32.wrapping_neg().to_be_bytes());
        assert_eq!(find(&b, 512)[0].kind, "sgi");
        b = [0; 512];
        b[508..].copy_from_slice(&[0xda, 0xbe, 0xda, 0xbf]);
        assert!(find(&b, 512).is_empty());
        b[511] = 0xbe;
        assert_eq!(find(&b, 512)[0].kind, "sun");
    }
}
