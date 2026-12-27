//! Where a program is.
use bu_prompt::{
    settings::Settings,
    words::{names_in, starts},
};
use std::{
    ffi::OsStr,
    fs,
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::Path,
};

type Bytes = Vec<u8>;

/// Where a command name was found.
pub enum Found {
    Path(Bytes),
    /// A file exists but cannot be run.
    Denied(Bytes),
    Nothing,
}

pub fn is_executable(path: &[u8]) -> bool {
    let file = Path::new(OsStr::from_bytes(path));
    fs::metadata(file).is_ok_and(|m| m.is_file())
        && bu_sys::check_access(path, bu_sys::Access::EXECUTE).is_ok()
}

/// The candidates for a name in a colon-separated list of directories.
pub fn candidates<'a>(name: &'a [u8], path: &'a [u8]) -> impl Iterator<Item = Bytes> + 'a {
    path.split(|&b| b == b':').map(move |directory| {
        // An empty directory name is the current one.
        let directory = if directory.is_empty() {
            b"."
        } else {
            directory
        };
        let slash: &[u8] = if directory.ends_with(b"/") { b"" } else { b"/" };
        [directory, slash, name].concat()
    })
}

/// The names of the programs in these directories that start with a text, for a completion.
pub fn program_names(typed: &[u8], path: &[u8], settings: &Settings) -> Vec<Bytes> {
    let mut all = Vec::new();
    // One directory often has several names, as `/bin` and `/usr/bin`.
    let mut seen = Vec::new();
    for directory in candidates(b"", path) {
        let file = fs::metadata(OsStr::from_bytes(&directory));
        let Ok(own) = file.map(|file| (file.dev(), file.ino())) else {
            continue;
        };
        if seen.contains(&own) {
            continue;
        }
        seen.push(own);
        for name in names_in(&directory) {
            if starts(&name, typed, settings) && is_executable(&[&directory[..], &name].concat()) {
                all.push(name);
            }
        }
    }
    all
}

pub fn search(name: &[u8], path: &[u8]) -> Found {
    search_from(b"", name, path)
}

/// The same for a program that starts in the directory `place`, or in this one if that is empty.
/// What is found has the name that it has there.
pub fn search_from(place: &[u8], name: &[u8], path: &[u8]) -> Found {
    if name.contains(&b'/') {
        return Found::Path(name.to_vec());
    }
    if name.is_empty() {
        return Found::Nothing;
    }
    let mut denied = None;
    for candidate in candidates(name, path) {
        // An absolute name replaces the place.
        let file = Path::new(OsStr::from_bytes(place)).join(OsStr::from_bytes(&candidate));
        if is_executable(file.as_os_str().as_bytes()) {
            return Found::Path(candidate);
        }
        if denied.is_none() && file.is_file() {
            denied = Some(candidate);
        }
    }
    denied.map_or(Found::Nothing, Found::Denied)
}
