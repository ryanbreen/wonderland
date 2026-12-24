//! Write results so that a failure leaves the old file whole.
use crate::invalid;
use std::{
    fs,
    io::{self, Write},
    path::Path,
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
    replace(path, bytes, original, time)
}
/// Like publish, but a symbolic link at `path` gives way to the new file.
pub(crate) fn replace(
    path: &Path,
    bytes: &[u8],
    original: Option<&Path>,
    time: Option<SystemTime>,
) -> io::Result<()> {
    let tmp = path.with_file_name(format!(".patch-{}", std::process::id()));
    use std::os::unix::fs::OpenOptionsExt;
    // Keep even new outputs and rejects private while writing. The mode a
    // new file would have had comes last.
    let mut f = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&tmp)?;
    let result = (|| {
        f.write_all(bytes)?;
        if let Some(old) = original.or_else(|| path.is_file().then_some(path)) {
            use std::os::unix::fs::{fchown, MetadataExt, PermissionsExt};
            let src = fs::metadata(old)?;
            let staged = f.metadata()?;
            if (src.uid(), src.gid()) != (staged.uid(), staged.gid()) {
                fchown(&f, Some(src.uid()), Some(src.gid()))?;
            }
            // Never reinstate set-id bits on edited contents.
            f.set_permissions(fs::Permissions::from_mode(src.mode() & 0o777))?
        } else {
            use std::os::unix::fs::PermissionsExt;
            let mask = bu_sys::replace_umask(0o077);
            bu_sys::replace_umask(mask);
            f.set_permissions(fs::Permissions::from_mode(0o666 & !mask))?
        }
        if let Some(time) = time {
            f.set_modified(time)?;
        }
        drop(f);
        fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}
