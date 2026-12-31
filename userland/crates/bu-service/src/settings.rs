//! The files of settings below /etc that a shell could read too: NAME=VALUE lines, as in machine-info(5) and
//! vconsole.conf(5).
use crate::{optional, publish, Release};
use std::{fs, io, path::Path};

/// The settings of a file, or none if there is no such file.
pub fn settings(path: &Path) -> io::Result<Release> {
    optional(path).map(|text| Release::parse(&text))
}

/// Change some of the settings of a file, where an empty value takes one away. All other lines stay. A file that has
/// nothing left goes.
pub fn change_settings(path: &Path, changes: &[(&str, &str)]) -> io::Result<()> {
    let text = changed(&optional(path)?, changes);
    if !text.is_empty() {
        return publish(path, text.as_bytes());
    }
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

fn changed(old: &str, changes: &[(&str, &str)]) -> String {
    let mut lines: Vec<String> = old.lines().map(str::to_owned).collect();
    for (name, value) in changes {
        let is = |line: &String| {
            line.split_once('=')
                .is_some_and(|(known, _)| known == *name)
        };
        let at = lines.iter().position(is).unwrap_or(lines.len());
        lines.retain(|line| !is(line));
        if !value.is_empty() {
            lines.insert(at, format!("{name}={}", quoted(value)));
        }
    }
    lines.iter().map(|line| format!("{line}\n")).collect()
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
    let old = "# mine\nA=1\nB=\"x y\"\nA=2\n";
    assert_eq!(changed(old, &[("A", "3")]), "# mine\nA=3\nB=\"x y\"\n");
    assert_eq!(
        changed(old, &[("A", ""), ("C", "a b")]),
        "# mine\nB=\"x y\"\nC=\"a b\"\n"
    );
    assert_eq!(changed("A=1\n", &[("A", "")]), "");
    for value in [
        "Lena's Box",
        "Rack \"3\", $HOME `x` \\ row",
        "a:b/c.d-e_f,g+h@i^j",
        "\u{e9}",
        "\\",
        "'",
    ] {
        let text = changed("", &[("A", value)]);
        assert_eq!(Release::parse(&text).get("A"), value, "{text}");
    }
}
