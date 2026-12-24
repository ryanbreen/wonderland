//! The packets of QUIC and what protects them (RFC 9000 section 17, and RFC
//! 9001 section 5).
use crate::wire::{put, Input};
use bu_tls::quic::{Keys, Level};

/// The only version that this side speaks (RFC 9000 section 15).
pub(crate) const VERSION: u32 = 1;
/// The bytes that a protected packet has more than its payload.
pub(crate) const TAG: usize = 16;

/// The start of a packet, which RFC 8999 keeps the same in every version for
/// packets with a long header.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Head<'a> {
    pub(crate) kind: Kind<'a>,
    pub(crate) to: &'a [u8],
    pub(crate) from: &'a [u8],
    /// Where the packet number is, and where the packet ends.
    pub(crate) number: usize,
    pub(crate) end: usize,
}
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Kind<'a> {
    /// A packet with frames. An Initial one has a token too.
    Data(Level, &'a [u8]),
    /// Early data, which this side never has keys for.
    Early,
    /// A token and the tag.
    Retry(&'a [u8], [u8; 16]),
    /// The versions that the server speaks.
    Versions(&'a [u8]),
    /// A version that this side does not speak.
    Unknown,
}
impl<'a> Head<'a> {
    /// Read the first packet of a datagram. `id` is how many bytes a short
    /// header has for the connection ID that this side chose.
    pub(crate) fn read(whole: &'a [u8], id: usize) -> Option<Self> {
        let mut input = Input(whole);
        let first = input.byte()?;
        let at = |input: &Input| whole.len() - input.0.len();
        if first & 0x80 == 0 {
            let to = input.take(id as u64)?;
            return (first & 0x40 != 0).then_some(Self {
                kind: Kind::Data(Level::Application, &[]),
                to,
                from: &[],
                number: at(&input),
                end: whole.len(),
            });
        }
        let version = input.fixed(4)? as u32;
        let count = input.byte()?;
        let to = input.take(count.into())?;
        let count = input.byte()?;
        let from = input.take(count.into())?;
        let simple = |kind| Self {
            kind,
            to,
            from,
            number: 0,
            end: whole.len(),
        };
        match version {
            0 => return Some(simple(Kind::Versions(input.0))),
            VERSION => {}
            _ => return Some(simple(Kind::Unknown)),
        }
        // From here on, the rules of version 1 count.
        if first & 0x40 == 0 || to.len() > 20 || from.len() > 20 {
            return None;
        }
        let kind = match first >> 4 & 3 {
            0 => Kind::Data(Level::Initial, input.vector()?),
            1 => Kind::Early,
            2 => Kind::Data(Level::Handshake, &[]),
            _ => {
                let count = input.0.len().checked_sub(TAG)?;
                let token = input.take(count as u64)?;
                return Some(simple(Kind::Retry(token, input.0.try_into().ok()?)));
            }
        };
        let count = input.number()?;
        let number = at(&input);
        let end = usize::try_from(count).ok()?.checked_add(number)?;
        (end <= whole.len()).then_some(Self {
            kind,
            to,
            from,
            number,
            end,
        })
    }
}

/// How many bytes a packet number takes, when the other side is known to have
/// all packets up to `acknowledged` (RFC 9000 appendix A.2).
pub(crate) fn number_size(number: u64, acknowledged: Option<u64>) -> usize {
    let open = acknowledged.map_or(number + 1, |last| number - last);
    match open {
        0..0x80 => 1,
        0x80..0x8000 => 2,
        0x8000..0x80_0000 => 3,
        _ => 4,
    }
}
/// The whole packet number, from its last bytes and the largest one so far
/// (RFC 9000 appendix A.3).
pub(crate) fn whole_number(largest: Option<u64>, short: u64, size: usize) -> u64 {
    let expected = largest.map_or(0, |n| n + 1);
    let window = 1u64 << (8 * size);
    let near = expected & !(window - 1) | short;
    if near + window / 2 <= expected && near < (1 << 62) - window {
        near + window
    } else if near > expected + window / 2 && near >= window {
        near - window
    } else {
        near
    }
}

/// Remove the protection of a header (RFC 9001 section 5.4). The result is the
/// last bytes of the packet number, and how many they are.
pub(crate) fn reveal(packet: &mut [u8], at: usize, keys: &Keys) -> Option<(u64, usize)> {
    let sample = packet.get(at + 4..at + 20)?.try_into().ok()?;
    let mask = keys.mask(&sample);
    packet[0] ^= mask[0] & if packet[0] & 0x80 != 0 { 15 } else { 31 };
    let size = usize::from(packet[0] & 3) + 1;
    for (byte, mask) in packet[at..at + size].iter_mut().zip(&mask[1..]) {
        *byte ^= mask;
    }
    Some((Input(&packet[at..]).fixed(size)?, size))
}

/// A packet under construction at the end of a datagram. After its header come
/// its frames, and then the room for its tag.
pub(crate) struct Draft {
    pub(crate) level: Level,
    pub(crate) number: u64,
    start: usize,
    /// Where the length of a long header is.
    length: Option<usize>,
    at: usize,
    pub(crate) payload: usize,
}
impl Draft {
    /// Begin a packet. `turn` is the phase of the keys.
    pub(crate) fn begin(
        out: &mut Vec<u8>,
        level: Level,
        (to, from): (&[u8], &[u8]),
        token: &[u8],
        (number, acknowledged): (u64, Option<u64>),
        turn: bool,
    ) -> Self {
        let start = out.len();
        let size = number_size(number, acknowledged);
        let mut length = None;
        let low = size as u8 - 1;
        if level == Level::Application {
            out.push(0x40 | u8::from(turn) << 2 | low);
            out.extend(to);
        } else {
            let kind = if level == Level::Initial { 0 } else { 0x20 };
            out.push(0xc0 | kind | low);
            out.extend(VERSION.to_be_bytes());
            for id in [to, from] {
                out.push(id.len() as u8);
                out.extend(id);
            }
            if level == Level::Initial {
                put(out, token.len() as u64);
                out.extend(token);
            }
            // The length takes two bytes, whatever it is.
            length = Some(out.len());
            out.extend([0, 0]);
        }
        let at = out.len();
        out.extend(&number.to_be_bytes()[8 - size..]);
        Self {
            level,
            number,
            start,
            length,
            at,
            payload: out.len(),
        }
    }
    /// Fill the packet with padding until the datagram, with the tag, has at
    /// least this size, and the packet enough for a sample.
    pub(crate) fn pad(&self, out: &mut Vec<u8>, size: usize) {
        let least = (self.at + 4).max(size.saturating_sub(TAG));
        if out.len() < least {
            out.resize(least, 0);
        }
    }
    /// End the packet: fill in its length and protect it. The result is its
    /// size.
    pub(crate) fn seal(&self, out: &mut Vec<u8>, keys: &Keys) -> usize {
        if let Some(length) = self.length {
            let count = (out.len() - self.at + TAG) as u16;
            out[length..length + 2].copy_from_slice(&(count | 0x4000).to_be_bytes());
        }
        let (header, payload) = out[self.start..].split_at_mut(self.payload - self.start);
        let tag = keys.seal(self.number, header, payload);
        out.extend(tag);
        let sample = out[self.at + 4..self.at + 20].try_into().unwrap();
        let mask = keys.mask(&sample);
        out[self.start] ^= mask[0] & if self.length.is_some() { 15 } else { 31 };
        for (byte, mask) in out[self.at..self.payload].iter_mut().zip(&mask[1..]) {
            *byte ^= mask;
        }
        out.len() - self.start
    }
}

#[cfg(test)]
pub(crate) fn hex(text: &str) -> Vec<u8> {
    let digits: Vec<u32> = text.chars().filter_map(|c| c.to_digit(16)).collect();
    digits.chunks(2).map(|p| (p[0] << 4 | p[1]) as u8).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RFC 9001 appendices A.2 and A.3, both ways.
    #[test]
    fn initial_packets() {
        let (client, server) = Keys::initial(&hex("8394c8f03e515708"));
        let client_hello = include_str!("vectors/client.txt");
        let server_hello = include_str!("vectors/server.txt");
        for (keys, text, to, from, number, padded) in [
            (client, client_hello, "8394c8f03e515708", "", 2, 1200),
            (server, server_hello, "", "f067a5502a4262b5", 1, 0),
        ] {
            let mut texts = text.split("\n\n").map(hex);
            let (frames, mut packet) = (texts.next().unwrap(), texts.next().unwrap());
            let head = Head::read(&packet, 0).unwrap();
            assert_eq!(head.kind, Kind::Data(Level::Initial, &[]));
            assert_eq!((head.to, head.from), (&hex(to)[..], &hex(from)[..]));
            assert_eq!(head.end, packet.len());
            let at = head.number;
            let sealed = packet.clone();
            let (short, size) = reveal(&mut packet, at, &keys).unwrap();
            assert_eq!(short, number);
            let (header, payload) = packet.split_at_mut(at + size);
            let count = keys.open(number, header, payload).unwrap();
            assert_eq!(payload[..frames.len()], frames);
            assert!(payload[frames.len()..count].iter().all(|b| *b == 0));

            // The packet number here takes as few bytes as it can, so its
            // size in the vector stands in for the number.
            let mut out = header.to_vec();
            let draft = Draft {
                level: Level::Initial,
                number,
                start: 0,
                length: Some(at - 2),
                at,
                payload: out.len(),
            };
            out.extend(&frames);
            draft.pad(&mut out, padded);
            draft.seal(&mut out, &keys);
            assert_eq!(out, sealed);
        }
    }

    /// RFC 9000 appendices A.2 and A.3.
    #[test]
    fn packet_numbers() {
        assert_eq!(number_size(0xac5c02, Some(0xabe8b3)), 2);
        assert_eq!(number_size(0xace8fe, Some(0xabe8b3)), 3);
        assert_eq!(whole_number(Some(0xa82f30ea), 0x9b32, 2), 0xa82f9b32);
        for number in [0u64, 1, 127, 128, 255, 256, 65_535, 65_536, 1 << 40] {
            for back in [1, 2, 100, 127, 128, 30_000, 32_768, 8_000_000] {
                let last = number.checked_sub(back);
                if last.is_none() && number > 1 << 30 {
                    continue;
                }
                let size = number_size(number, last);
                let short = number & ((1 << (8 * size)) - 1);
                assert_eq!(whole_number(last, short, size), number);
            }
        }
    }

    #[test]
    fn heads() {
        // A version that a server made up to test clients (section 15).
        let other = hex("c01a2a3a4a 02 0102 01 03 ffff");
        let head = Head::read(&other, 0).unwrap();
        assert_eq!((head.kind, head.to), (Kind::Unknown, &[1, 2][..]));
        let list = hex("80 00000000 00 01 03 00000001 1a2a3a4a");
        let head = Head::read(&list, 0).unwrap();
        assert_eq!(head.kind, Kind::Versions(&list[8..]));
        let retry = hex("ff000000010008f067a5502a4262b5746f6b656e04a265ba2eff4d829058fb3f0f2496ba");
        let head = Head::read(&retry, 0).unwrap();
        let tag = retry[retry.len() - 16..].try_into().unwrap();
        assert_eq!(head.kind, Kind::Retry(b"token", tag));
        for text in [
            "",
            "40",                       // no room for a connection ID
            "0011",                     // the fixed bit is off
            "c0000000",                 // no version
            "c000000001 15",            // no connection ID
            "c000000001 00 00 05 61",   // a token that is cut off
            "c000000001 00 00 00 4400", // a length without its bytes
            "8000000001 00 00 00 00",   // the fixed bit is off
            "f000000001 00 00 aabb",    // no room for a tag
        ] {
            assert_eq!(Head::read(&hex(text), 1), None, "{text}");
        }
        let long = [&hex("c000000001 15")[..], &[0; 22], &[0, 0]].concat();
        assert_eq!(Head::read(&long, 0), None);
    }
}
