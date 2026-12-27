//! Paths of the server, and the patterns that name them.
use crate::{say, shown, stop, Result, Server};
use bu_collate::Collation;
use bu_glob::{is_active, Paths, Pattern, Rules, Text};
use bu_ssh::sftp::{Attributes, Entry, Error, MISSING};
use std::{path::PathBuf, rc::Rc};

/// A path below a folder, or the path itself if it is absolute.
pub fn join(folder: &[u8], path: &[u8]) -> Vec<u8> {
    match (folder, path.first()) {
        (_, Some(b'/')) | (b"", _) => path.to_vec(),
        (folder, _) if folder.ends_with(b"/") => [folder, path].concat(),
        _ => [folder, b"/", path].concat(),
    }
}
/// The last name of a path, without slashes behind it.
pub fn base(path: &[u8]) -> &[u8] {
    let end = path.iter().rposition(|b| *b != b'/').map_or(0, |at| at + 1);
    let start = path[..end].iter().rposition(|b| *b == b'/');
    match &path[start.map_or(0, |at| at + 1)..end] {
        [] if path.is_empty() => b".",
        [] => b"/",
        name => name,
    }
}
/// The name that a copy gets in the folder of the target. A path that ends with a folder's name
/// for itself or for the one above it has none, and what is in it goes to the target itself: with
/// that name it could leave the folder.
pub fn inner(path: &[u8]) -> Option<&[u8]> {
    Some(base(path)).filter(|name| is_name(name))
}
/// Whether an entry that a server names is a name, and not a way to another folder.
pub fn is_name(name: &[u8]) -> bool {
    !(matches!(name, b"" | b"." | b"..") || name.contains(&b'/') || name.contains(&0))
}
fn rules() -> Rules {
    Rules {
        charset: bu_glob::Charset::Utf8,
        ..Rules::default()
    }
}
fn collation() -> Rc<Collation> {
    Rc::new(Collation::default())
}
/// A pattern for one name.
pub fn one(text: &Text) -> Pattern {
    Pattern::new(text, rules(), &collation)
}
/// The files of this computer that a pattern names.
pub fn here(pattern: &Text) -> Vec<PathBuf> {
    let how = Paths {
        rules: rules(),
        ..Paths::default()
    };
    let found = braces(pattern).into_iter();
    let found = found.flat_map(|pattern| bu_glob::glob(&pattern, &how, &collation));
    found
        .map(|path| PathBuf::from(bu_sys::os_str(&path)))
        .collect()
}
/// The patterns that braces in one stand for. If they are too many, the braces are only letters.
fn braces(pattern: &Text) -> Vec<Text> {
    pattern
        .braces(10_000)
        .unwrap_or_else(|| vec![pattern.clone()])
}
/// What is known of a file, or nothing if there is none.
pub fn known(server: &mut Server, path: &[u8], follow: bool) -> Result<Option<Attributes>> {
    match server.stat(path, follow) {
        Ok(known) => Ok(Some(known)),
        Err(Error::Status(_)) => Ok(None),
        Err(Error::Ssh(error)) => Err(error.into()),
    }
}
pub fn is_folder(server: &mut Server, path: &[u8]) -> Result<bool> {
    Ok(known(server, path, true)?.is_some_and(|known| known.is_dir()))
}
/// How a server has to call a folder.
fn named(path: &[u8]) -> &[u8] {
    if path.is_empty() {
        return b".";
    }
    path
}
/// The most that the entries of a folder can take in memory: a server can name more and more.
const MOST: usize = 512 << 20;
/// The entries of a folder, or why there are none.
pub fn entries(
    server: &mut Server,
    path: &[u8],
) -> Result<std::result::Result<Vec<Entry>, &'static str>> {
    let handle = match server.open_dir(named(path)) {
        Ok(handle) => handle,
        Err(error) => return Ok(Err(crate::why(error)?)),
    };
    let mut all = Vec::new();
    let mut size = 0;
    let result = loop {
        if stop::interrupted() {
            break Err("interrupted");
        }
        match server.entries(&handle) {
            Ok(some) if some.is_empty() => break Ok(()),
            Ok(some) => {
                let sizes = some
                    .iter()
                    .map(|one| size_of::<Entry>() + one.name.len() + one.long.len());
                size += sizes.sum::<usize>();
                if size > MOST {
                    break Err("the folder has too many files");
                }
                all.extend(some);
            }
            Err(error) => break Err(crate::why(error)?),
        }
    };
    if let Err(Error::Ssh(error)) = server.close(handle) {
        return Err(error.into());
    }
    Ok(result.map(|()| all))
}
/// The files of the server that a pattern names, whose braces stand for several.
pub fn chosen(server: &mut Server, folder: &[u8], pattern: &Text) -> Result<(Vec<Vec<u8>>, bool)> {
    let (mut found, mut whole) = (Vec::new(), true);
    for pattern in braces(pattern) {
        let (more, all) = find(server, folder, &pattern)?;
        found.extend(more);
        whole &= all;
    }
    Ok((found, whole))
}
/// The files of the server that a pattern below a folder names, sorted by their bytes. False says
/// that there can be more, because a folder could not be read, and that this has been told.
pub fn find(server: &mut Server, folder: &[u8], pattern: &Text) -> Result<(Vec<Vec<u8>>, bool)> {
    let start = match pattern.bytes().first() {
        Some(b'/') => Vec::new(),
        _ => folder.to_vec(),
    };
    // Paths, and the place in the pattern that each has reached.
    let mut open = vec![(start, 0)];
    let mut found = Vec::new();
    let mut whole = true;
    while let Some((path, at)) = open.pop() {
        if stop::interrupted() {
            return Ok((found, false));
        }
        let bytes = pattern.bytes();
        let part = |from: usize| {
            let end = bytes[from..].iter().position(|b| *b == b'/');
            end.map_or(bytes.len(), |end| from + end)
        };
        // Go as far as the names are plain ones.
        let mut to = at;
        let magic = loop {
            let end = part(to);
            if is_active(&bytes[to..end], &pattern.flags()[to..end], false) {
                break Some(to..end);
            }
            if end == bytes.len() {
                break None;
            }
            to = end + 1;
        };
        let Some(magic) = magic else {
            let path = match at {
                0 => join(&path, bytes),
                _ => [&path[..], &bytes[at..]].concat(),
            };
            match server.stat(&path, false) {
                Ok(_) => found.push(path),
                Err(Error::Status(MISSING)) => {}
                // Whoever uses the path learns why.
                Err(Error::Status(_)) if at == 0 => found.push(path),
                Err(error) => {
                    let why = crate::why(error)?;
                    say(&format!("remote stat(\"{}\"): {why}", shown(&path)));
                    whole = false;
                }
            }
            continue;
        };
        let path = match at {
            0 => join(&path, &bytes[..magic.start]),
            _ => [&path[..], &bytes[at..magic.start]].concat(),
        };
        let own = one(&pattern.range(magic.clone()));
        let hidden = bytes[magic.start] == b'.';
        let entries = match entries(server, &path)? {
            Ok(entries) => entries,
            Err(why) => {
                // A file, or nothing at all, has no names to miss.
                let folder = match server.stat(named(&path), true) {
                    Ok(known) => known.mode.is_none() || known.is_dir(),
                    Err(Error::Status(code)) => code != MISSING,
                    Err(Error::Ssh(error)) => return Err(error.into()),
                };
                if folder {
                    say(&format!("remote readdir(\"{}\"): {why}", shown(&path)));
                    whole = false;
                }
                continue;
            }
        };
        let last = magic.end == bytes.len();
        for entry in entries {
            let fits = is_name(&entry.name) && own.matches(&entry.name);
            if !fits || (entry.name.starts_with(b".") && !hidden) {
                continue;
            }
            let path = join(&path, &entry.name);
            let known = entry.attributes;
            if last {
                found.push(path);
            } else if known.mode.is_none() || known.is_dir() || known.is_link() {
                open.push((path, magic.end));
            }
        }
    }
    found.sort_unstable();
    Ok((found, whole))
}

#[test]
fn the_last_name_of_a_path() {
    for (path, name) in [
        ("a/b", "b"),
        ("a/b//", "b"),
        ("b", "b"),
        ("/", "/"),
        ("", "."),
        ("a/..", ".."),
    ] {
        assert_eq!(base(path.as_bytes()), name.as_bytes(), "{path}");
    }
    for (path, name) in [
        ("a/b/", Some("b")),
        ("a/.", None),
        ("a/..", None),
        ("/", None),
        ("", None),
    ] {
        assert_eq!(inner(path.as_bytes()), name.map(str::as_bytes), "{path}");
    }
    assert_eq!(join(b"/a", b"b"), b"/a/b");
    assert_eq!(join(b"/", b"b"), b"/b");
    assert_eq!(join(b"/a", b"/b"), b"/b");
    assert!(is_name(b"a b") && !is_name(b"a/b") && !is_name(b"..") && !is_name(b""));
}
