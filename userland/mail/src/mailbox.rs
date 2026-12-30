//! A mailbox, which is one mbox(5) file. Other programs add messages to it at any time, so it
//! is read and written only while it is locked, and what came meanwhile is kept.
use crate::{
    store::{separate, First, Store},
    text::{self, Parts},
};
use std::{
    fs, io,
    ops::Range,
    path::{Path, PathBuf},
};

pub struct Message {
    /// Where text that belongs to no message starts, if there is some before this one. It is kept.
    before: usize,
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
    fn new(text: &[u8], before: usize, span: Range<usize>) -> Self {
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
            before,
            span,
        }
    }
    /// What commands change, to take it back when one failed.
    pub fn marks(&self) -> [bool; 6] {
        [self.is_read, self.is_touched, self.is_deleted, self.is_saved, self.is_held, self.goes_to_mbox]
    }
    pub fn set_marks(&mut self, marks: [bool; 6]) {
        [self.is_read, self.is_touched, self.is_deleted, self.is_saved, self.is_held, self.goes_to_mbox] = marks;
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
    /// What the user should know about it.
    pub note: Option<String>,
    home: PathBuf,
    text: Vec<u8>,
    /// How long the file was when something new was last looked for.
    seen: u64,
    pub messages: Vec<Message>,
}

/// What is wrong with a mailbox that another program wrote anew.
fn changed() -> io::Error {
    io::Error::other("another program changed the mailbox, so it stays as it is")
}
impl Mailbox {
    pub fn open(path: &Path, shown: Vec<u8>, name: Vec<u8>, is_incoming: bool, home: &Path) -> io::Result<Self> {
        // A later `cd` must not lead to another file.
        let path = std::path::absolute(path)?;
        let (text, note, is_read_only) = match Store::take(&path, is_incoming, home, None) {
            Err(e) if matches!(e.kind(), io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem) => {
                (Store::read(&path, is_incoming)?, None, true)
            }
            store => {
                let mut store = store?;
                (std::mem::take(&mut store.text), store.note.take(), !store.is_ready())
            }
        };
        let (home, seen) = (home.into(), text.len() as u64);
        let mut mailbox =
            Self { path, shown, name, is_incoming, is_read_only, note, home, text, seen, messages: Vec::new() };
        mailbox.find(0);
        Ok(mailbox)
    }
    /// Find the messages in the text from there on.
    fn find(&mut self, start: usize) {
        let mut before = start;
        for span in text::split(&self.text[start..]) {
            let span = span.start + start..span.end + start;
            self.messages.push(Message::new(&self.text, before, span.clone()));
            before = span.end;
        }
    }

    /// The text of a message as it was read or edited.
    pub fn text(&self, index: usize) -> &[u8] {
        let message = &self.messages[index];
        message.edited.as_deref().unwrap_or(&self.text[message.span.clone()])
    }
    /// Whether the message would be written with another text than it has in the file.
    pub fn is_changed(&self, index: usize, text: &[u8]) -> bool {
        text != &self.text[self.messages[index].span.clone()]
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

    /// Whether another program added something since the last look.
    pub fn has_grown(&self) -> bool {
        fs::metadata(&self.path).is_ok_and(|known| known.len() > self.seen)
    }
    /// Take the messages that came meanwhile. The answer is how many there are, and how many bytes
    /// after them are none. Those stay in the file.
    pub fn take_new(&mut self) -> io::Result<(usize, usize)> {
        let mut now = Store::read(&self.path, self.is_incoming)?;
        let more = now.strip_prefix(&self.text[..]).ok_or_else(changed)?;
        self.seen = now.len() as u64;
        if text::split(more).is_empty() {
            return Ok((0, more.len()));
        }
        let (start, before) = (self.text.len(), self.messages.len());
        std::mem::swap(&mut self.text, &mut now);
        self.find(start);
        Ok((self.messages.len() - before, 0))
    }

    /// Write the mailbox with these messages in the place of the ones that were read, where nothing
    /// means that one goes. `first` runs before anything in it changes. What belongs to no message
    /// stays, and so does what another program added since. The answer says whether there was any.
    pub fn replace(&self, kept: &[Option<Vec<u8>>], first: Option<First>) -> io::Result<bool> {
        let store = Store::take(&self.path, self.is_incoming, &self.home, None)?;
        let more = store.text.strip_prefix(&self.text[..]).ok_or_else(changed)?;
        let mut new = Vec::with_capacity(store.text.len());
        for (message, text) in self.messages.iter().zip(kept) {
            new.extend_from_slice(&self.text[message.before..message.span.start]);
            if let Some(text) = text {
                separate(&mut new);
                new.extend_from_slice(text);
            }
        }
        if self.messages.is_empty() {
            new.extend_from_slice(&self.text);
        }
        if !more.is_empty() {
            separate(&mut new);
            new.extend_from_slice(more);
        }
        let has_more = !more.is_empty();
        store.write(&new, first)?;
        Ok(has_more)
    }
}

/// Where new messages go in a file, or that they are only text.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Place {
    Start,
    End,
    Text,
}
/// Add messages to a file, all of them or none.
pub fn add(path: &Path, mode: u32, place: Place, messages: &[u8], home: &Path) -> io::Result<()> {
    let store = Store::take(path, false, home, Some(mode))?;
    let mut new = Vec::with_capacity(store.text.len() + messages.len() + 2);
    if place == Place::Start {
        new.extend_from_slice(messages);
        if !store.text.is_empty() {
            separate(&mut new);
        }
        new.extend_from_slice(&store.text);
    } else {
        new.extend_from_slice(&store.text);
        if place == Place::End {
            // Else the first one would be a part of the text before it.
            separate(&mut new);
        }
        new.extend_from_slice(messages);
    }
    store.write(&new, None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::STALE;
    use std::{
        fs::{File, OpenOptions},
        io::Write,
        os::{fd::AsFd, unix::fs::MetadataExt},
        time::{Duration, SystemTime},
    };

    const ONE: &str = "From a Mon Dec 28 09:15:00 2026\nSubject: one\n\nbody\n\n";
    const TWO: &str = "From b Mon Dec 28 09:16:00 2026\nSubject: two\nStatus: RO\n\nbody\n\n";
    const MORE: &str = "From c Mon Dec 28 09:17:00 2026\nSubject: three\n\nbody\n\n";

    struct Folder(PathBuf);
    impl Folder {
        fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!("mailbox-{name}-{}", std::process::id()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }
        fn mailbox(&self, text: &str) -> Mailbox {
            let path = self.0.join("me");
            fs::write(&path, text).unwrap();
            self.open(&path, true).unwrap()
        }
        fn open(&self, path: &Path, is_incoming: bool) -> io::Result<Mailbox> {
            Mailbox::open(path, Vec::new(), Vec::new(), is_incoming, &self.0)
        }
        fn read(&self) -> String {
            // The locks and the records are gone too.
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
    fn stored(mailbox: &Mailbox, index: usize) -> Option<Vec<u8>> {
        Some(mailbox.stored(index, true, &|_| true))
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
        assert!(mailbox.replace(&[None, stored(&mailbox, 1)], None).unwrap());
        assert_eq!(folder.read(), [before, TWO, MORE].concat());
        assert_eq!(fs::metadata(&mailbox.path).unwrap().ino(), inode);

        let mut mailbox = folder.mailbox(ONE);
        deliver(&folder, MORE);
        assert_eq!(mailbox.take_new().unwrap(), (1, 0));
        assert!(!mailbox.replace(&[stored(&mailbox, 0), stored(&mailbox, 1)], None).unwrap());
        assert_eq!(folder.read(), [ONE, MORE].concat().replace("\n\nbody", "\nStatus: O\n\nbody"));
    }

    /// What nobody recognizes as a message is kept, also when every message goes.
    #[test]
    fn what_is_no_message_stays() {
        let folder = Folder::new("unknown");
        let odd = "From somebody at some time\nSubject: odd\n\nkeep me\n\n";
        let mut mailbox = folder.mailbox(ONE);
        deliver(&folder, odd);
        assert!(mailbox.has_grown());
        assert_eq!(mailbox.take_new().unwrap(), (0, odd.len()));
        assert!(!mailbox.has_grown());
        assert!(mailbox.replace(&[None], None).unwrap());
        assert_eq!(folder.read(), odd);
        // It also stays between two messages.
        let mut mailbox = folder.mailbox(ONE);
        deliver(&folder, &[odd, MORE].concat());
        assert_eq!(mailbox.take_new().unwrap(), (1, 0));
        mailbox.replace(&[None, None], None).unwrap();
        assert_eq!(folder.read(), odd);
    }

    #[test]
    fn a_mailbox_that_somebody_wrote_anew_stays() {
        let folder = Folder::new("anew");
        let mut mailbox = folder.mailbox(&[ONE, TWO].concat());
        fs::write(&mailbox.path, [TWO, MORE].concat()).unwrap();
        assert!(mailbox.replace(&[None, None], Some(Box::new(|| panic!("nothing may be saved twice")))).is_err());
        assert!(mailbox.take_new().is_err());
        assert_eq!(folder.read(), [TWO, MORE].concat());
    }

    #[test]
    fn nothing_changes_when_the_first_step_fails() {
        let folder = Folder::new("first");
        let mailbox = folder.mailbox(&[ONE, TWO].concat());
        for kept in [[None, None], [None, stored(&mailbox, 1)]] {
            let full = || Err(io::ErrorKind::StorageFull.into());
            assert!(mailbox.replace(&kept, Some(Box::new(full))).is_err());
            assert_eq!(folder.read(), [ONE, TWO].concat());
        }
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
            let done = scope.spawn(|| mailbox.replace(&[None], None).unwrap());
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
        folder.mailbox(ONE).replace(&[None], None).unwrap();
        assert_eq!(folder.read(), "");
    }

    #[test]
    fn only_plain_files_are_mailboxes() {
        let folder = Folder::new("plain");
        let path = folder.0.join("link");
        fs::write(folder.0.join("me"), ONE).unwrap();
        std::os::unix::fs::symlink("me", &path).unwrap();
        assert!(folder.open(&path, true).is_err());
        assert!(folder.open(&path, false).is_ok());
        assert!(folder.open(&folder.0, false).is_err());
    }

    #[test]
    fn messages_are_added_at_either_end() {
        let folder = Folder::new("ends");
        let path = folder.0.join("me");
        let add = |place, text: &str| add(&path, 0o600, place, text.as_bytes(), &folder.0).unwrap();
        // A file that ends without an empty line gets one, or two messages would be one.
        add(Place::End, TWO.trim_end());
        add(Place::Start, ONE);
        add(Place::End, MORE);
        assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
        assert_eq!(folder.read(), [ONE, TWO, MORE].concat());
        add(Place::Text, "a");
        add(Place::Text, "b\n");
        assert_eq!(folder.read(), [ONE, TWO, MORE, "ab\n"].concat());
    }
}
