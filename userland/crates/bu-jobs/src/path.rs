//! Where a program is.
use std::{ffi::OsStr, fs, os::unix::ffi::OsStrExt, path::Path};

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

pub fn search(name: &[u8], path: &[u8]) -> Found {
    if name.contains(&b'/') {
        return Found::Path(name.to_vec());
    }
    if name.is_empty() {
        return Found::Nothing;
    }
    let mut denied = None;
    for candidate in candidates(name, path) {
        if is_executable(&candidate) {
            return Found::Path(candidate);
        }
        if denied.is_none() && Path::new(OsStr::from_bytes(&candidate)).is_file() {
            denied = Some(candidate);
        }
    }
    denied.map_or(Found::Nothing, Found::Denied)
}
