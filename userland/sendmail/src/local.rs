//! Delivery to the mailboxes of this host, which are mbox(5) files.
use crate::{address::named, message, relay::Reply, saved::Saved};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, BufWriter, Write},
    os::{
        fd::AsFd,
        unix::fs::{fchown, DirBuilderExt, MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime},
};

pub const DIRECTORY: &str = "/var/mail";
/// How long to wait for another program that has the mailbox, and the age at which a
/// lock file is one that somebody left behind.
pub const WAIT: Duration = Duration::from_secs(30);
const STALE: Duration = Duration::from_secs(300);

pub struct Owner<'a> {
    pub name: &'a [u8],
    pub uid: u32,
    pub gid: u32,
}

/// Why a mailbox did not get the message.
pub enum Trouble {
    /// This user may not write there. Somebody else may.
    Denied(Reply),
    Other(Reply),
}

fn trouble(path: &Path, what: &str) -> Trouble {
    Trouble::Other(Reply::ours(
        451,
        &format!("4.2.0 {}: {what}", path.display()),
    ))
}

fn failed(path: &Path, error: &io::Error) -> Trouble {
    let reply = Reply::ours(451, &format!("4.2.0 {}", named(path, error)));
    if error.kind() == io::ErrorKind::PermissionDenied {
        Trouble::Denied(reply)
    } else {
        Trouble::Other(reply)
    }
}

/// The longest lock file. Some programs write their process ID into it. A longer file is
/// something else, such as the mailbox of an account that is gone.
const LONGEST: u64 = 100;

/// The lock file that mail readers look for, beside the mailbox.
struct Lock(Option<PathBuf>);
impl Lock {
    fn take(path: PathBuf) -> Result<Self, Trouble> {
        let start = Instant::now();
        loop {
            let made = OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&path);
            let error = match made {
                Ok(_) => return Ok(Self(Some(path))),
                Err(e) => e,
            };
            match error.kind() {
                io::ErrorKind::AlreadyExists => {}
                // A user can own a mailbox in a directory where others make the files.
                io::ErrorKind::PermissionDenied => return Ok(Self(None)),
                _ => return Err(failed(&path, &error)),
            }
            let old = fs::symlink_metadata(&path).is_ok_and(|known| {
                let age = known
                    .modified()
                    .map(|made| SystemTime::now().duration_since(made));
                known.is_file()
                    && known.len() <= LONGEST
                    && age.is_ok_and(|age| age.is_ok_and(|age| age > STALE))
            });
            if start.elapsed() > WAIT {
                return Err(trouble(&path, "the mailbox is locked"));
            }
            if !old || fs::remove_file(&path).is_err() {
                std::thread::sleep(Duration::from_millis(200));
            }
        }
    }
}
impl Drop for Lock {
    fn drop(&mut self) {
        if let Some(path) = &self.0 {
            let _ = fs::remove_file(path);
        }
    }
}

/// Lock an open file, and say whether `path` still leads to it. A mail reader that writes the
/// file again leaves the name to a new one, and what goes into the old one is lost.
fn held(path: &Path, file: &File, start: Instant) -> io::Result<bool> {
    let locked = bu_sys::lock_exclusive(file.as_fd());
    let same = file.metadata().and_then(|open| {
        let named = fs::symlink_metadata(path)?;
        Ok((open.dev(), open.ino()) == (named.dev(), named.ino()))
    });
    match locked {
        Ok(()) if same.is_ok_and(|same| same) => return Ok(true),
        Err(e) if e.kind() != io::ErrorKind::WouldBlock => return Err(e),
        _ => {}
    }
    if start.elapsed() > WAIT {
        let text = "somebody else has it locked";
        return Err(io::Error::new(io::ErrorKind::WouldBlock, text));
    }
    std::thread::sleep(Duration::from_millis(50));
    Ok(false)
}

fn open(path: &Path, owner: &Owner<'_>) -> Result<File, Trouble> {
    let flags = (bu_sys::OpenFlags::NOFOLLOW | bu_sys::OpenFlags::NONBLOCK) as i32;
    let mut options = OpenOptions::new();
    options.append(true).custom_flags(flags).mode(0o600);
    let own = bu_sys::user_ids().1;
    let file = match options.open(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            if own != 0 && own != owner.uid {
                let what = io::Error::from(io::ErrorKind::PermissionDenied);
                return Err(failed(path, &what));
            }
            let file = options
                .create_new(true)
                .open(path)
                .map_err(|e| failed(path, &e))?;
            if own == 0 {
                fchown(&file, Some(owner.uid), Some(owner.gid)).map_err(|e| failed(path, &e))?;
            }
            file
        }
        file => file.map_err(|e| failed(path, &e))?,
    };
    let known = file.metadata().map_err(|e| failed(path, &e))?;
    if !known.is_file() || known.nlink() != 1 {
        return Err(trouble(path, "not a plain file with one name"));
    }
    if known.uid() != owner.uid {
        return Err(trouble(path, "the file belongs to another user"));
    }
    Ok(file)
}

/// Add the message to the mailbox, all of it or nothing.
pub fn deliver(
    directory: &Path,
    owner: &Owner<'_>,
    sender: &[u8],
    message: &mut Saved,
) -> Result<(), Trouble> {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
    if !directory.exists() && bu_sys::user_ids().1 == 0 {
        let made = fs::DirBuilder::new().mode(0o755).create(directory);
        made.map_err(|e| failed(directory, &e))?;
    }
    let path = directory.join(OsStr::from_bytes(owner.name));
    let lock = [owner.name, b".lock"].concat();
    // An account can have that name, and then the file is its mailbox.
    let _lock = match bu_sys::acl::user_id(&lock) {
        Some(_) => None,
        None => Some(Lock::take(directory.join(OsStr::from_bytes(&lock)))?),
    };
    let start = Instant::now();
    let mut file = loop {
        let file = open(&path, owner)?;
        if held(&path, &file, start).map_err(|e| failed(&path, &e))? {
            break file;
        }
    };
    let end = file.metadata().map_err(|e| failed(&path, &e))?.len();
    let written = mend(&path, &mut file, end).and_then(|()| write(&mut file, sender, message));
    written.and_then(|()| file.sync_all()).map_err(|e| {
        let _ = file.set_len(end);
        trouble(&path, &bu_diag::file_error(&e))
    })
}

/// The line that begins a message in a mailbox, and what a program gets first.
pub fn envelope_line(out: &mut dyn Write, sender: &[u8]) -> io::Result<()> {
    out.write_all(&[b"From ", known(sender), b" "].concat())?;
    writeln!(out, "{}", crate::now("%a %b %e %H:%M:%S %Y")?)
}
fn known(sender: &[u8]) -> &[u8] {
    if sender.is_empty() {
        b"MAILER-DAEMON"
    } else {
        sender
    }
}

/// Add the message to a file that an alias or a .forward file names, all of it or nothing.
pub fn add(path: &Path, sender: &[u8], message: &mut Saved) -> io::Result<()> {
    let wrong = |what| Err(io::Error::new(io::ErrorKind::InvalidInput, what));
    let flags = (bu_sys::OpenFlags::NOFOLLOW | bu_sys::OpenFlags::NONBLOCK) as i32;
    let mut options = OpenOptions::new();
    let options = options.append(true).create(true).custom_flags(flags);
    let start = Instant::now();
    let mut file = loop {
        let file = options.mode(0o640).open(path)?;
        let known = file.metadata()?;
        if !known.is_file() || known.nlink() > 1 {
            return wrong("not a plain file with one name");
        }
        // Text that a stranger chooses must not become a program.
        if known.mode() & 0o6111 != 0 {
            return wrong("the file is a program");
        }
        if held(path, &file, start)? {
            break file;
        }
    };
    let end = file.metadata()?.len();
    let written = mend(path, &mut file, end).and_then(|()| write(&mut file, sender, message));
    written.and_then(|()| file.sync_all()).inspect_err(|_| {
        let _ = file.set_len(end);
    })
}

/// End the line that somebody who was killed in the middle left, or this message would become a
/// part of that one. Where the end cannot be seen, as in a file that the user may write and not
/// read, an empty line comes first in any case.
fn mend(path: &Path, file: &mut File, end: u64) -> io::Result<()> {
    use std::os::unix::fs::FileExt;
    let mut last = [0];
    let mut seen = |at| File::open(path).and_then(|file| file.read_exact_at(&mut last, at));
    if end == 0 || seen(end - 1).is_ok() && last == *b"\n" {
        return Ok(());
    }
    file.write_all(b"\n\n")
}

fn write(file: &mut File, sender: &[u8], message: &mut Saved) -> io::Result<()> {
    let mut out = BufWriter::new(file);
    envelope_line(&mut out, sender)?;
    out.write_all(&[b"Return-Path: <", known(sender), b">\n"].concat())?;
    let mut text = message.text()?;
    let (mut continued, mut inside) = (false, false);
    while let Some(line) = message::line(&mut text, true, &mut continued, 65536)? {
        // A line that starts so would begin another message.
        if !inside && line.starts_with(b"From ") {
            out.write_all(b">")?;
        }
        out.write_all(&line)?;
        if !continued {
            out.write_all(b"\n")?;
        }
        inside = continued;
    }
    if inside {
        out.write_all(b"\n")?;
    }
    out.write_all(b"\n")?;
    out.flush()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// A mail reader has the lock, and puts another file in the place of this one.
    #[test]
    fn a_file_that_was_replaced_gets_the_message() {
        let path = std::env::temp_dir().join(format!("sendmail-new-{}", std::process::id()));
        let new = path.with_extension("new");
        fs::write(&path, "old\n").unwrap();
        fs::write(&new, "new\n").unwrap();
        let old = File::open(&path).unwrap();
        bu_sys::lock_exclusive(old.as_fd()).unwrap();
        std::thread::scope(|scope| {
            let done = scope.spawn(|| {
                let mut message = Saved::from(b"Subject: s\n\nbody\n").unwrap();
                add(&path, b"me", &mut message)
            });
            std::thread::sleep(Duration::from_millis(300));
            fs::rename(&new, &path).unwrap();
            drop(old);
            done.join().unwrap().unwrap();
        });
        let text = fs::read_to_string(&path).unwrap();
        fs::remove_file(&path).unwrap();
        assert!(text.starts_with("new\nFrom me "), "{text}");
    }

    #[test]
    fn mailboxes_keep_what_they_have() {
        let directory = std::env::temp_dir().join(format!("sendmail-box-{}", std::process::id()));
        fs::create_dir(&directory).unwrap();
        let path = directory.join("me");
        let owner = Owner {
            name: b"me",
            uid: bu_sys::user_ids().1,
            gid: bu_sys::effective_gid(),
        };
        let mut message = Saved::from(b"Subject: s\n\nFrom here\n>From there\nend").unwrap();
        let mut send = |sender: &[u8]| deliver(&directory, &owner, sender, &mut message);
        assert!(send(b"a@b").is_ok());
        assert_eq!(
            fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        assert!(send(b"").is_ok());
        let text = fs::read_to_string(&path).unwrap();
        let second = text.rfind("\n\nFrom MAILER-DAEMON ").unwrap() + 2;
        assert!(text.starts_with("From a@b "));
        // A delivery that was killed in the middle costs the next message nothing.
        fs::write(&path, format!("{text}From c@d x\nSubj")).unwrap();
        assert!(send(b"e@f").is_ok());
        let whole = fs::read_to_string(&path).unwrap();
        assert!(whole.contains("\nSubj\n\nFrom e@f "), "{whole}");
        // The same in a file that can be written and not read.
        fs::write(&path, format!("{text}From c@d x\nSubj")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o200)).unwrap();
        assert!(send(b"e@f").is_ok());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        let whole = fs::read_to_string(&path).unwrap();
        assert!(whole.contains("\nSubj\n\nFrom e@f "), "{whole}");
        fs::write(&path, &text).unwrap();
        let body = "\nReturn-Path: <a@b>\nSubject: s\n\n>From here\n>From there\nend\n\n";
        assert!(text[..second].ends_with(body), "{text}");
        assert_eq!(fs::read_dir(&directory).unwrap().count(), 1);

        // Somebody left the lock behind.
        let lock = File::create(directory.join("me.lock")).unwrap();
        lock.set_modified(SystemTime::now() - 2 * STALE).unwrap();
        fs::copy(&path, directory.join("kept")).unwrap();
        assert!(send(b"a@b").is_ok());
        assert!(!directory.join("me.lock").exists());
        fs::rename(directory.join("kept"), &path).unwrap();

        // A link leads to a file of somebody else's choice.
        fs::rename(&path, directory.join("other")).unwrap();
        std::os::unix::fs::symlink("other", &path).unwrap();
        assert!(send(b"a@b").is_err());
        fs::remove_file(&path).unwrap();
        fs::hard_link(directory.join("other"), &path).unwrap();
        assert!(send(b"a@b").is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), text);
        fs::remove_dir_all(directory).unwrap();
    }
}
