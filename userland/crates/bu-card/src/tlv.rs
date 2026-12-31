//! Data objects as ISO 7816-4 writes them (its section 5.2, "BER-TLV data objects"): a tag, a
//! length, and a value.

/// An object, whose tag has its bytes in a number.
pub fn value(tag: u32, body: &[u8]) -> Vec<u8> {
    let mut out = head(tag, body.len());
    // A key can be in it, so nothing of it is left behind by a second buffer.
    out.reserve_exact(body.len());
    out.extend(body);
    out
}
/// The tag and the length alone.
pub fn head(tag: u32, size: usize) -> Vec<u8> {
    let bytes = tag.to_be_bytes();
    let first = bytes.iter().position(|b| *b != 0).unwrap_or(3);
    let mut out = bytes[first..].to_vec();
    if size > 127 {
        let bytes = (size as u32).to_be_bytes();
        let first = bytes.iter().position(|b| *b != 0).unwrap_or(3);
        out.push(0x80 | (4 - first) as u8);
        out.extend(&bytes[first..]);
    } else {
        out.push(size as u8);
    }
    out
}

/// Each object of some bytes, until they end or are none any more.
#[derive(Clone, Copy)]
pub struct Objects<'a>(pub &'a [u8]);
impl<'a> Objects<'a> {
    fn read(raw: &'a [u8]) -> Option<(u32, &'a [u8], &'a [u8])> {
        let (first, mut rest) = raw.split_first()?;
        let mut tag = u32::from(*first);
        if first & 0x1f == 0x1f {
            for count in 0.. {
                let (next, own) = rest.split_first()?;
                if count == 3 {
                    return None;
                }
                (tag, rest) = (tag << 8 | u32::from(*next), own);
                if next & 0x80 == 0 {
                    break;
                }
            }
        }
        let (size, mut rest) = rest.split_first()?;
        let mut size = usize::from(*size);
        if size > 127 {
            let count = size - 128;
            if !(1..=3).contains(&count) {
                return None;
            }
            let (bytes, own) = rest.split_at_checked(count)?;
            size = bytes.iter().fold(0, |n, b| n << 8 | usize::from(*b));
            rest = own;
        }
        let (body, rest) = rest.split_at_checked(size)?;
        Some((tag, body, rest))
    }
}
impl<'a> Iterator for Objects<'a> {
    type Item = (u32, &'a [u8]);
    fn next(&mut self) -> Option<Self::Item> {
        // Some cards fill up with zeros, or with ones.
        while let [0 | 0xff, rest @ ..] = self.0 {
            self.0 = rest;
        }
        let read = Self::read(self.0);
        self.0 = read.map_or(&[], |own| own.2);
        read.map(|own| (own.0, own.1))
    }
}
/// The value of the first object with this tag.
pub fn find(raw: &[u8], tag: u32) -> Option<&[u8]> {
    Objects(raw).find(|own| own.0 == tag).map(|own| own.1)
}
/// The value of an object inside of others.
pub fn inside<'a>(raw: &'a [u8], path: &[u32]) -> Option<&'a [u8]> {
    path.iter().try_fold(raw, |raw, tag| find(raw, *tag))
}

#[test]
fn objects_of_every_length() {
    for size in [0, 1, 127, 128, 255, 256, 65535, 65536] {
        let body = vec![7; size];
        let raw = [value(0x5f50, &body), value(0x91, &[1])].concat();
        let all: Vec<_> = Objects(&raw).collect();
        assert_eq!(all, [(0x5f50, &body[..]), (0x91, &[1][..])]);
    }
    // The end of one that is too short is no value.
    assert_eq!(Objects(&[0x91, 5, 1]).next(), None);
    assert_eq!(Objects(&[0x5f]).next(), None);
    assert_eq!(Objects(&[0x91, 0x85, 0, 0, 0, 0, 1, 1]).next(), None);
    assert_eq!(Objects(&[0x5f, 0x81, 0x81, 0x81, 1, 0]).next(), None);
    let nested = value(0x7f49, &value(0x86, b"point"));
    assert_eq!(inside(&nested, &[0x7f49, 0x86]), Some(&b"point"[..]));
}
