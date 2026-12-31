//! The messages that wait for another attempt. Each has two files: df and its ID hold
//! the message, and qf and its ID the envelope. The message counts from the moment that
//! the second one has its name, and whoever works on it holds a lock on the first.
use crate::{
    address::{known, Recipient, Stop},
    options,
    relay::Reply,
    report::{Fate, Line},
    rights,
    saved::Saved,
};
use std::{
    ffi::OsStr,
    fs::{self, DirBuilder, File, OpenOptions},
    io::{self, Read, Seek, Write},
    os::{
        fd::AsFd,
        unix::{
            ffi::OsStrExt,
            fs::{chown, fchown, DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt},
        },
    },
    path::{Path, PathBuf},
    sync::atomic::{AtomicU32, Ordering},
};

pub const DIRECTORY: &str = "/var/spool/mqueue-client";
/// The queue of the mail server. Only root and the user that receives mail have it.
pub const SERVER: &str = "/var/spool/mqueue";
/// The first line, and that of an envelope with lines that the first version of this command does
/// not know. What a later one writes stays as it is.
const FIRST: &[u8] = b"Wonderland sendmail 1";
const SECOND: &[u8] = b"Wonderland sendmail 2";
const THIRD: &[u8] = b"Wonderland sendmail 3";
/// The largest envelope. The recipients of a message fill a fourth of a MiB, and the
/// lists that an alias includes can have more.
pub const LIMIT: u64 = 8 << 20;
/// The room that an envelope gets for the reason of a delay.
const ROOM: usize = 16 << 10;

/// Who has the message, while an alias waits that can lead to them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Had {
    /// The addresses that it was sent to after the aliases.
    pub ours: Vec<Vec<u8>>,
    /// The recipients that a mail server of this host took while it was not known whom
    /// their aliases led to. Each stands for all that its alias leads to now.
    pub server: Vec<Vec<u8>>,
    /// Whom the aliases of the others that it took led to then.
    pub led: Vec<Vec<u8>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Envelope {
    pub id: String,
    /// When the message came, in seconds since the epoch.
    pub created: i64,
    pub sender: Vec<u8>,
    pub recipients: Vec<Recipient>,
    pub had: Had,
    /// -N, as RFC 3461 writes it.
    pub notify: Option<String>,
    /// -R: whether a report holds only the header.
    pub headers: Option<bool>,
    /// -V.
    pub key: Vec<u8>,
    /// The letter of -oe, or r for a report that goes to root if postmaster does not get it.
    pub errors: u8,
    /// Why the message is still here.
    pub reason: String,
    /// Whether the sender knows that it is still here.
    pub warned: bool,
    /// Those who have the message, of which the sender does not know yet and wants to.
    pub owed: Vec<(Fate, Line)>,
    /// Why nobody is to get the message until somebody has looked at it.
    pub held: Option<String>,
    /// The senders of the header do not have the names yet that genericstable gives them.
    pub unnamed: Option<Unnamed>,
}

/// What the header of a message gets as soon as its senders have their names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unnamed {
    /// The host behind each address that has none.
    All,
    /// The same only in From, which this command added.
    From,
    Nothing,
}

#[cfg(test)]
thread_local! {
    /// After how many more writes a test ends the run.
    pub static WRITES: std::cell::Cell<usize> = const { std::cell::Cell::new(usize::MAX) };
}
/// The place after each write, where a test can end the run.
fn wrote() {
    #[cfg(test)]
    WRITES.with(|left| {
        assert_ne!(left.replace(left.get().wrapping_sub(1)), 1, "the run ends here");
    });
}

fn wrong(text: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, text)
}

impl Envelope {
    /// The size that it can grow to when it is tried, and leads to `found`. Those take
    /// the place of the recipients that led there. If a mail server gets the message, some
    /// recipients can stay, and `led` is the size of a note about all whom the others lead to.
    pub fn room(&self, found: &[Stop], led: usize) -> usize {
        let line = |to: &Recipient| {
            let failed = to.failed.as_ref();
            to.address.len()
                + 2
                + 2 * usize::from(to.plain)
                + to.notify.as_ref().map_or(0, |n| n.len() + 2)
                + to.original.as_ref().map_or(0, |o| o.len() + 2)
                + failed.map_or(0, |r| r.to_string().len() + 2)
        };
        let old: usize = self.recipients.iter().map(line).sum();
        let new = found.iter().map(|stop| {
            // Somebody else can wait for it, and what it is called comes beside that.
            let name = match &stop.0.source {
                Some(_) => known(stop).map_or(0, |name| name.len() + 2),
                None => 0,
            };
            line(&stop.0).max(line(stop.0.waiting())) + name
        });
        let new: usize = new.sum();
        // What the sender is to hear of them.
        let owes = |to: &Recipient| match crate::wants(self, to, "SUCCESS") {
            true => to.address.len() + 2 + to.original.as_ref().map_or(0, |o| o.len() + 2),
            false => 0,
        };
        let theirs: usize = self.recipients.iter().map(owes).sum();
        let owed = theirs.max(found.iter().map(|(to, _)| owes(to)).sum());
        // The new reason comes in place of the old one too.
        let rest = self.encode().len() - old - self.reason.len();
        rest + new.max(old + led) + owed + ROOM
    }

    fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        let mut line = |key: u8, value: &[u8]| {
            out.push(key);
            out.extend_from_slice(value);
            out.push(b'\n');
        };
        // The wishes of a mail server's client about one recipient, and the reports that are owed.
        let wishes = |to: &Recipient| to.notify.is_some() || to.original.is_some();
        let first = match self.owed.is_empty() && !self.recipients.iter().any(wishes) {
            _ if self.held.is_some() || self.unnamed.is_some() => THIRD,
            true => FIRST,
            false => SECOND,
        };
        line(first[0], &first[1..]);
        line(b'T', self.created.to_string().as_bytes());
        line(b'S', &self.sender);
        for recipient in &self.recipients {
            // These belong to the recipient of the next line.
            if recipient.plain {
                line(b'I', b"");
            }
            if let Some(notify) = &recipient.notify {
                line(b'n', notify.as_bytes());
            }
            if let Some(original) = &recipient.original {
                line(b'o', original);
            }
            if let Some(reply) = &recipient.failed {
                line(b'F', reply.to_string().as_bytes());
            }
            line(
                match recipient {
                    Recipient { last: true, .. } => b'P',
                    Recipient { direct: true, .. } => b'D',
                    _ => b'R',
                },
                &recipient.address,
            );
        }
        for address in &self.had.ours {
            line(b'A', address);
        }
        for address in &self.had.server {
            line(b'B', address);
        }
        for address in &self.had.led {
            line(b'C', address);
        }
        for (fate, one) in &self.owed {
            if let Some(original) = &one.original {
                line(b'o', original);
            }
            line(if *fate == Fate::Delivered { b'd' } else { b'r' }, &one.address);
        }
        if let Some(notify) = &self.notify {
            line(b'N', notify.as_bytes());
        }
        if let Some(headers) = self.headers {
            line(b'H', if headers { b"1" } else { b"0" });
        }
        line(b'V', &self.key);
        line(b'E', &[self.errors]);
        if self.warned {
            line(b'W', b"");
        }
        if let Some(reason) = &self.held {
            line(b'Q', reason.replace(char::is_control, " ").as_bytes());
        }
        if let Some(unnamed) = self.unnamed {
            line(b'G', match unnamed {
                Unnamed::All => b"a",
                Unnamed::From => b"f",
                Unnamed::Nothing => b"n",
            });
        }
        line(b'M', self.reason.replace(char::is_control, " ").as_bytes());
        line(b'.', b"");
        out
    }

    fn decode(id: &str, text: &[u8]) -> io::Result<Self> {
        let mut lines = text.split(|&b| b == b'\n');
        match lines.next() {
            Some(FIRST | SECOND | THIRD) => {}
            Some(line) if line.starts_with(b"Wonderland sendmail ") => {
                return Err(wrong("the file of a newer sendmail, which this one leaves alone"));
            }
            _ => return Err(wrong("the file of another mail program")),
        }
        let mut envelope = Self {
            id: id.into(),
            created: 0,
            sender: Vec::new(),
            recipients: Vec::new(),
            had: Had::default(),
            notify: None,
            headers: None,
            key: Vec::new(),
            errors: b'p',
            reason: String::new(),
            warned: false,
            owed: Vec::new(),
            held: None,
            unnamed: None,
        };
        let string = |v: &[u8]| String::from_utf8_lossy(v).into_owned();
        let (mut failed, mut plain) = (None, false);
        let (mut notify, mut original) = (None, None);
        for line in lines {
            let Some((key, value)) = line.split_first() else {
                break;
            };
            match key {
                b'T' => {
                    envelope.created = string(value).parse().map_err(|_| wrong("a wrong time"))?;
                }
                b'S' => envelope.sender = value.to_vec(),
                b'R' | b'D' | b'P' => envelope.recipients.push(Recipient {
                    failed: failed.take(),
                    last: *key == b'P',
                    plain: std::mem::take(&mut plain),
                    notify: notify.take(),
                    original: original.take(),
                    ..Recipient::new(value.to_vec(), *key != b'R')
                }),
                b'd' | b'r' => envelope.owed.push((
                    if *key == b'd' { Fate::Delivered } else { Fate::Relayed },
                    Line {
                        address: value.to_vec(),
                        reply: None,
                        original: original.take(),
                    },
                )),
                b'I' => plain = true,
                b'n' => notify = Some(options::notify(value).map_err(|_| wrong("a wrong line"))?),
                b'o' if options::original(value) => original = Some(value.to_vec()),
                b'W' => envelope.warned = true,
                b'Q' => envelope.held = Some(string(value).replace(char::is_control, " ")),
                b'G' => {
                    envelope.unnamed = Some(match value {
                        b"a" => Unnamed::All,
                        b"f" => Unnamed::From,
                        b"n" => Unnamed::Nothing,
                        _ => return Err(wrong("a wrong line")),
                    });
                }
                b'F' => {
                    let text = string(value);
                    let (code, text) = text.split_once(' ').unwrap_or((&text, ""));
                    let code = code.parse().map_err(|_| wrong("a wrong line"))?;
                    failed = Some(Reply {
                        code,
                        text: text.replace(char::is_control, " "),
                        remote: false,
                    });
                }
                b'A' => envelope.had.ours.push(value.to_vec()),
                b'B' => envelope.had.server.push(value.to_vec()),
                b'C' => envelope.had.led.push(value.to_vec()),
                b'N' => envelope.notify = Some(string(value)),
                b'H' => envelope.headers = Some(value == b"1"),
                b'V' => envelope.key = value.to_vec(),
                b'E' => envelope.errors = value.first().copied().unwrap_or(b'p'),
                // Whoever may write to the directory can write this, and mailq shows it.
                b'M' => envelope.reason = string(value).replace(char::is_control, " "),
                b'.' if value.is_empty() => return Ok(envelope),
                _ => return Err(wrong("a wrong line")),
            }
        }
        Err(wrong("the file has no end"))
    }
}

/// Open a file that a user of the directory made, and nothing that a link leads to.
fn open(path: &Path) -> io::Result<File> {
    let flags = (bu_sys::OpenFlags::NOFOLLOW | bu_sys::OpenFlags::NONBLOCK) as i32;
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(flags)
        .open(path)?;
    let known = file.metadata()?;
    if known.is_file() && known.nlink() == 1 {
        Ok(file)
    } else {
        Err(wrong("not a plain file with one name"))
    }
}

/// A queue ID as the original forms it: the time in base 60, two digits that differ for
/// each ID of a process, and the process.
pub fn id(seconds: i64) -> io::Result<String> {
    static GIVEN: AtomicU32 = AtomicU32::new(0);
    const DIGITS: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwx";
    let digit = |n: i64| char::from(DIGITS[n.rem_euclid(60) as usize]);
    let mut out = String::new();
    let part = |format| -> io::Result<i64> {
        crate::moment(seconds, format, true)?
            .parse()
            .map_err(|_| wrong("a wrong time"))
    };
    out.push(digit(part("%Y")? - 1900));
    out.push(digit(part("%m")? - 1));
    for format in ["%d", "%H", "%M", "%S"] {
        out.push(digit(part(format)?));
    }
    let more = i64::from(GIVEN.fetch_add(1, Ordering::Relaxed));
    out.extend([digit(more / 60), digit(more)]);
    Ok(format!("{out}{:06}", std::process::id()))
}

pub struct Queue {
    pub directory: PathBuf,
}

impl Queue {
    fn path(&self, kind: &str, id: &str) -> PathBuf {
        self.directory.join(format!("{kind}{id}"))
    }

    fn sync(&self) -> io::Result<()> {
        File::open(&self.directory)?.sync_all()
    }

    /// Make the directory, if root asks for it and there is none. That of a server is also for
    /// the user that receives mail.
    pub fn prepare(&self, server: bool) -> io::Result<()> {
        if self.directory.exists() || bu_sys::user_ids().1 != 0 {
            return Ok(());
        }
        DirBuilder::new()
            .mode(0o700)
            .recursive(true)
            .create(&self.directory)?;
        if server {
            if let Some(user) = rights::usual() {
                chown(&self.directory, None, Some(user.gid))?;
                fs::set_permissions(&self.directory, fs::Permissions::from_mode(0o770))?;
            }
        }
        Ok(())
    }

    /// Keep a message. After this it waits also when the system stops.
    pub fn keep(&self, envelope: &Envelope, message: &mut Saved) -> io::Result<()> {
        self.prepare(self.directory == Path::new(SERVER))?;
        let path = self.path("df", &envelope.id);
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)?;
        let kept = message
            .copy(&mut file, true)
            .and_then(|()| file.sync_all())
            .and_then(|()| {
                wrote();
                self.write(envelope)
            });
        if kept.is_err() {
            let _ = fs::remove_file(path);
        }
        kept
    }

    /// Write the envelope, in place of an earlier one.
    pub fn write(&self, envelope: &Envelope) -> io::Result<()> {
        self.replace(self.begin(&envelope.id)?, envelope)
    }

    /// Make the file of a new envelope. It belongs to the user whose message it is, also
    /// when root tries the messages of all users.
    fn begin(&self, id: &str) -> io::Result<File> {
        let part = self.path("tf", id);
        let _ = fs::remove_file(&part);
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&part)?;
        let own = || {
            let message = fs::symlink_metadata(self.path("df", id))?;
            if message.uid() != file.metadata()?.uid() {
                fchown(&file, Some(message.uid()), Some(message.gid()))?;
            }
            Ok(())
        };
        own().inspect_err(|_: &io::Error| self.forget(id))?;
        Ok(file)
    }

    /// Take the room for a new envelope before a message is delivered. When the disk is
    /// full or cannot be written, nobody can note who has the message, and each run of
    /// the queue would send it again. `room` is the size of the largest envelope that can
    /// follow.
    pub fn reserve(&self, envelope: &Envelope, room: usize) -> io::Result<File> {
        let mut file = self.begin(&envelope.id)?;
        let room = vec![b'\n'; room];
        file.write_all(&room)
            .and_then(|()| file.sync_all())
            .inspect_err(|_| self.forget(&envelope.id))?;
        wrote();
        Ok(file)
    }

    /// Put an envelope into the file that `reserve` made, and that in the earlier one's place.
    pub fn replace(&self, mut file: File, envelope: &Envelope) -> io::Result<()> {
        let mut write = || {
            let text = envelope.encode();
            if text.len() as u64 > LIMIT {
                return Err(wrong("too many recipients"));
            }
            file.rewind()?;
            file.write_all(&text)?;
            file.set_len(text.len() as u64)?;
            file.sync_all()?;
            let id = &envelope.id;
            fs::rename(self.path("tf", id), self.path("qf", id))?;
            wrote();
            self.sync()
        };
        write().inspect_err(|_| self.forget(&envelope.id))
    }

    /// Remove the file of an envelope that does not take the other's place.
    fn forget(&self, id: &str) {
        let _ = fs::remove_file(self.path("tf", id));
    }

    pub fn remove(&self, id: &str) -> io::Result<()> {
        self.forget(id);
        fs::remove_file(self.path("qf", id))?;
        wrote();
        fs::remove_file(self.path("df", id))?;
        wrote();
        Ok(())
    }

    /// The IDs of the messages, oldest first.
    pub fn list(&self) -> io::Result<Vec<String>> {
        let mut found = Vec::new();
        for entry in fs::read_dir(&self.directory)? {
            let name = entry?.file_name();
            let id = name.as_bytes().strip_prefix(b"qf").unwrap_or_default();
            if !id.is_empty() && id.iter().all(u8::is_ascii_alphanumeric) {
                found.push(String::from_utf8_lossy(id).into_owned());
            }
        }
        found.sort();
        Ok(found)
    }

    pub fn envelope(&self, id: &str) -> io::Result<Envelope> {
        Self::read(id, open(&self.path("qf", id))?)
    }

    fn read(id: &str, file: File) -> io::Result<Envelope> {
        let mut text = Vec::new();
        file.take(LIMIT).read_to_end(&mut text)?;
        Envelope::decode(id, &text)
    }

    /// The size of the message without its header, and whether somebody works on it.
    pub fn state(&self, id: &str) -> io::Result<(u64, bool)> {
        let mut file = open(&self.path("df", id))?;
        let mut start = Vec::new();
        Read::by_ref(&mut file).take(1 << 17).read_to_end(&mut start)?;
        let header = start.windows(2).position(|two| two == b"\n\n").map_or(0, |at| at + 2);
        let busy = bu_sys::lock_exclusive(file.as_fd())
            .is_err_and(|e| e.kind() == io::ErrorKind::WouldBlock);
        Ok((file.metadata()?.len().saturating_sub(header as u64), busy))
    }

    /// Take a message to deliver it. There is none if somebody else has it, or had it.
    pub fn take(&self, id: &str) -> io::Result<Option<(Envelope, Saved, File)>> {
        let path = self.path("df", id);
        let file = open(&path)?;
        if let Err(e) = bu_sys::lock_exclusive(file.as_fd()) {
            return if e.kind() == io::ErrorKind::WouldBlock {
                Ok(None)
            } else {
                Err(e)
            };
        }
        let control = match open(&self.path("qf", id)) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            control => control?,
        };
        // Whoever made one of the files must have made the other.
        if control.metadata()?.uid() != file.metadata()?.uid() {
            return Err(wrong("its two files belong to different users"));
        }
        let message = Saved::open(file.try_clone()?)?;
        Ok(Some((Self::read(id, control)?, message, file)))
    }
}

/// Whether a text has the part that -qI, -qR, or -qS names.
pub fn has(text: &[u8], part: &OsStr) -> bool {
    let part = part.as_bytes();
    part.is_empty()
        || text
            .windows(part.len())
            .any(|w| w.eq_ignore_ascii_case(part))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::address::Place;

    #[test]
    fn an_envelope_survives_and_a_foreign_file_does_not() {
        let directory = std::env::temp_dir().join(format!("sendmail-queue-{}", std::process::id()));
        fs::create_dir(&directory).unwrap();
        let queue = Queue {
            directory: directory.clone(),
        };
        let to = |address: &str, direct| Recipient::new(address.into(), direct);
        let failed = Recipient {
            failed: Some(Reply::ours(554, "5.2.4 /a \"b\": no")),
            ..to("two@b", true)
        };
        let envelope = Envelope {
            id: id(1_798_170_731).unwrap(),
            created: 1_798_170_731,
            sender: b"me@here".to_vec(),
            recipients: vec![
                to("one@a", false),
                failed,
                to("two@b", true),
                Recipient {
                    plain: true,
                    notify: Some("SUCCESS,DELAY".into()),
                    original: Some(b"rfc822;six+2B@b".to_vec()),
                    ..to("six@b", true)
                },
            ],
            had: Had {
                ours: vec![b"three@c".to_vec()],
                server: vec![b"four".to_vec()],
                led: vec![b"five@c".to_vec()],
            },
            notify: Some("NEVER".into()),
            headers: Some(true),
            key: b"k".to_vec(),
            errors: b'm',
            reason: "Connection refused\nX".into(),
            warned: true,
            held: Some("odd one".into()),
            unnamed: Some(Unnamed::From),
            owed: vec![
                (
                    Fate::Delivered,
                    Line {
                        address: b"seven@d".to_vec(),
                        reply: None,
                        original: Some(b"rfc822;seven".to_vec()),
                    },
                ),
                (Fate::Relayed, Line { address: b"eight@d".to_vec(), ..Line::default() }),
            ],
        };
        // The time that the original's 6BP3qB stands for.
        assert!(envelope.id.starts_with("6BP3qB0"), "{}", envelope.id);
        let mut message = Saved::from(b"Subject: s\n\nbody\n").unwrap();
        queue.keep(&envelope, &mut message).unwrap();
        assert_eq!(queue.list().unwrap(), std::slice::from_ref(&envelope.id));
        let (mut read, saved, held) = queue.take(&envelope.id).unwrap().unwrap();
        assert_eq!(std::mem::take(&mut read.reason), "Connection refused X");
        assert_eq!(
            read,
            Envelope {
                reason: String::new(),
                ..envelope.clone()
            }
        );
        assert_eq!(saved.size, 17);
        assert!(queue.take(&envelope.id).unwrap().is_none(), "taken twice");
        // A list of an alias can be longer than all that was there before.
        let member = |i| (to(&format!("member{i}@far.example"), true), Ok(Place::Away));
        let found: Vec<_> = (0..5000).map(member).collect();
        let file = queue.reserve(&envelope, envelope.room(&found, 0)).unwrap();
        assert_eq!(queue.envelope(&envelope.id).unwrap().recipients.len(), 4);
        read.recipients = found.into_iter().map(|(r, _)| r).collect();
        read.reason = "Deferred".into();
        assert!(file.metadata().unwrap().len() as usize >= read.encode().len());
        queue.replace(file, &read).unwrap();
        assert_eq!(queue.envelope(&envelope.id).unwrap(), read);
        drop((saved, held));

        let first = |envelope: &Envelope| envelope.encode()[..FIRST.len()].to_vec();
        assert_eq!(first(&envelope), THIRD);
        read.held = None;
        assert_eq!(first(&read), THIRD);
        read.unnamed = None;
        assert_eq!(first(&read), SECOND);
        // The first version reads what has nothing new.
        read.owed.clear();
        assert_eq!(first(&read), FIRST);
        let newer = Envelope::decode("X", b"Wonderland sendmail 4\nT1\n.\n").unwrap_err();
        assert!(newer.to_string().contains("newer"));

        fs::write(directory.join("qfX1"), "V8\nT1\n").unwrap();
        fs::write(directory.join("dfX1"), "").unwrap();
        assert!(queue.take("X1").is_err());
        fs::hard_link(directory.join("dfX1"), directory.join("dfX2")).unwrap();
        fs::write(directory.join("qfX2"), "").unwrap();
        assert!(queue.take("X2").is_err());
        queue.remove(&envelope.id).unwrap();
        assert_eq!(queue.list().unwrap(), ["X1", "X2"]);
        fs::remove_dir_all(directory).unwrap();
    }

    /// What fits once goes on to fit, however often the relay is away.
    #[test]
    fn those_who_wait_count_once() {
        let member = |i| Recipient::new(format!("{i:0>250}@far.example").into_bytes(), true);
        let found: Vec<_> = (0..20_000).map(|i| (member(i), Ok(Place::Away))).collect();
        let mut envelope = Envelope {
            id: "X1".into(),
            created: 1,
            sender: b"me@here".to_vec(),
            recipients: vec![Recipient::new(b"team".to_vec(), false)],
            had: Had::default(),
            notify: None,
            headers: None,
            key: Vec::new(),
            errors: b'm',
            reason: String::new(),
            warned: false,
            owed: Vec::new(),
            held: None,
            unnamed: None,
        };
        let first = envelope.room(&found, 0);
        assert!((5 << 20..LIMIT as usize).contains(&first), "{first}");
        envelope.recipients = found.iter().map(|(to, _)| to.clone()).collect();
        envelope.reason = "Deferred: Connection refused".into();
        assert!((envelope.encode().len()..=first).contains(&envelope.room(&found, 0)));
        // All of them can get the message at once, and the sender wants to hear of each.
        envelope.notify = Some("SUCCESS".into());
        let room = envelope.room(&found, 0);
        envelope.recipients.clear();
        let line = |(to, _): &Stop| Line { address: to.address.clone(), ..Line::default() };
        envelope.owed = found.iter().map(|stop| (Fate::Relayed, line(stop))).collect();
        envelope.had.ours = found.iter().filter_map(known).collect();
        assert!((envelope.encode().len()..LIMIT as usize * 2).contains(&room), "{room}");
    }
}
