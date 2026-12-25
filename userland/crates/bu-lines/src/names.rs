//! The names of files as a command line of ex gives them: wildcards, % and #, and what
//! comes after those. Vim's reference manual, editing.txt and cmdline.txt.
use super::{replace::Made, Editor, Result};
use bu_bytes::ByteSlice;
use std::{ffi::OsStr, fs, os::unix::ffi::OsStrExt, path::Path};

/// The kinds of files that a pattern takes only if it matches no others.
const LAST: [&[u8]; 18] = [
    b".bak", b"~", b".swp", b".o", b".info", b".aux", b".log", b".dvi", b".bbl", b".blg", b".brf",
    b".cb", b".ind", b".idx", b".ilg", b".inx", b".out", b".toc",
];

/// A name in which some bytes are a pattern: *, ?, and [.
#[derive(Default)]
pub(crate) struct Pattern {
    pub text: Vec<u8>,
    /// Where those bytes are.
    pub wild: Vec<usize>,
}

impl Pattern {
    /// The files whose names match, those of the usual kinds first, or none.
    pub fn files(&self) -> Vec<Vec<u8>> {
        let mut parts = Vec::new();
        let mut start = 0;
        for part in self.text.split_inclusive(|&b| b == b'/') {
            let wild = self.wild.iter().filter(|&&at| at >= start);
            let wild = wild.map(|at| at - start).filter(|&at| at < part.len());
            parts.push((part, wild.collect::<Vec<_>>()));
            start += part.len();
        }
        let mut found = Vec::new();
        walk(Vec::new(), &parts, 0, &mut found);
        found.sort();
        found.dedup();
        let (last, mut files): (Vec<_>, Vec<_>) = found.into_iter().partition(|name| is_last(name));
        files.extend(last);
        files
    }
}

/// Whether a file is of a kind that a pattern takes last.
pub(crate) fn is_last(name: &[u8]) -> bool {
    LAST.iter().any(|end| name.ends_with(end))
}

type Part<'a> = (&'a [u8], Vec<usize>);

fn walk(before: Vec<u8>, parts: &[Part<'_>], depth: usize, found: &mut Vec<Vec<u8>>) {
    if crate::interrupted() {
        return;
    }
    let Some(((part, wild), rest)) = parts.split_first() else {
        if Path::new(OsStr::from_bytes(&before)).exists() {
            found.push(before);
        }
        return;
    };
    if wild.is_empty() {
        return walk([&before[..], part].concat(), rest, depth, found);
    }
    let pattern = part.strip_suffix(b"/").unwrap_or(part);
    let deep = pattern == b"**" && wild.len() == 2;
    if deep && !rest.is_empty() {
        walk(before.clone(), rest, depth, found);
    }
    let folder = if before.is_empty() { b"." } else { &before[..] };
    let Ok(entries) = fs::read_dir(OsStr::from_bytes(folder)) else {
        return;
    };
    let mut names: Vec<_> = entries.flatten().map(|entry| entry.file_name()).collect();
    if pattern.starts_with(b".") {
        names.extend([".".into(), "..".into()]);
    }
    for name in names {
        let name = name.as_bytes();
        // A name that starts with a dot has to be asked for.
        if name.starts_with(b".") != pattern.starts_with(b".") || !matches(pattern, wild, name) {
            continue;
        }
        let mut path = [&before[..], name].concat();
        let is_folder = Path::new(OsStr::from_bytes(&path)).is_dir();
        if is_folder {
            path.push(b'/');
        }
        if !deep {
            match rest {
                [] => found.push(path),
                _ if is_folder => walk(path, rest, depth, found),
                _ => {}
            }
            continue;
        }
        // Vim's reference manual, starstar: 30 folders deep.
        if is_folder && depth < 30 {
            walk(path.clone(), parts, depth + 1, found);
        }
        if rest.is_empty() {
            found.push(path);
        }
    }
}

/// Whether a name matches, where only the bytes at `wild` are a pattern.
pub(crate) fn matches(pattern: &[u8], wild: &[usize], name: &[u8]) -> bool {
    let is_wild = |at: usize| wild.contains(&at);
    let (mut at, mut here) = (0, 0);
    // Where the last * was, and how far it reaches.
    let mut star: Option<(usize, usize)> = None;
    loop {
        let unit = name[here..].unit_indices().next().map(|(_, unit)| unit);
        let step = match (pattern.get(at), unit) {
            (None, None) => return true,
            (Some(b'*'), _) if is_wild(at) => {
                star = Some((at + 1, here));
                at += 1;
                continue;
            }
            (Some(b'?'), Some(unit)) if is_wild(at) => Some((1, unit.width())),
            (Some(b'['), Some(unit)) if is_wild(at) => {
                let text = &name[here..here + unit.width()];
                match in_class(&pattern[at..], text) {
                    Some((length, true)) => Some((length, unit.width())),
                    Some((_, false)) => None,
                    None => (name[here] == b'[').then_some((1, 1)),
                }
            }
            (Some(b), Some(_)) if *b == name[here] => Some((1, 1)),
            _ => None,
        };
        match (step, &mut star) {
            (Some((by, width)), _) => {
                at += by;
                here += width;
            }
            (None, Some((after, reach))) if *reach < name.len() => {
                *reach += 1;
                (at, here) = (*after, *reach);
            }
            _ => return false,
        }
    }
}

/// Whether a character is in the class that a pattern starts with, and how long that is.
/// Without its ] there is no class.
fn in_class(pattern: &[u8], text: &[u8]) -> Option<(usize, bool)> {
    let other = pattern.get(1) == Some(&b'^');
    let start = 1 + usize::from(other);
    let inside = pattern.get(start..)?;
    let end = 1 + inside.get(1..)?.iter().position(|&b| b == b']')?;
    let units: Vec<_> = inside[..end]
        .unit_indices()
        .map(|(at, unit)| &inside[at..at + unit.width()])
        .collect();
    let mut found = false;
    let mut at = 0;
    while at < units.len() {
        if units.get(at + 1) == Some(&&b"-"[..]) && at + 2 < units.len() {
            // The bytes of UTF-8 are in the order of its characters.
            found |= units[at] <= text && text <= units[at + 2];
            at += 3;
        } else {
            found |= units[at] == text;
            at += 1;
        }
    }
    Some((start + end + 1, found != other))
}

impl Editor {
    /// The names of the argument list, if ## stands there.
    pub(crate) fn listed_names(&self, sign: u8, rest: &mut &[u8]) -> Result<Option<&[Vec<u8>]>> {
        let Some(after) = rest.strip_prefix(b"#").filter(|_| sign == b'#') else {
            return Ok(None);
        };
        *rest = after;
        match &self.arguments[..] {
            [] => Err("Evaluates to an empty string"),
            listed => Ok(Some(listed)),
        }
    }

    /// The name that a % or a # stands for, with the number and the changes after it.
    pub(crate) fn name_for(&self, sign: u8, rest: &mut &[u8]) -> Result<Vec<u8>> {
        let (name, quoted) = self.changed_name(sign, rest)?;
        Ok(if quoted {
            quoted_for_shell(&name)
        } else {
            name
        })
    }

    /// The same without the quotation marks of :S, and whether it asks for them.
    pub(crate) fn changed_name(&self, sign: u8, rest: &mut &[u8]) -> Result<(Vec<u8>, bool)> {
        let digits = rest.iter().take_while(|b| b.is_ascii_digit()).count();
        let name = match sign {
            b'%' => &self.name[..],
            _ if digits == 0 => self.alternate_name(),
            _ => {
                let number = rest[..digits].iter().fold(0usize, |number, b| {
                    number.saturating_mul(10).saturating_add((b - b'0').into())
                });
                *rest = &rest[digits..];
                self.name_of(number).unwrap_or_default()
            }
        };
        if name.is_empty() && sign == b'#' {
            return Err("No name for #");
        }
        self.checked(name)?;
        let mut name = name.to_vec();
        if let Some(after) = rest.strip_prefix(b"<") {
            *rest = after;
            return Ok((without_ending(&name).to_vec(), false));
        }
        let mut whole = name.clone();
        let mut endings = 0;
        while let [b':', kind, ..] = rest {
            name = match kind {
                b'p' => absolute(&name),
                b'h' => folder_of(&name).to_vec(),
                b't' => name[last_part(&name)..].to_vec(),
                b'r' => without_ending(&name).to_vec(),
                b'e' => {
                    if endings == 0 {
                        whole = name;
                    }
                    endings += 1;
                    ending(&whole, endings).to_vec()
                }
                b'~' => match std::env::var_os("HOME") {
                    Some(home) => under(&name, home.as_bytes(), b"~/"),
                    None => name,
                },
                b'.' => match std::env::current_dir() {
                    Ok(here) => under(&name, here.as_os_str().as_bytes(), b""),
                    Err(_) => name,
                },
                b'S' => {
                    // Measured: this one is the last.
                    *rest = &rest[2..];
                    return Ok((name, true));
                }
                b's' | b'g' => {
                    let global = *kind == b'g';
                    let text = match global {
                        true => rest[2..].strip_prefix(b"s"),
                        false => Some(&rest[2..]),
                    };
                    let Some((pattern, replacement, after)) = text.and_then(fields) else {
                        break;
                    };
                    let pattern = self.compile_with(pattern, None, true)?;
                    name = Made::for_name(replacement)?.replace_in(&pattern, &name, global)?;
                    *rest = after;
                    continue;
                }
                _ => break,
            };
            *rest = &rest[2..];
        }
        Ok((name, false))
    }
}

/// The pattern and the replacement of :s, and what comes after them. Measured: nothing quotes
/// the character that ends each of them, and without all three there is no change.
fn fields(text: &[u8]) -> Option<(&[u8], &[u8], &[u8])> {
    let (end, text) = text.split_first()?;
    let mut parts = text.splitn(3, |b| b == end);
    Some((parts.next()?, parts.next()?, parts.next()?))
}

/// A name in quotation marks, as :S gives it.
pub(crate) fn quoted_for_shell(name: &[u8]) -> Vec<u8> {
    let parts: Vec<_> = name.split(|&b| b == b'\'').collect();
    [b"'", &parts.join(&b"'\\''"[..])[..], b"'"].concat()
}

/// Where the part after the last slash starts.
fn last_part(name: &[u8]) -> usize {
    name.iter().rposition(|&b| b == b'/').map_or(0, |at| at + 1)
}

fn folder_of(name: &[u8]) -> &[u8] {
    let cut = last_part(name);
    let end = name[..cut].iter().rposition(|&b| b != b'/');
    match (cut, end) {
        (0, _) => b".",
        (_, None) => b"/",
        (_, Some(end)) => &name[..=end],
    }
}

/// Where the last dot is that starts an ending: not the first character of the name.
fn last_dot(name: &[u8]) -> Option<usize> {
    let start = last_part(name) + 1;
    let at = name.get(start..)?.iter().rposition(|&b| b == b'.')?;
    Some(start + at)
}

fn without_ending(name: &[u8]) -> &[u8] {
    &name[..last_dot(name).unwrap_or(name.len())]
}

/// The last endings of a name, as many as there are up to a number.
fn ending(name: &[u8], count: usize) -> &[u8] {
    let mut start = None;
    let mut left = name;
    for _ in 0..count {
        let Some(at) = last_dot(left) else {
            break;
        };
        start = Some(at + 1);
        left = &name[..at];
    }
    &name[start.unwrap_or(name.len())..]
}

fn absolute(name: &[u8]) -> Vec<u8> {
    let path = std::path::absolute(OsStr::from_bytes(name));
    let path = path.map(|path| path.into_os_string().as_bytes().to_vec());
    let mut path = path.unwrap_or_else(|_| name.to_vec());
    if !path.ends_with(b"/") && Path::new(OsStr::from_bytes(&path)).is_dir() {
        path.push(b'/');
    }
    path
}

/// A name with another start, if it is in a folder.
pub(crate) fn under(name: &[u8], folder: &[u8], start: &[u8]) -> Vec<u8> {
    let inside = name.strip_prefix(folder);
    match inside.and_then(|rest| rest.strip_prefix(b"/")) {
        Some(rest) if !folder.is_empty() => [start, rest].concat(),
        _ => name.to_vec(),
    }
}
