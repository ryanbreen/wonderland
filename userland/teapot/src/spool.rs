//! A body that waits: in memory, and beyond that in a file without a name.
use crate::serve::as_path;
use std::{
    fs::{self, File, OpenOptions},
    io,
    os::unix::fs::{FileExt, OpenOptionsExt},
    sync::atomic::{AtomicU64, Ordering},
};

/// What came of a body, oldest first: the file has the first part of it, and memory the rest.
#[derive(Default)]
pub struct Spool {
    memory: Vec<u8>,
    file: Option<File>,
    /// How much is in the file, and how much of all was read.
    filed: u64,
    at: u64,
    /// Where that begins in the file.
    base: u64,
    /// Whether the file is that of a cache, which has all of the body anyway.
    is_theirs: bool,
}

/// Gives each file a name of its own for the moment that it has one.
static NUMBER: AtomicU64 = AtomicU64::new(0);

impl Spool {
    /// How many bytes are there to read.
    pub fn len(&self) -> u64 {
        self.filed + self.memory.len() as u64 - self.at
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
            let (file, path) = create(folder)?;
            (self.file, name) = (Some(file), Some(path));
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
        Ok(Self {
            memory: self.memory.clone(),
            file: self.file.as_ref().map(File::try_clone).transpose()?,
            filed: self.filed,
            at: 0,
            base: self.base,
            is_theirs: self.is_theirs,
        })
    }
    /// Read it from its beginning again.
    pub fn rewind(&mut self) {
        self.at = 0;
    }
}

/// A new file that nobody else can open, and the name that it had.
fn create(folder: &[u8]) -> io::Result<(File, Vec<u8>)> {
    loop {
        let number = NUMBER.fetch_add(1, Ordering::Relaxed);
        let name = format!("/{}-{number:010}", std::process::id());
        let path = [folder, name.as_bytes()].concat();
        let mut options = OpenOptions::new();
        options.read(true).write(true).create_new(true).mode(0o600);
        match options.open(as_path(&path)) {
            Ok(file) => {
                fs::remove_file(as_path(&path))?;
                return Ok((file, path));
            }
            // One that a process of the same number left behind.
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => (),
            Err(error) => return Err(error),
        }
    }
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
/// A cache that gives its file up leaves what the client still needs in memory.
#[test]
fn a_body_in_the_file_of_a_cache() {
    let folder = std::env::temp_dir();
    let folder = std::os::unix::ffi::OsStrExt::as_bytes(folder.as_os_str());
    let (theirs, _) = create(folder).unwrap();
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
