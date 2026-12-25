//! POSIX.1-2024 ex, Preserve, Recover and -r.
use super::{
    format::{Form, Format},
    openers::Marker,
    seen, Editor, Result, MODIFIED, WRITE,
};
use std::{
    ffi::OsStr,
    fs::{self, File, Metadata, OpenOptions},
    io::{self, BufRead, BufReader, Read, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const SAVE: &str = "Cannot preserve edit buffer";
const READ: &str = "Cannot read recovery data";
// Private format v3: signature, Unix nanoseconds (u128 LE), length of what comes
// after the name (u64 LE), absolute pathname terminated by NUL, a line for the
// form of the file, then the text with a newline after each line.
const MAGIC: &[u8] = b"Wonderland ex recovery 3\n";
// Earlier builds wrote the first letter of the file's format instead of the line, and before
// that the bytes of the file.
const LETTER: &[u8] = b"Wonderland ex recovery 2\n";
const EARLIER: [&[u8]; 2] = [b"Wonderland ex recovery 1\n", b"Breenix ex recovery 1\n"];
pub(crate) const PREFIX: &str = ".bu-ex-";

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

/// Remove a file, if its name still leads to the one that is open.
pub(crate) fn remove_own(file: &File, path: &Path) {
    if let (Ok(opened), Ok(current)) = (file.metadata(), fs::symlink_metadata(path)) {
        if same(&opened, &current) {
            let _ = fs::remove_file(path);
        }
    }
}

fn checked_file(path: &Path, before: &Metadata, private: bool) -> io::Result<File> {
    // POSIX file mode bits: startup files forbid group/other writes,
    // private recovery records also forbid other access and hard links.
    let allowed = |m: &Metadata| {
        m.is_file()
            && (m.uid() == bu_sys::user_ids().0 || !private && m.uid() == 0)
            && (!private || m.nlink() == 1)
            && m.mode() & (if private { 0o077 } else { 0o022 }) == 0
    };
    if !allowed(before) {
        return Err(io::ErrorKind::PermissionDenied.into());
    }
    let file = opened(path)?;
    let after = file.metadata()?;
    if !same(before, &after) || !allowed(&after) {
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

#[derive(Default)]
pub(crate) struct Recovery {
    automatic: Option<Snapshot>,
    /// Whether the last copy could not be written.
    failed: bool,
    expired: bool,
    /// The name that other editors were told, and the file that tells them.
    pub(crate) marked: Vec<u8>,
    pub(crate) marker: Option<Marker>,
}

// Keep the inode open until cleanup, so a replacement cannot reuse its ID.
struct Snapshot {
    file: File,
    path: PathBuf,
    name: Vec<u8>,
    created: Instant,
    retain: bool,
}

impl Drop for Snapshot {
    fn drop(&mut self) {
        if !self.retain {
            remove_own(&self.file, &self.path);
        }
    }
}

impl Recovery {
    /// Make a copy at the next chance, however new the last one is.
    pub(crate) fn expire(&mut self) {
        self.expired = true;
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
    let mut signature = Vec::new();
    let longest = MAGIC.len() as u64;
    (&mut reader)
        .take(longest)
        .read_until(b'\n', &mut signature)?;
    if ![MAGIC, LETTER].contains(&&signature[..]) && !EARLIER.contains(&&signature[..]) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let mut time = [0; size_of::<u128>()];
    let mut size = [0; size_of::<u64>()];
    reader.read_exact(&mut time)?;
    reader.read_exact(&mut size)?;
    let header = (signature.len() + time.len() + size.len()) as u64;
    let size = u64::from_le_bytes(size);
    let mut name = Vec::new();
    reader.read_until(0, &mut name)?;
    // A crash while writing leaves a short record. Prefer
    // the previous completed checkpoint.
    if meta.len().checked_sub(header + name.len() as u64) != Some(size) || name.pop() != Some(0) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let file = path.file_name().and_then(OsStr::to_str);
    let process = file.and_then(|file| file.strip_prefix(PREFIX)?.split('-').next());
    Ok(Record {
        path: path.to_path_buf(),
        process: process.and_then(|process| process.parse().ok()),
        reader,
        time: u128::from_le_bytes(time),
        name,
        size,
        kind: signature,
    })
}

impl Record {
    /// The text, and the form of the file if the copy says it.
    pub(crate) fn text(mut self) -> io::Result<(Vec<u8>, Option<Form>)> {
        let mut data = Vec::new();
        self.reader.read_to_end(&mut data)?;
        let wrong = || io::Error::from(io::ErrorKind::InvalidData);
        if data.len() as u64 != self.size {
            return Err(wrong());
        }
        let (form, head) = if self.kind == MAGIC {
            let end = data.iter().position(|&b| b == b'\n').ok_or_else(wrong)?;
            (Form::from_line(&data[..end]).ok_or_else(wrong)?, end + 1)
        } else if self.kind == LETTER {
            let known = [Format::Unix, Format::Dos, Format::Mac];
            let named = |ends: &Format| Some(&ends.name().as_bytes()[0]) == data.first();
            let ends = known.into_iter().find(named).ok_or_else(wrong)?;
            (
                Form {
                    ends,
                    ..Form::default()
                },
                1,
            )
        } else {
            return Ok((data, None));
        };
        data.drain(..head);
        Ok((data, Some(form)))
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
/// one, unless a backslash is before it. A slash at the end asks Vim for the whole path in
/// a copy's name, which each copy here has inside.
fn folders(value: &[u8]) -> Vec<Vec<u8>> {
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
    for name in &mut all {
        while name.len() > 1 && name.ends_with(b"/") {
            name.pop();
        }
    }
    all.retain(|name| !name.is_empty());
    all
}

impl Editor {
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

    fn snapshot(&self) -> Result<Snapshot> {
        let folders = self.recovery_folders(&self.name);
        let copy = folders.iter().find_map(|dir| self.snapshot_in(dir).ok());
        copy.ok_or(SAVE)
    }

    fn snapshot_in(&self, dir: &Path) -> Result<Snapshot> {
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| SAVE)?
            .as_nanos();
        let id = std::process::id();
        let path = dir.join(format!("{PREFIX}{id}-{time}"));
        let name = match (&self.name[..], self.number) {
            (b"", 0 | 1) => key(format!("unnamed-{id}").as_bytes())?,
            // Each text without a name has its own.
            (b"", number) => key(format!("unnamed-{id}-{number}").as_bytes())?,
            (name, _) => key(name)?,
        };
        // O_EXCL with owner read/write permissions protects a pre-existing
        // file, including a dangling link or the document itself.
        if path.as_os_str().as_bytes() == name {
            return Err(SAVE);
        }
        let file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&path)
            .map_err(|_| SAVE)?;
        let mut snap = Snapshot {
            file,
            path,
            name,
            created: Instant::now(),
            retain: false,
        };
        // The form could not be told from the text, so it goes with it.
        let form = self.buffer.form.line();
        let data = [form.as_bytes(), &self.buffer.bytes()].concat();
        let f = &mut snap.file;
        for part in [
            MAGIC,
            &time.to_le_bytes(),
            &(data.len() as u64).to_le_bytes(),
            &snap.name,
            &[0],
            &data,
        ] {
            f.write_all(part).map_err(|_| SAVE)?;
        }
        f.sync_all().map_err(|_| SAVE)?;
        Ok(snap)
    }

    pub fn preserve(&mut self) -> Result<()> {
        // Even if the final write fails on hangup, retain the last good copy.
        let mut snap = self.snapshot().inspect_err(|_| {
            if let Some(old) = &mut self.recovery.automatic {
                old.retain = true;
            }
        })?;
        snap.retain = true;
        self.recovery.automatic = None;
        // POSIX ex Asynchronous Events defines preserve as a complete write.
        self.buffer.saved();
        Ok(())
    }

    fn checkpoint_recovery(&mut self) -> Result<()> {
        if !self.options.ex || !self.buffer.modified() || !self.flag("swapfile") {
            self.recovery.automatic = None;
            return Ok(());
        }
        // POSIX -r leaves the interval unspecified. Save the first change,
        // then coalesce edits for one second to limit sync traffic.
        let expired = std::mem::take(&mut self.recovery.expired);
        if let Some(old) = &self.recovery.automatic {
            if old.created.elapsed() < Duration::from_secs(1)
                && !expired
                && (self.name.is_empty() || old.name == key(&self.name)?)
            {
                return Ok(());
            }
        }
        self.recovery.automatic = Some(self.snapshot()?);
        Ok(())
    }

    /// Keep a copy of the unsaved text. Returns why that failed, the first time that it does.
    pub fn keep_copy(&mut self) -> Option<&'static str> {
        self.mark_open();
        let copied = self.checkpoint_recovery();
        let known = std::mem::replace(&mut self.recovery.failed, copied.is_err());
        copied.err().filter(|_| !known)
    }

    /// The copies in the folders for a file, those of other files too.
    pub(crate) fn records(&self, name: &[u8]) -> impl Iterator<Item = Record> {
        let folders = self.recovery_folders(name).into_iter();
        let entries = folders.filter_map(|dir| fs::read_dir(dir).ok()).flatten();
        entries.flatten().filter_map(|entry| {
            if entry.file_name().as_bytes().starts_with(PREFIX.as_bytes()) {
                read_record(&entry.path()).ok()
            } else {
                None
            }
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

    pub fn recover(&mut self, name: &[u8], force: bool) -> Result<()> {
        self.not_aside()?;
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
            self.remark("No recovery information, editing file");
            return self.open(&name, &mut io::sink());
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
        let (mut data, form) = latest.text().map_err(|_| READ)?;
        let number = self.number_of(&name).unwrap_or(0);
        let form = match form {
            Some(form) => form,
            None => self.decode(&mut data, true).0,
        };
        self.make_room(number, &name, false);
        self.load(&name, &data, form);
        self.disk = super::files::Disk::now(&name);
        self.buffer.mark_recovered();
        if self.ask {
            self.arrive_at((1, 0));
        }
        Ok(())
    }
}
