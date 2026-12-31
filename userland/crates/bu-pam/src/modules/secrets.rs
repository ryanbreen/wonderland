//! A file with secrets that each login changes: a one-time code is good once only if no other
//! login reads the file between the code and the note that it was used, and only if the note is
//! on the disk before anybody hears that the code was right.
use super::*;
use std::{
    ffi::OsString,
    fs::{File, Metadata, OpenOptions},
    io::{Read, Write},
    os::{fd::AsFd, unix::fs::fchown},
    time::{Duration, Instant},
};

/// The most that is read of such a file.
const MOST: u64 = 1 << 20;
/// How long a login waits for another one with the same file.
const PATIENCE: Duration = Duration::from_secs(10);

/// The file, which nobody else changes as long as this is here. Whoever holds it asks nobody
/// anything, and does nothing that a user can prolong.
pub(super) struct Held {
    _lock: File,
    pub about: Metadata,
    pub text: Secret,
}

/// The digits that end a password, after the part before them.
pub(super) fn tail(given: &[u8], digits: usize) -> Option<(&[u8], &[u8])> {
    let parts = given.split_at_checked(given.len().checked_sub(digits)?)?;
    parts.1.iter().all(u8::is_ascii_digit).then_some(parts)
}

fn open(path: &Path, is_good: &impl Fn(&Metadata) -> Result<(), String>) -> io::Result<Option<(File, Metadata)>> {
    // A pipe must not let a login wait for whoever writes to it.
    let file = match OpenOptions::new().read(true).custom_flags(rules::NONBLOCK).open(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        file => file?,
    };
    let about = file.metadata()?;
    if !about.is_file() {
        return Err(io::Error::other("not a regular file"));
    }
    is_good(&about).map_err(io::Error::other)?;
    Ok(Some((file, about)))
}
fn read(file: &File, about: &Metadata) -> io::Result<Secret> {
    let mut text = Secret(Vec::with_capacity(about.len().min(MOST) as usize + 1));
    file.take(MOST + 1).read_to_end(&mut text.0)?;
    match text.0.len() as u64 > MOST {
        true => Err(io::ErrorKind::FileTooLarge.into()),
        false => Ok(text),
    }
}

/// Read the file, if there is one, and `is_good` has nothing against it. It is always whole,
/// since a new one takes its place at once, and this waits for nobody.
pub(super) fn look(path: &Path, is_good: impl Fn(&Metadata) -> Result<(), String>) -> io::Result<Option<Secret>> {
    open(path, &is_good)?.map(|(file, about)| read(&file, &about)).transpose()
}

/// The same, and keep every other login from the file.
pub(super) fn hold(path: &Path, is_good: impl Fn(&Metadata) -> Result<(), String>) -> io::Result<Option<Held>> {
    let end = Instant::now() + PATIENCE;
    loop {
        let Some((file, about)) = open(path, &is_good)? else {
            return Ok(None);
        };
        // LOCK_EX and LOCK_NB. The name can have gone to a new file before the lock was free.
        let is_ours = match bu_sys::process::flock(file.as_fd(), 2 | 4) {
            Ok(()) => std::fs::metadata(path).is_ok_and(|now| (now.dev(), now.ino()) == (about.dev(), about.ino())),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => false,
            Err(error) => return Err(error),
        };
        if is_ours {
            let text = read(&file, &about)?;
            return Ok(Some(Held { _lock: file, about, text }));
        }
        if Instant::now() > end {
            return Err(io::Error::other("another login does not let go of it"));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// The folder of a file, for the moment when a name in it has to be on the disk.
struct Folder(File);
impl Folder {
    fn of(path: &Path) -> io::Result<Self> {
        let folder = path.parent().filter(|folder| !folder.as_os_str().is_empty());
        File::open(folder.unwrap_or(Path::new("."))).map(Self)
    }
    fn sync(&self) -> io::Result<()> {
        match self.0.sync_all() {
            // A file system that has no such call for a folder keeps names in another way.
            Err(error) if error.kind() == io::ErrorKind::InvalidInput => Ok(()),
            done => done,
        }
    }
}
/// Write a new file beside another one, to its end on the disk.
fn stage(path: &Path, text: &[u8], mode: u32, owner: Option<(u32, u32)>) -> io::Result<PathBuf> {
    let mut bytes = [0; 8];
    if bu_sys::random_bytes(&mut bytes)? != bytes.len() {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    let mut beside: OsString = path.into();
    beside.push(format!("~{:016x}", u64::from_ne_bytes(bytes)));
    let mut file = OpenOptions::new().write(true).create_new(true).mode(mode & 0o700).open(&beside)?;
    let written = (|| {
        let about = file.metadata()?;
        if let Some(owner) = owner.filter(|owner| (about.uid(), about.gid()) != *owner) {
            fchown(&file, Some(owner.0), Some(owner.1))?;
        }
        file.write_all(text)?;
        file.set_permissions(std::os::unix::fs::PermissionsExt::from_mode(mode))?;
        file.sync_all()
    })();
    match written {
        Ok(()) => Ok(beside.into()),
        Err(error) => {
            let _ = std::fs::remove_file(&beside);
            Err(error)
        }
    }
}

/// Put a new file with secrets in the place of another one, with `owner` as its user and group.
/// When this has worked, the new one is there also after a crash: first its text is on the
/// disk, then it gets the name, and then the folder with the name is on the disk.
pub fn replace(path: &Path, text: &[u8], mode: u32, owner: (u32, u32)) -> io::Result<()> {
    // What cannot be brought to the disk at the end is not begun.
    let folder = Folder::of(path)?;
    let beside = stage(path, text, mode, Some(owner))?;
    std::fs::rename(&beside, path).inspect_err(|_| {
        let _ = std::fs::remove_file(&beside);
    })?;
    folder.sync()
}
/// Do the work of `replace` and leave everything as it is, so that the time until an answer does
/// not tell whether there was something to note.
pub(super) fn pretend(path: &Path, size: usize) {
    let _ = Folder::of(path).and_then(|folder| {
        std::fs::remove_file(stage(path, &vec![b'\n'; size], 0o600, None)?)?;
        folder.sync()
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_logins_take_turns() {
        let folder = std::env::temp_dir().join(format!("bu-pam-turns-{}", std::process::id()));
        std::fs::create_dir(&folder).unwrap();
        let path = folder.join("count");
        std::fs::write(&path, "0").unwrap();
        let about = path.metadata().unwrap();
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    for _ in 0..10 {
                        let held = hold(&path, |_| Ok(())).unwrap().unwrap();
                        let count: u32 = std::str::from_utf8(&held.text.0).unwrap().parse().unwrap();
                        replace(&path, (count + 1).to_string().as_bytes(), 0o600, (about.uid(), about.gid())).unwrap();
                        // Whoever looks never waits, and never sees half a file.
                        assert!(!look(&path, |_| Ok(())).unwrap().unwrap().0.is_empty());
                    }
                });
            }
        });
        assert_eq!(std::fs::read(&path).unwrap(), b"40");
        pretend(&path, 9);
        assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1, "nothing is left beside it");
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
