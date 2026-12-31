//! What certificates, requests, and lists of revoked certificates say, as people read it.
use super::{
    keys::Public,
    names::{self, words, Look},
};
use bu_cipher::der::Der;
use bu_tls::x509::{self, dotted, integer, long, Extension, Listing, Request, Signed, View};
use std::fmt::Write as _;

// What is left out, and how an unknown extension is shown (openssl-x509(1ssl), Text Printing Flags).
const HEADER: u32 = 1;
const VERSION: u32 = 1 << 1;
const SERIAL: u32 = 1 << 2;
const SIGNAME: u32 = 1 << 3;
const ISSUER: u32 = 1 << 4;
const VALIDITY: u32 = 1 << 5;
const SUBJECT: u32 = 1 << 6;
const KEY: u32 = 1 << 7;
const EXTENSIONS: u32 = 1 << 8;
const SIGNATURE: u32 = 1 << 9;
const AUX: u32 = 1 << 10;
const ATTRIBUTES: u32 = 1 << 11;
const EXT_ERROR: u32 = 1 << 12;
const EXT_PARSE: u32 = 2 << 12;
const EXT_DUMP: u32 = 3 << 12;
const EXT: u32 = 3 << 12;
const SHORTER: u32 = HEADER | VERSION | ISSUER | KEY;
const OPTIONS: [(&str, u32, u32); 19] = [
    ("compatible", 0, !0),
    ("ca_default", SHORTER, !0),
    ("no_header", HEADER, 0),
    ("no_version", VERSION, 0),
    ("no_serial", SERIAL, 0),
    ("no_signame", SIGNAME, 0),
    ("no_validity", VALIDITY, 0),
    ("no_subject", SUBJECT, 0),
    ("no_issuer", ISSUER, 0),
    ("no_pubkey", KEY, 0),
    ("no_extensions", EXTENSIONS, 0),
    ("no_sigdump", SIGNATURE, 0),
    ("no_aux", AUX, 0),
    ("no_attributes", ATTRIBUTES, 0),
    ("ext_default", 0, EXT),
    ("ext_error", EXT_ERROR, EXT),
    ("ext_parse", EXT_PARSE, EXT),
    ("ext_dump", EXT_DUMP, EXT),
    ("no_attributes", ATTRIBUTES, 0),
];
/// Which parts to show, and names how.
#[derive(Clone, Copy)]
pub struct Parts {
    without: u32,
    pub look: Look,
}
impl Default for Parts {
    fn default() -> Self {
        Self {
            without: 0,
            look: names::USUAL,
        }
    }
}
impl Parts {
    /// Take what -certopt or -reqopt says. False for a word that is unknown.
    pub fn choose(&mut self, text: &str) -> bool {
        let own = words(text, self.without, &OPTIONS);
        self.without = own.unwrap_or(self.without);
        own.is_some()
    }
    fn has(self, part: u32) -> bool {
        self.without & part == 0
    }
}

/// Bytes with colons between them, so many in a row, each row behind these spaces.
pub fn rows(raw: &[u8], width: usize, indent: usize) -> String {
    let mut out = String::new();
    let mut left = raw.len();
    for row in raw.chunks(width) {
        out.extend(std::iter::repeat_n(' ', indent));
        for byte in row {
            left -= 1;
            let _ = write!(out, "{byte:02x}{}", if left == 0 { "" } else { ":" });
        }
        out.push('\n');
    }
    out
}
/// Bytes in capitals.
pub fn capitals(raw: &[u8], between: &str) -> String {
    let own: Vec<String> = raw.iter().map(|b| format!("{b:02X}")).collect();
    own.join(between)
}
/// Bytes with their place and their characters, such as "0000 - 30 07 0c   0..".
pub fn dump(raw: &[u8], width: usize, indent: usize) -> String {
    let mut out = String::new();
    for (row, own) in raw.chunks(width).enumerate() {
        let _ = write!(out, "{:indent$}{:04x} - ", "", row * width);
        for at in 0..width {
            match own.get(at) {
                Some(byte) => {
                    let end = if at == 7 { '-' } else { ' ' };
                    let _ = write!(out, "{byte:02x}{end}");
                }
                None => out.push_str("   "),
            }
        }
        out.push_str("  ");
        out.extend(own.iter().map(|b| dotted_out(*b)));
        out.push('\n');
    }
    out
}
fn dotted_out(byte: u8) -> char {
    match byte {
        32..127 => char::from(byte),
        _ => '.',
    }
}
/// A serial number as hexadecimal digits, with its sign.
pub fn serial(raw: &[u8]) -> String {
    let (negative, own) = integer(raw);
    format!("{}{}", if negative { "-" } else { "" }, capitals(&own, ""))
}
/// A time, or the other form of -dateopt, 2026-01-01 00:00:00Z. `raw` has its tag and length.
pub fn time(raw: &[u8], iso: bool) -> String {
    let mut own = Der(raw);
    let shown = x509::time(&mut own).unwrap_or_else(|| "Bad time value".into());
    if !iso || shown.starts_with("Bad") {
        return shown;
    }
    let mut own = Der(raw);
    let digits = own.peek().and_then(|tag| own.read(tag)).unwrap_or_default();
    let digits = String::from_utf8_lossy(digits);
    let (year, rest) = digits.split_at(digits.len() - 11);
    // The year with its century is at the end of the usual form.
    let century = &shown[shown.len() - 8..shown.len() - 4];
    let part = |at: usize| &rest[at..at + 2];
    let year = if year.len() == 4 { year } else { century };
    let clock = format!("{}:{}:{}", part(4), part(6), part(8));
    format!("{year}-{}-{} {clock}Z", part(0), part(2))
}

/// The numbers of RSASSA-PSS (RFC 4055 section 3.1), if this is its AlgorithmIdentifier.
fn pss(mut own: Der) -> Option<String> {
    if own.oid()? != b"\x2a\x86\x48\x86\xf7\x0d\x01\x01\x0a" {
        return None;
    }
    let name = |raw: &[u8]| {
        let kind = Der::sequence(raw).and_then(|mut own| own.oid());
        kind.map_or("(INVALID)".into(), long)
    };
    let (mut hash, mut mask) = ("sha1 (default)".into(), "mgf1 with sha1 (default)".into());
    let (mut salt, mut trailer) = ("0x14 (default)".into(), "0x01 (default)".to_string());
    let hex = |raw: &[u8]| {
        Some(format!(
            "0x{}",
            capitals(&integer({ Der(raw) }.read(2)?).1, "")
        ))
    };
    let mut own = own.seq()?;
    while let Some(tag) = own.peek() {
        let raw = own.read(tag)?;
        match tag {
            0xa0 => hash = name(raw),
            0xa1 => {
                let mut own = Der::sequence(raw)?;
                let kind = long(own.oid()?);
                mask = format!("{kind} with {}", name(own.0));
            }
            0xa2 => salt = hex(raw)?,
            _ => trailer = hex(raw)?,
        }
    }
    Some(format!(
        "        \n        Hash Algorithm: {hash}\n        Mask Algorithm: {mask}\n         \
         Salt Length: {salt}\n        Trailer Field: {trailer}\n"
    ))
}
fn algorithm(own: Der) -> String {
    let name = { own }.oid().map_or("NULL".into(), long);
    let more = pss(own).unwrap_or_else(|| "\n".into());
    format!("        Signature Algorithm: {name}{more}")
}
pub fn signature(out: &mut Vec<u8>, signed: &Signed) {
    let name = { signed.algorithm }.oid().map_or("NULL".into(), long);
    let more = pss(signed.algorithm).unwrap_or_else(|| "\n".into());
    out.extend(format!("    Signature Algorithm: {name}\n    Signature Value:{more}").bytes());
    out.extend(match pair(signed) {
        Some(own) => own.into_bytes(),
        None => rows(signed.signature, 18, 8).into_bytes(),
    });
}
/// The two numbers of a signature with DSA.
fn pair(signed: &Signed) -> Option<String> {
    let kind = { signed.algorithm }.oid()?;
    let newer = b"\x60\x86\x48\x01\x65\x03\x04\x03";
    if kind != b"\x2a\x86\x48\xce\x38\x04\x03" && !kind.starts_with(newer) {
        return None;
    }
    let (r, s) = bu_cipher::signature::ecdsa_signature(signed.signature)?;
    let mut own = String::new();
    super::keys::labeled(&mut own, "r:   ", r);
    super::keys::labeled(&mut own, "s:   ", s);
    let lines = own.lines().map(|line| format!("        {line}\n"));
    Some(lines.collect())
}
fn key(out: &mut Vec<u8>, info: &[u8]) {
    out.extend(b"        Subject Public Key Info:\n");
    out.extend(public(info, 12, 16).bytes());
}
/// The kind of a public key behind so many spaces, and its parts behind so many others.
pub fn public(info: &[u8], first: usize, others: usize) -> String {
    let kind = Der::sequence(info).and_then(|mut own| own.seq()?.oid());
    let kind = kind.map_or("NULL".into(), long);
    let mut out = format!("{:first$}Public Key Algorithm: {kind}\n", "");
    match Public::read(info) {
        Some(own) => {
            for line in own.text().lines() {
                let _ = writeln!(out, "{:others$}{line}", "");
            }
        }
        None => {
            let _ = writeln!(out, "{:others$}Unable to load Public Key", "");
        }
    }
    out
}
/// Extensions, each behind so many spaces and its value behind 4 more.
pub fn extensions(out: &mut Vec<u8>, all: &[Extension], indent: usize, unknown: u32) {
    let spaces = " ".repeat(indent);
    for own in all {
        let critical = if own.critical { "critical" } else { "" };
        out.extend(format!("{spaces}{}: {critical}\n", long(own.oid)).bytes());
        extension(out, own, indent + 4, unknown);
    }
}
/// The value of one extension.
fn extension(out: &mut Vec<u8>, own: &Extension, indent: usize, unknown: u32) {
    let spaces = " ".repeat(indent);
    let kind = dotted(own.oid);
    if kind == "1.3.6.1.5.5.7.48.1.2" {
        out.extend(format!("{spaces}{}\n", broken(own.value)).bytes());
        return;
    }
    let value = of_status(&kind, own.value, &spaces);
    let value = value.or_else(|| x509::extension(&kind, own.value));
    let Some(mut value) = value else {
        let known = x509::extension(&kind, &[]).is_some() || is_known(&kind);
        match unknown {
            EXT_ERROR => {
                let why = if known {
                    "Parse Error"
                } else {
                    "Not Supported"
                };
                out.extend(format!("{spaces}<{why}>\n").bytes());
            }
            EXT_DUMP => {
                out.extend(dump(own.value, 13, indent).bytes());
                out.push(b'\n');
            }
            EXT_PARSE => match super::asn1parse::listed(own.value, true) {
                Some(text) => {
                    out.extend(text);
                    out.push(b'\n');
                }
                None => {
                    out.extend(b"Error in encoding\n");
                    raw(out, own.value, &spaces);
                }
            },
            _ => raw(out, own.value, &spaces),
        }
        return;
    };
    let names = matches!(&kind[..], "2.5.29.17" | "2.5.29.18");
    // The mark of a certificate that is not valid yet says nothing more.
    if kind == "1.3.6.1.4.1.11129.2.4.3" {
        out.extend(format!("{spaces}\n").bytes());
        return;
    }
    if names && value.is_empty() {
        value.extend(b"<EMPTY>\n");
    }
    // Policies and limits on names end their last line themselves, and the rest does not.
    if matches!(&kind[..], "2.5.29.30" | "2.5.29.32") && value.last() == Some(&b'\n') {
        value.pop();
    }
    if !value.is_empty() {
        for (at, line) in value.split(|b| *b == b'\n').enumerate() {
            if at > 0 {
                out.push(b'\n');
            }
            if !line.is_empty() {
                out.extend(spaces.bytes());
                out.extend(line);
            }
        }
    }
    out.push(b'\n');
}
fn raw(out: &mut Vec<u8>, own: &[u8], spaces: &str) {
    let own: String = own.iter().map(|b| dotted_out(*b)).collect();
    out.extend(format!("{spaces}{own}\n").bytes());
}
/// Digits, 35 bytes of them in a line.
pub fn broken(raw: &[u8]) -> String {
    let own: Vec<_> = raw.chunks(35).map(|own| capitals(own, "")).collect();
    own.join("\\\n")
}
/// The extensions of requests for the status of certificates, and of responses to them (RFC 6960
/// section 4.4), and what to do with a certificate that is on hold.
fn of_status(kind: &str, raw: &[u8], spaces: &str) -> Option<Vec<u8>> {
    let mut own = Der(raw);
    let mut out = String::new();
    match kind.strip_prefix("1.3.6.1.5.5.7.48.1.").unwrap_or(kind) {
        "3" => {
            let mut own = own.seq()?;
            if own.peek() == Some(0xa0) {
                let own = Der(own.read(0xa0)?).read(22)?;
                let own = String::from_utf8_lossy(&bu_tls::printable(own)).into_owned();
                let _ = writeln!(out, "crlUrl: {own}");
            }
            if own.peek() == Some(0xa1) {
                let own = Der(own.read(0xa1)?).read(2)?;
                let _ = writeln!(out, "crlNum: {}", serial(own));
            }
            if own.peek() == Some(0xa2) {
                let _ = writeln!(out, "crlTime: {}", time(own.read(0xa2)?, false));
            }
        }
        "4" => {
            let mut own = own.seq()?;
            let mut all = Vec::new();
            while own.peek().is_some() {
                all.push(long(own.oid()?));
            }
            out = all.join(", ");
        }
        "6" => out = time(own.element(24)?.0, false),
        "7" => {
            let mut own = own.seq()?;
            let mut text = b"Issuer: ".to_vec();
            let look = Look::read("oneline").unwrap_or(names::USUAL);
            text.extend(look.show(own.element(48)?.0, 0));
            if own.peek().is_some() {
                let places = x509::extension("1.3.6.1.5.5.7.1.1", own.0)?;
                for line in places.split(|b| *b == b'\n') {
                    text.push(b'\n');
                    text.extend(spaces.bytes());
                    text.extend(line);
                }
            }
            return Some(text);
        }
        "2.5.29.23" => out = long(own.oid()?),
        _ => return None,
    }
    Some(out.into_bytes())
}
/// Whether the text of such an extension is known here, if only it were a good one.
fn is_known(kind: &str) -> bool {
    let last = kind
        .strip_prefix("2.5.29.")
        .and_then(|own| own.parse().ok());
    let known = [
        14, 15, 17, 18, 19, 20, 21, 24, 27, 28, 30, 31, 32, 33, 35, 36, 37, 46, 54,
    ];
    last.is_some_and(|own: u8| known.contains(&own))
        || matches!(
            kind,
            "1.3.6.1.5.5.7.1.1"
                | "1.3.6.1.5.5.7.1.11"
                | "1.3.6.1.5.5.7.1.24"
                | "1.3.6.1.4.1.11129.2.4.2"
                | "1.3.6.1.4.1.11129.2.4.3"
        )
        || kind.starts_with("2.16.840.1.113730.1.")
}
/// The extensions that -ext names.
fn named<'a>(own: &View<'a>, names: &str) -> Vec<Extension<'a>> {
    let wanted: Vec<&str> = names.split(',').map(str::trim).collect();
    let fits = |own: &&Extension| {
        let (short, long) = (x509::short(own.oid), long(own.oid));
        wanted.iter().any(|name| *name == short || *name == long)
    };
    own.extensions.iter().filter(fits).copied().collect()
}
/// These alone, or None if the certificate has none of them.
pub fn chosen(own: &View, names: &str) -> Option<Vec<u8>> {
    let own = named(own, names);
    if own.is_empty() {
        return None;
    }
    let mut out = Vec::new();
    extensions(&mut out, &own, 0, 0);
    Some(out)
}

/// The whole certificate, with the extensions that -ext names if it is there.
pub fn certificate(own: &View, parts: Parts, names: Option<&str>) -> Vec<u8> {
    let mut out = Vec::new();
    if parts.has(HEADER) {
        out.extend(b"Certificate:\n    Data:\n");
    }
    version(&mut out, own.version, parts);
    if parts.has(SERIAL) {
        out.extend(b"        Serial Number:");
        let (negative, number) = integer(own.serial);
        let value = number.iter().fold(0u128, |n, b| n << 8 | u128::from(*b));
        if number.len() <= 8 && value < 1 << 63 {
            let sign = if negative { "-" } else { "" };
            out.extend(format!(" {sign}{value} ({sign}0x{value:x})\n").bytes());
        } else {
            let sign = if negative { " (Negative)" } else { "" };
            out.extend(format!("\n            {sign}").bytes());
            out.extend(rows(&number, usize::MAX, 0).bytes());
        }
    }
    if parts.has(SIGNAME) {
        out.extend(algorithm(own.algorithm).bytes());
    }
    if parts.has(ISSUER) {
        name(&mut out, "Issuer:", own.issuer, parts);
    }
    if parts.has(VALIDITY) {
        let (start, end) = (time(own.start, false), time(own.end, false));
        out.extend(b"        Validity\n");
        out.extend(format!("            Not Before: {start}\n").bytes());
        out.extend(format!("            Not After : {end}\n").bytes());
    }
    if parts.has(SUBJECT) {
        name(&mut out, "Subject:", own.subject, parts);
    }
    if parts.has(KEY) {
        key(&mut out, own.info);
    }
    let shown = names.map_or_else(|| own.extensions.clone(), |names| named(own, names));
    if parts.has(EXTENSIONS) && !shown.is_empty() {
        out.extend(b"        X509v3 extensions:\n");
        extensions(&mut out, &shown, 12, parts.without & EXT);
    }
    if parts.has(SIGNATURE) {
        signature(&mut out, &own.signed);
    }
    out
}
fn version(out: &mut Vec<u8>, version: u8, parts: Parts) {
    if parts.has(VERSION) {
        let own = match version {
            0..3 => format!("{} (0x{version:x})", version + 1),
            _ => format!("Unknown ({version})"),
        };
        out.extend(format!("        Version: {own}\n").bytes());
    }
}
fn name(out: &mut Vec<u8>, title: &str, own: &[u8], parts: Parts) {
    out.extend(b"        ");
    out.extend(title.bytes());
    if !parts.look.is_lines() {
        out.push(b' ');
    }
    out.extend(parts.look.titled("", own, 8));
    out.push(b'\n');
}

pub fn request(own: &Request, parts: Parts) -> Vec<u8> {
    let mut out = Vec::new();
    if parts.has(HEADER) {
        out.extend(b"Certificate Request:\n    Data:\n");
    }
    version(&mut out, own.version, parts);
    if parts.has(SUBJECT) {
        name(&mut out, "Subject:", own.subject, parts);
    }
    if parts.has(KEY) {
        key(&mut out, own.info);
    }
    if parts.has(ATTRIBUTES) {
        out.extend(b"        Attributes:\n");
        if own.attributes.is_empty() {
            out.extend(b"            (none)\n");
        }
        for (oid, set) in &own.attributes {
            if x509::ASKED.contains(oid) {
                continue;
            }
            let name = long(oid);
            let mut set = Der(set);
            while let Some(tag) = set.peek() {
                out.extend(format!("            {name:<25}:").bytes());
                let Some(raw) = set.read(tag) else {
                    break;
                };
                match tag {
                    12 | 19 | 20 | 22 | 30 => {
                        let text = x509::text(tag, raw);
                        out.extend(bu_tls::printable(text.as_bytes()));
                    }
                    _ => out.extend(b"unable to print attribute"),
                }
                out.push(b'\n');
            }
        }
    }
    if parts.has(EXTENSIONS) {
        if let Some(all) = own.extensions() {
            out.extend(b"            Requested Extensions:\n");
            extensions(&mut out, &all, 16, parts.without & EXT);
        }
    }
    if parts.has(SIGNATURE) {
        signature(&mut out, &own.signed);
    }
    out
}

pub fn listing(own: &Listing, look: Look) -> Vec<u8> {
    let parts = Parts { without: 0, look };
    let mut out = b"Certificate Revocation List (CRL):\n".to_vec();
    out.extend(
        match own.version {
            0..2 => format!(
                "        Version {} (0x{:x})\n",
                own.version + 1,
                own.version
            ),
            other => format!("        Version unknown ({other})\n"),
        }
        .bytes(),
    );
    out.extend(algorithm(own.signed.algorithm).bytes());
    name(&mut out, "Issuer:", own.issuer, parts);
    let until = own.until.map_or("NONE".into(), |own| time(own, false));
    out.extend(format!("        Last Update: {}\n", time(own.from, false)).bytes());
    out.extend(format!("        Next Update: {until}\n").bytes());
    if !own.extensions.is_empty() {
        out.extend(b"        CRL extensions:\n");
        extensions(&mut out, &own.extensions, 12, 0);
    }
    out.extend(match own.entries.is_empty() {
        true => &b"No Revoked Certificates.\n"[..],
        false => b"Revoked Certificates:\n",
    });
    for (number, date, more) in &own.entries {
        out.extend(format!("    Serial Number: {}\n", serial(number)).bytes());
        out.extend(format!("        Revocation Date: {}\n", time(date, false)).bytes());
        if !more.is_empty() {
            out.extend(b"        CRL entry extensions:\n");
            extensions(&mut out, more, 12, 0);
        }
    }
    signature(&mut out, &own.signed);
    out
}
