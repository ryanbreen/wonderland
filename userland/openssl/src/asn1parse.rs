//! `openssl asn1parse`: what is in a file of ASN.1, element by element.
use super::{
    args::{Any, Args, Asked, Count, Flag, Form, Format, Number, Rest, Row},
    config::Config,
    fail, files, generate, keys,
    names::tag_name,
    text::{capitals, dump},
    Result,
};
use bu_cipher::pem;
use bu_tls::x509::{integer, long};

const ROWS: &[Row] = &[
    ("in", Any("FILE"), "read this file, and not standard input"),
    ("inform", Form, "the format of the input: PEM, DER, or B64"),
    ("out", Any("FILE"), "write the DER bytes to this file"),
    ("noout", Flag, "do not show the elements"),
    ("offset", Number, "begin at this byte"),
    ("length", Number, "take so many bytes"),
    (
        "strparse",
        Count,
        "go into the string at this byte, once more for each time",
    ),
    ("i", Flag, "indent the names by their depth"),
    ("dump", Flag, "show bytes that are no text"),
    ("dlimit", Count, "show so many of them for each element"),
    ("genstr", Any("TEXT"), "make the data from type:value"),
    (
        "genconf",
        Any("FILE"),
        "make it from the setting asn1 of a file",
    ),
    ("strictpem", Flag, "take nothing but a block of PEM"),
];
/// The most elements inside of each other.
const DEEPEST: usize = 128;

struct Show {
    indent: bool,
    /// How many bytes to dump, if any.
    limit: Option<usize>,
}
/// The first bytes of an element: the tag, its number, and the length, if it has one.
struct Head {
    first: u8,
    number: u64,
    head: usize,
    length: Option<usize>,
}
fn head(raw: &[u8]) -> Option<Head> {
    let first = *raw.first()?;
    let (mut number, mut at) = (u64::from(first & 31), 1);
    if number == 31 {
        number = 0;
        loop {
            let byte = *raw.get(at)?;
            at += 1;
            number = number << 7 | u64::from(byte & 127);
            // What does not fit in 31 bits is no tag that anything has.
            if number > i32::MAX as u64 {
                return None;
            }
            if byte < 128 {
                break;
            }
        }
    }
    let size = *raw.get(at)?;
    at += 1;
    let length = match size {
        0..128 => Some(usize::from(size)),
        128 if first & 32 != 0 => None,
        _ => {
            let count = usize::from(size & 127);
            let bytes = raw.get(at..at + count)?;
            at += count;
            let zeros = bytes.iter().take_while(|b| **b == 0).count();
            let bytes = &bytes[zeros..];
            if bytes.len() > 4 || size == 128 {
                return None;
            }
            Some(bytes.iter().fold(0, |n, b| n << 8 | usize::from(*b)))
        }
    };
    if length.is_some_and(|own| own > raw.len() - at) {
        return None;
    }
    Some(Head {
        first,
        number,
        head: at,
        length,
    })
}
/// One element behind its head, as a row says it.
fn content(out: &mut Vec<u8>, own: &Head, raw: &[u8], show: &Show) {
    let mut bad = |name: &str| {
        out.extend(format!(":BAD {name}:[{}]", capitals(raw, "")).bytes());
    };
    let is_text = |b: &u8| matches!(b, 32..127 | b'\n' | b'\r' | b'\t');
    let mut hidden = false;
    match own.first & 0xdf {
        1 => match raw {
            [value] => out.extend(format!(":{value}").bytes()),
            _ => bad(&format!("BOOLEAN:{}", raw.len().saturating_sub(1))),
        },
        2 | 10 if raw.is_empty() => {
            bad(if own.first == 2 {
                "INTEGER"
            } else {
                "ENUMERATED"
            });
        }
        2 | 10 => {
            let (negative, own) = integer(raw);
            let sign = if negative { "-" } else { "" };
            out.extend(format!(":{sign}{}", capitals(&own, "")).bytes());
        }
        6 if raw.last().is_none_or(|b| *b > 127) => bad("OBJECT"),
        6 => out.extend(format!(":{}", long(raw)).bytes()),
        4 if raw.is_empty() => {}
        4 if raw.iter().all(is_text) => {
            out.push(b':');
            out.extend(raw);
        }
        4 if show.limit.is_none() => {
            out.extend(format!("[HEX DUMP]:{}", capitals(raw, "")).bytes());
        }
        12 | 18 | 19 | 20 | 22 | 23 | 24 | 26 => {
            out.push(b':');
            out.extend(files::visible(raw));
        }
        0 | 5 | 30 => {}
        class if class & 0xc0 != 0 => {}
        _ => hidden = true,
    }
    if let Some(limit) = show.limit.filter(|_| hidden && !raw.is_empty()) {
        out.push(b'\n');
        let text = dump(&raw[..limit.min(raw.len())], 16, 6);
        out.extend(text.trim_end_matches('\n').bytes());
    }
}
/// Show the elements up to the end, or to the end mark of one without a length. Gives how many
/// bytes they had, and None for what is no ASN.1.
fn elements(
    out: &mut Vec<u8>,
    raw: &[u8],
    start: usize,
    depth: usize,
    open: bool,
    show: &Show,
) -> Option<usize> {
    if depth > DEEPEST {
        out.extend(b"BAD RECURSION DEPTH\n");
        return None;
    }
    let mut at = 0;
    while at < raw.len() {
        let own = head(&raw[at..])?;
        let length = match own.length {
            Some(length) => format!("l={length:4} "),
            None => "l=inf  ".into(),
        };
        let parts = own.first & 32 != 0;
        let kind = if parts { "cons" } else { "prim" };
        let indent = if show.indent { depth } else { 0 };
        let name = match own.first & 0xc0 {
            0x80 => format!("cont [ {} ]", own.number),
            0x40 => format!("appl [ {} ]", own.number),
            0xc0 => format!("priv [ {} ]", own.number),
            _ if own.number > 30 => format!("<ASN1 {}>", own.number),
            _ => tag_name(own.first & 31).into(),
        };
        let place = start + at;
        let head = own.head;
        out.extend(
            format!(
                "{place:5}:d={depth:<2} hl={head} {length}{kind}: {:indent$}{name:<18}",
                ""
            )
            .bytes(),
        );
        at += head;
        let inside = &raw[at..at + own.length.unwrap_or(raw.len() - at)];
        if parts {
            out.push(b'\n');
            let place = start + at;
            at += elements(out, inside, place, depth + 1, own.length.is_none(), show)?;
        } else {
            content(out, &own, inside, show);
            out.push(b'\n');
            at += inside.len();
            if open && own.first == 0 && inside.is_empty() {
                return Some(at);
            }
        }
    }
    Some(at)
}
/// The elements of a value, for a page about it. `dumps` is for how it shows bytes that are no
/// text: in rows of their own, or behind the name.
pub fn listed(raw: &[u8], dumps: bool) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let show = Show {
        indent: true,
        limit: dumps.then_some(usize::MAX),
    };
    elements(&mut out, raw, 0, 0, false, &show)?;
    Some(out)
}

pub fn main(args: &[std::ffi::OsString]) -> Result<()> {
    let own = match Args::read("asn1parse", &[ROWS], Rest::None, 0, args)? {
        Asked::Run(own) => own,
        Asked::Help => {
            return super::help("asn1parse [OPTION]...", "Show what is in ASN.1.", &[ROWS])
        }
    };
    let path = own.value("in");
    let raw = if own.has("genstr") || own.has("genconf") {
        let config = match own.value("genconf") {
            Some(path) => Config::read(path.as_ref())?,
            None => Config::parse("")?,
        };
        let text = own.text("genstr").map(|own| own.into_owned());
        let Some(text) = text.or_else(|| config.get("default", "asn1")) else {
            return fail("Can't find 'asn1' in the configuration file");
        };
        match generate::value_of(&text, &config) {
            Some(own) => own,
            None => return fail(format!("There is no ASN.1 for: {text}")),
        }
    } else {
        let is_pem = own.has("strictpem") || own.form("inform") == Format::Pem;
        let is_block = |raw: &[u8]| pem::blocks(raw).iter().any(|own| own.1.is_some());
        let raw = match is_pem {
            true => files::first(path, false, is_block),
            false => files::read(path),
        };
        let raw = raw.or_else(|e| {
            let (name, why) = (keys::shown(path), bu_diag::file_error(&e));
            fail(format!("Can't open \"{name}\" for reading, {why}"))
        })?;
        let is_base64 = own
            .text("inform")
            .is_some_and(|own| own.eq_ignore_ascii_case("b64"));
        if is_pem {
            let first = pem::blocks(&raw).into_iter().find_map(|(_, own)| own);
            match first {
                Some(own) => own,
                None => return fail("Error reading PEM file"),
            }
        } else if is_base64 {
            pem::decode(&raw).unwrap_or_default()
        } else {
            raw
        }
    };
    // Each string is inside of the one before it.
    let mut part = &raw[..];
    for at in own.all("strparse") {
        let place: usize = at.parse().unwrap_or(usize::MAX);
        let Some(rest) = part.get(place..).filter(|own| !own.is_empty()) else {
            return fail(format!("'{at}' is out of range"));
        };
        let Some(own) = head(rest) else {
            return fail("Error parsing structure");
        };
        let is_plain = matches!(own.first, 1 | 5 | 6);
        if is_plain {
            return fail(format!("Can't parse {} type", tag_name(own.first)));
        }
        let length = own.length.unwrap_or(rest.len() - own.head);
        // What holds others, and what only its place gives a type, is read as it stands.
        if own.first >= 0x20 {
            part = &rest[..own.head + length];
            continue;
        }
        part = &rest[own.head..own.head + length];
        // A string of bits tells first how many of them do not count.
        if own.first == 3 {
            part = part.get(1..).unwrap_or_default();
        }
    }
    let offset = own.number("offset").unwrap_or(0).max(0) as usize;
    if offset >= part.len() {
        return fail("Error: offset out of range");
    }
    part = &part[offset..];
    if let Some(length) = own.number("length").filter(|own| *own > 0) {
        part = &part[..part.len().min(length as usize)];
    }
    let mut file = None;
    if let Some(path) = own.value("out") {
        let mut own = files::Out::open("", Some(path))?;
        own.add(part);
        own.finished()?;
        file = Some(own);
    }
    if own.has("noout") {
        return file.map_or(Ok(()), files::Out::close);
    }
    let limit = own.number("dlimit").map(|own| own as usize);
    let show = Show {
        indent: own.has("i"),
        limit: limit.or(own.has("dump").then_some(usize::MAX)),
    };
    let mut text = Vec::new();
    let found = elements(&mut text, part, 0, 0, false, &show);
    let mut out = files::Out::standard();
    out.add(text);
    if found.is_none() {
        out.line("Error in encoding");
    }
    out.close()?;
    match found {
        Some(_) => file.map_or(Ok(()), files::Out::close),
        None => fail(""),
    }
}
