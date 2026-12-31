//! The Basic Encoding Rules (X.690 section 8), which messages may use where certificates may not:
//! lengths that only an end mark tells, and strings in pieces.
use bu_cipher::der::{value, Der};

/// The most elements inside of each other.
const DEEPEST: usize = 64;

/// The bytes of the first tag, and the length behind it. No length stands for one that an end mark
/// tells.
fn head(raw: &[u8]) -> Option<(usize, usize, Option<usize>)> {
    let first = *raw.first()?;
    let mut tag = 1;
    if first & 31 == 31 {
        while *raw.get(tag)? > 127 {
            tag += 1;
        }
        tag += 1;
    }
    let size = *raw.get(tag)?;
    let at = tag + 1;
    let (head, length) = match size {
        0..128 => (at, Some(usize::from(size))),
        128 => (at, None),
        _ => {
            let count = usize::from(size & 127);
            let bytes = raw.get(at..at + count)?;
            let zeros = bytes.iter().take_while(|b| **b == 0).count();
            let own = &bytes[zeros..];
            if own.len() > 4 {
                return None;
            }
            let length = own.iter().fold(0, |n, b| n << 8 | usize::from(*b));
            (at + count, Some(length))
        }
    };
    let rest = raw.len() - head;
    let holds = match length {
        Some(length) => length <= rest,
        None => first & 32 != 0 && rest >= 2,
    };
    holds.then_some((tag, head, length))
}
/// Put the first element of these bytes in the way of DER, and give how many bytes it had.
fn element(raw: &[u8], depth: usize, out: &mut Vec<u8>) -> Option<usize> {
    if depth > DEEPEST {
        return None;
    }
    let (tag, head, length) = head(raw)?;
    let first = raw[0];
    if first & 32 == 0 {
        let end = head + length?;
        whole(&raw[..tag], &raw[head..end], out);
        return Some(end);
    }
    let mut inside = Vec::new();
    let mut at = head;
    let end = length.map_or(raw.len(), |length| head + length);
    loop {
        match length {
            Some(_) if at == end => break,
            None if raw.get(at..at + 2)? == [0, 0] => {
                at += 2;
                break;
            }
            _ => {}
        }
        // The pieces of a string are strings of the same kind, and what is left of them is theirs.
        if first == 0x24 {
            let mut piece = Vec::new();
            at += element(&raw[at..end], depth + 1, &mut piece)?;
            inside.extend(Der(&piece).read(4)?);
        } else {
            at += element(&raw[at..end], depth + 1, &mut inside)?;
        }
    }
    match first {
        0x24 => whole(&[4], &inside, out),
        _ => whole(&raw[..tag], &inside, out),
    }
    Some(at)
}
fn whole(tag: &[u8], inside: &[u8], out: &mut Vec<u8>) {
    let own = value(tag[0], inside);
    out.extend(tag);
    out.extend(&own[1..]);
}
/// Whether the first element has nothing that DER would write in another way. Gives its size.
fn is_plain(raw: &[u8], depth: usize) -> Option<usize> {
    let (tag, head, length) = head(raw)?;
    let length = length?;
    let short = match length {
        0..128 => 1,
        _ => 1 + (usize::BITS - length.leading_zeros()).div_ceil(8) as usize,
    };
    if head - tag != short || raw[0] == 0x24 || depth > DEEPEST {
        return None;
    }
    let end = head + length;
    if raw[0] & 32 != 0 {
        let mut at = head;
        while at < end {
            at += is_plain(&raw[at..end], depth + 1)?;
        }
    }
    Some(end)
}
/// The first element of these bytes as DER would have it. None if it is not whole.
pub fn der(raw: Vec<u8>) -> Option<Vec<u8>> {
    if let Some(size) = is_plain(&raw, 0) {
        let mut raw = raw;
        raw.truncate(size);
        return Some(raw);
    }
    let mut out = Vec::with_capacity(raw.len());
    element(&raw, 0, &mut out)?;
    Some(out)
}
/// What is in a string whose place gives it its type: in one piece, or in several.
pub fn joined(own: &mut Der, tag: u8) -> Option<Vec<u8>> {
    if own.peek()? != tag | 32 {
        return own.read(tag).map(<[u8]>::to_vec);
    }
    let mut pieces = Der(own.read(tag | 32)?);
    let mut out = Vec::new();
    while pieces.peek().is_some() {
        out.extend(pieces.read(4)?);
    }
    Some(out)
}

/// Elements around each other, from the inside to the outside: the tag, and what stands in each
/// ahead of the one before and behind it. A large content is copied once.
pub fn around(content: &[u8], layers: &[(u8, &[u8], &[u8])]) -> Vec<u8> {
    let (mut heads, mut tails) = (Vec::new(), Vec::new());
    for (tag, before, behind) in layers {
        let size = before.len() + heads.len() + content.len() + tails.len() + behind.len();
        let bytes = size.to_be_bytes();
        let zeros = bytes.iter().take_while(|b| **b == 0).count();
        let own = &bytes[zeros..];
        let mut head = vec![*tag];
        if size > 127 {
            head.push(128 | own.len() as u8);
        }
        head.extend(if size == 0 { &[0][..] } else { own });
        heads = [&head, *before, &heads].concat();
        tails.extend(*behind);
    }
    [&heads, content, &tails].concat()
}
/// Bytes that go out in pieces, with an end mark behind them, as programs write that do not know
/// how many there will be.
pub fn pieces(tag: u8, raw: &[u8]) -> Vec<u8> {
    let mut out = vec![tag | 32, 128];
    for own in raw.chunks(1 << 12) {
        out.extend(value(4, own));
    }
    out.extend([0, 0]);
    out
}
/// Parts of an element with an end mark, whose tag is that of others.
pub fn open(tag: u8, parts: &[&[u8]]) -> Vec<u8> {
    [&[tag, 128], &parts.concat()[..], &[0, 0]].concat()
}

#[test]
fn other_ways_to_say_the_same() {
    let want = b"\x30\x09\x04\x03abc\x9f\x81\x01\x00";
    let same: [&[u8]; 4] = [
        want,
        b"\x30\x80\x24\x80\x04\x01a\x24\x04\x04\x02bc\x00\x00\x9f\x81\x01\x00\x00\x00",
        b"\x30\x81\x09\x04\x03abc\x9f\x81\x01\x00",
        b"\x30\x84\x00\x00\x00\x09\x04\x03abc\x9f\x81\x01\x00",
    ];
    for raw in same {
        let more = [raw, b"more"].concat();
        assert_eq!(der(more).as_deref(), Some(&want[..]), "{raw:x?}");
    }
    let bad: [&[u8]; 7] = [
        b"",
        b"\x30",
        b"\x30\x05\x04\x01a",
        b"\x30\x80\x04\x01a",
        b"\x30\x80\x04\x01a\x00",
        b"\x04\x80a\x00\x00",
        b"\x24\x03\x02\x01a",
    ];
    for raw in bad {
        assert_eq!(der(raw.to_vec()), None, "{raw:x?}");
    }
    let deep = |many: usize| [[0x30, 128].repeat(many), [0, 0].repeat(many)].concat();
    assert!(der(deep(64)).is_some() && der(deep(100_000)).is_none());
    let long = vec![7; 10_000];
    for own in [&long[..], &long[..127], &long[..128], &[]] {
        let inner = [&b"ab"[..], &value(4, own), b"c"].concat();
        let whole = around(own, &[(4, &[], &[]), (48, b"ab", b"c"), (0xa0, b"", b"d")]);
        assert_eq!(
            whole,
            value(0xa0, &[value(48, &inner), b"d".to_vec()].concat())
        );
    }
    assert_eq!(der(pieces(4, &long)), Some(value(4, &long)));
}
