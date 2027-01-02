//! GNU ar(1) command mode for the PATH command and the toolchain's bar.
//! The native spelling of a name stays in bytes, including in diagnostics.
#![forbid(unsafe_code)]
mod archive;
pub use archive::{Archive, Header, Input};
mod edit;
mod elf;
mod file;
mod format;
pub mod lto;
mod options;
mod script;
mod show;

pub use file::{named, Staged};
pub use format::Member;
use format::Source;
use options::Options;
use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, IsTerminal, Read, Seek, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::process::ExitCode;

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
        let mut file = match opened(path) {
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
        let refused = |e| Error::file(path, e);
        let mut out = Staged::new(path, original, 0o666).map_err(refused)?;
        let written = match self.encoder {
            Some(encode) => {
                let all = encode(path, file, members);
                all.and_then(|all| Ok(out.file.write_all(&all).map(|()| Vec::new())?))
            }
            None => format::write::<false>(
                &mut out.file,
                file,
                members,
                self.thin,
                self.index != Some(false),
                self.actual,
            ),
        };
        let damaged = written.and_then(|damaged| {
            out.finish(None, None)?;
            Ok(damaged)
        });
        // As with the original, one damaged member does not keep the others out of the index.
        for Error(text, _) in damaged.map_err(|e| e.context(path))? {
            let program = if self.ranlib { "ranlib: " } else { "ar: " };
            let name = path.as_os_str().as_bytes();
            let rest = b", so the index can lack names of it";
            tell(&[program.as_bytes(), name, &text, rest].concat())?;
        }
        Ok(())
    }
}

/// Open an archive. A pipe might wait for a writer that never comes.
fn opened(path: &Path) -> io::Result<File> {
    let kind = fs::metadata(path)?;
    if kind.is_file() || kind.is_dir() {
        return File::open(path);
    }
    let text = "file format not recognized";
    Err(io::Error::new(io::ErrorKind::InvalidData, text))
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
        ranlib: true,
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
        write!(file, "{time:<12}").map_err(read)?;
        // Some file systems tell of a failed write only here.
        bu_sys::server::close_checked(file).map_err(read)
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
