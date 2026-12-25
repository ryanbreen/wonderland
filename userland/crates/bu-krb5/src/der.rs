//! What the messages of RFC 4120 are written with (DER, section 5.1), and how the
//! types that they share are read.
use crate::Principal;
use bu_cipher::der::Der;

pub(crate) const INTEGER: u8 = 2;
const BITS: u8 = 3;
pub(crate) const OCTETS: u8 = 4;
const TIME: u8 = 0x18;
/// GeneralString, which carries names in UTF-8 in practice.
const TEXT: u8 = 0x1b;
pub(crate) const SEQUENCE: u8 = 0x30;
/// A message that has its own tag, such as `[APPLICATION 14]`.
pub(crate) const APPLICATION: u8 = 0x60;
/// A field with a tag, such as `[2]`.
pub(crate) const FIELD: u8 = 0xa0;

/// A value of some parts, with its tag and its length.
pub(crate) fn value(tag: u8, parts: &[&[u8]]) -> Vec<u8> {
    let size: usize = parts.iter().map(|part| part.len()).sum();
    let mut out = vec![tag];
    match size.to_be_bytes() {
        [.., low] if size < 128 => out.push(low),
        bytes => {
            let zeros = bytes.iter().take_while(|b| **b == 0).count();
            out.push(0x80 | (bytes.len() - zeros) as u8);
            out.extend(&bytes[zeros..]);
        }
    }
    parts.iter().for_each(|part| out.extend(*part));
    out
}
pub(crate) fn sequence(parts: &[&[u8]]) -> Vec<u8> {
    value(SEQUENCE, parts)
}
/// A message with its own tag, which always is a sequence.
pub(crate) fn message(tag: u8, parts: &[&[u8]]) -> Vec<u8> {
    value(APPLICATION | tag, &[&sequence(parts)])
}
pub(crate) fn field(tag: u8, inside: &[u8]) -> Vec<u8> {
    value(FIELD | tag, &[inside])
}
/// A number that is not negative.
pub(crate) fn number(number: u32) -> Vec<u8> {
    let bytes = number.to_be_bytes();
    let zeros = bytes.iter().take(3).take_while(|b| **b == 0).count();
    let high = bytes[zeros] >= 128;
    value(INTEGER, &[&[0][..usize::from(high)], &bytes[zeros..]])
}
pub(crate) fn octets(bytes: &[u8]) -> Vec<u8> {
    value(OCTETS, &[bytes])
}
/// The 32 bits of KerberosFlags.
pub(crate) fn flags(flags: u32) -> Vec<u8> {
    value(BITS, &[&[0], &flags.to_be_bytes()])
}
pub(crate) fn text(text: &[u8]) -> Vec<u8> {
    value(TEXT, &[text])
}
/// Seconds since 1970 as a KerberosTime.
pub(crate) fn time(seconds: i64) -> Vec<u8> {
    let days = seconds.div_euclid(86400);
    let rest = seconds.rem_euclid(86400);
    // Years that begin in March have their extra day at the end, and 400 of them have
    // 146097 days.
    let from = days + 719_468;
    let (era, day) = (from.div_euclid(146_097), from.rem_euclid(146_097));
    let year = (day - day / 1460 + day / 36524 - day / 146_096) / 365;
    let day = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day + 2) / 153;
    let date = day - (153 * month + 2) / 5 + 1;
    let (month, turn) = if month < 10 {
        (month + 3, 0)
    } else {
        (month - 9, 1)
    };
    let year = year + era * 400 + turn;
    let (hour, minute, second) = (rest / 3600, rest / 60 % 60, rest % 60);
    let text = format!("{year:04}{month:02}{date:02}{hour:02}{minute:02}{second:02}Z");
    value(TIME, &[text.as_bytes()])
}
/// A PrincipalName: the names without the realm.
pub(crate) fn names(principal: &Principal) -> Vec<u8> {
    let names: Vec<_> = principal.names.iter().map(|name| text(name)).collect();
    let names: Vec<&[u8]> = names.iter().map(|name| &name[..]).collect();
    let kind = field(0, &number(principal.kind));
    sequence(&[&kind, &field(1, &sequence(&names))])
}
/// An EncryptionKey, and a Checksum too: a number and some bytes.
pub(crate) fn pair(kind: u32, bytes: &[u8]) -> Vec<u8> {
    sequence(&[&field(0, &number(kind)), &field(1, &octets(bytes))])
}

/// Take the field with this tag, if it comes next.
pub(crate) fn next<'a>(der: &mut Der<'a>, tag: u8) -> Option<Der<'a>> {
    let there = der.peek() == Some(FIELD | tag);
    there.then(|| der.read(FIELD | tag).map(Der)).flatten()
}
/// Pass over some fields, each of which can be missing.
pub(crate) fn skip(der: &mut Der, tags: std::ops::RangeInclusive<u8>) {
    for tag in tags {
        next(der, tag);
    }
}
pub(crate) fn read_number(der: &mut Der, tag: u8) -> Option<u32> {
    next(der, tag)?.number()
}
pub(crate) fn read_octets<'a>(der: &mut Der<'a>, tag: u8) -> Option<&'a [u8]> {
    next(der, tag)?.read(OCTETS)
}
pub(crate) fn read_text<'a>(der: &mut Der<'a>, tag: u8) -> Option<&'a [u8]> {
    next(der, tag)?.read(TEXT)
}
pub(crate) fn read_time(der: &mut Der, tag: u8) -> Option<i64> {
    next(der, tag)?.time()
}
pub(crate) fn read_flags(der: &mut Der, tag: u8) -> Option<u32> {
    let bits = next(der, tag)?.read(BITS)?.get(1..5)?;
    Some(u32::from_be_bytes(bits.try_into().ok()?))
}
pub(crate) fn read_pair(mut der: Der<'_>) -> Option<(u32, &[u8])> {
    let mut der = der.seq()?;
    Some((read_number(&mut der, 0)?, read_octets(&mut der, 1)?))
}
pub(crate) fn read_names(der: &mut Der, tag: u8, realm: &[u8]) -> Option<Principal> {
    let mut der = next(der, tag)?.seq()?;
    let kind = read_number(&mut der, 0)?;
    let mut list = next(&mut der, 1)?.seq()?;
    let mut names = Vec::new();
    while list.end().is_none() {
        names.push(list.read(TEXT)?.to_vec());
    }
    Some(Principal {
        kind,
        realm: realm.to_vec(),
        names,
    })
}
/// An EncryptedData: the kind of the encryption, and what it made.
pub(crate) fn read_sealed(der: Der<'_>) -> Option<(u32, &[u8])> {
    let mut der = { der }.seq()?;
    let kind = read_number(&mut der, 0)?;
    next(&mut der, 1);
    Some((kind, read_octets(&mut der, 2)?))
}
pub(crate) fn sealed(kind: u32, bytes: &[u8]) -> Vec<u8> {
    sequence(&[&field(0, &number(kind)), &field(2, &octets(bytes))])
}
/// The fields of a message with its own tag.
pub(crate) fn open(bytes: &[u8], tag: u8) -> Option<Der<'_>> {
    let mut der = Der(bytes);
    let mut inside = Der(der.read(APPLICATION | tag)?);
    inside.seq()
}

#[test]
fn times_and_numbers() {
    for (seconds, want) in [
        (0, "19700101000000Z"),
        (951_782_400, "20000229000000Z"),
        (1_798_761_599, "20261231235959Z"),
        (4_107_542_400, "21000301000000Z"),
    ] {
        let time = time(seconds);
        assert_eq!(time[2..], *want.as_bytes());
        assert_eq!(Der(&time).time(), Some(seconds));
    }
    for (n, want) in [
        (0, &[2, 1, 0][..]),
        (127, &[2, 1, 127]),
        (128, &[2, 2, 0, 128]),
        (u32::MAX, &[2, 5, 0, 255, 255, 255, 255]),
    ] {
        assert_eq!(number(n), want);
        assert_eq!(Der(want).number(), Some(n));
    }
    assert_eq!(value(4, &[&[7; 200]])[..3], [4, 0x81, 200]);
    assert_eq!(value(4, &[&[7; 300]])[..4], [4, 0x82, 1, 44]);
}
