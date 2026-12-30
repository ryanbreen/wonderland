//! Sets of characters as sequences of bytes in UTF-8, for patterns that take bytes too.
use bu_regex::tree::Tree;

/// The characters with this many bytes, and the most that the first byte adds.
const SIZES: [(u32, u32); 5] = [
    (0, 0x7f),
    (0x80, 0x7ff),
    (0x800, 0xd7ff),
    (0xe000, 0xffff),
    (0x10000, 0x10ffff),
];

fn encoded(n: u32) -> Vec<u8> {
    let c = char::from_u32(n).unwrap_or('\0');
    c.to_string().into_bytes()
}

fn set(lo: u8, hi: u8) -> Tree {
    Tree::Set(vec![(lo.into(), hi.into())])
}

/// The bytes of C, one after the other.
pub(crate) fn char(c: char) -> Tree {
    let bytes = c.to_string().into_bytes();
    let mut all: Vec<Tree> = bytes.into_iter().map(|b| Tree::Char(b.into())).collect();
    match all.len() {
        1 => all.remove(0),
        _ => Tree::Concat(all),
    }
}

/// Add what matches the characters from LO to HI, which have the same number of bytes.
fn split(lo: u32, hi: u32, all: &mut Vec<Tree>) {
    let (first, last) = (encoded(lo), encoded(hi));
    // Where all but the first bytes that differ go from the least to the most, one sequence
    // of ranges says it.
    for i in 1..first.len() {
        let mask = (1u32 << (6 * i)) - 1;
        if lo & !mask != hi & !mask {
            if lo & mask != 0 {
                split(lo, lo | mask, all);
                return split((lo | mask) + 1, hi, all);
            }
            if hi & mask != mask {
                split(lo, (hi & !mask) - 1, all);
                return split(hi & !mask, hi, all);
            }
        }
    }
    let ranges = first.iter().zip(&last).map(|(&lo, &hi)| set(lo, hi));
    all.push(Tree::Concat(ranges.collect()));
}

pub(crate) fn runs(runs: &[(char, char)]) -> Tree {
    let mut ascii = Vec::new();
    let mut all = Vec::new();
    for &(lo, hi) in runs {
        for (from, to) in SIZES {
            let (lo, hi) = (from.max(lo as u32), to.min(hi as u32));
            if lo > hi {
                continue;
            }
            if to == 0x7f {
                ascii.push((char::from(lo as u8), char::from(hi as u8)));
            } else {
                split(lo, hi, &mut all);
            }
        }
    }
    if all.is_empty() {
        return Tree::Set(ascii);
    }
    if !ascii.is_empty() {
        all.insert(0, Tree::Set(ascii));
    }
    Tree::Alternate(all)
}
