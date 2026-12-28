//! What a certificate says, in the words and the layout of programs that print
//! one (RFC 5280, with the names that x509(1ssl) prints). It judges nothing, and
//! reads certificates that this client has no use for.
use super::Der;
use std::io::Write;

/// The parts of a certificate as text.
pub struct Sheet {
    /// The names, such as "C=US; O=Some Company; CN=Some Name".
    pub subject: Vec<u8>,
    pub issuer: Vec<u8>,
    /// When it begins and ends to count.
    pub start: String,
    pub end: String,
    /// The kind of the key, its size, and its strength in bits.
    pub key: Option<(String, usize, usize)>,
    /// How the issuer signed it.
    pub algorithm: String,
    /// All that it says, as names and values.
    pub fields: Vec<(String, Vec<u8>)>,
}

/// The short names of what the names of people and companies have.
const PARTS: [(&str, &str); 38] = [
    ("2.5.4.3", "CN"),
    ("2.5.4.4", "SN"),
    ("2.5.4.5", "serialNumber"),
    ("2.5.4.6", "C"),
    ("2.5.4.7", "L"),
    ("2.5.4.8", "ST"),
    ("2.5.4.9", "street"),
    ("2.5.4.10", "O"),
    ("2.5.4.11", "OU"),
    ("2.5.4.12", "title"),
    ("2.5.4.13", "description"),
    ("2.5.4.14", "searchGuide"),
    ("2.5.4.15", "businessCategory"),
    ("2.5.4.16", "postalAddress"),
    ("2.5.4.17", "postalCode"),
    ("2.5.4.18", "postOfficeBox"),
    ("2.5.4.19", "physicalDeliveryOfficeName"),
    ("2.5.4.20", "telephoneNumber"),
    ("2.5.4.41", "name"),
    ("2.5.4.42", "GN"),
    ("2.5.4.43", "initials"),
    ("2.5.4.44", "generationQualifier"),
    ("2.5.4.45", "x500UniqueIdentifier"),
    ("2.5.4.46", "dnQualifier"),
    ("2.5.4.51", "houseIdentifier"),
    ("2.5.4.65", "pseudonym"),
    ("2.5.4.72", "role"),
    ("2.5.4.97", "organizationIdentifier"),
    ("0.9.2342.19200300.100.1.1", "UID"),
    ("0.9.2342.19200300.100.1.3", "mail"),
    ("0.9.2342.19200300.100.1.25", "DC"),
    ("1.2.840.113549.1.9.1", "emailAddress"),
    ("1.2.840.113549.1.9.2", "unstructuredName"),
    ("1.2.840.113549.1.9.8", "unstructuredAddress"),
    ("1.3.6.1.4.1.311.60.2.1.1", "jurisdictionL"),
    ("1.3.6.1.4.1.311.60.2.1.2", "jurisdictionST"),
    ("1.3.6.1.4.1.311.60.2.1.3", "jurisdictionC"),
    ("1.2.643.100.1", "OGRN"),
];

/// The names of everything else.
const WORDS: [(&str, &str); 92] = [
    ("1.2.840.113549.1.1.1", "rsaEncryption"),
    ("1.2.840.113549.1.1.2", "md2WithRSAEncryption"),
    ("1.2.840.113549.1.1.4", "md5WithRSAEncryption"),
    ("1.2.840.113549.1.1.5", "sha1WithRSAEncryption"),
    ("1.2.840.113549.1.1.10", "rsassaPss"),
    ("1.2.840.113549.1.1.11", "sha256WithRSAEncryption"),
    ("1.2.840.113549.1.1.12", "sha384WithRSAEncryption"),
    ("1.2.840.113549.1.1.13", "sha512WithRSAEncryption"),
    ("1.2.840.113549.1.1.14", "sha224WithRSAEncryption"),
    ("1.2.840.10040.4.1", "dsaEncryption"),
    ("1.2.840.10040.4.3", "dsaWithSHA1"),
    ("2.16.840.1.101.3.4.3.1", "dsa_with_SHA224"),
    ("2.16.840.1.101.3.4.3.2", "dsa_with_SHA256"),
    ("1.2.840.10045.2.1", "id-ecPublicKey"),
    ("1.2.840.10045.4.1", "ecdsa-with-SHA1"),
    ("1.2.840.10045.4.3.1", "ecdsa-with-SHA224"),
    ("1.2.840.10045.4.3.2", "ecdsa-with-SHA256"),
    ("1.2.840.10045.4.3.3", "ecdsa-with-SHA384"),
    ("1.2.840.10045.4.3.4", "ecdsa-with-SHA512"),
    ("1.3.101.112", "ED25519"),
    ("1.3.101.113", "ED448"),
    ("2.16.840.1.101.3.4.3.17", "ML-DSA-44"),
    ("2.16.840.1.101.3.4.3.18", "ML-DSA-65"),
    ("2.16.840.1.101.3.4.3.19", "ML-DSA-87"),
    ("2.5.29.9", "X509v3 Subject Directory Attributes"),
    ("2.5.29.14", "X509v3 Subject Key Identifier"),
    ("2.5.29.15", "X509v3 Key Usage"),
    ("2.5.29.16", "X509v3 Private Key Usage Period"),
    ("2.5.29.17", "X509v3 Subject Alternative Name"),
    ("2.5.29.18", "X509v3 Issuer Alternative Name"),
    ("2.5.29.19", "X509v3 Basic Constraints"),
    ("2.5.29.30", "X509v3 Name Constraints"),
    ("2.5.29.31", "X509v3 CRL Distribution Points"),
    ("2.5.29.32", "X509v3 Certificate Policies"),
    ("2.5.29.32.0", "X509v3 Any Policy"),
    ("2.5.29.33", "X509v3 Policy Mappings"),
    ("2.5.29.35", "X509v3 Authority Key Identifier"),
    ("2.5.29.36", "X509v3 Policy Constraints"),
    ("2.5.29.37", "X509v3 Extended Key Usage"),
    ("2.5.29.37.0", "Any Extended Key Usage"),
    ("2.5.29.46", "X509v3 Freshest CRL"),
    ("2.5.29.54", "X509v3 Inhibit Any Policy"),
    ("2.5.29.56", "X509v3 No Revocation Available"),
    ("1.3.6.1.5.5.7.1.1", "Authority Information Access"),
    ("1.3.6.1.5.5.7.1.2", "Biometric Info"),
    ("1.3.6.1.5.5.7.1.3", "qcStatements"),
    ("1.3.6.1.5.5.7.1.11", "Subject Information Access"),
    ("1.3.6.1.5.5.7.1.14", "Proxy Certificate Information"),
    ("1.3.6.1.5.5.7.1.24", "TLS Feature"),
    ("1.3.6.1.5.5.7.3.1", "TLS Web Server Authentication"),
    ("1.3.6.1.5.5.7.3.2", "TLS Web Client Authentication"),
    ("1.3.6.1.5.5.7.3.3", "Code Signing"),
    ("1.3.6.1.5.5.7.3.4", "E-mail Protection"),
    ("1.3.6.1.5.5.7.3.5", "IPSec End System"),
    ("1.3.6.1.5.5.7.3.6", "IPSec Tunnel"),
    ("1.3.6.1.5.5.7.3.7", "IPSec User"),
    ("1.3.6.1.5.5.7.3.8", "Time Stamping"),
    ("1.3.6.1.5.5.7.3.9", "OCSP Signing"),
    ("1.3.6.1.5.5.7.3.17", "ipsec Internet Key Exchange"),
    ("1.3.6.1.5.5.7.3.21", "SSH Client"),
    ("1.3.6.1.5.5.7.3.22", "SSH Server"),
    ("1.3.6.1.5.2.3.4", "PKINIT Client Auth"),
    ("1.3.6.1.5.2.3.5", "Signing KDC Response"),
    ("1.3.6.1.5.5.7.48.1", "OCSP"),
    ("1.3.6.1.5.5.7.48.1.5", "OCSP No Check"),
    ("1.3.6.1.5.5.7.48.2", "CA Issuers"),
    ("1.3.6.1.5.5.7.48.3", "AD Time Stamping"),
    ("1.3.6.1.5.5.7.48.5", "CA Repository"),
    (
        "1.3.6.1.4.1.311.2.1.21",
        "Microsoft Individual Code Signing",
    ),
    (
        "1.3.6.1.4.1.311.2.1.22",
        "Microsoft Commercial Code Signing",
    ),
    ("1.3.6.1.4.1.311.10.3.1", "Microsoft Trust List Signing"),
    ("1.3.6.1.4.1.311.10.3.3", "Microsoft Server Gated Crypto"),
    ("1.3.6.1.4.1.311.10.3.4", "Microsoft Encrypted File System"),
    ("1.3.6.1.4.1.311.20.2.2", "Microsoft Smartcard Login"),
    ("1.3.6.1.4.1.311.21.7", "Microsoft certificate template"),
    (
        "1.3.6.1.4.1.311.21.10",
        "Microsoft Application Policies Extension",
    ),
    ("1.3.6.1.4.1.311.25.2", "Microsoft NTDS CA Extension"),
    ("1.3.6.1.4.1.11129.2.4.2", "CT Precertificate SCTs"),
    ("1.3.6.1.4.1.11129.2.4.3", "CT Precertificate Poison"),
    ("1.3.6.1.4.1.11129.2.4.4", "CT Precertificate Signer"),
    ("2.16.840.1.113730.1.1", "Netscape Cert Type"),
    ("2.16.840.1.113730.1.2", "Netscape Base Url"),
    ("2.16.840.1.113730.1.3", "Netscape Revocation Url"),
    ("2.16.840.1.113730.1.4", "Netscape CA Revocation Url"),
    ("2.16.840.1.113730.1.7", "Netscape Renewal Url"),
    ("2.16.840.1.113730.1.8", "Netscape CA Policy Url"),
    ("2.16.840.1.113730.1.12", "Netscape SSL Server Name"),
    ("2.16.840.1.113730.1.13", "Netscape Comment"),
    ("2.16.840.1.113730.4.1", "Netscape Server Gated Crypto"),
    ("1.2.840.113549.1.9.14", "Extension Request"),
    ("1.2.840.113549.1.9.15", "S/MIME Capabilities"),
    ("1.3.6.1.5.5.7.48.1.7", "OCSP Service Locator"),
];

/// An object identifier in numbers (X.690 section 8.19).
fn dotted(oid: &[u8]) -> String {
    let mut out = String::new();
    let mut value = 0u128;
    for byte in oid {
        value = (value << 7) | u128::from(byte & 127);
        if byte & 128 != 0 {
            continue;
        }
        if out.is_empty() {
            let first = (value / 40).min(2);
            out = format!("{first}.{}", value - 40 * first);
        } else {
            out += &format!(".{value}");
        }
        value = 0;
    }
    out
}
fn find(table: &[(&str, &str)], oid: &[u8]) -> String {
    let number = dotted(oid);
    let own = table.iter().find(|(own, _)| *own == number);
    own.map_or(number, |(_, name)| (*name).into())
}
fn word(oid: &[u8]) -> String {
    find(&WORDS, oid)
}

/// The characters of a string, by its type.
fn text(tag: u8, raw: &[u8]) -> String {
    let wide = |unit: usize| {
        raw.chunks(unit)
            .map(move |part| part.iter().fold(0u32, |n, b| (n << 8) | u32::from(*b)))
    };
    match tag {
        12 => String::from_utf8_lossy(raw).into_owned(),
        30 => {
            let units = wide(2).map(|unit| unit as u16);
            char::decode_utf16(units)
                .map(|c| c.unwrap_or('\u{fffd}'))
                .collect()
        }
        28 => wide(4)
            .map(|unit| char::from_u32(unit).unwrap_or('\u{fffd}'))
            .collect(),
        _ => raw.iter().map(|b| char::from(*b)).collect(),
    }
}
/// Text of a certificate with its control characters as \0A. Written as they
/// are, they would let a server add lines to what a program says.
pub fn printable(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut add = |bad: bool, raw: &[u8]| match bad {
        true => raw
            .iter()
            .for_each(|b| out.extend(format!("\\{b:02X}").bytes())),
        false => out.extend(raw),
    };
    for part in raw.utf8_chunks() {
        for c in part.valid().chars() {
            add(c.is_control(), c.encode_utf8(&mut [0; 4]).as_bytes());
        }
        // A terminal can take such a byte for a control character of Latin-1.
        for &byte in part.invalid() {
            add(char::from(byte).is_control(), &[byte]);
        }
    }
    out
}
/// How a name looks.
#[derive(Clone, Copy, PartialEq)]
enum Style {
    /// C=US; CN=Name
    Plain,
    /// C = US, CN = Name
    Quoted,
    /// /C=US/CN=Name
    Slashes,
}
fn quoted(value: &str) -> Vec<u8> {
    let special = |c: char| matches!(c, ',' | '+' | '<' | '>' | ';');
    let quotes = value.contains(special) || value.starts_with([' ', '#']) || value.ends_with(' ');
    let mut out = Vec::new();
    for byte in value.bytes() {
        match byte {
            b'"' | b'\\' => out.extend([b'\\', byte]),
            32..127 => out.push(byte),
            _ => out.extend(format!("\\{byte:02X}").bytes()),
        }
    }
    if quotes {
        out.insert(0, b'"');
        out.push(b'"');
    }
    out
}
fn value(style: Style, tag: u8, raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    match style {
        Style::Quoted => return quoted(&text(tag, raw)),
        Style::Plain => {
            for c in text(tag, raw).chars() {
                out.extend(match u32::from(c) {
                    code if c.is_control() => format!("\\{code:02X}").into(),
                    code @ 0..256 => vec![code as u8],
                    code @ 256..0x1_0000 => format!("\\U{code:04X}").into(),
                    code => format!("\\W{code:08X}").into(),
                });
            }
        }
        Style::Slashes => {
            for &byte in raw {
                match byte {
                    b'/' | b'+' => out.extend([b'\\', byte]),
                    32..127 => out.push(byte),
                    _ => out.extend(format!("\\x{byte:02X}").bytes()),
                }
            }
        }
    }
    out
}
/// A set of attributes, which most often is one.
fn attributes(mut set: Der, style: Style) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    while set.peek().is_some() {
        let mut pair = set.seq()?;
        let name = find(&PARTS, pair.oid()?);
        let tag = pair.peek()?;
        if !out.is_empty() {
            out.extend(if style == Style::Slashes { "+" } else { " + " }.bytes());
        }
        out.extend(name.bytes());
        out.extend(if style == Style::Quoted { " = " } else { "=" }.bytes());
        out.extend(value(style, tag, pair.read(tag)?));
    }
    Some(out)
}
/// A Name (section 4.1.2.4), from what is inside it.
fn name(mut sets: Der, style: Style) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    while sets.peek().is_some() {
        let own = attributes(Der(sets.read(49)?), style)?;
        match style {
            Style::Slashes => out.push(b'/'),
            _ if out.is_empty() => {}
            Style::Plain => out.extend(b"; "),
            Style::Quoted => out.extend(b", "),
        }
        out.extend(own);
    }
    Some(out)
}

/// A name as RFC 2253 has it: from its end on, such as "CN=Name,O=Company\, Inc.,C=US".
fn backwards(mut sets: Der) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    while sets.peek().is_some() {
        let mut set = Der(sets.read(49)?);
        let mut own = Vec::new();
        while set.peek().is_some() {
            let mut pair = set.seq()?;
            let name = find(&PARTS, pair.oid()?);
            let tag = pair.peek()?;
            let (whole, raw) = pair.element(tag)?;
            // What has no name here, or is no text, is shown as it is encoded.
            let is_text = matches!(tag, 12 | 18 | 19 | 20 | 22 | 26 | 27 | 28 | 30);
            let value = match name.starts_with(|c: char| c.is_ascii_digit()) || !is_text {
                true => {
                    let digits = whole.iter().map(|byte| format!("{byte:02X}"));
                    format!("#{}", digits.collect::<String>()).into()
                }
                false => escaped(&text(tag, raw)),
            };
            own.push([name.as_bytes(), b"=", &value].concat());
        }
        own.reverse();
        out.push(own.join(&b"+"[..]));
    }
    out.reverse();
    Some(out.join(&b","[..]))
}
fn escaped(value: &str) -> Vec<u8> {
    let mut out = Vec::new();
    let last = value.len().wrapping_sub(1);
    for (at, byte) in value.bytes().enumerate() {
        match byte {
            b',' | b'+' | b'"' | b'\\' | b'<' | b'>' | b';' => out.extend([b'\\', byte]),
            b' ' if at == 0 || at == last => out.extend(b"\\ "),
            b'#' if at == 0 => out.extend(b"\\#"),
            32..127 => out.push(byte),
            _ => out.extend(format!("\\{byte:02X}").bytes()),
        }
    }
    out
}

/// What a certificate says about its holder, as a server passes it on to an application.
pub struct Card {
    /// The names from their end on, as RFC 2253 has them.
    pub subject: Vec<u8>,
    pub issuer: Vec<u8>,
    /// The names as "/C=US/CN=Name".
    pub old_subject: Vec<u8>,
    pub old_issuer: Vec<u8>,
    /// The number in pairs of digits.
    pub serial: String,
    pub start: String,
    pub end: String,
    /// The end in seconds since 1970.
    pub until: i64,
}
impl Card {
    /// Read a certificate. None when it is none.
    pub fn read(raw: &[u8]) -> Option<Self> {
        let mut own = Der::sequence(raw)?.seq()?;
        if own.peek()? == 0xa0 {
            own.read(0xa0)?;
        }
        let (negative, serial) = integer(own.read(2)?);
        let serial: String = serial.iter().map(|byte| format!("{byte:02X}")).collect();
        own.seq()?;
        let issuer = own.seq()?;
        let mut span = own.seq()?;
        let (start, mut last) = (time(&mut span)?, span);
        let subject = own.seq()?;
        Some(Self {
            subject: backwards(subject)?,
            issuer: backwards(issuer)?,
            old_subject: name(subject, Style::Slashes)?,
            old_issuer: name(issuer, Style::Slashes)?,
            serial: if negative { "-" } else { "" }.to_owned() + &serial,
            start,
            end: time(&mut span)?,
            until: last.time()?,
        })
    }
}

const MONTHS: [&str; 12] = [
    "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
];
/// A time, such as "Jan  5 10:20:30 2026 GMT".
fn time(der: &mut Der) -> Option<String> {
    let tag = der.peek()?;
    let mut check = *der;
    let digits = String::from_utf8(der.read(tag)?.to_vec()).ok()?;
    if check.time().is_none() {
        return Some("Bad time value".into());
    }
    let (year, rest) = digits.split_at(digits.len() - 11);
    let century = match year {
        _ if year.len() == 4 => "",
        _ if year < "50" => "20",
        _ => "19",
    };
    let month = MONTHS[rest[..2].parse::<usize>().ok()? - 1];
    let day: u8 = rest[2..4].parse().ok()?;
    let (hour, minute, second) = (&rest[4..6], &rest[6..8], &rest[8..10]);
    Some(format!(
        "{month} {day:2} {hour}:{minute}:{second} {century}{year} GMT"
    ))
}
/// The time of a log in milliseconds since 1970.
fn stamp(milliseconds: u64) -> String {
    let (seconds, rest) = (milliseconds / 1000, milliseconds % 1000);
    let (mut days, clock) = (seconds / 86400, seconds % 86400);
    let leap = |y: u64| y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
    // Every 400 years are alike.
    let mut year = 1970 + 400 * (days / 146_097);
    days %= 146_097;
    while days >= 365 + u64::from(leap(year)) {
        days -= 365 + u64::from(leap(year));
        year += 1;
    }
    let mut month = 0;
    loop {
        let size = match month {
            1 => 28 + u64::from(leap(year)),
            3 | 5 | 8 | 10 => 30,
            _ => 31,
        };
        if days < size {
            break;
        }
        days -= size;
        month += 1;
    }
    let (hour, minute, second) = (clock / 3600, clock / 60 % 60, clock % 60);
    let (name, day) = (MONTHS[month], days + 1);
    format!("{name} {day:2} {hour:02}:{minute:02}:{second:02}.{rest:03} {year} GMT")
}

/// Bytes in pairs of digits, with colons between them.
fn colons(raw: &[u8]) -> String {
    let pairs: Vec<String> = raw.iter().map(|b| format!("{b:02X}")).collect();
    pairs.join(":")
}
/// The same in rows of 16 bytes.
fn rows(raw: &[u8]) -> String {
    let rows: Vec<String> = raw.chunks(16).map(colons).collect();
    rows.join(":\n                ")
}
/// An integer as it is encoded, with its sign and its size.
fn integer(raw: &[u8]) -> (bool, Vec<u8>) {
    let negative = raw.first().is_some_and(|b| b & 128 != 0);
    let mut out = raw.to_vec();
    if negative {
        // The two's complement.
        let mut carry = true;
        for byte in out.iter_mut().rev() {
            (*byte, carry) = (!*byte).overflowing_add(carry.into());
        }
    }
    if out.len() > 1 && out[0] == 0 {
        out.remove(0);
    }
    (negative, out)
}
fn decimal(raw: &[u8]) -> Option<String> {
    let (negative, own) = integer(raw);
    if own.is_empty() || own.len() > 15 {
        return None;
    }
    let value = own.iter().fold(0i128, |n, b| (n << 8) | i128::from(*b));
    Some(if negative { -value } else { value }.to_string())
}
/// The names of the bits that are set, the first of which is the highest.
fn bits(raw: &[u8], names: &[&str]) -> String {
    let set = |at: &usize| {
        let byte = raw.get(1 + at / 8);
        byte.is_some_and(|byte| byte & (128 >> (at % 8)) != 0)
    };
    let own: Vec<&str> = (0..names.len()).filter(set).map(|at| names[at]).collect();
    own.join(", ")
}
/// An address, and the mask of a limit, which has the same size.
fn addresses(raw: &[u8], masked: bool) -> String {
    let one = |raw: &[u8]| match raw.len() {
        4 => {
            let parts: Vec<String> = raw.iter().map(u8::to_string).collect();
            parts.join(".")
        }
        16 => {
            let part = |pair: &[u8]| format!("{:X}", u16::from_be_bytes([pair[0], pair[1]]));
            let parts: Vec<String> = raw.chunks(2).map(part).collect();
            parts.join(":")
        }
        _ => "<invalid>".into(),
    };
    if masked && matches!(raw.len(), 8 | 32) {
        let (address, mask) = raw.split_at(raw.len() / 2);
        return format!("{}/{}", one(address), one(mask));
    }
    one(raw)
}
/// A GeneralName (section 4.2.1.6). The lists of names and of limits differ in a
/// few words.
fn general(names: &mut Der, listed: bool) -> Option<Vec<u8>> {
    let tag = names.peek()?;
    let raw = names.read(tag)?;
    let with = |title: &str, value: &[u8]| Some([title.as_bytes(), value].concat());
    match tag {
        0x81 => with("email:", &printable(raw)),
        0x82 => with("DNS:", &printable(raw)),
        0x86 => with("URI:", &printable(raw)),
        0x87 if listed => with("IP Address:", addresses(raw, false).as_bytes()),
        0x87 => with("IP:", addresses(raw, true).as_bytes()),
        0x88 => with("Registered ID:", word(raw).as_bytes()),
        0xa4 => {
            let style = if listed {
                Style::Slashes
            } else {
                Style::Quoted
            };
            with("DirName:", &name(Der::sequence(raw)?, style)?)
        }
        0xa0 => {
            let mut own = Der(raw);
            let kind = match &dotted(own.oid()?)[..] {
                "1.3.6.1.4.1.311.20.2.3" => "UPN".into(),
                number => number.to_string(),
            };
            let mut own = Der(own.read(0xa0)?);
            let tag = own.peek()?;
            let value = own.read(tag)?;
            let value = match tag {
                12 | 19 | 20 | 22 => printable(value),
                _ => b"<unsupported>".to_vec(),
            };
            with(&format!("othername: {kind}:"), &value)
        }
        0xa3 => with("X400Name:<unsupported>", b""),
        0xa5 => with("EdiPartyName:<unsupported>", b""),
        _ => None,
    }
}
/// Names, each after `before`.
fn generals(mut names: Der, listed: bool, before: &str, between: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    while names.peek().is_some() {
        if !out.is_empty() {
            out.extend(between.bytes());
        }
        out.extend(before.bytes());
        out.extend(general(&mut names, listed)?);
    }
    Some(out)
}

/// Where lists of revoked certificates are (section 4.2.1.13).
fn points(mut list: Der) -> Option<Vec<u8>> {
    const REASONS: [&str; 9] = [
        "Unused",
        "Key Compromise",
        "CA Compromise",
        "Affiliation Changed",
        "Superseded",
        "Cessation Of Operation",
        "Certificate Hold",
        "Privilege Withdrawn",
        "AA Compromise",
    ];
    let mut out = Vec::new();
    while list.peek().is_some() {
        if !out.is_empty() {
            out.push(b'\n');
        }
        let mut point = list.seq()?;
        if point.peek() == Some(0xa0) {
            let mut place = Der(point.read(0xa0)?);
            if place.peek() == Some(0xa0) {
                out.extend(b"Full Name:\n");
                out.extend(generals(Der(place.read(0xa0)?), false, "  ", "\n")?);
            } else {
                out.extend(b"Relative Name:\n  ");
                out.extend(attributes(Der(place.read(0xa1)?), Style::Quoted)?);
            }
            out.push(b'\n');
        }
        if point.peek() == Some(0x81) {
            let reasons = bits(point.read(0x81)?, &REASONS);
            writeln!(out, "Reasons:\n  {reasons}").ok()?;
        }
        if point.peek() == Some(0xa2) {
            out.extend(b"CRL Issuer:\n");
            out.extend(generals(Der(point.read(0xa2)?), false, "  ", "\n")?);
        }
    }
    Some(out)
}
/// Section 4.2.1.4.
fn policies(mut list: Der) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    while list.peek().is_some() {
        let mut policy = list.seq()?;
        writeln!(out, "Policy: {}", word(policy.oid()?)).ok()?;
        if policy.peek().is_none() {
            continue;
        }
        let mut more = policy.seq()?;
        while more.peek().is_some() {
            let mut own = more.seq()?;
            let kind = dotted(own.oid()?);
            if kind == "1.3.6.1.5.5.7.2.1" {
                out.extend(b"  CPS: ");
                out.extend(printable(own.read(22)?));
                out.push(b'\n');
                continue;
            }
            if kind != "1.3.6.1.5.5.7.2.2" {
                writeln!(out, "  Unknown Qualifier: {kind}").ok()?;
                continue;
            }
            out.extend(b"  User Notice:\n");
            let mut notice = own.seq()?;
            if notice.peek() == Some(48) {
                let mut reference = notice.seq()?;
                let tag = reference.peek()?;
                out.extend(b"    Organization: ");
                out.extend(printable(reference.read(tag)?));
                let mut numbers = reference.seq()?;
                let mut own = Vec::new();
                while numbers.peek().is_some() {
                    own.push(decimal(numbers.read(2)?)?);
                }
                let title = if own.len() > 1 { "Numbers" } else { "Number" };
                writeln!(out, "\n    {title}: {}", own.join(", ")).ok()?;
            }
            if let Some(tag) = notice.peek() {
                out.extend(b"    Explicit Text: ");
                out.extend(printable(notice.read(tag)?));
                out.push(b'\n');
            }
        }
    }
    Some(out)
}
/// The promises of logs to show a certificate (RFC 6962 section 3.3).
fn promises(list: &[u8]) -> Option<Vec<u8>> {
    fn take<'a>(raw: &mut &'a [u8]) -> Option<&'a [u8]> {
        crate::vector(raw, 2).ok()
    }
    let mut list = list;
    let mut list = take(&mut list)?;
    let mut out = Vec::new();
    while !list.is_empty() {
        let whole = take(&mut list)?;
        if !out.is_empty() {
            out.push(b'\n');
        }
        out.extend(b"Signed Certificate Timestamp:\n    Version   : ");
        if whole.first() != Some(&0) || whole.len() < 43 {
            write!(out, "unknown\n                {}", rows(whole)).ok()?;
            continue;
        }
        let (log, mut own) = whole[1..].split_at(32);
        let time = crate::number(&mut own, 8).ok()?;
        let extensions = match take(&mut own)? {
            [] => "none".into(),
            own => colons(own),
        };
        let kind = match own.get(..2)? {
            [4, 3] => "ecdsa-with-SHA256".to_string(),
            [4, 1] => "sha256WithRSAEncryption".into(),
            other => colons(other),
        };
        let mut own = &own[2..];
        let signature = take(&mut own)?;
        write!(
            out,
            "v1 (0x0)\n    Log ID    : {}\n    Timestamp : {}\n    Extensions: {extensions}\n    \
             Signature : {kind}\n                {}",
            rows(log),
            stamp(time as u64),
            rows(signature)
        )
        .ok()?;
    }
    Some(out)
}
/// Limits on the names below an authority (section 4.2.1.10).
fn limits(mut own: Der) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    for (tag, title) in [(0xa0, "Permitted"), (0xa1, "Excluded")] {
        if own.peek() != Some(tag) {
            continue;
        }
        writeln!(out, "{title}:").ok()?;
        let mut trees = Der(own.read(tag)?);
        while trees.peek().is_some() {
            out.extend(b"  ");
            out.extend(general(&mut trees.seq()?, false)?);
            out.push(b'\n');
        }
    }
    Some(out)
}

/// The value of an extension. None for a kind or a form that is unknown here.
fn extension(kind: &str, raw: &[u8]) -> Option<Vec<u8>> {
    const USES: [&str; 9] = [
        "Digital Signature",
        "Non Repudiation",
        "Key Encipherment",
        "Data Encipherment",
        "Key Agreement",
        "Certificate Sign",
        "CRL Sign",
        "Encipher Only",
        "Decipher Only",
    ];
    const NETSCAPE: [&str; 8] = [
        "SSL Client",
        "SSL Server",
        "S/MIME",
        "Object Signing",
        "Unused",
        "SSL CA",
        "S/MIME CA",
        "Object Signing CA",
    ];
    let mut own = Der(raw);
    let kind = kind.strip_prefix("2.5.29.").unwrap_or(kind);
    Some(match kind {
        "14" => colons(own.read(4)?).into(),
        "15" => bits(own.read(3)?, &USES).into(),
        "2.16.840.1.113730.1.1" => bits(own.read(3)?, &NETSCAPE).into(),
        "17" | "18" => generals(Der::sequence(raw)?, true, "", ", ")?,
        "19" => {
            let mut own = own.seq()?;
            let mut out = if own.flag()? { "CA:TRUE" } else { "CA:FALSE" }.to_string();
            if own.peek().is_some() {
                out += &format!(", pathlen:{}", decimal(own.read(2)?)?);
            }
            out.into()
        }
        "30" => limits(own.seq()?)?,
        "31" | "46" => points(own.seq()?)?,
        "32" => policies(own.seq()?)?,
        "33" => {
            let (mut own, mut out) = (own.seq()?, Vec::new());
            while own.peek().is_some() {
                let mut pair = own.seq()?;
                out.push(format!("{}:{}", word(pair.oid()?), word(pair.oid()?)));
            }
            out.join(", ").into()
        }
        "35" => {
            let (mut own, mut out) = (own.seq()?, Vec::new());
            let key = match own.peek() {
                Some(0x80) => Some(colons(own.read(0x80)?)),
                _ => None,
            };
            let more = own.peek().is_some();
            if let Some(key) = key {
                out.extend(if more { "keyid:" } else { "" }.bytes());
                out.extend(key.bytes());
            }
            if own.peek() == Some(0xa1) {
                if !out.is_empty() {
                    out.push(b'\n');
                }
                out.extend(generals(Der(own.read(0xa1)?), true, "", ", ")?);
            }
            if own.peek() == Some(0x82) {
                if !out.is_empty() {
                    out.push(b'\n');
                }
                let (_, serial) = integer(own.read(0x82)?);
                write!(out, "serial:{}", colons(&serial)).ok()?;
            }
            out
        }
        "36" => {
            let (mut own, mut out) = (own.seq()?, Vec::new());
            for (tag, title) in [
                (0x80, "Require Explicit Policy"),
                (0x81, "Inhibit Policy Mapping"),
            ] {
                if own.peek() == Some(tag) {
                    out.push(format!("{title}:{}", decimal(own.read(tag)?)?));
                }
            }
            out.join(", ").into()
        }
        "37" => {
            let (mut own, mut out) = (own.seq()?, Vec::new());
            while own.peek().is_some() {
                out.push(word(own.oid()?));
            }
            out.join(", ").into()
        }
        "54" => decimal(own.read(2)?)?.into(),
        "1.3.6.1.5.5.7.1.1" | "1.3.6.1.5.5.7.1.11" => {
            let (mut own, mut out) = (own.seq()?, Vec::new());
            while own.peek().is_some() {
                let mut place = own.seq()?;
                if !out.is_empty() {
                    out.push(b'\n');
                }
                write!(out, "{} - ", word(place.oid()?)).ok()?;
                out.extend(general(&mut place, true)?);
            }
            out
        }
        "1.3.6.1.5.5.7.1.24" => {
            let (mut own, mut out) = (own.seq()?, Vec::new());
            while own.peek().is_some() {
                out.push(match &decimal(own.read(2)?)?[..] {
                    "5" => "status_request".to_string(),
                    "17" => "status_request_v2".into(),
                    other => other.into(),
                });
            }
            out.join(", ").into()
        }
        "1.3.6.1.5.5.7.48.1.5" => Vec::new(),
        "1.3.6.1.4.1.11129.2.4.2" => promises(own.read(4)?)?,
        "1.3.6.1.4.1.11129.2.4.3" => {
            own.read(5)?;
            b"NULL".to_vec()
        }
        _ if kind.starts_with("2.16.840.1.113730.1.") => printable(own.read(22)?),
        _ => return None,
    })
}

/// How many bits of a symmetric key an RSA key is worth, by the formula and the
/// table of the FIPS 140 implementation guidance.
fn strength(size: usize) -> usize {
    match size {
        3072 => 128,
        7680 => 192,
        15360 => 256,
        _ if size < 8 => 0,
        _ => {
            let two = std::f64::consts::LN_2;
            let size = size as f64 * two;
            let own = 1.923 * (size * size.ln() * size.ln()).cbrt() - 4.69;
            ((own / two + 0.5) as usize + 4) & !7
        }
    }
}
/// The kind of a key, and for RSA the modulus and the exponent.
type Kind<'a> = (Option<(String, usize, usize)>, Option<(&'a [u8], &'a [u8])>);
fn key<'a>(algorithm: &mut Der<'a>, data: &'a [u8]) -> Option<Kind<'a>> {
    let kind = dotted(algorithm.oid()?);
    let rsa = |name: &str| {
        let mut own = Der::sequence(data)?;
        let (modulus, exponent) = (own.integer()?, own.integer()?);
        let size = 8 * modulus.len() - modulus[0].leading_zeros() as usize;
        let key = (name.to_string(), size, strength(size));
        Some((Some(key), Some((modulus, exponent))))
    };
    let fixed = |name: &str, size, strength| (Some((name.into(), size, strength)), None);
    Some(match &kind[..] {
        "1.2.840.113549.1.1.1" => rsa("RSA")?,
        "1.2.840.113549.1.1.10" => (rsa("RSA-PSS")?.0, None),
        "1.2.840.10045.2.1" => match &dotted(algorithm.oid()?)[..] {
            "1.2.840.10045.3.1.7" => fixed("EC/prime256v1", 256, 128),
            "1.3.132.0.34" => fixed("EC/secp384r1", 384, 192),
            "1.3.132.0.35" => fixed("EC/secp521r1", 521, 256),
            _ => (None, None),
        },
        "1.3.101.112" => fixed("ED25519", 256, 128),
        "1.3.101.113" => fixed("ED448", 456, 224),
        _ => (None, None),
    })
}

impl Sheet {
    /// Read a certificate. None when it is none.
    pub fn read(raw: &[u8]) -> Option<Self> {
        let mut cert = Der::sequence(raw)?;
        let mut own = cert.seq()?;
        let algorithm = word(cert.seq()?.oid()?);
        let signature = cert.aligned_bits()?;
        let version = match own.peek()? {
            0xa0 => decimal(Der(own.read(0xa0)?).read(2)?)?,
            _ => "0".into(),
        };
        let (negative, serial) = integer(own.read(2)?);
        own.seq()?;
        let issuer = own.seq()?;
        let mut span = own.seq()?;
        let (start, end) = (time(&mut span)?, time(&mut span)?);
        let subject = own.seq()?;
        let mut info = own.seq()?;
        let mut kind = info.seq()?;
        let kinds = word({ kind }.oid()?);
        let (key, rsa) = key(&mut kind, info.aligned_bits()?).unwrap_or_default();
        let hex = |raw: &[u8], end: &str| -> String {
            raw.iter().map(|b| format!("{b:02x}{end}")).collect()
        };
        let mut fields: Vec<(String, Vec<u8>)> = Vec::new();
        let mut add = |name: &str, value: Vec<u8>| fields.push((name.into(), value));
        add("Subject", name(subject, Style::Quoted)?);
        add("Issuer", name(issuer, Style::Quoted)?);
        add("Version", version.into());
        let sign = if negative { "-" } else { "" };
        add(
            "Serial Number",
            (sign.to_string() + &hex(&serial, "")).into(),
        );
        add("Signature Algorithm", algorithm.clone().into());
        add("Public Key Algorithm", kinds.into());
        // Two numbers that no one uses can be before the extensions.
        while let Some(tag) = own.peek() {
            let inside = own.read(tag)?;
            if tag != 0xa3 {
                continue;
            }
            let mut list = Der::sequence(inside)?;
            while list.peek().is_some() {
                let mut one = list.seq()?;
                let oid = one.oid()?;
                one.flag()?;
                let raw = one.read(4)?;
                let mut value = extension(&dotted(oid), raw).unwrap_or_else(|| {
                    let shown = |b: &u8| match b {
                        32..127 => *b,
                        _ => b'.',
                    };
                    raw.iter().map(shown).collect()
                });
                if value.last() == Some(&b'\n') {
                    value.pop();
                }
                add(&word(oid), value);
            }
        }
        add("Start date", start.clone().into());
        add("Expire date", end.clone().into());
        if let (Some((modulus, exponent)), Some((_, size, _))) = (rsa, &key) {
            let number = |raw: &[u8]| {
                let own = hex(raw, "").to_uppercase();
                own.trim_start_matches('0').to_string().into_bytes()
            };
            add("RSA Public Key", size.to_string().into());
            add("rsa(n)", number(modulus));
            add("rsa(e)", number(exponent));
        }
        add("Signature", hex(signature, ":").into());
        Some(Self {
            subject: name(subject, Style::Plain)?,
            issuer: name(issuer, Style::Plain)?,
            start,
            end,
            key,
            algorithm,
            fields,
        })
    }
}

#[test]
fn names_and_numbers() {
    assert_eq!(
        dotted(b"\x2a\x86\x48\x86\xf7\x0d\x01\x01\x0b"),
        "1.2.840.113549.1.1.11"
    );
    assert_eq!(dotted(b"\x88\x37"), "2.999");
    assert_eq!(word(b"\x55\x1d\x20\x00"), "X509v3 Any Policy");
    for (raw, shown) in [
        (&[0x80u8, 1][..], (true, vec![0x7f, 0xff])),
        (&[0xfb], (true, vec![5])),
        (&[0, 0x80], (false, vec![0x80])),
        (&[0], (false, vec![0])),
    ] {
        assert_eq!(integer(raw), shown);
    }
    for (size, own) in [
        (1024, 80),
        (2047, 112),
        (2048, 112),
        (2560, 120),
        (8192, 200),
    ] {
        assert_eq!(strength(size), own);
    }
    assert_eq!(stamp(951_782_400_007), "Feb 29 00:00:00.007 2000 GMT");
    assert_eq!(quoted(" a\"b"), b"\" a\\\"b\"");
    assert_eq!(quoted("\u{e9}\t"), b"\\C3\\A9\\09");
    let plain = |tag, raw| value(Style::Plain, tag, raw);
    assert_eq!(
        plain(12, "\u{e9}\n\u{85}\u{202e}".as_bytes()),
        b"\xe9\\0A\\85\\U202E"
    );
    assert_eq!(plain(19, b"a\x1b[1m\x9b"), b"a\\1B[1m\\9B");
    let raw = "\u{e9}\r\n\u{9b}".as_bytes();
    assert_eq!(printable(raw), "\u{e9}\\0D\\0A\\C2\\9B".as_bytes());
    assert_eq!(printable(b"\xe9\x9b\0"), b"\xe9\\9B\\00");
    let mut names = Der(b"\x82\x03a\nb");
    assert_eq!(general(&mut names, true).unwrap(), b"DNS:a\\0Ab");
}
