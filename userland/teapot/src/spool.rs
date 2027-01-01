//! A body that waits: in memory, and beyond that in a file without a name.
use crate::{
    dav::Names,
    owned::{id, id_of, Id},
    serve::as_path,
};
use std::{
    fs::{self, File, OpenOptions, Permissions},
    io::{self, Write},
    os::unix::fs::{FileExt, OpenOptionsExt, PermissionsExt},
    path::Path,
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, OnceLock,
    },
};

/// What came of a body, oldest first: the file has the first part of it, and memory the rest.
#[derive(Default)]
pub struct Spool {
    memory: Vec<u8>,
    /// The name of the file, if it keeps that. It goes before the file does, whose number is that of
    /// no other file until then. Copies of a body that others can see share it, as `file_all` says.
    name: Option<Arc<Held>>,
    file: Option<File>,
    /// How much is in the file, and how much of all was read.
    filed: u64,
    at: u64,
    /// Where that begins in the file.
    base: u64,
    /// Whether the file is that of a cache, which has all of the body anyway.
    is_theirs: bool,
    keep: Keep,
    /// The name that the file has, or had.
    path: Vec<u8>,
}

/// The name of a file or a folder that this process made. It goes away with this, unless something
/// takes it. A client can move the folder around it, so what has the name then can be something else,
/// which stays.
pub struct Held {
    path: Vec<u8>,
    id: Id,
    /// Whose turn it takes to go, unless it goes at once.
    names: Option<Names>,
    /// Whether it does not go at all, once a location has said so.
    stays: OnceLock<bool>,
}
impl Held {
    /// Take over what was made by a name.
    pub fn new(path: Vec<u8>, id: Id, names: Option<&Names>) -> Self {
        Self {
            path,
            id,
            names: names.cloned(),
            stays: OnceLock::new(),
        }
    }
    /// The same for an open file, which another one can have replaced by that name since.
    fn of(path: Vec<u8>, file: &File, names: Option<&Names>) -> io::Result<Self> {
        Ok(Self::new(path, id_of(&file.metadata()?), names))
    }
    pub fn path(&self) -> &Path {
        as_path(&self.path)
    }
    /// Whether it is right for a location that has its files in this folder, and lets them stay or not.
    fn suits(&self, folder: &[u8], stays: bool) -> bool {
        let slash = self.path.iter().rposition(|byte| *byte == b'/');
        slash.is_some_and(|slash| self.path[..slash] == *folder)
            && self.stays.get().is_none_or(|own| *own == stays)
    }
    /// Leave it where it is.
    pub fn leave(mut self) {
        self.path.clear();
    }
    /// The same name, in place of which nothing stays here.
    pub fn take(&mut self) -> Self {
        Self {
            path: std::mem::take(&mut self.path),
            id: self.id,
            names: self.names.take(),
            stays: self.stays.clone(),
        }
    }
    /// Put the file in the place of another one, or of none.
    pub fn become_file(self, path: &[u8]) -> io::Result<()> {
        if id(self.path())? != self.id {
            return Err(io::ErrorKind::NotFound.into());
        }
        fs::rename(self.path(), as_path(path))?;
        self.leave();
        Ok(())
    }
}
impl Drop for Held {
    fn drop(&mut self) {
        if self.path.is_empty() || self.stays.get() == Some(&true) {
            return;
        }
        let (path, own) = (std::mem::take(&mut self.path), self.id);
        let go = move || {
            if id(as_path(&path)).is_ok_and(|id| id == own) {
                let _ = clear(as_path(&path));
            }
        };
        match &self.names {
            Some(names) => names.soon(go),
            None => go(),
        }
    }
}
/// Remove something that has only a name of this server, with all that is in it.
pub fn clear(path: &Path) -> io::Result<()> {
    if !fs::symlink_metadata(path)?.is_dir() {
        return fs::remove_file(path);
    }
    // A copy has the rights of its source.
    let _ = fs::set_permissions(path, Permissions::from_mode(0o700));
    for entry in fs::read_dir(path)? {
        clear(&entry?.path())?;
    }
    fs::remove_dir(path)
}

/// How much waits in memory before a file gets it, and what is large enough to go there at once.
const PART: usize = 1 << 16;
const LARGE: usize = 1 << 14;
/// Puts what comes in small parts into a file.
pub struct Writer {
    file: File,
    waiting: Vec<u8>,
    /// How many bytes are in the file.
    size: u64,
}
impl Writer {
    /// Begin a new file with some bytes.
    pub fn new(file: File, waiting: Vec<u8>) -> Self {
        Self {
            file,
            waiting,
            size: 0,
        }
    }
    pub fn put(&mut self, bytes: &[u8]) -> io::Result<()> {
        if bytes.len() < LARGE {
            self.waiting.extend(bytes);
            return match self.waiting.len() < PART {
                true => Ok(()),
                false => self.flush(),
            };
        }
        let both = [&self.waiting[..], bytes].map(io::IoSlice::new);
        let count = self.file.write_vectored(&both)?;
        self.size += count as u64;
        // What the first call left, if anything.
        let ahead = count.min(self.waiting.len());
        self.waiting.drain(..ahead);
        self.flush()?;
        let rest = &bytes[count - ahead..];
        self.file.write_all(rest)?;
        self.size += rest.len() as u64;
        Ok(())
    }
    /// Have all that is here so far in the file. If this fails, nobody knows how much of it is.
    pub fn flush(&mut self) -> io::Result<()> {
        self.file.write_all(&self.waiting)?;
        self.size += self.waiting.len() as u64;
        self.waiting.clear();
        Ok(())
    }
    /// The file, and how much is in it.
    pub fn whole(&self) -> (&File, u64) {
        (&self.file, self.size)
    }
    /// Write what is in the file to another one.
    pub fn copy_to(&self, mut to: &File) -> io::Result<()> {
        let mut part = vec![0; PART];
        let mut at = 0;
        while at < self.size {
            let count = self.file.read_at(&mut part, at)?;
            if count == 0 {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            to.write_all(&part[..count])?;
            at += count as u64;
        }
        Ok(())
    }
}

/// Whether the file of a body has a name, and what kind of one.
#[derive(Default)]
enum Keep {
    #[default]
    Nothing,
    /// One of this server, for a file on its way to its place, which takes turns to go.
    Undone(Names),
    /// One that others can see, for a program that reads the body there.
    Seen,
}

/// Gives each file a name of its own for the moment that it has one.
static NUMBER: AtomicU64 = AtomicU64::new(0);

impl Spool {
    /// How many bytes are there to read.
    pub fn len(&self) -> u64 {
        self.filed + self.memory.len() as u64 - self.at
    }
    /// How many bytes came, read or not.
    pub fn size(&self) -> u64 {
        self.filed + self.memory.len() as u64
    }
    /// How much of the memory is in use.
    pub fn held(&self) -> usize {
        self.memory.len()
    }
    pub fn filed(&self) -> u64 {
        self.filed
    }
    /// All of it, unless a part is in a file.
    pub fn whole(&self) -> Option<&[u8]> {
        (self.filed == 0).then_some(&self.memory)
    }
    pub fn put(&mut self, bytes: &[u8]) {
        self.memory.extend(bytes);
    }
    /// The memory, for more bytes at its end.
    pub fn end(&mut self) -> &mut Vec<u8> {
        &mut self.memory
    }
    /// Move what is in memory to the file, or as much of it as lets the file have at most so many
    /// bytes. The answer is the name that a new file had.
    pub fn spill(&mut self, folder: &[u8], most: u64) -> io::Result<Option<Vec<u8>>> {
        let mut name = None;
        if self.is_theirs && self.filed == 0 {
            // The cache gave the file up, and parts of it may still be on their way to the client.
            (self.file, self.base, self.is_theirs) = (None, 0, false);
        }
        if self.file.is_none() {
            let (start, names) = match &self.keep {
                Keep::Nothing => (UNDONE, None),
                Keep::Undone(names) => (UNDONE, Some(names)),
                Keep::Seen => (&b""[..], None),
            };
            let (file, held) = new_file(&[folder, b"/", start].concat(), names)?;
            self.path.clone_from(&held.path);
            (self.file, name) = (Some(file), Some(held.path.clone()));
            self.name = (!matches!(self.keep, Keep::Nothing)).then(|| Arc::new(held));
        }
        if let Some(file) = &self.file {
            let room = usize::try_from(most.saturating_sub(self.filed)).unwrap_or(usize::MAX);
            let count = room.min(self.memory.len());
            file.write_all_at(&self.memory[..count], self.base + self.filed)?;
            self.filed += count as u64;
            self.memory.drain(..count);
        }
        Ok(name)
    }
    /// Give up what is in memory, since it is the end of the first so many bytes of a file. This
    /// fails where another file has the part before that.
    pub fn leave_to(&mut self, file: &File, end: u64) -> io::Result<()> {
        if !self.is_theirs {
            if self.filed > 0 {
                return Err(io::ErrorKind::AlreadyExists.into());
            }
            (self.file, self.is_theirs) = (Some(file.try_clone()?), true);
        }
        if self.filed == 0 {
            self.base = end - self.memory.len() as u64;
        }
        self.filed += self.memory.len() as u64;
        self.memory.clear();
        Ok(())
    }
    /// Where the next bytes are, if they are in a file: from one offset to another.
    pub fn filed_part(&self) -> Option<(&File, u64, u64)> {
        let file = self.file.as_ref().filter(|_| self.at < self.filed)?;
        Some((file, self.base + self.at, self.base + self.filed))
    }
    /// Go on behind so many bytes, which went another way.
    pub fn skip(&mut self, count: u64) {
        self.at += count;
    }
    /// Append at most so many bytes to `out`.
    pub fn read(&mut self, out: &mut Vec<u8>, most: usize) -> io::Result<usize> {
        let start = out.len();
        if let Some(left) = self.filed.checked_sub(self.at).filter(|left| *left > 0) {
            let count = usize::try_from(left).unwrap_or(usize::MAX).min(most);
            out.resize(start + count, 0);
            if let Some(file) = &self.file {
                file.read_exact_at(&mut out[start..], self.base + self.at)?;
            }
            self.at += count as u64;
            return Ok(count);
        }
        let from = (self.at - self.filed) as usize;
        let count = (self.memory.len() - from).min(most);
        out.extend(&self.memory[from..from + count]);
        self.at += count as u64;
        Ok(count)
    }
    /// Take all that is in memory and was not read, in place of an empty buffer.
    pub fn swap(&mut self, out: &mut Vec<u8>) -> bool {
        let fits = self.filed == 0 && self.at == 0 && !self.memory.is_empty();
        if fits {
            out.clear();
            std::mem::swap(out, &mut self.memory);
        }
        fits
    }
    /// Give up what was read, once that is all of it. The next bytes use the file again.
    pub fn forget(&mut self) {
        if self.len() == 0 {
            self.memory.clear();
            (self.filed, self.at) = (0, 0);
        }
    }
    pub fn clear(&mut self) {
        self.at += self.len();
        self.forget();
    }
    /// Another one with the same bytes, which reads them on its own.
    pub fn copy(&self) -> io::Result<Self> {
        let mut own = Self::default();
        own.memory.clone_from(&self.memory);
        own.file = self.file.as_ref().map(File::try_clone).transpose()?;
        (own.filed, own.base, own.is_theirs) = (self.filed, self.base, self.is_theirs);
        own.path.clone_from(&self.path);
        if matches!(self.keep, Keep::Seen) {
            (own.keep, own.name) = (Keep::Seen, self.name.clone());
        }
        Ok(own)
    }
    /// Read it from its beginning again.
    pub fn rewind(&mut self) {
        self.at = 0;
    }
    /// Have the file of what does not fit in memory keep its name, for `take_name`.
    pub fn keep_name(&mut self, names: Names) {
        self.keep = Keep::Undone(names);
    }
    /// Have the file keep a name that others can use.
    pub fn show_name(&mut self) {
        if matches!(self.keep, Keep::Nothing) {
            self.keep = Keep::Seen;
        }
    }
    /// Have all of the body in a file with a name, which stays there with STAYS. Copies share one only
    /// where both are the same.
    pub fn file_all(&mut self, folder: &[u8], stays: bool) -> io::Result<()> {
        let is_seen = matches!(self.keep, Keep::Seen);
        let suits = |name: &Arc<Held>| !is_seen || name.suits(folder, stays);
        if self.file.is_some() && !self.name.as_ref().is_some_and(suits) {
            // Nothing can give a file a name that had none, and the one of another location is its own.
            let mut own = Self::default();
            own.show_name();
            own.spill(folder, 0)?;
            let at = self.at;
            let written = own.file.as_ref().map_or(Ok(()), |file| self.write_to(file));
            (own.filed, own.at) = (std::mem::replace(&mut self.at, at), at);
            written?;
            *self = own;
        }
        self.spill(folder, u64::MAX)?;
        if let Some(name) = self
            .name
            .as_ref()
            .filter(|_| matches!(self.keep, Keep::Seen))
        {
            let _ = name.stays.set(stays);
        }
        Ok(())
    }
    /// The name that the file has, or had, if there is one.
    pub fn path(&self) -> Option<&[u8]> {
        Some(&self.path[..]).filter(|path| !path.is_empty())
    }
    /// The file and its name, if it has one that nothing else needs. All of the body is in it then.
    pub fn take_name(&mut self) -> io::Result<Option<(&File, Held)>> {
        if self.name.is_some() {
            self.spill(b"", u64::MAX)?;
        }
        let name = self.name.take().and_then(Arc::into_inner);
        Ok(self.file.as_ref().zip(name))
    }
    /// Write all of it to a file.
    pub fn write_to(&mut self, mut to: &File) -> io::Result<()> {
        self.rewind();
        let mut part = Vec::new();
        while self.read(&mut part, 1 << 16)? > 0 {
            to.write_all(&part)?;
            part.clear();
        }
        Ok(())
    }
}

/// How the name of something begins that is not done yet. No client can give one like it.
pub const UNDONE: &[u8] = b".teapot-";
/// The beginning of such a name in the folder of a file.
pub fn beside(file: &[u8]) -> Vec<u8> {
    let slash = file.iter().rposition(|byte| *byte == b'/');
    [&file[..slash.map_or(0, |slash| slash + 1)], UNDONE].concat()
}
/// Such a name beside a file, whose place it can take in one step. Nothing has it.
pub fn unused(file: &[u8]) -> Vec<u8> {
    numbered(&beside(file))
}
/// A path that nothing has, with this beginning.
fn numbered(start: &[u8]) -> Vec<u8> {
    loop {
        let number = NUMBER.fetch_add(1, Ordering::Relaxed);
        let end = format!("{}-{number:010}", std::process::id());
        let path = [start, end.as_bytes()].concat();
        // A process of the same number can have left one behind.
        if fs::symlink_metadata(as_path(&path)).is_err() {
            return path;
        }
    }
}
/// A new file whose name begins like this. Without that name, nobody else can open it.
pub fn new_file(start: &[u8], names: Option<&Names>) -> io::Result<(File, Held)> {
    let path = numbered(start);
    let mut options = OpenOptions::new();
    options.read(true).write(true).create_new(true).mode(0o600);
    let file = options.open(as_path(&path))?;
    let held = Held::of(path, &file, names)?;
    Ok((file, held))
}

#[test]
fn a_body_in_two_places() {
    let folder = std::env::temp_dir();
    let folder = std::os::unix::ffi::OsStrExt::as_bytes(folder.as_os_str());
    let mut spool = Spool::default();
    let mut out = Vec::new();
    spool.put(b"abc");
    assert_eq!(spool.read(&mut out, 2).unwrap(), 2);
    assert!(spool.spill(folder, u64::MAX).unwrap().is_some());
    spool.put(b"defg");
    assert!(spool.spill(folder, 5).unwrap().is_none());
    assert_eq!((spool.len(), spool.held(), spool.filed()), (5, 2, 5));
    while spool.read(&mut out, 2).unwrap() > 0 {}
    assert_eq!(out, b"abcdefg");
    spool.rewind();
    out.clear();
    assert_eq!(spool.read(&mut out, 9).unwrap(), 5);
    assert!(!spool.swap(&mut Vec::new()));
    spool.read(&mut out, 9).unwrap();
    spool.forget();
    spool.put(b"h");
    assert!(spool.swap(&mut out));
    assert_eq!((out, spool.len()), (b"h".to_vec(), 0));
}
/// A body whose file lost its name gets another one, which its copies share where they need the same
/// of it. It goes with the last.
#[test]
fn a_body_gets_a_file_with_a_name() {
    let folder = std::env::temp_dir();
    let folder = std::os::unix::ffi::OsStrExt::as_bytes(folder.as_os_str());
    let name = |spool: &Spool| as_path(spool.path().unwrap()).to_path_buf();
    let mut spool = Spool::default();
    spool.put(b"abc");
    spool.spill(folder, u64::MAX).unwrap();
    spool.put(b"de");
    assert!(!name(&spool).exists());
    // Without a place for the new file, the old one still has all of it.
    assert!(spool.file_all(b"/dev/null", false).is_err());
    assert_eq!(spool.len(), 5);
    spool.file_all(folder, false).unwrap();
    let path = name(&spool);
    assert_eq!(fs::read(&path).unwrap(), b"abcde");
    let mut copy = spool.copy().unwrap();
    copy.file_all(folder, false).unwrap();
    assert_eq!(name(&copy), path);
    drop(spool);
    let mut out = Vec::new();
    copy.read(&mut out, 9).unwrap();
    assert_eq!((&out[..], path.exists()), (&b"abcde"[..], true));
    // Where it stays, or belongs in another folder, a copy has a file of its own.
    let other = [folder, b"/."].concat();
    for (folder, stays) in [(folder, true), (&other, true), (&other, false)] {
        let mut own = copy.copy().unwrap();
        own.file_all(folder, stays).unwrap();
        let path = name(&own);
        assert_eq!(fs::read(&path).unwrap(), b"abcde");
        assert!(own.path().unwrap().starts_with(&[folder, b"/"].concat()));
        drop(own);
        assert_eq!(path.exists(), stays);
        let _ = fs::remove_file(path);
    }
    assert!(path.exists());
    drop(copy);
    assert!(!path.exists());
}
/// A cache that gives its file up leaves what the client still needs in memory.
#[test]
fn a_body_in_the_file_of_a_cache() {
    let folder = std::env::temp_dir();
    let folder = std::os::unix::ffi::OsStrExt::as_bytes(folder.as_os_str());
    let (theirs, _) = new_file(&[folder, b"/"].concat(), None).unwrap();
    theirs.write_all_at(b"headabcd", 0).unwrap();
    let (mut spool, mut out) = (Spool::default(), Vec::new());
    spool.put(b"abcd");
    spool.leave_to(&theirs, 8).unwrap();
    spool.read(&mut out, 9).unwrap();
    spool.forget();
    spool.put(b"efg");
    assert!(spool.spill(folder, 2).unwrap().is_some());
    assert!(spool.leave_to(&theirs, 11).is_err());
    while spool.read(&mut out, 9).unwrap() > 0 {}
    assert_eq!(out, b"abcdefg");
    assert_eq!(theirs.metadata().unwrap().len(), 8);
}
/// A client can delete the file of an upload that is not over, or move the folder around it, and then
/// something else can have its name. That stays when the upload ends, and does not become its file.
#[test]
fn what_another_has_by_the_name_stays() {
    use std::os::unix::ffi::OsStrExt;
    let folder = std::env::temp_dir().join(format!("teapot-held-{}", std::process::id()));
    let _ = fs::remove_dir_all(&folder);
    fs::create_dir_all(&folder).unwrap();
    let bytes = folder.as_os_str().as_bytes();
    let names = Names::default();
    names.prepare(&[bytes, b"/pid"].concat()).unwrap();
    let begin = || {
        let mut spool = Spool::default();
        spool.keep_name(names.clone());
        spool.put(b"a part");
        let name = spool.spill(bytes, u64::MAX).unwrap().unwrap();
        assert!(name.starts_with(&[bytes, b"/.teapot-"].concat()));
        (spool, as_path(&name).to_path_buf())
    };
    let (spool, name) = begin();
    drop(spool);
    assert!(!name.exists());
    for is_folder in [true, false] {
        for ends in [true, false] {
            let (mut spool, name) = begin();
            fs::remove_file(&name).unwrap();
            let file = if is_folder {
                name.join("x")
            } else {
                name.clone()
            };
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(&file, "theirs").unwrap();
            if ends {
                let (_, held) = spool.take_name().unwrap().unwrap();
                assert!(held.become_file(&[bytes, b"/new"].concat()).is_err());
            }
            drop(spool);
            assert_eq!(fs::read_to_string(&file).unwrap(), "theirs");
            clear(&name).unwrap();
        }
    }
    // It can have the name before the server has even looked at its own file.
    let (path, moved) = (folder.join("x"), folder.join("moved"));
    let file = File::create_new(&path).unwrap();
    fs::rename(&path, moved).unwrap();
    fs::write(&path, "theirs").unwrap();
    let held = Held::of([bytes, b"/x"].concat(), &file, Some(&names)).unwrap();
    assert!(held.become_file(&[bytes, b"/new"].concat()).is_err());
    assert_eq!(fs::read_to_string(path).unwrap(), "theirs");
    clear(&folder).unwrap();
}
