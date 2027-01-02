//! Make the files that the commands read their messages from in other languages:
//!
//!     bu-languages SOURCE DEST
//!
//! SOURCE is userland/languages, with a folder of text files for each language. DEST gets one catalog for
//! each language, LANG.mo, and a table for each character set that a locale can have instead of UTF-8.
//! scripts/install.sh runs it. docs/translations.md says what the text files have.
#![forbid(unsafe_code)]
mod po;

use bu_locale::charset::{encode, Charset};
use std::{
    collections::BTreeMap,
    env, fs, io,
    path::{Path, PathBuf},
    process::ExitCode,
};

/// The names of the sets other than UTF-8 that locales have, as `plain_codeset` writes them, and the name
/// that bu-locale knows each by.
const SETS: &[(&str, &str)] = &[
    ("big5", "BIG5"),
    ("big5hkscs", "BIG5-HKSCS"),
    ("cp1251", "CP1251"),
    ("cp1255", "CP1255"),
    ("eucjp", "EUC-JP"),
    ("euckr", "EUC-KR"),
    ("gb18030", "GB18030"),
    ("gb2312", "GB2312"),
    ("gbk", "GBK"),
    ("iso88591", "ISO-8859-1"),
    ("iso885910", "ISO-8859-10"),
    ("iso885913", "ISO-8859-13"),
    ("iso885914", "ISO-8859-14"),
    ("iso885915", "ISO-8859-15"),
    ("iso88592", "ISO-8859-2"),
    ("iso88593", "ISO-8859-3"),
    ("iso88595", "ISO-8859-5"),
    ("iso88596", "ISO-8859-6"),
    ("iso88597", "ISO-8859-7"),
    ("iso88598", "ISO-8859-8"),
    ("iso88599", "ISO-8859-9"),
    ("koi8r", "KOI8-R"),
    ("koi8t", "KOI8-T"),
    ("koi8u", "KOI8-U"),
    ("sjis", "SHIFT_JIS"),
    ("tis620", "TIS-620"),
];

/// The characters past ASCII that a set has, in the form that `bu_messages::charset` reads. The few whose
/// code has four bytes are left out.
fn table(name: &str) -> Option<Vec<u8>> {
    let charset = Charset::parse(name)?;
    let mut table = Vec::new();
    for c in ('\u{80}'..='\u{2ffff}').filter(|c| !c.is_control()) {
        let Some(mut code) = encode(charset, c.encode_utf8(&mut [0; 4])) else { continue };
        if code.len() > 3 || code.first().is_none_or(u8::is_ascii) || code.contains(&0) {
            continue;
        }
        code.resize(3, 0);
        table.extend_from_slice(&u32::from(c).to_be_bytes()[1..]);
        table.extend_from_slice(&code);
    }
    Some(table)
}

/// The paths in a folder, in order.
fn listed(folder: &Path) -> io::Result<Vec<PathBuf>> {
    let mut paths = fs::read_dir(folder)?.map(|entry| Ok(entry?.path())).collect::<io::Result<Vec<_>>>()?;
    paths.sort();
    Ok(paths)
}

/// The catalog of a language from all files of its folder.
fn catalog(folder: &Path) -> Result<Vec<u8>, String> {
    let mut entries = BTreeMap::new();
    for path in listed(folder).map_err(|e| format!("{}: {e}", folder.display()))? {
        if path.extension().is_none_or(|end| end != "po") {
            continue;
        }
        let text = fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        for (message, translation) in po::parse(&text).map_err(|e| format!("{}:{e}", path.display()))? {
            let known = entries.entry(message.clone()).or_insert_with(|| translation.clone());
            if *known != translation {
                let message = message.escape_debug();
                return Err(format!("{}: another file translates \"{message}\" in another way", path.display()));
            }
        }
    }
    let entries: Vec<_> = entries.into_iter().collect();
    Ok(bu_messages::catalog::build(&entries, false))
}

fn make(source: &Path, dest: &Path) -> Result<(), String> {
    let failed = |path: &Path, e: io::Error| format!("{}: {e}", path.display());
    fs::create_dir_all(dest).map_err(|e| failed(dest, e))?;
    let write = |name: String, bytes: &[u8]| {
        let path = dest.join(name);
        fs::write(&path, bytes).map_err(|e| failed(&path, e))
    };
    for folder in listed(source).map_err(|e| failed(source, e))? {
        if let Some(language) = folder.file_name().and_then(|name| name.to_str()).filter(|_| folder.is_dir()) {
            write(format!("{language}.mo"), &catalog(&folder)?)?;
        }
    }
    for (file, name) in SETS {
        write(format!("{file}.set"), &table(name).ok_or_else(|| format!("no character set {name}"))?)?;
    }
    Ok(())
}

fn main() -> ExitCode {
    let paths: Vec<_> = env::args_os().skip(1).map(PathBuf::from).collect();
    let [source, dest] = &paths[..] else {
        bu_sys::eprintln!("Usage: bu-languages SOURCE DEST");
        return ExitCode::from(2);
    };
    match make(source, dest) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            bu_sys::eprintln!("bu-languages: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use bu_messages::{catalog::Catalog, charset::Charset, names::plain_codeset};

    #[test]
    fn our_own_translations_make_catalogs() {
        let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../languages");
        let folders = listed(&source).unwrap();
        assert!(folders.len() >= 14);
        for folder in folders {
            let catalog = Catalog::parse(catalog(&folder).unwrap()).unwrap();
            assert_eq!(catalog.charset(), Some(&b"UTF-8"[..]), "{folder:?}");
            assert!(catalog.form(Some(2)).is_some(), "{folder:?}");
            let text = catalog.find(b"No such file or directory").unwrap();
            assert!(std::str::from_utf8(text).is_ok_and(|text| text != "No such file or directory"), "{folder:?}");
        }
    }

    #[test]
    fn tables_are_read_back() {
        for (file, name) in SETS {
            assert_eq!(plain_codeset(file.as_bytes()), file.as_bytes());
            assert!(bu_locale::charset::Charset::parse(name).is_some(), "{name}");
        }
        let set = |name| Charset::table(table(name).unwrap());
        for (name, text, bytes) in [
            ("ISO-8859-1", "größer", &b"gr\xf6\xdfer"[..]),
            ("KOI8-R", "файл", b"\xc6\xc1\xca\xcc"),
            ("EUC-JP", "日本", b"\xc6\xfc\xcb\xdc"),
            ("SHIFT_JIS", "表", b"\x95\x5c"),
            ("GB18030", "文件", b"\xce\xc4\xbc\xfe"),
        ] {
            assert_eq!(set(name).decode(bytes).as_deref(), Some(text), "{name}");
            // A message looks a letter up by halves.
            assert!(table(name).unwrap().as_chunks::<6>().0.is_sorted(), "{name}");
        }
    }
}
