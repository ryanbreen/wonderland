//! The names that a client gives: a tilde for a home, and for lists the
//! patterns of csh(1). No shell is started.
use bu_accounts::parse;
use bu_sys::accounts::database::{self, Table};
use std::{
    ffi::OsStr,
    fs::{self, File},
    io::{self, Read},
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};

/// Where a session is, for the names of files, users, and groups.
#[derive(Clone)]
pub(crate) struct Place {
    pub home: PathBuf,
    /// The session's root is not the system's.
    pub confined: bool,
}

impl Place {
    /// The name of a user or a group.
    pub fn name_of(&self, table: Table, id: u32) -> Option<Vec<u8>> {
        if !self.confined {
            return table.name_of(id);
        }
        match table {
            Table::Users => confined("/etc/passwd", |line| {
                let row = parse::Passwd::public(line).filter(|row| row.uid == id)?;
                Some(row.fields[0].to_vec())
            }),
            Table::Groups => confined("/etc/group", |line| {
                let row = parse::Group::parse(line).filter(|row| row.gid == id)?;
                Some(row.fields[0].to_vec())
            }),
        }
    }

    fn home_of(&self, user: &[u8]) -> Option<Vec<u8>> {
        if !self.confined {
            return database::user(user).map(|user| user.home);
        }
        confined("/etc/passwd", |line| {
            let row = parse::Passwd::public(line).filter(|row| row.fields[0] == user)?;
            Some(row.fields[5].to_vec())
        })
    }
}

/// The first line that `pick` takes of an account file below the session's root.
/// As in the original, a line can start with spaces, and one with a `#` is a comment.
/// Nothing in such a session asks the C library for a name. The files of that
/// root can be the client's, and some C libraries load the libraries that
/// /etc/nsswitch.conf names there, and so run the client's code.
fn confined<T>(file: &str, pick: impl FnMut(&[u8]) -> Option<T>) -> Option<T> {
    /// The client can make the file as long as it likes.
    const MOST: u64 = 1 << 20;
    let mut text = Vec::new();
    File::open(file)
        .ok()?
        .take(MOST)
        .read_to_end(&mut text)
        .ok()?;
    text.split(|&b| b == b'\n')
        .map(<[u8]>::trim_ascii_start)
        .filter(|line| !line.starts_with(b"#"))
        .find_map(pick)
}

/// What the patterns of one command can still cost. One directory is read for
/// nothing, however many files it has, as in a list of it without a pattern.
pub(crate) struct Budget {
    /// Alternatives in braces, and directories on the way.
    ways: usize,
    files: usize,
    /// Names that a pattern is compared with, and files whose kind is looked up.
    looks: usize,
    begun: bool,
}
impl Default for Budget {
    fn default() -> Self {
        Self {
            ways: 4096,
            files: 20_000,
            looks: 1_000_000,
            begun: false,
        }
    }
}
impl Budget {
    fn way(&mut self) -> io::Result<()> {
        charge(&mut self.ways, "Too many alternatives")
    }
    pub fn file(&mut self) -> io::Result<()> {
        charge(&mut self.files, "Too many files")
    }
    pub fn look(&mut self) -> io::Result<()> {
        charge(&mut self.looks, "Too many files")
    }
    /// Whether the directory that is read now is the first one.
    pub fn first(&mut self) -> bool {
        !std::mem::replace(&mut self.begun, true)
    }
}
fn charge(left: &mut usize, error: &'static str) -> io::Result<()> {
    *left = left.checked_sub(1).ok_or_else(|| io::Error::other(error))?;
    Ok(())
}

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
pub(crate) fn untilde(name: &[u8], place: &Place) -> Vec<u8> {
    let Some(rest) = name.strip_prefix(b"~") else {
        return name.to_vec();
    };
    if exists(path(name)).unwrap_or(false) {
        return name.to_vec();
    }
    let end = rest.iter().position(|&b| b == b'/').unwrap_or(rest.len());
    let (user, tail) = rest.split_at(end);
    let home = if user.is_empty() {
        Some(place.home.as_os_str().as_bytes().to_vec())
    } else {
        place.home_of(user)
    };
    match home {
        Some(home) if home == b"/" && !tail.is_empty() => tail.to_vec(),
        Some(home) => [&home, tail].concat(),
        None => name.to_vec(),
    }
}

/// The files that a pattern names, in order. One that names none stands for itself.
pub(crate) fn expand(
    pattern: &[u8],
    place: &Place,
    budget: &mut Budget,
) -> io::Result<Vec<Vec<u8>>> {
    let mut found = Vec::new();
    let mut pending = vec![pattern.to_vec()];
    while let Some(name) = pending.pop() {
        if exists(path(&name)).unwrap_or(false) {
            found.push(name);
            continue;
        }
        if let Some((start, alternatives, end)) = braces(&name) {
            for alternative in alternatives.into_iter().rev() {
                budget.way()?;
                pending.push([&name[..start], alternative, &name[end + 1..]].concat());
            }
            continue;
        }
        let name = untilde(&name, place);
        let before = found.len();
        if name.iter().any(|b| b"*?[".contains(b)) {
            matches(&name, budget, &mut found)?;
            found[before..].sort_unstable();
        } else if exists(path(&name)).unwrap_or(false) {
            found.push(name);
        }
    }
    if found.is_empty() {
        found.push(untilde(pattern, place));
    }
    Ok(found)
}

fn matches(name: &[u8], budget: &mut Budget, found: &mut Vec<Vec<u8>>) -> io::Result<()> {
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
            let mut visit = |child: PathBuf, budget: &mut Budget, free: bool| -> io::Result<()> {
                if last {
                    if !free {
                        budget.file()?;
                    }
                    found.push(child.into_os_string().into_encoded_bytes());
                } else if child.is_dir() {
                    budget.way()?;
                    next.push(child);
                }
                Ok(())
            };
            if !part.iter().any(|b| b"*?[".contains(b)) {
                let child = parent.join(pattern);
                if exists(&child).unwrap_or(false) {
                    visit(child, budget, false)?;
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
            let free = budget.first();
            for entry in entries {
                let base = entry?.file_name();
                if !free {
                    budget.look()?;
                }
                let hidden = base.as_bytes().starts_with(b".") && !part.starts_with(b".");
                if !hidden && bu_walk::matches(pattern, &base) {
                    visit(parent.join(base), budget, free)?;
                }
            }
        }
        parents = next;
    }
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
