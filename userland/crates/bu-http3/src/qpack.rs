//! The header compression of HTTP/3 (RFC 9204).
use crate::{code, Fault};
use bu_http::fields::{Field, LIST, OVERHEAD};
use bu_http::h2::hpack::Huffman;
use std::collections::VecDeque;

/// Appendix A.
const FIXED: [(&str, &str); 99] = [
    (":authority", ""),
    (":path", "/"),
    ("age", "0"),
    ("content-disposition", ""),
    ("content-length", "0"),
    ("cookie", ""),
    ("date", ""),
    ("etag", ""),
    ("if-modified-since", ""),
    ("if-none-match", ""),
    ("last-modified", ""),
    ("link", ""),
    ("location", ""),
    ("referer", ""),
    ("set-cookie", ""),
    (":method", "CONNECT"),
    (":method", "DELETE"),
    (":method", "GET"),
    (":method", "HEAD"),
    (":method", "OPTIONS"),
    (":method", "POST"),
    (":method", "PUT"),
    (":scheme", "http"),
    (":scheme", "https"),
    (":status", "103"),
    (":status", "200"),
    (":status", "304"),
    (":status", "404"),
    (":status", "503"),
    ("accept", "*/*"),
    ("accept", "application/dns-message"),
    ("accept-encoding", "gzip, deflate, br"),
    ("accept-ranges", "bytes"),
    ("access-control-allow-headers", "cache-control"),
    ("access-control-allow-headers", "content-type"),
    ("access-control-allow-origin", "*"),
    ("cache-control", "max-age=0"),
    ("cache-control", "max-age=2592000"),
    ("cache-control", "max-age=604800"),
    ("cache-control", "no-cache"),
    ("cache-control", "no-store"),
    ("cache-control", "public, max-age=31536000"),
    ("content-encoding", "br"),
    ("content-encoding", "gzip"),
    ("content-type", "application/dns-message"),
    ("content-type", "application/javascript"),
    ("content-type", "application/json"),
    ("content-type", "application/x-www-form-urlencoded"),
    ("content-type", "image/gif"),
    ("content-type", "image/jpeg"),
    ("content-type", "image/png"),
    ("content-type", "text/css"),
    ("content-type", "text/html; charset=utf-8"),
    ("content-type", "text/plain"),
    ("content-type", "text/plain;charset=utf-8"),
    ("range", "bytes=0-"),
    ("strict-transport-security", "max-age=31536000"),
    (
        "strict-transport-security",
        "max-age=31536000; includesubdomains",
    ),
    (
        "strict-transport-security",
        "max-age=31536000; includesubdomains; preload",
    ),
    ("vary", "accept-encoding"),
    ("vary", "origin"),
    ("x-content-type-options", "nosniff"),
    ("x-xss-protection", "1; mode=block"),
    (":status", "100"),
    (":status", "204"),
    (":status", "206"),
    (":status", "302"),
    (":status", "400"),
    (":status", "403"),
    (":status", "421"),
    (":status", "425"),
    (":status", "500"),
    ("accept-language", ""),
    ("access-control-allow-credentials", "FALSE"),
    ("access-control-allow-credentials", "TRUE"),
    ("access-control-allow-headers", "*"),
    ("access-control-allow-methods", "get"),
    ("access-control-allow-methods", "get, post, options"),
    ("access-control-allow-methods", "options"),
    ("access-control-expose-headers", "content-length"),
    ("access-control-request-headers", "content-type"),
    ("access-control-request-method", "get"),
    ("access-control-request-method", "post"),
    ("alt-svc", "clear"),
    ("authorization", ""),
    (
        "content-security-policy",
        "script-src 'none'; object-src 'none'; base-uri 'none'",
    ),
    ("early-data", "1"),
    ("expect-ct", ""),
    ("forwarded", ""),
    ("if-range", ""),
    ("origin", ""),
    ("purpose", "prefetch"),
    ("server", ""),
    ("timing-allow-origin", "*"),
    ("upgrade-insecure-requests", "1"),
    ("user-agent", ""),
    ("x-forwarded-for", ""),
    ("x-frame-options", "deny"),
    ("x-frame-options", "sameorigin"),
];

/// The most bytes of the dynamic table, and how many streams may wait for it.
pub const CAPACITY: u64 = 4096;
pub const BLOCKED: u64 = 16;

const fn block(reason: &'static str) -> Fault {
    Fault::Protocol(code::QPACK_DECOMPRESSION, reason)
}
const fn instruction(reason: &'static str) -> Fault {
    Fault::Protocol(code::QPACK_ENCODER, reason)
}

/// Why something could not be read: its end is missing, or it is wrong.
#[derive(Clone, Copy, Debug)]
enum Bad {
    Cut,
    Wrong,
}
/// An integer with this many bits in its first byte (RFC 7541 section 5.1).
fn number(input: &mut &[u8], bits: u32) -> Result<u64, Bad> {
    let mut byte = || {
        let (&first, rest) = input.split_first().ok_or(Bad::Cut)?;
        *input = rest;
        Ok(u64::from(first))
    };
    let mask = (1 << bits) - 1;
    let mut value = byte()? & mask;
    if value < mask {
        return Ok(value);
    }
    // Section 4.1.1: up to 62 bits.
    for shift in (0..63).step_by(7) {
        let next = byte()?;
        value = value.checked_add((next & 127) << shift).ok_or(Bad::Wrong)?;
        if next < 128 {
            return if value >> 62 == 0 {
                Ok(value)
            } else {
                Err(Bad::Wrong)
            };
        }
    }
    Err(Bad::Wrong)
}

/// The dynamic table, as the server builds it.
pub struct Decoder {
    huffman: Huffman,
    /// The newest entry comes first.
    table: VecDeque<Field>,
    size: u64,
    limit: u64,
    most: u64,
    /// The most bytes of a list of fields, counted as RFC 9114 section 4.2.2 does.
    pub list: usize,
    /// How many entries there ever were, and how many the server knows about.
    inserted: u64,
    known: u64,
    /// The start of an instruction whose end is missing.
    rest: Vec<u8>,
    /// What this side has to say about it.
    out: Vec<u8>,
}
impl Decoder {
    /// `most` is this side's SETTINGS_QPACK_MAX_TABLE_CAPACITY.
    pub fn new(most: u64) -> Self {
        Self {
            huffman: Huffman::default(),
            table: VecDeque::new(),
            size: 0,
            limit: 0,
            most,
            list: LIST,
            inserted: 0,
            known: 0,
            rest: Vec::new(),
            out: Vec::new(),
        }
    }
    /// A string whose first byte has a flag for Huffman's code above `bits`.
    fn text(&self, input: &mut &[u8], bits: u32, most: usize) -> Result<Vec<u8>, Bad> {
        let packed = *input.first().ok_or(Bad::Cut)? >> bits & 1 == 1;
        let size = number(input, bits)?;
        let size = usize::try_from(size).ok().filter(|size| *size <= most);
        let (text, rest) = input
            .split_at_checked(size.ok_or(Bad::Wrong)?)
            .ok_or(Bad::Cut)?;
        *input = rest;
        if packed {
            self.huffman.decode(text).map_err(|_| Bad::Wrong)
        } else {
            Ok(text.to_vec())
        }
    }
    /// The entry with this many newer ones.
    fn entry(&self, newer: u64) -> Result<&Field, Bad> {
        let own = usize::try_from(newer).ok().and_then(|n| self.table.get(n));
        own.ok_or(Bad::Wrong)
    }
    fn fixed(index: u64) -> Result<Field, Bad> {
        let own = usize::try_from(index).ok().and_then(|n| FIXED.get(n));
        let (name, value) = own.ok_or(Bad::Wrong)?;
        Ok((name.as_bytes().to_vec(), value.as_bytes().to_vec()))
    }
    fn evict(&mut self) {
        while self.size > self.limit {
            let Some((name, value)) = self.table.pop_back() else {
                break;
            };
            self.size -= (name.len() + value.len() + OVERHEAD) as u64;
        }
    }
    fn insert(&mut self, field: Field) -> Result<(), Bad> {
        let size = (field.0.len() + field.1.len() + OVERHEAD) as u64;
        // Section 3.2.2.
        if size > self.limit {
            return Err(Bad::Wrong);
        }
        self.size += size;
        self.table.push_front(field);
        self.inserted += 1;
        self.evict();
        Ok(())
    }
    /// Take what arrived on the encoder's stream (section 4.3).
    pub fn instructions(&mut self, data: &[u8]) -> Result<(), Fault> {
        let mut whole = std::mem::take(&mut self.rest);
        whole.extend(data);
        let mut input = &whole[..];
        while !input.is_empty() {
            let mut next = input;
            match self.instruction(&mut next) {
                Ok(()) => input = next,
                Err(Bad::Cut) => break,
                Err(Bad::Wrong) => return Err(instruction("invalid QPACK instruction")),
            }
        }
        self.rest = input.to_vec();
        Ok(())
    }
    fn instruction(&mut self, input: &mut &[u8]) -> Result<(), Bad> {
        let first = input[0];
        // No entry can be larger than the table.
        let most = self.most as usize;
        if first & 0x80 != 0 {
            let index = number(input, 6)?;
            let name = if first & 0x40 != 0 {
                Self::fixed(index)?.0
            } else {
                self.entry(index)?.0.clone()
            };
            let value = self.text(input, 7, most)?;
            self.insert((name, value))
        } else if first & 0x40 != 0 {
            let name = self.text(input, 5, most)?;
            let value = self.text(input, 7, most)?;
            self.insert((name, value))
        } else if first & 0x20 != 0 {
            self.limit = number(input, 5)?;
            self.evict();
            if self.limit > self.most {
                return Err(Bad::Wrong);
            }
            Ok(())
        } else {
            let index = number(input, 5)?;
            let field = self.entry(index)?.clone();
            self.insert(field)
        }
    }
    /// The fields of a whole block (section 4.5). None means that some of its
    /// entries did not arrive yet.
    pub fn decode(&mut self, stream: u64, block: &[u8]) -> Result<Option<Vec<Field>>, Fault> {
        let wrong = |_| self::block("invalid QPACK header block");
        let mut input = block;
        let required = number(&mut input, 8).map_err(wrong)?;
        let required = self.required(required).map_err(wrong)?;
        if required > self.inserted {
            return Ok(None);
        }
        let fields = self.fields(&mut input, required).map_err(wrong)?;
        if required > 0 {
            write(&mut self.out, 0x80, 7, stream);
            self.known = self.known.max(required);
        }
        Ok(Some(fields))
    }
    /// How many entries a block needs, of which it has only the last bits
    /// (section 4.5.1.1).
    fn required(&self, short: u64) -> Result<u64, Bad> {
        if short == 0 {
            return Ok(0);
        }
        let most = self.most / OVERHEAD as u64;
        let full = 2 * most;
        if short > full {
            return Err(Bad::Wrong);
        }
        let top = self.inserted + most;
        let mut count = top / full * full + short - 1;
        if count > top {
            count = count.checked_sub(full).ok_or(Bad::Wrong)?;
        }
        if count == 0 {
            return Err(Bad::Wrong);
        }
        Ok(count)
    }
    fn fields(&self, input: &mut &[u8], required: u64) -> Result<Vec<Field>, Bad> {
        let below = *input.first().ok_or(Bad::Cut)? & 0x80 != 0;
        let delta = number(input, 7)?;
        let base = if below {
            required.checked_sub(delta + 1)
        } else {
            required.checked_add(delta)
        };
        let base = base.ok_or(Bad::Wrong)?;
        // An entry by its number, which has to be one that the block named.
        let entry = |at: Option<u64>| {
            let at = at.filter(|at| *at < required).ok_or(Bad::Wrong)?;
            self.entry(self.inserted - 1 - at).cloned()
        };
        let before = |index: u64| base.checked_sub(index + 1);
        let mut fields = Vec::new();
        let mut total = 0;
        while let Some(&first) = input.first() {
            let field = if first & 0x80 != 0 {
                let index = number(input, 6)?;
                if first & 0x40 != 0 {
                    Self::fixed(index)?
                } else {
                    entry(before(index))?
                }
            } else if first & 0x40 != 0 {
                let index = number(input, 4)?;
                let name = if first & 0x10 != 0 {
                    Self::fixed(index)?.0
                } else {
                    entry(before(index))?.0
                };
                (name, self.text(input, 7, self.list)?)
            } else if first & 0x20 != 0 {
                let name = self.text(input, 3, self.list)?;
                (name, self.text(input, 7, self.list)?)
            } else if first & 0x10 != 0 {
                let index = number(input, 4)?;
                entry(base.checked_add(index))?
            } else {
                let index = number(input, 3)?;
                (
                    entry(base.checked_add(index))?.0,
                    self.text(input, 7, self.list)?,
                )
            };
            total += field.0.len() + field.1.len() + OVERHEAD;
            if total > self.list {
                return Err(Bad::Wrong);
            }
            fields.push(field);
        }
        Ok(fields)
    }
    /// Say that no one reads a stream anymore (section 4.4.2).
    pub fn cancel(&mut self, stream: u64) {
        write(&mut self.out, 0x40, 6, stream);
    }
    /// What the server has to know, for the decoder's stream.
    pub fn answer(&mut self) -> Vec<u8> {
        if self.inserted > self.known {
            write(&mut self.out, 0, 6, self.inserted - self.known);
            self.known = self.inserted;
        }
        std::mem::take(&mut self.out)
    }
}

fn write(out: &mut Vec<u8>, kind: u8, bits: u32, mut value: u64) {
    let mask = (1 << bits) - 1;
    if value < mask {
        return out.push(kind | value as u8);
    }
    out.push(kind | mask as u8);
    value -= mask;
    while value >= 128 {
        out.push(value as u8 | 128);
        value >>= 7;
    }
    out.push(value as u8);
}
/// The block for a list of fields. It uses only the fixed table, so that an
/// encoder has no state. A secret is marked for others to do the same with
/// (section 7.1.3).
pub fn encode<'a>(fields: impl IntoIterator<Item = (&'a [u8], &'a [u8])>) -> Vec<u8> {
    // No entry of the dynamic table is needed.
    let mut out = vec![0, 0];
    for field in fields {
        encode_one(&mut out, field, false);
    }
    out
}
/// The entries of the fixed table.
fn fixed() -> impl Iterator<Item = (u64, (&'static [u8], &'static [u8]))> {
    (0..).zip(FIXED.iter().map(|(n, v)| (n.as_bytes(), v.as_bytes())))
}
/// A field without the dynamic table. `packs` stands for Huffman's code wherever that makes a
/// text shorter.
fn encode_one(out: &mut Vec<u8>, (name, value): (&[u8], &[u8]), packs: bool) {
    if let Some((index, _)) = fixed().find(|(_, entry)| *entry == (name, value)) {
        return write(out, 0xc0, 6, index);
    }
    let secret = matches!(name, b"authorization" | b"proxy-authorization" | b"cookie");
    if let Some((index, _)) = fixed().find(|(_, entry)| entry.0 == name) {
        write(out, 0x50 | u8::from(secret) << 5, 4, index);
    } else {
        text(out, 0x20 | u8::from(secret) << 4, 3, name, packs);
    }
    text(out, 0, 7, value, packs);
}
/// A string whose first byte has a flag for Huffman's code above `bits`.
fn text(out: &mut Vec<u8>, kind: u8, bits: u32, text: &[u8], packs: bool) {
    let size = Huffman::size(text);
    if packs && size < text.len() {
        write(out, kind | 1 << bits, bits, size as u64);
        Huffman::shared().encode(text, out);
    } else {
        write(out, kind, bits, text.len() as u64);
        out.extend(text);
    }
}

/// The fields that many answers have in common, for the table of the client. An entry stays
/// there for good, and no block names one before the client said that it is there, so that none
/// has to wait.
#[derive(Default)]
pub struct Encoder {
    /// How many bytes the client lets the table have, how many are in use by both, and how many
    /// there are.
    allowed: u64,
    limit: u64,
    size: u64,
    table: Vec<Field>,
    /// How many entries the client has.
    known: u64,
    /// The start of an instruction whose end is missing.
    rest: Vec<u8>,
    /// What goes out on the encoder's stream.
    out: Vec<u8>,
}
impl Encoder {
    /// Take the client's SETTINGS_QPACK_MAX_TABLE_CAPACITY. The result tells whether there is a
    /// table.
    pub fn allow(&mut self, most: u64) -> bool {
        self.allowed = most;
        self.limit = most.min(CAPACITY);
        if self.limit > 0 {
            write(&mut self.out, 0x20, 5, self.limit);
        }
        self.limit > 0
    }
    /// The place of a field in the table, if the client has it. One that has none yet gets it
    /// for the next time.
    fn place(&mut self, (name, value): (&[u8], &[u8])) -> Option<u64> {
        const KEPT: [&[u8]; 13] = [
            b"access-control-allow-origin",
            b"alt-svc",
            b"cache-control",
            b"content-encoding",
            b"content-security-policy",
            b"content-type",
            b"permissions-policy",
            b"referrer-policy",
            b"server",
            b"strict-transport-security",
            b"vary",
            b"x-content-type-options",
            b"x-frame-options",
        ];
        if self.limit == 0 || !KEPT.contains(&name) {
            return None;
        }
        let place = self.table.iter().position(|(n, v)| n == name && v == value);
        if let Some(place) = place {
            return Some(place as u64).filter(|place| *place < self.known);
        }
        let size = (name.len() + value.len() + OVERHEAD) as u64;
        if self.size + size > self.limit || fixed().any(|(_, entry)| entry == (name, value)) {
            return None;
        }
        self.size += size;
        match fixed().find(|(_, entry)| entry.0 == name) {
            Some((index, _)) => write(&mut self.out, 0xc0, 6, index),
            None => text(&mut self.out, 0x40, 5, name, true),
        }
        text(&mut self.out, 0, 7, value, true);
        self.table.push((name.to_vec(), value.to_vec()));
        None
    }
    /// The block for a list of fields.
    pub fn encode<'a>(
        &mut self,
        fields: impl IntoIterator<Item = (&'a [u8], &'a [u8])>,
    ) -> Vec<u8> {
        let fields = fields.into_iter().map(|field| (self.place(field), field));
        let fields: Vec<_> = fields.collect();
        let required = fields.iter().filter_map(|(place, _)| Some((*place)? + 1));
        let required = required.max().unwrap_or(0);
        let mut out = Vec::new();
        // Section 4.5.1. The places count back from the last one that the block needs.
        let full = 2 * (self.allowed / OVERHEAD as u64);
        let short = required.checked_rem(full).filter(|_| required > 0);
        write(&mut out, 0, 8, short.map_or(0, |short| short + 1));
        out.push(0);
        for (place, field) in fields {
            match place {
                Some(place) => write(&mut out, 0x80, 6, required - 1 - place),
                None => encode_one(&mut out, field, true),
            }
        }
        out
    }
    /// What the client has to know, for the encoder's stream.
    pub fn instructions(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.out)
    }
    /// Take what arrived on the decoder's stream (section 4.4).
    pub fn answers(&mut self, data: &[u8]) -> Result<(), Fault> {
        let wrong = Fault::Protocol(code::QPACK_DECODER, "invalid QPACK answer");
        let mut whole = std::mem::take(&mut self.rest);
        whole.extend(data);
        let mut input = &whole[..];
        while let Some(&first) = input.first() {
            let mut next = input;
            // Which blocks arrived does not matter to a table that loses nothing.
            let is_count = first & 0xc0 == 0;
            match number(&mut next, if first & 0x80 != 0 { 7 } else { 6 }) {
                Ok(more) if is_count => {
                    let known = self.known.saturating_add(more);
                    if more == 0 || known > self.table.len() as u64 {
                        return Err(wrong);
                    }
                    self.known = known;
                }
                Ok(_) => (),
                Err(Bad::Cut) => break,
                Err(Bad::Wrong) => return Err(wrong),
            }
            input = next;
        }
        self.rest = input.to_vec();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(text: &str) -> Vec<u8> {
        let digits: Vec<u32> = text.chars().filter_map(|c| c.to_digit(16)).collect();
        digits.chunks(2).map(|p| (p[0] << 4 | p[1]) as u8).collect()
    }
    fn field(name: &str, value: &str) -> Field {
        (name.as_bytes().to_vec(), value.as_bytes().to_vec())
    }

    /// Appendix B.
    #[test]
    fn published_examples() {
        let mut own = Decoder::new(CAPACITY);
        let path = field(":path", "/index.html");
        let first = hex("0000 510b 2f69 6e64 6578 2e68 746d 6c");
        assert_eq!(encode([(&path.0[..], &path.1[..])]), first);
        assert_eq!(own.decode(0, &first).unwrap(), Some(vec![path]));
        assert_eq!(own.answer(), b"");

        // The block comes before its entries, whose bytes come one by one.
        let entries = hex("3fbd01 c00f 7777 772e 6578 616d 706c 652e 636f 6d \
             c10c 2f73 616d 706c 652f 7061 7468");
        let block = hex("0381 10 11");
        for byte in entries {
            assert_eq!(own.decode(4, &block).unwrap(), None);
            own.instructions(&[byte]).unwrap();
        }
        assert_eq!((own.size, own.limit), (106, 220));
        let site = field(":authority", "www.example.com");
        let want = vec![site.clone(), field(":path", "/sample/path")];
        assert_eq!(own.decode(4, &block).unwrap(), Some(want));
        assert_eq!(own.answer(), hex("84"));

        let custom = hex("4a63 7573 746f 6d2d 6b65 790c 6375 7374 6f6d 2d76 616c 7565");
        own.instructions(&custom).unwrap();
        assert_eq!((own.answer(), own.size), (hex("01"), 160));

        let block = hex("0500 80 c1 81");
        assert_eq!(own.decode(8, &block).unwrap(), None);
        own.cancel(8);
        assert_eq!(own.answer(), hex("48"));
        own.instructions(&hex("02")).unwrap();
        assert_eq!(own.size, 217);
        let custom = field("custom-key", "custom-value");
        let want = vec![site, field(":path", "/"), custom];
        assert_eq!(own.decode(8, &block).unwrap(), Some(want));

        own.instructions(&hex("810d 6375 7374 6f6d 2d76 616c 7565 32"))
            .unwrap();
        assert_eq!(own.size, 215);
        assert_eq!(own.table[0], field("custom-key", "custom-value2"));
        assert_eq!(own.table.len(), 4);
    }

    #[test]
    fn hostile_blocks() {
        for text in [
            "",
            "00",
            "0000 ff24",                           // the entry after the last fixed one
            "0000 80",                             // an entry that the block does not need
            "0000 10",                             // the same, from the base on
            "0200 80",                             // entries that can never come
            "ff ff ff ff ff ff ff ff ff ff 7f 00", // too many of them
            "0000 5f",                             // a number that is cut off
            "0000 51 05 61",                       // a value that is cut off
            "0000 51 ffffffffffffffffffff7f",
            "0000 27 ff 80 04 61",
        ] {
            let mut own = Decoder::new(CAPACITY);
            let result = own.decode(0, &hex(text));
            assert!(!matches!(result, Ok(Some(_))), "{text} {result:?}");
        }
        for text in [
            "3fe21f",       // more than this side allows
            "c0 00",        // no room before the capacity is set
            "3f61 02",      // nothing to repeat
            "3f61 80 00",   // no such name
            "3f61 ff24 00", // no such fixed name
            "3f61 5fffff7f",
        ] {
            let mut own = Decoder::new(CAPACITY);
            assert!(own.instructions(&hex(text)).is_err(), "{text}");
        }
        // A list that is larger than the limit, made of few bytes.
        let mut own = Decoder::new(CAPACITY);
        own.instructions(&hex("3fe11f")).unwrap();
        let mut entry = hex("c0 7fa91e");
        entry.extend([b'a'; 4008]);
        own.instructions(&entry).unwrap();
        assert_eq!(own.inserted, 1);
        let block = [hex("0200"), vec![0x80; 17]].concat();
        assert!(own.decode(0, &block).is_err());
    }

    #[test]
    fn damaged_blocks() {
        // The size of the instructions, the instructions, and a block.
        let good = [
            "15 3fbd01 c00f 7777 772e 6578 616d 706c 652e 636f 6d 4161 0162 02 \
             0381 10 11",
            "10 3fbd01 4a63 7573 746f 6d2d 6b65 790161 0200 80 81 c1 5f 1d 84 1d75 d0ff",
            "00 0000 d9 5f4d 8821 e98a d9 2a65 2d76 3a03 6162 63",
        ]
        .map(hex);
        bu_damage::run("QPACK", 8_000, 1 << 18, &good, |bytes| {
            let Some((&size, rest)) = bytes.split_first() else {
                return;
            };
            let (entries, block) = rest.split_at(rest.len().min(size.into()));
            let mut own = Decoder::new(CAPACITY);
            for part in entries.chunks(7) {
                if own.instructions(part).is_err() {
                    return;
                }
                assert!(own.size <= CAPACITY && own.table.len() as u64 <= CAPACITY / 32);
            }
            for stream in 0..2 {
                let _ = own.decode(4 * stream, block);
            }
            own.answer();
        });
    }

    #[test]
    fn encoded_fields_come_back() {
        let fields = [
            field(":method", "GET"),
            field(":status", "599"),
            field("cookie", "a=b"),
            field("x-long-name", &"v".repeat(300)),
            field("x", ""),
        ];
        let block = encode(crate::pairs(&fields));
        let mut own = Decoder::new(CAPACITY);
        assert_eq!(own.decode(0, &block).unwrap(), Some(fields.to_vec()));
        // The cookie and no other field is marked.
        assert!(block.windows(2).any(|two| two == [0x75, 3]));
    }

    /// Fields that come again are short once the other side knows them, also when more of them
    /// came than the table holds.
    #[test]
    fn fields_that_come_again() {
        let (mut own, mut other) = (Encoder::default(), Decoder::new(CAPACITY));
        assert!(own.allow(CAPACITY));
        let mut pass = |fields: &[Field], tells: bool| {
            let block = own.encode(crate::pairs(fields));
            // The instructions can come later than the block.
            assert_eq!(other.decode(0, &block).unwrap(), Some(fields.to_vec()));
            other.instructions(&own.instructions()).unwrap();
            for byte in other.answer().chunks(1).filter(|_| tells) {
                own.answers(byte).unwrap();
            }
            block.len()
        };
        let fields = [
            field(":status", "200"),
            field("server", "teapot"),
            field("date", "now"),
            field("x-frame-options", "deny"),
            field("permissions-policy", "camera=()"),
        ];
        let first = pass(&fields, true);
        assert_eq!(pass(&fields, true), 2 + 1 + 1 + 5 + 2 + 1);
        assert!(first > 20);
        for size in 0..100 {
            pass(
                &[field("vary", &"v".repeat(size)), field("server", "teapot")],
                true,
            );
        }
        pass(&fields, true);
        // A client can neither know nothing more nor what is not there.
        for bad in [&b"\0"[..], b"\x3f\x80\x01"] {
            assert!(own.answers(bad).is_err());
        }
    }
}
