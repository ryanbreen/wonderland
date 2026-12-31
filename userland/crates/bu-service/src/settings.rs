//! The files of settings below /etc that a shell could read too: NAME=VALUE lines, as in machine-info(5) and
//! vconsole.conf(5).
use crate::{optional, rewrite, Release};
use std::{io, path::Path};

/// The settings of a file, or none if there is no such file.
pub fn settings(path: &Path) -> io::Result<Release> {
    optional(path).map(|text| Release::parse(&text))
}

/// Change some of the settings of a file, where an empty value takes one away. The bytes of all other lines stay. A
/// file that has nothing left goes.
pub fn change_settings(path: &Path, changes: &[(&str, &str)]) -> io::Result<()> {
    rewrite(path, |old| Ok(changed(old, changes)))
}

/// The lines of a text, each with its end.
pub fn lines(text: &[u8]) -> impl Iterator<Item = &[u8]> {
    text.split_inclusive(|&b| b == b'\n')
}

/// Ends the last line, so that another one can follow.
pub fn end(text: &mut Vec<u8>) {
    if text.last().is_some_and(|&b| b != b'\n') {
        text.push(b'\n');
    }
}

/// The name and the value of an assignment. A line can begin with blanks, and with `export`.
pub fn assignment(line: &str) -> Option<(&str, &str)> {
    let line = line.trim();
    if line.starts_with('#') {
        return None;
    }
    let (name, value) = line.split_once('=')?;
    let name = name.strip_prefix("export ").unwrap_or(name).trim_start();
    Some((name, value.trim()))
}

fn changed(old: &[u8], changes: &[(&str, &str)]) -> Vec<u8> {
    let mut lines: Vec<Vec<u8>> = lines(old).map(<[u8]>::to_vec).collect();
    for (name, value) in changes {
        let is = |line: &Vec<u8>| {
            let line = String::from_utf8_lossy(line);
            assignment(&line).is_some_and(|(known, _)| known == *name)
        };
        if value.is_empty() {
            lines.retain(|line| !is(line));
            continue;
        }
        let new = format!("{name}={}\n", quoted(value)).into_bytes();
        // The last one is the one that counts.
        match lines.iter().rposition(is) {
            Some(at) => lines[at] = new,
            None => {
                lines.last_mut().into_iter().for_each(end);
                lines.push(new);
            }
        }
    }
    lines.concat()
}

/// A value as a shell reads it back.
fn quoted(value: &str) -> String {
    let plain = |b: u8| b.is_ascii_alphanumeric() || b":/.,_+@^-".contains(&b);
    if value.bytes().all(plain) {
        return value.into();
    }
    let mut text = String::from("\"");
    for c in value.chars() {
        if ['"', '\\', '$', '`'].contains(&c) {
            text.push('\\');
        }
        text.push(c);
    }
    text + "\""
}

#[test]
fn a_change_leaves_the_other_lines() {
    let old = b"# mine \xff\nA=1\n B = \xe9\r\n  A=2\n#A=4\nlast";
    assert_eq!(
        changed(old, &[("A", "3")]),
        b"# mine \xff\nA=1\n B = \xe9\r\nA=3\n#A=4\nlast"
    );
    assert_eq!(
        changed(old, &[("A", ""), ("C", "a b")]),
        b"# mine \xff\n B = \xe9\r\n#A=4\nlast\nC=\"a b\"\n"
    );
    assert_eq!(changed(b"A=1\n", &[("A", "")]), b"");
    let text = String::from_utf8_lossy(old);
    assert_eq!(Release::parse(&text).get("A"), "2");
    for value in [
        "Lena's Box",
        "Rack \"3\", $HOME `x` \\ row",
        "a:b/c.d-e_f,g+h@i^j",
        "\u{e9}",
        "\\",
        "'",
    ] {
        let text = String::from_utf8(changed(b"", &[("A", value)])).unwrap();
        assert_eq!(Release::parse(&text).get("A"), value, "{text}");
    }
}
