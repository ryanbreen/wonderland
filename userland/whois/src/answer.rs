//! The answer of a server: its lines in the characters of the terminal, without
//! legal notices if asked, and the name of another server in it.
use super::servers::Refers;
use bu_locale::charset::{Charset, Decoder};
use std::io::{self, BufRead, Read, Write};

/// A line longer than this is passed on in parts.
const LINE: u64 = 1 << 20;

/// Notices that registries and registrars put last: all that follows goes.
const LAST: [&str; 12] = [
    "TERMS OF USE: You are not authorized",
    "This WHOIS information is provided for free by Nominet",
    "% Use of CIRA's WHOIS service is governed by",
    "The data contained in GoDaddy.com, LLC's WhoIs database",
    "The data in Register.com's WHOIS database",
    "The Data in the Tucows Registrar WHOIS database",
    "Access to AFILIAS WHOIS information",
    "Access to WHOIS information is provided to assist",
    "Access to Public Interest Registry WHOIS information",
    "Terms of Use: Access to WHOIS information",
    "NeuStar, Inc., the Registry Administrator for .US",
    "The data in this whois database is provided to you",
];
/// Notices of one paragraph.
const PARAGRAPHS: [&str; 2] = [
    "Access to CCTLD WHOIS information is provided",
    "The Whois and RDAP services are provided by CentralNic",
];

/// Another server that the answer names, with the port if it says one. What cannot be
/// a name of a host is none.
fn other(line: &str, refers: Refers, found: &mut Option<String>) {
    let value = |name: &str| line.strip_prefix(name).map(str::trim_ascii);
    let name = match refers {
        Refers::No => None,
        Refers::Iana | Refers::Perhaps => value("refer:"),
        Refers::Top => value("refer:").or_else(|| value("whois:")),
        // The answers of Verisign are indented.
        Refers::Registrar => {
            let own = line.trim_start_matches(' ');
            own.strip_prefix("Registrar WHOIS Server:")
                .map(str::trim_ascii)
        }
        Refers::Registry => value("ReferralServer:").and_then(|value| {
            let rest = value.strip_prefix('r').unwrap_or(value);
            rest.strip_prefix("whois://")?.split('/').next()
        }),
    };
    let fits = |b: u8| b.is_ascii_alphanumeric() || b".-:[]".contains(&b);
    // The last network is the smallest one. Of other lines the first one counts, and
    // an empty name is that of a registrar without a server.
    let counts = found.is_none() || refers == Refers::Registry;
    let empty = refers == Refers::Registrar;
    if let Some(name) = name.filter(|n| counts && n.bytes().all(fits) && (empty || !n.is_empty())) {
        *found = Some(name.into());
    }
}

/// Which characters the bytes of a server are. JPNIC and JPRS document theirs. Any
/// other line that is not UTF-8 is taken for ISO 8859-1.
fn text(line: &[u8], japanese: bool) -> Vec<u8> {
    if japanese && line.contains(&0x1b) {
        let set = Charset::parse("ISO-2022-JP");
        if let Some(text) = set.and_then(|set| decoded(line, set)) {
            return text.into_bytes();
        }
    }
    match std::str::from_utf8(line) {
        Ok(_) => line.to_vec(),
        Err(_) => line
            .iter()
            .map(|&b| char::from(b))
            .collect::<String>()
            .into_bytes(),
    }
}
/// A line for a terminal, which would do what control characters say: anybody can put
/// them in the record of a name. Except for tabs, they appear as cat -v shows them, also
/// those from 0x80 to 0x9f, as one byte or as two of UTF-8.
fn visible(line: &[u8]) -> Vec<u8> {
    let mut safe = Vec::with_capacity(line.len());
    let mut show = |c: char, bytes: &[u8]| match u8::try_from(c) {
        Ok(b) if c.is_control() && b != b'\t' => {
            safe.extend_from_slice(if b.is_ascii() { b"^" } else { b"M-^" });
            safe.push(b & 0x7f ^ 0x40);
        }
        _ => safe.extend_from_slice(bytes),
    };
    for part in line.utf8_chunks() {
        for c in part.valid().chars() {
            show(c, c.encode_utf8(&mut [0; 4]).as_bytes());
        }
        for &b in part.invalid() {
            show(b.into(), &[b]);
        }
    }
    safe
}
fn decoded(mut line: &[u8], set: Charset) -> Option<String> {
    let mut decoder = Decoder::new(set);
    let mut text = String::new();
    while !line.is_empty() {
        let (char, size) = decoder.next(line).ok()?;
        text.extend(char);
        line = &line[size..];
    }
    Some(text)
}

pub struct Shown {
    /// Leave out legal notices.
    pub hide: bool,
    /// Write UTF-8 rather than the bytes of the server.
    pub utf8: bool,
    /// The server writes Japanese in ISO-2022-JP.
    pub japanese: bool,
    /// The answer goes to a terminal.
    pub terminal: bool,
}
/// Copy the answer to `out`, and return the other server that it names.
/// An error of `input` is the outer one.
pub fn copy(
    mut input: impl BufRead,
    shown: &Shown,
    refers: Refers,
    out: &mut dyn Write,
) -> io::Result<io::Result<Option<String>>> {
    let mut found = None;
    // Whether a notice is hidden, and whether to the end.
    let mut hidden = None;
    let mut line = Vec::new();
    loop {
        line.clear();
        match input.by_ref().take(LINE).read_until(b'\n', &mut line) {
            Ok(0) => return Ok(Ok(found)),
            Ok(_) => {}
            Err(error) => return Ok(Err(error)),
        }
        let whole = line.len() < LINE as usize || line.ends_with(b"\n");
        let end = line.iter().position(|b| matches!(b, b'\r' | b'\n' | 0));
        line.truncate(end.unwrap_or(line.len()));
        let plain = String::from_utf8_lossy(&line);
        other(&plain, refers, &mut found);
        if shown.hide {
            let starts = |notices: &[&str]| notices.iter().any(|notice| plain.starts_with(notice));
            if starts(&LAST) {
                hidden = Some(true);
            } else if hidden.is_none() && starts(&PARAGRAPHS) {
                hidden = Some(false);
            } else if hidden == Some(false) && line.is_empty() {
                hidden = None;
            }
            if hidden.is_some() {
                continue;
            }
        }
        if shown.utf8 {
            line = text(&line, shown.japanese);
        }
        if shown.terminal {
            line = visible(&line);
        }
        out.write_all(&line)?;
        if whole {
            out.write_all(b"\n")?;
        }
    }
}
