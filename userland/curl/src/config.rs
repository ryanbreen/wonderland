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

/// What a line of a file asks for.
#[derive(Debug, PartialEq)]
pub(crate) struct Line {
    pub(crate) word: Vec<u8>,
    pub(crate) value: Option<Vec<u8>>,
    /// Whether more follows the value than a comment, which counts for nothing.
    pub(crate) more: bool,
    /// Whether the text after the option says no, as in "--remote-name = false".
    pub(crate) no: bool,
}

/// The option of a line and its value: `-o file`, `--output file`,
/// `output = file`, or `output: "file"`. The name starts the line. After a
/// space there is none, which no option has.
pub(crate) fn option(line: &[u8]) -> Option<Line> {
    let line = line.trim_ascii_end();
    if matches!(line.trim_ascii_start(), [] | [b'#', ..]) {
        return None;
    }
    let dashed = line.starts_with(b"-");
    let ends = |b: &u8| b.is_ascii_whitespace() || !dashed && matches!(b, b'=' | b':');
    let end = line.iter().position(ends).unwrap_or(line.len());
    let (name, rest) = line.split_at(end);
    let start = rest.iter().position(|b| !ends(b)).unwrap_or(rest.len());
    let rest = &rest[start..];
    let (value, more) = match rest.strip_prefix(b"\"") {
        Some(quoted) => (unquoted(quoted), false),
        None => {
            let end = rest.iter().position(u8::is_ascii_whitespace);
            let (value, more) = rest.split_at(end.unwrap_or(rest.len()));
            let more = more.trim_ascii_start();
            (value.to_vec(), !matches!(more, [] | [b'#', ..]))
        }
    };
    // After dashes, an equals sign is the value, and the word behind it counts for nothing.
    let said = |b: &u8| !b.is_ascii_whitespace() && !b"=:\"".contains(b);
    let start = rest.iter().position(said).unwrap_or(rest.len());
    let mut said = rest[start..].split(|b| b.is_ascii_whitespace() || *b == b'"');
    let said = said.next().unwrap_or_default();
    let mut words = [&b"false"[..], b"no", b"off", b"0"].into_iter();
    let no = words.any(|word| said.eq_ignore_ascii_case(word));
    Some(Line {
        word: [if dashed { &b""[..] } else { b"--" }, name].concat(),
        value: (!rest.is_empty()).then_some(value),
        more,
        no,
    })
}

/// The text up to the quotation mark that ends it.
fn unquoted(mut quoted: &[u8]) -> Vec<u8> {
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
        (" silent", "--", Some("silent")),
        ("user-agent == :a", "--user-agent", Some("a")),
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
        let got = option(line.as_bytes()).map(|line| (line.word, line.value));
        assert_eq!(got, Some((word.as_bytes().to_vec(), value)), "{line}");
    }
    for (line, want) in [
        ("data = a b", true),
        ("-d a b", true),
        ("data = a # b", false),
        ("data = \"a\" b", false),
    ] {
        assert_eq!(option(line.as_bytes()).unwrap().more, want, "{line}");
    }
    for (line, want) in [
        ("remote-name = false", true),
        ("--remote-name = \"False\"", true),
        ("--remote-name =off # b", true),
        ("-O no", true),
        ("-O = yes", false),
        ("-O", false),
    ] {
        assert_eq!(option(line.as_bytes()).unwrap().no, want, "{line}");
    }
}
