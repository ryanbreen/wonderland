//! What is in the file system: lists of names that are kept, times, and names from patterns.
use crate::text::{split_directory, Map, Set, Str};
use bu_bytes::Charset;
use bu_glob::Pattern;
use std::{
    ffi::OsStr,
    fs::{self, Metadata},
    io,
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

/// A time in nanoseconds since 1970.
pub type Time = i64;

/// A change this short before a list was read may have come after it with the same time.
const TICK: Time = 20_000_000;
/// The same where the file system seems to keep whole seconds, or every other one.
const LONG_TICK: Time = 2_000_000_000;

pub fn path(name: &[u8]) -> &Path {
    Path::new(OsStr::from_bytes(name))
}

pub fn now() -> Time {
    let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
    Time::try_from(since.as_nanos()).unwrap_or(Time::MAX)
}

fn time_of(data: &Metadata) -> Time {
    data.mtime().saturating_mul(1_000_000_000).saturating_add(data.mtime_nsec())
}

/// The time of the last change of a file, or nothing if it is not there. With `links`, a symbolic
/// link counts with its own time where that is later.
pub fn changed(name: &[u8], links: bool) -> io::Result<Option<Time>> {
    let missing = |error: io::Error| match error.kind() {
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => Ok(None),
        _ => Err(error),
    };
    let found = match fs::metadata(path(name)) {
        Ok(data) => Some(time_of(&data)),
        Err(error) => missing(error)?,
    };
    if !links {
        return Ok(found);
    }
    let own = match fs::symlink_metadata(path(name)) {
        Ok(data) if data.is_symlink() => Some(time_of(&data)),
        Ok(_) => None,
        Err(error) => missing(error)?,
    };
    Ok(found.max(own))
}

/// Who made a file that is to go.
pub enum Maker<'a> {
    /// This very process: a file for the output of a job, a fifo, a mutex, or what came from
    /// standard input. Nobody calls this for one that only has its name from elsewhere.
    Make,
    /// A recipe of this run, where the file was not there before it.
    Between,
    /// A recipe that ended early. The file had this time before, as far as make knows it, and the
    /// text is said before it goes.
    Recipe(Option<Time>, &'a dyn Fn()),
}

/// Remove a file. Nothing else in make does so. The answer is whether it was there, and changed.
pub fn remove(name: &[u8], maker: Maker<'_>) -> io::Result<bool> {
    if let Maker::Recipe(before, say) = maker {
        let Some(time) = changed(name, false).ok().flatten() else { return Ok(false) };
        if before == Some(time) || !fs::metadata(path(name)).is_ok_and(|data| data.is_file()) {
            return Ok(false);
        }
        say();
    }
    match fs::remove_file(path(name)) {
        Ok(()) => Ok(true),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(error),
    }
}

struct Directory {
    names: Set<Str>,
    /// Its time when it was read, or nothing if it was not there.
    time: Option<Time>,
    /// Whether that was so soon after a change that another one could have the same time.
    unsure: bool,
    round: u64,
    misses: usize,
}

/// The names in the directories that were asked for. A recipe can change any of them, so each job
/// begins a new round, in which a list is checked before its first use.
#[derive(Default)]
pub struct Tree {
    directories: Map<Str, Directory>,
    round: u64,
}

impl Tree {
    /// Something may have changed.
    pub fn forget(&mut self) {
        self.round += 1;
    }

    /// How many files and directories are known, for -p.
    pub fn counts(&self) -> (usize, usize) {
        (self.directories.values().map(|directory| directory.names.len()).sum(), self.directories.len())
    }

    fn read(&mut self, directory: &[u8]) {
        let shown: &[u8] = if directory.is_empty() { b"." } else { directory };
        let time = changed(shown, false).ok().flatten();
        let mut names = Set::default();
        if time.is_some() {
            if let Ok(entries) = fs::read_dir(path(shown)) {
                names.extend(entries.flatten().map(|entry| Str::from(entry.file_name().as_bytes())));
            }
        }
        let unsure = time.is_some_and(|time| now().saturating_sub(time) < if time % 1_000_000_000 == 0 { LONG_TICK } else { TICK });
        let read = Directory { names, time, unsure, round: self.round, misses: 0 };
        self.directories.insert(directory.into(), read);
    }

    pub fn exists(&mut self, name: &[u8]) -> bool {
        let (directory, base) = split_directory(name);
        if matches!(base, b"" | b"." | b"..") {
            return fs::metadata(path(name)).is_ok();
        }
        let round = self.round;
        let Some(known) = self.directories.get_mut(directory) else {
            self.read(directory);
            return self.directories.get(directory).is_some_and(|known| known.names.contains(base));
        };
        if known.round != round && !known.unsure {
            let shown: &[u8] = if directory.is_empty() { b"." } else { directory };
            if changed(shown, false).ok().flatten() == known.time {
                known.round = round;
            }
        }
        if known.round == round {
            return known.names.contains(base);
        }
        // The list is old. A new one takes as long as many questions about one file each.
        known.misses += 1;
        if known.misses * 8 < known.names.len() {
            return fs::symlink_metadata(path(name)).is_ok();
        }
        self.read(directory);
        self.directories.get(directory).is_some_and(|known| known.names.contains(base))
    }

    /// The names that a pattern stands for, in the order of their bytes.
    pub fn glob(&mut self, pattern: &[u8]) -> Vec<Vec<u8>> {
        let pattern = with_home(pattern);
        if !is_pattern(&pattern) {
            let name = unquoted(&pattern);
            return if self.exists(&name) { vec![name] } else { Vec::new() };
        }
        let absolute = pattern.iter().take_while(|&&byte| byte == b'/').count();
        let mut found: Vec<Vec<u8>> = vec![pattern[..absolute].to_vec()];
        let mut rest = &pattern[absolute..];
        while !rest.is_empty() && !found.is_empty() {
            let end = bu_bytes::find_byte(rest, b'/').unwrap_or(rest.len());
            let (part, tail) = rest.split_at(end);
            let slashes = tail.iter().take_while(|&&byte| byte == b'/').count();
            let (slashes, next) = tail.split_at(slashes);
            found = self.glob_part(found, part, slashes, next.is_empty());
            rest = next;
        }
        found
    }

    /// The members of archives that a pattern stands for. Nothing means that it is no such pattern.
    pub fn glob_members(&mut self, word: &[u8]) -> Option<Vec<(Vec<u8>, Vec<u8>)>> {
        let (library, member) = crate::archive::parts(word).filter(|_| is_pattern(word))?;
        let libraries = if is_pattern(library) { self.glob(library) } else { vec![with_home(library)] };
        if !is_pattern(member) {
            return Some(libraries.into_iter().map(|library| (library, member.to_vec())).collect());
        }
        let pattern = Pattern::plain(member, Charset::of_locale());
        let mut found = Vec::new();
        for library in libraries {
            let Ok(Some(members)) = crate::archive::members(&library) else { continue };
            let mut names: Vec<&Str> = members.keys().filter(|name| pattern.matches(name)).collect();
            names.sort_unstable();
            found.extend(names.into_iter().map(|name| (library.clone(), name.to_vec())));
        }
        Some(found)
    }

    fn glob_part(&mut self, bases: Vec<Vec<u8>>, part: &[u8], slashes: &[u8], last: bool) -> Vec<Vec<u8>> {
        let mut found = Vec::new();
        if !is_pattern(part) {
            let name = unquoted(part);
            for mut base in bases {
                base.extend_from_slice(&name);
                base.extend_from_slice(slashes);
                if self.exists(&base) {
                    found.push(base);
                }
            }
            return found;
        }
        let pattern = Pattern::plain(part, Charset::of_locale());
        for base in bases {
            // A pattern with nothing in front of it lists the directory where make is.
            if !self.directories.get(&base[..]).is_some_and(|known| known.round == self.round) {
                self.read(&base);
            }
            let Some(known) = self.directories.get(&base[..]) else { continue };
            let hidden = part.starts_with(b".") || part.starts_with(b"\\.");
            let mut names: Vec<&Str> = known.names.iter().filter(|name| hidden || !name.starts_with(b".")).collect();
            names.retain(|name| pattern.matches(name));
            if hidden {
                names.retain(|name| !matches!(name[..], [b'.'] | [b'.', b'.']));
            }
            names.sort_unstable();
            for name in names {
                let mut name = [&base[..], &name[..]].concat();
                if !slashes.is_empty() {
                    // Where more follows, that finds nothing in what is no directory.
                    if last && !fs::metadata(path(&name)).is_ok_and(|data| data.is_dir()) {
                        continue;
                    }
                    name.extend_from_slice(slashes);
                }
                found.push(name);
            }
        }
        found
    }
}

/// Whether a name can stand for others.
pub fn is_pattern(name: &[u8]) -> bool {
    let mut quoted = false;
    for (at, &byte) in name.iter().enumerate() {
        match byte {
            _ if quoted => quoted = false,
            b'\\' => quoted = true,
            b'*' | b'?' => return true,
            b'[' if bu_bytes::find_byte(&name[at + 1..], b']').is_some_and(|end| end > 0) => return true,
            _ => {}
        }
    }
    false
}

/// Drop the backslashes that quote something.
fn unquoted(name: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(name.len());
    let mut bytes = name.iter();
    while let Some(&byte) = bytes.next() {
        out.push(match byte {
            b'\\' => bytes.next().copied().unwrap_or(byte),
            byte => byte,
        });
    }
    out
}

/// Put the home directory in the place of `~` or `~USER`.
pub fn with_home(name: &[u8]) -> Vec<u8> {
    let Some(rest) = name.strip_prefix(b"~") else { return name.to_vec() };
    let end = bu_bytes::find_byte(rest, b'/').unwrap_or(rest.len());
    let (user, tail) = rest.split_at(end);
    let home = if user.is_empty() {
        match std::env::var_os("HOME") {
            Some(home) if !home.is_empty() => Some(home.as_bytes().to_vec()),
            _ => None,
        }
    } else {
        bu_sys::shell::home_directory(user)
    };
    match home {
        Some(home) => [&home, tail].concat(),
        None => name.to_vec(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_unquoted_character_makes_a_pattern() {
        assert!(is_pattern(b"a*") && is_pattern(b"[ab]c") && is_pattern(b"?"));
        assert!(!is_pattern(b"a\\*") && !is_pattern(b"a[b") && !is_pattern(b"[]"));
    }
}
