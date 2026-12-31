//! preconv(1): write every character outside of ASCII as the escape sequence that the
//! formatter reads, whatever character set a document is in.
use crate::{
    filters::{Context, Document},
    output, source,
};
use bu_diag::{Diagnostics, FAILURE};
use bu_locale::charset::{self, Charset, Decoder, Error};
use bu_opt::{Arg::*, Spec};
use std::{
    ffi::{OsStr, OsString},
    io::{self, Write},
    process::ExitCode,
};

const NAME: &str = "preconv";
const SYNOPSIS: &str = "\
usage: preconv [-dr] [-D ENCODING] [-e ENCODING] [FILE...]
usage: preconv {-v | --version}
usage: preconv {-h | --help}
";
const HELP: &str = "
Write each FILE, or standard input, with the characters outside of ASCII as the escape
sequences that troff reads.

  -d              say on standard error how the encoding of each file is found
  -D ENCODING     read a file that does not say what it is in this encoding
  -e ENCODING     read every file in this encoding
  -r              do not name each file in a request for messages
  -v, --version   show the version and exit
  -h, --help      show this help and exit

Without -e, the encoding is that of a mark of the byte order, or that which a comment on
the first or second line names, as in '.\\\" -*- coding: latin-1 -*-'. A file with neither
is read as UTF-8 if it is valid.
";
const OPTIONS: &[Spec] = &[
    Spec::short_only("d", 'd'),
    Spec::short_only("r", 'r'),
    Spec::short_value("D", 'D'),
    Spec::short_value("e", 'e'),
    Spec::new("version", Some('v'), Flag),
    Spec::new("help", Some('h'), Flag),
];

/// The names that editors have for a set, beside those that are known everywhere.
const TAGS: &[(&str, &[&str])] = &[
    ("BIG5", &["chinese-big5", "cn-big5"]),
    (
        "EUC-JP",
        &[
            "euc-japan",
            "euc-japan-1990",
            "japanese-euc",
            "japanese-iso-8bit",
            "jis8",
        ],
    ),
    ("EUC-KR", &["euc-korea", "korean-euc", "korean-iso-8bit"]),
    (
        "GB2312",
        &[
            "chinese-euc",
            "chinese-iso-8bit",
            "cn-gb",
            "cn-gb-2312",
            "euc-china",
            "euc-cn",
        ],
    ),
    ("ISO-8859-1", &["iso-latin-1", "latin-1", "csisolatin1"]),
    ("ISO-8859-2", &["iso-latin-2", "latin-2"]),
    ("ISO-8859-5", &["cyrillic-iso-8bit"]),
    ("ISO-8859-7", &["greek-iso-8bit"]),
    ("ISO-8859-9", &["iso-latin-5", "latin-5"]),
    ("ISO-8859-13", &["iso-latin-7", "latin-7"]),
    ("ISO-8859-15", &["iso-latin-9", "latin-0", "latin-9"]),
    ("KOI8-R", &["cp878", "cyrillic-koi8", "koi8"]),
    ("US-ASCII", &["csascii"]),
    (
        "UTF-8",
        &["mule-utf-8", "iso-10646/utf8", "iso-10646/utf-8"],
    ),
    (
        "UTF-16",
        &[
            "mule-utf-16",
            "mule-utf-16be-with-signature",
            "mule-utf-16le-with-signature",
            "utf-16-be-with-signature",
            "utf-16-le-with-signature",
            "utf-16be-with-signature",
            "utf-16le-with-signature",
        ],
    ),
    (
        "UTF-16BE",
        &["mule-utf-16be", "mule-utf-16-be", "utf-16-be"],
    ),
    (
        "UTF-16LE",
        &["mule-utf-16le", "mule-utf-16-le", "utf-16-le"],
    ),
];

/// The set that a tag names, and its usual name.
fn named(tag: &str) -> (String, Option<Charset>) {
    let lower = tag.to_ascii_lowercase();
    let plain = ["-unix", "-dos", "-mac"]
        .iter()
        .find_map(|end| lower.strip_suffix(end));
    let plain = plain.unwrap_or(&lower);
    let known = TAGS.iter().find(|(_, tags)| tags.contains(&plain));
    let name = known.map_or_else(
        || tag[..plain.len()].to_owned(),
        |(name, _)| (*name).to_owned(),
    );
    let set = Charset::parse(&name);
    (name, set)
}

/// What the comments on the first two lines say after `coding:`.
fn tag(text: &[u8]) -> Option<String> {
    for line in text.split(|&b| b == b'\n').take(2) {
        let comment = [&b".\\\""[..], b"'\\\"", b".\\#", b"'\\#"]
            .iter()
            .find_map(|start| line.strip_prefix(*start));
        let Some(comment) = comment else { continue };
        let comment = String::from_utf8_lossy(comment);
        let mut parts = comment.split("-*-").skip(1);
        let (Some(variables), Some(_)) = (parts.next(), parts.next()) else {
            continue;
        };
        for variable in variables.split(';') {
            if let Some((name, value)) = variable.split_once(':') {
                if name.trim().eq_ignore_ascii_case("coding") && !value.trim().is_empty() {
                    return Some(value.trim().to_owned());
                }
            }
        }
    }
    None
}

const MARKS: [(&[u8], &str); 5] = [
    (b"\xef\xbb\xbf", "UTF-8"),
    (b"\0\0\xfe\xff", "UTF-32"),
    (b"\xff\xfe\0\0", "UTF-32"),
    (b"\xfe\xff", "UTF-16"),
    (b"\xff\xfe", "UTF-16"),
];

/// The set of a document and how it was found.
fn detect(text: &[u8], fallback: Option<&str>) -> (String, &'static str) {
    if let Some((_, name)) = MARKS.iter().find(|(mark, _)| text.starts_with(mark)) {
        return ((*name).into(), "the mark of its byte order");
    }
    if let Some(tag) = tag(text) {
        return (tag, "a comment at its start");
    }
    if std::str::from_utf8(text).is_ok() {
        return ("UTF-8".into(), "its bytes, which are valid UTF-8");
    }
    if let Some(name) = fallback {
        return (name.into(), "-D");
    }
    // Between the two halves of Latin-1, Windows has letters and quotes.
    let windows = text.iter().any(|b| matches!(b, 0x80..=0x9f));
    let name = if windows {
        "windows-1252"
    } else {
        "ISO-8859-1"
    };
    (name.into(), "its bytes, which are not valid UTF-8")
}

/// A document in ASCII, or the name of a set that is not known.
fn convert(text: &[u8], encoding: &str) -> Result<Vec<u8>, String> {
    let (name, set) = named(encoding);
    let mut set = set.ok_or_else(|| name.clone())?;
    let mut at = 0;
    if charset::has_mark(&name) {
        (set, at) = set.by_mark(text).unwrap_or((set, 0));
    }
    if set.name() == "UTF-8" && text.starts_with(MARKS[0].0) {
        at = MARKS[0].0.len();
    }
    // A set of the kind that has a byte for each character of ASCII, and only that.
    let same = (0..128).all(|byte| {
        let mut decoder = Decoder::new(set);
        decoder.next(&[byte]) == Ok((Some(char::from(byte)), 1))
    });
    let mut out = Vec::with_capacity(text.len() + text.len() / 8);
    let mut decoder = Decoder::new(set);
    while at < text.len() {
        if same && decoder.is_plain() {
            let plain = text[at..].iter().take_while(|b| b.is_ascii()).count();
            out.extend_from_slice(&text[at..at + plain]);
            at += plain;
            if at == text.len() {
                break;
            }
        }
        let (c, width) = match decoder.next(&text[at..]) {
            Ok(found) => found,
            Err(Error::Invalid(width)) => {
                // One sign stands for a whole sequence of UTF-8 that is not valid.
                let rest = text.get(at + 1..).unwrap_or_default().iter();
                let more = rest
                    .take(3)
                    .take_while(|b| matches!(b, 0x80..=0xbf))
                    .count();
                if set.name() == "UTF-8" {
                    (Some(char::REPLACEMENT_CHARACTER), 1 + more)
                } else {
                    (None, width.max(1))
                }
            }
            Err(Error::Short) => {
                if set.name() == "UTF-8" {
                    out.extend_from_slice(b"\\[uFFFD]");
                }
                break;
            }
        };
        match c {
            Some(c) if c.is_ascii() => out.push(c as u8),
            Some(c) => {
                let _ = write!(out, "\\[u{:04X}]", u32::from(c));
            }
            None => (),
        }
        at += width;
    }
    Ok(out)
}

fn unknown(name: &str, err: &mut dyn Write) {
    let _ = writeln!(err, "{NAME}: error: encoding '{name}' is not supported");
}

pub fn filter(context: &Context, documents: &mut Vec<Document>, err: &mut dyn Write) -> bool {
    for document in documents {
        let own = context.encoding.clone();
        let encoding = own.unwrap_or_else(|| detect(&document.text, context.fallback.as_deref()).0);
        document.text = convert(&document.text, &encoding).unwrap_or_else(|name| {
            unknown(&name, err);
            Vec::new()
        });
    }
    true
}

pub fn main(argv: impl Iterator<Item = OsString>, version: &str) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let diag = Diagnostics(NAME);
    let args: Vec<_> = argv.skip(1).collect();
    let (parsed, result) = bu_opt::getopt_partial(OPTIONS, &args);
    let (mut debug, mut raw, mut encoding, mut fallback) = (false, false, None, None);
    for option in &parsed.options {
        let value = || option.value.map(|v| v.to_string_lossy().into_owned());
        match option.name {
            "help" => return diag.help(&format!("{SYNOPSIS}{HELP}"), 0),
            "version" => return diag.version(version, 0),
            "d" => debug = true,
            "r" => raw = true,
            "D" => fallback = value(),
            _ => encoding = value(),
        }
    }
    if let Err(error) = result {
        source::option_error(NAME, SYNOPSIS, &error);
        return FAILURE.into();
    }
    let input = [OsStr::new("-")];
    let files = match &parsed.operands[..] {
        [] => &input,
        files => files,
    };
    let mut status = 0;
    let mut err = io::stderr();
    for file in files {
        let name = file.to_string_lossy();
        let text = match source::read(file, &[]) {
            Ok(text) => text,
            Err(e) => {
                let reason = bu_diag::file_error(&e);
                let _ = writeln!(err, "{NAME}: error: can't open '{name}': {reason}");
                status = FAILURE;
                continue;
            }
        };
        let (set, how) = match &encoding {
            Some(name) => (name.clone(), "-e"),
            None => detect(&text, fallback.as_deref()),
        };
        if debug {
            let _ = writeln!(err, "{NAME}: {name}: {} by {how}", named(&set).0);
        }
        let mut out = Vec::new();
        if !raw {
            out.extend_from_slice(format!(".lf 1 {name}\n").as_bytes());
        }
        match convert(&text, &set) {
            Ok(text) => out.extend(text),
            Err(name) => unknown(&name, &mut err),
        }
        if let Err(error) = output::send(&out) {
            return diag.finish(Err(error), 0);
        }
    }
    ExitCode::from(status)
}
