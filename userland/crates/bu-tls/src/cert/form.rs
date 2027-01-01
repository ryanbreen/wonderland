//! The form that the parts of a certificate must have. A part whose form is wrong can say anything,
//! and whoever reads on in it takes what stands behind the damage for something else.
use super::{view::Extension, Der};

/// Whether these are the numbers of an object identifier: each ends, and none begins with zeros.
pub fn is_oid(raw: &[u8]) -> bool {
    let first = |i: usize| i == 0 || raw[i - 1] < 128;
    raw.last().is_some_and(|own| *own < 128)
        && raw
            .iter()
            .enumerate()
            .all(|(i, own)| *own != 128 || !first(i))
}
/// The next value, which must be an object identifier.
pub fn oid<'a>(own: &mut Der<'a>) -> Option<&'a [u8]> {
    own.oid().filter(|own| is_oid(own))
}
/// Whether a value of one of the simple types can have this content (X.690 section 8).
pub fn is_whole(tag: u8, inside: &[u8]) -> bool {
    match tag {
        1 => inside.len() == 1,
        2 | 10 => match inside {
            [] => false,
            [0, next, ..] => *next > 127,
            [255, next, ..] => *next < 128,
            _ => true,
        },
        3 => match inside {
            [] => false,
            [unused] => *unused == 0,
            [unused, ..] => *unused < 8,
        },
        5 => inside.is_empty(),
        6 => is_oid(inside),
        12 => std::str::from_utf8(inside).is_ok(),
        // Two and four bytes for each character.
        28 => inside.len() % 4 == 0,
        30 => inside.len() % 2 == 0,
        // The shortest time that has its zone.
        23 => inside.len() > 12,
        24 => inside.len() > 14,
        _ => true,
    }
}
/// What is inside an AlgorithmIdentifier: its number, and one value at most.
pub fn algorithm<'a>(own: &mut Der<'a>) -> Option<Der<'a>> {
    let inside = own.seq()?;
    let mut rest = inside;
    oid(&mut rest)?;
    if let Some(tag) = rest.peek() {
        is_whole(tag, rest.read(tag)?).then_some(())?;
    }
    rest.end()?;
    Some(inside)
}
/// A Name with its tag and its length: a sequence of sets, and in each of them the number of a kind
/// and its text.
pub fn name<'a>(own: &mut Der<'a>) -> Option<&'a [u8]> {
    let (raw, inside) = own.element(48)?;
    let mut sets = Der(inside);
    while sets.peek().is_some() {
        let mut set = Der(sets.read(49)?);
        while set.peek().is_some() {
            let mut one = set.seq()?;
            oid(&mut one)?;
            // The types that a text can have.
            let tag = one.peek()?;
            let usual = matches!(tag, 3 | 12 | 18..=20 | 22 | 28 | 30 | 48);
            (usual && is_whole(tag, one.read(tag)?)).then_some(())?;
            one.end()?;
        }
    }
    Some(raw)
}
/// A time of one of the two types, with its tag and its length.
pub fn time<'a>(own: &mut Der<'a>) -> Option<&'a [u8]> {
    let tag = own.peek().filter(|tag| matches!(tag, 23 | 24))?;
    let (raw, inside) = own.element(tag)?;
    is_whole(tag, inside).then_some(raw)
}
/// A number with its sign, without zeros that say nothing.
pub fn integer<'a>(own: &mut Der<'a>) -> Option<&'a [u8]> {
    own.read(2).filter(|own| is_whole(2, own))
}
/// A SubjectPublicKeyInfo with its tag and its length. The key itself can be of any kind.
pub fn key_info<'a>(own: &mut Der<'a>) -> Option<&'a [u8]> {
    let (raw, inside) = own.element(48)?;
    let mut inside = Der(inside);
    algorithm(&mut inside)?;
    is_whole(3, inside.read(3)?).then_some(())?;
    inside.end()?;
    Some(raw)
}

/// Whether these are attributes: the number of each, and a set of values.
pub fn are_attributes(raw: &[u8]) -> bool {
    let mut list = Der(raw);
    let mut one = || {
        let mut own = list.seq()?;
        oid(&mut own)?;
        let mut values = Der(own.read(49)?);
        own.end()?;
        while let Some(tag) = values.peek() {
            is_whole(tag, values.read(tag)?).then_some(())?;
        }
        Some(list.peek().is_none())
    };
    raw.is_empty()
        || std::iter::repeat_with(&mut one)
            .find(|own| *own != Some(false))
            .flatten()
            .is_some()
}

/// One name of those that an extension can list (RFC 5280 section 4.2.1.6).
fn general<'a>(own: &mut Der<'a>) -> Option<()> {
    let tag = own.peek()?;
    let inside = own.read(tag)?;
    match tag {
        0xa0 => {
            let mut inside = Der(inside);
            oid(&mut inside)?;
            let mut value = Der(inside.read(0xa0)?);
            inside.end()?;
            let tag = value.peek()?;
            is_whole(tag, value.read(tag)?).then_some(())?;
            value.end()
        }
        0x81 | 0x82 | 0x86 | 0x87 | 0xa3 | 0xa5 => Some(()),
        0x88 => is_oid(inside).then_some(()),
        0xa4 => {
            let mut inside = Der(inside);
            name(&mut inside)?;
            inside.end()
        }
        _ => None,
    }
}
fn generals(mut list: Der) -> Option<()> {
    while list.peek().is_some() {
        general(&mut list)?;
    }
    Some(())
}
/// What an extension says, if its form is the right one for its kind. Those that nothing here
/// follows can have any.
fn extension(own: &Extension) -> Option<()> {
    let mut value = Der(own.value);
    match own.oid {
        [85, 29, 14] => value.read(4).map(drop)?,
        // The use of the key, and the older one of Netscape.
        [85, 29, 15] | b"\x60\x86\x48\x01\x86\xf8\x42\x01\x01" => {
            is_whole(3, value.read(3)?).then_some(())?;
        }
        [85, 29, 17] => generals(value.seq()?)?,
        [85, 29, 19] => {
            let mut inside = value.seq()?;
            if inside.peek() == Some(1) {
                is_whole(1, inside.read(1)?).then_some(())?;
            }
            if inside.peek().is_some() {
                // How many may stand below it is no number below zero.
                integer(&mut inside).filter(|own| own[0] < 128)?;
            }
            inside.end()?;
        }
        [85, 29, 30] => {
            let mut inside = value.seq()?;
            for tag in [0xa0, 0xa1] {
                if inside.peek() != Some(tag) {
                    continue;
                }
                let mut list = Der(inside.read(tag)?);
                while list.peek().is_some() {
                    let mut one = list.seq()?;
                    general(&mut one)?;
                    for tag in [0x80, 0x81] {
                        if one.peek() == Some(tag) {
                            is_whole(2, one.read(tag)?).then_some(())?;
                        }
                    }
                    one.end()?;
                }
            }
            inside.end()?;
        }
        [85, 29, 31] => {
            let mut list = value.seq()?;
            while list.peek().is_some() {
                place(list.seq()?)?;
            }
        }
        [85, 29, 35] => {
            let mut inside = value.seq()?;
            if inside.peek() == Some(0x80) {
                inside.read(0x80)?;
            }
            // The name of its issuer and the number come together.
            if inside.peek().is_some() {
                generals(Der(inside.read(0xa1)?))?;
                is_whole(2, inside.read(0x82)?).then_some(())?;
            }
            inside.end()?;
        }
        [85, 29, 37] => {
            let mut list = value.seq()?;
            while list.peek().is_some() {
                oid(&mut list)?;
            }
        }
        _ => return Some(()),
    }
    value.end()
}
/// Where a list of revoked certificates is (section 4.2.1.13).
fn place(mut own: Der) -> Option<()> {
    own.peek()?;
    if own.peek() == Some(0xa0) {
        let mut inside = Der(own.read(0xa0)?);
        match inside.peek()? {
            0xa0 => generals(Der(inside.read(0xa0)?))?,
            _ => drop(inside.read(0xa1)?),
        }
        inside.end()?;
    }
    if own.peek() == Some(0x81) {
        is_whole(3, own.read(0x81)?).then_some(())?;
    }
    if own.peek() == Some(0xa2) {
        generals(Der(own.read(0xa2)?))?;
    }
    own.end()
}
/// Whether each of these has the form of its kind, and none of those that count is there twice.
pub fn are_whole(all: &[Extension]) -> bool {
    all.iter().enumerate().all(|(at, own)| {
        let counts = matches!(own.oid, [85, 29, 14 | 15 | 17 | 19 | 30 | 31 | 35 | 37]);
        let twice = counts && all[..at].iter().any(|other| other.oid == own.oid);
        !twice && extension(own).is_some()
    })
}
