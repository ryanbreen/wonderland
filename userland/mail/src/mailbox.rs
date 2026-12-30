//! A mailbox, which is one mbox(5) file. Other programs add messages to it at any time, so it
//! is read and written only while it is locked, and what came meanwhile is kept.
use crate::text::{self, Parts};
use bu_sys::signal::{sigaction, Sigaction, SIGHUP, SIGINT, SIGQUIT, SIGTERM, SIGTSTP};
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, Write},
    ops::Range,
    os::{
        fd::AsFd,
        unix::fs::{FileExt, MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime},
};

/// How long to wait for another program that has the mailbox, and the age at which a lock file
/// is one that somebody left behind: the same as sendmail's.
const WAIT: Duration = Duration::from_secs(30);
const STALE: Duration = Duration::from_secs(300);

pub struct Message {
    span: Range<usize>,
    /// The text that an editor left.
    edited: Option<Vec<u8>>,
    pub lines: usize,
    /// No mail program has shown it in its list before.
    pub is_new: bool,
    pub is_read: bool,
    /// Something was done with it in this session, so it goes to the user's mbox at the end.
    pub is_touched: bool,
    pub is_deleted: bool,
    pub is_saved: bool,
    pub is_held: bool,
    pub goes_to_mbox: bool,
}
impl Message {
    fn new(text: &[u8], span: Range<usize>) -> Self {
        let own = &text[span.clone()];
        let status = Parts::of(own).field("Status").unwrap_or_default();
        Self {
            lines: text::lines(own).count(),
            edited: None,
            is_new: !status.contains(&b'O') && !status.contains(&b'R'),
            is_read: status.contains(&b'R'),
            is_touched: false,
            is_deleted: false,
            is_saved: false,
            is_held: false,
            goes_to_mbox: false,
            span,
        }
    }
}

pub struct Mailbox {
    pub path: PathBuf,
    /// Its name as it is shown, and as the messages at the end have it.
    pub shown: Vec<u8>,
    pub name: Vec<u8>,
    /// A user's incoming mail, and no folder.
    pub is_incoming: bool,
    pub is_read_only: bool,
    text: Vec<u8>,
    pub messages: Vec<Message>,
}

/// What is wrong with a mailbox that another program wrote anew.
fn changed() -> io::Error {
    io::Error::other("another program changed the mailbox, so it stays as it is")
}
impl Mailbox {
    pub fn open(path: &Path, shown: Vec<u8>, name: Vec<u8>, is_incoming: bool) -> io::Result<Self> {
        // A later `cd` must not lead to another file.
        let path = std::path::absolute(path)?;
        let (mut held, is_read_only) = match Held::take(&path, is_incoming, true) {
            Err(e) if matches!(e.kind(), io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem) => {
                (Held::take(&path, is_incoming, false)?, true)
            }
            held => (held?, false),
        };
        let mut text = Vec::new();
        held.file.read_to_end(&mut text)?;
        drop(held);
        let messages = text::split(&text).into_iter().map(|span| Message::new(&text, span)).collect();
        Ok(Self { path, shown, name, is_incoming, is_read_only, text, messages })
    }

    /// The text of a message as it was read or edited.
    pub fn text(&self, index: usize) -> &[u8] {
        let message = &self.messages[index];
        message.edited.as_deref().unwrap_or(&self.text[message.span.clone()])
    }
    pub fn edit(&mut self, index: usize, mut text: Vec<u8>) {
        if !text.ends_with(b"\n") {
            text.push(b'\n');
        }
        if !text.ends_with(b"\n\n") {
            text.push(b'\n');
        }
        let message = &mut self.messages[index];
        message.lines = text::lines(&text).count();
        message.edited = Some(text);
    }
    /// The text with a `Status` field that says what this session did, as it goes to a file.
    /// Once the session ends no message is new. Without `all`, only fields that `keeps` takes
    /// are in it.
    pub fn stored(&self, index: usize, at_end: bool, keeps: &dyn Fn(&[u8]) -> bool) -> Vec<u8> {
        let message = &self.messages[index];
        let mut status = Vec::new();
        if message.is_read {
            status.push(b'R');
        }
        if at_end || !message.is_new {
            status.push(b'O');
        }
        let parts = Parts::of(self.text(index));
        let mut out = parts.envelope.to_vec();
        let mut line = (!status.is_empty() && keeps(b"Status")).then(|| [b"Status: ", &status[..], b"\n"].concat());
        for field in &parts.fields {
            if text::is_named(field, b"Status") {
                out.extend(line.take().unwrap_or_default());
            } else if text::name(field).is_none_or(keeps) {
                out.extend_from_slice(field);
            }
        }
        out.extend(line.unwrap_or_default());
        out.push(b'\n');
        out.extend_from_slice(parts.body);
        out
    }

    /// Whether another program added something.
    pub fn has_grown(&self) -> bool {
        fs::metadata(&self.path).is_ok_and(|known| known.len() > self.text.len() as u64)
    }
    /// Take the messages that came meanwhile, and return how many there are.
    pub fn take_new(&mut self) -> io::Result<usize> {
        let mut held = Held::take(&self.path, self.is_incoming, false)?;
        let mut now = Vec::new();
        held.file.read_to_end(&mut now)?;
        let more = now.strip_prefix(&self.text[..]).ok_or_else(changed)?;
        let (start, before) = (self.text.len(), self.messages.len());
        for span in text::split(more) {
            self.messages.push(Message::new(&now, span.start + start..span.end + start));
        }
        self.text = now;
        Ok(self.messages.len() - before)
    }

    /// Write the mailbox with these messages in the place of the ones that were read. `first`
    /// runs while the mailbox is locked and before anything in it changes. What another
    /// program added since stays behind them, and the answer says whether there was any.
    pub fn replace(&self, kept: &[Vec<u8>], first: impl FnOnce() -> io::Result<()>) -> io::Result<bool> {
        let mut held = Held::take(&self.path, self.is_incoming, true)?;
        let mut old = Vec::new();
        held.file.read_to_end(&mut old)?;
        let more = old.strip_prefix(&self.text[..]).ok_or_else(changed)?;
        // Text before the first message is nobody's, and is kept as it is.
        let start = self.messages.first().map_or(self.text.len(), |message| message.span.start);
        let mut new = self.text[..start].to_vec();
        for message in kept {
            new.extend_from_slice(message);
            if !more.is_empty() || !std::ptr::eq(message, &kept[kept.len() - 1]) {
                while !new.ends_with(b"\n\n") {
                    new.push(b'\n');
                }
            }
        }
        new.extend_from_slice(more);
        let _quiet = Uninterrupted::new()?;
        first()?;
        rewrite(&held.file, &old, &new)?;
        Ok(!more.is_empty())
    }
}

/// Write a file again in its place, so that it keeps its owner, its mode, and its other names.
/// What does not fit makes it longer first: if there is no room, nothing is lost.
fn rewrite(file: &File, old: &[u8], new: &[u8]) -> io::Result<()> {
    if new.len() > old.len() {
        let longer = file.write_all_at(&new[old.len()..], old.len() as u64).and_then(|()| file.sync_all());
        longer.inspect_err(|_| {
            let _ = file.set_len(old.len() as u64);
        })?;
    }
    let same = old.iter().zip(new).take_while(|(old, new)| old == new).count();
    let end = new.len().min(old.len());
    if same < end {
        file.write_all_at(&new[same..end], same as u64)?;
    }
    if new.len() < old.len() {
        file.set_len(new.len() as u64)?;
    }
    file.sync_all()
}

/// Add messages to a file, all of them or none, at its end or at its start.
pub fn add(path: &Path, mode: u32, at_start: bool, messages: &[u8]) -> io::Result<()> {
    let mut held = Held::open(path, |options| options.read(at_start).append(!at_start).write(true).create(true).mode(mode))?;
    if at_start {
        let mut old = Vec::new();
        held.file.read_to_end(&mut old)?;
        let new = [messages, &old].concat();
        return rewrite(&held.file, &old, &new);
    }
    let end = held.file.metadata()?.len();
    let written = held.file.write_all(messages).and_then(|()| held.file.sync_all());
    written.inspect_err(|_| {
        let _ = held.file.set_len(end);
    })
}

/// A file that only this program has.
struct Held {
    file: File,
    _lock: Option<Lock>,
}
impl Held {
    fn take(path: &Path, is_incoming: bool, writes: bool) -> io::Result<Self> {
        // Everybody may make files beside the mailboxes, so only a plain one is read.
        let flags = if is_incoming { bu_sys::OpenFlags::NOFOLLOW as i32 } else { 0 };
        let open = |options: &mut OpenOptions| {
            options.read(true).write(writes).custom_flags(flags | bu_sys::OpenFlags::NONBLOCK as i32);
        };
        // Opening it first tells what is wrong with it, before anything waits.
        let mut options = OpenOptions::new();
        open(&mut options);
        let owner = plain(options.open(path)?)?.metadata()?.uid();
        let lock = if is_incoming && writes { Lock::take(path, owner)? } else { None };
        let mut held = Self::open(path, |options| {
            open(options);
            options
        })?;
        held._lock = lock;
        Ok(held)
    }
    fn open(path: &Path, set: impl Fn(&mut OpenOptions) -> &mut OpenOptions) -> io::Result<Self> {
        let start = Instant::now();
        loop {
            let mut file = plain(set(&mut OpenOptions::new()).open(path)?)?;
            match bu_sys::lock_exclusive(file.as_fd()) {
                // Another program could have put a new file there.
                Ok(()) => {
                    let (open, named) = (file.metadata()?, fs::metadata(path)?);
                    if (open.dev(), open.ino()) == (named.dev(), named.ino()) {
                        file.rewind()?;
                        return Ok(Self { file, _lock: None });
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => (),
                Err(e) => return Err(e),
            }
            wait(start)?;
        }
    }
}
fn plain(file: File) -> io::Result<File> {
    let known = file.metadata()?;
    if known.is_dir() {
        return Err(io::ErrorKind::IsADirectory.into());
    }
    if !known.is_file() {
        return Err(io::Error::other("not a regular file"));
    }
    Ok(file)
}
fn wait(start: Instant) -> io::Result<()> {
    if start.elapsed() > WAIT {
        return Err(io::Error::other("another program has it locked"));
    }
    std::thread::sleep(Duration::from_millis(50));
    Ok(())
}

/// The lock file that other mail programs look for, beside the mailbox.
struct Lock(PathBuf);
impl Lock {
    fn take(path: &Path, owner: u32) -> io::Result<Option<Self>> {
        let mut name = path.as_os_str().to_owned();
        name.push(".lock");
        let path = PathBuf::from(name);
        // An account can have that name, and then the file is its mailbox.
        let is_mailbox = |name: &std::ffi::OsStr| bu_sys::accounts::user(name.as_encoded_bytes()).is_some();
        if path.file_name().is_some_and(is_mailbox) {
            return Ok(None);
        }
        let start = Instant::now();
        loop {
            let error = match OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path) {
                Ok(_) => return Ok(Some(Self(path))),
                Err(e) => e,
            };
            match error.kind() {
                io::ErrorKind::AlreadyExists => (),
                // Where nobody but the delivering program makes files, the lock on the
                // mailbox itself has to do.
                io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem => return Ok(None),
                _ => return Err(error),
            }
            if let Ok(known) = fs::symlink_metadata(&path) {
                // Neither the owner nor the system made it, and nobody else may keep a user
                // from the mail.
                if known.uid() != owner && known.uid() != 0 {
                    return Ok(None);
                }
                let age = known.modified().ok().and_then(|made| SystemTime::now().duration_since(made).ok());
                if age.is_some_and(|age| age > STALE) && fs::remove_file(&path).is_ok() {
                    continue;
                }
            }
            wait(start)?;
        }
    }
}
impl Drop for Lock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

/// No key ends the program while it writes a mailbox.
struct Uninterrupted(Vec<(i32, Sigaction)>);
impl Uninterrupted {
    fn new() -> io::Result<Self> {
        let mut before = Vec::new();
        for number in [SIGHUP, SIGINT, SIGQUIT, SIGTERM, SIGTSTP] {
            let mut old = Sigaction::default();
            sigaction(number, Some(&Sigaction::ignore()), Some(&mut old))?;
            before.push((number, old));
        }
        Ok(Self(before))
    }
}
impl Drop for Uninterrupted {
    fn drop(&mut self) {
        for (number, old) in &self.0 {
            let _ = sigaction(*number, Some(old), None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ONE: &str = "From a Mon Dec 28 09:15:00 2026\nSubject: one\n\nbody\n\n";
    const TWO: &str = "From b Mon Dec 28 09:16:00 2026\nSubject: two\nStatus: RO\n\nbody\n\n";
    const MORE: &str = "From c Mon Dec 28 09:17:00 2026\nSubject: three\n\nbody\n\n";

    struct Folder(PathBuf);
    impl Folder {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!("mail-{name}-{}", std::process::id()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
        fn mailbox(&self, text: &str) -> Mailbox {
            let path = self.0.join("me");
            fs::write(&path, text).unwrap();
            Mailbox::open(&path, Vec::new(), Vec::new(), true).unwrap()
        }
        fn read(&self) -> String {
            // The locks are gone too.
            assert_eq!(fs::read_dir(&self.0).unwrap().count(), 1);
            fs::read_to_string(self.0.join("me")).unwrap()
        }
    }
    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn deliver(folder: &Folder, text: &str) {
        let mut file = OpenOptions::new().append(true).open(folder.0.join("me")).unwrap();
        file.write_all(text.as_bytes()).unwrap();
    }

    #[test]
    fn what_came_meanwhile_stays() {
        let folder = Folder::new("meanwhile");
        let before = "garbage\n\n";
        let mailbox = folder.mailbox(&[before, ONE, TWO].concat());
        assert_eq!(mailbox.messages.len(), 2);
        assert!(mailbox.messages[0].is_new && mailbox.messages[1].is_read);
        let inode = fs::metadata(&mailbox.path).unwrap().ino();
        deliver(&folder, MORE);
        let kept = [mailbox.stored(1, true, &|_| true)];
        assert!(mailbox.replace(&kept, || Ok(())).unwrap());
        assert_eq!(folder.read(), [before, TWO, MORE].concat());
        assert_eq!(fs::metadata(&mailbox.path).unwrap().ino(), inode);

        let mut mailbox = folder.mailbox(ONE);
        deliver(&folder, MORE);
        assert_eq!(mailbox.take_new().unwrap(), 1);
        let kept = [mailbox.stored(0, true, &|_| true), mailbox.stored(1, true, &|_| true)];
        assert!(!mailbox.replace(&kept, || Ok(())).unwrap());
        assert_eq!(folder.read(), [ONE, MORE].concat().replace("\n\nbody", "\nStatus: O\n\nbody"));
    }

    #[test]
    fn a_mailbox_that_somebody_wrote_anew_stays() {
        let folder = Folder::new("anew");
        let mut mailbox = folder.mailbox(&[ONE, TWO].concat());
        fs::write(&mailbox.path, [TWO, MORE].concat()).unwrap();
        assert!(mailbox.replace(&[], || panic!("nothing may be saved twice")).is_err());
        assert!(mailbox.take_new().is_err());
        assert_eq!(folder.read(), [TWO, MORE].concat());
    }

    #[test]
    fn nothing_changes_when_the_first_step_fails() {
        let folder = Folder::new("first");
        let mailbox = folder.mailbox(ONE);
        assert!(mailbox.replace(&[], || Err(io::ErrorKind::StorageFull.into())).is_err());
        assert_eq!(folder.read(), ONE);
    }

    #[test]
    fn it_waits_for_the_locks_of_others() {
        let folder = Folder::new("locks");
        let mailbox = folder.mailbox(ONE);
        // sendmail takes both: first the file beside it, and then the mailbox.
        let lock = folder.0.join("me.lock");
        File::create(&lock).unwrap();
        let file = File::open(&mailbox.path).unwrap();
        bu_sys::lock_exclusive(file.as_fd()).unwrap();
        std::thread::scope(|scope| {
            let done = scope.spawn(|| mailbox.replace(&[], || Ok(())).unwrap());
            std::thread::sleep(Duration::from_millis(200));
            fs::remove_file(&lock).unwrap();
            std::thread::sleep(Duration::from_millis(200));
            deliver(&folder, MORE);
            drop(file);
            assert!(done.join().unwrap());
        });
        assert_eq!(folder.read(), MORE);
        // One that was left behind does not count.
        let left = File::create(&lock).unwrap();
        left.set_modified(SystemTime::now() - 2 * STALE).unwrap();
        folder.mailbox(ONE).replace(&[], || Ok(())).unwrap();
        assert_eq!(folder.read(), "");
    }

    #[test]
    fn only_plain_files_are_mailboxes() {
        let folder = Folder::new("plain");
        let path = folder.0.join("link");
        fs::write(folder.0.join("me"), ONE).unwrap();
        std::os::unix::fs::symlink("me", &path).unwrap();
        assert!(Mailbox::open(&path, Vec::new(), Vec::new(), true).is_err());
        assert!(Mailbox::open(&path, Vec::new(), Vec::new(), false).is_ok());
        assert!(Mailbox::open(&folder.0, Vec::new(), Vec::new(), false).is_err());
    }

    #[test]
    fn messages_are_added_at_either_end() {
        let folder = Folder::new("ends");
        let path = folder.0.join("me");
        add(&path, 0o600, false, b"two").unwrap();
        add(&path, 0o600, true, b"one ").unwrap();
        add(&path, 0o600, false, b" three").unwrap();
        assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
        assert_eq!(folder.read(), "one two three");
    }
}
