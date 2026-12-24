//! Write results so that a failure leaves the old file whole.
use crate::invalid;
use std::{
    fs,
    io::{self, Write},
    path::Path,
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
    publish(path, bytes)?;
    if private {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    }
    Ok(())
}
/// Write beside the destination, so that a short write leaves the old file whole.
pub(crate) fn publish(path: &Path, bytes: &[u8]) -> io::Result<()> {
    if fs::symlink_metadata(path).is_ok_and(|m| !m.is_file()) {
        return Err(invalid("not a regular file"));
    }
    let staged = path.with_file_name(own_name());
    let like = fs::metadata(path).ok();
    let look = Look {
        like,
        ..Look::default()
    };
    stage(&staged, bytes, look)?;
    let result = fs::rename(&staged, path);
    if result.is_err() {
        let _ = fs::remove_file(staged);
    }
    result
}
/// A name for a file or a folder of this process. Each call gives another.
pub(crate) fn own_name() -> String {
    static COUNT: AtomicUsize = AtomicUsize::new(0);
    let count = COUNT.fetch_add(1, Ordering::Relaxed);
    format!(".patch-{}-{count}", std::process::id())
}
/// What a new file has besides its text.
#[derive(Clone, Default)]
pub(crate) struct Look {
    /// The file whose owner and mode it gets.
    pub like: Option<fs::Metadata>,
    pub time: Option<SystemTime>,
    /// This replaces the mode.
    pub mode: Option<u32>,
}
/// Write a new file that a rename can put in its place.
pub(crate) fn stage(path: &Path, bytes: &[u8], look: Look) -> io::Result<()> {
    use std::os::unix::fs::{fchown, MetadataExt, OpenOptionsExt, PermissionsExt};
    // Keep even new outputs and rejects private while writing. The mode a
    // new file would have had comes last.
    let mut f = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(path)?;
    let result = (|| {
        f.write_all(bytes)?;
        let bits = if let Some(src) = look.like {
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
        f.set_permissions(fs::Permissions::from_mode(look.mode.unwrap_or(bits)))?;
        look.time.map_or(Ok(()), |time| f.set_modified(time))
    })();
    if result.is_err() {
        let _ = fs::remove_file(path);
    }
    result
}
