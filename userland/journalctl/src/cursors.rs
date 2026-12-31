//! The file in which a call leaves a cursor for the next one.
use crate::Wrong;
use std::{
    fs,
    io::{self, Write},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::Path,
};

fn failed<T>(what: &str, e: &io::Error) -> Result<T, Wrong> {
    Err(Wrong::Says(format!("{what}: {}", bu_sys::errno::reason(e))))
}

/// The cursor that an earlier call left. There can be none yet.
pub fn stored(path: &Path) -> Result<Option<String>, Wrong> {
    let what = || {
        let path = crate::safe(&path.display().to_string());
        format!("Failed to read cursor file {path}")
    };
    let mut text = Vec::new();
    let read = fs::File::open(path).and_then(|file| {
        // A cursor has some 150 bytes.
        io::Read::read_to_end(&mut io::Read::take(file, 4096), &mut text)
    });
    match read {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return failed(&what(), &e),
        Ok(_) => {}
    }
    Ok(match String::from_utf8_lossy(&text).trim() {
        "" => None,
        text => Some(text.into()),
    })
}

/// Puts the cursor in the place of the one before, whole or not at all.
pub fn store(path: &Path, cursor: &str) -> Result<(), Wrong> {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let staged = path.with_file_name(format!(".{name}.{}", std::process::id()));
    let mode = fs::metadata(path).map_or(0o644, |data| data.permissions().mode() & 0o777);
    // What is no regular file, as /dev/stdout, is written to as it is.
    let write = || {
        if fs::metadata(path).is_ok_and(|data| !data.is_file()) {
            return fs::write(path, format!("{cursor}\n"));
        }
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .open(&staged)?;
        writeln!(file, "{cursor}")?;
        file.sync_all()?;
        fs::rename(&staged, path)
    };
    write().or_else(|e| {
        let _ = fs::remove_file(&staged);
        let path = crate::safe(&path.display().to_string());
        failed(&format!("Failed to write new cursor to {path}"), &e)
    })
}
