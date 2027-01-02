//! The languages to ask for, from "Locale Environment Variables", "The LANGUAGE variable", and
//! "Locating Message Catalog Files" in the GNU gettext manual.
use std::{
    collections::HashSet,
    ffi::OsString,
    os::unix::ffi::{OsStrExt, OsStringExt},
};

/// The languages to try for a category, such as LC_MESSAGES. LANGUAGE is a list, and counts only if the
/// locale is not C. `set` has the variables that are not empty.
pub fn languages(category: &str, set: impl Fn(&str) -> Option<OsString>) -> Vec<Vec<u8>> {
    let locale = ["LC_ALL", category, "LANG"].into_iter().find_map(&set);
    let locale = locale.map(OsString::into_vec).unwrap_or_default();
    let language = locale.split(|&b| b == b'.').next().unwrap_or_default();
    if matches!(language, b"" | b"C" | b"POSIX") {
        return Vec::new();
    }
    let Some(list) = set("LANGUAGE") else {
        return vec![locale];
    };
    let list = list.as_bytes().split(|&b| b == b':');
    list.take_while(|name| !matches!(*name, b"C" | b"POSIX"))
        .map(<[u8]>::to_vec)
        .collect()
}

/// The directories for each language, from the most specific to the least. The
/// manual has the form LL_CC.ENCODING@VARIANT, and the order is the reference's.
pub fn locales(languages: Vec<Vec<u8>>) -> impl Iterator<Item = OsString> {
    let mut seen = HashSet::new();
    languages
        .into_iter()
        // A name is one directory, not a path.
        .filter(|name| !name.contains(&b'/'))
        .flat_map(|name| variants(&name))
        .filter(move |name| !name.is_empty() && seen.insert(name.clone()))
        .map(OsString::from_vec)
}

/// The same for the messages of our own programs, which need no names with a character set, because
/// a catalog says itself which one it has. They are English where the list comes to English. Only a date goes
/// on from there to the next language, as it does in the original, which has no catalog for English.
pub(crate) fn own(category: &str, set: impl Fn(&str) -> Option<OsString>) -> Vec<OsString> {
    let is_english = |name: &Vec<u8>| {
        name.strip_prefix(b"en").is_some_and(|rest| matches!(rest.first(), None | Some(b'_' | b'.' | b'@')))
    };
    let mut languages = languages(category, set);
    if category != "LC_TIME" {
        languages.truncate(languages.iter().position(is_english).unwrap_or(languages.len()));
    }
    languages.retain(|name| !is_english(name));
    let is_plain = |name: &OsString| {
        let name = name.as_bytes();
        name.iter().all(|b| b.is_ascii_alphanumeric() || b"_@-".contains(b))
    };
    // A list can be as long as somebody likes.
    locales(languages).filter(is_plain).take(16).collect()
}

fn variants(name: &[u8]) -> Vec<Vec<u8>> {
    // Each part keeps its mark. A mark without a text is left out.
    let part = |text: &[u8], mark: u8| {
        let at = text.iter().position(|&b| b == mark).unwrap_or(text.len());
        let (before, after) = text.split_at(at);
        let after = if after.len() > 1 { after } else { b"" };
        (before.to_vec(), after.to_vec())
    };
    let (name, modifier) = part(name, b'@');
    let (name, encoding) = part(&name, b'.');
    let (language, country) = part(&name, b'_');
    let plain = plain_codeset(&encoding);
    let plain = match plain.is_empty() {
        true => plain,
        false => [&b"."[..], &plain].concat(),
    };
    let mut names = Vec::new();
    for modifier in [&modifier[..], b""] {
        for country in [&country[..], b""] {
            for encoding in [&encoding[..], &plain, b""] {
                names.push([&language, country, encoding, modifier].concat());
            }
        }
    }
    names
}

/// The name of a character set in small letters, without its punctuation, and after `iso` when it is
/// a number.
pub fn plain_codeset(name: &[u8]) -> Vec<u8> {
    let name = name.iter().filter(|b| b.is_ascii_alphanumeric());
    let plain: Vec<u8> = name.map(u8::to_ascii_lowercase).collect();
    match !plain.is_empty() && plain.iter().all(u8::is_ascii_digit) {
        true => [&b"iso"[..], &plain].concat(),
        false => plain,
    }
}

/// The character set of the locale for LC_CTYPE, by its name alone. A name without one has that of the
/// locales of this name in C libraries.
pub(crate) fn codeset(set: impl Fn(&str) -> Option<OsString>) -> Vec<u8> {
    let locale = ["LC_ALL", "LC_CTYPE", "LANG"].into_iter().find_map(&set);
    let locale = locale.map(OsString::into_vec).unwrap_or_default();
    let (name, modifier) = match locale.iter().position(|&b| b == b'@') {
        Some(at) => locale.split_at(at),
        None => (&locale[..], &b""[..]),
    };
    if let Some(at) = name.iter().position(|&b| b == b'.') {
        return plain_codeset(&name[at..]);
    }
    let language = name.split(|&b| b == b'_').next().unwrap_or_default();
    let codeset: &[u8] = match language {
        _ if modifier == b"@euro" => b"iso885915",
        b"de" | b"fr" | b"es" | b"it" | b"pt" | b"nl" | b"da" | b"fi" | b"nb" | b"nn" | b"sv" | b"ca" | b"gl" | b"eu"
        | b"is" => b"iso88591",
        b"pl" | b"cs" | b"hu" | b"sk" | b"sl" | b"hr" | b"ro" => b"iso88592",
        b"ru" => b"iso88595",
        b"uk" => b"koi8u",
        b"tr" => b"iso88599",
        b"ja" => b"eucjp",
        b"ko" => b"euckr",
        b"zh" if matches!(name, b"zh_TW" | b"zh_HK") => b"big5",
        b"zh" => b"gb2312",
        _ => b"ascii",
    };
    codeset.to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    fn with<'a>(environment: &'a [(&str, &str)]) -> impl Fn(&str) -> Option<OsString> + 'a {
        |name| {
            let found = environment.iter().find(|(key, _)| *key == name);
            found.map(|(_, value)| OsString::from(value))
        }
    }

    #[test]
    fn a_date_goes_past_english() {
        let environment = [("LC_TIME", "fr_FR.UTF-8"), ("LANGUAGE", "en:de:C:ja")];
        assert_eq!(own("LC_TIME", with(&environment)), ["de"]);
        assert!(own("LC_MESSAGES", with(&[("LANG", "fr"), ("LANGUAGE", "en:de")])).is_empty());
    }

    #[test]
    fn variables_in_order() {
        for (environment, expected, own_names) in [
            (&[][..], &[][..], ""),
            (&[("LANGUAGE", "fr")], &[], ""),
            (&[("LANG", "fr")], &["fr"], "fr"),
            (&[("LANG", "fr"), ("LC_MESSAGES", "de")], &["de"], "de"),
            (&[("LC_MESSAGES", "fr"), ("LC_ALL", "de")], &["de"], "de"),
            (&[("LANG", "fr"), ("LANGUAGE", "sv:de")], &["sv", "de"], "sv de"),
            (&[("LANG", "fr"), ("LANGUAGE", "sv:C:de")], &["sv"], "sv"),
            (&[("LC_ALL", "C"), ("LANG", "fr"), ("LANGUAGE", "fr")], &[], ""),
            (&[("LC_ALL", "C.UTF-8"), ("LANGUAGE", "fr")], &[], ""),
            (&[("LC_ALL", "POSIX"), ("LANGUAGE", "fr")], &[], ""),
            (&[("LANG", "de_AT.UTF-8")], &["de_AT.UTF-8"], "de_AT de"),
            (&[("LANG", "en_US.UTF-8")], &["en_US.UTF-8"], ""),
            (&[("LANG", "en_US.UTF-8"), ("LANGUAGE", "pt_BR:en:de")], &["pt_BR", "en", "de"], "pt_BR pt"),
            (&[("LANG", "de"), ("LANGUAGE", "../x:..:fr")], &["../x", "..", "fr"], "fr"),
        ] {
            let names = languages("LC_MESSAGES", with(environment));
            let expected: Vec<_> = expected.iter().map(|e| e.as_bytes().to_vec()).collect();
            assert_eq!(names, expected, "{environment:?}");
            let names = own("LC_MESSAGES", with(environment)).join(OsStr::new(" "));
            assert_eq!(names, own_names, "{environment:?}");
        }
    }

    /// The expected lists were observed with the reference.
    #[test]
    fn directories_in_order() {
        for (name, expected) in [
            ("fr", "fr"),
            (
                "fr_FR.UTF-8",
                "fr_FR.UTF-8 fr_FR.utf8 fr_FR fr.UTF-8 fr.utf8 fr",
            ),
            ("fr_FR@euro", "fr_FR@euro fr@euro fr_FR fr"),
            ("fr.8859-1", "fr.8859-1 fr.iso88591 fr"),
            ("fr_.@", "fr"),
            ("../fr", ""),
        ] {
            let names = locales(vec![name.into()]).map(|name| name.into_string().unwrap());
            assert_eq!(names.collect::<Vec<_>>().join(" "), expected, "{name}");
        }
    }

    #[test]
    fn character_set_of_a_name() {
        for (environment, expected) in [
            (&[("LANG", "de_DE.UTF-8")][..], "utf8"),
            (&[("LANG", "de_DE.UTF-8"), ("LC_CTYPE", "C")], "ascii"),
            (&[("LANG", "de_DE@euro")], "iso885915"),
            (&[("LANG", "ja_JP")], "eucjp"),
            (&[("LC_ALL", "ru_RU.KOI8-R")], "koi8r"),
            (&[], "ascii"),
        ] {
            assert_eq!(codeset(with(environment)), expected.as_bytes(), "{environment:?}");
        }
    }
}
