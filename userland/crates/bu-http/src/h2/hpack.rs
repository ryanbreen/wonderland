//! The header compression of HTTP/2 (RFC 7541).
use super::Fault;
use crate::fields::OVERHEAD;
pub use crate::fields::{Field, LIST};
use std::{collections::VecDeque, sync::OnceLock};

/// Appendix A. The index of the first entry is 1.
const NAMES: [(&str, &str); 61] = [
    (":authority", ""),
    (":method", "GET"),
    (":method", "POST"),
    (":path", "/"),
    (":path", "/index.html"),
    (":scheme", "http"),
    (":scheme", "https"),
    (":status", "200"),
    (":status", "204"),
    (":status", "206"),
    (":status", "304"),
    (":status", "400"),
    (":status", "404"),
    (":status", "500"),
    ("accept-charset", ""),
    ("accept-encoding", "gzip, deflate"),
    ("accept-language", ""),
    ("accept-ranges", ""),
    ("accept", ""),
    ("access-control-allow-origin", ""),
    ("age", ""),
    ("allow", ""),
    ("authorization", ""),
    ("cache-control", ""),
    ("content-disposition", ""),
    ("content-encoding", ""),
    ("content-language", ""),
    ("content-length", ""),
    ("content-location", ""),
    ("content-range", ""),
    ("content-type", ""),
    ("cookie", ""),
    ("date", ""),
    ("etag", ""),
    ("expect", ""),
    ("expires", ""),
    ("from", ""),
    ("host", ""),
    ("if-match", ""),
    ("if-modified-since", ""),
    ("if-none-match", ""),
    ("if-range", ""),
    ("if-unmodified-since", ""),
    ("last-modified", ""),
    ("link", ""),
    ("location", ""),
    ("max-forwards", ""),
    ("proxy-authenticate", ""),
    ("proxy-authorization", ""),
    ("range", ""),
    ("referer", ""),
    ("refresh", ""),
    ("retry-after", ""),
    ("server", ""),
    ("set-cookie", ""),
    ("strict-transport-security", ""),
    ("transfer-encoding", ""),
    ("user-agent", ""),
    ("vary", ""),
    ("via", ""),
    ("www-authenticate", ""),
];
const WIDTHS: [u8; 256] = [
    13, 23, 28, 28, 28, 28, 28, 28, 28, 24, 30, 28, 28, 30, 28, 28, 28, 28, 28, 28, 28, 28, 30, 28,
    28, 28, 28, 28, 28, 28, 28, 28, 6, 10, 10, 12, 13, 6, 8, 11, 10, 10, 8, 11, 8, 6, 6, 6, 5, 5,
    5, 6, 6, 6, 6, 6, 6, 6, 7, 8, 15, 6, 12, 10, 13, 6, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7, 7,
    7, 7, 7, 7, 7, 7, 7, 7, 8, 7, 8, 13, 19, 13, 14, 6, 15, 5, 6, 5, 6, 5, 6, 6, 6, 5, 7, 7, 6, 6,
    6, 5, 6, 7, 6, 5, 5, 6, 7, 7, 7, 7, 7, 15, 11, 14, 13, 28, 20, 22, 20, 20, 22, 22, 22, 23, 22,
    23, 23, 23, 23, 23, 24, 23, 24, 24, 22, 23, 24, 23, 23, 23, 23, 21, 22, 23, 22, 23, 23, 24, 22,
    21, 20, 22, 22, 23, 23, 21, 23, 22, 22, 24, 21, 22, 23, 23, 21, 21, 22, 21, 23, 22, 23, 23, 20,
    22, 22, 22, 23, 22, 22, 23, 26, 26, 20, 19, 22, 23, 22, 25, 26, 26, 26, 27, 27, 26, 24, 25, 19,
    21, 26, 27, 27, 26, 27, 24, 21, 21, 26, 26, 28, 27, 27, 27, 20, 24, 20, 21, 22, 21, 21, 23, 22,
    22, 25, 25, 24, 24, 26, 23, 26, 27, 26, 26, 27, 27, 27, 27, 27, 28, 27, 27, 27, 27, 27, 26,
];

/// What is wrong with fields that are more than the limit.
pub const TOO_LARGE: Fault = broken("header fields too large");

const fn broken(reason: &'static str) -> Fault {
    Fault::Protocol(reason)
}

/// The Huffman code of appendix B. Codes of one width are in the order of
/// their symbols and follow the narrower ones, so the widths define it.
pub struct Huffman {
    /// The symbols in the order of their codes, without EOS, the last one.
    symbols: Vec<u8>,
    /// For each width, the first code and how many symbols come before it.
    starts: [(u32, usize); 32],
    /// The code of each symbol.
    codes: [u32; 256],
}
impl Default for Huffman {
    fn default() -> Self {
        let mut symbols: Vec<u8> = (0..=255).collect();
        symbols.sort_by_key(|&symbol| WIDTHS[usize::from(symbol)]);
        let mut starts = [(0, 0); 32];
        let (mut code, mut before) = (0u32, 0);
        for (width, start) in starts.iter_mut().enumerate() {
            code <<= 1;
            *start = (code, before);
            let count = WIDTHS.iter().filter(|&&w| usize::from(w) == width).count();
            code += count as u32;
            before += count;
        }
        let mut codes = [0; 256];
        for (place, &symbol) in symbols.iter().enumerate() {
            let (first, before) = starts[usize::from(WIDTHS[usize::from(symbol)])];
            codes[usize::from(symbol)] = first + (place - before) as u32;
        }
        Self {
            symbols,
            starts,
            codes,
        }
    }
}
impl Huffman {
    /// The one that all connections share.
    pub fn shared() -> &'static Self {
        static SHARED: OnceLock<Huffman> = OnceLock::new();
        SHARED.get_or_init(Self::default)
    }
    /// How many bytes a text takes.
    pub fn size(text: &[u8]) -> usize {
        let bits: usize = text
            .iter()
            .map(|b| usize::from(WIDTHS[usize::from(*b)]))
            .sum();
        bits.div_ceil(8)
    }
    pub fn encode(&self, text: &[u8], out: &mut Vec<u8>) {
        let (mut bits, mut count) = (0u64, 0);
        for byte in text.iter().map(|b| usize::from(*b)) {
            bits = bits << WIDTHS[byte] | u64::from(self.codes[byte]);
            count += WIDTHS[byte];
            while count >= 8 {
                count -= 8;
                out.push((bits >> count) as u8);
            }
        }
        if count > 0 {
            // The start of EOS fills the last byte.
            out.push((bits << (8 - count)) as u8 | 0xff >> count);
        }
    }
    pub fn decode(&self, text: &[u8]) -> Result<Vec<u8>, Fault> {
        let mut out = Vec::new();
        let (mut code, mut width) = (0u32, 0usize);
        for byte in text {
            for shift in (0..8).rev() {
                code = code << 1 | u32::from(byte >> shift & 1);
                width += 1;
                let (first, before) = self.starts[width];
                let end = self.starts[width + 1].1;
                let place = before + code.wrapping_sub(first) as usize;
                if code >= first && place < end {
                    out.push(self.symbols[place]);
                    (code, width) = (0, 0);
                } else if width == 30 {
                    return Err(broken("invalid Huffman code"));
                }
            }
        }
        // Section 5.2: less than a byte of padding, from the start of EOS.
        if width > 7 || code + 1 != 1 << width {
            return Err(broken("invalid Huffman padding"));
        }
        Ok(out)
    }
}

/// The state of one direction of a connection.
pub struct Decoder {
    table: VecDeque<Field>,
    size: usize,
    /// What the encoder promises to keep to, and the most it may choose.
    limit: usize,
    most: usize,
}
impl Default for Decoder {
    fn default() -> Self {
        Self::new(4096)
    }
}
impl Decoder {
    /// `most` is this side's SETTINGS_HEADER_TABLE_SIZE.
    pub fn new(most: usize) -> Self {
        Self {
            table: VecDeque::new(),
            size: 0,
            limit: most,
            most,
        }
    }
    fn evict(&mut self) {
        while self.size > self.limit {
            let Some((name, value)) = self.table.pop_back() else {
                break;
            };
            self.size -= name.len() + value.len() + OVERHEAD;
        }
    }
    fn entry(&self, index: usize) -> Result<Field, Fault> {
        let fixed = index.checked_sub(1).and_then(|i| NAMES.get(i));
        if let Some((name, value)) = fixed {
            return Ok((name.as_bytes().to_vec(), value.as_bytes().to_vec()));
        }
        let own = index.checked_sub(NAMES.len() + 1);
        let own = own.and_then(|i| self.table.get(i));
        own.cloned().ok_or(broken("invalid header index"))
    }
    /// An integer with this many bits in its first byte (section 5.1).
    fn number(input: &mut &[u8], bits: u32) -> Result<usize, Fault> {
        let mut byte = || {
            let (&first, rest) = input.split_first().ok_or(broken("cut header block"))?;
            *input = rest;
            Ok(usize::from(first))
        };
        let mask = (1 << bits) - 1;
        let mut value = byte()? & mask;
        if value < mask {
            return Ok(value);
        }
        // Nothing here is near the 28 bits that four more bytes add.
        for shift in [0, 7, 14, 21] {
            let next = byte()?;
            value += (next & 127) << shift;
            if next < 128 {
                return Ok(value);
            }
        }
        Err(broken("header integer too large"))
    }
    fn text(&self, input: &mut &[u8]) -> Result<Vec<u8>, Fault> {
        let packed = input.first().is_some_and(|b| b & 128 != 0);
        let size = Self::number(input, 7)?;
        let cut = broken("cut header block");
        let (text, rest) = input.split_at_checked(size).ok_or(cut)?;
        *input = rest;
        if packed {
            Huffman::shared().decode(text)
        } else {
            Ok(text.to_vec())
        }
    }
    /// The fields of a whole header block.
    pub fn decode(&mut self, input: &[u8]) -> Result<Vec<Field>, Fault> {
        self.decode_within(input, LIST)
    }
    /// The same with another limit for all of them, counted as LIST is.
    pub fn decode_within(&mut self, mut input: &[u8], most: usize) -> Result<Vec<Field>, Fault> {
        let mut fields: Vec<Field> = Vec::new();
        let mut total = 0;
        while let Some(&first) = input.first() {
            if first & 0xe0 == 0x20 {
                // Section 4.2: a new size of the table comes before the fields.
                let limit = Self::number(&mut input, 5)?;
                if limit > self.most || !fields.is_empty() {
                    return Err(broken("invalid header table size"));
                }
                self.limit = limit;
                self.evict();
                continue;
            }
            let field = if first & 128 != 0 {
                self.entry(Self::number(&mut input, 7)?)?
            } else {
                // A literal, which joins the table when this bit is set.
                let joins = first & 64 != 0;
                let name = match Self::number(&mut input, if joins { 6 } else { 4 })? {
                    0 => self.text(&mut input)?,
                    index => self.entry(index)?.0,
                };
                let field = (name, self.text(&mut input)?);
                if joins {
                    self.size += field.0.len() + field.1.len() + OVERHEAD;
                    self.table.push_front(field.clone());
                    self.evict();
                }
                field
            };
            total += field.0.len() + field.1.len() + OVERHEAD;
            if total > most {
                return Err(TOO_LARGE);
            }
            fields.push(field);
        }
        Ok(fields)
    }
}

fn number(out: &mut Vec<u8>, kind: u8, bits: u32, mut value: usize) {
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
/// Add a field to a header block, using only the fixed table, so that an
/// encoder has no state. A secret is marked for others to do the same with
/// (section 7.1.3).
pub fn encode(out: &mut Vec<u8>, name: &[u8], value: &[u8]) {
    put(out, name, value, false);
}
/// The same with the Huffman code wherever that makes a text shorter.
pub fn encode_short(out: &mut Vec<u8>, name: &[u8], value: &[u8]) {
    put(out, name, value, true);
}
fn put(out: &mut Vec<u8>, name: &[u8], value: &[u8], packs: bool) {
    let mut fixed = (1..).zip(NAMES.iter().map(|(n, v)| (n.as_bytes(), v.as_bytes())));
    if let Some((index, _)) = fixed.clone().find(|(_, entry)| *entry == (name, value)) {
        return number(out, 128, 7, index);
    }
    let index = fixed.find(|(_, entry)| entry.0 == name).map(|(i, _)| i);
    let secret = matches!(name, b"authorization" | b"proxy-authorization" | b"cookie");
    number(out, if secret { 16 } else { 0 }, 4, index.unwrap_or(0));
    let named: &[&[u8]] = if index.is_some() {
        &[value]
    } else {
        &[name, value]
    };
    for text in named {
        let size = Huffman::size(text);
        if packs && size < text.len() {
            number(out, 128, 7, size);
            Huffman::shared().encode(text, out);
        } else {
            number(out, 0, 7, text.len());
            out.extend(*text);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(text: &str) -> Vec<u8> {
        let digit = |b: u8| char::from(b).to_digit(16).unwrap() as u8;
        let pairs = text.as_bytes().chunks(2);
        pairs.map(|p| digit(p[0]) << 4 | digit(p[1])).collect()
    }
    fn show(fields: Result<Vec<Field>, Fault>) -> String {
        let row = |(name, value): &Field| {
            let text = |b: &[u8]| String::from_utf8(b.to_vec()).unwrap();
            format!("{}: {}\n", text(name), text(value))
        };
        fields.unwrap().iter().map(row).collect()
    }

    /// RFC 7541 appendices C.4 and C.6: Huffman codes, a table that grows, and
    /// one that is so small that entries leave it.
    #[test]
    fn published_examples() {
        let mut requests = Decoder::default();
        let mut replies = Decoder::new(256);
        let start = ":method: GET\n:scheme: http\n:path: /\n:authority: www.example.com\n";
        for (block, want) in [
            ("828684418cf1e3c2e5f23a6ba0ab90f4ff", start.to_owned()),
            (
                "828684be5886a8eb10649cbf",
                format!("{start}cache-control: no-cache\n"),
            ),
            (
                "828785bf408825a849e95ba97d7f8925a849e95bb8e8b4bf",
                ":method: GET\n:scheme: https\n:path: /index.html\n\
                 :authority: www.example.com\ncustom-key: custom-value\n"
                    .to_owned(),
            ),
        ] {
            assert_eq!(show(requests.decode(&hex(block))), want);
        }
        let common = |status: u16, second: u8| {
            format!(
                ":status: {status}\ncache-control: private\n\
                 date: Mon, 21 Oct 2013 20:13:{second} GMT\n\
                 location: https://www.example.com\n"
            )
        };
        for (block, want) in [
            (
                concat!(
                    "488264025885aec3771a4b6196d07abe941054d444a8200595040b8166e082a6",
                    "2d1bff6e919d29ad171863c78f0b97c8e9ae82ae43d3"
                ),
                common(302, 21),
            ),
            ("4883640effc1c0bf", common(307, 21)),
            (
                concat!(
                    "88c16196d07abe941054d444a8200595040b8166e084a62d1bffc05a839bd9ab",
                    "77ad94e7821dd7f2e6c7b335dfdfcd5b3960d5af27087f3672c1ab270fb5291f",
                    "9587316065c003ed4ee5b1063d5007"
                ),
                common(200, 22)
                    + "content-encoding: gzip\nset-cookie: foo=ASDJKHQKBZXOQWEOPIUAXQWEOIU; \
                       max-age=3600; version=1\n",
            ),
        ] {
            assert_eq!(show(replies.decode(&hex(block))), want);
        }
        assert_eq!(replies.size, 215);
    }

    #[test]
    fn hostile_blocks() {
        for block in [
            "80",               // index 0
            "be",               // an empty dynamic table
            "3fe21f",           // a table larger than allowed
            "8220",             // a new size after a field
            "00",               // no name
            "0005616263",       // a name that is cut off
            "007fffffffff7f",   // a huge length
            "000161",           // no value
            "008263ff0161",     // more than a byte of padding
            "0084ffffffff0161", // EOS
        ] {
            assert!(Decoder::default().decode(&hex(block)).is_err(), "{block}");
        }
        // One entry, and many references to it.
        let mut bomb = vec![0x40, 1, b'a'];
        number(&mut bomb, 0, 7, 4000);
        bomb.extend([b'x'; 4000]);
        bomb.extend([0xbe; 100]);
        let error = Decoder::default().decode(&bomb).unwrap_err();
        assert_eq!(error, broken("header fields too large"));
    }

    #[test]
    fn damaged_blocks() {
        let good = [
            "488264025885aec3771a4b6196d07abe941054d444a8200595040b8166e082a6\
             2d1bff6e919d29ad171863c78f0b97c8e9ae82ae43d3",
            "828785bf408825a849e95ba97d7f8925a849e95bb8e8b4bf",
            "3fe10f4001610162be00016101621001610162bebfbe",
        ]
        .map(hex);
        bu_damage::run("blocks", 8_000, 1 << 18, &good, |bytes| {
            // The table lasts for the connection.
            let mut decoder = Decoder::new(300);
            for _ in 0..3 {
                let Ok(fields) = decoder.decode(bytes) else {
                    return;
                };
                assert!(decoder.size <= 4096 && fields.len() <= bytes.len());
            }
        });
    }

    #[test]
    fn encoded_fields_come_back() {
        let long = [b'v'; 300];
        let mut block = Vec::new();
        for (name, value) in [
            (&b":method"[..], &b"GET"[..]),
            (b":path", b"/a"),
            (b"cookie", b"a=b"),
            (b"x-own", &long),
        ] {
            encode(&mut block, name, value);
        }
        assert_eq!(block[0], 0x82);
        assert_eq!(block[1..5], *b"\x04\x02/a");
        // A cookie is never to be put in a table: 0001, then index 32.
        assert_eq!(block[5..7], [0x1f, 17]);
        let fields = Decoder::default().decode(&block).unwrap();
        assert_eq!(fields[2], (b"cookie".to_vec(), b"a=b".to_vec()));
        assert_eq!(fields[3], (b"x-own".to_vec(), long.to_vec()));

        // Appendix C.4.1, and every byte.
        let mut block = Vec::new();
        encode_short(&mut block, b":authority", b"www.example.com");
        assert_eq!(block[1..], hex("8cf1e3c2e5f23a6ba0ab90f4ff"));
        let all: Vec<u8> = (0..=255).collect();
        let mut packed = Vec::new();
        Huffman::shared().encode(&all, &mut packed);
        assert_eq!(packed.len(), Huffman::size(&all));
        assert_eq!(Huffman::shared().decode(&packed).unwrap(), all);
    }
}
