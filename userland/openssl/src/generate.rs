//! ASN.1 from text, as ASN1_generate_nconf(3ssl) has it: [modifier,]type[:value]. Also whole
//! numbers of any size from their digits.
use super::config::Config;
use bu_cipher::der::value;
use bu_tls::x509::named;

/// How deep sequences of a file can name each other.
const DEPTH: usize = 50;
/// The most digits of a number.
const DIGITS: usize = 1 << 14;

/// A number with its sign, in decimal digits, or in hexadecimal ones after 0x.
pub fn number(text: &str) -> Option<(bool, Vec<u8>)> {
    let (negative, own) = match text.strip_prefix('-') {
        Some(own) => (true, own),
        None => (false, text),
    };
    let hex = own.strip_prefix("0x").or_else(|| own.strip_prefix("0X"));
    let (digits, base) = hex.map_or((own, 10), |own| (own, 16));
    if digits.is_empty() || digits.len() > DIGITS {
        return None;
    }
    // Nine digits at a time, the lowest bytes first.
    let mut all: Vec<u32> = Vec::new();
    for part in digits.as_bytes().chunks(if base == 16 { 7 } else { 9 }) {
        let mut carry = 0u64;
        let mut unit = 1u64;
        for byte in part {
            carry = carry * u64::from(base) + u64::from(char::from(*byte).to_digit(base)?);
            unit *= u64::from(base);
        }
        for own in &mut all {
            carry += u64::from(*own) * unit;
            *own = carry as u32;
            carry >>= 32;
        }
        if carry > 0 {
            all.push(carry as u32);
        }
    }
    let bytes: Vec<u8> = all.iter().rev().flat_map(|own| own.to_be_bytes()).collect();
    let zeros = bytes.iter().take_while(|b| **b == 0).count();
    let bytes = bytes[zeros..].to_vec();
    Some(match bytes.is_empty() {
        true => (false, vec![0]),
        false => (negative, bytes),
    })
}
/// What is in an INTEGER for it, which is its two's complement (X.690 section 8.3).
pub fn integer((negative, own): &(bool, Vec<u8>)) -> Vec<u8> {
    let mut out = [&[0], &own[..]].concat();
    if *negative {
        let mut carry = true;
        for byte in out.iter_mut().rev() {
            (*byte, carry) = (!*byte).overflowing_add(carry.into());
        }
    }
    while out.len() > 1 && (out[0] == 0 && out[1] < 128 || out[0] == 255 && out[1] > 127) {
        out.remove(0);
    }
    out
}
/// Bytes from hexadecimal digits, with or without colons between the pairs.
pub fn hex(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut rest = text.as_bytes();
    while !rest.is_empty() {
        let digit = |at: usize| char::from(*rest.get(at)?).to_digit(16);
        out.push((digit(0)? << 4 | digit(1)?) as u8);
        rest = &rest[2..];
        rest = rest
            .strip_prefix(b":")
            .filter(|own| !own.is_empty())
            .unwrap_or(rest);
    }
    Some(out)
}

/// A tag with its class, and a length, for numbers that need more than one byte too.
fn tagged(class: u8, tag: u32, body: &[u8]) -> Vec<u8> {
    if tag < 31 {
        return value(class | tag as u8, body);
    }
    let mut own = vec![class | 31];
    let sevens = (32 - tag.leading_zeros() as usize).div_ceil(7);
    for at in (0..sevens).rev() {
        own.push((tag >> (7 * at)) as u8 & 127 | if at > 0 { 128 } else { 0 });
    }
    own.extend(&value(0, body)[1..]);
    own
}
#[derive(Clone, Copy, PartialEq)]
enum Text {
    Ascii,
    Utf8,
    Hex,
    Bits,
}
enum Wrap {
    /// A class with the bit for what has parts, and a number.
    Outer(u8, u32),
    Around(u8),
}
/// The encoding that the text stands for. None if it is not one.
pub fn value_of(text: &str, config: &Config) -> Option<Vec<u8>> {
    inner(text, config, DEPTH)
}
fn inner(text: &str, config: &Config, depth: usize) -> Option<Vec<u8>> {
    let mut rest = text.trim_start();
    let (mut wraps, mut implicit, mut format) = (Vec::new(), None, Text::Ascii);
    loop {
        let (first, after) = rest.split_once(',').unwrap_or((rest, ""));
        let (word, argument) = first.split_once(':').unwrap_or((first, ""));
        let class = |argument: &str| {
            let end = argument
                .find(|c: char| !c.is_ascii_digit())
                .unwrap_or(argument.len());
            let class = match &argument[end..] {
                "" | "C" => 0x80,
                "U" => 0,
                "A" => 0x40,
                "P" => 0xc0,
                _ => return None,
            };
            Some((class, argument[..end].parse::<u32>().ok()?))
        };
        // A tag that is implied goes to what follows it.
        let mut around = |tag: u8| match implicit.take() {
            Some((class, tag)) => wraps.push(Wrap::Outer(class | 32, tag)),
            None => wraps.push(Wrap::Around(tag)),
        };
        match &word.trim().to_ascii_uppercase()[..] {
            "IMPLICIT" | "IMP" => implicit = Some(class(argument)?),
            "EXPLICIT" | "EXP" => {
                let (class, tag) = class(argument)?;
                wraps.push(Wrap::Outer(class | 32, tag));
            }
            "OCTWRAP" => around(4),
            "BITWRAP" => around(3),
            "SEQWRAP" => around(48),
            "SETWRAP" => around(49),
            "FORMAT" | "FORM" => {
                format = match &argument.to_ascii_uppercase()[..] {
                    "ASCII" => Text::Ascii,
                    "UTF8" => Text::Utf8,
                    "HEX" => Text::Hex,
                    "BITLIST" => Text::Bits,
                    _ => return None,
                }
            }
            _ => break,
        }
        if after.is_empty() || wraps.len() > DEPTH {
            return None;
        }
        rest = after;
    }
    let (word, argument) = match rest.split_once(':') {
        Some((word, argument)) => (word, Some(argument)),
        None => (rest, None),
    };
    let (tag, body) = basic(word, argument, format, config, depth)?;
    let mut own = match implicit {
        Some((class, number)) => tagged(class | tag & 32, number, &body),
        None => value(tag, &body),
    };
    for wrap in wraps.iter().rev() {
        own = match wrap {
            Wrap::Outer(class, tag) => tagged(*class, *tag, &own),
            Wrap::Around(3) => value(3, &[&[0], &own[..]].concat()),
            Wrap::Around(tag) => value(*tag, &own),
        };
    }
    Some(own)
}
fn basic(
    word: &str,
    argument: Option<&str>,
    format: Text,
    config: &Config,
    depth: usize,
) -> Option<(u8, Vec<u8>)> {
    let text = argument.unwrap_or_default();
    let is_plain = format == Text::Ascii;
    Some(match &word.trim().to_ascii_uppercase()[..] {
        "BOOLEAN" | "BOOL" if is_plain => (1, vec![if flag(text)? { 255 } else { 0 }]),
        "NULL" if text.is_empty() => (5, Vec::new()),
        "INTEGER" | "INT" if is_plain => (2, integer(&number(text)?)),
        "ENUMERATED" | "ENUM" if is_plain => (10, integer(&number(text)?)),
        "OBJECT" | "OID" if is_plain => (6, named(text)?),
        "UTCTIME" | "UTC" if is_plain => (23, time(23, text)?),
        "GENERALIZEDTIME" | "GENTIME" if is_plain => (24, time(24, text)?),
        "OCTETSTRING" | "OCT" => match format {
            Text::Hex => (4, hex(text)?),
            Text::Ascii => (4, text.into()),
            _ => return None,
        },
        "BITSTRING" | "BITSTR" => match format {
            Text::Bits => (3, bits(text)?),
            Text::Hex => (3, [vec![0], hex(text)?].concat()),
            Text::Ascii => (3, [&[0], text.as_bytes()].concat()),
            Text::Utf8 => return None,
        },
        "SEQUENCE" | "SEQ" => (48, group(text, config, depth)?.concat()),
        "SET" => {
            let mut own = group(text, config, depth)?;
            own.sort();
            (49, own.concat())
        }
        word => {
            // One character for each byte, unless it says that these are UTF-8.
            let own: String = match format {
                Text::Ascii => text.bytes().map(char::from).collect(),
                Text::Utf8 => text.into(),
                _ => return None,
            };
            let bytes = |fits: fn(char) -> bool| {
                own.chars()
                    .all(fits)
                    .then(|| own.chars().map(|c| c as u8).collect::<Vec<_>>())
            };
            match word {
                "UTF8" | "UTF8STRING" => (12, own.into_bytes()),
                "IA5" | "IA5STRING" => (22, bytes(|c| c.is_ascii())?),
                "PRINTABLESTRING" | "PRINTABLE" => (19, bytes(super::names::is_printable)?),
                "T61" | "T61STRING" | "TELETEXSTRING" => (20, bytes(|c| c < '\u{100}')?),
                "GENERALSTRING" | "GENSTR" => (27, bytes(|c| c < '\u{100}')?),
                "VISIBLESTRING" | "VISIBLE" => (26, bytes(|c| (' '..='~').contains(&c))?),
                "NUMERICSTRING" | "NUMERIC" => (18, bytes(|c| c.is_ascii_digit() || c == ' ')?),
                "BMP" | "BMPSTRING" => {
                    (30, own.encode_utf16().flat_map(u16::to_be_bytes).collect())
                }
                "UNIVERSALSTRING" | "UNIV" => (
                    28,
                    own.chars()
                        .flat_map(|c| u32::from(c).to_be_bytes())
                        .collect(),
                ),
                _ => return None,
            }
        }
    })
}
fn group(section: &str, config: &Config, depth: usize) -> Option<Vec<Vec<u8>>> {
    if section.is_empty() {
        return Some(Vec::new());
    }
    let depth = depth.checked_sub(1)?;
    let mut size = 0;
    let mut out = Vec::new();
    for (_, text) in config.all(section)? {
        let own = inner(text, config, depth)?;
        // A few sections that name each other could grow without an end.
        size += own.len();
        if size > 1 << 20 {
            return None;
        }
        out.push(own);
    }
    Some(out)
}
/// A truth value of a setting.
pub fn flag(text: &str) -> Option<bool> {
    match text {
        "TRUE" | "true" | "Y" | "y" | "YES" | "yes" => Some(true),
        "FALSE" | "false" | "N" | "n" | "NO" | "no" => Some(false),
        _ => None,
    }
}
fn time(tag: u8, text: &str) -> Option<Vec<u8>> {
    let own = value(tag, text.as_bytes());
    bu_cipher::der::Der(&own).time()?;
    Some(text.into())
}
fn bits(text: &str) -> Option<Vec<u8>> {
    let mut all: Vec<usize> = Vec::new();
    for part in text.split(',').filter(|own| !own.is_empty()) {
        all.push(part.trim().parse().ok().filter(|own| *own <= 256)?);
    }
    Some(bit_string(&all))
}
/// The inside of a BIT STRING with these bits, without the zeros behind the last one.
pub fn bit_string(all: &[usize]) -> Vec<u8> {
    let Some(last) = all.iter().max() else {
        return vec![0];
    };
    let mut out = vec![0; 2 + last / 8];
    out[0] = 7 - (last % 8) as u8;
    for at in all {
        out[1 + at / 8] |= 128 >> (at % 8);
    }
    out
}

#[test]
fn asn1_from_text() {
    let config =
        Config::parse("[s]\na=INT:1\nb=SET:t\n[t]\nx=INT:2\ny=INT:1\n[l]\na=SEQ:l").unwrap();
    for (text, own) in [
        ("INT:-128", "020180"),
        ("INT:128", "02020080"),
        ("INT:0x00", "020100"),
        ("INT:18446744073709551616", "0209010000000000000000"),
        ("INT:-256", "0202ff00"),
        ("BOOL:YES", "0101ff"),
        ("NULL", "0500"),
        ("OID:commonName", "0603550403"),
        ("EXPLICIT:0A,IA5STRING:Hi, x", "600716054869 2c2078"),
        ("IMP:3,OCTWRAP,INT:5", "a303020105"),
        ("IMP:40P,UTF8:x", "df280178"),
        ("FORMAT:BITLIST,BITSTR:1,5", "03020244"),
        ("BITWRAP,NULL", "0303000500"),
        ("SEQUENCE:s", "300b020101310602010102 0102"),
        ("SEQ:", "3000"),
        ("UTF8:a\u{fc}", "0c0561c383c2bc"),
        ("FORMAT:UTF8,BMP:\u{fc}", "1e0200fc"),
    ] {
        let own = hex(&own.replace(' ', ""));
        assert_eq!(value_of(text, &config), own, "{text}");
    }
    for bad in [
        "SEQ:l",
        "SEQ:none",
        "INT:",
        "INT:1x",
        "INT:-",
        "FOO:1",
        "IMP:1",
        "EXP:1X,NULL",
        "UTC:26",
        "PRINTABLE:_",
        "FORMAT:HEX,OCT:0",
        "BOOL:1",
        "",
        "FORMAT:BITLIST,BITSTR:9999",
        "NULL:x",
    ] {
        assert_eq!(value_of(bad, &config), None, "{bad}");
    }
    assert_eq!(
        [hex("01:2F"), hex("0:1"), hex("1")],
        [Some(vec![1, 0x2f]), None, None]
    );
}
