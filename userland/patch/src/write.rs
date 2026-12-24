//! Write results so that a failure leaves the old file whole.
use crate::invalid;
use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    sync::atomic::{AtomicUsize, Ordering},
    time::SystemTime,
};

/// An error unless `path` is new or this account may write it. A rename would replace
/// a read-only file without asking.
pub(crate) fn writable(path: &Path) -> io::Result<()> {
    match fs::metadata(path) {
        Ok(m) if m.is_file() || m.is_dir() => {
            fs::OpenOptions::new().write(true).open(path).map(drop)
        }
        _ => Ok(()),
    }
}
pub(crate) fn same_file(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    let id = |path| fs::metadata(path).map(|m| (m.dev(), m.ino())).ok();
    id(a).is_some_and(|a| Some(a) == id(b))
}
// Explicit output streams must keep their directory entries.
/// A result that takes a new file, `private`, is for its owner alone.
pub(crate) fn write_output(path: &Path, bytes: &[u8], private: bool) -> io::Result<()> {
    if fs::symlink_metadata(path).is_ok_and(|m| !m.is_file()) {
        return fs::OpenOptions::new()
            .write(true)
            .truncate(true)
            .open(path)?
            .write_all(bytes);
    }
    writable(path)?;
    let private = private && !path.exists();
    publish(path, bytes, None, None)?;
    if private {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}
// Write beside the destination. A short write must leave the old file intact.
pub(crate) fn publish(
    path: &Path,
    bytes: &[u8],
    original: Option<&Path>,
    time: Option<SystemTime>,
) -> io::Result<()> {
    if fs::symlink_metadata(path).is_ok_and(|m| !m.is_file()) {
        return Err(invalid("not a regular file"));
    }
    let like = original.map(fs::metadata).transpose()?;
    let staged = stage(path, bytes, like.as_ref(), None, time)?;
    let result = fs::rename(&staged, path);
    if result.is_err() {
        let _ = fs::remove_file(staged);
    }
    result
}
/// Write a file that a rename can put in the place of `path`. Its owner and mode are those
/// of `like`, or else of the file that is there. `mode` replaces the mode.
pub(crate) fn stage(
    path: &Path,
    bytes: &[u8],
    like: Option<&fs::Metadata>,
    mode: Option<u32>,
    time: Option<SystemTime>,
) -> io::Result<PathBuf> {
    use std::os::unix::fs::{fchown, MetadataExt, OpenOptionsExt, PermissionsExt};
    static COUNT: AtomicUsize = AtomicUsize::new(0);
    let count = COUNT.fetch_add(1, Ordering::Relaxed);
    let staged = path.with_file_name(format!(".patch-{}-{count}", std::process::id()));
    let there;
    let like = match like {
        None if path.is_file() => {
            there = fs::metadata(path)?;
            Some(&there)
        }
        like => like,
    };
    // Keep even new outputs and rejects private while writing. The mode a
    // new file would have had comes last.
    let mut f = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&staged)?;
    let result = (|| {
        f.write_all(bytes)?;
        let bits = if let Some(src) = like {
            let now = f.metadata()?;
            if (src.uid(), src.gid()) != (now.uid(), now.gid()) {
                fchown(&f, Some(src.uid()), Some(src.gid()))?;
            }
            // Never reinstate set-id bits on edited contents.
            src.mode() & 0o777
        } else {
            let mask = bu_sys::replace_umask(0o077);
            bu_sys::replace_umask(mask);
            0o666 & !mask
        };
        f.set_permissions(fs::Permissions::from_mode(mode.unwrap_or(bits)))?;
        time.map_or(Ok(()), |time| f.set_modified(time))
    })();
    if let Err(e) = result {
        let _ = fs::remove_file(staged);
        return Err(e);
    }
    Ok(staged)
}
