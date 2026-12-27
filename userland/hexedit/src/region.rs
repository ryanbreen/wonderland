//! Copied bytes that go to a file of their own.
use std::{
    fs::{self, File, Permissions},
    io::{self, Write},
    os::unix::fs::{FileExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    path::Path,
};

/// Write the bytes to a file. An error, or a reader meanwhile, finds what it held before.
pub(super) fn write(path: &Path, bytes: &[u8], edited: &File) -> io::Result<()> {
    let old = match fs::metadata(path) {
        Ok(old) => Some(old),
        Err(e) if e.kind() == io::ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    let own = edited.metadata()?;
    let same = |old: &fs::Metadata| (old.dev(), old.ino()) == (own.dev(), own.ino());
    if old.as_ref().is_some_and(same) {
        return Err(io::Error::other("this is the file on the screen"));
    }
    let alone =
        |old: &fs::Metadata| old.is_file() && old.nlink() == 1 && old.uid() == bu_sys::user_ids().1;
    if let Some(old) = old.as_ref().filter(|old| !alone(old)) {
        return replace(path, bytes, old.is_file());
    }
    // A link stays, and the file that it names changes.
    let path = match &old {
        Some(_) => fs::canonicalize(path)?,
        None => path.to_path_buf(),
    };
    if old.is_none() && path.is_symlink() {
        return Err(io::ErrorKind::NotFound.into());
    }
    let mut new = path.clone().into_os_string();
    new.push(format!(".{:05}.tmp", std::process::id()));
    let mut options = File::options();
    let mut file = match options.write(true).create_new(true).mode(0o666).open(&new) {
        Ok(file) => file,
        Err(e) if old.is_some() && e.kind() == io::ErrorKind::PermissionDenied => {
            return replace(&path, bytes, true)
        }
        Err(e) => return Err(e),
    };
    let mode = old.map(|old| Permissions::from_mode(old.mode() & 0o7777));
    let done = file
        .write_all(bytes)
        .and_then(|()| mode.map_or(Ok(()), |mode| file.set_permissions(mode)))
        .and_then(|()| fs::rename(&new, &path));
    if done.is_err() {
        // Nothing else is there to do about it.
        let _ = fs::remove_file(&new);
    }
    done
}
/// Write a device, or a file that has more names or that someone else owns, in place.
fn replace(path: &Path, bytes: &[u8], regular: bool) -> io::Result<()> {
    if !regular {
        return File::options().write(true).open(path)?.write_all(bytes);
    }
    let file = File::options().read(true).write(true).open(path)?;
    let length = file.metadata()?.len();
    let mut old = vec![0; length.min(bytes.len() as u64) as usize];
    file.read_exact_at(&mut old, 0)?;
    // What makes the file longer comes first, since a full disk shows there.
    let result = file
        .write_all_at(&bytes[old.len()..], old.len() as u64)
        .and_then(|()| file.write_all_at(&bytes[..old.len()], 0))
        .and_then(|()| file.set_len(bytes.len() as u64));
    if result.is_err() {
        file.write_all_at(&old, 0)?;
        file.set_len(length)?;
    }
    result
}
