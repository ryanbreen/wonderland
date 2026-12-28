//! The numbers, the frames, and the transport parameters of QUIC (RFC 9000
//! sections 16, 18, and 19).
use crate::{Fault, Ranges};
use std::time::Duration;

/// The codes of section 20.1 that this side uses.
pub(crate) mod code {
    pub(crate) const INTERNAL: u64 = 1;
    pub(crate) const CONNECTION_REFUSED: u64 = 2;
    pub(crate) const FLOW_CONTROL: u64 = 3;
    pub(crate) const STREAM_LIMIT: u64 = 4;
    pub(crate) const STREAM_STATE: u64 = 5;
    pub(crate) const FINAL_SIZE: u64 = 6;
    pub(crate) const FRAME_ENCODING: u64 = 7;
    pub(crate) const PARAMETER: u64 = 8;
    pub(crate) const ID_LIMIT: u64 = 9;
    pub(crate) const PROTOCOL: u64 = 10;
    pub(crate) const INVALID_TOKEN: u64 = 11;
    pub(crate) const APPLICATION: u64 = 12;
    pub(crate) const CRYPTO_BUFFER: u64 = 13;
    pub(crate) const AEAD_LIMIT: u64 = 15;
}

/// The largest number that fits (section 16).
pub const MOST: u64 = (1 << 62) - 1;

/// Append a number of up to 62 bits in as few bytes as it needs.
pub fn put(out: &mut Vec<u8>, value: u64) {
    match value {
        0..64 => out.push(value as u8),
        64..16384 => out.extend((value as u16 | 0x4000).to_be_bytes()),
        16384..0x4000_0000 => out.extend((value as u32 | 0x8000_0000).to_be_bytes()),
        _ => out.extend((value.min(MOST) | 0xc000_0000_0000_0000).to_be_bytes()),
    }
}
/// How many bytes that takes.
pub fn size(value: u64) -> usize {
    match value {
        0..64 => 1,
        64..16384 => 2,
        16384..0x4000_0000 => 4,
        _ => 8,
    }
}

/// Bytes that arrived. Every read stays inside them.
#[derive(Clone, Copy, Debug)]
pub struct Input<'a>(pub &'a [u8]);
impl<'a> Input<'a> {
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub fn byte(&mut self) -> Option<u8> {
        let (&first, rest) = self.0.split_first()?;
        self.0 = rest;
        Some(first)
    }
    pub fn take(&mut self, count: u64) -> Option<&'a [u8]> {
        let (part, rest) = self.0.split_at_checked(usize::try_from(count).ok()?)?;
        self.0 = rest;
        Some(part)
    }
    /// A number of this many bytes, up to eight.
    pub fn fixed(&mut self, count: usize) -> Option<u64> {
        let bytes = self.take(count as u64)?;
        Some(bytes.iter().fold(0, |n, b| n << 8 | u64::from(*b)))
    }
    pub fn number(&mut self) -> Option<u64> {
        let first = *self.0.first()?;
        let count = 1 << (first >> 6);
        Some(self.fixed(count)? & (MOST >> (64 - 8 * count)))
    }
    /// Bytes with their length before them.
    pub fn vector(&mut self) -> Option<&'a [u8]> {
        let count = self.number()?;
        self.take(count)
    }
    fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.take(N as u64)?.try_into().ok()
    }
}

/// A frame as it arrived.
#[derive(Debug, PartialEq)]
pub(crate) enum Frame<'a> {
    Padding,
    Ping,
    Ack {
        /// The largest number that this names.
        largest: u64,
        delay: u64,
        /// What follows of the frame, as `acknowledged` reads it.
        ranges: &'a [u8],
    },
    Reset {
        stream: u64,
        code: u64,
        size: u64,
    },
    Stop {
        stream: u64,
        code: u64,
    },
    Crypto {
        offset: u64,
        data: &'a [u8],
    },
    Token,
    Stream {
        stream: u64,
        offset: u64,
        data: &'a [u8],
        fin: bool,
    },
    MaxData(u64),
    MaxStreamData(u64, u64),
    MaxStreams {
        both: bool,
        count: u64,
    },
    /// The other side would send more, or open more streams.
    Blocked,
    StreamBlocked(u64),
    NewId {
        number: u64,
        retired: u64,
        id: &'a [u8],
        token: [u8; 16],
    },
    RetireId(u64),
    Challenge([u8; 8]),
    Response([u8; 8]),
    Close {
        code: u64,
        application: bool,
    },
    Done,
}
impl<'a> Frame<'a> {
    /// The kind of a frame that belongs in Initial and Handshake packets too
    /// (section 12.4).
    pub(crate) fn early(&self) -> bool {
        matches!(
            self,
            Self::Padding
                | Self::Ping
                | Self::Ack { .. }
                | Self::Crypto { .. }
                | Self::Close {
                    application: false,
                    ..
                }
        )
    }
    /// The kind of a frame that belongs in a packet with early data (section 12.5).
    pub(crate) fn ahead(&self) -> bool {
        !matches!(
            self,
            Self::Ack { .. }
                | Self::Crypto { .. }
                | Self::Done
                | Self::Token
                | Self::Response(_)
                | Self::RetireId(_)
        )
    }
    /// Whether it only finds out something about a path. All others show that
    /// their sender uses the path (section 9.1).
    pub(crate) fn probing(&self) -> bool {
        matches!(
            self,
            Self::Padding | Self::Challenge(_) | Self::Response(_) | Self::NewId { .. }
        )
    }
    /// Whether the other side has to acknowledge it (section 13.2).
    pub(crate) fn eliciting(&self) -> bool {
        !matches!(self, Self::Padding | Self::Ack { .. } | Self::Close { .. })
    }
    pub(crate) fn read(input: &mut Input<'a>) -> Result<Self, Fault> {
        let whole = *input;
        let kind = input.number();
        // Section 12.4: a kind takes as few bytes as it can.
        let short = kind.is_some_and(|kind| size(kind) == whole.0.len() - input.0.len());
        let frame = kind.filter(|_| short).and_then(|k| Self::body(k, input));
        frame.ok_or(Fault::Broken(code::FRAME_ENCODING, "invalid frame"))
    }
    fn body(kind: u64, input: &mut Input<'a>) -> Option<Self> {
        Some(match kind {
            0 => {
                // A run of them counts as one.
                let end = input.0.iter().position(|b| *b != 0);
                input.0 = &input.0[end.unwrap_or(input.0.len())..];
                Self::Padding
            }
            1 => Self::Ping,
            2 | 3 => {
                let largest = input.number()?;
                let delay = input.number()?;
                let start = input.0;
                let more = input.number()?;
                input.number()?;
                for _ in 0..more {
                    input.number()?;
                    input.number()?;
                }
                let ranges = &start[..start.len() - input.0.len()];
                if kind == 3 {
                    for _ in 0..3 {
                        input.number()?;
                    }
                }
                Self::Ack {
                    largest,
                    delay,
                    ranges,
                }
            }
            4 => Self::Reset {
                stream: input.number()?,
                code: input.number()?,
                size: input.number()?,
            },
            5 => Self::Stop {
                stream: input.number()?,
                code: input.number()?,
            },
            6 => {
                let offset = input.number()?;
                let data = input.vector()?;
                (offset + data.len() as u64 <= MOST).then_some(())?;
                Self::Crypto { offset, data }
            }
            7 => {
                (!input.vector()?.is_empty()).then_some(())?;
                Self::Token
            }
            8..=15 => {
                let stream = input.number()?;
                let offset = if kind & 4 != 0 { input.number()? } else { 0 };
                let data = if kind & 2 != 0 {
                    input.vector()?
                } else {
                    std::mem::take(&mut input.0)
                };
                (offset + data.len() as u64 <= MOST).then_some(())?;
                Self::Stream {
                    stream,
                    offset,
                    data,
                    fin: kind & 1 != 0,
                }
            }
            16 => Self::MaxData(input.number()?),
            17 => Self::MaxStreamData(input.number()?, input.number()?),
            18 | 19 => {
                let count = input.number()?;
                (count <= 1 << 60).then_some(())?;
                Self::MaxStreams {
                    both: kind == 18,
                    count,
                }
            }
            20 => {
                input.number()?;
                Self::Blocked
            }
            21 => {
                let stream = input.number()?;
                input.number()?;
                Self::StreamBlocked(stream)
            }
            22 | 23 => {
                (input.number()? <= 1 << 60).then_some(())?;
                Self::Blocked
            }
            24 => {
                let (number, retired) = (input.number()?, input.number()?);
                let count = input.byte()?;
                (retired <= number && (1..=20).contains(&count)).then_some(())?;
                Self::NewId {
                    number,
                    retired,
                    id: input.take(count.into())?,
                    token: input.array()?,
                }
            }
            25 => Self::RetireId(input.number()?),
            26 => Self::Challenge(input.array()?),
            27 => Self::Response(input.array()?),
            28 | 29 => {
                let code = input.number()?;
                if kind == 28 {
                    input.number()?;
                }
                input.vector()?;
                Self::Close {
                    code,
                    application: kind == 29,
                }
            }
            30 => Self::Done,
            _ => return None,
        })
    }
}
/// The ranges of an ACK frame, the newest first, each with its two ends. The
/// count of them is limited by the packet they came in.
pub(crate) fn acknowledged(largest: u64, ranges: &[u8]) -> Result<Vec<(u64, u64)>, Fault> {
    let read = || {
        let mut input = Input(ranges);
        let more = input.number()?;
        let mut end = largest;
        let mut start = end.checked_sub(input.number()?)?;
        let mut out = vec![(start, end)];
        for _ in 0..more {
            // Section 19.3.1.
            end = start.checked_sub(input.number()?)?.checked_sub(2)?;
            start = end.checked_sub(input.number()?)?;
            out.push((start, end));
        }
        Some(out)
    };
    read().ok_or(Fault::Broken(code::FRAME_ENCODING, "invalid ranges"))
}
/// Append an ACK frame for the packets that arrived, the newest ranges first,
/// as many of them as fit.
pub(crate) fn acknowledge(out: &mut Vec<u8>, seen: &Ranges, delay: u64, room: usize) {
    let mut ranges = seen.iter().rev();
    let Some((start, end)) = ranges.next() else {
        return;
    };
    let from = out.len();
    out.push(2);
    put(out, end - 1);
    put(out, delay);
    let mut rows = Vec::new();
    let (mut count, mut last) = (0, start);
    for (start, end) in ranges {
        let row = [last - end - 1, end - start - 1];
        let cost: usize = row.iter().map(|n| size(*n)).sum();
        if out.len() - from + rows.len() + cost + 16 > room {
            break;
        }
        row.iter().for_each(|n| put(&mut rows, *n));
        (count, last) = (count + 1, start);
    }
    put(out, count);
    put(out, end - start - 1);
    out.extend(rows);
}

/// What each side says about itself in the handshake (section 18.2).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Parameters {
    /// Zero is no limit.
    pub(crate) idle: Duration,
    pub(crate) largest: u64,
    pub(crate) data: u64,
    /// For the streams that this side opened, for those that the other side
    /// opened, and for those that go one way.
    pub(crate) own_stream: u64,
    pub(crate) their_stream: u64,
    pub(crate) one_way: u64,
    /// How many streams the other side may open, of both kinds.
    pub(crate) both_ways: u64,
    pub(crate) ways: u64,
    pub(crate) exponent: u64,
    pub(crate) delay: Duration,
    pub(crate) ids: u64,
    /// The connection IDs that the handshake used (section 7.3).
    pub(crate) first: Option<Vec<u8>>,
    pub(crate) source: Option<Vec<u8>>,
    pub(crate) retry: Option<Vec<u8>>,
    pub(crate) token: Option<[u8; 16]>,
}
impl Default for Parameters {
    fn default() -> Self {
        Self {
            idle: Duration::ZERO,
            largest: 65527,
            data: 0,
            own_stream: 0,
            their_stream: 0,
            one_way: 0,
            both_ways: 0,
            ways: 0,
            exponent: 3,
            delay: Duration::from_millis(25),
            ids: 2,
            first: None,
            source: None,
            retry: None,
            token: None,
        }
    }
}
impl Parameters {
    pub(crate) fn write(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for (id, value) in [
            (1, self.idle.as_millis() as u64),
            (3, self.largest),
            (4, self.data),
            (5, self.own_stream),
            (6, self.their_stream),
            (7, self.one_way),
            (8, self.both_ways),
            (9, self.ways),
            (11, self.delay.as_millis() as u64),
            (14, self.ids),
        ] {
            put(&mut out, id);
            put(&mut out, size(value) as u64);
            put(&mut out, value);
        }
        let token = self.token.as_ref().map(|token| &token[..]);
        for (id, value) in [
            (0, self.first.as_deref()),
            (2, token),
            (15, self.source.as_deref()),
            (16, self.retry.as_deref()),
        ] {
            if let Some(value) = value {
                put(&mut out, id);
                put(&mut out, value.len() as u64);
                out.extend(value);
            }
        }
        out
    }
    /// Read those of the other side. `server` tells which side that is.
    pub(crate) fn read(data: &[u8], server: bool) -> Result<Self, Fault> {
        let bad = Fault::Broken(code::PARAMETER, "invalid transport parameters");
        let mut new = Self::default();
        let mut seen = Vec::new();
        let mut input = Input(data);
        while !input.is_empty() {
            let id = input.number().ok_or(bad)?;
            let value = input.vector().ok_or(bad)?;
            if seen.contains(&id) || seen.len() == 64 {
                return Err(bad);
            }
            seen.push(id);
            let number = || {
                let mut value = Input(value);
                let number = value.number().filter(|_| value.is_empty());
                number.ok_or(bad)
            };
            let name = || (value.len() <= 20).then(|| value.to_vec()).ok_or(bad);
            let ensure = |ok: bool| if ok { Ok(()) } else { Err(bad) };
            match id {
                1 => new.idle = Duration::from_millis(number()?),
                3 => new.largest = number()?,
                4 => new.data = number()?,
                5 => new.own_stream = number()?,
                6 => new.their_stream = number()?,
                7 => new.one_way = number()?,
                8 => new.both_ways = number()?,
                9 => new.ways = number()?,
                10 => new.exponent = number()?,
                11 => new.delay = Duration::from_millis(number()?),
                12 => ensure(value.is_empty())?,
                14 => new.ids = number()?,
                15 => new.source = Some(name()?),
                0 | 2 | 13 | 16 if !server => return Err(bad),
                0 => new.first = Some(name()?),
                2 => new.token = Some(value.try_into().map_err(|_| bad)?),
                16 => new.retry = Some(name()?),
                // Another address of the server, which this client leaves
                // alone, and what later documents added.
                _ => {}
            }
        }
        let fits = new.largest >= 1200
            && new.exponent <= 20
            && new.delay < Duration::from_millis(1 << 14)
            && new.ids >= 2
            && new.both_ways <= 1 << 60
            && new.ways <= 1 << 60;
        if fits {
            Ok(new)
        } else {
            Err(bad)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RFC 9000 appendix A.1.
    #[test]
    fn numbers() {
        for (bytes, value) in [
            (
                &b"\xc2\x19\x7c\x5e\xff\x14\xe8\x8c"[..],
                151_288_809_941_952_652,
            ),
            (b"\x9d\x7f\x3e\x7d", 494_878_333),
            (b"\x7b\xbd", 15293),
            (b"\x25", 37),
        ] {
            let mut out = Vec::new();
            put(&mut out, value);
            assert_eq!(out, bytes);
            assert_eq!(out.len(), size(value));
            assert_eq!(Input(bytes).number(), Some(value));
            assert_eq!(Input(&bytes[..bytes.len() - 1]).number(), None);
        }
        assert_eq!(Input(b"\x40\x25").number(), Some(37));
        for value in [0, 63, 64, 16383, 16384, 0x3fff_ffff, 0x4000_0000, MOST] {
            let mut out = Vec::new();
            put(&mut out, value);
            assert_eq!(Input(&out).number(), Some(value));
        }
    }

    #[test]
    fn ranges_come_back() {
        let mut seen = Ranges::default();
        for number in [0, 1, 2, 5, 9, 10, 700] {
            seen.add(number, number + 1);
        }
        let mut out = Vec::new();
        acknowledge(&mut out, &seen, 9, 1200);
        let mut input = Input(&out);
        let Ok(Frame::Ack {
            largest,
            delay,
            ranges,
        }) = Frame::read(&mut input)
        else {
            panic!("{out:?}");
        };
        assert!(input.is_empty() && delay == 9);
        let want = vec![(700, 700), (9, 10), (5, 5), (0, 2)];
        assert_eq!(acknowledged(largest, ranges).unwrap(), want);
        // Without room, the oldest stay out.
        out.clear();
        acknowledge(&mut out, &seen, 9, 26);
        let Ok(Frame::Ack { ranges, .. }) = Frame::read(&mut Input(&out)) else {
            panic!("{out:?}");
        };
        let some = acknowledged(700, ranges).unwrap();
        assert_eq!(some, want[..some.len()]);
        assert!(some.len() < want.len());
    }

    #[test]
    fn hostile_frames() {
        for bytes in [
            &b"\x40\x01"[..],                                 // a kind in two bytes
            b"\x1f",                                          // an unknown kind
            b"\x02\x05\x00\xff",                              // more ranges than bytes
            b"\x06\x00\x05abc",                               // data that is cut off
            b"\x07\x00",                                      // an empty token
            b"\x0f\x00\xff\xff\xff\xff\xff\xff\xff\xff\x01a", // past the last offset
            b"\x12\xd0\x00\x00\x00\x00\x00\x00\x01",          // too many streams
            b"\x18\x01\x02\x04abcd0123456789abcdef",          // retires itself
            b"\x18\x01\x00\x00",                              // no connection ID
            b"\x18\x01\x00\x15",                              // one of 21 bytes
        ] {
            assert!(Frame::read(&mut Input(bytes)).is_err(), "{bytes:?}");
        }
        // Ranges below zero.
        assert!(acknowledged(3, b"\x00\x04").is_err());
        assert!(acknowledged(3, b"\x01\x01\x01\x00").is_err());
    }

    #[test]
    fn parameters_come_back() {
        let own = Parameters {
            idle: Duration::from_secs(30),
            data: 1 << 20,
            source: Some(vec![]),
            first: Some(vec![1; 8]),
            token: Some([7; 16]),
            ..Parameters::default()
        };
        assert_eq!(Parameters::read(&own.write(), true).unwrap(), own);
        // A client has no such token.
        assert!(Parameters::read(&own.write(), false).is_err());
        for bytes in [
            &b"\x01\x01"[..],            // no value
            b"\x01\x02\x05\x00",         // a value with more behind it
            b"\x01\x00",                 // no number
            b"\x04\x01\x05\x04\x01\x05", // twice
            b"\x03\x02\x44\xaf",         // datagrams of less than 1200 bytes
            b"\x0a\x01\x15",             // an exponent of 21
            b"\x0b\x04\x80\x00\x40\x00", // a delay of 2^14
            b"\x0e\x01\x01",             // one connection ID
            b"\x0c\x01\x00",             // a flag with a value
            b"\x02\x01\x00",             // a short token
        ] {
            assert!(Parameters::read(bytes, true).is_err(), "{bytes:?}");
        }
        // Unknown ones mean nothing.
        assert!(Parameters::read(b"\x40\x7f\x02ab", true).is_ok());
    }
}
