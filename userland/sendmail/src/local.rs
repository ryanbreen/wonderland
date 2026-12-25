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
const WAIT: Duration = Duration::from_secs(30);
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
            let old = fs::symlink_metadata(&path)
                .and_then(|m| m.modified())
                .is_ok_and(|made| {
                    SystemTime::now()
                        .duration_since(made)
                        .is_ok_and(|d| d > STALE)
                });
            if old {
                let _ = fs::remove_file(&path);
            } else if start.elapsed() > WAIT {
                return Err(trouble(&path, "the mailbox is locked"));
            }
            std::thread::sleep(Duration::from_millis(if old { 1 } else { 200 }));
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
    let _lock = Lock::take(directory.join(OsStr::from_bytes(&[owner.name, b".lock"].concat())))?;
    let start = Instant::now();
    let mut file = loop {
        let file = open(&path, owner)?;
        let held = bu_sys::lock_exclusive(file.as_fd());
        // A mail reader that rewrote the mailbox left the name to a new file.
        let same = file.metadata().and_then(|open| {
            let named = fs::symlink_metadata(&path)?;
            Ok((open.dev(), open.ino()) == (named.dev(), named.ino()))
        });
        match held {
            Ok(()) if same.as_ref().is_ok_and(|same| *same) => break file,
            Err(e) if e.kind() != io::ErrorKind::WouldBlock => return Err(failed(&path, &e)),
            _ if start.elapsed() > WAIT => return Err(trouble(&path, "the mailbox is locked")),
            _ => std::thread::sleep(Duration::from_millis(50)),
        }
    };
    let end = file.metadata().map_err(|e| failed(&path, &e))?.len();
    let written = write(&mut file, sender, message).and_then(|()| file.sync_all());
    written.map_err(|e| {
        let _ = file.set_len(end);
        trouble(&path, &bu_diag::file_error(&e))
    })
}

fn write(file: &mut File, sender: &[u8], message: &mut Saved) -> io::Result<()> {
    let sender = if sender.is_empty() {
        b"MAILER-DAEMON"
    } else {
        sender
    };
    let mut out = BufWriter::new(file);
    out.write_all(b"From ")?;
    out.write_all(sender)?;
    writeln!(out, " {}", crate::now("%a %b %e %H:%M:%S %Y")?)?;
    out.write_all(&[b"Return-Path: <", sender, b">\n"].concat())?;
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
        let body = "\nReturn-Path: <a@b>\nSubject: s\n\n>From here\n>From there\nend\n\n";
        assert!(text[..second].ends_with(body), "{text}");
        assert_eq!(fs::read_dir(&directory).unwrap().count(), 1);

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
