//! xz(1) interface shared by the six invocation names.
#![forbid(unsafe_code)]
use bu_xz::{Format, Listing, Meter, Options, MIB};
use std::{
    collections::HashSet,
    env,
    ffi::{OsStr, OsString},
    fs::{self, File, FileTimes, Metadata, Permissions},
    io::{self, BufRead, BufReader, IsTerminal, Read, Seek, SeekFrom, Write},
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::{fchown, MetadataExt, PermissionsExt},
    },
    path::Path,
    process::ExitCode,
};

mod chain;
pub mod filter;
mod options;
mod report;
use bu_bytes::Charset;
use bu_locale::Class;
use report::Totals;
#[derive(PartialEq, Eq, Clone, Copy, Default)]
enum Mode {
    #[default]
    Compress,
    Test,
    Decode,
    List,
}
#[derive(Default)]
struct Command {
    opt: Options,
    mode: Mode,
    stdout: bool,
    keep: bool,
    files: Vec<OsString>,
    /// The list of --files, or none for standard input, and what ends a name.
    /// It is opened once, since a pipe cannot be read again.
    names: Option<(Option<(OsString, File)>, u8)>,
    suffix: Option<OsString>,
    force: bool,
    sparse: bool,
    sync: bool,
    robot: bool,
    no_warn: bool,
    no_adjust: bool,
    verbose: i8,
    info: u8,
    timeout: usize,
    compress: usize,
    decode: usize,
    /// What --filters1 to --filters9 say. The first is not used.
    chains: [Option<Options>; 10],
    /// The sizes of --block-list, with the numbers of their chains.
    blocks: Vec<(usize, u8)>,
}
/// A name as messages and lists show it: what cannot be printed is a question mark.
fn shown(name: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for (i, unit) in Charset::of_locale().unit_indices(name) {
        let bytes = &name[i..i + unit.width()];
        if unit.scalar().is_some_and(|c| Class::Print.matches(c)) {
            out.extend(bytes);
        } else {
            out.push(b'?');
        }
    }
    out
}
fn suffixed(suffix: &[u8]) -> io::Error {
    let suffix = String::from_utf8_lossy(suffix);
    io::Error::other(format!("File already has '{suffix}' suffix, skipping"))
}
fn target(path: &Path, cmd: &Command) -> io::Result<OsString> {
    let name = path.as_os_str().as_bytes();
    // A name that ends in a suffix of the format has it, also where -S gives another one.
    let own: &[&str] = match (cmd.mode, cmd.opt.format) {
        (_, Format::Raw) => &[],
        (Mode::Compress, Format::Lzma) => &[".lzma", ".tlz"],
        (Mode::Compress, _) => &[".xz", ".txz"],
        _ => &[".xz", ".lzma", ".lz", ".txz", ".tlz"],
    };
    let ends = own.iter().find(|s| name.ends_with(s.as_bytes()));
    if let (Some(suffix), Mode::Compress) = (ends, cmd.mode) {
        return Err(suffixed(suffix.as_bytes()));
    }
    if let Some(suffix) = cmd.suffix.as_ref().filter(|_| ends.is_none()) {
        if cmd.mode == Mode::Compress {
            if name.ends_with(suffix.as_bytes()) {
                return Err(suffixed(suffix.as_bytes()));
            }
            let mut dest = path.as_os_str().to_owned();
            dest.push(suffix);
            return Ok(dest);
        }
        if let Some(base) = name.strip_suffix(suffix.as_bytes()) {
            if !base.is_empty() && !base.ends_with(b"/") {
                return Ok(OsString::from_vec(base.to_vec()));
            }
        }
    }
    if cmd.mode == Mode::Compress {
        let mut result = path.as_os_str().to_owned();
        result.push(if cmd.opt.format == Format::Lzma {
            ".lzma"
        } else {
            ".xz"
        });
        return Ok(result);
    }
    if let Some(suffix) = ends {
        let base = &name[..name.len() - suffix.len()];
        if !base.is_empty() && !base.ends_with(b"/") {
            let mut result = OsString::from_vec(base.to_vec());
            if suffix.starts_with(".t") {
                result.push(".tar")
            }
            return Ok(result);
        }
    }
    Err(io::Error::other("Filename has an unknown suffix, skipping"))
}
fn same(meta: &Metadata, path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.ino() == meta.ino() && m.dev() == meta.dev())
}
// Seek on a newly created file. An explicit length also
// materializes a final run of zeros without writing a sentinel byte.
struct Sparse<'a> {
    file: &'a File,
    len: u64,
}
impl Write for Sparse<'_> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        // Leave a hole for each whole page of zeros.
        let first = (self.len.next_multiple_of(4096) - self.len) as usize;
        let (head, pages) = data.split_at(first.min(data.len()));
        self.file.write_all(head)?;
        for run in pages.chunks(4096) {
            if run.len() == 4096 && run.iter().all(|&b| b == 0) {
                self.file.seek(SeekFrom::Current(4096))?;
            } else {
                self.file.write_all(run)?
            }
        }
        self.len += data.len() as u64;
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        self.file.set_len(self.len)
    }
}

struct Input<R> {
    inner: R,
    count: u64,
}
impl<R: Read> Read for Input<R> {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(b)?;
        self.count += n as u64;
        Ok(n)
    }
}

// A bounded channel allows the encoder to flush while a pipe reader
// waits for the next byte. Start the timer only after receiving data.
struct Timed {
    rx: std::sync::mpsc::Receiver<io::Result<Vec<u8>>>,
    data: io::Cursor<Vec<u8>>,
    timeout: std::time::Duration,
    since: Option<std::time::Instant>,
}
impl Timed {
    fn new(mut r: impl Read + Send + 'static, ms: usize) -> io::Result<Self> {
        let (tx, rx) = std::sync::mpsc::sync_channel(1);
        std::thread::Builder::new().spawn(move || loop {
            let mut buf = vec![0; 16384];
            let result = r.read(&mut buf).map(|n| {
                buf.truncate(n);
                buf
            });
            let done = !matches!(&result,Ok(data) if !data.is_empty());
            if tx.send(result).is_err() || done {
                break;
            }
        })?;
        Ok(Self {
            rx,
            data: io::Cursor::default(),
            timeout: std::time::Duration::from_millis(ms as u64),
            since: None,
        })
    }
}
impl Read for Timed {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        if b.is_empty() {
            return Ok(0);
        }
        if self.data.position() == self.data.get_ref().len() as u64 {
            use std::sync::mpsc::RecvTimeoutError;
            let result = if let Some(t) = self.since {
                self.rx
                    .recv_timeout(self.timeout.saturating_sub(t.elapsed()))
            } else {
                self.rx.recv().map_err(|_| RecvTimeoutError::Disconnected)
            };
            match result {
                Err(RecvTimeoutError::Timeout) => {
                    self.since = None;
                    return Err(io::ErrorKind::TimedOut.into());
                }
                Err(RecvTimeoutError::Disconnected) => return Ok(0),
                Ok(buf) => self.data = io::Cursor::new(buf?),
            }
            self.since.get_or_insert_with(std::time::Instant::now);
        }
        self.data.read(b)
    }
}
struct Output<W> {
    inner: W,
    count: u64,
}
impl<W: Write> Write for Output<W> {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        let n = self.inner.write(b).map_err(Unwritten::from)?;
        self.count += n as u64;
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(self.inner.flush().map_err(Unwritten::from)?)
    }
}
/// A failure to make the output, where the message names the output file.
#[derive(Debug)]
struct Uncreated(io::Error);
impl Uncreated {
    fn wrap(e: io::Error) -> io::Error {
        io::Error::new(e.kind(), Self(e))
    }
}
impl std::fmt::Display for Uncreated {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&bu_diag::file_error(&self.0))
    }
}
impl std::error::Error for Uncreated {}
/// The output is complete, but its group is not the input's.
#[derive(Debug)]
struct Regrouped(io::Error);
impl std::fmt::Display for Regrouped {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let reason = bu_diag::file_error(&self.0);
        write!(f, "Cannot set the file group: {reason}")
    }
}
impl std::error::Error for Regrouped {}
/// A failure of the output, which messages tell from one of the input.
#[derive(Debug)]
struct Unwritten(io::Error);
impl From<io::Error> for Unwritten {
    fn from(e: io::Error) -> Self {
        Self(e)
    }
}
impl From<Unwritten> for io::Error {
    fn from(e: Unwritten) -> Self {
        Self::new(e.0.kind(), e)
    }
}
impl std::fmt::Display for Unwritten {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Write error: {}", bu_diag::file_error(&self.0))
    }
}
impl std::error::Error for Unwritten {}
/// Refuse a header that the original does not take, and give back what was read for that. In
/// a .lzma file nothing else tells of damage to it, and the decoder, which other programs
/// give headers of their own, takes any dictionary.
fn recognized(input: &mut impl Read, cmd: &Command) -> io::Result<io::Cursor<Vec<u8>>> {
    let mut head = Vec::new();
    if cmd.opt.format == Format::Lzma && !cmd.opt.passthrough {
        input.take(13).read_to_end(&mut head)?;
        let tested = bu_xz::Options {
            passthrough: true,
            ..cmd.opt
        };
        bu_xz::check_format(&head[..], tested)?;
    }
    Ok(io::Cursor::new(head))
}
fn convert(
    input: impl Read + Send + 'static,
    output: impl Write,
    cmd: &Command,
    meter: &mut Meter,
    path: &Path,
) -> io::Result<()> {
    let compress = cmd.mode == Mode::Compress;
    let mut r = Input {
        inner: input,
        count: 0,
    };
    let mut w = Output {
        inner: output,
        count: 0,
    };
    if compress && cmd.timeout != 0 {
        let mut timed = Input {
            inner: Timed::new(r.inner, cmd.timeout)?,
            count: 0,
        };
        bu_xz::encode_blocks(&mut timed, &mut w, cmd.opt, &cmd.intervals())?;
        r.count = timed.count;
    } else if compress {
        bu_xz::encode_blocks(&mut r, &mut w, cmd.opt, &cmd.intervals())?
    } else {
        let head = recognized(&mut r, cmd)?;
        bu_xz::decode(head.chain(&mut r), &mut w, cmd.opt, meter)?
    }
    w.flush()?;
    if cmd.verbose > 0 {
        let (packed, unpacked) = if compress {
            (w.count, r.count)
        } else {
            (r.count, w.count)
        };
        let mut err = io::stderr().lock();
        err.write_all(
            if path == Path::new("-") {
                b"(stdin)".to_vec()
            } else {
                shown(path.as_os_str().as_bytes())
            }
            .as_slice(),
        )?;
        writeln!(
            err,
            ": {} / {} {}",
            report::size(packed),
            report::size(unpacked),
            match report::ratio(packed, unpacked).as_str() {
                "---" => "> 9.999".into(),
                ratio => format!("= {ratio}"),
            }
        )?;
    }
    Ok(())
}

/// Refuse what the reference leaves alone. xz(1), DESCRIPTION, skipped files.
fn check(path: &Path, cmd: &Command) -> io::Result<()> {
    let refuse = |why: &str| Err(io::Error::other(format!("{why}, skipping")));
    if path.as_os_str().is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "Empty filename, skipping",
        ));
    }
    let writes = matches!(cmd.mode, Mode::Compress | Mode::Decode) && !cmd.stdout;
    let strict = writes && !cmd.keep && !cmd.force;
    let meta = if strict {
        fs::symlink_metadata(path)?
    } else {
        fs::metadata(path)?
    };
    if meta.is_dir() {
        return refuse("Is a directory");
    }
    if meta.is_symlink() {
        return refuse("Is a symbolic link");
    }
    if (writes || cmd.mode == Mode::List) && !meta.is_file() {
        return refuse("Not a regular file");
    }
    if strict && meta.mode() & 0o6000 != 0 {
        return refuse("File has setuid or setgid bit set");
    }
    if strict && meta.mode() & 0o1000 != 0 {
        return refuse("File has sticky bit set");
    }
    if strict && meta.nlink() > 1 {
        return refuse("Input file has more than one hard link");
    }
    Ok(())
}

fn stdin() -> io::Result<io::Stdin> {
    // Std's handle hides that the descriptor is closed.
    drop(bu_sys::stdin()?);
    Ok(io::stdin())
}

/// The outputs whose inputs are gone, by device and inode.
type Only = HashSet<(u64, u64)>;

fn process(path: &Path, cmd: &Command, meter: &mut Meter, only: &mut Only) -> io::Result<()> {
    if (cmd.stdout || path == Path::new("-"))
        && cmd.mode == Mode::Compress
        && io::stdout().is_terminal()
    {
        return Err(io::Error::other(
            "Refusing to write compressed data to a terminal",
        ));
    }
    if path == Path::new("-") {
        if cmd.mode != Mode::Compress && io::stdin().is_terminal() {
            return Err(io::Error::other(
                "Refusing to read compressed data from a terminal",
            ));
        }
        if cmd.mode == Mode::Test {
            return convert(stdin()?, io::sink(), cmd, meter, path);
        }
        return convert(stdin()?, bu_sys::Stdout, cmd, meter, path);
    }
    check(path, cmd)?;
    if cmd.mode == Mode::Test {
        return convert(File::open(path)?, io::sink(), cmd, meter, path);
    }
    if cmd.stdout {
        return convert(File::open(path)?, bu_sys::Stdout, cmd, meter, path);
    }
    let link = fs::symlink_metadata(path)?;
    let meta = if cmd.keep || cmd.force {
        fs::metadata(path)?
    } else {
        link.clone()
    };
    let dest = match target(path, cmd) {
        Err(warning) if cmd.mode == Mode::Decode => {
            let mut file = File::open(path)?;
            let head = recognized(&mut file, cmd)?;
            bu_xz::check_format(head.chain(file), cmd.opt)?;
            return Err(warning);
        }
        result => result?,
    };
    let input = File::open(path)?;
    let src = input.metadata()?;
    if (src.dev(), src.ino()) != (meta.dev(), meta.ino()) {
        return Err(io::Error::other("Input file changed"));
    }
    // Before the conversion, so that a link to the input does not go for nothing.
    if cmd.force && (same(&src, Path::new(&dest)) || same(&link, Path::new(&dest))) {
        return Err(io::Error::other("Input and output are the same file"));
    }
    // With -f, an old file stays until the new one is complete, and then the new one
    // takes its name. A link goes, and what it leads to stays.
    let dest = Path::new(&dest);
    let old = cmd.force && fs::symlink_metadata(dest).is_ok();
    if old && fs::symlink_metadata(dest)?.is_dir() {
        return Err(Uncreated::wrap(io::Error::other(
            "Cannot remove: Is a directory",
        )));
    }
    // XZ Utils 5.8.1 loses the earlier file here.
    let earlier = |m: Metadata| only.contains(&(m.dev(), m.ino()));
    if old && !cmd.keep && fs::symlink_metadata(dest).is_ok_and(earlier) {
        return Err(Uncreated::wrap(io::Error::other(
            "Made from an earlier file, not overwritten",
        )));
    }
    let place = if old {
        dest.with_file_name(format!(".xz-{}.tmp", std::process::id()))
    } else {
        dest.to_owned()
    };
    let (guard, out) = bu_sys::ScratchFile::create(place).map_err(Uncreated::wrap)?;
    let created = out.metadata()?;
    let mut regrouped = Ok(());
    let result: io::Result<()> = (|| {
        if cmd.mode == Mode::Decode && cmd.sparse {
            convert(input, Sparse { file: &out, len: 0 }, cmd, meter, path)?;
        } else {
            convert(input, &out, cmd, meter, path)?;
        }
        // Only root can give a file away.
        if created.uid() != src.uid() {
            let _ = fchown(&out, Some(src.uid()), None);
        }
        let mut mode = src.mode() & 0o777;
        if created.gid() != src.gid() {
            if let Err(e) = fchown(&out, None, Some(src.gid())) {
                // Another group gets no more than everyone does.
                mode &= 0o707 | (mode & 7) << 3;
                regrouped = Err(io::Error::other(Regrouped(e)));
            }
        }
        out.set_permissions(Permissions::from_mode(mode))?;
        out.set_times(
            FileTimes::new()
                .set_accessed(src.accessed()?)
                .set_modified(src.modified()?),
        )?;
        if cmd.sync {
            out.sync_all()?;
        }
        Ok(())
    })();
    drop(out);
    result?;
    if old {
        fs::rename(guard.path(), dest).map_err(Uncreated::wrap)?;
    }
    guard.keep()?;
    if !cmd.keep {
        if !same(&link, path) || !same(&created, dest) {
            return Err(io::Error::other("File changed during conversion"));
        }
        fs::remove_file(path)?;
        only.insert((created.dev(), created.ino()));
    }
    regrouped
}

struct Run<'a> {
    name: &'a str,
    cmd: &'a Command,
    meter: Meter,
    only: Only,
    totals: Totals,
    status: u8,
}
impl Run<'_> {
    fn file(&mut self, path: &OsStr) {
        let result = if self.cmd.mode == Mode::List {
            if path == "-" {
                if self.cmd.verbose > -2 {
                    bu_sys::eprintln!(
                        "{}: --list does not support reading from standard input",
                        self.name
                    )
                }
                self.status = 1;
                return;
            }
            check(Path::new(path), self.cmd).and_then(|()| self.totals.add(path, self.cmd))
        } else {
            process(Path::new(path), self.cmd, &mut self.meter, &mut self.only)
        };
        match result {
            Ok(()) => {}
            Err(e) if e.get_ref().is_some_and(|e| e.is::<report::Unprinted>()) => {
                bu_sys::eprintln!("{}: {}", self.name, bu_diag::file_error(&e));
                self.status = 1;
            }
            Err(e) => self.diagnose(path, e),
        }
    }
    fn diagnose(&mut self, path: &OsStr, e: io::Error) {
        let name = self.name;
        let msg = bu_diag::file_error(&e);
        // An empty name is an error, whatever its message says.
        let regrouped = e.get_ref().is_some_and(|e| e.is::<Regrouped>());
        let skipped = msg.ends_with(", skipping") && e.kind() != io::ErrorKind::InvalidInput;
        let warning = regrouped || skipped;
        if !warning {
            self.status = 1
        } else if self.status != 1 && !self.cmd.no_warn {
            self.status = 2
        }
        if self.cmd.verbose < -1 || (warning && self.cmd.verbose < 0) {
            return;
        }
        // A reader that has gone away wants no message.
        if e.kind() == io::ErrorKind::BrokenPipe {
            return;
        }
        let mut err = io::stderr().lock();
        if path.is_empty() {
            let _ = writeln!(err, "{name}: {msg}");
            return;
        }
        let _ = write!(err, "{name}: ");
        let unwritten = e.get_ref().is_some_and(|e| e.is::<Unwritten>());
        let console = unwritten && (path == "-" || self.cmd.stdout);
        let uncreated = e.get_ref().is_some_and(|e| e.is::<Uncreated>());
        let destination =
            (unwritten || uncreated || regrouped || e.kind() == io::ErrorKind::AlreadyExists)
                .then(|| target(Path::new(path), self.cmd).ok())
                .flatten();
        let operand = destination.as_deref().unwrap_or(path);
        let _ = err.write_all(
            if console {
                b"(stdout)".to_vec()
            } else if path == "-" {
                b"(stdin)".to_vec()
            } else {
                shown(operand.as_bytes())
            }
            .as_slice(),
        );
        let _ = writeln!(err, ": {msg}");
        if let Some(need) = e
            .get_ref()
            .and_then(|e| e.downcast_ref::<bu_xz::MemoryNeeded>())
        {
            let _ = writeln!(
                err,
                "{name}: {} MiB of memory is required. The limit is {}.",
                need.0.div_ceil(MIB),
                options::limit(self.cmd.opt.memory)
            );
        }
    }
    fn names(&mut self, list: Option<&File>, sep: u8) -> io::Result<()> {
        let input: Box<dyn Read> = match list {
            Some(file) => Box::new(file),
            None => Box::new(io::stdin().lock()),
        };
        let mut r = BufReader::new(input);
        let mut buf = vec![];
        loop {
            buf.clear();
            // Bound even an unterminated entry, independently of the list length.
            if r.by_ref().take(MIB as u64).read_until(sep, &mut buf)? == 0 {
                return Ok(());
            }
            if sep != 0 && buf.contains(&0) {
                return Err(io::Error::other(
                    "Null character found when reading filenames; \
                     maybe you meant to use '--files0' instead of '--files'?",
                ));
            }
            if buf.pop() != Some(sep) {
                return Err(io::Error::other(
                    "Unexpected end of input when reading filenames",
                ));
            }
            if buf.is_empty() {
                continue;
            }
            self.file(if buf == b"-" {
                OsStr::new("./-")
            } else {
                OsStr::from_bytes(&buf)
            })
        }
    }
}
pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    run_with_args("xz", env!("CARGO_PKG_VERSION"), argv)
}

pub fn run_with_args(name: &str, version: &str, argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::restore_sigpipe();
    let cmd = match Command::parse(name, argv) {
        Ok(c) => c,
        Err(e) => {
            for line in e.lines() {
                bu_sys::eprintln!("{name}: {line}")
            }
            return ExitCode::FAILURE;
        }
    };
    if cmd.info != 0 {
        return report::info(name, version, &cmd);
    }
    let mut state = Run {
        name,
        cmd: &cmd,
        meter: Meter::default(),
        only: Only::new(),
        totals: Totals::default(),
        status: 0,
    };
    let listed = cmd.names.as_ref().is_some_and(|(list, _)| list.is_none());
    for path in &cmd.files {
        if listed && path == "-" {
            if cmd.verbose > -2 {
                bu_sys::eprintln!("{name}: Cannot read data from standard input when reading filenames from standard input");
            }
            state.status = 1;
        } else {
            state.file(path)
        }
    }
    if let Some((list, sep)) = &cmd.names {
        if let Err(e) = state.names(list.as_ref().map(|(_, file)| file), *sep) {
            let name = list.as_ref().map_or(OsStr::new("-"), |(name, _)| name);
            state.diagnose(name, e)
        }
    }
    if let Err(e) = state.totals.finish(&cmd) {
        report::unprinted(name, &e);
        state.status = 1
    }
    ExitCode::from(state.status)
}
