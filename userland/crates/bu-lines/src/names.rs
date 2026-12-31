//! The names of files as a command line of ex gives them: wildcards, % and #, and what
//! comes after those. Vim's reference manual, editing.txt and cmdline.txt.
use super::{replace::Made, Editor, Result};
use bu_bytes::ByteSlice;
use std::{ffi::OsStr, fs, os::unix::ffi::OsStrExt, path::Path};

/// Which files a pattern or a word can stand for: the options wildignore, wildignorecase, and
/// suffixes.
#[derive(Default)]
pub(crate) struct Rules {
    pub ignored: Vec<Vec<u8>>,
    pub any_case: bool,
    pub last: Vec<Vec<u8>>,
}

impl Rules {
    /// Whether a file is of a kind that a pattern takes only if it matches no others.
    pub fn is_last(&self, name: &[u8]) -> bool {
        self.last.iter().any(|end| name.ends_with(end))
    }
    /// Whether wildignore has nothing against a path. Vim's reference manual,
    /// autocmd-patterns: without a slash a pattern is for the last part of the path, and with
    /// one for the path as it is given and for the full one.
    pub fn keeps(&self, path: &[u8]) -> bool {
        if self.ignored.is_empty() {
            return true;
        }
        let full = absolute(path);
        let full = full.strip_suffix(b"/").unwrap_or(&full);
        !self.ignored.iter().any(|pattern| {
            let every: Vec<_> = (0..pattern.len()).collect();
            let fits = |name: &[u8]| matches(pattern, &every, name);
            match pattern.contains(&b'/') {
                true => fits(path) || fits(full),
                false => fits(&path[last_part(path)..]),
            }
        })
    }
    /// The names in a folder that start with some text, in order.
    pub fn names_in(&self, folder: &[u8], start: &[u8]) -> Vec<Vec<u8>> {
        let mut names = super::names_in(folder, start, self.any_case);
        if !self.ignored.is_empty() {
            names.retain(|name| self.keeps(&[folder, name].concat()));
        }
        names
    }
}

fn lower(text: &[u8]) -> Vec<u8> {
    let mut all = Vec::with_capacity(text.len());
    for unit in text.units() {
        match unit.scalar() {
            Some(c) => all.extend(c.to_lowercase().to_string().into_bytes()),
            None => all.push(0xff),
        }
    }
    all
}

/// Whether a text starts with another one, or would in small letters.
pub(crate) fn starts(text: &[u8], start: &[u8], any_case: bool) -> bool {
    text.starts_with(start) || any_case && lower(text).starts_with(&lower(start))
}

/// A name in which some bytes are a pattern: *, ?, and [.
#[derive(Default)]
pub(crate) struct Pattern {
    pub text: Vec<u8>,
    /// Where those bytes are.
    pub wild: Vec<usize>,
}

impl Pattern {
    /// The files whose names match, those of the usual kinds first, or none.
    pub fn files(&self, rules: &Rules) -> Vec<Vec<u8>> {
        let mut parts = Vec::new();
        let mut start = 0;
        for part in self.text.split_inclusive(|&b| b == b'/') {
            let wild = self.wild.iter().filter(|&&at| at >= start);
            let wild = wild.map(|at| at - start).filter(|&at| at < part.len());
            parts.push((part, wild.collect::<Vec<_>>()));
            start += part.len();
        }
        let mut found = Vec::new();
        walk(Vec::new(), &parts, 0, rules.any_case, &mut found);
        found.retain(|path| rules.keeps(path));
        found.sort();
        found.dedup();
        let (last, mut files): (Vec<_>, Vec<_>) =
            found.into_iter().partition(|name| rules.is_last(name));
        files.extend(last);
        files
    }
}

type Part<'a> = (&'a [u8], Vec<usize>);

fn walk(
    before: Vec<u8>,
    parts: &[Part<'_>],
    depth: usize,
    any_case: bool,
    found: &mut Vec<Vec<u8>>,
) {
    if crate::interrupted() {
        return;
    }
    let Some(((part, wild), rest)) = parts.split_first() else {
        if Path::new(OsStr::from_bytes(&before))
            .symlink_metadata()
            .is_ok()
        {
            found.push(before);
        }
        return;
    };
    if wild.is_empty() {
        return walk([&before[..], part].concat(), rest, depth, any_case, found);
    }
    let pattern = part.strip_suffix(b"/").unwrap_or(part);
    let deep = pattern == b"**" && wild.len() == 2;
    if deep && !rest.is_empty() {
        walk(before.clone(), rest, depth, any_case, found);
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
        let fits = matches(pattern, wild, name)
            || any_case && matches(&lower(pattern), wild, &lower(name));
        if name.starts_with(b".") != pattern.starts_with(b".") || !fits {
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
                _ if is_folder => walk(path, rest, depth, any_case, found),
                _ => {}
            }
            continue;
        }
        // Vim's reference manual, starstar: 30 folders deep.
        if is_folder && depth < 30 {
            walk(path.clone(), parts, depth + 1, any_case, found);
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
pub(crate) fn in_class(pattern: &[u8], text: &[u8]) -> Option<(usize, bool)> {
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
    /// Which files names on a command line can stand for.
    pub(crate) fn file_rules(&self) -> Rules {
        self.file_rules_of("wildignore")
    }
    /// The same where another option has the patterns.
    pub(crate) fn file_rules_of(&self, option: &str) -> Rules {
        let parts = |name| {
            let parts = self.value(name).split(|&b| b == b',');
            parts.filter(|part| !part.is_empty()).map(<[u8]>::to_vec)
        };
        Rules {
            ignored: parts(option).collect(),
            any_case: self.flag("wildignorecase"),
            last: parts("suffixes").collect(),
        }
    }
    /// The files in a folder whose names start with some text, in order.
    pub fn files_in(&self, folder: &[u8], start: &[u8]) -> Vec<Vec<u8>> {
        self.file_rules().names_in(folder, start)
    }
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
        let special;
        let name = match sign {
            b'%' => &self.name[..],
            b'<' => {
                let (text, changes) = self.special(rest)?;
                if !changes {
                    return Ok((text, false));
                }
                special = text;
                &special
            }
            // Vim's reference manual, :_#<: a file that has marks from another session.
            _ if matches!(rest, [b'<', b'0'..=b'9', ..]) => {
                let count = rest[1..].iter().take_while(|b| b.is_ascii_digit()).count();
                let number = std::str::from_utf8(&rest[1..=count]).ok();
                let number: usize = number.and_then(|n| n.parse().ok()).unwrap_or(0);
                *rest = &rest[1 + count..];
                let at = number.checked_sub(1);
                at.and_then(|at| self.old_files().nth(at))
                    .unwrap_or_default()
            }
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
        let name = name.to_vec();
        if let Some(after) = rest.strip_prefix(b"<") {
            *rest = after;
            return Ok((without_ending(&name).to_vec(), false));
        }
        self.changed(name, rest)
    }

    /// A name with the changes that follow it, which start with colons.
    pub(crate) fn changed(&self, mut name: Vec<u8>, rest: &mut &[u8]) -> Result<(Vec<u8>, bool)> {
        let mut whole = name.clone();
        let (mut endings, mut turn, mut cut) = (0, 0, false);
        while let [b':', kind, ..] = rest {
            // Vim's reference manual, filename-modifiers, has their order. Measured: one that
            // comes too late ends them, and after a :s they start again.
            let own = match kind {
                b'p' | b'~' | b'.' | b'h' => 0,
                b't' => 1,
                b'r' | b'e' => 2,
                _ => turn,
            };
            if own < turn {
                break;
            }
            turn = if matches!(kind, b's' | b'g') { 0 } else { own };
            name = match kind {
                b'p' => complete(&name),
                b'h' => {
                    cut = true;
                    folder_of(&name).to_vec()
                }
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
                    Some(home) if name == home.as_bytes() && !home.is_empty() => b"~".to_vec(),
                    Some(home) if !cut && !name.starts_with(b"~") && !name.starts_with(b"/") => {
                        let whole = without_slash(complete(&name));
                        match under(&whole, home.as_bytes(), b"~/") {
                            _ if whole == home.as_bytes() => b"~".to_vec(),
                            changed if changed != whole => changed,
                            _ => name,
                        }
                    }
                    Some(home) => under(&name, home.as_bytes(), b"~/"),
                    None => name,
                },
                b'.' => match std::env::current_dir() {
                    Ok(here) => {
                        let here = here.as_os_str().as_bytes();
                        let whole = match name.starts_with(b"/") {
                            true => name.clone(),
                            false => without_slash(complete(&name)),
                        };
                        match under(&whole, here, b"") {
                            changed if changed != whole => changed,
                            _ => name,
                        }
                    }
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
                    name = Made::for_text(replacement).replace_in(&pattern, &name, global)?;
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

/// A whole name with ~ for the home folder that it is in.
pub fn from_home(name: Vec<u8>) -> Vec<u8> {
    let home = std::env::var_os("HOME").unwrap_or_default();
    let home = home.as_bytes();
    match name.strip_prefix(home) {
        Some(rest) if home.len() > 1 && (rest.is_empty() || rest[0] == b'/') => {
            [b"~", rest].concat()
        }
        _ => name,
    }
}
/// The same without the slash at its end.
fn without_slash(mut whole: Vec<u8>) -> Vec<u8> {
    if whole.len() > 1 && whole.ends_with(b"/") {
        whole.pop();
    }
    whole
}
/// The whole name of a file, for :p. Measured: a folder in front of a name that is no whole one
/// is there as it really is, and so is one with ".." in it.
fn complete(name: &[u8]) -> Vec<u8> {
    let name = match name {
        b"~" => under_home(b""),
        [b'~', b'/', rest @ ..] => under_home(rest),
        name => name.to_vec(),
    };
    if name.is_empty() {
        return complete(b".");
    }
    let mut parts = name.split(|&b| b == b'/');
    let up = parts.any(|part| matches!(part, b".." | b"."));
    if is_address(&name) || name.starts_with(b"/") && !up || !up && !name.contains(&b'/') {
        let mut whole = match name.starts_with(b"/") {
            true => name,
            false => absolute(&name),
        };
        if !whole.ends_with(b"/") && Path::new(OsStr::from_bytes(&whole)).is_dir() {
            whole.push(b'/');
        }
        return whole;
    }
    let at = match name.ends_with(b"/..")
        || name.ends_with(b"/.")
        || name[0] == b'.' && up && !name.contains(&b'/')
    {
        true => name.len(),
        false => name.iter().rposition(|&b| b == b'/').map_or(0, |at| at + 1),
    };
    let (folder, last) = name.split_at(at);
    match std::fs::canonicalize(OsStr::from_bytes(folder)) {
        Ok(folder) => {
            let mut whole = folder.into_os_string().as_bytes().to_vec();
            if !whole.ends_with(b"/") {
                whole.push(b'/');
            }
            whole.extend_from_slice(last);
            if !last.is_empty() && Path::new(OsStr::from_bytes(&whole)).is_dir() {
                whole.push(b'/');
            }
            whole
        }
        // Measured: behind the current folder the name stays as it is.
        Err(_) if name.starts_with(b"/") => name,
        Err(_) => match std::env::current_dir() {
            Ok(here) => [here.as_os_str().as_bytes(), b"/", &name[..]].concat(),
            Err(_) => name,
        },
    }
}
pub fn absolute(name: &[u8]) -> Vec<u8> {
    if is_address(name) {
        return name.to_vec();
    }
    let path = std::path::absolute(OsStr::from_bytes(name));
    let path = path.map(|path| path.into_os_string().as_bytes().to_vec());
    let mut path = path.unwrap_or_else(|_| name.to_vec());
    if !path.ends_with(b"/") && Path::new(OsStr::from_bytes(&path)).is_dir() {
        path.push(b'/');
    }
    path
}

/// Whether a name is an address with letters and :// in front, and no path of a file.
pub(crate) fn is_address(name: &[u8]) -> bool {
    let word = name.iter().take_while(|b| b.is_ascii_alphabetic()).count();
    word > 0 && name[word..].starts_with(b"://")
}

/// A name in the user's folder.
fn under_home(rest: &[u8]) -> Vec<u8> {
    let home = std::env::var_os("HOME").unwrap_or_default();
    [home.as_bytes(), b"/", rest].concat()
}
/// A name with another start, if it is in a folder.
pub(crate) fn under(name: &[u8], folder: &[u8], start: &[u8]) -> Vec<u8> {
    let inside = name.strip_prefix(folder);
    match inside.and_then(|rest| rest.strip_prefix(b"/")) {
        Some(rest) if !folder.is_empty() => [start, rest].concat(),
        _ => name.to_vec(),
    }
}
