//! GNU ar(1) command mode for the PATH command and the toolchain's bar.
//! The native spelling of a name stays in bytes, including in diagnostics.
#![forbid(unsafe_code)]
mod archive;
pub use archive::{Archive, Header, Input};
mod edit;
mod elf;
mod file;
mod format;
mod options;
mod script;
mod show;

pub use file::{named, settle};
pub use format::Member;
use format::Source;
use options::Options;
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions, Permissions};
use std::io::{self, IsTerminal, Read, Seek, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::Path;
use std::process::{self, ExitCode};
use std::sync::atomic::{AtomicUsize, Ordering};

pub struct Error(pub(crate) Vec<u8>, u8);
type Result<T> = std::result::Result<T, Error>;
const FAILURE: u8 = 1;
/// What the reference exits with if there is no archive to read.
const NO_ARCHIVE: u8 = 9;

impl Error {
    pub fn at(name: &[u8], message: &str) -> Self {
        Self([name, b": ", message.as_bytes()].concat(), FAILURE)
    }
    fn file(path: &Path, e: io::Error) -> Self {
        Self::at(path.as_os_str().as_bytes(), &bu_sys::errno::reason(&e))
    }
    /// The reference names a file that extraction cannot make, and not itself.
    fn unmade(path: &[u8], e: io::Error) -> Self {
        let text = [path, b": ", bu_sys::errno::reason(&e).as_bytes()].concat();
        let _ = tell(&text);
        Self(Vec::new(), FAILURE)
    }
    fn context(self, path: &Path) -> Self {
        if self.0.is_empty() {
            return self;
        }
        Self(
            [path.as_os_str().as_bytes(), b": ", &self.0].concat(),
            self.1,
        )
    }
}
impl From<&str> for Error {
    fn from(s: &str) -> Self {
        Self(s.as_bytes().to_vec(), FAILURE)
    }
}
impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Self(bu_sys::errno::reason(&e).into_bytes(), FAILURE)
    }
}
impl From<std::collections::TryReserveError> for Error {
    fn from(_: std::collections::TryReserveError) -> Self {
        "not enough memory for archive tables".into()
    }
}
fn line(s: &[u8]) -> io::Result<()> {
    let mut out = bu_sys::stdout();
    out.write_all(s)?;
    out.write_all(b"\n")
}
fn shown(name: &[u8]) -> std::borrow::Cow<'_, [u8]> {
    bu_quote::shown(name, io::stdout().is_terminal())
}
/// A message in a line of its own. The names in it can have control characters, which would act
/// on a terminal.
pub fn tell(text: &[u8]) -> io::Result<()> {
    let text = bu_quote::shown(text, io::stderr().is_terminal());
    let mut out = bu_sys::messages().lock();
    out.write_all(&[&text[..], b"\n"].concat())
}
fn warning(s: &[u8]) -> io::Result<()> {
    tell(&[&b"ar: "[..], s].concat())
}

/// Where the data of a member goes, with the name to give if that fails.
struct Outlet<'a, W> {
    out: W,
    name: &'a [u8],
    failed: Option<io::Error>,
}
impl<W: Write> Write for Outlet<'_, W> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.out.write(data).map_err(|err| {
            let kind = err.kind();
            // What a signal interrupts is written again.
            if kind != io::ErrorKind::Interrupted {
                self.failed = Some(err);
            }
            kind.into()
        })
    }
    fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}
impl Member {
    fn copy_to(&self, archive: &mut Option<File>, out: impl Write, name: &[u8]) -> Result<()> {
        let mut out = Outlet {
            out,
            name,
            failed: None,
        };
        let result = self.copy(archive, &mut out);
        match out.failed {
            Some(e) => Err(Error::at(out.name, &bu_sys::errno::reason(&e))),
            None => result,
        }
    }
}

// Stage the edit before changing its destination. Extraction passes
// no archive metadata and replaces the leaf by rename.
fn publish(
    path: &Path,
    mode: Option<u32>,
    archive: Option<&fs::Metadata>,
    refused: impl FnOnce(io::Error) -> Error,
    write: impl FnOnce(&mut File) -> Result<()>,
) -> Result<()> {
    static NEXT_TEMP: AtomicUsize = AtomicUsize::new(0);
    let linked = archive.filter(|m| m.nlink() > 1);
    let parent = path.parent().unwrap_or(Path::new(""));
    let sequence = NEXT_TEMP.fetch_add(1, Ordering::Relaxed);
    let temp = parent.join(format!(".bar-{}-{sequence}", process::id()));
    let mut file = OpenOptions::new()
        .read(linked.is_some())
        .write(true)
        .create_new(true)
        .mode(if mode.is_some() { 0o600 } else { 0o666 })
        .open(&temp)
        .map_err(refused)?;
    let result = (|| {
        write(&mut file)?;
        if let Some(original) = linked {
            // Rename would detach this name from the other hard links.
            let mut target = OpenOptions::new().write(true).open(path)?;
            let current = target.metadata()?;
            if (current.dev(), current.ino()) != (original.dev(), original.ino()) {
                return Err("archive changed during update".into());
            }
            file.rewind()?;
            let len = io::copy(&mut file, &mut target)?;
            target.set_len(len)?;
            file::sync(&target)?;
            bu_sys::server::close_checked(target)?;
            fs::remove_file(&temp)?;
            return Ok(());
        }
        if let Some(mode) = mode {
            file.set_permissions(Permissions::from_mode(mode & 0o777))?;
        }
        Ok(settle(file, &temp, path)?)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}

// Breenix's toolchain has an archiver of its own, bar, whose output layout
// this crate does not know. Its encoder is a callback, so ar and bar share
// parsing, selection, and publication.
pub type Encoder = fn(&Path, &mut Option<File>, &[Member]) -> Result<Vec<u8>>;

impl Options {
    fn key<'a>(&self, name: &'a [u8]) -> &'a [u8] {
        let name = if self.paths {
            name
        } else {
            name.rsplit(|&c| c == b'/').next().unwrap_or(name)
        };
        if self.truncate {
            &name[..name.len().min(format::SHORT)]
        } else {
            name
        }
    }

    fn find(&self, members: &[Member], query: &[u8]) -> Option<usize> {
        members
            .iter()
            .enumerate()
            .filter(|(_, m)| self.key(&m.name) == self.key(query))
            .nth(self.instance.unwrap_or(1) - 1)
            .map(|(i, _)| i)
    }

    fn action(&self, tag: u8, name: &[u8]) -> Result<()> {
        if self.verbose {
            line(&[&[tag][..], b" - ", &shown(name)].concat())?;
        }
        Ok(())
    }

    fn execute(mut self) -> Result<()> {
        if self.op == b'M' {
            return self.script();
        }
        let path = &self.archive;
        if self.op == b's' {
            indexable(path)?;
        }
        let mut file = match File::open(path) {
            Ok(file) => Some(file),
            Err(e)
                if e.kind() == io::ErrorKind::NotFound
                    && matches!(self.op, b'r' | b'q' | b'd' | b'm') =>
            {
                let parent = path.parent().filter(|dir| !dir.as_os_str().is_empty());
                if let Some(Err(e)) = parent.map(fs::metadata) {
                    return Err(Error::file(path, e));
                }
                if !self.create && self.encoder.is_none() {
                    warning(&[&b"creating "[..], path.as_os_str().as_bytes()].concat())?;
                }
                None
            }
            Err(e) => {
                let missing = e.kind() == io::ErrorKind::NotFound;
                let mut error = Error::file(path, e);
                if missing && matches!(self.op, b't' | b'p' | b'x') {
                    error.1 = NO_ARCHIVE;
                }
                return Err(error);
            }
        };
        let reading = matches!(self.op, b't' | b'p' | b'x');
        let mut members = Vec::new();
        let mut cut = None;
        let thin = match &mut file {
            Some(f) => {
                let scanned = format::scan(f, path, &mut members);
                let (thin, end) = scanned.map_err(|e| e.context(path))?;
                cut = end.map(|e| e.context(path));
                thin
            }
            None => self.thin,
        };
        // What an archive has before the place where it is cut can only be read.
        if let Some(cut) = cut.take_if(|_| !reading) {
            return Err(cut);
        }
        if self.thin && !thin {
            let name = path.as_os_str().as_bytes();
            let text = [
                b"Cannot convert existing library ",
                name,
                b" to thin format",
            ]
            .concat();
            return Err(Error(text, FAILURE));
        }
        if thin && !self.thin && matches!(self.op, b'r' | b'q') {
            let name = path.as_os_str().as_bytes();
            let text = [
                b"Cannot convert existing thin library ",
                name,
                b" to normal format",
            ]
            .concat();
            return Err(Error(text, FAILURE));
        }
        self.thin = thin;
        if thin {
            self.encoder = None;
        }
        if self.op == b'x' && thin {
            return Err("`x' cannot be used on thin archives.".into());
        }
        if reading {
            let result = self.show(&mut file, &members);
            if let Some(cut) = cut {
                result.map_err(|e| e.context(path))?;
                return Err(cut);
            }
            result?;
        }
        let still = self.op == b'd' && self.inputs.is_empty() && file.is_some();
        if reading && self.index != Some(true) || still {
            return Ok(());
        }
        if !reading {
            self.edit(&mut members)?;
        }
        let original = file.as_ref().map(File::metadata).transpose()?;
        self.store(path, original.as_ref(), &mut file, &members)
    }

    /// Write the archive at `path`, in the place of the `original` one.
    fn store(
        &self,
        path: &Path,
        original: Option<&fs::Metadata>,
        file: &mut Option<File>,
        members: &[Member],
    ) -> Result<()> {
        let mode = original.map(|m| m.mode());
        let resolved;
        let destination = if path.is_symlink() {
            resolved = path.canonicalize().map_err(|e| Error::file(path, e))?;
            &resolved
        } else {
            path
        };
        // The rename asks for no right to write to the archive itself.
        if original.is_some() {
            OpenOptions::new()
                .write(true)
                .open(destination)
                .map_err(|e| Error::file(path, e))?;
        }
        publish(destination, mode, original, Error::from, |out| {
            if let Some(encode) = self.encoder {
                out.write_all(&encode(path, file, members)?)?;
                return Ok(());
            }
            format::write::<false>(
                out,
                file,
                members,
                self.thin,
                self.index != Some(false),
                self.actual,
            )
        })
        .map_err(|e| e.context(path))
    }
}

/// The words that ranlib, and ar s, have for a name that holds no archive. A
/// pipe gives no more than once, and might never end.
fn indexable(path: &Path) -> Result<()> {
    let name = path.as_os_str().as_bytes();
    let text = match fs::metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => [b"'", name, b"': No such file"].concat(),
        Ok(m) if m.is_dir() => [b"Warning: '", name, b"' is a directory"].concat(),
        Ok(m) if !m.is_file() => [b"Warning: '", name, b"' is not an ordinary file"].concat(),
        _ => return Ok(()),
    };
    Err(Error(text, FAILURE))
}

/// Rebuild the index of the archive at PATH, for ranlib. The error is what to
/// say about it.
pub fn reindex(path: &Path, actual: bool) -> std::result::Result<(), Vec<u8>> {
    let options = Options {
        op: b's',
        index: Some(true),
        archive: path.to_owned(),
        actual,
        ..Options::default()
    };
    options.execute().map_err(|e| e.0)
}

/// Set the date of the index that the archive at PATH has, for ranlib -t.
pub fn touch_index(path: &Path, actual: bool) -> std::result::Result<(), Vec<u8>> {
    let stamp = || -> Result<()> {
        indexable(path)?;
        let read = |e| Error::file(path, e);
        // What is checked is what is written, even if the name changes hands.
        let file = OpenOptions::new().read(true).write(true).open(path);
        let mut file = file.map_err(read)?;
        let mut header = [0; 68];
        let mut length = 0;
        while length < header.len() {
            match file.read(&mut header[length..]) {
                Ok(0) => break,
                Ok(n) => length += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(read(e)),
            }
        }
        if !matches!(&header[..8], b"!<arch>\n" | b"!<thin>\n") {
            return Err("file format not recognized".into()).map_err(|e: Error| e.context(path));
        }
        if !matches!(&header[8..24], b"/               " | b"/SYM64/         ")
            || &header[66..] != b"`\n"
        {
            return Err(Error::at(
                path.as_os_str().as_bytes(),
                "no archive map to update",
            ));
        }
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        let time = if actual {
            now.unwrap_or_default().as_secs()
        } else {
            0
        };
        file.seek(io::SeekFrom::Start(24)).map_err(read)?;
        write!(file, "{time:<12}").map_err(read)
    };
    stamp().map_err(|e| e.0)
}

pub fn run(version: &str, args: impl IntoIterator<Item = OsString>) -> ExitCode {
    run_with(version, args, None)
}

pub fn run_with(
    version: &str,
    args: impl IntoIterator<Item = OsString>,
    encoder: Option<Encoder>,
) -> ExitCode {
    bu_sys::quiet_sigpipe();
    match Options::parse(version, args.into_iter())
        .and_then(|opt| opt.map_or(Ok(()), |o| Options { encoder, ..o }.execute()))
    {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            // One without text has been told.
            if !e.0.is_empty() {
                let _ = warning(&e.0);
            }
            e.1.into()
        }
    }
}
