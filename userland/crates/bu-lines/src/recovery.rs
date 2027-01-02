//! POSIX.1-2024 ex, Preserve, Recover and -r.
use super::{
    access::closed,
    buffer::{hunks::Hunk, Text},
    files::Disk,
    format::{Form, Format},
    journal::{self, Kept, Source},
    openers::{is_alive, Marker},
    seen, Editor, Result, MODIFIED, NO_COPY, WRITE,
};
use std::{
    cell::RefCell,
    ffi::OsStr,
    fs::{self, File, Metadata, OpenOptions},
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    rc::Rc,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const SAVE: &str = "Cannot preserve edit buffer";
const READ: &str = "Cannot read recovery data";
// Earlier builds wrote format v3: signature, Unix nanoseconds (u128 LE), length of what comes
// after the name (u64 LE), absolute pathname terminated by NUL, a line for the
// form of the file, then the text with a newline after each line.
const FORM: &[u8] = b"Wonderland ex recovery 3\n";
// Before that they wrote the first letter of the file's format instead of the line, and before
// that the bytes of the file.
const LETTER: &[u8] = b"Wonderland ex recovery 2\n";
const EARLIER: [&[u8]; 2] = [b"Wonderland ex recovery 1\n", b"Breenix ex recovery 1\n"];
pub(crate) const PREFIX: &str = ".bu-ex-";
/// The end of the name that a copy has until it is complete.
const UNFINISHED: &str = ".new";

pub(crate) fn same(a: &Metadata, b: &Metadata) -> bool {
    a.dev() == b.dev() && a.ino() == b.ino()
}

/// Open a file that is not a link, without waiting for what it could be.
pub(crate) fn opened(path: &Path) -> io::Result<File> {
    // Darwin fcntl.h O_NOFOLLOW | O_NONBLOCK on the host. On target use
    // the userland ABI. A FIFO substituted during open must not block.
    #[cfg(target_vendor = "apple")]
    let flags = 0x100 | 0x4;
    #[cfg(not(target_vendor = "apple"))]
    let flags = (bu_sys::OpenFlags::NOFOLLOW | bu_sys::OpenFlags::NONBLOCK) as i32;
    OpenOptions::new().read(true).custom_flags(flags).open(path)
}

/// Whether a name still leads to the file that is open.
fn is_at(file: &File, path: &Path) -> bool {
    let both = file.metadata().ok().zip(fs::symlink_metadata(path).ok());
    both.is_some_and(|(opened, current)| same(&opened, &current))
}

/// Remove a file, if its name still leads to the one that is open.
pub(crate) fn remove_own(file: &File, path: &Path) {
    if is_at(file, path) {
        let _ = fs::remove_file(path);
    }
}

/// Remove a copy that is not complete, if the editor that wrote it was killed.
fn clear_unfinished(path: &Path) {
    let Ok(file) = opened(path) else { return };
    let ours = |meta: Metadata| meta.is_file() && meta.uid() == bu_sys::user_ids().0;
    let left = process_of(path).is_some_and(|process| !is_alive(process));
    if left && file.metadata().is_ok_and(ours) {
        remove_own(&file, path);
    }
}

/// The process that wrote a copy, which is in its name.
fn process_of(path: &Path) -> Option<u32> {
    let file = path.file_name()?.to_str()?;
    file.strip_prefix(PREFIX)?.split('-').next()?.parse().ok()
}

/// Whether a file has the name of a complete copy.
pub(crate) fn is_copy(path: &Path) -> bool {
    let name = path.file_name().map_or(&b""[..], |name| name.as_bytes());
    name.starts_with(PREFIX.as_bytes()) && !name.ends_with(UNFINISHED.as_bytes())
}
/// The file that a copy is of, and the process that wrote it.
pub(crate) fn copy_of(path: &Path) -> Option<(Vec<u8>, Option<u32>)> {
    let record = read_record(path).ok()?;
    Some((record.name, record.process))
}

fn checked_file(path: &Path, before: &Metadata, private: bool) -> io::Result<File> {
    // POSIX file mode bits: startup files forbid writes by others and by a group
    // that others are in, private recovery records also forbid other access and
    // hard links.
    let allowed = |m: &Metadata, tight: &dyn Fn() -> bool| {
        m.is_file()
            && (m.uid() == bu_sys::user_ids().0 || !private && m.uid() == 0)
            && (!private || m.nlink() == 1)
            && if private {
                m.mode() & 0o077 == 0
            } else {
                tight()
            }
    };
    if !allowed(before, &|| bu_sys::tight(path, before)) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let file = opened(path)?;
    let after = file.metadata()?;
    if !same(before, &after) || !allowed(&after, &|| bu_sys::tight_open(&file, &after)) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    Ok(file)
}

/// Read a startup file that only its owner can write, and that the user or root owns.
pub(crate) fn startup(path: &Path) -> io::Result<Vec<u8>> {
    let mut text = Vec::new();
    checked_file(path, &fs::symlink_metadata(path)?, false)?.read_to_end(&mut text)?;
    Ok(text)
}

/// Up to this size a copy has all of the text, because that takes no time that anybody could
/// feel. The copy of a longer one only names the file, and has what is another.
const SMALL: u64 = 1 << 20;
/// Changes of more bytes than this are not written after each key.
const MUCH: usize = 1 << 13;

#[derive(Default)]
pub(crate) struct Recovery {
    automatic: Option<Snapshot>,
    /// Whether the last copy could not be written.
    failed: bool,
    /// Whether the last change that was written was a long one.
    slow: bool,
    /// How many keys were typed since the copy was last on the disk.
    typed: usize,
    /// Whether some of the copy is not on the disk yet, or not even written.
    owes: bool,
    /// Whether the text changed while another one was edited.
    pub(crate) aside: bool,
    /// When ex last had a copy written to the disk.
    settled: Option<Instant>,
    /// The name that other editors were told, and the file that tells them.
    pub(crate) marked: Vec<u8>,
    pub(crate) marker: Option<Marker>,
}

/// What a copy lacks, so that it can still be written when there is no editor any more to ask.
enum Owed {
    Nothing,
    Lines {
        /// The size of the copy.
        size: u64,
        form: Form,
        hunks: Vec<(usize, usize, Vec<Text>)>,
    },
    /// Something that could not be written.
    Unknown,
}
/// A copy, the name of its text, and what it lacks.
type Live = (Rc<File>, Vec<u8>, Owed);

thread_local! {
    /// The copies that the editor has now.
    static LIVE: RefCell<Vec<Live>> = const { RefCell::new(Vec::new()) };
    /// The names of the texts that are not saved and have no copy.
    static BARE: RefCell<Vec<Vec<u8>>> = const { RefCell::new(Vec::new()) };
}

/// How much of what was not saved is in a copy.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub enum Copied {
    All,
    /// The last changes are missing.
    Most,
    Nothing,
}

/// Complete the copies as far as the text is known without the editor, which a panic has just
/// ended. Returns the names of the texts that were not saved.
pub fn save_at_panic() -> Vec<(Vec<u8>, Copied)> {
    fn taken<T: Default>(all: &RefCell<T>) -> T {
        all.try_borrow_mut()
            .map(|mut all| std::mem::take(&mut *all))
            .unwrap_or_default()
    }
    let copies = LIVE.try_with(taken).unwrap_or_default();
    let done = copies.into_iter().map(|(file, name, owed)| {
        let whole = match owed {
            Owed::Nothing => true,
            Owed::Lines { size, form, hunks } => {
                let hunks = hunks.iter();
                let part = journal::replaced(
                    form,
                    hunks.map(|(at, old, new)| (*at, *old, new.iter().map(|line| &line[..]))),
                );
                // A part that is not complete does not count.
                let there = (&*file).seek(SeekFrom::Start(size));
                there.and_then(|_| (&*file).write_all(&part)).is_ok()
            }
            Owed::Unknown => false,
        };
        let synced = file.sync_all().is_ok();
        let named = file.metadata().is_ok_and(|data| data.nlink() > 0);
        let copied = match named {
            true if whole && synced => Copied::All,
            true => Copied::Most,
            false => Copied::Nothing,
        };
        (name, copied)
    });
    let bare = BARE.try_with(taken).unwrap_or_default();
    done.chain(bare.into_iter().map(|name| (name, Copied::Nothing)))
        .collect()
}

// Keep the inode open until cleanup, so a replacement cannot reuse its ID.
struct Snapshot {
    file: Rc<File>,
    path: PathBuf,
    name: Vec<u8>,
    /// The file that has the rest of the text, if the copy has not all of it.
    source: Option<Source>,
    form: Form,
    /// The size of what the copy started with, and of all of it.
    first: u64,
    size: u64,
    /// How much of it is on the disk for sure.
    synced: u64,
    retain: bool,
}

impl Snapshot {
    /// Add a part. If there is no room for it, the copy stays as it was.
    fn add(&mut self, part: &[u8]) -> io::Result<()> {
        let there = (&*self.file).seek(SeekFrom::Start(self.size));
        if let Err(error) = there.and_then(|_| (&*self.file).write_all(part)) {
            self.hold(Owed::Unknown);
            let _ = self.file.set_len(self.size);
            return Err(error);
        }
        self.hold(Owed::Nothing);
        self.size += part.len() as u64;
        Ok(())
    }
    /// Say what it lacks.
    fn hold(&self, owed: Owed) {
        let _ = LIVE.try_with(|live| {
            let mut live = live.borrow_mut();
            match live.iter_mut().find(|copy| Rc::ptr_eq(&copy.0, &self.file)) {
                Some(copy) => copy.2 = owed,
                None => live.push((self.file.clone(), self.name.clone(), owed)),
            }
        });
    }
    fn sync(&mut self) -> Result<()> {
        if self.synced != self.size {
            self.file.sync_all().map_err(|_| SAVE)?;
            self.synced = self.size;
        }
        Ok(())
    }
    /// Whether what was added is much more than a new copy would have.
    fn is_long(&self) -> bool {
        self.size - self.first > self.first.max(SMALL)
    }
    fn is_there(&self) -> bool {
        self.file.metadata().is_ok_and(|data| data.nlink() > 0)
            && self.source.as_ref().is_none_or(Source::is_there)
    }
}

impl Drop for Snapshot {
    fn drop(&mut self) {
        let _ = LIVE.try_with(|live| {
            if let Ok(mut live) = live.try_borrow_mut() {
                live.retain(|copy| !Rc::ptr_eq(&copy.0, &self.file));
            }
        });
        // After a panic it is all that is left.
        if !self.retain && !std::thread::panicking() {
            remove_own(&self.file, &self.path);
        }
    }
}

pub(crate) struct Record {
    pub(crate) reader: BufReader<File>,
    pub(crate) time: u128,
    pub(crate) name: Vec<u8>,
    size: u64,
    /// The signature, which says what is in front of the text.
    kind: Vec<u8>,
    pub(crate) path: PathBuf,
    /// The process that wrote it.
    pub(crate) process: Option<u32>,
}

fn read_record(path: &Path) -> io::Result<Record> {
    let meta = fs::symlink_metadata(path)?;
    let mut reader = BufReader::new(checked_file(path, &meta, true)?);
    let mut kind = Vec::new();
    let longest = journal::MAGIC.len() as u64;
    (&mut reader).take(longest).read_until(b'\n', &mut kind)?;
    let known = [journal::MAGIC, FORM, LETTER, EARLIER[0], EARLIER[1]];
    if !known.contains(&&kind[..]) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut time = [0; size_of::<u128>()];
    reader.read_exact(&mut time)?;
    let mut time = u128::from_le_bytes(time);
    let mut name = Vec::new();
    let size;
    if kind == journal::MAGIC {
        reader.read_until(0, &mut name)?;
        let mut head = [0; journal::HEAD];
        reader.read_exact(&mut head)?;
        size = journal::first_part(head).unwrap_or(u64::MAX);
        reader.seek_relative(-(journal::HEAD as i64))?;
        // It is as new as the last change that it got.
        let written = meta.modified()?.duration_since(UNIX_EPOCH);
        time = written.map_or(time, |written| time.max(written.as_nanos()));
    } else {
        let mut length = [0; size_of::<u64>()];
        reader.read_exact(&mut length)?;
        size = u64::from_le_bytes(length);
        reader.read_until(0, &mut name)?;
    }
    // A crash while writing leaves a short record. Prefer the previous completed one.
    let left = meta.len().checked_sub(reader.stream_position()?);
    let complete = match kind == journal::MAGIC {
        true => left >= Some(size),
        false => left == Some(size),
    };
    if !complete || name.pop() != Some(0) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    Ok(Record {
        path: path.to_path_buf(),
        process: process_of(path),
        reader,
        time,
        name,
        size,
        kind,
    })
}

impl Record {
    /// Whether nothing of the copy is missing. A system that stopped can leave one that has
    /// its size and not all of its text.
    fn is_whole(mut self) -> bool {
        if self.kind != journal::MAGIC {
            return self.text().is_ok();
        }
        let mut data = Vec::new();
        self.reader.read_to_end(&mut data).is_ok() && journal::is_whole(&data)
    }
    /// The text, and the form of the file if the copy says it.
    pub(crate) fn text(mut self) -> io::Result<(Kept, bool)> {
        let mut data = Vec::new();
        self.reader.read_to_end(&mut data)?;
        if self.kind == journal::MAGIC {
            return Ok((journal::read(&data)?, true));
        }
        let wrong = || io::Error::from(io::ErrorKind::InvalidData);
        if data.len() as u64 != self.size {
            return Err(wrong());
        }
        let (form, head, known) = if self.kind == FORM {
            let end = data.iter().position(|&b| b == b'\n').ok_or_else(wrong)?;
            let form = Form::from_line(&data[..end]).ok_or_else(wrong)?;
            (form, end + 1, true)
        } else if self.kind == LETTER {
            let known = [Format::Unix, Format::Dos, Format::Mac];
            let named = |ends: &Format| Some(&ends.name().as_bytes()[0]) == data.first();
            let ends = known.into_iter().find(named).ok_or_else(wrong)?;
            let form = Form {
                ends,
                ..Form::default()
            };
            (form, 1, true)
        } else {
            (Form::default(), 0, false)
        };
        data.drain(..head);
        let kept = Kept {
            text: data,
            form,
            changed: false,
        };
        Ok((kept, known))
    }
}

/// The whole name of a file, which is the same for each way to write it.
pub(crate) fn key(name: &[u8]) -> Result<Vec<u8>> {
    let path = std::path::absolute(OsStr::from_bytes(name)).map_err(|_| "Invalid filename")?;
    // Resolve the directory, keeping the final component even for a new
    // or deleted document. A symlink operand remains the user's pathname.
    let path = match (path.parent(), path.file_name()) {
        (Some(dir), Some(base)) => dir.canonicalize().map(|p| p.join(base)).unwrap_or(path),
        _ => path,
    };
    Ok(path.as_os_str().as_bytes().to_vec())
}

/// A folder for copies as its resolved name, so that :cd cannot redirect cleanup. Nobody
/// else can put entries in it, take them away, or lead to another folder.
fn safe_folder(dir: &Path) -> Option<PathBuf> {
    let ours = |m: &Metadata| m.uid() == 0 || m.uid() == bu_sys::user_ids().0;
    if !fs::symlink_metadata(dir).is_ok_and(|m| ours(&m)) {
        return None;
    }
    let dir = dir.canonicalize().ok()?;
    let m = dir.metadata().ok()?;
    // POSIX S_ISVTX protects entries against other writers in shared tmp.
    let shared = m.mode() & 0o022 != 0 && m.mode() & 0o1000 == 0;
    (m.is_dir() && ours(&m) && !shared).then_some(dir)
}

/// The names in the option directory: Vim's reference manual, options.txt. A comma ends
/// one, unless a backslash is before it. Two slashes at the end ask for the whole path in a
/// copy's name, which each recovery copy has inside.
pub(crate) fn folders(value: &[u8]) -> Vec<Vec<u8>> {
    let mut all = vec![Vec::new()];
    let mut rest = value;
    while let Some((&b, tail)) = rest.split_first() {
        rest = tail;
        match (b, all.last_mut()) {
            (b',', _) => all.push(Vec::new()),
            (b' ', Some(name)) if name.is_empty() => {}
            (b'\\', Some(name)) if tail.starts_with(b",") => {
                name.push(b',');
                rest = &tail[1..];
            }
            (_, Some(name)) => name.push(b),
            _ => {}
        }
    }
    all.retain(|name| !name.is_empty());
    all
}

impl Editor {
    /// The file that has the copy for -r, if there is one.
    pub(crate) fn copy_name(&self) -> Option<String> {
        let copy = self.recovery.automatic.as_ref()?;
        Some(copy.path.display().to_string())
    }
    /// The folders for the copies of a file, the best first. After those of the option comes
    /// the one that is always there, because a copy elsewhere is better than none.
    pub(crate) fn recovery_folders(&self, name: &[u8]) -> Vec<PathBuf> {
        let mut all: Vec<PathBuf> = Vec::new();
        let beside = Path::new(OsStr::from_bytes(name)).parent();
        for folder in folders(self.value("directory")) {
            let named = PathBuf::from(OsStr::from_bytes(&super::files::expanded(&folder)));
            // A dot is the folder of the file, and not the current one.
            let relative = folder == b"." || folder.starts_with(b"./");
            all.push(match beside.filter(|_| relative) {
                Some(beside) => beside.join(named),
                None => named,
            });
        }
        all.push("/var/tmp".into());
        all.push("/tmp".into());
        let mut safe: Vec<PathBuf> = Vec::new();
        for dir in all.iter().filter_map(|dir| safe_folder(dir)) {
            if !safe.contains(&dir) {
                safe.push(dir);
            }
        }
        safe
    }

    /// Start a new copy, which has all of the text, or without `whole` names the file that has
    /// most of it if the text is a long one. With `sync` it is on the disk then. It takes the
    /// place of an old copy once it is complete, so that a program that is killed at any moment
    /// leaves one of the two.
    fn snapshot(&mut self, whole: bool, sync: bool, old: Option<&Snapshot>) -> Result<Snapshot> {
        let long =
            |source: &&Source| matches!(source.disk, Disk::File([.., size], _) if size > SMALL);
        let source = self.buffer.source.as_ref().filter(long);
        let source = source.filter(|source| !whole && source.is_there()).cloned();
        let named = source.as_ref().and_then(journal::from_file);
        let text = match (named, self.buffer.lines.since_file.get()) {
            (Some(mut parts), Some(hunks)) => {
                parts.extend(journal::edits(&self.buffer, hunks));
                parts
            }
            _ => journal::whole(&self.buffer),
        };
        let folders = self.recovery_folders(&self.name);
        let copy = folders.iter().find_map(|dir| {
            self.snapshot_in(dir, (&text, source.clone()), sync, old)
                .ok()
        });
        let copy = copy.ok_or(SAVE)?;
        self.buffer.lines.since_copy.restart();
        Ok(copy)
    }

    fn snapshot_in(
        &self,
        dir: &Path,
        (text, source): (&[u8], Option<Source>),
        sync: bool,
        old: Option<&Snapshot>,
    ) -> Result<Snapshot> {
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| SAVE)?
            .as_nanos();
        let id = std::process::id();
        let old = old.filter(|old| old.path.parent() == Some(dir) && is_at(&old.file, &old.path));
        let path = match old {
            Some(old) => old.path.clone(),
            None => dir.join(format!("{PREFIX}{id}-{time}")),
        };
        let unfinished = dir.join(format!("{PREFIX}{id}-{time}{UNFINISHED}"));
        let name = match (&self.name[..], self.number) {
            (b"", 0 | 1) => key(format!("unnamed-{id}").as_bytes())?,
            // Each text without a name has its own.
            (b"", number) => key(format!("unnamed-{id}-{number}").as_bytes())?,
            (name, _) => key(name)?,
        };
        // Only our own old copy gives way, and no other file, a dangling link, or the document
        // itself. O_EXCL with owner read/write permissions does the same for the new one.
        if path.as_os_str().as_bytes() == name
            || old.is_none() && fs::symlink_metadata(&path).is_ok()
        {
            return Err(SAVE);
        }
        let file = closed(&unfinished).map_err(|_| SAVE)?;
        let mut copy = Snapshot {
            file: Rc::new(file),
            path: unfinished,
            name,
            source,
            form: self.buffer.form,
            first: 0,
            size: 0,
            synced: 0,
            retain: false,
        };
        let head = [journal::MAGIC, &time.to_le_bytes(), &copy.name, &[0]].concat();
        copy.add(&head).map_err(|_| SAVE)?;
        copy.add(text).map_err(|_| SAVE)?;
        copy.first = copy.size;
        if sync {
            copy.sync()?;
        }
        fs::rename(&copy.path, &path).map_err(|_| SAVE)?;
        copy.path = path;
        if sync {
            // Not every file system keeps the name with the file. The copy is good without it.
            let _ = File::open(dir).and_then(|dir| dir.sync_all());
        }
        Ok(copy)
    }

    pub fn preserve(&mut self) -> Result<()> {
        // Even if the final write fails on hangup, retain the last good copy.
        let mut old = self.recovery.automatic.take();
        match self.snapshot(true, true, old.as_ref()) {
            Ok(mut copy) => copy.retain = true,
            Err(error) => {
                if let Some(old) = &mut old {
                    old.retain = true;
                }
                self.recovery.automatic = old;
                return Err(error);
            }
        }
        // POSIX ex Asynchronous Events defines preserve as a complete write.
        self.buffer.saved();
        Ok(())
    }

    /// Write what changed to the copy, and with `now` make sure that it is on the disk.
    fn checkpoint_recovery(&mut self, now: bool) -> Result<()> {
        let result = self.write_copy(now);
        if let Some(copy) = self.recovery.automatic.as_ref().filter(|_| result.is_err()) {
            copy.hold(Owed::Unknown);
        }
        result
    }
    fn write_copy(&mut self, now: bool) -> Result<()> {
        if !self.options.ex
            || !self.buffer.modified()
            || !self.flag("swapfile")
            || self.num("updatecount") == 0
        {
            self.recovery.automatic = None;
            (self.recovery.typed, self.recovery.owes) = (0, false);
            let source = self.buffer.source.as_ref();
            if source.is_some_and(|source| source.version == self.buffer.revision()) {
                // An undo went back to what the file has.
                self.buffer.lines.since_file.restart();
            }
            return Ok(());
        }
        let now = now || self.recovery.typed >= self.num("updatecount");
        let long = self.recovery.failed || self.recovery.slow && self.has_much_to_keep();
        if long && !now {
            self.recovery.owes = true;
            self.hold_changes();
            return Ok(());
        }
        // This is the last try until more is typed.
        self.recovery.owes = false;
        if now {
            self.recovery.typed = 0;
        }
        let name = match self.name.is_empty() {
            true => None,
            false => Some(key(&self.name)?),
        };
        let mut copy = self.recovery.automatic.take();
        let fits = |copy: &Snapshot| copy.is_there() && name.is_none_or(|name| name == copy.name);
        let added = match copy.as_mut().filter(|copy| fits(copy)) {
            Some(copy) => self.add_changes(copy),
            None => false,
        };
        let syncs = self.syncs();
        if !added || copy.as_ref().is_some_and(Snapshot::is_long) {
            // The old copy goes away, so the new one has to be on the disk first.
            match self.snapshot(false, syncs && copy.is_some(), copy.as_ref()) {
                Ok(new) => copy = Some(new),
                Err(_) if added => {}
                Err(error) => {
                    // An old copy is better than none.
                    self.recovery.automatic = copy;
                    return Err(error);
                }
            }
        }
        let copy = self.recovery.automatic.insert(copy.ok_or(SAVE)?);
        if now && syncs {
            copy.sync()?;
        }
        self.recovery.owes = syncs && copy.synced != copy.size;
        Ok(())
    }

    /// Vim's reference manual, swapsync.
    fn syncs(&self) -> bool {
        !self.value("swapsync").is_empty()
    }

    /// Whether the changes that are not in the copy yet are many bytes.
    fn has_much_to_keep(&self) -> bool {
        let lines = &self.buffer.lines;
        let mut size = 0;
        let mut rows = lines.since_copy.get().unwrap_or_default().iter();
        rows.any(|hunk| {
            lines.range(hunk.rows()).any(|line| {
                size += line.text.len();
                size > MUCH
            })
        })
    }

    /// Add to the copy what changed since it was last written. Returns whether that is in it.
    fn add_changes(&mut self, copy: &mut Snapshot) -> bool {
        let Some(hunks) = self.buffer.lines.since_copy.get() else {
            return false;
        };
        if hunks.is_empty() && copy.form == self.buffer.form {
            return true;
        }
        let part = journal::edits(&self.buffer, hunks);
        self.recovery.slow = part.len() > MUCH;
        if copy.add(&part).is_err() {
            return false;
        }
        copy.form = self.buffer.form;
        self.buffer.lines.since_copy.restart();
        true
    }

    /// Keep a copy of the unsaved text, after so many typed characters. Returns why that failed,
    /// the first time that it does.
    pub fn keep_copy(&mut self, typed: usize) -> Option<&'static str> {
        self.recovery.typed = self.recovery.typed.saturating_add(typed);
        self.keep(false)
    }
    /// The same, but the copy is written later: `keep_copy` with 0 does that.
    pub fn owe_copy(&mut self, typed: usize) {
        self.recovery.typed = self.recovery.typed.saturating_add(typed);
        if self.recovery.automatic.is_none() {
            self.keep(false);
        }
        self.hold_changes();
    }
    /// See to it that a panic from here on can still bring the copy up to date.
    fn hold_changes(&self) {
        let lines = &self.buffer.lines;
        let copy = self.recovery.automatic.as_ref();
        let Some(copy) = copy else { return };
        let Some(hunks) = lines.since_copy.get() else {
            return copy.hold(Owed::Unknown);
        };
        let new = |hunk: &Hunk| {
            lines
                .range(hunk.rows())
                .map(|line| line.text.clone())
                .collect()
        };
        let hunks: Vec<_> = hunks
            .iter()
            .map(|hunk| (hunk.at, hunk.old, new(hunk)))
            .collect();
        copy.hold(match hunks.is_empty() {
            true => Owed::Nothing,
            false => Owed::Lines {
                size: copy.size,
                form: self.buffer.form,
                hunks,
            },
        });
    }
    /// The same because nothing was typed for a while: what the copy has is on the disk then.
    pub fn settle_copy(&mut self) -> Option<&'static str> {
        self.keep(true)
    }
    /// The same for a line that was typed at ex. It has nothing that runs while it waits for the
    /// next one, so the copy goes to the disk at once, if it did not just do so.
    pub(crate) fn keep_line(&mut self, typed: usize, out: &mut dyn Write) -> Result<()> {
        let settled = self.recovery.settled;
        let error = if settled.is_none_or(|time| time.elapsed() >= Duration::from_secs(1)) {
            let error = self.settle_copy();
            self.recovery.settled = Some(Instant::now());
            error
        } else {
            self.keep_copy(typed)
        };
        match error {
            // The edit goes on without a copy, and says so once.
            Some(error) => writeln!(out, "{error}").map_err(|_| WRITE),
            None => Ok(()),
        }
    }
    fn keep(&mut self, now: bool) -> Option<&'static str> {
        self.mark_open();
        for number in self.changed_aside() {
            self.within(number, |editor| editor.checkpoint_recovery(now));
        }
        let copied = self.checkpoint_recovery(now);
        let bare = self.without_copy();
        let _ = BARE.try_with(|names| names.replace(bare));
        let known = std::mem::replace(&mut self.recovery.failed, copied.is_err());
        copied.err().filter(|_| !known)
    }
    /// The names of the texts that are not saved, and that have no copy either, because no folder
    /// takes one or an option says so.
    fn without_copy(&self) -> Vec<Vec<u8>> {
        let mut numbers = self.unsaved_without(|recovery| recovery.automatic.is_none());
        numbers.retain(|_| self.options.ex);
        let name = |number| match self.name_of(number) {
            Some(name) if !name.is_empty() => key(name).unwrap_or_else(|_| name.to_vec()),
            _ => self.called(number).to_vec(),
        };
        numbers.into_iter().map(name).collect()
    }
    /// How long nothing has to be typed until `settle_copy` has something to do: Vim's
    /// reference manual, updatetime.
    pub fn copy_waits(&self) -> Option<Duration> {
        let time = Duration::from_millis(self.num("updatetime") as u64);
        self.recovery.owes.then_some(time)
    }

    /// The text is what the file of a name has, whose form is known.
    pub(crate) fn is_in_file(&mut self, name: &[u8], form: Form) {
        self.buffer.source = None;
        let last = self.buffer.line(self.buffer.len()).unwrap_or_default();
        // Some texts are other ones after they were written and read: one without an end after
        // an empty line, and one with a Ctrl-Z at its end that is no text there.
        let apart =
            form.open && last.is_empty() || form.ends == Format::Dos && last.ends_with(&[26]);
        let Ok(path) = key(name) else { return };
        if matches!(self.disk, Disk::File(..)) && self.options.ex && !apart {
            let (disk, version) = (self.disk, self.buffer.revision());
            self.buffer.is_in(Source {
                path,
                disk,
                form,
                version,
            });
        }
    }

    /// A file is written next. If the copy needs what is in it, the copy gets all of the text
    /// first, because the writing can end halfway.
    pub(crate) fn keep_text_of(&mut self, path: &Path) {
        let copy = self.recovery.automatic.as_ref();
        let source = copy.and_then(|copy| copy.source.as_ref());
        if source.is_some_and(|source| source.disk.is_at(path)) {
            let old = self.recovery.automatic.take();
            let new = self.snapshot(true, self.syncs(), old.as_ref()).ok();
            self.recovery.automatic = new.or(old);
        }
    }

    /// The copies in the folders for a file, those of other files too.
    pub(crate) fn records(&self, name: &[u8]) -> impl Iterator<Item = Record> {
        let folders = self.recovery_folders(name).into_iter();
        let entries = folders.filter_map(|dir| fs::read_dir(dir).ok()).flatten();
        entries.flatten().filter_map(|entry| {
            let (path, file) = (entry.path(), entry.file_name());
            if !file.as_bytes().starts_with(PREFIX.as_bytes()) {
                return None;
            }
            // An editor that was killed left it, or a user gave a complete copy this name.
            let unfinished = file.as_bytes().ends_with(UNFINISHED.as_bytes());
            if unfinished && !read_record(&path).is_ok_and(Record::is_whole) {
                clear_unfinished(&path);
                return None;
            }
            read_record(&path).ok()
        })
    }

    pub fn list_recovery(&self, out: &mut dyn Write) -> Result<()> {
        for record in self.records(b"") {
            out.write_all(&seen(&record.name))
                .and_then(|()| out.write_all(b"\n"))
                .map_err(|_| WRITE)?;
        }
        Ok(())
    }

    /// Say something beside the result of a command, on the message line if there is a screen.
    fn remark(&mut self, text: &str) {
        match (self.options.script, self.ask) {
            (true, _) => {}
            (_, true) => self.note = text.into(),
            _ => bu_sys::eprintln!("{text}"),
        }
    }

    /// Take up the edits of a file that were not saved, from their latest copy.
    pub fn recover(&mut self, name: &[u8], force: bool) -> Result<()> {
        self.can_leave()?;
        if !force && self.buffer.modified() {
            return Err(MODIFIED);
        }
        let name = if name.is_empty() {
            self.name.clone()
        } else {
            name.to_vec()
        };
        if name.is_empty() {
            return Err("No current filename");
        }
        let target = key(&name)?;
        let mut matches = self.records(&name).filter(|r| r.name == target);
        let Some(first) = matches.next() else {
            return Err(self.blame(&name, NO_COPY));
        };
        let mut latest = first;
        let mut previous = false;
        for other in matches {
            previous = true;
            if other.time > latest.time {
                latest = other;
            }
        }
        if previous {
            self.remark("Previous versions are available for recovery");
        }
        let (kept, known) = latest.text().map_err(|_| READ)?;
        if kept.changed {
            self.remark("The file changed after these edits. Look at the places of all of them");
        }
        let (mut data, mut form) = (kept.text, kept.form);
        let number = self.number_of(&name).unwrap_or(0);
        if !known {
            form = self.decode(&mut data, true).0;
        }
        self.make_room(number, &name, false);
        self.load(&name, data, form);
        self.disk = super::files::Disk::now(&name);
        self.buffer.filed = true;
        self.buffer.mark_recovered();
        if self.ask {
            self.arrive_at((1, 0));
        }
        Ok(())
    }
}
