//! The character sets of page sources: a page's own declaration, and
//! conversion from the first of several sets that fits (manconv(1)).
use bu_locale::charset::{Charset, Decoder, Encoder, Error};
use std::{ffi::OsStr, fmt, ops::Range, path::Path};

/// What to do with a character the output set lacks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Missing {
    Approximate,
    Drop,
    Refuse,
}

#[derive(Debug, PartialEq, Eq)]
pub enum Failure {
    /// No conversion between these sets, as iconv_open(3) names them.
    Unsupported { to: String, from: String },
    /// No listed set decodes the text. The offset is of the last one tried.
    Invalid { offset: usize, truncated: bool },
    /// The output set lacks a character, which `Missing::Refuse` reports.
    Lacking { character: char, to: String },
}

impl fmt::Display for Failure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unsupported { to, from } => {
                write!(f, "iconv_open (\"{to}\", \"{from}\"): Invalid argument")
            }
            Self::Invalid { offset, truncated } => write!(
                f,
                "byte {offset}: iconv: {}",
                if *truncated {
                    "incomplete character at end of buffer"
                } else {
                    "Invalid or incomplete multibyte or wide character"
                }
            ),
            Self::Lacking { character, to } => {
                write!(
                    f,
                    "character U+{:04X} is not in {to}",
                    u32::from(*character)
                )
            }
        }
    }
}

fn is_comment(line: &[u8]) -> bool {
    line.starts_with(b"'\\\"") || line.starts_with(b".\\\"")
}

/// Where a page's first line names its character set, in the form
/// `'\" -*- coding: UTF-8 -*-`.
pub fn declaration(text: &[u8]) -> Option<Range<usize>> {
    let line = text.split(|&b| b == b'\n').next()?;
    if !is_comment(line) {
        return None;
    }
    let find = |from: usize, word: &[u8]| {
        line[from..]
            .windows(word.len())
            .position(|w| w == word)
            .map(|i| from + i + word.len())
    };
    let mut start = find(find(3, b"-*-")?, b"coding:")?;
    start += line[start..]
        .iter()
        .take_while(|b| matches!(b, b' ' | b'\t'))
        .count();
    let length = line[start..]
        .iter()
        .take_while(|b| b.is_ascii_graphic() && **b != b';')
        .count();
    (length > 0).then_some(start..start + length)
}

/// The set a declaration names, without an editor's end-of-line suffix.
fn declared(name: &[u8]) -> String {
    let name = String::from_utf8_lossy(name);
    ["-unix", "-dos", "-mac"]
        .iter()
        .find_map(|suffix| name.strip_suffix(suffix))
        .unwrap_or(&name)
        .to_owned()
}

/// The output set's name without its `//` conversion flags.
pub fn base(code: &str) -> &str {
    code.split("//").next().unwrap_or_default()
}

impl Missing {
    /// What the output set's name asks for, else this.
    fn or_flag(self, to: &str) -> Self {
        if flag(to, "IGNORE") {
            Self::Drop
        } else if flag(to, "TRANSLIT") {
            Self::Approximate
        } else {
            self
        }
    }
}

fn flag(code: &str, name: &str) -> bool {
    code.split("//")
        .skip(1)
        .flat_map(|s| s.split(','))
        .any(|s| s.eq_ignore_ascii_case(name))
}

/// Whether the bytes of a backslash and a tilde may be another character in a set
/// that has no other place for those two. In a page they are what roff(7) reads. In
/// ISO-2022-JP they are apart: an escape sequence chooses the Roman part.
fn hides_ascii(set: Charset) -> bool {
    !matches!(set, Charset::EastAsian(set) if set.is_shifted())
}

/// Decode all of `text`, or give the offset of what does not decode. The bytes of
/// a backslash and a tilde stay that in a set where they are a yen sign and an
/// overline, such as Shift_JIS.
fn decode(text: &[u8], from: Charset, skip: bool) -> Result<String, (usize, bool)> {
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    let mut decoder = Decoder::new(from);
    while at < text.len() {
        match decoder.next(&text[at..]) {
            Ok((c, width)) => {
                let own = match (c, text[at]) {
                    (Some('\u{a5}' | '\u{203e}'), b @ (b'\\' | b'~')) if hides_ascii(from) => {
                        Some(char::from(b))
                    }
                    _ => c,
                };
                out.extend(own);
                at += width;
            }
            Err(Error::Invalid(width)) if skip => at += width,
            Err(Error::Short) if skip => break,
            Err(e) => return Err((at, e == Error::Short)),
        }
    }
    Ok(out)
}

/// Encode `text`, or give the first character that is refused. A yen sign or an
/// overline with the byte of a backslash or a tilde counts as one that the set lacks,
/// as roff(7) would read an escape there.
fn encode(text: &str, code: &str, to: Charset, missing: Missing) -> Result<Vec<u8>, char> {
    let mut out = Vec::with_capacity(text.len());
    let mut encoder = Encoder::new(to);
    // iconv(1): the names without a byte order write a mark first.
    if ["UTF-16", "UTF16", "UTF-32", "UTF32"]
        .iter()
        .any(|n| n.eq_ignore_ascii_case(base(code)))
    {
        encoder.push('\u{feff}', &mut out);
    }
    for c in text.chars() {
        let looks_ascii = matches!(c, '\u{a5}' | '\u{203e}') && hides_ascii(to);
        let before = looks_ascii.then(|| (encoder.clone(), out.len()));
        let mut is_there = encoder.push(c, &mut out);
        if let Some((old, length)) = before.filter(|_| matches!(out.last(), Some(b'\\' | b'~'))) {
            encoder = old;
            out.truncate(length);
            is_there = false;
        }
        if !is_there {
            match missing {
                Missing::Approximate => {
                    for &b in iconv::transliterate(c, false) {
                        encoder.push(char::from(b), &mut out);
                    }
                }
                Missing::Drop => (),
                Missing::Refuse => return Err(c),
            }
        }
    }
    encoder.finish(&mut out);
    Ok(out)
}

/// Convert `text` to `to` from the first of `from` that decodes all of it. A
/// declaration in the page replaces the list, and is rewritten to match.
/// Sets without a conversion are passed to `skipped` and passed over, unless
/// none remains.
pub fn convert(
    text: &[u8],
    from: &[&str],
    to: &str,
    missing: Missing,
    mut skipped: impl FnMut(&Failure),
) -> Result<Vec<u8>, Failure> {
    let own = declaration(text).map(|range| declared(&text[range]));
    let list = match &own {
        Some(name) => vec![name.as_str()],
        None => from.to_vec(),
    };
    let missing = missing.or_flag(to);
    let mut failure = None;
    for (i, name) in list.iter().enumerate() {
        let last = i + 1 == list.len();
        let source = Charset::parse(name);
        let (Some(source), Some(target)) = (source, Charset::parse(base(to))) else {
            let mode = match missing {
                _ if to.contains("//") || !last => "",
                Missing::Approximate if !base(to).eq_ignore_ascii_case("UTF-8") => "//TRANSLIT",
                _ => "//IGNORE",
            };
            let unsupported = Failure::Unsupported {
                to: format!("{to}{mode}"),
                from: (*name).to_owned(),
            };
            if last {
                return Err(unsupported);
            }
            skipped(&unsupported);
            continue;
        };
        // iconv(3): //IGNORE also passes over what does not decode.
        match decode(text, source, last && flag(to, "IGNORE")) {
            Ok(decoded) => return write(decoded, to, target, missing),
            Err((offset, truncated)) => failure = Some(Failure::Invalid { offset, truncated }),
        }
    }
    Err(failure.unwrap_or(Failure::Invalid {
        offset: 0,
        truncated: false,
    }))
}

/// A page in the set `to`, whose declaration names that one. A declaration in
/// UTF-16 shows only in the decoded text.
fn write(mut page: String, to: &str, set: Charset, missing: Missing) -> Result<Vec<u8>, Failure> {
    let old = declaration(page.as_bytes())
        .filter(|name| !declared(&page.as_bytes()[name.clone()]).eq_ignore_ascii_case(base(to)));
    if let Some(name) = old {
        page.replace_range(name, base(to));
        if !page.contains('\n') {
            page.push('\n');
        }
    }
    encode(&page, to, set, missing).map_err(|character| Failure::Lacking {
        character,
        to: base(to).to_owned(),
    })
}

/// A page in the set `to`, for a reader: from the set that it declares, else UTF-8
/// when it is valid, else `assumed`, without the bytes that do not decode.
pub fn recode(page: &[u8], assumed: &str, to: &str) -> Result<Vec<u8>, Failure> {
    let own = declaration(page).map(|name| declared(&page[name]));
    let from = match &own {
        Some(name) => name,
        None if std::str::from_utf8(page).is_ok() => "UTF-8",
        None => assumed,
    };
    let sets = (Charset::parse(from), Charset::parse(base(to)));
    let (Some(source), Some(target)) = sets else {
        return Err(Failure::Unsupported {
            to: to.to_owned(),
            from: from.to_owned(),
        });
    };
    let text = decode(page, source, true).unwrap_or_default();
    write(text, to, target, Missing::Approximate.or_flag(to))
}

/// The set that pages in a language were written in before UTF-8, as manconv(1) in
/// Debian 13 is given it. Those in the languages that are not here had ISO-8859-1.
#[rustfmt::skip]
const BY_LANGUAGE: &[(&str, &str)] = &[
    ("be", "CP1251"), ("bg", "CP1251"), ("cs", "ISO-8859-2"), ("csb", "ISO-8859-2"),
    ("el", "ISO-8859-7"), ("hr", "ISO-8859-2"), ("hu", "ISO-8859-2"), ("ja", "EUC-JP"),
    ("ko", "EUC-KR"), ("lt", "ISO-8859-13"), ("ltg", "ISO-8859-13"), ("lv", "ISO-8859-13"),
    ("mk", "ISO-8859-5"), ("pl", "ISO-8859-2"), ("ro", "ISO-8859-2"), ("ru", "KOI8-R"),
    ("sk", "ISO-8859-2"), ("sl", "ISO-8859-2"), ("sr", "ISO-8859-5"), ("tr", "ISO-8859-9"),
    ("uk", "KOI8-U"), ("vi", "TCVN5712-1"), ("zh", "GBK"), ("zh_HK", "BIG5-HKSCS"),
    ("zh_TW", "BIG5"),
];

/// The set of the pages without a declaration in a hierarchy or a locale by its
/// name, `LANGUAGE[_TERRITORY][.SET][@MODIFIER]`, if the name says one.
fn by_name(name: &str) -> Option<&str> {
    let name = name.split('@').next()?;
    let (place, set) = name.split_once('.').unwrap_or((name, ""));
    if Charset::parse(set).is_some_and(|set| !matches!(set, Charset::Utf8)) {
        return Some(set);
    }
    let language = place.split('_').next()?;
    let known = |name| BY_LANGUAGE.iter().find(|entry| entry.0 == name);
    known(place)
        .or_else(|| known(language))
        .map(|entry| entry.1)
}

/// The set assumed for the pages of a hierarchy that are not in UTF-8 and do not say
/// what they are in: that of the language that its folder is named after.
pub fn of_folder(hierarchy: &Path) -> &str {
    of_file(hierarchy, "")
}

/// `of_folder` for a page that may be outside of any hierarchy. It is then taken to
/// be in the language of `locale`.
pub fn of_file<'a>(hierarchy: &'a Path, locale: &'a str) -> &'a str {
    let name = hierarchy.file_name().and_then(OsStr::to_str);
    name.and_then(by_name)
        .or_else(|| by_name(locale))
        .unwrap_or("ISO-8859-1")
}

/// A page's characters: in the set it declares, else UTF-8 when it is valid,
/// else `fallback`. nroff(1): the declaration may be on the second line, after
/// another comment.
pub fn detect(page: &[u8], fallback: &str) -> String {
    let page = page.strip_prefix(b"\xef\xbb\xbf").unwrap_or(page);
    let second = || {
        let next = page.iter().position(|&b| b == b'\n')? + 1;
        let range = declaration(&page[next..]).filter(|_| is_comment(page))?;
        Some(range.start + next..range.end + next)
    };
    let own = declaration(page).or_else(second);
    if own.is_none() {
        if let Ok(text) = std::str::from_utf8(page) {
            return text.to_owned();
        }
    }
    read(page, own, fallback)
}

/// A page in the set named at `own`, else `assumed`, without the bytes that
/// do not decode.
fn read(page: &[u8], own: Option<Range<usize>>, assumed: &str) -> String {
    let set = own
        .and_then(|range| Charset::parse(&declared(&page[range])))
        .or_else(|| Charset::parse(assumed))
        .unwrap_or(Charset::Utf8);
    decode(page, set, true).unwrap_or_default()
}

/// The text of a page for reading its NAME section: its declared set, else
/// `assumed`, else UTF-8 or `fallback`, without the bytes that do not decode.
pub fn text(page: &[u8], assumed: Option<&str>, fallback: &str) -> String {
    let guess = match std::str::from_utf8(page) {
        Ok(_) => "UTF-8",
        Err(_) => fallback,
    };
    read(page, declaration(page), assumed.unwrap_or(guess))
}
