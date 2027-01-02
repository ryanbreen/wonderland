use crate::{
    script::{Action, Program},
    Config,
};
use bu_bytes::ByteString;
use bu_diag::Labeled;
use std::{
    collections::HashMap,
    fs::{self, File, Permissions},
    io::{self, BufRead, BufReader, Read, Write},
    os::unix::fs::{fchown, FileExt, MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
};
use std::{
    ffi::OsStr,
    os::unix::ffi::{OsStrExt, OsStringExt},
};

#[derive(Debug)]
pub struct FileFailure(pub Vec<u8>, pub u8);
impl std::fmt::Display for FileFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("file error")
    }
}
impl std::error::Error for FileFailure {}
fn failure(action: &[u8], path: &[u8], error: io::Error) -> io::Error {
    io::Error::other(FileFailure(
        [action, path, b": ", bu_diag::file_error(&error).as_bytes()].concat(),
        4,
    ))
}
fn unreadable_stdin(error: io::Error) -> io::Error {
    failure(b"read error on ", b"stdin", error)
}
pub fn is_failure(error: &io::Error) -> bool {
    error.get_ref().is_some_and(|e| e.is::<FileFailure>())
}

pub struct Input<'a> {
    files: std::slice::Iter<'a, ByteString>,
    current: Option<BufReader<File>>,
    source: &'a [u8],
    /// The file that is open now, as F names it, and the one of the record.
    opened: Vec<u8>,
    pub name: Vec<u8>,
    pub line: usize,
    pub failed: bool,
    config: &'a Config,
}
impl<'a> Input<'a> {
    pub fn new(files: &'a [ByteString], config: &'a Config) -> Self {
        Self {
            files: files.iter(),
            current: None,
            source: b"",
            opened: Vec::new(),
            name: Vec::new(),
            line: 0,
            failed: false,
            config,
        }
    }
    fn open(&mut self, path: &ByteString) -> io::Result<BufReader<File>> {
        let stdin = self.config.edit.is_none() && matches!(path.as_slice(), b"-" | b"/dev/stdin");
        let (file, name) = if stdin {
            let file = bu_sys::stdin_file().map_err(unreadable_stdin)?;
            (file, path.to_vec())
        } else {
            let target = target(path, self.config.follow)?;
            (File::open(&target)?, target.into_os_string().into_vec())
        };
        self.opened = name;
        Ok(if self.config.unbuffered {
            BufReader::with_capacity(1, file)
        } else {
            BufReader::new(file)
        })
    }

    // A caller may keep reading a redirected regular file after q or Q.
    // Synchronize the duplicated descriptor without seeking on pipes.
    pub fn finish(&mut self) -> io::Result<()> {
        use std::io::{Seek, SeekFrom};
        if self.config.edit.is_none() && matches!(self.source, b"-" | b"/dev/stdin") {
            if let Some(reader) = self.current.as_mut() {
                let unread = reader.buffer().len();
                if unread != 0 && reader.get_ref().metadata()?.is_file() {
                    reader.get_mut().seek(SeekFrom::Current(-(unread as i64)))?;
                }
            }
        }
        Ok(())
    }
    // Only '$', n, and N need lookahead. Do not advance the visible filename or
    // line number until a record is actually consumed. A directory on the way is no
    // line, and no error.
    pub fn last(&mut self) -> io::Result<bool> {
        self.ended(true)
    }
    fn ended(&mut self, ahead: bool) -> io::Result<bool> {
        loop {
            if let Some(input) = &mut self.current {
                match input.fill_buf() {
                    Ok([]) => {}
                    Ok(_) => return Ok(false),
                    Err(e) if ahead && e.kind() == io::ErrorKind::IsADirectory => {}
                    Err(e) if self.source == b"-" => return Err(unreadable_stdin(e)),
                    Err(e) => return Err(failure(b"read error on ", self.source, e)),
                }
                self.current = None;
            }
            let Some(path) = self.files.next() else {
                return Ok(true);
            };
            match self.open(path) {
                Ok(file) => {
                    self.current = Some(file);
                    self.source = path;
                }
                Err(e) if is_failure(&e) => return Err(e),
                Err(e) => {
                    crate::file_error(b"can't read ", path, &e)?;
                    self.failed = true;
                }
            }
        }
    }
    /// Read the next record into RECORD, whose buffer is used again. False,
    /// with RECORD as it was, if there is none.
    pub fn read(&mut self, record: &mut Record) -> io::Result<bool> {
        if self.ended(false)? {
            return Ok(false);
        }
        record.text.clear();
        self.add(record)?;
        Ok(true)
    }
    /// Add the next record to RECORD, after a separator.
    pub fn append(&mut self, record: &mut Record) -> io::Result<bool> {
        if self.ended(false)? {
            return Ok(false);
        }
        record.text.push(self.config.sep);
        self.add(record)?;
        Ok(true)
    }
    fn add(&mut self, record: &mut Record) -> io::Result<()> {
        record.terminated = false;
        if let Some(reader) = self.current.as_mut() {
            loop {
                let buf = match reader.fill_buf() {
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    buf => buf?,
                };
                let end = bu_regex::find_byte(buf, self.config.sep);
                record
                    .text
                    .extend_from_slice(&buf[..end.unwrap_or(buf.len())]);
                let used = end.map_or(buf.len(), |end| end + 1);
                reader.consume(used);
                record.terminated = end.is_some();
                if used == 0 || end.is_some() {
                    break;
                }
            }
        }
        self.name.clone_from(&self.opened);
        self.line += 1;
        Ok(())
    }
}
pub struct Record {
    pub text: ByteString,
    pub terminated: bool,
}
impl Record {
    pub fn new(text: ByteString) -> Self {
        Self {
            text,
            terminated: true,
        }
    }
    pub fn copy(&mut self, other: &Self) {
        self.text.clear();
        self.text.extend_from_slice(&other.text);
        self.terminated = other.terminated;
    }
    pub fn append(&mut self, other: &Self, sep: u8) {
        self.text.push(sep);
        self.text.extend_from_slice(&other.text);
        self.terminated = other.terminated;
    }
}
pub struct Output<W> {
    pub dest: W,
    pending: bool,
    sep: u8,
    immediate: bool,
}
impl<W: Write> Output<W> {
    pub fn new(dest: W, c: &Config) -> Self {
        Self {
            dest,
            pending: false,
            sep: c.sep,
            immediate: c.unbuffered,
        }
    }
    pub fn stdout(dest: W, c: &Config) -> Self {
        let mut out = Self::new(dest, c);
        out.immediate |= bu_sys::isatty_fd(1);
        out
    }
    /// Write the end of the line before, if it had none.
    pub fn begin(&mut self) -> io::Result<()> {
        if self.pending {
            self.dest.write_all(&[self.sep])?;
            self.pending = false
        }
        Ok(())
    }
    pub fn raw(&mut self, data: &[u8]) -> io::Result<()> {
        self.begin()?;
        self.dest.write_all(data)?;
        if self.immediate {
            self.dest.flush()?
        }
        Ok(())
    }
    pub fn print(&mut self, r: &Record, first: bool) -> io::Result<()> {
        self.print_slice(&r.text, r.terminated, first)
    }
    pub fn print_slice(&mut self, text: &[u8], terminated: bool, first: bool) -> io::Result<()> {
        self.begin()?;
        let part = first.then(|| bu_regex::find_byte(text, self.sep)).flatten();
        self.dest.write_all(&text[..part.unwrap_or(text.len())])?;
        if part.is_some() || terminated {
            self.dest.write_all(&[self.sep])?
        } else {
            self.pending = true
        }
        if self.immediate {
            self.dest.flush()?
        }
        Ok(())
    }
}

#[derive(Default)]
pub struct SideFiles {
    writers: HashMap<ByteString, Output<Box<dyn Write>>>,
    readers: HashMap<ByteString, Box<dyn BufRead>>,
}
impl SideFiles {
    pub fn prepare(program: &Program, config: &Config) -> io::Result<Self> {
        let mut side = Self::default();
        for cmd in &program.code {
            let name = match &cmd.action {
                Action::Replace(s) => s.write.as_ref(),
                Action::Text('w' | 'W', path) => Some(path),
                _ => None,
            };
            if let Some(path) = name {
                if side.writers.contains_key(path) {
                    continue;
                }
                let file: Box<dyn Write> = match path.as_slice() {
                    b"/dev/stdout" => Box::new(bu_sys::Stdout),
                    b"/dev/stderr" => Box::new(io::stderr()),
                    _ => {
                        let file = File::create(path)
                            .map_err(|e| failure(b"couldn\x27t open file ", path, e))?;
                        let label = format!(
                            "couldn't write to {}",
                            bu_diag::option_value(path.as_os_str())
                        );
                        Box::new(Labeled::new(label, file))
                    }
                };
                side.writers.insert(path.clone(), Output::new(file, config));
            }
        }
        Ok(side)
    }
    pub fn reset(&mut self) {
        self.readers.clear()
    }
    pub fn write(&mut self, name: &ByteString, r: &Record, first: bool) -> io::Result<()> {
        self.writers.get_mut(name).unwrap().print(r, first)
    }
    pub fn queue_line(&mut self, name: &ByteString, sep: u8, data: &mut Vec<u8>) -> io::Result<()> {
        if !self.readers.contains_key(name) {
            let Ok(reader) = side_input(name) else {
                return Ok(());
            };
            self.readers.insert(name.clone(), reader);
        }
        self.readers
            .get_mut(name)
            .unwrap()
            .read_until(sep, data)
            .map_err(|e| failure(b"read error on ", name, e))?;
        Ok(())
    }
}

/// The text that r or R asks for. A redirected file is standard input from its start each
/// time, whatever else has read from it. A pipe gives its text to the first that asks.
fn side_input(name: &ByteString) -> io::Result<Box<dyn BufRead>> {
    if name.as_slice() != b"/dev/stdin" {
        return bu_io::input(name.as_os_str());
    }
    let file = bu_sys::stdin_file()?;
    Ok(if file.metadata()?.is_file() {
        Box::new(BufReader::new(FromStart { file, at: 0 }))
    } else {
        Box::new(BufReader::new(file))
    })
}

/// Reads a file from its start, and leaves the place alone that its descriptor shares.
struct FromStart {
    file: File,
    at: u64,
}
impl Read for FromStart {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.file.read_at(buf, self.at)?;
        self.at += n as u64;
        Ok(n)
    }
}

// An r command schedules a file at the current end of the text queue.
// Open it only at flush time so that Q can discard it without reading.
#[derive(Default)]
pub struct AppendQueue<'a> {
    pub text: Vec<u8>,
    pub files: Vec<(usize, &'a ByteString)>,
    pub empty: bool,
}
impl AppendQueue<'_> {
    pub fn flush(&mut self, out: &mut Output<impl Write>) -> io::Result<()> {
        let mut pos = 0;
        for (end, path) in self.files.drain(..) {
            if end > pos {
                out.raw(&self.text[pos..end])?;
            }
            pos = end;
            // A file that is not there ends the line before all the same.
            out.begin()?;
            if let Ok(mut reader) = side_input(path) {
                out.dest.flush()?;
                io::copy(&mut reader, &mut out.dest)
                    .map_err(|e| failure(b"read error on ", path, e))?;
            }
        }
        if self.empty || pos < self.text.len() {
            out.raw(&self.text[pos..])?;
        }
        self.text.clear();
        self.empty = false;
        Ok(())
    }
}

pub fn target(name: &ByteString, follow: bool) -> io::Result<PathBuf> {
    let mut path = PathBuf::from(name.as_os_str());
    if follow {
        let mut seen = std::collections::HashSet::new();
        let unresolved =
            |path: &PathBuf, e| failure(b"couldn't readlink ", path.as_os_str().as_bytes(), e);
        while fs::symlink_metadata(&path)
            .map_err(|e| unresolved(&path, e))?
            .is_symlink()
        {
            if !seen.insert(path.clone()) {
                return Err(failure(
                    b"couldn't follow symlink ",
                    name,
                    io::Error::other("Too many levels of symbolic links"),
                ));
            }
            let next = fs::read_link(&path).map_err(|e| unresolved(&path, e))?;
            path = path.with_file_name(next);
        }
    }
    Ok(path)
}

/// Refuse to replace anything but a regular file. A missing file is reported when it opens.
pub fn editable(path: &Path) -> io::Result<()> {
    match fs::metadata(path) {
        Ok(m) if !m.is_file() => Err(failure(
            b"couldn't edit ",
            path.as_os_str().as_bytes(),
            io::Error::other("not a regular file"),
        )),
        _ => Ok(()),
    }
}

pub fn edit(
    path: &Path,
    suffix: &[u8],
    index: usize,
    run: impl FnOnce(&mut io::BufWriter<Labeled<File>>) -> io::Result<()>,
) -> io::Result<()> {
    let metadata = fs::metadata(path)?;
    let scratch = path.with_file_name(format!(".sed-{}-{index}", std::process::id()));
    let name = scratch.as_os_str().as_bytes().to_vec();
    let (guard, file) = bu_sys::ScratchFile::create(scratch)
        .map_err(|e| failure(b"couldn't open temporary file ", &name, e))?;
    let label = format!(
        "couldn't write to {}",
        bu_diag::option_value(OsStr::from_bytes(&name))
    );
    bu_io::buffered(Labeled::new(label, file), |out| {
        run(out)?;
        out.flush()?;
        let file = out.get_ref().get_ref();
        let staged = file.metadata()?;
        if (staged.uid(), staged.gid()) != (metadata.uid(), metadata.gid()) {
            fchown(file, Some(metadata.uid()), Some(metadata.gid()))?;
        }
        bu_sys::acl::take_over(bu_sys::acl::get(path, false, true), file)?;
        // Another text in a program does not run with the rights of its owner.
        file.set_permissions(Permissions::from_mode(metadata.mode() & 0o1777))
    })?;
    let backup = if suffix.is_empty() || suffix == b"*" {
        None
    } else {
        let name = path.as_os_str().as_bytes();
        let bytes = if suffix.contains(&b'*') {
            suffix.split(|&b| b == b'*').collect::<Vec<_>>().join(name)
        } else {
            [name, suffix].concat()
        };
        let backup = PathBuf::from(OsStr::from_bytes(&bytes));
        fs::rename(path, &backup)
            .map_err(|e| failure(b"cannot rename ", backup.as_os_str().as_bytes(), e))?;
        Some(backup)
    };
    if let Err(e) = fs::rename(guard.path(), path) {
        if let Some(backup) = backup {
            fs::rename(backup, path)?
        }
        return Err(e);
    }
    Ok(())
}
