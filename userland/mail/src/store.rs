//! The one way in which a file of messages is written.
//!
//! The file is never the only copy while it changes. A file in a folder of the user's gets a new
//! file in its place, with one rename. The mailboxes in /var/mail are written where they are, because
//! users make no files there. So first a record in the user's home gets the new content and what it
//! replaces. If mail or the system ends before the mailbox is whole, the next mail that opens the
//! mailbox finds the record and finishes it.
use crate::text::envelope;
use bu_sys::signal::{sigaction, Sigaction, SIGHUP, SIGINT, SIGQUIT, SIGTERM, SIGTSTP};
use std::{
    ffi::OsStr,
    fs::{self, File, OpenOptions, Permissions},
    io::{self, Read, Seek, Write},
    os::{
        fd::AsFd,
        unix::fs::{fchown, FileExt, MetadataExt, OpenOptionsExt, PermissionsExt},
    },
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime},
};

/// How long to wait for another program that has the mailbox, and the age at which a lock file
/// is one that somebody left behind: the same as sendmail's.
const WAIT: Duration = Duration::from_secs(30);
pub const STALE: Duration = Duration::from_secs(300);

pub type First<'a> = Box<dyn FnOnce() -> io::Result<()> + 'a>;

/// A file of messages that only this program has.
pub struct Store {
    file: File,
    path: PathBuf,
    /// Where the record of an unfinished change goes.
    home: PathBuf,
    is_incoming: bool,
    pub text: Vec<u8>,
    /// What the user should know about an earlier change.
    pub note: Option<String>,
    /// Why nothing can be written.
    trouble: Option<io::Error>,
    _lock: Option<Lock>,
}
impl Store {
    /// Read a file without a right to change it.
    pub fn read(path: &Path, is_incoming: bool) -> io::Result<Vec<u8>> {
        let mut text = Vec::new();
        locked(path, |options| flags(options.read(true), is_incoming))?.read_to_end(&mut text)?;
        Ok(text)
    }
    /// Lock a file to change it, and finish what was interrupted. With a mode the file is made if
    /// it is not there.
    pub fn take(path: &Path, is_incoming: bool, home: &Path, mode: Option<u32>) -> io::Result<Self> {
        let set = |options: &mut OpenOptions| {
            flags(options.read(true).write(true).create(mode.is_some()).mode(mode.unwrap_or(0)), is_incoming);
        };
        let mut lock = None;
        if is_incoming {
            // Opening it first tells what is wrong with it, before anything waits.
            let mut options = OpenOptions::new();
            set(&mut options);
            lock = Lock::take(path, plain(options.open(path)?)?.metadata()?.uid())?;
        }
        let mut file = locked(path, set)?;
        let mut text = Vec::new();
        file.read_to_end(&mut text)?;
        // However the file is named, its record has one name.
        let (path, home) = (fs::canonicalize(path)?, home.into());
        let mut store = Self { file, path, home, is_incoming, text, note: None, trouble: None, _lock: lock };
        store.finish()?;
        Ok(store)
    }
    /// Whether the file can be written. An earlier change that cannot be finished is in the way.
    pub fn is_ready(&self) -> bool {
        self.trouble.is_none()
    }

    /// Give the file a new content. `first` is what has to happen before anything of the old one goes, once
    /// a copy of the new one is safe.
    pub fn write(mut self, new: &[u8], first: Option<First>) -> io::Result<()> {
        if let Some(trouble) = self.trouble.take() {
            return Err(trouble);
        }
        let _quiet = Uninterrupted::new()?;
        if new == self.text {
            return first.map_or(Ok(()), |first| first());
        }
        if !self.is_incoming {
            if let Some(made) = self.beside(new)? {
                let done = first.map_or(Ok(()), |first| first()).and_then(|()| fs::rename(&made, &self.path));
                done.inspect_err(|_| drop(fs::remove_file(&made)))?;
                return sync_folder(&self.path);
            }
        }
        let can_go_back = first.is_none();
        self.in_place(new, first, can_go_back)
    }

    /// Make a file with the new content beside the file, and like it. The answer is nothing where that
    /// cannot be: nobody may make files there, or the file would lose its owner or another name.
    fn beside(&self, new: &[u8]) -> io::Result<Option<PathBuf>> {
        let known = self.file.metadata()?;
        let name = self.path.file_name().unwrap_or_default().to_string_lossy();
        let made = self.path.with_file_name(format!(".{name}.new"));
        if known.nlink() > 1 || gone(fs::remove_file(&made)).is_err() {
            return Ok(None);
        }
        let Ok(file) = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&made) else {
            return Ok(None);
        };
        let own = file.metadata()?;
        let is_alike = (own.uid(), own.gid()) == (known.uid(), known.gid())
            || fchown(&file, Some(known.uid()), Some(known.gid())).is_ok();
        if !is_alike {
            fs::remove_file(&made)?;
            return Ok(None);
        }
        let put = || {
            file.write_all_at(new, 0)?;
            file.set_permissions(Permissions::from_mode(known.mode() & 0o7777))?;
            file.sync_all()
        };
        put().inspect_err(|_| drop(fs::remove_file(&made)))?;
        Ok(Some(made))
    }

    /// Write over the old content. Until the end of that a record has both. `can_go_back` says that the old
    /// content is as good as the new one if there is no room.
    fn in_place(&self, new: &[u8], first: Option<First>, can_go_back: bool) -> io::Result<()> {
        let (old, file) = (&self.text[..], &self.file);
        let first = || first.map_or(Ok(()), |first| first());
        let same = old.iter().zip(new).take_while(|(old, new)| old == new).count();
        if same == new.len() {
            // One call does all of it.
            first()?;
            file.set_len(new.len() as u64)?;
            file.sync_all()?;
            return gone(self.forget());
        }
        let record = self.record();
        let draft = self.draft();
        let whole = Record { path: self.path.as_os_str().as_encoded_bytes(), new, old: &old[same..], same };
        let what = |e| bu_diag::labeled(format!("no copy in {}", self.home.display()), e);
        put(&draft, &whole.text()).map_err(what)?;
        first().inspect_err(|_| drop(fs::remove_file(&draft)))?;
        fs::rename(&draft, &record)?;
        sync_folder(&record)?;
        let later = |e: io::Error| {
            let why = bu_diag::file_error(&e);
            io::Error::new(e.kind(), format!("{why}. The next mail that opens it finishes the change"))
        };
        if new.len() > old.len() {
            // Only this can lack room. The length changes at once, so that what another program
            // adds after an interruption comes behind it.
            let grow = || {
                file.set_len(new.len() as u64)?;
                file.write_all_at(&new[old.len()..], old.len() as u64)?;
                file.sync_all()
            };
            if let Err(e) = grow() {
                file.set_len(old.len() as u64).map_err(later)?;
                return Err(if can_go_back && self.forget().is_ok() { e } else { later(e) });
            }
        }
        let change = || {
            file.write_all_at(&new[same..new.len().min(old.len()).max(same)], same as u64)?;
            file.sync_all()?;
            if new.len() < old.len() {
                file.set_len(new.len() as u64)?;
                file.sync_all()?;
            }
            Ok(())
        };
        change().map_err(later)?;
        self.forget()
    }
    fn forget(&self) -> io::Result<()> {
        let record = self.record();
        fs::remove_file(&record)?;
        sync_folder(&record)
    }

    /// The name tells the mailbox.
    fn record_name(&self) -> String {
        let path = self.path.to_string_lossy();
        format!(".mail-saved-{}", path.replace('!', "!!").replace('/', "!"))
    }
    fn record(&self) -> PathBuf {
        self.home.join(self.record_name())
    }
    fn draft(&self) -> PathBuf {
        self.home.join(format!("{}.new", self.record_name()))
    }
    /// Finish a change that was interrupted.
    fn finish(&mut self) -> io::Result<()> {
        let path = self.record();
        // One that never became a record is of no use: then nothing in the mailbox changed.
        let _ = fs::remove_file(self.draft());
        let bytes = match fs::read(&path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            bytes => bytes?,
        };
        let what = "An earlier mail ended while it wrote this mailbox";
        let record = Record::parse(&bytes).filter(|record| record.path == self.path.as_os_str().as_encoded_bytes());
        let (note, done) = match record.map(|record| (record.fits(&self.text), record)) {
            Some((Some(more), record)) => {
                let mut whole = record.new.to_vec();
                if !more.is_empty() {
                    separate(&mut whole);
                }
                whole.extend_from_slice(more);
                let done = if whole == self.text { self.forget() } else { self.in_place(&whole, None, false) };
                self.text = whole;
                (format!("{what}, and that is finished now."), done)
            }
            other => {
                let new = other.map_or(&bytes[..], |(_, record)| record.new);
                match self.put_aside(new) {
                    Ok(to) => {
                        let to = to.display();
                        (
                            format!("{what}, and another program changed it since. {to} has what it was to be."),
                            self.forget(),
                        )
                    }
                    Err(e) => (String::new(), Err(e)),
                }
            }
        };
        self.note = Some(match &done {
            Ok(()) => note,
            Err(e) => format!(
                "{what}, and that cannot be finished: {}. {} has the rest.",
                bu_diag::file_error(e),
                path.display()
            ),
        });
        self.trouble = done.err();
        Ok(())
    }
    /// Keep the content that belongs nowhere any more where the user sees it.
    fn put_aside(&self, new: &[u8]) -> io::Result<PathBuf> {
        let name = self.path.file_name().unwrap_or_default().to_string_lossy();
        let mut number = 1;
        loop {
            let path = self.home.join(format!("mail-saved-{name}-{number}"));
            match OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path) {
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => number += 1,
                file => {
                    let mut file = file?;
                    let done = file.write_all(new).and_then(|()| file.sync_all()).and_then(|()| sync_folder(&path));
                    done.inspect_err(|_| drop(fs::remove_file(&path)))?;
                    return Ok(path);
                }
            }
        }
    }
}

/// What the record of a change has: the new content whole, and the end of the old one from the first
/// byte that differs.
struct Record<'a> {
    path: &'a [u8],
    new: &'a [u8],
    old: &'a [u8],
    same: usize,
}
impl<'a> Record<'a> {
    fn text(&self) -> Vec<u8> {
        let sizes = format!("mail 1 {} {} {}\n", self.path.len(), self.new.len(), self.same);
        [sizes.as_bytes(), self.path, b"\n", self.new, self.old].concat()
    }
    fn parse(text: &'a [u8]) -> Option<Self> {
        let end = text.iter().position(|c| *c == b'\n')?;
        let sizes = std::str::from_utf8(&text[..end]).ok()?.strip_prefix("mail 1 ")?;
        let sizes = sizes.split(' ').map(|size| size.parse().ok()).collect::<Option<Vec<usize>>>()?;
        let [path, new, same] = sizes[..] else { return None };
        let (path, rest) = text[end + 1..].split_at_checked(path)?;
        let (new, old) = rest.strip_prefix(b"\n")?.split_at_checked(new)?;
        (same <= new.len()).then_some(Self { path, new, old, same })
    }
    /// If the file is one that the change can have left at any of its steps, what other programs added
    /// to it since.
    fn fits<'b>(&self, text: &'b [u8]) -> Option<&'b [u8]> {
        let old = self.same + self.old.len();
        let is_step = |at: usize, byte: u8| {
            self.new.get(at) == Some(&byte)
                || at >= self.same && self.old.get(at - self.same) == Some(&byte)
                // It was made longer first, and was empty there.
                || at >= old && byte == 0
        };
        // The longer length first: behind the shorter one the rest of the old text can look like new mail.
        [self.new.len().max(old), self.new.len().min(old)].into_iter().find_map(|end| {
            let (own, more) = text.split_at_checked(end)?;
            let is_mail = more.is_empty() || envelope(first_line(more)).is_some();
            (is_mail && own.iter().enumerate().all(|(at, byte)| is_step(at, *byte))).then_some(more)
        })
    }
}
/// The first line with something in it.
fn first_line(text: &[u8]) -> &[u8] {
    let start = text.iter().position(|c| *c != b'\n').unwrap_or(text.len());
    let end = text[start..].iter().position(|c| *c == b'\n').map_or(text.len(), |end| start + end);
    &text[start..end]
}
/// End a text so that a message can come after it.
pub fn separate(text: &mut Vec<u8>) {
    while !text.is_empty() && !text.ends_with(b"\n\n") {
        text.push(b'\n');
    }
}

fn gone(done: io::Result<()>) -> io::Result<()> {
    done.or_else(|e| if e.kind() == io::ErrorKind::NotFound { Ok(()) } else { Err(e) })
}
fn put(path: &Path, text: &[u8]) -> io::Result<()> {
    gone(fs::remove_file(path))?;
    let mut file = OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)?;
    file.write_all(text).and_then(|()| file.sync_all()).inspect_err(|_| drop(fs::remove_file(path)))
}
/// Make a new name last through a power cut.
fn sync_folder(path: &Path) -> io::Result<()> {
    match path.parent().map(File::open) {
        Some(Ok(folder)) => folder.sync_all().or_else(|e| match e.kind() {
            // Some file systems have no such call for folders.
            io::ErrorKind::InvalidInput | io::ErrorKind::Unsupported => Ok(()),
            _ => Err(e),
        }),
        // A folder that its user may write and not read.
        _ => Ok(()),
    }
}
fn flags(options: &mut OpenOptions, is_incoming: bool) {
    // Everybody may make files beside the mailboxes, so only a plain one is read there.
    let flags = if is_incoming { bu_sys::OpenFlags::NOFOLLOW as i32 } else { 0 };
    options.custom_flags(flags | bu_sys::OpenFlags::NONBLOCK as i32);
}
/// Open a file, and wait until nobody else has it.
fn locked(path: &Path, set: impl Fn(&mut OpenOptions)) -> io::Result<File> {
    let start = Instant::now();
    loop {
        let mut options = OpenOptions::new();
        set(&mut options);
        let mut file = plain(options.open(path)?)?;
        match bu_sys::lock_exclusive(file.as_fd()) {
            // Another program could have put a new file there.
            Ok(()) => {
                let (open, named) = (file.metadata()?, fs::metadata(path)?);
                if (open.dev(), open.ino()) == (named.dev(), named.ino()) {
                    file.rewind()?;
                    return Ok(file);
                }
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => (),
            Err(e) => return Err(e),
        }
        wait(start)?;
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
        let is_mailbox = |name: &OsStr| bu_sys::accounts::user(name.as_encoded_bytes()).is_some();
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

/// No key ends the program while it writes a file of messages.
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

    const A: &str = "From a Mon Dec 28 09:15:00 2026\nSubject: one\n\nfirst\n\n";
    const B: &str = "From b Mon Dec 28 09:16:00 2026\nSubject: two\n\nother\n\n";
    const C: &str = "From c Mon Dec 28 09:17:00 2026\nSubject: three\n\nthird\n\n";

    pub struct Folder(pub PathBuf);
    impl Folder {
        pub fn new(name: &str) -> Self {
            let path = std::env::temp_dir().join(format!("mail-{name}-{}", std::process::id()));
            fs::create_dir(&path).unwrap();
            fs::create_dir(path.join("home")).unwrap();
            Self(path)
        }
        fn take(&self, is_incoming: bool) -> Store {
            Store::take(&self.0.join("me"), is_incoming, &self.0.join("home"), None).unwrap()
        }
        fn put(&self, text: &str) {
            fs::write(self.0.join("me"), text).unwrap();
        }
        fn home(&self) -> Vec<String> {
            let names = fs::read_dir(self.0.join("home")).unwrap();
            names.map(|entry| entry.unwrap().file_name().into_string().unwrap()).collect()
        }
    }
    impl Drop for Folder {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// Every state that an ended `in_place` can leave, with and without new mail behind it.
    #[test]
    fn a_change_is_finished_from_every_step() {
        let folder = Folder::new("steps");
        let read = A.replace("\n\nfirst", "\nStatus: RO\n\nfirst");
        let mut states = 0;
        for (old, new) in [
            ([A, B].concat(), B.to_string()),
            ([A, B, C].concat(), [A, C].concat()),
            ([A, B].concat(), [&read, B].concat()),
            (A.into(), read.clone()),
            (B.into(), [A, B].concat()),
        ] {
            let same = old.bytes().zip(new.bytes()).take_while(|(old, new)| old == new).count();
            let path = folder.0.join("me");
            let whole = Record {
                path: path.as_os_str().as_encoded_bytes(),
                new: new.as_bytes(),
                old: &old.as_bytes()[same..],
                same,
            };
            let mut left = vec![old.clone().into_bytes()];
            let mut now = old.clone().into_bytes();
            if new.len() > old.len() {
                now.resize(new.len(), 0);
                left.push(now.clone());
            }
            let step = |now: &mut Vec<u8>, range: std::ops::Range<usize>, left: &mut Vec<Vec<u8>>| {
                for at in range {
                    now[at] = new.as_bytes()[at];
                    left.push(now.clone());
                }
            };
            step(&mut now, old.len().min(new.len())..new.len(), &mut left);
            step(&mut now, same..old.len().min(new.len()), &mut left);
            left.push(new.clone().into_bytes());
            for (number, state) in left.into_iter().enumerate() {
                for more in ["", C] {
                    states += 1;
                    let text = [&state[..], more.as_bytes()].concat();
                    assert_eq!(whole.fits(&text), Some(more.as_bytes()), "{number}");
                    if number > 1 && number % 50 != 0 && state != new.as_bytes() {
                        continue;
                    }
                    fs::write(&path, [&state[..], more.as_bytes()].concat()).unwrap();
                    let store = folder.take(true);
                    assert!(store.note.is_none());
                    fs::write(store.record(), whole.text()).unwrap();
                    drop(store);
                    let store = folder.take(true);
                    let text = String::from_utf8(store.text.clone()).unwrap();
                    assert_eq!(text, [&new, more].concat());
                    assert!(store.is_ready() && store.note.is_some());
                    drop(store);
                    assert_eq!(fs::read_to_string(&path).unwrap(), text);
                    assert_eq!(folder.home(), [""; 0]);
                }
            }
        }
        assert!(states > 500, "{states}");
    }

    #[test]
    fn a_record_that_fits_no_more_goes_where_the_user_sees_it() {
        let folder = Folder::new("aside");
        folder.put(&[C, C, C].concat());
        let store = folder.take(true);
        let path = store.path.as_os_str().as_encoded_bytes();
        fs::write(store.record(), Record { path, new: B.as_bytes(), old: A.as_bytes(), same: 0 }.text()).unwrap();
        drop(store);
        let store = folder.take(true);
        assert_eq!((store.text.len(), store.is_ready()), (3 * C.len(), true));
        assert!(store.note.is_some_and(|note| note.contains("mail-saved-me-1 has")));
        assert_eq!(folder.home(), ["mail-saved-me-1"]);
        assert_eq!(fs::read_to_string(folder.0.join("home/mail-saved-me-1")).unwrap(), B);
    }

    #[test]
    fn without_a_record_nothing_is_written_in_place() {
        let folder = Folder::new("none");
        folder.put(A);
        fs::remove_dir(folder.0.join("home")).unwrap();
        assert!(folder.take(true).write(B.as_bytes(), Some(Box::new(|| panic!("too early")))).is_err());
        assert_eq!(folder.take(true).text, A.as_bytes());
        // To make a file shorter is one step, which needs none.
        folder.put(&[A, B].concat());
        folder.take(true).write(A.as_bytes(), None).unwrap();
        assert_eq!(folder.take(true).text, A.as_bytes());
    }

    #[test]
    fn a_file_of_the_users_is_replaced_whole() {
        let folder = Folder::new("whole");
        folder.put(A);
        let (path, link) = (folder.0.join("me"), folder.0.join("link"));
        fs::set_permissions(&path, Permissions::from_mode(0o640)).unwrap();
        std::os::unix::fs::symlink("me", &link).unwrap();
        let before = fs::metadata(&path).unwrap().ino();
        Store::take(&link, false, &folder.0.join("home"), None).unwrap().write(B.as_bytes(), None).unwrap();
        let known = fs::metadata(&path).unwrap();
        assert_eq!((known.mode() & 0o777, known.ino() != before), (0o640, true));
        assert_eq!(folder.take(false).text, B.as_bytes());
        // A file with two names keeps both, so it is written where it is.
        fs::hard_link(&path, folder.0.join("second")).unwrap();
        folder.take(false).write(C.as_bytes(), None).unwrap();
        assert_eq!(fs::read_to_string(folder.0.join("second")).unwrap(), C);
        // Nothing stays when the first step fails.
        let full = || Err(io::ErrorKind::StorageFull.into());
        assert!(folder.take(false).write(A.as_bytes(), Some(Box::new(full))).is_err());
        assert_eq!(folder.take(false).text, C.as_bytes());
        assert_eq!(folder.home(), [""; 0]);
        assert_eq!(fs::read_dir(&folder.0).unwrap().count(), 4);
    }
}
