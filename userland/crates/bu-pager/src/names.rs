//! File names that someone types: patterns, the home folder, and completion.
use bu_regex::Regex;
use std::{
    collections::BTreeSet,
    env,
    ffi::{OsStr, OsString},
    os::unix::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
};

/// The characters that a backslash keeps out of the syntax of a command.
const SPECIAL: &[u8] = b" \t\n\\'\"$;|&<>()*?[]{}!~#%\x60";

pub fn is_pattern(name: &[u8]) -> bool {
    name.iter().any(|c| b"*?[".contains(c))
}

/// The file that a name leads to, also through links, and if there is none yet.
pub fn target(name: impl AsRef<Path>) -> PathBuf {
    let mut path = name.as_ref().to_owned();
    // As many links in a row as Linux follows, path_resolution(7).
    for _ in 0..40 {
        if let Ok(path) = path.canonicalize() {
            return path;
        }
        let Ok(to) = path.read_link() else { break };
        path = path.parent().unwrap_or(Path::new("")).join(to);
    }
    path
}

/// Put names on the list: the first behind the file at `index`, and each other one
/// behind the name before it. One that is on the list stays where it is. Tell where
/// the first name is then, and how many are new.
pub fn enlist(list: &mut Vec<OsString>, index: usize, names: &[OsString]) -> (usize, usize) {
    let (mut at, mut new, mut first) = (index, 0, None);
    for name in names {
        at = find(list, name).unwrap_or_else(|| {
            new += 1;
            list.insert(at + 1, name.clone());
            at + 1
        });
        first.get_or_insert_with(|| name.clone());
    }
    let first = first.and_then(|name| find(list, &name));
    (first.unwrap_or(index), new)
}

/// Leave out the names of files that are on the list already, as less does.
pub fn once(names: &mut Vec<OsString>) {
    let mut seen = BTreeSet::new();
    names.retain(|name| seen.insert(target(name)));
}

/// The place of a file on a list.
pub fn find(names: &[OsString], name: &OsStr) -> Option<usize> {
    let file = target(name);
    names.iter().position(|name| target(name) == file)
}

/// One part of a path as a regular expression, which has to match all of a name.
fn part(pattern: &[u8]) -> Option<Regex> {
    let mut re = b"^".to_vec();
    let mut rest = pattern;
    while let Some((&c, tail)) = rest.split_first() {
        rest = tail;
        let close = tail.iter().skip(1).position(|&c| c == b']');
        match (c, close) {
            (b'*', _) => re.extend(b".*"),
            (b'?', _) => re.push(b'.'),
            (b'[', Some(at)) => {
                let (set, after) = tail.split_at(at + 1);
                let not = matches!(set[0], b'!' | b'^');
                re.push(b'[');
                re.extend(not.then_some(b'^'));
                re.extend(&set[usize::from(not)..]);
                re.push(b']');
                rest = &after[1..];
            }
            _ => {
                if c.is_ascii_punctuation() {
                    re.push(b'\\')
                }
                re.push(c)
            }
        }
    }
    re.push(b'$');
    let options = bu_regex::Options {
        extended: true,
        ..Default::default()
    };
    Regex::new_bytes(&re, options).ok()
}

/// The names in `folder` that one part of a pattern matches, in order.
fn matches(folder: &[u8], pattern: &[u8]) -> Vec<Vec<u8>> {
    let place = if folder.is_empty() { b"." } else { folder };
    let (Some(re), Ok(entries)) = (part(pattern), std::fs::read_dir(OsStr::from_bytes(place)))
    else {
        return Vec::new();
    };
    let names = entries.flatten().map(|entry| entry.file_name().into_vec());
    let mut names: Vec<_> = names
        .filter(|name| name[0] != b'.' || pattern.starts_with(b"."))
        .filter(|name| re.find_at_bytes(name, 0).is_ok_and(|found| found.is_some()))
        .collect();
    names.sort();
    names
}

/// The files that a pattern stands for, in order.
pub fn expand(pattern: &[u8]) -> Vec<Vec<u8>> {
    let mut found = vec![Vec::new()];
    let mut parts = pattern.split_inclusive(|&c| c == b'/').peekable();
    while let Some(piece) = parts.next() {
        let (name, slash) = match piece.strip_suffix(b"/") {
            Some(name) => (name, b"/".as_slice()),
            None => (piece, b"".as_slice()),
        };
        let last = parts.peek().is_none();
        found = found
            .iter()
            .flat_map(|folder: &Vec<u8>| {
                let names = if is_pattern(name) {
                    matches(folder, name)
                } else {
                    vec![name.to_vec()]
                };
                let paths = names.into_iter();
                paths.map(move |name| [folder.as_slice(), &name, slash].concat())
            })
            .filter(|path| last || Path::new(OsStr::from_bytes(path)).is_dir())
            .collect();
    }
    found.retain(|path| {
        Path::new(OsStr::from_bytes(path))
            .symlink_metadata()
            .is_ok()
    });
    found
}

/// `~` at the start of a name is the home folder.
pub fn at_home(name: Vec<u8>) -> Vec<u8> {
    match (name.strip_prefix(b"~"), env::var_os("HOME")) {
        (Some(rest), Some(home)) if rest.is_empty() || rest[0] == b'/' => {
            [home.as_bytes(), rest].concat()
        }
        _ => name,
    }
}

/// The value of the variable that `text` names behind a `$`, and the bytes of the
/// name with its braces.
pub fn variable(text: &[u8]) -> Option<(Vec<u8>, usize)> {
    let is_name = |c: &u8| c.is_ascii_alphanumeric() || *c == b'_';
    let (name, len) = match text.strip_prefix(b"{") {
        Some(rest) => {
            let end = rest.iter().position(|&c| c == b'}')?;
            (&rest[..end], end + 2)
        }
        None => {
            let end = text.iter().take_while(|c| is_name(c)).count();
            (&text[..end], end)
        }
    };
    if name.is_empty() || name[0].is_ascii_digit() || !name.iter().all(is_name) {
        return None;
    }
    let value = env::var_os(OsStr::from_bytes(name)).unwrap_or_default();
    Some((value.into_vec(), len))
}

/// A name as it stands for itself in a command.
pub fn quoted(name: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for &c in name {
        if SPECIAL.contains(&c) {
            out.push(b'\\')
        }
        out.push(c)
    }
    out
}

/// The same for a shell that reads a line inside quotes of another shell. Neither
/// a line break nor a backslash before one can stand there.
pub fn quoted_in_line(name: &[u8]) -> Vec<u8> {
    let lines = name.split(|&c| c == b'\n').map(quoted);
    lines.collect::<Vec<_>>().join(b"$'\\n'".as_slice())
}

/// Whether no shell does anything with a character of the name.
pub fn is_plain(name: &[u8]) -> bool {
    let plain = |c: &u8| c.is_ascii_alphanumeric() || !c.is_ascii() || b"._-/+:,@%".contains(c);
    !name.is_empty() && name.iter().all(plain)
}

/// A name for a program, which must not take it for an option or, as an editor
/// does behind a `+`, for a command.
pub fn argument(name: &[u8]) -> Vec<u8> {
    let option = name != b"-" && matches!(name.first(), Some(b'-' | b'+'));
    let folder = if option { b"./".as_slice() } else { b"" };
    [folder, name].concat()
}

/// Where the word starts that ends at the end of `text`.
pub fn word(text: &[u8]) -> usize {
    let mut start = 0;
    let mut at = 0;
    while at < text.len() {
        match text[at] {
            b'\\' => at += 1,
            c if c.is_ascii_whitespace() => start = at + 1,
            _ => (),
        }
        at += 1;
    }
    start.min(text.len())
}

/// The names that begin with `word`, ready to stand in its place. A command of the
/// shell gets none with a line break, which has no form that is right everywhere.
pub fn complete(word: &[u8], command: bool) -> Vec<Vec<u8>> {
    let mut plain = Vec::new();
    let mut bytes = word.iter();
    while let Some(&c) = bytes.next() {
        plain.push(if c == b'\\' {
            *bytes.next().unwrap_or(&c)
        } else {
            c
        })
    }
    let typed = at_home(plain);
    let mut pattern = typed.clone();
    if !is_pattern(&typed) {
        pattern.push(b'*')
    }
    let names = expand(&pattern).into_iter();
    names
        .filter(|name| !(command && name.contains(&b'\n')))
        .map(|name| {
            let folder = Path::new(OsStr::from_bytes(&name)).is_dir();
            let name = if command { argument(&name) } else { name };
            let mut name = quoted(&name);
            if folder {
                name.push(b'/')
            }
            name
        })
        .collect()
}

pub fn os(name: Vec<u8>) -> OsString {
    OsString::from_vec(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_and_patterns() {
        assert_eq!(word(b"cat a\\ b"), 4);
        assert_eq!(word(b"cat "), 4);
        assert_eq!(quoted(b"a b"), b"a\\ b");
        let is = |pattern: &[u8], name: &[u8]| {
            let re = part(pattern).unwrap();
            re.find_at_bytes(name, 0).unwrap().is_some()
        };
        assert!(is(b"*.r[a-s]", b"a.rs"));
        assert!(is(b"a.b", b"a.b"));
        assert!(!is(b"a.b", b"a-b"));
        assert!(!is(b"?[!b]", b"ab"));
        assert!(is(b"[x", b"[x"));
    }

    #[test]
    fn names_that_come_onto_a_list() {
        let names = |line: &str| line.split(' ').map(OsString::from).collect::<Vec<_>>();
        for (list, index, new, after, first) in [
            ("a", 0, "a b c", "a b c", 0),
            ("b", 0, "a b c", "b c a", 2),
            ("l a o", 0, "a b c", "l a b c o", 1),
            ("l a", 1, "a l b", "l b a", 2),
            ("l o", 0, "o a o", "l o a", 1),
        ] {
            let mut files = names(list);
            let (at, _) = enlist(&mut files, index, &names(new));
            assert_eq!((files, at), (names(after), first), "{new}");
        }
    }
}
