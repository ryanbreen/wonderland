//! Records as text, in the columns and with the comments that dig prints, and
//! the words for what a message says.
use crate::wire::{
    class_name, name_len, shown_name, type_name, Message, Reader, Record, SOA, TSIG, TYPES,
};
use std::{
    fmt::Write,
    net::{Ipv4Addr, Ipv6Addr},
};

type Result<T> = std::result::Result<T, &'static str>;

/// What the display options choose for records.
#[derive(Clone)]
pub struct Style {
    pub multiline: bool,
    pub class: bool,
    pub ttl: bool,
    pub units: bool,
    pub crypto: bool,
    pub comments: Option<bool>,
    pub expand: bool,
    pub unknown: bool,
    /// Whether names stand in their own letters.
    pub letters: bool,
}
impl Default for Style {
    fn default() -> Self {
        Self {
            multiline: false,
            class: true,
            ttl: true,
            units: false,
            crypto: true,
            comments: None,
            expand: false,
            unknown: false,
            letters: false,
        }
    }
}
/// How data is laid out: the style, the width of the parts of a long field
/// (0 for one part), and whether it is a line of `+short`.
pub struct Layout<'a> {
    pub style: &'a Style,
    pub split: Option<usize>,
    pub short: bool,
}
impl Layout<'_> {
    fn multi(&self) -> bool {
        self.style.multiline && !self.short
    }
    fn comments(&self) -> bool {
        self.style.comments.unwrap_or(self.multi())
    }
    /// What separates the parts of a field.
    fn gap(&self) -> &'static str {
        if self.multi() {
            "\n\t\t\t\t"
        } else {
            " "
        }
    }
    fn parts(&self, field: &str) -> String {
        let width = self.split.unwrap_or(if self.multi() { 44 } else { 56 });
        if width == 0 || field.is_empty() {
            return field.into();
        }
        let parts: Vec<_> = field.as_bytes().chunks(width).collect();
        String::from_utf8_lossy(&parts.join(self.gap().as_bytes())).into_owned()
    }
    /// Fields and then a long one, which `+multiline` puts in parentheses.
    fn long(&self, fields: &str, field: &str) -> String {
        let field = self.parts(field);
        match self.multi() {
            true => format!("{fields} ({}{field} )", self.gap()),
            false => format!("{fields} {field}"),
        }
    }
}

pub fn hex(data: &[u8]) -> String {
    data.iter().map(|b| format!("{b:02X}")).collect()
}
const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
pub fn base64(data: &[u8]) -> String {
    let mut out = String::new();
    for group in data.chunks(3) {
        let bits =
            group.iter().fold(0u32, |n, b| n << 8 | u32::from(*b)) << (8 * (3 - group.len()));
        for i in 0..4 {
            let digit = DIGITS[(bits >> (18 - 6 * i) & 63) as usize];
            out.push(if i > group.len() { '=' } else { digit.into() });
        }
    }
    out
}
pub fn unbase64(text: &str) -> Option<Vec<u8>> {
    let text: Vec<u8> = text.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    let mut out = Vec::new();
    for group in text.chunks(4) {
        let digits = group.iter().take_while(|b| **b != b'=').count();
        let last = out.len() / 3 * 4 + 4 >= text.len();
        let padded = group[digits..].iter().all(|b| *b == b'=');
        if group.len() < 4 || digits < 2 || !padded || digits < 4 && !last {
            return None;
        }
        let mut bits = 0u32;
        for b in &group[..digits] {
            bits = bits << 6 | DIGITS.iter().position(|d| d == b)? as u32;
        }
        bits <<= 6 * (4 - digits);
        out.extend(&bits.to_be_bytes()[1..digits]);
    }
    Some(out)
}
/// A time in words, or as dig's short form of it: `1w2d`.
pub fn duration(seconds: u32, short: bool) -> String {
    let mut left = seconds;
    let mut out: Vec<String> = Vec::new();
    for (unit, size) in [
        ("week", 604800),
        ("day", 86400),
        ("hour", 3600),
        ("minute", 60),
        ("second", 1),
    ] {
        let n = left / size;
        left %= size;
        if n > 0 || size == 1 && out.is_empty() {
            out.push(match short {
                true => format!("{n}{}", &unit[..1]),
                false => format!("{n} {unit}{}", if n == 1 { "" } else { "s" }),
            })
        }
    }
    out.join(if short { "" } else { " " })
}
/// YYYYMMDDHHmmSS for a time in seconds (RFC 4034 section 3.2). The number is
/// the low 32 bits of the time, so the one closest to now is meant.
fn stamp(low: u32) -> String {
    let now = crate::now().as_secs() as i64;
    let seconds = now + i64::from(low.wrapping_sub(now as u32) as i32);
    let time = bu_time::Timestamp::new(seconds, 0);
    time.and_then(|t| bu_time::Zone::utc().format(t, "%Y%m%d%H%M%S"))
        .unwrap_or_else(|_| low.to_string())
}
fn quoted(data: &[u8]) -> String {
    let mut out = String::from("\"");
    for &b in data {
        match b {
            b'"' | b'\\' => out.extend(['\\', b.into()]),
            b' '..=b'~' => out.push(b.into()),
            _ => _ = write!(out, "\\{b:03}"),
        }
    }
    out + "\""
}
fn string(r: &mut Reader) -> Result<String> {
    let len = r.byte()?;
    Ok(quoted(r.take(len.into())?))
}
fn name(r: &mut Reader, l: &Layout) -> Result<String> {
    let rest = &r.bytes[r.at..];
    let len = name_len(rest).ok_or("unexpected end of input")?;
    Ok(shown_name(r.take(len)?, l.style.letters))
}
fn v4(r: &mut Reader) -> Result<String> {
    Ok(Ipv4Addr::from_bits(r.long()?).to_string())
}
fn v6(r: &mut Reader, expand: bool) -> Result<String> {
    let bytes: [u8; 16] = r.take(16)?.try_into().map_err(|_| "FORMERR")?;
    let ip = Ipv6Addr::from(bytes);
    if expand {
        return Ok(ip.segments().map(|s| format!("{s:04x}")).join(":"));
    }
    Ok(bu_inet::presentation(ip.into()))
}
/// The types of an NSEC record's bitmap (RFC 4034 section 4.1.2).
fn bitmap(r: &mut Reader) -> Result<String> {
    let mut out = String::new();
    while r.at < r.bytes.len() {
        let window = u16::from(r.byte()?) << 8;
        let len = r.byte()?;
        if !(1..=32).contains(&len) {
            return Err("bad bitmap");
        }
        out += &types(window, r.take(len.into())?);
    }
    Ok(out)
}
/// The types whose bits are set, each after a space.
fn types(window: u16, bits: &[u8]) -> String {
    let mut out = String::new();
    for (i, b) in bits.iter().enumerate() {
        for bit in (0..8).filter(|bit| b & 128 >> bit != 0) {
            let _ = write!(out, " {}", type_name(window | (i * 8) as u16 | bit));
        }
    }
    out
}
/// An address, a protocol, and the ports that are served (RFC 1035 section 3.4.2).
fn services(r: &mut Reader) -> Result<String> {
    let mut out = format!("{} {}", v4(r)?, r.byte()?);
    let bits = r.rest();
    if bits.last() == Some(&0) || bits.len() > 8192 {
        return Err("FORMERR");
    }
    for port in (0..bits.len() * 8).filter(|n| bits[n / 8] & 128 >> (n % 8) != 0) {
        let _ = write!(out, " {port}");
    }
    Ok(out)
}
fn algorithm(n: u8) -> String {
    let known = [
        (1, "RSAMD5"),
        (2, "DH"),
        (3, "DSA"),
        (5, "RSASHA1"),
        (6, "NSEC3DSA"),
        (7, "NSEC3RSASHA1"),
        (8, "RSASHA256"),
        (10, "RSASHA512"),
        (12, "ECCGOST"),
        (13, "ECDSAP256SHA256"),
        (14, "ECDSAP384SHA384"),
        (15, "ED25519"),
        (16, "ED448"),
        (252, "INDIRECT"),
        (253, "PRIVATEDNS"),
        (254, "PRIVATEOID"),
    ];
    let name = known.iter().find(|k| k.0 == n);
    name.map_or_else(|| n.to_string(), |k| k.1.into())
}
/// A key's tag (RFC 4034 appendix B).
fn key_tag(data: &[u8]) -> u16 {
    if data.get(3) == Some(&1) && data.len() > 6 {
        let end = data.len();
        return u16::from_be_bytes([data[end - 3], data[end - 2]]);
    }
    let word = |pair: &[u8]| u32::from(pair[0]) << 8 | u32::from(*pair.get(1).unwrap_or(&0));
    let sum: u32 = data.chunks(2).map(word).sum();
    (sum + (sum >> 16)) as u16
}
fn key(ty: u16, r: &mut Reader, l: &Layout) -> Result<String> {
    let tag = key_tag(r.bytes);
    let (flags, protocol, alg) = (r.word()?, r.byte()?, r.byte()?);
    let fields = format!("{flags} {protocol} {alg}");
    let secret = l.parts(&base64(r.rest()));
    let field = match l.style.crypto {
        true => secret,
        false => format!("[key id = {tag}]"),
    };
    let mut out = match l.multi() {
        true => format!("{fields} ({}{field}", l.gap()),
        false => format!("{fields} {field}"),
    };
    if !l.comments() {
        return Ok(out + if l.multi() { " )" } else { "" });
    }
    if l.multi() {
        out = out + l.gap() + ")";
    }
    let purpose = match (matches!(ty, 25 | 57), flags & 1, flags & 128) {
        (true, ..) => "",
        (_, 0, _) => " ; ZSK",
        (_, _, 0) => " ; KSK",
        _ => " ; revoked KSK",
    };
    if !l.multi() {
        out.push(' ');
    }
    let alg = algorithm(alg);
    Ok(out + &format!("{purpose}; alg = {alg} ; key id = {tag}"))
}
fn signature(ty: u16, r: &mut Reader, l: &Layout) -> Result<String> {
    let covered = type_name(r.word()?);
    let (alg, labels, ttl) = (r.byte()?, r.byte()?, r.long()?);
    let (expires, signed, tag) = (stamp(r.long()?), stamp(r.long()?), r.word()?);
    let signer = name(r, l)?;
    let mut out = format!("{covered} {alg} {labels} {ttl}");
    let bytes = l.parts(&base64(r.rest()));
    // SIG is too old for +nocrypto.
    let field = if l.style.crypto || ty == 24 {
        bytes
    } else {
        "[omitted]".into()
    };
    let gap = l.gap();
    out += &match (l.multi(), ty) {
        (false, _) => format!(" {expires} {signed} {tag} {signer} {field}"),
        (_, 24) => format!(" {expires} ({gap}{signed} {tag} {signer}{gap}{field} )"),
        _ => format!(" ({gap}{expires} {signed} {tag} {signer}{gap}{field} )"),
    };
    Ok(out)
}
fn soa(r: &mut Reader, l: &Layout) -> Result<String> {
    let mut out = name(r, l)? + " " + &name(r, l)?;
    if !l.multi() {
        for _ in 0..5 {
            let _ = write!(out, " {}", r.long()?);
        }
        return Ok(out);
    }
    out += " (";
    for what in ["serial", "refresh", "retry", "expire", "minimum"] {
        let n = r.long()?;
        out += l.gap();
        if !l.comments() {
            let _ = write!(out, "{n}");
            continue;
        }
        let _ = write!(out, "{n:<10} ; {what}");
        if what != "serial" {
            let _ = write!(out, " ({})", duration(n, false));
        }
    }
    Ok(out + if l.comments() { l.gap() } else { "" } + ")")
}
/// A place on the earth (RFC 1876).
fn location(r: &mut Reader) -> Result<String> {
    if r.byte()? != 0 {
        return Err(OTHER);
    }
    let sizes = r.take(3)?;
    let mut out = String::new();
    for (sign, most) in [(["N", "S"], 90), (["E", "W"], 180)] {
        let at = i64::from(r.long()?) - (1 << 31);
        let n = at.abs();
        if n > most * 3_600_000 {
            return Err("out of range");
        }
        let (degrees, minutes) = (n / 3_600_000, n / 60_000 % 60);
        let (seconds, thousandths) = (n / 1000 % 60, n % 1000);
        let _ = write!(
            out,
            "{degrees} {minutes} {seconds}.{thousandths:03} {} ",
            sign[usize::from(at < 0)]
        );
    }
    let height = i64::from(r.long()?) - 10_000_000;
    let sign = if height < 0 { "-" } else { "" };
    let _ = write!(
        out,
        "{sign}{}.{:02}m",
        height.abs() / 100,
        height.abs() % 100
    );
    for &b in sizes {
        let (base, power) = (u64::from(b >> 4), u32::from(b & 15));
        if base > 9 || power > 9 {
            return Err("out of range");
        }
        let _ = match base * 10u64.pow(power) {
            cm if cm >= 100 => write!(out, " {}m", cm / 100),
            cm => write!(out, " 0.{cm:02}m"),
        };
    }
    Ok(out)
}
/// Address prefixes (RFC 3123).
fn prefixes(r: &mut Reader) -> Result<String> {
    let mut out = Vec::new();
    while r.at < r.bytes.len() {
        let (family, prefix, len) = (r.word()?, r.byte()?, r.byte()?);
        let part = r.take(usize::from(len & 127))?;
        let mut bytes = [0; 16];
        bytes
            .get_mut(..part.len())
            .ok_or("FORMERR")?
            .copy_from_slice(part);
        let address = match family {
            1 => v4(&mut Reader {
                bytes: &bytes,
                at: 0,
            })?,
            2 => v6(
                &mut Reader {
                    bytes: &bytes,
                    at: 0,
                },
                false,
            )?,
            _ => return Err("not implemented"),
        };
        let not = if len & 128 != 0 { "!" } else { "" };
        out.push(format!("{not}{family}:{address}/{prefix}"));
    }
    Ok(out.join(" "))
}
/// A service's parameters (RFC 9460).
fn service(r: &mut Reader, l: &Layout) -> Result<String> {
    let mut out = format!("{} {}", r.word()?, name(r, l)?);
    while r.at < r.bytes.len() {
        let (key, len) = (r.word()?, r.word()?);
        let mut v = Reader {
            bytes: r.take(len.into())?,
            at: 0,
        };
        let mut list = Vec::new();
        while v.at < v.bytes.len() {
            list.push(match key {
                0 => type_key(v.word()?),
                1 => {
                    let len = v.byte()?;
                    let id = quoted(v.take(len.into())?);
                    // A comma inside an identifier is escaped twice.
                    id.trim_matches('"')
                        .replace('\\', "\\\\")
                        .replace(',', "\\\\,")
                }
                3 => v.word()?.to_string(),
                4 => v4(&mut v)?,
                6 => v6(&mut v, false)?,
                5 => base64(v.rest()),
                _ => quoted(v.rest()).trim_matches('"').into(),
            });
        }
        let quote = if matches!(key, 0 | 3..=6) { "" } else { "\"" };
        let _ = write!(out, " {}", type_key(key));
        if !list.is_empty() {
            let _ = write!(out, "={quote}{}{quote}", list.join(","));
        }
    }
    Ok(out)
}
fn type_key(key: u16) -> String {
    let names = [
        "mandatory",
        "alpn",
        "no-default-alpn",
        "port",
        "ipv4hint",
        "ech",
        "ipv6hint",
        "dohpath",
        "ohttp",
    ];
    names
        .get(usize::from(key))
        .map_or_else(|| format!("key{key}"), |n| (*n).into())
}
/// `[SALT]`, or a dash for none (RFC 5155).
fn salted(r: &mut Reader) -> Result<String> {
    let (hash, flags, rounds, len) = (r.byte()?, r.byte()?, r.word()?, r.byte()?);
    let salt = match len {
        0 => "-".into(),
        _ => hex(r.take(len.into())?),
    };
    Ok(format!("{hash} {flags} {rounds} {salt}"))
}
fn base32hex(data: &[u8]) -> String {
    let mut out = String::new();
    for i in 0..(data.len() * 8).div_ceil(5) {
        let bit = |n: usize| data.get(n / 8).map_or(0, |b| b >> (7 - n % 8) & 1);
        let digit = (0..5).fold(0, |n, b| n << 1 | bit(i * 5 + b));
        out.push(char::from(
            b"0123456789ABCDEFGHIJKLMNOPQRSTUV"[usize::from(digit)],
        ));
    }
    out
}
/// The error of data in a form that has no text: it is shown as an unknown type's.
const OTHER: &str = "not implemented";
fn own(ty: u16, r: &mut Reader, l: &Layout) -> Result<String> {
    let crypto = |field: String| match l.style.crypto {
        true => field,
        false => "[omitted]".into(),
    };
    Ok(match ty {
        SOA => soa(r, l)?,
        24 | 46 => signature(ty, r, l)?,
        57 if r.bytes.starts_with(&[0, 0]) => key(ty, r, l)?,
        57 => return Err("FORMERR"),
        25 | 48 | 60 => key(ty, r, l)?,
        11 => services(r)?,
        22 => format!("0x{}", hex(r.rest()).to_lowercase()),
        29 => location(r)?,
        30 => {
            let next = name(r, l)?;
            // The first bit would mean a form that never came (RFC 2535 section 5.2).
            match r.rest() {
                [128..=255, ..] | [.., 0] => return Err("bad bitmap"),
                bits if bits.len() > 16 => return Err("bad bitmap"),
                bits => next + &types(0, bits),
            }
        }
        31 | 32 => {
            let field = l.parts(&hex(r.rest()));
            match l.multi() {
                true => format!("( {field} )"),
                false => field,
            }
        }
        34 => match (r.byte()?, r.rest()) {
            (0, address) => hex(address).to_lowercase(),
            (1, number) if number.iter().all(u8::is_ascii_digit) => {
                format!("+{}", String::from_utf8_lossy(number))
            }
            (1, _) => return Err("FORMERR"),
            _ => return Err(OTHER),
        },
        37 => {
            let kind = r.word()?;
            let known = [
                "PKIX", "SPKI", "PGP", "IPKIX", "ISPKI", "IPGP", "ACPKIX", "IACPKIX",
            ];
            let kind = match kind {
                1..=8 => known[usize::from(kind) - 1].into(),
                253 => "URI".into(),
                254 => "OID".into(),
                _ => kind.to_string(),
            };
            let fields = format!("{kind} {} {}", r.word()?, algorithm(r.byte()?));
            l.long(&fields, &base64(r.rest()))
        }
        // The end of an address, and the name that has its start (RFC 2874).
        38 => {
            let prefix = r.byte()?;
            let gone = usize::from(prefix / 8);
            let mut address = [0; 16];
            let own = address.get_mut(gone..).ok_or("out of range")?;
            own.copy_from_slice(r.take(own.len())?);
            if own
                .first()
                .is_some_and(|b| b.leading_zeros() < u32::from(prefix % 8))
            {
                return Err("FORMERR");
            }
            let address = Ipv6Addr::from(address);
            match prefix {
                0 => format!("0 {address}"),
                128 => format!("128  {}", name(r, l)?),
                129.. => return Err("out of range"),
                _ => format!("{prefix} {address} {}", name(r, l)?),
            }
        }
        40 => {
            let fields = format!("{} {} {}", r.byte()?, r.byte()?, r.byte()?);
            match r.rest() {
                [] => fields,
                data => l.long(&fields, &base64(data)),
            }
        }
        42 => prefixes(r)?,
        43 | 59 | 32768 | 32769 => {
            let fields = format!("{} {} {}", r.word()?, r.byte()?, r.byte()?);
            l.long(&fields, &crypto(hex(r.rest())))
        }
        44 => {
            let fields = format!("{} {}", r.byte()?, r.byte()?);
            l.long(&fields, &crypto(hex(r.rest())))
        }
        45 => {
            let (order, gateway, alg) = (r.byte()?, r.byte()?, r.byte()?);
            let to = match gateway {
                0 => ".".into(),
                1 => v4(r)?,
                2 => v6(r, false)?,
                3 => name(r, l)?,
                _ => return Err("FORMERR"),
            };
            let key = l.parts(&base64(r.rest()));
            if alg > 0 && key.is_empty() {
                return Err("unexpected end of input");
            }
            let (open, close) = if l.multi() { ("( ", " )") } else { ("", "") };
            format!("{open}{order} {gateway} {alg} {to}{}{key}{close}", l.gap())
        }
        47 => name(r, l)? + &bitmap(r)?,
        49 => {
            let field = l.parts(&base64(r.bytes));
            r.rest();
            match l.multi() {
                true => format!("( {field} )"),
                false => field,
            }
        }
        50 => {
            let fields = salted(r)?;
            let len = r.byte()?;
            let next = base32hex(r.take(len.into())?);
            let types = bitmap(r)?;
            match l.multi() {
                true => format!("{fields} ({0}{next}{0}{1} )", l.gap(), types.trim_start()),
                false => format!("{fields} {next}{types}"),
            }
        }
        51 => salted(r)?,
        52 | 53 => {
            let fields = format!("{} {} {}", r.byte()?, r.byte()?, r.byte()?);
            l.long(&fields, &hex(r.rest()))
        }
        61 => {
            let field = crypto(l.parts(&base64(r.rest())));
            match l.multi() {
                true => format!("( {field} )"),
                false => field,
            }
        }
        62 => format!("{} {}{}", r.long()?, r.word()?, bitmap(r)?),
        63 => {
            let fields = format!("{} {} {}", r.long()?, r.byte()?, r.byte()?);
            l.long(&fields, &crypto(hex(r.rest())))
        }
        64 | 65 => service(r, l)?,
        66 => {
            let (what, scheme) = (type_name(r.word()?), r.byte()?);
            let scheme = match scheme {
                1 => "NOTIFY".into(),
                _ => scheme.to_string(),
            };
            format!("{what} {scheme} {} {}", r.word()?, name(r, l)?)
        }
        67 | 68 => {
            let field = l.parts(&base64(r.rest()));
            match l.multi() {
                true => format!(" ({field} )"),
                false => field,
            }
        }
        108 | 109 => {
            let bytes = r.take(if ty == 108 { 6 } else { 8 })?;
            bytes
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<Vec<_>>()
                .join("-")
        }
        249 => {
            let mut out = name(r, l)?;
            let _ = write!(out, " {} {} {}", r.long()?, r.long()?, r.word()?);
            out = out + " " + &rcode(r.word()?);
            for first in [true, false] {
                let len = r.word()?;
                let field = base64(r.take(len.into())?);
                let _ = write!(out, " {len}");
                if first || len > 0 {
                    out = l.long(&out, &field);
                }
            }
            out
        }
        TSIG => {
            let alg = name(r, l)?;
            let time = u64::from(r.word()?) << 32 | u64::from(r.long()?);
            let (fudge, len) = (r.word()?, r.word()?);
            let mut mac = l.parts(&base64(r.take(len.into())?));
            if len > 0 {
                mac = match l.multi() {
                    true => format!("({}{mac} ) ", l.gap()),
                    false => mac + " ",
                };
            }
            let (id, error, other) = (r.word()?, r.word()?, r.word()?);
            let error = rcode(error);
            format!(
                "{alg} {time} {fudge} {len} {mac}{id} {error} {other} {}",
                base64(r.rest())
            )
        }
        55 => {
            let (len, alg, size) = (r.byte()?, r.byte()?, r.word()?);
            let tag = hex(r.take(len.into())?);
            let key = base64(r.take(size.into())?);
            let mut out = format!("{alg} {tag}{}{key}", l.gap());
            while r.at < r.bytes.len() {
                out += l.gap();
                out += &name(r, l)?;
            }
            match l.multi() {
                true => format!("( {out} )"),
                false => out,
            }
        }
        256 => format!("{} {} {}", r.word()?, r.word()?, quoted(r.rest())),
        257 => {
            let (flags, len) = (r.byte()?, r.byte()?);
            // RFC 8659 section 4.1: one or more letters and digits of ASCII.
            let tag = std::str::from_utf8(r.take(len.into())?).unwrap_or_default();
            if tag.is_empty() || !tag.bytes().all(|b| b.is_ascii_alphanumeric()) {
                return Err("FORMERR");
            }
            format!("{flags} {tag} {}", quoted(r.rest()))
        }
        259 => {
            let fields = format!("{} {} {}", r.long()?, r.long()?, r.byte()?);
            let kind = string(r)?;
            let data = match r.rest() {
                [] => "-".into(),
                data => base64(data),
            };
            format!("{fields} {kind} {data}")
        }
        // The first bit of the relay's type is a field of its own (RFC 8777).
        260 => {
            let (order, kind) = (r.byte()?, r.byte()?);
            let relay = match kind & 127 {
                0 => ".".into(),
                1 => v4(r)?,
                2 => v6(r, false)?,
                3 => name(r, l)?,
                _ => return Err(OTHER),
            };
            format!("{order} {} {} {relay}", kind >> 7, kind & 127)
        }
        _ => return Err("not implemented"),
    })
}
/// A record's data after its type.
fn known(ty: u16, data: &[u8], l: &Layout) -> Result<Option<String>> {
    let layout = TYPES.iter().find(|t| t.0 == ty).map_or("", |t| t.2);
    let mut r = Reader { bytes: data, at: 0 };
    let mut fields = Vec::new();
    for field in layout.bytes() {
        fields.push(match field {
            b'1' => r.byte()?.to_string(),
            b'2' => r.word()?.to_string(),
            b'4' => r.long()?.to_string(),
            b'n' => name(&mut r, l)?,
            b'a' => v4(&mut r)?,
            b'A' => v6(&mut r, l.style.expand)?,
            b's' => string(&mut r)?,
            b'S' => {
                let mut all = vec![string(&mut r)?];
                while r.at < data.len() {
                    all.push(string(&mut r)?);
                }
                all.join(" ")
            }
            b'L' => {
                let groups = [r.word()?, r.word()?, r.word()?, r.word()?];
                groups.map(|g| format!("{g:x}")).join(":")
            }
            _ => own(ty, &mut r, l)?,
        });
    }
    if fields.is_empty() {
        return Ok(None);
    }
    if r.at < data.len() {
        return Err("extra input text");
    }
    Ok(Some(fields.join(" ")))
}
/// Whether a record's data fits its type.
pub fn check(record: &Record) -> Result<()> {
    let style = Style::default();
    let layout = Layout {
        style: &style,
        split: None,
        short: true,
    };
    // The later meanings of the class do not have these types.
    if record.class == 1 {
        match known(record.ty, &record.data, &layout) {
            Err(OTHER) | Ok(_) => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}
pub fn rdata(record: &Record, l: &Layout) -> String {
    if !l.style.unknown {
        if let Ok(Some(text)) = known(record.ty, &record.data, l) {
            return text;
        }
    }
    let field = l.parts(&hex(&record.data));
    let mut out = format!("\\# {}", record.data.len());
    if !field.is_empty() {
        out += &match l.multi() {
            true => format!(" ( {field} )"),
            false => format!(" {field}"),
        };
    }
    out
}
pub fn rcode(code: u16) -> String {
    let known = [
        "NOERROR", "FORMERR", "SERVFAIL", "NXDOMAIN", "NOTIMP", "REFUSED", "YXDOMAIN", "YXRRSET",
        "NXRRSET", "NOTAUTH", "NOTZONE",
    ];
    match code {
        0..=10 => known[usize::from(code)].into(),
        11..=15 => format!("RESERVED{code}"),
        16 => "BADVERS".into(),
        17 => "BADKEY".into(),
        18 => "BADTIME".into(),
        22 => "BADTRUNC".into(),
        23 => "BADCOOKIE".into(),
        _ => code.to_string(),
    }
}

/// Text that knows its column, so that a field starts at its place: tabs up
/// to it, or one space when the line is already there.
struct Line {
    text: String,
    column: usize,
}
impl Line {
    fn put(&mut self, field: &str) {
        self.text += field;
        self.column += field.len();
    }
    fn to(&mut self, column: usize) {
        let column = column.max(self.column + 1);
        let tabs = column / 8 - self.column / 8;
        if tabs > 0 {
            self.text += &"\t".repeat(tabs);
            self.column = column / 8 * 8;
        }
        self.text += &" ".repeat(column - self.column);
        self.column = column;
    }
}
/// The columns after the name: one for the TTL, the class, and the type, and
/// one for the data.
fn columns(style: &Style, field: usize) -> usize {
    match style.multiline {
        true => 24 + field / 3 * 8,
        false => {
            let gone = [style.ttl || field == 0, style.class || field < 2];
            24 + 8 * (field - gone.iter().filter(|kept| !**kept).count())
        }
    }
}
fn type_text(ty: u16, class: u16, style: &Style) -> (String, String) {
    match style.unknown {
        true => (format!("CLASS{class}"), format!("TYPE{ty}")),
        false => (class_name(class), type_name(ty)),
    }
}
/// A question's line, after its semicolon.
pub fn question(name: &[u8], ty: u16, class: u16, style: &Style) -> String {
    let mut line = Line {
        text: String::new(),
        column: 0,
    };
    let (class, ty) = type_text(ty, class, style);
    line.put(&shown_name(name, style.letters));
    // The class stands here even when +noclass takes its column away.
    line.to(columns(style, if style.class { 1 } else { 0 }));
    line.put(&class);
    line.to(columns(style, 2));
    line.put(&ty);
    line.text
}
pub fn record(r: &Record, l: &Layout) -> String {
    let style = l.style;
    let mut line = Line {
        text: String::new(),
        column: 0,
    };
    let (class, ty) = type_text(r.ty, r.class, style);
    line.put(&shown_name(&r.name, style.letters));
    if style.ttl {
        line.to(columns(style, 0));
        line.put(&match style.units {
            true => duration(r.ttl, true),
            false => r.ttl.to_string(),
        });
    }
    if style.class {
        line.to(columns(style, 1));
        line.put(&class);
    }
    line.to(columns(style, 2));
    line.put(&ty);
    let data = rdata(r, l);
    if !data.is_empty() {
        line.to(columns(style, 3));
        line.put(&data);
    }
    line.text
}
/// A message that could not be read.
pub fn packet(bytes: &[u8], why: &str) -> String {
    let mut out = format!(";; Got bad packet: {why}\n{} bytes\n", bytes.len());
    for line in bytes.chunks(16) {
        let hex: String = line.iter().map(|b| format!("{b:02x} ")).collect();
        let text = line.iter().map(|b| {
            if b.is_ascii_graphic() {
                char::from(*b)
            } else {
                '.'
            }
        });
        let _ = writeln!(out, "{hex:<48}         {}", text.collect::<String>());
    }
    out
}
const OPCODES: [&str; 7] = [
    "QUERY",
    "IQUERY",
    "STATUS",
    "RESERVED3",
    "NOTIFY",
    "UPDATE",
    "RESERVED6",
];
pub fn opcode_name(code: u16) -> String {
    let name = OPCODES.get(usize::from(code));
    name.map_or_else(|| format!("RESERVED{code}"), |n| (*n).into())
}
/// The lines about a message as a whole.
/// The names of the flags that are set, each after a space.
pub fn flags(m: &Message) -> String {
    let names = [
        (0x8000, "qr"),
        (0x400, "aa"),
        (0x200, "tc"),
        (0x100, "rd"),
        (0x80, "ra"),
        (0x20, "ad"),
        (0x10, "cd"),
    ];
    let set = names.iter().filter(|(bit, _)| m.flags & bit != 0);
    set.map(|(_, name)| format!(" {name}")).collect()
}
pub fn header(m: &Message) -> String {
    let mut out = format!(
        ";; ->>HEADER<<- opcode: {}, status: {}, id: {}\n;; flags:{}",
        opcode_name(m.opcode()),
        rcode(m.rcode()),
        m.id,
        flags(m)
    );
    if m.flags & 0x40 != 0 {
        out += "; MBZ: 0x4";
    }
    let [asked, answers, authority, additional] = m.counts;
    let _ = writeln!(
        out,
        "; QUERY: {asked}, ANSWER: {answers}, AUTHORITY: {authority}, ADDITIONAL: {additional}"
    );
    out
}
