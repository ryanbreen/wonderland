//! Short names (FAT specification, section 6.1): eight bytes and three.
use crate::names::{from_entry, CodePage, LABEL};

pub type Name = [u8; LABEL];
pub const DOT: Name = *b".          ";
pub const DOTS: Name = *b"..         ";
/// The first byte of a slot that is free, and of one that ends the directory.
pub const FREE: u8 = 0xe5;
pub const END: u8 = 0;

/// Whether no name may hold a byte. Those that DOS alone refuses, such as `+`
/// and lowercase letters, are left alone.
fn is_bad(b: u8) -> bool {
    b < b' ' || b"\"*./:<>?\\|\x7f".contains(&b)
}
fn trim(part: &[u8]) -> &[u8] {
    &part[..part.iter().rposition(|&b| b != b' ').map_or(0, |i| i + 1)]
}

/// Whether a short name is broken. With `strict`, a space inside breaks it too.
pub fn is_broken(name: &Name, strict: bool) -> bool {
    let first = name[0];
    let has_space = |part: &[u8]| trim(part).contains(&b' ');
    first == b' '
        || first != 5 && is_bad(first)
        || name[1..].iter().any(|&b| is_bad(b))
        || strict && (has_space(&name[..8]) || has_space(&name[8..]))
}

/// The name as a person writes it.
pub fn show(name: &Name, page: &CodePage) -> String {
    let name = from_entry(*name);
    let mut out = page.decode(trim(&name[..8]));
    let extension = trim(&name[8..]);
    if !extension.is_empty() {
        out.push('.');
        out += &page.decode(extension);
    }
    out
}

/// A name that an option or an answer gives: letters become uppercase, and
/// `\ooo` stands for a byte.
pub fn parse(text: &[u8]) -> Result<Name, &'static str> {
    let mut name = [b' '; LABEL];
    let (mut at, mut end) = (0, 8);
    let mut rest = text.trim_ascii_start();
    while let Some((&b, after)) = rest.split_first() {
        rest = after;
        let byte = match b {
            b'.' if end == 8 => {
                (at, end) = (8, LABEL);
                continue;
            }
            b'.' => return Err("Duplicate dots in name."),
            b'\\' => {
                let digits = rest
                    .get(..3)
                    .filter(|d| d.iter().all(|b| matches!(b, b'0'..=b'7')));
                let Some(digits) = digits else {
                    return Err("Expected three octal digits.");
                };
                rest = &rest[3..];
                let value = digits.iter().fold(0, |n, d| n << 3 | u32::from(d - b'0'));
                match (value as u8, at) {
                    // The mark of a free slot has another byte in its place.
                    (FREE, 0) => 5,
                    (b, _) => b,
                }
            }
            b if is_bad(b) || b >= 0x80 => {
                return Err("Invalid character in name. Use \\ooo for special characters.")
            }
            b => b.to_ascii_uppercase(),
        };
        if at < end {
            name[at] = byte;
            at += 1;
        }
    }
    Ok(name)
}

/// The sum that the parts of a long name hold of the short one.
pub fn sum(name: &Name) -> u8 {
    name.iter()
        .fold(0u8, |sum, &b| sum.rotate_right(1).wrapping_add(b))
}

#[test]
fn names_are_read_and_shown() {
    let page = CodePage::default();
    assert_eq!(parse(b" abc.t"), Ok(*b"ABC     T  "));
    assert_eq!(parse(b"\\345b.c"), Ok(*b"\x05B      C  "));
    assert_eq!(parse(b"longer than 8.text"), Ok(*b"LONGER TTEX"));
    assert!(parse(b"a.b.c").is_err() && parse(b"a\\08").is_err() && parse(b"a?").is_err());
    assert_eq!(show(b"\x05B      C  ", &page), "ÕB.C");
    assert_eq!(show(b"AB\x1b     T T", &page), "AB\\033.T T");
    let broken = |n: &Name| is_broken(n, false);
    assert!(broken(b"A?B        ") && broken(b" A         ") && broken(&DOT));
    assert!(!broken(b"\x05+a =   \xffA ") && is_broken(b"A B        ", true));
}
