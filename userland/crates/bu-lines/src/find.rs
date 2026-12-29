//! Where a name in a text leads: the folders of the option path, and the files with tags.
//! Vim's reference manual, gf, path, and tags-option.
use super::{names::matches, recovery::same, Editor, Result};
use std::{ffi::OsStr, fs, os::unix::ffi::OsStrExt, path::Path};

/// The folder of a file, with a slash, or nothing for the current one.
pub(crate) fn folder(file: &[u8]) -> &[u8] {
    let own = file.iter().rposition(|&b| b == b'/');
    &file[..own.map_or(0, |at| at + 1)]
}

/// Whether ".." after a folder leads to the folder that has its name. After a link it can
/// lead elsewhere, and after a name that is not there it leads nowhere.
fn leads_back(folder: &[u8]) -> bool {
    let folder = Path::new(OsStr::from_bytes(folder));
    let above = match folder.parent() {
        Some(above) if above != Path::new("") => above,
        _ => Path::new("."),
    };
    matches!(
        (fs::metadata(folder.join("..")), fs::metadata(above)),
        (Ok(a), Ok(b)) if same(&a, &b)
    )
}

/// A name without the parts that lead nowhere: "./", and a folder with ".." after it.
pub(crate) fn plain(name: &[u8]) -> Vec<u8> {
    let mut parts: Vec<&[u8]> = Vec::new();
    for part in name.split(|&b| b == b'/') {
        match part {
            b"." => {}
            b"" if !parts.is_empty() => {}
            b".."
                if parts
                    .last()
                    .is_some_and(|last| !matches!(*last, b"" | b".."))
                    && leads_back(&parts.join(&b'/')) =>
            {
                parts.pop();
            }
            _ => parts.push(part),
        }
    }
    parts.join(&b'/')
}

/// The files that the option tags names: "./" stands for the folder of a file, and with a ;
/// at the end the folders above count too.
pub(crate) fn tag_files(option: &[u8], file: &[u8]) -> Vec<Vec<u8>> {
    let mut found = Vec::new();
    for part in option.split(|b| b",".contains(b) || b.is_ascii_whitespace()) {
        let (part, up) = match part.iter().position(|&b| b == b';') {
            Some(at) => (&part[..at], true),
            None => (part, false),
        };
        if part.is_empty() {
            continue;
        }
        let (start, name) = match part.strip_prefix(b"./") {
            Some(name) => (folder(file), name),
            None => (&b""[..], part),
        };
        if !up || name.starts_with(b"/") {
            found.push([start, name].concat());
            continue;
        }
        let path = Path::new(OsStr::from_bytes(match start {
            b"" => b".",
            start => start,
        }));
        let Ok(full) = path.canonicalize() else {
            continue;
        };
        let near = [start, name].concat();
        for (at, above) in full.ancestors().enumerate() {
            let there = above.join(OsStr::from_bytes(name));
            if there.is_file() {
                found.push(match at {
                    0 => near.clone(),
                    _ => from_here(there.as_os_str().as_bytes()),
                });
            }
        }
    }
    found
}

/// The folders that a part of path with a star stands for: Vim's reference manual,
/// file-searching. "**" is any folders below one, up to 30 of them deep or as many as a number
/// after it says, and "*" is a part of one name.
fn below(pattern: &[u8]) -> Vec<Vec<u8>> {
    let inner = |folder: &[u8]| {
        let own = if folder.is_empty() { b"." } else { folder };
        let found = fs::read_dir(OsStr::from_bytes(own)).into_iter().flatten();
        let folders = found.flatten().filter(|entry| {
            // A link could lead back to where it is.
            entry.file_type().is_ok_and(|kind| kind.is_dir()) && !super::interrupted()
        });
        let mut names: Vec<Vec<u8>> = folders
            .map(|entry| entry.file_name().as_bytes().to_vec())
            .collect();
        names.sort_unstable();
        names
    };
    let mut all = vec![Vec::new()];
    for part in pattern.split_inclusive(|&b| b == b'/') {
        let name = part.strip_suffix(b"/").unwrap_or(part);
        if let Some(depth) = name.strip_prefix(b"**") {
            let depth = std::str::from_utf8(depth).ok();
            let depth = depth.and_then(|depth| depth.parse().ok()).unwrap_or(30);
            let mut level = all.clone();
            for _ in 0..depth {
                let under = |folder: &Vec<u8>| {
                    let names = inner(folder).into_iter();
                    let whole = names.map(|name| [folder, &name[..], b"/"].concat());
                    whole.collect::<Vec<_>>()
                };
                level = level.iter().flat_map(under).collect();
                if level.is_empty() {
                    break;
                }
                all.extend(level.iter().cloned());
            }
        } else if name.contains(&b'*') {
            let every: Vec<_> = (0..name.len()).collect();
            let fitting = |folder: &Vec<u8>| {
                let names = inner(folder).into_iter();
                let names = names.filter(|found| matches(name, &every, found));
                let whole = names.map(|name| [folder, &name[..], b"/"].concat());
                whole.collect::<Vec<_>>()
            };
            all = all.iter().flat_map(fitting).collect();
        } else {
            all.iter_mut().for_each(|folder| folder.extend(part));
        }
    }
    all
}

/// A full name as it is from the current folder, if it is below that.
fn from_here(name: &[u8]) -> Vec<u8> {
    let here = std::env::current_dir().and_then(|here| here.canonicalize());
    let below = here.ok().and_then(|here| {
        let rest = Path::new(OsStr::from_bytes(name)).strip_prefix(here);
        rest.ok().map(|rest| rest.as_os_str().as_bytes().to_vec())
    });
    below.unwrap_or_else(|| name.to_vec())
}

impl Editor {
    /// The same for a name that can lack one of the ends that suffixesadd has.
    pub fn found_with_endings(&self, name: &[u8]) -> Result<Vec<Vec<u8>>> {
        let mut found = self.found_in_path(name)?;
        for end in super::settings::items(self.value("suffixesadd")) {
            if !end.is_empty() {
                found.extend(self.found_in_path(&[name, &end].concat())?);
            }
        }
        Ok(found)
    }

    /// The files that a name leads to through the option path.
    pub fn found_in_path(&self, name: &[u8]) -> Result<Vec<Vec<u8>>> {
        let pattern = self.pattern_of(&Self::escaped_but_home(name))?;
        let name = pattern.text;
        let exists = |name: &[u8]| Path::new(OsStr::from_bytes(name)).exists();
        let near = [&b"/"[..], b"./", b"../"];
        if name.starts_with(near[0]) {
            return Ok(Some(name).filter(|name| exists(name)).into_iter().collect());
        }
        let mut found: Vec<Vec<u8>> = Vec::new();
        for start in self.path_folders(&self.name) {
            // A name with a dot in front counts from this file or from the current folder.
            let far = !start.is_empty() && start != folder(&self.name);
            if far && near.iter().any(|near| name.starts_with(near)) {
                continue;
            }
            let path = plain(&[&start[..], &name].concat());
            if exists(&path) && !found.contains(&path) {
                found.push(path);
            }
        }
        Ok(found)
    }

    /// The files or folders with a name in some folders: Vim's reference manual, finddir(). A
    /// folder with a semicolon after it is followed by those above it.
    pub(crate) fn find_named(&self, name: &[u8], path: &[u8], folders: bool) -> Vec<Vec<u8>> {
        let mut found: Vec<Vec<u8>> = Vec::new();
        let mut try_one = |full: Vec<u8>| {
            let there = Path::new(OsStr::from_bytes(&full));
            if there.is_dir() == folders && there.exists() && !found.contains(&full) {
                found.push(full);
            }
        };
        if name.starts_with(b"/") {
            try_one(name.to_vec());
            return found;
        }
        for part in path.split(|&b| b == b',') {
            let (part, up) = match part.iter().position(|&b| b == b';') {
                Some(at) => (&part[..at], true),
                None => (part, false),
            };
            let part = match part {
                b"." => folder(&self.name).to_vec(),
                part => [part.strip_prefix(b"./").unwrap_or(part), b"/"].concat(),
            };
            let part = if part == b"/" && !path.starts_with(b"/") {
                Vec::new()
            } else {
                part
            };
            let starts = if part.contains(&b'*') {
                below(&part)
            } else {
                vec![part]
            };
            for start in starts {
                try_one(plain(&[&start[..], name].concat()));
                let near = if start.is_empty() { b"." } else { &start[..] };
                let Some(full) = Path::new(OsStr::from_bytes(near))
                    .canonicalize()
                    .ok()
                    .filter(|_| up)
                else {
                    continue;
                };
                for above in full.ancestors().skip(1) {
                    try_one(
                        above
                            .join(OsStr::from_bytes(name))
                            .as_os_str()
                            .as_bytes()
                            .to_vec(),
                    );
                }
            }
        }
        found
    }

    /// The folders of the option path, each with a slash at its end.
    pub(crate) fn path_folders(&self, file: &[u8]) -> Vec<Vec<u8>> {
        let parts = self.value("path").split(|&b| b == b',');
        let folders = parts.flat_map(|part| match part {
            b"" => vec![Vec::new()],
            b"." => vec![folder(file).to_vec()],
            _ => {
                let part = match part.strip_prefix(b"./") {
                    Some(rest) => [folder(file), rest].concat(),
                    None => part.to_vec(),
                };
                let part = match part.ends_with(b"/") {
                    true => part,
                    false => [&part[..], b"/"].concat(),
                };
                match part.contains(&b'*') {
                    true => below(&part),
                    false => vec![part],
                }
            }
        });
        folders.collect()
    }

    /// A name with what a command line would change protected, but for the ~ and the $ at its
    /// start.
    fn escaped_but_home(name: &[u8]) -> Vec<u8> {
        match name {
            [b'~' | b'$', rest @ ..] => [&name[..1], &Self::escaped(rest)].concat(),
            _ => Self::escaped(name),
        }
    }
}
