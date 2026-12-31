//! Data objects as ISO 7816-4 writes them: a tag, a length, and a value.

/// An object with a tag of one or two bytes, or three.
pub fn value(tag: u32, body: &[u8]) -> Vec<u8> {
    let raw = tag.to_be_bytes();
    let zeros = raw.iter().take_while(|b| **b == 0).count();
    let mut out = raw[zeros..].to_vec();
    match body.len() {
        size @ 0..=127 => out.push(size as u8),
        size @ 128..=255 => out.extend([0x81, size as u8]),
        size => out.extend([0x82, (size >> 8) as u8, size as u8]),
    }
    out.extend(body);
    out
}
/// The tag of the first object, its length, and what is behind these.
fn head(raw: &[u8]) -> Option<(u32, usize, &[u8])> {
    let (first, mut rest) = raw.split_first()?;
    let mut tag = u32::from(*first);
    if first & 31 == 31 {
        // More bytes of a tag follow while their highest bit is one.
        loop {
            let (next, own) = rest.split_first()?;
            tag = tag.checked_mul(256)? | u32::from(*next);
            rest = own;
            if next & 128 == 0 {
                break;
            }
        }
    }
    let (size, rest) = rest.split_first()?;
    let (size, rest) = match size {
        0..=127 => (usize::from(*size), rest),
        0x81 => (usize::from(*rest.first()?), &rest[1..]),
        0x82 => {
            let (two, rest) = rest.split_first_chunk::<2>()?;
            (usize::from(u16::from_be_bytes(*two)), rest)
        }
        _ => return None,
    };
    Some((tag, size, rest))
}
/// The objects of a value, one behind the other.
pub fn all(mut raw: &[u8]) -> Option<Vec<(u32, &[u8])>> {
    let mut out = Vec::new();
    while !raw.is_empty() {
        let (tag, size, rest) = head(raw)?;
        let (own, rest) = rest.split_at_checked(size)?;
        out.push((tag, own));
        raw = rest;
    }
    Some(out)
}
/// The tags and lengths of a template, which has no values.
pub fn heads(mut raw: &[u8]) -> Option<Vec<(u32, usize)>> {
    let mut out = Vec::new();
    while !raw.is_empty() {
        let (tag, size, rest) = head(raw)?;
        out.push((tag, size));
        raw = rest;
    }
    Some(out)
}
/// The value of one object of these.
pub fn find<'a>(raw: &'a [u8], tag: u32) -> Option<&'a [u8]> {
    all(raw)?
        .into_iter()
        .find(|own| own.0 == tag)
        .map(|own| own.1)
}
