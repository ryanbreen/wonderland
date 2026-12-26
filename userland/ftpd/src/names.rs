//! The names that a client gives: a tilde for a home, and for lists the
//! patterns of csh(1). No shell is started.
use std::{
    ffi::OsStr,
    fs, io,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};

pub(crate) fn path(name: &[u8]) -> &Path {
    Path::new(OsStr::from_bytes(name))
}

/// Whether there is something of this name, be it a link that leads nowhere.
pub(crate) fn exists(file: &Path) -> io::Result<bool> {
    use io::ErrorKind::{InvalidFilename, NotADirectory, NotFound};
    match fs::symlink_metadata(file) {
        Ok(_) => Ok(true),
        // A list in braces can be longer than any name.
        Err(e) if matches!(e.kind(), NotFound | NotADirectory | InvalidFilename) => Ok(false),
        Err(e) => Err(e),
    }
}

/// A name with its leading `~` or `~USER` replaced, unless a file has the name as it is.
pub(crate) fn untilde(name: &[u8], home: &Path) -> Vec<u8> {
    let Some(rest) = name.strip_prefix(b"~") else {
        return name.to_vec();
    };
    if exists(path(name)).unwrap_or(false) {
        return name.to_vec();
    }
    let end = rest.iter().position(|&b| b == b'/').unwrap_or(rest.len());
    let (user, tail) = rest.split_at(end);
    let home = if user.is_empty() {
        Some(home.as_os_str().as_bytes().to_vec())
    } else {
        bu_sys::accounts::database::user(user).map(|user| user.home)
    };
    match home {
        Some(home) if home == b"/" && !tail.is_empty() => tail.to_vec(),
        Some(home) => [&home, tail].concat(),
        None => name.to_vec(),
    }
}

/// The files that a pattern names, in order. One that names none stands for itself.
/// `most` limits the alternatives in braces and the directories on the way.
pub(crate) fn expand(pattern: &[u8], home: &Path, most: usize) -> io::Result<Vec<Vec<u8>>> {
    let mut budget = most;
    let mut found = Vec::new();
    let mut pending = vec![pattern.to_vec()];
    while let Some(name) = pending.pop() {
        if exists(path(&name)).unwrap_or(false) {
            found.push(name);
            continue;
        }
        if let Some((start, alternatives, end)) = braces(&name) {
            for alternative in alternatives.into_iter().rev() {
                charge(&mut budget)?;
                pending.push([&name[..start], alternative, &name[end + 1..]].concat());
            }
            continue;
        }
        let name = untilde(&name, home);
        let before = found.len();
        if name.iter().any(|b| b"*?[".contains(b)) {
            matches(&name, &mut budget, &mut found)?;
            found[before..].sort_unstable();
        } else if exists(path(&name)).unwrap_or(false) {
            found.push(name);
        }
    }
    if found.is_empty() {
        found.push(untilde(pattern, home));
    }
    Ok(found)
}

fn matches(name: &[u8], budget: &mut usize, found: &mut Vec<Vec<u8>>) -> io::Result<()> {
    let root = if name.starts_with(b"/") { "/" } else { "" };
    let mut parents = vec![PathBuf::from(root)];
    let mut parts = name
        .split(|&b| b == b'/')
        .filter(|part| !part.is_empty())
        .peekable();
    while let Some(part) = parts.next() {
        let last = parts.peek().is_none();
        let pattern = OsStr::from_bytes(part);
        let mut next = Vec::new();
        for parent in parents {
            let mut visit = |child: PathBuf| -> io::Result<()> {
                if last {
                    found.push(child.into_os_string().into_encoded_bytes());
                } else if child.is_dir() {
                    charge(budget)?;
                    next.push(child);
                }
                Ok(())
            };
            if !part.iter().any(|b| b"*?[".contains(b)) {
                let child = parent.join(pattern);
                if exists(&child).unwrap_or(false) {
                    visit(child)?;
                }
                continue;
            }
            let directory = if parent.as_os_str().is_empty() {
                Path::new(".")
            } else {
                &parent
            };
            // A directory that cannot be read has no match.
            let Ok(entries) = fs::read_dir(directory) else {
                continue;
            };
            for entry in entries {
                let base = entry?.file_name();
                let hidden = base.as_bytes().starts_with(b".") && !part.starts_with(b".");
                if !hidden && bu_walk::matches(pattern, &base) {
                    visit(parent.join(base))?;
                }
            }
        }
        parents = next;
    }
    Ok(())
}

fn charge(budget: &mut usize) -> io::Result<()> {
    *budget = budget
        .checked_sub(1)
        .ok_or_else(|| io::Error::other("Too many alternatives"))?;
    Ok(())
}

/// The first braces that are not inside others, with what is between their commas.
/// An empty pair stands for itself, as in csh(1).
fn braces(name: &[u8]) -> Option<(usize, Vec<&[u8]>, usize)> {
    let mut open = Vec::new();
    let mut found: Option<(usize, usize)> = None;
    for (i, b) in name.iter().enumerate() {
        if *b == b'{' {
            open.push(i);
        } else if let (b'}', Some(start)) = (b, open.pop_if(|_| *b == b'}')) {
            if i > start + 1 && found.is_none_or(|(first, _)| start < first) {
                found = Some((start, i));
            }
        }
    }
    let (start, end) = found?;
    let mut depth = 0;
    let parts = name[start + 1..end].split(|b| {
        match b {
            b'{' => depth += 1,
            b'}' => depth -= 1,
            _ => (),
        }
        *b == b',' && depth == 0
    });
    Some((start, parts.collect(), end))
}

#[test]
fn braces_split_from_the_outside() {
    let parts = |name: &'static str| {
        braces(name.as_bytes()).map(|(start, parts, end)| (start, parts.join(&b'|'), end))
    };
    assert_eq!(parts("x{a,{b,c}}y"), Some((1, b"a|{b,c}".to_vec(), 9)));
    assert_eq!(parts("{x{a}{},b"), Some((2, b"a".to_vec(), 4)));
    assert_eq!(parts("{}"), None);
    assert_eq!(parts("}a{"), None);
}
