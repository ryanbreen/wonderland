//! The editor that a caller names for visudo or sudoedit.
use std::{
    ffi::{OsStr, OsString},
    fs,
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::PermissionsExt,
    },
    path::{Path, PathBuf},
};

/// The variables that can name it, in the order in which they count.
pub const VARIABLES: [&str; 3] = ["SUDO_EDITOR", "VISUAL", "EDITOR"];

/// An editor, and the arguments that come before the files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Editor {
    pub path: PathBuf,
    /// Its name as the caller wrote it.
    pub name: OsString,
    pub args: Vec<OsString>,
}

impl Editor {
    /// The first of the editors in the policy's setting that exists.
    pub fn listed(setting: &[u8]) -> Option<Self> {
        let paths = setting.split(|&b| b == b':').map(OsStr::from_bytes);
        let path = paths.map(PathBuf::from).find(|path| program(path))?;
        Some(Self {
            name: path.clone().into(),
            path,
            args: Vec::new(),
        })
    }
    /// The program and the arguments that a variable's value names, if the
    /// program exists. `search` is a PATH.
    pub fn named(value: &OsStr, search: &OsStr) -> Option<Self> {
        let mut words = words(value.as_bytes()).into_iter().map(OsString::from_vec);
        let name = words.next()?;
        let path = if name.as_bytes().contains(&b'/') {
            Some(PathBuf::from(&name)).filter(|path| program(path))
        } else {
            std::env::split_paths(search)
                .map(|dir| dir.join(&name))
                .find(|path| program(path))
        };
        Some(Self {
            path: path?,
            name,
            args: words.collect(),
        })
    }
}

fn program(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

/// The words of a command, without a shell. A backslash keeps the next byte,
/// and quotes hold a word that starts with them. A quote or a backslash that
/// has no partner is a byte like any other.
pub fn words(text: &[u8]) -> Vec<Vec<u8>> {
    let mut words = Vec::new();
    let mut rest = text.trim_ascii_start();
    while let Some(&first) = rest.first() {
        let quoted = matches!(first, b'"' | b'\'')
            .then(|| word(&rest[1..], |b| b == first))
            .flatten();
        let (text, used) = match quoted {
            Some((text, end)) => (text, end + 2),
            None => {
                let whole = (unescaped(rest), rest.len());
                word(rest, |b| b.is_ascii_whitespace()).unwrap_or(whole)
            }
        };
        words.push(text);
        rest = rest[used..].trim_ascii_start();
    }
    words
}
/// The bytes before the first one that ends a word, and where that one is.
fn word(text: &[u8], ends: impl Fn(u8) -> bool) -> Option<(Vec<u8>, usize)> {
    let mut at = 0;
    while !ends(*text.get(at)?) {
        at += if text[at] == b'\\' { 2 } else { 1 };
    }
    Some((unescaped(&text[..at]), at))
}
fn unescaped(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut bytes = text.iter().copied();
    while let Some(byte) = bytes.next() {
        out.push(if byte == b'\\' {
            bytes.next().unwrap_or(byte)
        } else {
            byte
        });
    }
    out
}

#[test]
fn words_as_the_original_splits_them() {
    let split = |text: &str| {
        let words = words(text.as_bytes()).into_iter();
        words
            .map(|word| String::from_utf8(word).unwrap())
            .collect::<Vec<_>>()
    };
    let text = r#"/lab/show a'b c'd "" "x\"y" 'p\q' "r\s" \\ $HOME"#;
    let want = [
        "/lab/show",
        "a'b",
        "c'd",
        "",
        "x\"y",
        "pq",
        "rs",
        "\\",
        "$HOME",
    ];
    assert_eq!(split(text), want);
    assert_eq!(split("ed 'a b"), ["ed", "'a", "b"]);
    assert_eq!(split("ed a\\"), ["ed", "a\\"]);
    assert_eq!(split(r"  c\ d\	e  "), ["c d\te"]);
    assert_eq!(split(" \t "), [""; 0]);
}
