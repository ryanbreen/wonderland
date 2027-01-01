//! Write results so that a failure leaves the old file whole.
use crate::headers::Kind;
use crate::invalid;
use std::{
    ffi::OsStr,
    fs,
    io::{self, Write},
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::OpenOptionsExt,
    },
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
/// Whether a FIFO has nobody who reads it.
pub(crate) fn is_unread(error: &io::Error) -> bool {
    const ENXIO: i32 = 6;
    error.raw_os_error() == Some(ENXIO)
}
// Explicit output streams must keep their directory entries.
/// A result that takes a new file, `private`, is for its owner alone.
pub(crate) fn write_output(path: &Path, bytes: &[u8], private: bool) -> io::Result<()> {
    if fs::symlink_metadata(path).is_ok_and(|m| !m.is_file()) {
        let mut options = fs::OpenOptions::new();
        options.write(true).truncate(true);
        if bytes.is_empty() {
            // Nothing is to come, so nobody waits for the reader of a FIFO. One that is there gets
            // the end, and without one this fails.
            options.custom_flags(bu_sys::OpenFlags::NONBLOCK as i32);
            return options.open(path).map(drop);
        }
        return options.open(path)?.write_all(bytes);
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
    /// When it was last read, if that is not the time above.
    pub read: Option<SystemTime>,
    /// This replaces the mode.
    pub mode: Option<u32>,
    /// Whether it is a symbolic link, which has nothing of the above.
    pub link: bool,
}
impl Look {
    /// That of the file at `path`, whose contents are of this kind.
    pub fn of(path: &Path, kind: Kind) -> io::Result<Self> {
        if kind == Kind::Link {
            return Ok(Self {
                link: true,
                ..Self::default()
            });
        }
        let like = fs::metadata(path)?;
        Ok(Self {
            time: like.modified().ok(),
            read: like.accessed().ok(),
            like: Some(like),
            ..Self::default()
        })
    }
}
/// What the name `path` itself has: the text of a file, or where a symbolic link leads.
pub(crate) fn contents(path: &Path) -> io::Result<(Vec<u8>, Kind)> {
    if path.is_symlink() {
        let to = fs::read_link(path)?.into_os_string().into_vec();
        return Ok((to, Kind::Link));
    }
    Ok((fs::read(path)?, Kind::File))
}
/// What `path` has as a file of this kind. A file can be behind a symbolic link.
pub(crate) fn text_of(path: &Path, kind: Kind) -> io::Result<Vec<u8>> {
    match kind {
        Kind::File => fs::read(path),
        Kind::Link => contents(path).map(|c| c.0),
    }
}
/// Write a new file that a rename can put in its place.
pub(crate) fn stage(path: &Path, bytes: &[u8], look: Look) -> io::Result<()> {
    if look.link {
        // On systems that give links a mode, it is that of every link on the others.
        let mask = bu_sys::replace_umask(0);
        let made = std::os::unix::fs::symlink(OsStr::from_bytes(bytes), path);
        bu_sys::replace_umask(mask);
        return made;
    }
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
            let group = now.gid() == src.gid();
            let kept = now.uid() == src.uid() && group
                || fchown(&f, Some(src.uid()), Some(src.gid())).is_ok();
            // Never reinstate set-id bits on edited contents.
            let bits = src.mode() & 0o777;
            // A caller who may not give the file away owns the new one. If its group is
            // another too, that group gets no right that all others do not have.
            if kept || group || fchown(&f, None, Some(src.gid())).is_ok() {
                bits
            } else {
                bits & (0o707 | (bits & 0o007) << 3)
            }
        } else {
            let mask = bu_sys::replace_umask(0o077);
            bu_sys::replace_umask(mask);
            0o666 & !mask
        };
        f.set_permissions(fs::Permissions::from_mode(look.mode.unwrap_or(bits)))?;
        let Some(time) = look.time else {
            return Ok(());
        };
        let read = look.read.unwrap_or(time);
        f.set_times(fs::FileTimes::new().set_modified(time).set_accessed(read))
    })();
    if result.is_err() {
        let _ = fs::remove_file(path);
    }
    result
}
