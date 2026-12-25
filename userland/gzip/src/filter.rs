//! In-process gzip -cdfq for the search, comparison, and paging commands.
//! Keep the normal format dispatch, integrity checks, and byte diagnostics.
use super::*;
use std::os::unix::fs::FileExt;

fn options() -> Options {
    let mut opts = Options::default();
    opts.decode = true;
    opts.stdout = true;
    opts.force = true;
    opts.quiet = true;
    opts.suffix = ".gz".into();
    opts
}

/// The options in GZIP for a gzip that has only `args`. An exit status says that
/// gzip refused them, and has said so.
fn piped(args: &[&str]) -> Result<Options, u8> {
    let argv = ["gzip"].iter().chain(args).map(OsString::from);
    let parsed = Options::parse("gzip", "", argv);
    parsed.map(|(opts, _)| opts).map_err(|_| 1)
}

/// `gzip` from a pipe, for tar.
pub fn compress(input: &mut impl Read, output: &mut impl Write) -> Result<io::Result<()>, u8> {
    let opts = piped(&[])?;
    let mut output = Count {
        inner: output,
        size: 0,
    };
    let done = pack(&opts, input, &mut output, None, 0);
    Ok(done.and_then(|done| done.report(&opts, None, None)))
}

/// Say what `gzip -d` says of GZIP, for tar, and whether GZIP asks for no warnings.
pub fn quiet() -> Result<bool, u8> {
    piped(&["-d"]).map(|opts| opts.quiet)
}

/// Comparisons strip the entire suffix, even for shortened tar names.
pub fn comparison_base(name: &OsStr) -> Option<&OsStr> {
    let suffix = options().suffix(Path::new(name))?;
    name.as_bytes().strip_suffix(suffix).map(OsStr::from_bytes)
}

/// An output that takes and discards everything once its reader is gone.
pub struct Drain<W>(Option<W>);
impl<W: Write> Drain<W> {
    pub fn new(output: W) -> Self {
        Self(Some(output))
    }
    fn attempt<T>(&mut self, gone: T, act: impl FnOnce(&mut W) -> io::Result<T>) -> io::Result<T> {
        let Some(output) = &mut self.0 else {
            return Ok(gone);
        };
        match act(output) {
            Err(e) if e.kind() == io::ErrorKind::BrokenPipe => {
                self.0 = None;
                Ok(gone)
            }
            result => result,
        }
    }
}
impl<W: Write> Write for Drain<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.attempt(buf.len(), |output| output.write(buf))
    }
    fn flush(&mut self) -> io::Result<()> {
        self.attempt((), W::flush)
    }
}

/// Keep the resolved input open so comparisons can check both operands
/// before starting the child. Acquire the stdin lock on the decoding thread.
pub struct Input {
    state: Run,
    path: PathBuf,
    file: Option<File>,
}

impl Input {
    pub fn open(name: &OsStr) -> Result<Self, (PathBuf, io::Error)> {
        let state = Run {
            opts: options(),
            work: Work::default(),
            totals: Totals::default(),
            status: 0,
            partial: false,
            shortened: false,
            names_rest: false,
            broken: false,
            only: HashSet::new(),
        };
        let (path, file) = if name == "-" {
            (PathBuf::from("-"), None)
        } else {
            let (path, meta) = state.resolve(Path::new(name));
            let file = meta.and_then(|m| {
                if m.is_dir() || (m.is_symlink() && path.is_dir()) {
                    Ok(None)
                } else {
                    File::open(&path).map(Some)
                }
            });
            match file {
                Ok(file) => (path, file),
                Err(e) => return Err((path, e)),
            }
        };
        Ok(Self { state, path, file })
    }

    /// Whether `expand` copies the data unchanged. False if only reading a
    /// pipe could tell.
    pub fn is_plain(&self) -> bool {
        let mut magic = [0; 2];
        self.file
            .as_ref()
            .is_some_and(|file| match file.read_at(&mut magic, 0) {
                Ok(2) => !matches!(magic, [31, 30 | 31 | 139 | 157 | 160] | [b'P', b'K']),
                Ok(_) => true,
                Err(_) => false,
            })
    }

    /// Write the expanded data, or give the path to report with an error.
    pub fn expand(self, output: impl Write) -> Result<(), (PathBuf, io::Error)> {
        self.convert(output).map(drop)
    }

    fn convert(mut self, output: impl Write) -> Result<bool, (PathBuf, io::Error)> {
        let mut out = BufWriter::new(output);
        let result = if let Some(file) = self.file {
            self.state.convert(file, &mut out, Some(&self.path), None)
        } else if self.path.as_os_str() == "-" {
            self.path = "stdin".into();
            bu_sys::stdin().and_then(|input| self.state.convert(input, &mut out, None, None))
        } else {
            return Ok(true);
        };
        // Publish even the valid prefix of a stream with a corrupt trailer.
        let flushed = match out.flush() {
            // What a search did not read counts more than how it ended.
            Err(e) if self.state.partial && e.kind() == io::ErrorKind::BrokenPipe => Ok(()),
            flushed => flushed,
        };
        let result = result.and(flushed);
        let _ = out.into_parts();
        result.map_err(|e| (self.path, e))?;
        Ok(!self.state.partial)
    }

    pub fn filter(self, output: impl Write) -> io::Result<()> {
        self.expand(output).map_err(refused)
    }
}

/// Report a failure in gzip's words.
pub fn report(name: &OsStr, e: io::Error) {
    Run::report_error(name, e);
}

fn refused((path, e): (PathBuf, io::Error)) -> io::Error {
    if e.kind() == io::ErrorKind::BrokenPipe {
        return e;
    }
    report(path.as_os_str(), e);
    io::Error::other("decompression failed")
}

/// Expand a file for a search. The result is false if that was only the first file of a
/// ZIP file, which gzip(1) reads and no more. A message has said so.
pub fn filter(name: &OsStr, output: impl Write) -> io::Result<bool> {
    let mut input = Input::open(name).map_err(refused)?;
    input.state.names_rest = true;
    let whole = input.convert(output).map_err(refused)?;
    Ok(whole)
}

/// zmore sends diagnostics to the pager alongside the expanded text.
pub fn page(name: &OsStr, output: &mut impl Write) -> io::Result<()> {
    match Input::open(name).and_then(|input| input.expand(&mut *output)) {
        Err((_, e)) if e.kind() == io::ErrorKind::BrokenPipe => Err(e),
        Err((path, e)) => Run::write_error(output, path.as_os_str(), e),
        Ok(()) => Ok(()),
    }
}
