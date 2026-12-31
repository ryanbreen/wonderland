//! The folders of the certificates, their locks, and files that are whole or not there.
use crate::{options::Options, talk::shown, Failure};
use std::fs::{DirBuilder, File, Metadata, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::AsFd;
use std::os::unix::fs::{fchown, DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

/// The original takes the same locks, so the two never run at once.
const LOCK: &str = ".certbot.lock";

pub struct Folders {
    pub config: PathBuf,
    pub work: PathBuf,
    pub logs: PathBuf,
}
impl Folders {
    pub fn new(options: &Options) -> io::Result<Self> {
        let folder = |key: &str, usual: &str| {
            // Without "." and "..", as the settings of a certificate name files by them.
            let path = std::path::absolute(options.text(key).unwrap_or(usual))?;
            let mut out = PathBuf::new();
            for part in path.components() {
                match part {
                    std::path::Component::ParentDir => {
                        out.pop();
                    }
                    part => out.push(part),
                }
            }
            Ok::<_, io::Error>(out)
        };
        Ok(Self {
            config: folder("config_dir", "/etc/letsencrypt")?,
            work: folder("work_dir", "/var/lib/letsencrypt")?,
            logs: folder("logs_dir", "/var/log/letsencrypt")?,
        })
    }
    /// Make those that are not there.
    pub fn make(&self, strict: bool) -> Result<(), Failure> {
        for (path, mode) in [
            (&self.logs, 0o700),
            (&self.config, 0o755),
            (&self.work, 0o755),
        ] {
            make(path, mode).map_err(|error| denied(path, &error))?;
            if strict {
                let owner = std::fs::metadata(path).map_err(|error| denied(path, &error))?;
                if owner.uid() != bu_sys::user_ids().1 || owner.mode() & 0o022 != 0 {
                    return Err(Failure::Plain(format!(
                        "{} exists, but it should be owned by the user who runs waxseal, and \
                         others should not be able to write to it",
                        shown(path)
                    )));
                }
            }
        }
        Ok(())
    }
}
/// A folder that this user cannot use.
fn denied(path: &Path, error: &io::Error) -> Failure {
    let reason = bu_sys::errno::reason(error);
    let number = error.raw_os_error().unwrap_or(0);
    let place = shown(path);
    if error.kind() != io::ErrorKind::PermissionDenied {
        return Failure::Plain(format!("{place}: {reason}"));
    }
    Failure::Plain(format!(
        "The following error was encountered:\n[Errno {number}] {reason}: '{place}'\nEither run \
         as root, or set --config-dir, --work-dir, and --logs-dir to writeable paths."
    ))
}

/// Make a folder and those above it.
pub fn make(path: &Path, mode: u32) -> io::Result<()> {
    if path.is_dir() {
        return Ok(());
    }
    if let Some(above) = path.parent() {
        make(above, 0o755)?;
    }
    match DirBuilder::new().mode(mode).create(path) {
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists && path.is_dir() => Ok(()),
        made => made,
    }
}

/// What keeps other runs out of a folder, until it is dropped.
pub struct Lock {
    path: PathBuf,
    /// The lock goes with it.
    _file: File,
}
impl Lock {
    pub fn is_in(&self, folder: &Path) -> bool {
        self.path == folder.join(LOCK)
    }
    /// None if somebody else has it. It is a record lock on the whole file, which is what
    /// the original takes.
    fn take(folder: &Path) -> io::Result<Option<Self>> {
        let path = folder.join(LOCK);
        loop {
            let file = OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(false)
                .mode(0o600)
                .open(&path)?;
            if !bu_sys::accounts::try_lock_whole_file(file.as_fd())? {
                return Ok(None);
            }
            // The last holder can have deleted it in the meantime.
            let own = file.metadata()?;
            match std::fs::symlink_metadata(&path) {
                Ok(there) if (there.dev(), there.ino()) == (own.dev(), own.ino()) => {
                    return Ok(Some(Self { path, _file: file }));
                }
                Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
                _ => {}
            }
        }
    }
}
impl Drop for Lock {
    fn drop(&mut self) {
        // Before the lock ends, so that nobody locks a file that goes away.
        let _ = std::fs::remove_file(&self.path);
    }
}
pub fn lock(folders: &Folders) -> Result<Vec<Lock>, Failure> {
    let mut locks: Vec<Lock> = Vec::new();
    for folder in [&folders.logs, &folders.config, &folders.work] {
        if !locks.iter().any(|lock| lock.is_in(folder)) {
            let lock = Lock::take(folder).map_err(|error| denied(folder, &error))?;
            locks.push(lock.ok_or_else(taken)?);
        }
    }
    Ok(locks)
}
fn taken() -> Failure {
    // Scripts look for the words of the original.
    Failure::Plain(format!(
        "Another instance of {} is already running.",
        crate::title()
    ))
}
/// Keep other runs out of the settings of a web server.
pub fn lock_one(folder: &Path) -> Result<Lock, Failure> {
    let lock = Lock::take(folder).map_err(|error| Failure::io(&shown(folder), &error))?;
    lock.ok_or_else(taken)
}

/// Write a file that is not there yet, and wait until the disk has it.
pub fn write_new(path: &Path, bytes: &[u8], mode: u32) -> io::Result<File> {
    write_as(path, bytes, mode, |_| Ok(()))
}
/// The same, with something to do to the file before it has a byte in it.
fn write_as(
    path: &Path,
    bytes: &[u8],
    mode: u32,
    first: impl FnOnce(&File) -> io::Result<()>,
) -> io::Result<File> {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(path)?;
    let written = first(&file)
        .and_then(|()| file.write_all(bytes))
        .and_then(|()| bu_sys::sync_file(&file, false));
    if let Err(error) = written {
        let _ = std::fs::remove_file(path);
        return Err(error);
    }
    Ok(file)
}
/// Put a file in the place of another in one step. It keeps the mode of that one.
pub fn replace(path: &Path, bytes: &[u8], mode: u32) -> io::Result<()> {
    let old = std::fs::metadata(path).ok();
    exchange(path, bytes, mode, |file| match &old {
        Some(old) => file.set_permissions(old.permissions()),
        None => Ok(()),
    })
}
/// The same with the owner and the group of another file, and with this mode, all from before the
/// first byte is in it. Without one, everybody can read it.
pub fn replace_like(path: &Path, bytes: &[u8], like: Option<(&Metadata, u32)>) -> io::Result<()> {
    let mode = if like.is_some() { 0o600 } else { 0o644 };
    exchange(path, bytes, mode, |file| {
        let Some((like, mode)) = like else {
            return Ok(());
        };
        let now = file.metadata()?;
        if (now.uid(), now.gid()) != (like.uid(), like.gid()) {
            fchown(file, Some(like.uid()), Some(like.gid()))?;
        }
        // A change of the owner takes some bits away, so the mode comes last.
        file.set_permissions(PermissionsExt::from_mode(mode & 0o7777))
    })
}
/// Where the new file is until it is whole.
fn new_of(path: &Path) -> PathBuf {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    path.with_file_name(format!(".{name}.new"))
}
/// Delete what a run left of a file when it was cut off.
pub fn sweep(path: &Path) {
    let real = std::fs::canonicalize(path);
    let _ = std::fs::remove_file(new_of(real.as_deref().unwrap_or(path)));
}
fn exchange(
    path: &Path,
    bytes: &[u8],
    mode: u32,
    first: impl FnOnce(&File) -> io::Result<()>,
) -> io::Result<()> {
    let new = new_of(path);
    let _ = std::fs::remove_file(&new);
    write_as(&new, bytes, mode, first)?;
    if let Err(error) = std::fs::rename(&new, path) {
        let _ = std::fs::remove_file(&new);
        return Err(error);
    }
    sync(path.parent().unwrap_or(Path::new(".")))
}
/// Wait until the disk has the names in a folder.
pub fn sync(folder: &Path) -> io::Result<()> {
    match bu_sys::sync_file(&File::open(folder)?, false) {
        // Not each file system can do that for a folder.
        Err(error) if error.kind() == io::ErrorKind::InvalidInput => Ok(()),
        done => done,
    }
}

/// Read a whole file, unless it is larger than any that waxseal has a use for.
pub fn read(path: &Path) -> io::Result<Vec<u8>> {
    const MOST: u64 = 1 << 22;
    let mut bytes = Vec::new();
    File::open(path)?.take(MOST + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > MOST {
        return Err(io::Error::other("the file is too large"));
    }
    Ok(bytes)
}
