//! The character sets of page sources: a page's own declaration, and
//! conversion from the first of several sets that fits (manconv(1)).
use bu_locale::charset::{self, Charset, Decoder, Encoder, Error};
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

/// The signs that a set writes with the byte of a backslash or a tilde, such as the yen
/// sign of Shift_JIS and the won sign of Johab. In a page the byte is what roff(7) reads.
/// Some of the national variants of ASCII have a letter in place of the tilde, which
/// roff(7) shows as it is, so that one stays. In ISO-2022-JP the signs are apart: an
/// escape sequence chooses the Roman part.
fn disguised(set: Charset) -> Vec<(char, u8)> {
    let read = |byte| match Decoder::new(set).next(&[byte]) {
        Ok((Some(c), 1)) => Some(c),
        _ => None,
    };
    if read(b'a') != Some('a') {
        return Vec::new();
    }
    let writes = |sign: char, byte| {
        let own = charset::encode(set, sign.encode_utf8(&mut [0; 4]));
        own.is_some_and(|own| own == [byte])
    };
    // Some sets, such as EUC-JP, write a sign so and do not read it.
    let signs = |byte| {
        read(byte)
            .into_iter()
            .chain(['\u{a5}', '\u{20a9}', '\u{203e}'])
    };
    let backslash = signs(b'\\').filter(|c| *c != '\\').map(|c| (c, b'\\'));
    let tilde = signs(b'~').filter(|c| *c == '\u{203e}').map(|c| (c, b'~'));
    let all = backslash.chain(tilde);
    all.filter(|&(sign, byte)| writes(sign, byte)).collect()
}

/// Decode all of `text` from the set `name`, or give the offset of what does not decode.
/// The bytes of a backslash and a tilde stay that. A mark of the order is not part of the
/// text, unless the name says the order.
fn decode(
    text: &[u8],
    (name, mut from): (&str, Charset),
    skip: bool,
) -> Result<String, (usize, bool)> {
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    if charset::has_mark(name) {
        (from, at) = from.by_mark(text).unwrap_or((from, 0));
    }
    let disguised = disguised(from);
    let mut decoder = Decoder::new(from);
    while at < text.len() {
        match decoder.next(&text[at..]) {
            Ok((c, width)) => {
                let mut signs = disguised.iter();
                let sign = signs.find(|&&(sign, byte)| c == Some(sign) && text[at] == byte);
                out.extend(sign.map(|sign| char::from(sign.1)).or(c));
                at += width;
            }
            Err(Error::Invalid(width)) if skip => at += width,
            Err(Error::Short) if skip => break,
            Err(e) => return Err((at, e == Error::Short)),
        }
    }
    if decoder.is_cut() && !skip {
        return Err((at, true));
    }
    Ok(out)
}

/// Encode `text`, or give the first character that is refused. A sign that has the byte
/// of a backslash or a tilde counts as one that the set lacks, as roff(7) would read an
/// escape there.
fn encode(text: &str, code: &str, to: Charset, missing: Missing) -> Result<Vec<u8>, char> {
    let mut out = Vec::with_capacity(text.len());
    let mut encoder = Encoder::new(to);
    // iconv(1): the names without a byte order write a mark first.
    if charset::has_mark(base(code)) {
        encoder.push('\u{feff}', &mut out);
    }
    let disguised = disguised(to);
    for c in text.chars() {
        let own = |&&(_, byte): &&(char, u8)| c == char::from(byte);
        let is_there = disguised.iter().all(|&(sign, _)| c != sign)
            && (encoder.push(c, &mut out)
                || (disguised.iter().find(own)).is_some_and(|own| encoder.push(own.0, &mut out)));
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
        match decode(text, (name, source), last && flag(to, "IGNORE")) {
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
    // A mark of the order can be there still, as in UTF-16LE.
    let start = page.len() - page.trim_start_matches('\u{feff}').len();
    let old = declaration(&page.as_bytes()[start..])
        .map(|name| name.start + start..name.end + start)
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
    let text = decode(page, (from, source), true).unwrap_or_default();
    write(text, to, target, Missing::Approximate.or_flag(to))
}

/// The set that pages in a language were written in before UTF-8, as manconv(1) in
/// Debian 13 is given it. Those in the languages that are not here had `LATIN`.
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

const LATIN: &str = "ISO-8859-1";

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
    let name = hierarchy.file_name().and_then(OsStr::to_str);
    name.and_then(by_name).unwrap_or(LATIN)
}

/// The language of a page by the path of its file, `man/LANGUAGE/manN/PAGE`, and the
/// one to divide its words in, as man(1) in Debian 13 tells the formatter.
pub fn language(file: &Path) -> Option<(String, String)> {
    let is_section = |name: &str| {
        (name.strip_prefix("man"))
            .is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit()))
    };
    let folders: Vec<_> = file.parent()?.iter().filter_map(OsStr::to_str).collect();
    let root = folders.iter().position(|&name| name == "man")?;
    let (&own, rest) = folders[root + 1..].split_first()?;
    if is_section(own) || rest.contains(&"man") || !rest.iter().any(|name| is_section(name)) {
        return None;
    }
    let language = own.split(['_', '.', '@']).next()?;
    let hyphens = match own {
        _ if language != "en" => language,
        "en_GB" => "en",
        _ => "us",
    };
    Some((language.into(), hyphens.into()))
}

/// `of_folder` for a page by the name of its file, which may be outside of any hierarchy.
/// It is then taken to be in the language of `locale`.
pub fn of_file<'a>(file: &'a Path, locale: &'a str) -> &'a str {
    let name = |folder: Option<&'a Path>| folder?.file_name()?.to_str();
    let section = file.parent();
    let is_section = name(section).is_some_and(|name| name.len() > 3 && name.starts_with("man"));
    let folder = section.filter(|_| is_section).and_then(Path::parent);
    let own = name(folder).unwrap_or_default();
    let is_language = |name: &str| {
        let language = name.split(['_', '.', '@']).next().unwrap_or_default();
        language.len() == 2 && language.bytes().all(|b| b.is_ascii_lowercase())
    };
    let is_in_hierarchy =
        own == "man" || is_language(own) || name(folder.and_then(Path::parent)) == Some("man");
    let theirs = || by_name(locale).filter(|_| !is_in_hierarchy);
    by_name(own).or_else(theirs).unwrap_or(LATIN)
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
    let own = own.map(|range| declared(&page[range]));
    let mut names = own.iter().map(String::as_str).chain([assumed, "UTF-8"]);
    let set = names.find_map(|name| Some((name, Charset::parse(name)?)));
    let text = set.map(|set| decode(page, set, true).unwrap_or_default());
    text.unwrap_or_default()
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

#[cfg(test)]
mod tests {
    use super::*;

    /// roff(7) reads a page by its backslashes, whatever the set calls their byte.
    #[test]
    fn a_backslash_stays_in_every_set() {
        let page = "a \\fBb\\fR\n";
        let into = |text: &[u8], from, to| convert(text, &[from], to, Missing::Refuse, |_| ());
        let mut count = 0;
        for name in charset::names().filter(|name| charset::Charset::parse(name).is_some()) {
            // Some of EBCDIC have none.
            let Ok(own) = into(page.as_bytes(), "UTF-8", name) else {
                assert!(
                    !charset::fits_locale(name) && !name.starts_with("ISO646"),
                    "{name}"
                );
                continue;
            };
            if name.starts_with("ISO646") || charset::fits_locale(name) {
                assert_eq!(own, page.as_bytes(), "{name}");
            }
            assert_eq!(
                into(&own, name, "UTF-8").unwrap(),
                page.as_bytes(),
                "{name}"
            );
            for &(sign, _) in &disguised(Charset::parse(name).unwrap()) {
                let text = String::from(sign);
                assert!(
                    into(text.as_bytes(), "UTF-8", name).is_err(),
                    "{name}: {sign}"
                );
                count += 1;
            }
        }
        assert!(count > 2);
    }

    #[test]
    fn a_page_is_in_the_set_of_its_folder() {
        for (file, wanted) in [
            ("/usr/share/man/de/man1/x.1", LATIN),
            ("/usr/share/man/man1/x.1", LATIN),
            ("/usr/share/man/tlh/man1/x.1", LATIN),
            ("/src/de_AT/man1/x.1", LATIN),
            ("/src/ja/man1/x.1", "EUC-JP"),
            ("/src/doc/man1/x.1", "KOI8-R"),
            ("/home/al/x.1", "KOI8-R"),
        ] {
            assert_eq!(of_file(Path::new(file), "ru_RU.UTF-8"), wanted, "{file}");
        }
    }
}
