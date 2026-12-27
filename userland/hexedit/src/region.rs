//! Copied bytes that go to a file of their own.
use super::editor::{failure, put_back, room};
use std::{
    fs::{self, File},
    io::{self, Write},
    os::unix::fs::{FileExt, MetadataExt},
    path::Path,
};

/// Write the bytes to a file. After an error it holds what it held before.
pub(super) fn write(path: &Path, bytes: &[u8], edited: &File) -> io::Result<()> {
    let old = match fs::metadata(path) {
        Ok(old) => old,
        // A link to nothing is no name for a new file.
        Err(e) if e.kind() == io::ErrorKind::NotFound && !path.is_symlink() => {
            return create(path, bytes)
        }
        Err(e) => return Err(e),
    };
    let own = edited.metadata()?;
    if (old.dev(), old.ino()) == (own.dev(), own.ino()) {
        return Err(io::Error::other("this is the file on the screen"));
    }
    if !old.is_file() {
        return File::options().write(true).open(path)?.write_all(bytes);
    }
    replace(path, bytes)
}
fn create(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let done = File::create_new(path)?.write_all(bytes);
    if done.is_err() {
        // Nothing else is there to do about it.
        let _ = fs::remove_file(path);
    }
    done
}
/// Write a file in place, so that its owner, its permissions, and its other names stay, and
/// nobody else can read the bytes meanwhile.
fn replace(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let file = File::options().read(true).write(true).open(path)?;
    let length = file.metadata()?.len();
    // All of the old bytes that change are in memory before anything is written.
    let count = length.min(bytes.len() as u64) as usize;
    let mut old = room(count)?;
    old.resize(count, 0);
    file.read_exact_at(&mut old, 0)?;
    // What makes the file longer comes first, since a full disk shows there.
    let result = file
        .write_all_at(&bytes[old.len()..], old.len() as u64)
        .and_then(|()| file.write_all_at(&bytes[..old.len()], 0))
        .and_then(|()| file.set_len(bytes.len() as u64));
    result.map_err(|error| failure(error, file.set_len(length).and(put_back(&file, 0, &old))))
}
