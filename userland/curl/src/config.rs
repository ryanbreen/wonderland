//! Options from a file (-K), and the file read before the command line.
use super::split;
use std::{ffi::OsString, os::unix::ffi::OsStrExt, path::PathBuf};

/// The first startup file that exists.
pub(crate) fn startup() -> Option<OsString> {
    let folder = |name| std::env::var_os(name).filter(|value| !value.is_empty());
    let (own, home) = (folder("CURL_HOME"), folder("HOME"));
    let settings = folder("XDG_CONFIG_HOME");
    // A run that names a folder for its settings gets none from the usual one.
    let usual = own.as_ref().or(home.as_ref()).cloned();
    let usual = usual.filter(|_| settings.is_none());
    let places = [
        (own, ".curlrc"),
        (settings, "curlrc"),
        (home, ".curlrc"),
        (usual, ".config/curlrc"),
    ];
    places
        .into_iter()
        .filter_map(|(folder, file)| Some(PathBuf::from(folder?).join(file)))
        .find(|path| path.is_file())
        .map(PathBuf::into_os_string)
}

/// The option of a line and its value: `-o file`, `--output file`,
/// `output = file`, or `output: "file"`.
pub(crate) fn option(line: &[u8]) -> Option<(Vec<u8>, Option<Vec<u8>>)> {
    let line = line.trim_ascii();
    if line.is_empty() || line.starts_with(b"#") {
        return None;
    }
    let dashed = line.starts_with(b"-");
    let ends = |b: &u8| b.is_ascii_whitespace() || !dashed && matches!(b, b'=' | b':');
    let end = line.iter().position(ends).unwrap_or(line.len());
    let (name, rest) = line.split_at(end);
    let mut rest = rest.trim_ascii_start();
    if !dashed {
        let bare = rest.strip_prefix(b"=").or(rest.strip_prefix(b":"));
        rest = bare.unwrap_or(rest).trim_ascii_start();
    }
    let word = [if dashed { &b""[..] } else { b"--" }, name].concat();
    Some((word, (!rest.is_empty()).then(|| value(rest))))
}

/// A quoted value, or the text up to the next space.
fn value(text: &[u8]) -> Vec<u8> {
    let Some(mut quoted) = text.strip_prefix(b"\"") else {
        let end = text.iter().position(u8::is_ascii_whitespace);
        return text[..end.unwrap_or(text.len())].to_vec();
    };
    let mut out = Vec::new();
    while let Some((&byte, rest)) = quoted.split_first() {
        quoted = rest;
        match (byte, rest.split_first()) {
            (b'"', _) => break,
            (b'\\', Some((&next, rest))) => {
                quoted = rest;
                out.push(match next {
                    b'n' => b'\n',
                    b'r' => b'\r',
                    b't' => b'\t',
                    b'v' => 11,
                    _ => next,
                });
            }
            _ => out.push(byte),
        }
    }
    out
}

/// Whether the first argument is -q, which turns the startup file off.
pub(crate) fn disabled(args: &[OsString]) -> bool {
    args.first().is_some_and(|word| {
        let word = word.as_bytes();
        word.starts_with(b"-q") || split(word, b'=').0 == b"--disable"
    })
}

#[test]
fn lines() {
    assert_eq!(option(b"  # note"), None);
    for (line, word, value) in [
        ("silent\r", "--silent", None),
        (
            "output = \"a \\\"b\\\" \\\\\\t\" junk",
            "--output",
            Some("a \"b\" \\\t"),
        ),
        ("url: http://h/a:b=c", "--url", Some("http://h/a:b=c")),
        ("user-agent=\"\"", "--user-agent", Some("")),
        ("header \"A: b\"", "--header", Some("A: b")),
        ("--data a=b c", "--data", Some("a=b")),
        ("--url=x", "--url=x", None),
        ("-o out", "-o", Some("out")),
        ("-A \"\"", "-A", Some("")),
        ("-sS", "-sS", None),
    ] {
        let value = value.map(|value| value.as_bytes().to_vec());
        let want = Some((word.as_bytes().to_vec(), value));
        assert_eq!(option(line.as_bytes()), want, "{line}");
    }
}
