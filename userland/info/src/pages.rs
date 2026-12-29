//! Manual pages as nodes. For a name that no manual has, the reader shows what man(1)
//! prints, and a page's references to other pages lead to those.
use crate::manual::{Manual, Reference};
use std::{
    path::Path,
    process::{Command, Stdio},
};

/// The file that all of the pages are in.
pub const PAGES: &str = "*manpages*";

/// "ls(1)" in its name and its section.
fn split(name: &str) -> Option<(&str, &str)> {
    let (page, section) = name.strip_suffix(')')?.split_once('(')?;
    (!page.is_empty() && !section.is_empty()).then_some((page, section))
}

/// man(1) for a name: the page of its section, or else all pages that have it.
fn man(option: &str, name: &str) -> Command {
    let mut command = Command::new("man");
    let (page, section) = split(name).unwrap_or((name, ""));
    command.arg(option);
    if !section.is_empty() {
        command.args(["-s", section]);
    }
    command
        .args(["--", page])
        .env_remove("MAN_KEEP_FORMATTING")
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    command
}

/// Whether a name has a page.
pub fn has(name: &str) -> bool {
    let status = man("-w", name).stdout(Stdio::null()).status();
    status.is_ok_and(|status| status.success())
}

/// The pages of a name as a manual with one node.
pub fn read(name: &str) -> Option<Manual> {
    let output = man("-a", name).output().ok()?;
    let text = plain(&output.stdout);
    if text.trim_ascii().is_empty() {
        return None;
    }
    let mut manual = Manual::new(Path::new(PAGES).into(), PAGES.into(), Vec::new());
    manual.add_page(name, &text);
    Some(manual)
}

/// Text without the letters that some versions of man(1) print twice, or with an
/// underscore, for bold and underlined ones, and without a terminal's own sequences for them.
fn plain(text: &[u8]) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::with_capacity(text.len());
    let mut rest = text;
    while let Some((&byte, after)) = rest.split_first() {
        rest = after;
        match byte {
            8 => {
                // A letter outside ASCII has several bytes.
                while out.pop().is_some_and(|b| b & 0xc0 == 0x80) {}
            }
            0x1b if after.starts_with(b"[") => {
                let end = after[1..].iter().position(|b| (0x40..0x7f).contains(b));
                rest = end.map_or(&[], |end| &after[end + 2..]);
            }
            _ => out.push(byte),
        }
    }
    out
}

/// The names of pages in a text after `from`, as in "ls(1)".
pub fn references(text: &[u8], from: usize) -> Vec<Reference> {
    let is_name = |b: &u8| b.is_ascii_alphanumeric() || b"_-.+:@[".contains(b);
    let mut found = Vec::new();
    for at in (from..text.len()).filter(|&at| text[at] == b'(') {
        let before = &text[from..at];
        let letters = before.iter().rev().take_while(|b| is_name(b)).count();
        let inside = &text[at + 1..];
        let section = inside.iter().take_while(|b| b.is_ascii_alphanumeric());
        let section = section.count();
        let closed = inside.get(section) == Some(&b')');
        if letters == 0 || !closed || !inside[0].is_ascii_digit() || section > 8 {
            continue;
        }
        let (start, end) = (at - letters, at + section + 2);
        let label = String::from_utf8_lossy(&text[start..end]).into_owned();
        found.push(Reference {
            menu: false,
            target: format!("({PAGES}){label}"),
            label,
            line: None,
            start,
            label_end: end,
            end,
        });
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_is_plain_text_with_references() {
        let printed = b"A\x08AB(1)\n\n _\x08s_\x08e\xc3\xa9\x08\xc3\xa9 \x1b[1mls\x1b[0m(1), open(2), f(x), (3), and gzip(1";
        let text = plain(printed);
        assert_eq!(
            text,
            "AB(1)\n\n seé ls(1), open(2), f(x), (3), and gzip(1".as_bytes()
        );
        let found = references(&text, 6);
        let targets: Vec<_> = found.iter().map(|r| r.target.as_str()).collect();
        assert_eq!(targets, ["(*manpages*)ls(1)", "(*manpages*)open(2)"]);
        assert_eq!(&text[found[0].start..found[0].end], b"ls(1)");
        assert_eq!(split("ls(1)"), Some(("ls", "1")));
        assert_eq!(split("ls"), None);
    }
}
