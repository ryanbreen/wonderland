//! How a file of the system is changed: by one process at a time, and in one step, so that it has the
//! old text or the new one, and never a part.
use bu_sys::{below::Below, Entry};
use std::{
    ffi::{OsStr, OsString},
    fs::{self, File, OpenOptions, Permissions},
    io::{self, ErrorKind, Write},
    os::{
        fd::AsFd,
        unix::fs::{fchown, DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    },
    path::Path,
    time::Duration,
};

/// More than a file of settings has.
pub const MOST: u64 = 16 << 20;
/// How often another process that changes the file is waited for, and how long each time.
const TRIES: usize = 500;
const WAIT: Duration = Duration::from_millis(20);

/// Where root has its locks: a folder that this makes, and where nobody else can take one. A lock
/// stays there as an empty file until the system starts again.
const LOCKS: &str = "/run/settings-locks";

/// Takes the lock of one file, which ends when the result is closed.
fn lock(dir: &File, name: &OsStr) -> io::Result<File> {
    let file = if let Some(locks) = locks() {
        let at = dir.metadata()?;
        let mut own = OsString::from(format!("{}-{}-", at.dev(), at.ino()));
        own.push(name);
        let mut open = OpenOptions::new();
        open.write(true).create(true).truncate(false).mode(0o600);
        open.open(locks.join(own))?
    } else {
        // For anybody else, and where there is no /run, it is one on the folder that has the file.
        let whole = Entry {
            parent: Some(dir),
            name: Path::new("."),
        };
        whole.open_read(false, true)?
    };
    for _ in 0..TRIES {
        match bu_sys::lock_exclusive(file.as_fd()) {
            Err(e) if e.kind() == ErrorKind::WouldBlock => std::thread::sleep(WAIT),
            done => return done.map(|()| file),
        }
    }
    Err(io::Error::other("another process is changing it"))
}

/// The folder of root's locks, if this is root and it is one of root's alone.
fn locks() -> Option<&'static Path> {
    let folder = Path::new(LOCKS);
    if bu_sys::user_ids().1 != 0 {
        return None;
    }
    match fs::DirBuilder::new().mode(0o700).create(folder) {
        Err(e) if e.kind() != ErrorKind::AlreadyExists => return None,
        _ => {}
    }
    let data = fs::symlink_metadata(folder).ok()?;
    (data.is_dir() && data.uid() == 0 && data.mode() & 0o022 == 0).then_some(folder)
}

fn beside(name: &OsStr, what: &str) -> OsString {
    let mut own = OsString::from(".");
    own.push(name);
    own.push(".");
    own.push(what);
    own
}

/// Puts a file with this text in the place of another one, whose owner and rights it takes unless it
/// has a `mode`.
fn put(dir: &File, name: &OsStr, text: &[u8], mode: Option<u32>) -> io::Result<()> {
    let to = Entry {
        parent: Some(dir),
        name: Path::new(name),
    };
    for n in 0..100 {
        let own = beside(name, &format!("{}.{n}", std::process::id()));
        let from = Entry {
            parent: Some(dir),
            name: Path::new(&own),
        };
        let mut file = match from.create_new(0o600) {
            Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
            file => file?,
        };
        let done = file
            .write_all(text)
            .and_then(|()| {
                let old = to
                    .status()
                    .ok()
                    .filter(|old| old.is_file() && mode.is_none());
                let mut mode = mode.unwrap_or(0o644);
                if let Some(old) = old {
                    mode = old.st_mode & 0o777;
                    if fchown(&file, Some(old.st_uid), Some(old.st_gid)).is_err() {
                        // Its group is another one, and those of the old one are among all others.
                        mode = mode & 0o700 | (mode & 0o7) * 0o11;
                    }
                }
                file.set_permissions(Permissions::from_mode(mode))
            })
            .and_then(|()| file.sync_all())
            .and_then(|()| from.rename(&to));
        if done.is_err() {
            let _ = from.remove(false);
        }
        return done;
    }
    Err(ErrorKind::AlreadyExists.into())
}

/// The folder of a path, and the name there.
fn spot(path: &Path) -> io::Result<(File, OsString)> {
    let folder = path.parent().filter(|dir| !dir.as_os_str().is_empty());
    let at = Entry {
        parent: None,
        name: folder.unwrap_or(Path::new(".")),
    };
    let name = path.file_name().ok_or(ErrorKind::InvalidInput)?;
    Ok((at.pin_directory()?, name.into()))
}

/// Writes a whole file of the system that all may read.
pub fn publish(path: &Path, text: &[u8]) -> io::Result<()> {
    let (dir, name) = spot(path)?;
    let _lock = lock(&dir, &name)?;
    put(&dir, &name, text, Some(0o644))
}

/// Changes a file, or makes one. What has nothing left goes.
pub fn rewrite(path: &Path, change: impl FnOnce(&[u8]) -> io::Result<Vec<u8>>) -> io::Result<()> {
    let (dir, name) = spot(path)?;
    changed(&dir, &name, false, || crate::bytes(path), change)
}

/// The same for a file below another root, which stays when it has nothing left.
pub fn rewrite_below(
    root: &Path,
    path: &Path,
    change: impl FnOnce(&[u8]) -> io::Result<Vec<u8>>,
) -> io::Result<()> {
    let below = Below::new(root)?;
    let (dir, name) = below.spot(path, false)?;
    let read = || match below.read(path, MOST) {
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(Vec::new()),
        text => text,
    };
    changed(&dir, &name, true, read, change)
}

fn changed(
    dir: &File,
    name: &OsStr,
    keep: bool,
    read: impl FnOnce() -> io::Result<Vec<u8>>,
    change: impl FnOnce(&[u8]) -> io::Result<Vec<u8>>,
) -> io::Result<()> {
    let _lock = lock(dir, name)?;
    let old = read()?;
    let new = change(&old)?;
    if keep || !new.is_empty() {
        return match new == old {
            true => Ok(()),
            false => put(dir, name, &new, None),
        };
    }
    let at = Entry {
        parent: Some(dir),
        name: Path::new(name),
    };
    match at.remove(false) {
        Err(e) if e.kind() != ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

#[test]
fn changes_at_the_same_time_are_all_there() {
    let dir = std::env::temp_dir().join(format!("bu-service-rewrite-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("info");
    std::fs::write(&path, b"\xff\n").unwrap();
    std::fs::set_permissions(&path, Permissions::from_mode(0o640)).unwrap();
    std::thread::scope(|scope| {
        for n in 0..8 {
            let path = &path;
            scope.spawn(move || {
                let add = |old: &[u8]| Ok([old, format!("{n}\n").as_bytes()].concat());
                rewrite(path, add).unwrap();
            });
        }
    });
    let text = std::fs::read(&path).unwrap();
    assert_eq!((text.len(), &text[..2]), (2 + 8 * 2, &b"\xff\n"[..]));
    let mode = std::fs::metadata(&path).unwrap().mode();
    assert_eq!(mode & 0o777, 0o640);
    // A file of somebody else with such a name is no lock, and stays.
    let theirs = dir.join(".info.lock");
    std::fs::write(&theirs, "mine").unwrap();
    rewrite(&path, |old| Ok(old.to_vec())).unwrap();
    assert_eq!(std::fs::read(&theirs).unwrap(), b"mine");
    std::fs::remove_file(&theirs).unwrap();
    // Nothing is left beside the file.
    rewrite(&path, |_| Ok(Vec::new())).unwrap();
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0);
    std::fs::remove_dir(&dir).unwrap();
}
