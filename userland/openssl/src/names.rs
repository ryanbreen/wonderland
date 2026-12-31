//! Names of people, companies, and hosts in certificates: writing them down (`-subj` and the
//! settings of req), and showing them (openssl-namedisplay-options(1ssl)).
use super::{fail, Result};
use bu_cipher::der::{sequence, value, Der};
use bu_tls::x509::{self, dotted, long, named, short};

// How a name is shown. Each bit is one word of the manual page.
const ESC_2253: u32 = 1;
const ESC_CTRL: u32 = 1 << 1;
const ESC_MSB: u32 = 1 << 2;
const QUOTE: u32 = 1 << 3;
const UTF8: u32 = 1 << 4;
const BYTES: u32 = 1 << 5;
const SHOW_TYPE: u32 = 1 << 6;
const DUMP_ALL: u32 = 1 << 7;
const DUMP_UNKNOWN: u32 = 1 << 8;
const DUMP_DER: u32 = 1 << 9;
const ESC_2254: u32 = 1 << 10;
const DUMP_NOT_TEXT: u32 = 1 << 11;
const COMMA: u32 = 1 << 12;
const COMMA_SPACE: u32 = 2 << 12;
const SEMICOLON: u32 = 3 << 12;
const LINES: u32 = 4 << 12;
const BETWEEN: u32 = 7 << 12;
const BACKWARDS: u32 = 1 << 15;
const LONG: u32 = 1 << 16;
const NUMBER: u32 = 2 << 16;
const NO_NAME: u32 = 3 << 16;
const FIELD: u32 = 3 << 16;
const SPACES: u32 = 1 << 18;
const ALIGN: u32 = 1 << 19;

const RFC2253: u32 = ESC_2253
    | ESC_CTRL
    | ESC_MSB
    | UTF8
    | DUMP_NOT_TEXT
    | DUMP_UNKNOWN
    | DUMP_DER
    | COMMA
    | BACKWARDS;
const ONELINE: u32 =
    ESC_2253 | ESC_CTRL | ESC_MSB | UTF8 | DUMP_NOT_TEXT | DUMP_DER | QUOTE | COMMA_SPACE | SPACES;
const MULTILINE: u32 = ESC_CTRL | ESC_MSB | LINES | SPACES | LONG | ALIGN;
/// Each word, its bits, and the bits that it clears first.
const WORDS: [(&str, u32, u32); 29] = [
    ("compat", 0, !0),
    ("RFC2253", RFC2253, !0),
    ("oneline", ONELINE, !0),
    ("multiline", MULTILINE, !0),
    ("ca_default", MULTILINE, !0),
    ("esc_2253", ESC_2253, 0),
    ("esc_2254", ESC_2254, 0),
    ("esc_ctrl", ESC_CTRL, 0),
    ("esc_msb", ESC_MSB, 0),
    ("use_quote", QUOTE, 0),
    ("utf8", UTF8, 0),
    ("ignore_type", BYTES, 0),
    ("show_type", SHOW_TYPE, 0),
    ("dump_all", DUMP_ALL, 0),
    ("dump_nostr", DUMP_NOT_TEXT, 0),
    ("dump_unknown", DUMP_UNKNOWN, 0),
    ("dump_der", DUMP_DER, 0),
    ("sep_comma_plus", COMMA, BETWEEN),
    ("sep_comma_plus_space", COMMA_SPACE, BETWEEN),
    ("sep_semi_plus_space", SEMICOLON, BETWEEN),
    ("sep_multiline", LINES, BETWEEN),
    ("dn_rev", BACKWARDS, 0),
    ("nofname", NO_NAME, FIELD),
    ("sname", 0, FIELD),
    ("lname", LONG, FIELD),
    ("oid", NUMBER, FIELD),
    ("space_eq", SPACES, 0),
    ("align", ALIGN, 0),
    ("sep_comma", COMMA, BETWEEN),
];

/// How to show names.
#[derive(Clone, Copy)]
pub struct Look(u32);
/// What there is without -nameopt.
pub const USUAL: Look = Look(ESC_CTRL | UTF8 | COMMA_SPACE);
/// /C=US/CN=name, the oldest form.
pub const SLASHES: Look = Look(0);
/// The same with commas ahead of the names that have one or two capitals.
pub const CAPITALS: Look = Look(1 << 20);

/// Words with commas between them, each of which sets some bits, or clears them after a hyphen.
/// None for an unknown one.
pub fn words(text: &str, start: u32, known: &[(&str, u32, u32)]) -> Option<u32> {
    let mut bits = start;
    for word in text.split(',').map(str::trim).filter(|own| !own.is_empty()) {
        let (clear, word) = match word.strip_prefix('-') {
            Some(word) => (true, word),
            None => (false, word.strip_prefix('+').unwrap_or(word)),
        };
        let own = known.iter().find(|own| own.0.eq_ignore_ascii_case(word))?;
        bits &= !own.2;
        match clear {
            true => bits &= !own.1,
            false => bits |= own.1,
        }
    }
    Some(bits)
}
impl Look {
    pub fn read(text: &str) -> Option<Self> {
        let own = words(text, 0, &WORDS)?;
        Some(Self(match own {
            0 => 0,
            own if own & BETWEEN == 0 => own | COMMA_SPACE,
            own => own,
        }))
    }
    fn has(self, bit: u32) -> bool {
        self.0 & bit != 0
    }
    /// Whether each field has a line of its own.
    pub fn is_lines(self) -> bool {
        self.0 & BETWEEN == LINES
    }
    /// A name with its title before it. `name` is a Name with its tag and length.
    pub fn titled(self, title: &str, name: &[u8], indent: usize) -> Vec<u8> {
        let mut out = title.as_bytes().to_vec();
        if self.is_lines() {
            out.push(b'\n');
            out.extend(self.show(name, indent + 4));
        } else {
            out.extend(self.show(name, 0));
        }
        out
    }
    pub fn show(self, name: &[u8], indent: usize) -> Vec<u8> {
        let mut out = Vec::new();
        let mut sets = Vec::new();
        let mut own = Der::sequence(name).unwrap_or(Der(&[]));
        while let Some(raw) = own.read(49) {
            let (mut set, mut pairs) = (Der(raw), Vec::new());
            while let Some(mut pair) = set.seq() {
                let Some(oid) = pair.oid() else {
                    break;
                };
                let Some(tag) = pair.peek() else {
                    break;
                };
                let Some((whole, raw)) = pair.element(tag) else {
                    break;
                };
                pairs.push((oid, tag, whole, raw));
            }
            sets.push(pairs);
        }
        if self.0 == CAPITALS.0 {
            let own = SLASHES.show(name, 0);
            let own = own.strip_prefix(b"/").unwrap_or(&own);
            for (at, &byte) in own.iter().enumerate() {
                let is_name = |size: usize| {
                    let next = own.get(at + 1..at + 2 + size).unwrap_or(b"-");
                    next[..next.len() - 1].iter().all(u8::is_ascii_uppercase)
                        && next.ends_with(b"=")
                };
                match byte == b'/' && (is_name(1) || is_name(2)) {
                    true => out.extend(b", "),
                    false => out.push(byte),
                }
            }
            return out;
        }
        if self.0 == 0 {
            for set in &sets {
                for (at, (oid, _, _, raw)) in set.iter().enumerate() {
                    out.push(if at == 0 { b'/' } else { b'+' });
                    out.extend(short(oid).bytes());
                    out.push(b'=');
                    out.extend(old(raw));
                }
            }
            return out;
        }
        if self.has(BACKWARDS) {
            sets.reverse();
            sets.iter_mut().for_each(|set| set.reverse());
        }
        let (between, plus) = match self.0 & BETWEEN {
            COMMA => (",", "+"),
            SEMICOLON => ("; ", " + "),
            LINES => ("\n", " + "),
            _ => (", ", " + "),
        };
        let start = |out: &mut Vec<u8>| out.extend(std::iter::repeat_n(b' ', indent));
        start(&mut out);
        for (at, set) in sets.iter().enumerate() {
            if at > 0 {
                out.extend(between.bytes());
                if self.is_lines() {
                    start(&mut out);
                }
            }
            for (at, (oid, tag, whole, raw)) in set.iter().enumerate() {
                if at > 0 {
                    out.extend(plus.bytes());
                }
                self.field(&mut out, oid, *tag, whole, raw);
            }
        }
        out
    }
    fn field(self, out: &mut Vec<u8>, oid: &[u8], tag: u8, whole: &[u8], raw: &[u8]) {
        let short = short(oid);
        let is_known = !short.starts_with(|c: char| c.is_ascii_digit());
        let (name, width) = match self.0 & FIELD {
            NO_NAME => (None, 0),
            LONG => (Some(long(oid)), 25),
            NUMBER => (Some(dotted(oid)), 0),
            _ => (Some(short), 10),
        };
        if let Some(name) = name {
            out.extend(name.bytes());
            if self.has(ALIGN) && is_known {
                out.extend(std::iter::repeat_n(
                    b' ',
                    width.max(name.len()) - name.len(),
                ));
            }
            out.extend(if self.has(SPACES) { " = " } else { "=" }.bytes());
        }
        let kind = tag_name(tag);
        if self.has(SHOW_TYPE) {
            out.extend(kind.bytes());
            out.push(b':');
        }
        let is_text = matches!(tag, 12 | 18 | 19 | 20 | 22 | 23 | 24 | 26 | 27 | 28 | 30);
        if self.has(DUMP_ALL)
            || self.has(DUMP_UNKNOWN) && !is_known
            || self.has(DUMP_NOT_TEXT) && !is_text
        {
            let raw = if self.has(DUMP_DER) { whole } else { raw };
            out.push(b'#');
            out.extend(raw.iter().flat_map(|b| format!("{b:02X}").into_bytes()));
            return;
        }
        let text = match self.has(BYTES) {
            true => raw.iter().map(|b| char::from(*b)).collect(),
            false => x509::text(tag, raw),
        };
        self.value(out, &text);
    }
    fn value(self, out: &mut Vec<u8>, text: &str) {
        let special = |c: char| matches!(c, ',' | '+' | '<' | '>' | ';');
        let ends = text.starts_with([' ', '#']) || text.ends_with(' ');
        let quoted = self.has(QUOTE) && self.has(ESC_2253) && (text.contains(special) || ends);
        let slashes = self.has(ESC_2253 | ESC_CTRL | ESC_MSB | QUOTE);
        let last = text.chars().count().wrapping_sub(1);
        if quoted {
            out.push(b'"');
        }
        for (at, c) in text.chars().enumerate() {
            let code = u32::from(c);
            let is_edge = at == 0 && (c == ' ' || c == '#') || at == last && c == ' ';
            if self.has(ESC_2253) && (c == '"' || !quoted && (special(c) || is_edge)) {
                out.extend([b'\\', c as u8]);
            } else if self.has(ESC_2254) && matches!(c, '*' | '(' | ')' | '\\' | '\0') {
                out.extend(format!("\\{code:02X}").bytes());
            } else if c == '\\' && slashes {
                out.extend(b"\\\\");
            } else if self.has(ESC_CTRL) && (code < 32 || code == 127) {
                out.extend(format!("\\{code:02X}").bytes());
            } else if code < 128 {
                out.push(code as u8);
            } else if self.has(UTF8) {
                for &byte in c.encode_utf8(&mut [0; 4]).as_bytes() {
                    match self.has(ESC_MSB) {
                        true => out.extend(format!("\\{byte:02X}").bytes()),
                        false => out.push(byte),
                    }
                }
            } else {
                match code {
                    0..256 if self.has(ESC_MSB) => out.extend(format!("\\{code:02X}").bytes()),
                    0..256 => out.push(code as u8),
                    256..0x1_0000 => out.extend(format!("\\U{code:04X}").bytes()),
                    _ => out.extend(format!("\\W{code:08X}").bytes()),
                }
            }
        }
        if quoted {
            out.push(b'"');
        }
    }
}
/// The bytes of a value as /CN=Name has them.
fn old(raw: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for &byte in raw {
        match byte {
            b'/' | b'+' => out.extend([b'\\', byte]),
            32..127 => out.push(byte),
            _ => out.extend(format!("\\x{byte:02X}").bytes()),
        }
    }
    out
}
/// The name of a universal tag (X.680 section 8.4).
pub fn tag_name(tag: u8) -> &'static str {
    const NAMES: [&str; 31] = [
        "EOC",
        "BOOLEAN",
        "INTEGER",
        "BIT STRING",
        "OCTET STRING",
        "NULL",
        "OBJECT",
        "OBJECT DESCRIPTOR",
        "EXTERNAL",
        "REAL",
        "ENUMERATED",
        "<ASN1 11>",
        "UTF8STRING",
        "<ASN1 13>",
        "<ASN1 14>",
        "<ASN1 15>",
        "SEQUENCE",
        "SET",
        "NUMERICSTRING",
        "PRINTABLESTRING",
        "T61STRING",
        "VIDEOTEXSTRING",
        "IA5STRING",
        "UTCTIME",
        "GENERALIZEDTIME",
        "GRAPHICSTRING",
        "VISIBLESTRING",
        "GENERALSTRING",
        "UNIVERSALSTRING",
        "<ASN1 29>",
        "BMPSTRING",
    ];
    NAMES
        .get(usize::from(tag & 31))
        .copied()
        .unwrap_or("(unknown)")
}

/// The kinds of strings that can hold what is no plain text (req's string_mask).
#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum Strings {
    #[default]
    Utf8,
    /// The shortest of these that holds the text: PrintableString, then T61String, BMPString, and
    /// UTF8String, where the two flags have the middle ones.
    Older { latin: bool, wide: bool },
}
impl Strings {
    pub fn named(text: &str) -> Option<Self> {
        Some(match text {
            "utf8only" => Self::Utf8,
            "default" => Self::Older {
                latin: true,
                wide: true,
            },
            "pkix" => Self::Older {
                latin: false,
                wide: true,
            },
            "nombstr" => Self::Older {
                latin: true,
                wide: false,
            },
            _ => return None,
        })
    }
}
pub fn is_printable(c: char) -> bool {
    c.is_ascii_alphanumeric() || " '()+,-./:=?".contains(c)
}
/// What RFC 5280 appendix A lets a value of a name have: its fewest and most characters, and the
/// type that is the only one for it.
fn bounds(oid: &[u8]) -> (usize, usize, Option<u8>) {
    match &dotted(oid)[..] {
        "2.5.4.6" | "1.3.6.1.4.1.311.60.2.1.3" => (2, 2, Some(19)),
        "2.5.4.3" | "2.5.4.10" | "2.5.4.11" => (1, 64, None),
        "2.5.4.5" => (1, 64, Some(19)),
        "2.5.4.7" | "2.5.4.8" => (1, 128, None),
        "2.5.4.46" => (1, usize::MAX, Some(19)),
        "1.2.840.113549.1.9.1" => (1, 128, Some(22)),
        "0.9.2342.19200300.100.1.25" => (1, usize::MAX, Some(22)),
        "2.5.4.4" | "2.5.4.41" | "2.5.4.42" | "2.5.4.43" => (1, 32768, None),
        _ => (1, usize::MAX, None),
    }
}
/// Text as a string of a certificate.
pub fn string(oid: &[u8], text: &str, kinds: Strings) -> Option<Vec<u8>> {
    let (fewest, most, only) = bounds(oid);
    let count = text.chars().count();
    if !(fewest..=most).contains(&count) {
        return None;
    }
    let is_plain = text.chars().all(is_printable);
    let tag = match (only, kinds) {
        (Some(19), _) if !is_plain => return None,
        (Some(22), _) if !text.is_ascii() => return None,
        (Some(tag), _) => tag,
        (None, Strings::Utf8) => 12,
        (None, _) if is_plain => 19,
        (None, Strings::Older { latin, wide }) => {
            let highest = text.chars().map(u32::from).max().unwrap_or(0);
            match highest {
                0..256 if latin => 20,
                0..0x1_0000 if wide => 30,
                _ => 12,
            }
        }
    };
    Some(match tag {
        20 => value(20, &text.chars().map(|c| c as u8).collect::<Vec<_>>()),
        30 => {
            let wide: Vec<u8> = text.encode_utf16().flat_map(u16::to_be_bytes).collect();
            value(30, &wide)
        }
        tag => value(tag, text.as_bytes()),
    })
}

/// A name that is being written. Each inner list is one set of attributes.
#[derive(Default)]
pub struct Name(Vec<Vec<Vec<u8>>>);
impl Name {
    /// Add an attribute, to the last set where `joined`. False for a value that its kind does not
    /// take.
    pub fn add(&mut self, oid: &[u8], text: &str, kinds: Strings, joined: bool) -> bool {
        let Some(own) = string(oid, text, kinds) else {
            return false;
        };
        let own = sequence(&[&value(6, oid), &own]);
        match self.0.last_mut().filter(|_| joined) {
            Some(set) => set.push(own),
            None => self.0.push(vec![own]),
        }
        true
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub fn der(mut self) -> Vec<u8> {
        let sets = self.0.iter_mut().map(|set| {
            // DER sorts what is in a set (X.690 section 11.6).
            set.sort();
            value(49, &set.concat())
        });
        let sets: Vec<Vec<u8>> = sets.collect();
        value(48, &sets.concat())
    }
}
/// Text of the command line, which is UTF-8, or one character for each byte without -utf8.
pub fn text(raw: &str, utf8: bool) -> String {
    match utf8 {
        true => raw.into(),
        false => raw.bytes().map(char::from).collect(),
    }
}
/// The name that /type0=value0/type1=value1+type2=value2 stands for. `what` in the second one is
/// what a message calls it.
pub fn subject(command: &str, raw: &str, utf8: bool, kinds: Strings) -> Result<Vec<u8>> {
    name(command, "subject name", raw, utf8, kinds)
}
pub fn name(command: &str, what: &str, raw: &str, utf8: bool, kinds: Strings) -> Result<Vec<u8>> {
    let Some(rest) = raw.strip_prefix('/') else {
        return fail(format!(
            "{command}: {what} is expected to be in the format /type0=value0/type1=value1/type2=... \
             where characters may be escaped by \\. This name is not in that format: '{raw}'"
        ));
    };
    let mut own = Name::default();
    let mut chars = rest.chars().peekable();
    let mut joined = false;
    while chars.peek().is_some() {
        let mut kind = String::new();
        loop {
            match chars.next() {
                Some('=') => break,
                Some(c) => kind.push(c),
                None => {
                    return fail(format!(
                        "{command}: Missing '=' after RDN type string '{kind}' in {what} string"
                    ))
                }
            }
        }
        let (mut value, mut more) = (String::new(), false);
        while let Some(c) = chars.next() {
            match c {
                '/' => break,
                '+' => {
                    more = true;
                    break;
                }
                '\\' => match chars.next() {
                    Some(c) => value.push(c),
                    None => {
                        return fail(format!(
                            "{command}: Escape character at end of {what} string"
                        ))
                    }
                },
                c => value.push(c),
            }
        }
        // One without a name has no place here, even if it is written in its numbers.
        match named(&kind).filter(|oid| !short(oid).starts_with(|c: char| c.is_ascii_digit())) {
            None => {
                bu_sys::eprintln!(
                    "{command} warning: Skipping unknown {what} attribute \"{kind}\""
                );
                if joined {
                    bu_sys::eprintln!(
                        "{command} hint: a '+' in a value string needs be escaped using '\\' else a \
                         new member of a multi-valued RDN is expected"
                    );
                }
            }
            Some(_) if value.is_empty() => bu_sys::eprintln!(
                "{command} warning: No value provided for {what} attribute \"{kind}\", skipped"
            ),
            Some(oid) => {
                if !own.add(&oid, &text(&value, utf8), kinds, joined) {
                    let shown = format!("/{kind}={value}");
                    return fail(format!(
                        "{command}: Error adding {what} attribute \"{shown}\""
                    ));
                }
            }
        }
        joined = more;
    }
    Ok(own.der())
}

#[test]
fn what_a_name_can_say() {
    let name = |text: &str| subject("req", text, true, Strings::Utf8).ok();
    let look = |look: &str, name: &[u8]| {
        String::from_utf8(Look::read(look).unwrap().show(name, 0)).unwrap()
    };
    let own = name("/C=US/O=a, b\\/c/OU=x+CN= \u{fc}\"\\\\").unwrap();
    // What Debian's shows for the same request.
    for (words, shown) in [
        ("RFC2253", "CN=\\ \\C3\\BC\\\"\\\\+OU=x,O=a\\, b/c,C=US"),
        (
            "oneline",
            "C = US, O = \"a, b/c\", OU = x + CN = \" \\C3\\BC\\\"\\\\\"",
        ),
        ("utf8", "C=US, O=a, b/c, OU=x + CN= \u{fc}\"\\"),
        ("compat", "/C=US/O=a, b\\/c/OU=x+CN= \\xC3\\xBC\"\\"),
        (
            "nofname,sep_semi_plus_space,utf8",
            "US; a, b/c; x +  \u{fc}\"\\",
        ),
    ] {
        assert_eq!(look(words, &own), shown, "{words}");
    }
    // A name can hold what a terminal would take for a command.
    let own = subject("req", "/CN=a\u{1b}[1m\n", true, Strings::Utf8)
        .ok()
        .unwrap();
    assert_eq!(USUAL.show(&own, 0), b"CN=a\\1B[1m\\0A");
    let long = format!("/CN={}", "a".repeat(65));
    for wrong in [
        "",
        "CN=a",
        "/C=USA",
        "/C=U",
        "/CN",
        "/CN=a\\",
        "/emailAddress=\u{fc}",
        &long,
    ] {
        assert!(name(wrong).is_none(), "{wrong}");
    }
    assert!(Look::read("foo").is_none() && Look::read("RFC2253,-esc_msb").is_some());
    let older = Strings::named("default").unwrap();
    for (text, tag) in [
        ("a", 19),
        ("_", 20),
        ("\u{fc}", 20),
        ("\u{20ac}", 30),
        ("\u{1f600}", 12),
    ] {
        assert_eq!(string(&[85, 4, 3], text, older).unwrap()[0], tag);
    }
}

/// The type of an attribute in a section, where all up to the first period, comma, or colon only
/// makes the name another one, and whether a plus sign puts it into the set before it.
pub fn field(name: &str) -> (&str, bool) {
    let own = match name.find(['.', ',', ':']) {
        Some(at) if at + 1 < name.len() => &name[at + 1..],
        _ => name,
    };
    match own.strip_prefix('+') {
        Some(own) => (own, true),
        None => (own, false),
    }
}

/// A name for the hash by which a folder with certificates names its files: without case, without
/// spaces around it, and with one space for several, all in UTF-8, and without the tag and the
/// length of the whole.
fn canonical(name: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut own = Der::sequence(name).unwrap_or(Der(&[]));
    while let Some(set) = own.read(49) {
        let (mut set, mut pairs) = (Der(set), Vec::new());
        while let Some(mut pair) = set.seq() {
            let (Some(oid), Some(tag)) = (pair.oid(), pair.peek()) else {
                break;
            };
            let raw = pair.read(tag).unwrap_or_default();
            let plain = match tag {
                12 | 19 | 20 | 22 | 26 | 28 | 30 => {
                    let text = plain(tag, raw);
                    let words = text.split(|b| b.is_ascii_whitespace() || *b == 11);
                    let words: Vec<_> = words.filter(|own| !own.is_empty()).collect();
                    value(12, &words.join(&b' ').to_ascii_lowercase())
                }
                _ => value(tag, raw),
            };
            pairs.push(value(48, &[value(6, oid), plain].concat()));
        }
        pairs.sort();
        out.extend(value(49, &pairs.concat()));
    }
    out
}
/// The characters of a string in UTF-8.
fn plain(tag: u8, raw: &[u8]) -> Vec<u8> {
    let own = |wide: usize| {
        let own = raw.chunks_exact(wide).map(|own| {
            let code = own.iter().fold(0, |n, b| n << 8 | u32::from(*b));
            char::from_u32(code).unwrap_or(char::REPLACEMENT_CHARACTER)
        });
        own.collect::<String>().into_bytes()
    };
    match tag {
        12 => raw.to_vec(),
        28 => own(4),
        30 => own(2),
        _ => own(1),
    }
}
fn hashed(kind: super::digests::Kind, raw: &[u8]) -> String {
    let own = kind.of(&[raw]);
    let first: [u8; 4] = std::array::from_fn(|at| own[at]);
    format!("{:08x}", u32::from_le_bytes(first))
}
/// The hash of a name (openssl-x509(1ssl), -subject_hash).
pub fn hash(name: &[u8]) -> String {
    hashed(super::digests::SHA1, &canonical(name))
}
/// The one with MD5 that came before it.
pub fn older_hash(name: &[u8]) -> String {
    hashed(super::digests::MD5, name)
}
