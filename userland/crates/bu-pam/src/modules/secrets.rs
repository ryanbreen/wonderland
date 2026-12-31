//! A file with secrets that each login changes: a one-time code is good once only if no other
//! login reads the file between the code and the note that it was used.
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

/// The file, which nobody else changes as long as this is here.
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

/// Read the file, if there is one, and `is_good` has nothing against it.
pub(super) fn hold(path: &Path, is_good: impl Fn(&Metadata) -> Result<(), String>) -> io::Result<Option<Held>> {
    let end = Instant::now() + PATIENCE;
    loop {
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
        // LOCK_EX and LOCK_NB. The name can have gone to a new file before the lock was free.
        let is_ours = match bu_sys::process::flock(file.as_fd(), 2 | 4) {
            Ok(()) => std::fs::metadata(path).is_ok_and(|now| (now.dev(), now.ino()) == (about.dev(), about.ino())),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => false,
            Err(error) => return Err(error),
        };
        if is_ours {
            let mut text = Secret(Vec::with_capacity(about.len().min(MOST) as usize + 1));
            (&file).take(MOST + 1).read_to_end(&mut text.0)?;
            if text.0.len() as u64 > MOST {
                return Err(io::ErrorKind::FileTooLarge.into());
            }
            return Ok(Some(Held { _lock: file, about, text }));
        }
        if Instant::now() > end {
            return Err(io::Error::other("another login does not let go of it"));
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Put a new file with secrets in the place of another one, with `owner` as its user and group.
pub fn replace(path: &Path, text: &[u8], mode: u32, owner: (u32, u32)) -> io::Result<()> {
    let mut bytes = [0; 8];
    if bu_sys::random_bytes(&mut bytes)? != bytes.len() {
        return Err(io::ErrorKind::UnexpectedEof.into());
    }
    let mut beside: OsString = path.into();
    beside.push(format!("~{:016x}", u64::from_ne_bytes(bytes)));
    let written = (|| {
        let mut file = OpenOptions::new().write(true).create_new(true).mode(mode & 0o700).open(&beside)?;
        let about = file.metadata()?;
        if (about.uid(), about.gid()) != owner {
            fchown(&file, Some(owner.0), Some(owner.1))?;
        }
        file.write_all(text)?;
        file.set_permissions(std::os::unix::fs::PermissionsExt::from_mode(mode))?;
        // A code that was used must stay used after a crash.
        file.sync_all()?;
        std::fs::rename(&beside, path)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&beside);
    }
    written
}
