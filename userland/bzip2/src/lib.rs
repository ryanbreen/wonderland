//! Command semantics and suffixes: bzip2 1.0.8 manual, §§2.3–2.5.
//! https://sourceware.org/bzip2/manual/manual.html
#![forbid(unsafe_code)]
mod stop;
mod verbose;

use bu_bzip2::{decode, decode_small, encode, DecodeError, Meter};
use bu_diag::file_error;
use std::{
    collections::HashSet,
    env,
    ffi::{OsStr, OsString},
    fs::{self, File, Metadata, OpenOptions},
    io::{self, IsTerminal, Read, Write},
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::{fchown, MetadataExt, OpenOptionsExt},
    },
    path::{Path, PathBuf},
    process::ExitCode,
};

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
enum Status {
    Success,
    FileError,
    Invalid,
    Fatal,
}

impl Status {
    fn code(self) -> u8 {
        match self {
            Self::Success => 0,
            Self::FileError => 1,
            Self::Invalid | Self::Fatal => 2,
        }
    }
}

const RECOVERY: &str = "You can use the \x60bzip2recover' program to attempt to recover\ndata from undamaged sections of corrupted files.\n";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Compress,
    Decompress,
    Test,
}

struct Options {
    name: &'static str,
    version: &'static str,
    mode: Mode,
    force: bool,
    quiet: bool,
    /// Reading or writing failed, which ends the work.
    broken: bool,
    verbosity: u8,
    width: usize,
    stdout: bool,
    keep: bool,
    small: bool,
    level: u8,
    meter: Meter,
    /// The outputs whose inputs are gone, by device and inode.
    only: HashSet<(u64, u64)>,
}

const HELP: &str = "[-cdfkqstzvLV1-9] [--] [FILE ...]
  -z, --compress    Create a compressed stream
  -f, --force       Replace output files, break hard links, and copy plain input when decoding
  -q, --quiet       Omit optional warnings
  -v, --verbose     Report results, repeat for block and checksum details
  -L, --license     Show the version and license
  -V, --version     Show the version and license
  -h, --help        Show this summary
  -d, --decompress  Restore compressed data
  -c, --stdout      Send each result to standard output and keep the input
  -k, --keep        Leave the input in place after writing a file
  -s, --small       Use compact decoding or limit compression to 200,000 bytes per block
  -t, --test        Verify every block and stream without writing a file
  -1 through -9     Set the block limit in units of 100,000 bytes (default 9)
  --fast, --best    Select level 1 or 9
  --repetitive-fast, --repetitive-best   Obsolete sorting hints, ignored
Read defaults from BZIP2, then BZIP. With no files, read standard input.
";

// Suffix substitution, longest first. Only the final component changes.
const SUFFIXES: [(&[u8], &[u8]); 4] = [
    (b".tbz2", b".tar"),
    (b".tbz", b".tar"),
    (b".bz2", b""),
    (b".bz", b""),
];

/// Standard input. The handle of std hides that the descriptor is closed.
struct Input;
impl Read for Input {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        bu_sys::stdin()?.read(buf)
    }
}

impl Options {
    fn new(name: &'static str, version: &'static str) -> Self {
        Self {
            name,
            version,
            mode: if name == "bzip2" {
                Mode::Compress
            } else {
                Mode::Decompress
            },
            force: false,
            quiet: false,
            broken: false,
            verbosity: 0,
            width: 0,
            stdout: false,
            keep: false,
            small: false,
            level: 9,
            meter: Meter::default(),
            only: HashSet::new(),
        }
    }

    fn message(&self, parts: &[&[u8]]) {
        let mut err = io::stderr().lock();
        let _ = write!(err, "{}: ", self.name);
        for part in parts {
            let _ = err.write_all(part);
        }
        let _ = writeln!(err);
    }
    /// Whether a file to compress has a suffix that says it is compressed.
    fn has_suffix(&self, input: &[u8]) -> bool {
        let mut suffixes = SUFFIXES.iter().map(|(suffix, _)| *suffix);
        let suffix = suffixes.find(|s| self.mode == Mode::Compress && input.ends_with(s));
        if let Some(suffix) = suffix.filter(|_| !self.quiet) {
            self.message(&[b"Input file ", input, b" already has ", suffix, b" suffix."]);
        }
        suffix.is_some()
    }
    fn output(&self, path: &Path) -> PathBuf {
        let input = path.as_os_str().as_bytes();
        for (suffix, extension) in SUFFIXES {
            let restores = self.mode == Mode::Decompress;
            if let Some(stem) = input.strip_suffix(suffix).filter(|_| restores) {
                return OsString::from_vec([stem, extension].concat()).into();
            }
        }
        let mut out = path.as_os_str().to_owned();
        if self.mode == Mode::Decompress {
            out.push(".out");
            if !self.quiet {
                self.message(&[
                    b"Can't guess original name for ",
                    input,
                    b" -- using ",
                    out.as_bytes(),
                ]);
            }
        } else {
            out.push(".bz2");
        }
        out.into()
    }

    fn data_error(&self, input: Option<&[u8]>, target: Option<&[u8]>, truncated: bool) {
        if self.quiet && truncated {
            return;
        }
        bu_sys::eprintln!();
        if truncated {
            self.message(&[b"Compressed file ends unexpectedly;\n\tperhaps it is corrupted?  *Possible* reason follows."]);
            // The reference reports the preceding terminal or destination probe.
            self.message(&[match target {
                Some(_) => b"No such file or directory",
                None if input.is_none() => b"Inappropriate ioctl for device",
                None => b"Success",
            }]);
        } else {
            self.message(&[b"Data integrity error when decompressing."]);
            if self.quiet {
                return;
            }
        }
        let mut err = io::stderr().lock();
        for part in [
            b"\tInput file = ",
            input.unwrap_or(b"(stdin)"),
            b", output file = ",
            target.unwrap_or(b"(stdout)"),
        ] {
            let _ = err.write_all(part);
        }
        let _ = writeln!(err, "\n\nIt is possible that the compressed file(s) have become corrupted.\nYou can use the -tvv option to test integrity of such files.\n\n{RECOVERY}");
        if let Some(path) = target {
            self.message(&[b"Deleting output file ", path, b", if it exists."]);
        }
    }

    fn restore(&mut self, mut input: impl Read, mut out: impl Write) -> Result<bool, DecodeError> {
        // Tsai §2.2.2. Replay the signature even on a pipe.
        let mut prefix = Vec::new();
        if self.force && self.mode == Mode::Decompress {
            input.by_ref().take(4).read_to_end(&mut prefix)?;
            // B, BZ, BZh, and nothing at all are truncated headers.
            if is_plain(&prefix) {
                out.write_all(&prefix)?;
                io::copy(&mut input, &mut out)?;
                return Ok(false);
            }
        }
        let input = prefix.as_slice().chain(input);
        if self.verbosity >= 2 {
            verbose::decode(input, out, &mut self.meter, self.small, self.verbosity)
        } else if self.small {
            decode_small(input, out, &mut self.meter)
        } else {
            decode(input, out, &mut self.meter)
        }
    }

    fn stream(
        &mut self,
        source: Option<&[u8]>,
        target: Option<&[u8]>,
        input: impl Read,
        out: impl Write,
    ) -> Status {
        let result = self.convert(source, input, out);
        self.report(source, target, result)
    }

    fn convert(
        &mut self,
        source: Option<&[u8]>,
        input: impl Read,
        out: impl Write,
    ) -> Result<bool, DecodeError> {
        let name = source.unwrap_or(b"(stdin)");
        if self.verbosity != 0 {
            let mut err = io::stderr().lock();
            let _ = err.write_all(b"  ");
            let _ = err.write_all(name);
            let _ = write!(
                err,
                ": {:width$}",
                "",
                width = self.width.saturating_sub(name.len())
            );
        }
        if self.mode == Mode::Test {
            self.restore(input, io::sink())
        } else if self.mode == Mode::Decompress {
            // Do not flush the final partial buffer after a failed checksum.
            let mut buf = io::BufWriter::new(out);
            let result = self.restore(input, &mut buf);
            let result = result.and_then(|tail| {
                buf.flush()?;
                Ok(tail)
            });
            let _ = buf.into_parts();
            result
        } else {
            if self.verbosity == 0 {
                encode(input, out, self.level)
            } else {
                verbose::encode(input, out, self.level, self.verbosity)
            }
            .map(|_| false)
            .map_err(DecodeError::Io)
        }
    }

    fn report(
        &mut self,
        source: Option<&[u8]>,
        target: Option<&[u8]>,
        result: Result<bool, DecodeError>,
    ) -> Status {
        let name = source.unwrap_or(b"(stdin)");
        if stop::stopped() {
            bu_sys::eprintln!();
            self.message(&[b"Control-C or similar caught, quitting."]);
            if let Some(target) = target.filter(|_| !self.quiet) {
                self.message(&[b"Deleting output file ", target, b", if it exists."]);
            }
            return Status::FileError;
        }
        match result {
            Ok(tail) => {
                if tail && !self.quiet && !(self.force && self.mode == Mode::Decompress) {
                    const REASON: &[u8] = b"trailing garbage after EOF ignored";
                    if self.mode != Mode::Test {
                        bu_sys::eprintln!();
                    }
                    if self.mode == Mode::Test && self.verbosity != 0 {
                        let _ = io::stderr().lock().write_all(REASON);
                        bu_sys::eprintln!();
                    } else {
                        self.message(&[name, b": ", REASON]);
                    }
                }
                if self.verbosity != 0 {
                    match self.mode {
                        Mode::Test => bu_sys::eprintln!("ok"),
                        Mode::Decompress => bu_sys::eprintln!("done"),
                        Mode::Compress => {}
                    }
                }
                Status::Success
            }
            Err(DecodeError::Io(e)) => {
                self.broken = true;
                bu_sys::eprintln!();
                self.message(&[b"I/O or other error, bailing out.  Possible reason follows."]);
                self.message(&[file_error(&e).as_bytes()]);
                if !self.quiet {
                    let mut err = io::stderr().lock();
                    let output = target.unwrap_or(b"(stdout)");
                    for part in [b"\tInput file = ", name, b", output file = ", output, b"\n"] {
                        let _ = err.write_all(part);
                    }
                    drop(err);
                    if let Some(target) = target {
                        self.message(&[b"Deleting output file ", target, b", if it exists."]);
                    }
                }
                Status::FileError
            }
            Err(DecodeError::Magic) if self.mode != Mode::Test => {
                if self.verbosity != 0 {
                    bu_sys::eprintln!("not a bzip2 file.");
                } else {
                    self.message(&[name, b" is not a bzip2 file."]);
                }
                Status::Invalid
            }
            Err(error @ (DecodeError::Truncated | DecodeError::Corrupt))
                if self.mode != Mode::Test =>
            {
                self.data_error(source, target, matches!(error, DecodeError::Truncated));
                Status::Fatal
            }
            Err(error) => {
                let reason: &[u8] = match error {
                    DecodeError::Truncated => b"file ends unexpectedly",
                    DecodeError::Magic => b"bad magic number (file not created by bzip2)",
                    DecodeError::Limit => b"decoder work limit exceeded",
                    _ => b"data integrity (CRC) error in data",
                };
                if self.verbosity == 0 {
                    self.message(&[name, b": ", reason]);
                } else {
                    let _ = io::stderr().lock().write_all(reason);
                    bu_sys::eprintln!();
                }
                Status::Invalid
            }
        }
    }

    fn file(&mut self, path: &Path) -> Status {
        let name = path.as_os_str().as_bytes();
        let replace = !self.stdout && self.mode != Mode::Test;
        let entry = match fs::symlink_metadata(path) {
            Ok(m) => m,
            Err(e) => return self.open_error(name, e),
        };
        let meta = match fs::metadata(path) {
            Ok(m) => m,
            Err(e) => return self.open_error(name, e),
        };
        if self.has_suffix(name) {
            return Status::FileError;
        }
        if meta.is_dir() {
            self.message(&[b"Input file ", name, b" is a directory."]);
            return Status::FileError;
        }
        // With -f a link stands for its file, and goes in place of it.
        if replace && (!meta.is_file() || entry.is_symlink() && !self.force) {
            self.message(&[b"Input file ", name, b" is not a normal file."]);
            return Status::FileError;
        }
        if replace && !self.force && meta.nlink() > 1 {
            let links = meta.nlink() - 1;
            let desc = if links == 1 {
                "other link"
            } else {
                "other links"
            };
            self.message(&[
                b"Input file ",
                name,
                format!(" has {links} {desc}.").as_bytes(),
            ]);
            return Status::FileError;
        }
        let mut options = OpenOptions::new();
        if replace && !self.force {
            options.custom_flags(bu_sys::OpenFlags::NOFOLLOW as i32);
        }
        let input = match options.read(true).open(path) {
            Ok(f) => f,
            Err(e) => return self.open_error(name, e),
        };
        if self.stdout {
            return self.stream(Some(name), None, input, bu_sys::Stdout);
        }
        if !replace {
            return self.file_stream(name, None, &input, io::sink());
        }
        if !input.metadata().is_ok_and(|now| same(&now, &meta)) {
            self.message(&[name, b": file changed during conversion"]);
            return Status::FileError;
        }
        let dest = self.output(path);
        let target = dest.as_os_str().as_bytes();
        if !self.force && fs::symlink_metadata(&dest).is_ok() {
            return self.create_error(target, io::ErrorKind::AlreadyExists.into());
        }
        // Without -k, the new file stands for the packed one. With it, both have to stay.
        if self.keep && fs::symlink_metadata(&dest).is_ok_and(|old| same(&old, &meta)) {
            self.message(&[name, b": input and output are the same file"]);
            return Status::FileError;
        }
        // bzip2 1.0.8 loses the earlier file here.
        let old = fs::symlink_metadata(&dest);
        if !self.keep && old.is_ok_and(|old| self.only.contains(&id(&old))) {
            self.message(&[target, b" is made from an earlier file; not overwritten"]);
            return Status::FileError;
        }
        let mut temp = dest.with_file_name(format!(".bzip2-{}", std::process::id()));
        if temp == dest {
            temp.set_extension("tmp");
        }
        let (guard, out) = match bu_sys::ScratchFile::create(temp) {
            Ok(pair) => pair,
            Err(e) => return self.create_error(target, e),
        };
        let status = self.file_stream(name, Some(target), &input, &out);
        if status != Status::Success {
            return status;
        }
        if let Err(e) = preserve(guard.path(), &out, &meta) {
            self.message(&[target, b": ", file_error(&e).as_bytes()]);
            return Status::FileError;
        }
        // Rename replaces the directory entry itself, including symlinks.
        // Leave any old destination intact until the new file is complete.
        let place = |name| bu_sys::Entry { parent: None, name };
        let publish = place(guard.path()).publish(&place(&dest), self.force);
        if let Err(e) = publish.and_then(|()| guard.keep()) {
            return self.create_error(target, e);
        }
        if !self.keep {
            let there = fs::symlink_metadata(path).is_ok_and(|now| same(&now, &entry));
            if !there || !same_file(&dest, &out) {
                self.message(&[name, b": file changed during conversion"]);
                return Status::FileError;
            }
            if let Err(e) = fs::remove_file(path) {
                self.message(&[name, b": ", file_error(&e).as_bytes()]);
                return Status::FileError;
            }
            self.only.extend(out.metadata().map(|m| id(&m)));
        }
        status
    }

    /// The same as `stream` for a file, where a signal ends the conversion with a
    /// message. With -c, and without a file, the signal ends the program.
    fn file_stream(
        &mut self,
        name: &[u8],
        target: Option<&[u8]>,
        input: &File,
        out: impl Write,
    ) -> Status {
        match stop::Stoppable::new(input) {
            Ok(input) => self.stream(Some(name), target, input, out),
            Err(e) => self.open_error(name, e),
        }
    }

    fn create_error(&self, target: &[u8], e: io::Error) -> Status {
        if e.kind() == io::ErrorKind::AlreadyExists {
            self.message(&[b"Output file ", target, b" already exists."]);
        } else {
            self.message(&[
                b"Can't create output file ",
                target,
                b": ",
                file_error(&e).as_bytes(),
                b".",
            ]);
        }
        Status::FileError
    }

    fn open_error(&self, name: &[u8], e: io::Error) -> Status {
        let what: &[u8] = match self.mode {
            Mode::Test => b"Can't open input ",
            _ => b"Can't open input file ",
        };
        self.message(&[what, name, b": ", file_error(&e).as_bytes(), b"."]);
        Status::FileError
    }

    /// Take the options in the environment and in `argv`, and return the names of the
    /// files. An exit status says that nothing is left to do.
    fn arguments(
        &mut self,
        argv: impl Iterator<Item = std::ffi::OsString>,
    ) -> Result<Vec<OsString>, u8> {
        // Manual §2.3. Split on C whitespace, without shell expansion or UTF-8 conversion.
        let mut args = Vec::new();
        for key in ["BZIP2", "BZIP"] {
            if let Some(value) = env::var_os(key) {
                args.extend(
                    value
                        .as_bytes()
                        .split(|b| b.is_ascii_whitespace() || *b == 0x0b)
                        .filter(|s| !s.is_empty())
                        .map(|s| OsStr::from_bytes(s).to_owned()),
                );
            }
        }
        args.extend(argv.skip(1));
        let mut files = Vec::new();
        let mut short = Vec::new();
        let mut long = Vec::new();
        let mut operands = false;
        for arg in &args {
            let bytes = arg.as_bytes();
            if operands || !bytes.starts_with(b"-") {
                files.push(arg.clone());
            } else if bytes == b"--" {
                operands = true;
            } else if bytes.starts_with(b"--") {
                long.push(bytes);
            } else {
                short.push(bytes);
            }
        }
        // The reference processes short groups first, even when a long
        // option precedes them on the command line (suite case fast).
        for bytes in short.into_iter().chain(long) {
            let flags: &[u8] = match bytes {
                b"--compress" => b"z",
                b"--decompress" => b"d",
                b"--force" => b"f",
                b"--keep" => b"k",
                b"--small" => b"s",
                b"--test" => b"t",
                b"--stdout" => b"c",
                b"--quiet" => b"q",
                b"--verbose" => b"v",
                b"--license" | b"--version" => b"V",
                b"--help" => b"h",
                b"--fast" => b"1",
                b"--best" => b"9",
                b"--repetitive-fast" | b"--repetitive-best" => {
                    self.message(&[bytes, b" is redundant in versions 0.9.5 and above"]);
                    continue;
                }
                _ => &bytes[1..],
            };
            for &flag in flags {
                match flag {
                    b'c' => self.stdout = true,
                    b'd' => self.mode = Mode::Decompress,
                    b'z' => self.mode = Mode::Compress,
                    b't' => self.mode = Mode::Test,
                    b'f' => self.force = true,
                    b'q' => self.quiet = true,
                    b'v' => self.verbosity = self.verbosity.saturating_add(1),
                    b'k' => self.keep = true,
                    b's' => self.small = true,
                    b'1'..=b'9' => self.level = flag - b'0',
                    b'h' => {
                        bu_sys::eprint!("Usage: {} {HELP}", self.name);
                        return Err(0);
                    }
                    b'L' | b'V' => {
                        bu_sys::eprint!(
                            "{}\n{}",
                            bu_diag::version_line(self.name, self.version),
                            bu_diag::LICENSE
                        );
                        return Err(0);
                    }
                    _ => {
                        self.message(&[b"Bad flag \x60", bytes, b"'"]);
                        bu_sys::eprint!("Usage: {} {HELP}", self.name);
                        return Err(1);
                    }
                }
            }
        }
        if self.small {
            self.level = self.level.min(2);
        }
        Ok(files)
    }

    fn contradicts(&self) -> bool {
        let both = self.mode == Mode::Test && self.stdout;
        if both {
            self.message(&[b"-c and -t cannot be used together."]);
        }
        both
    }

    /// What follows the last message of a test that failed.
    fn advise(&self, status: u8) {
        if self.mode == Mode::Test && !self.quiet && status == 2 {
            bu_sys::eprintln!("\n{RECOVERY}");
        }
    }

    fn process(&mut self, argv: impl Iterator<Item = std::ffi::OsString>) -> u8 {
        let files = match self.arguments(argv) {
            Ok(files) => files,
            Err(status) => return status,
        };
        self.width = files
            .iter()
            .map(|f| f.len())
            .max()
            .unwrap_or(0)
            .max(b"(stdin)".len());
        if self.contradicts() {
            return 1;
        }
        self.stdout |= self.name == "bzcat" && self.mode != Mode::Test;
        if self.mode == Mode::Compress
            && (files.is_empty() || self.stdout)
            && io::stdout().is_terminal()
        {
            self.message(&[b"refusing to write compressed data to a terminal"]);
            return 1;
        }
        if files.is_empty() {
            if self.mode != Mode::Compress && io::stdin().is_terminal() {
                self.message(&[b"refusing to read compressed data from a terminal"]);
                return 1;
            }
            return self.stream(None, None, Input, bu_sys::Stdout).code();
        }
        let mut status = Status::Success;
        for (i, file) in files.iter().enumerate() {
            status = status.max(self.file(Path::new(file)));
            let stopped = stop::stopped();
            if status == Status::Fatal || self.broken || stopped {
                let remaining = files.len() - i - 1;
                if remaining != 0 && !self.quiet {
                    self.message(&[b"WARNING: some files have not been processed:"]);
                    self.message(&[format!(
                        "   {} specified on command line, {remaining} not processed yet.\n",
                        files.len()
                    )
                    .as_bytes()]);
                }
                if stopped {
                    return 1;
                }
                break;
            }
        }
        status.code()
    }
}

fn id(m: &Metadata) -> (u64, u64) {
    (m.dev(), m.ino())
}
fn same(a: &Metadata, b: &Metadata) -> bool {
    id(a) == id(b)
}

fn same_file(path: &Path, file: &File) -> bool {
    match (fs::symlink_metadata(path), file.metadata()) {
        (Ok(a), Ok(b)) => same(&a, &b),
        _ => false,
    }
}

fn preserve(path: &Path, out: &File, meta: &Metadata) -> io::Result<()> {
    out.sync_all()?;
    if !same_file(path, out) {
        return Err(io::Error::other("destination changed"));
    }
    let current = out.metadata()?;
    if (current.uid(), current.gid()) != (meta.uid(), meta.gid()) {
        // Ownership is best effort. A readable input may belong to another user.
        let _ = fchown(out, Some(meta.uid()), Some(meta.gid()));
    }
    // The set-ID bits belong to the program that the input was.
    let mode = std::os::unix::fs::PermissionsExt::from_mode(meta.mode() & 0o1777);
    out.set_permissions(mode)?;
    out.set_times(
        fs::FileTimes::new()
            .set_accessed(meta.accessed()?)
            .set_modified(meta.modified()?),
    )
}

/// In-process bzip2 -cdf for the search, comparison, and paging commands. Data
/// without a bzip2 signature is copied unchanged.
/// Whether `filter` copies data that begin with these four bytes, or with all
/// there are, unchanged. A part of the signature is a file cut short.
pub fn is_plain(head: &[u8]) -> bool {
    !b"BZh".starts_with(head) && !matches!(head, [b'B', b'Z', b'h', b'1'..=b'9'])
}

pub fn filter(mut input: impl Read, output: impl Write) -> io::Result<()> {
    // To a search or a comparison, an empty file is one without lines.
    let mut first = Vec::new();
    if input.by_ref().take(1).read_to_end(&mut first)? == 0 {
        return Ok(());
    }
    let input = first.as_slice().chain(input);
    let mut opts = Options {
        name: "bzip2",
        version: "",
        mode: Mode::Decompress,
        force: true,
        quiet: true,
        broken: false,
        verbosity: 0,
        width: 0,
        stdout: true,
        keep: true,
        small: false,
        level: 9,
        meter: Meter::default(),
        only: HashSet::new(),
    };
    let mut out = io::BufWriter::new(output);
    let result = opts.restore(input, &mut out);
    let flushed = out.flush();
    // A second attempt to flush on drop could write to a closed pipe again.
    let _ = out.into_parts();
    let reason = match result {
        Ok(_) => return flushed,
        Err(DecodeError::Io(e)) => return Err(e),
        Err(DecodeError::Truncated) => "Compressed file ends unexpectedly",
        Err(DecodeError::Corrupt) => "Data integrity error when decompressing",
        Err(DecodeError::Magic) => "not a bzip2 file",
        Err(DecodeError::Limit) => "decoder work limit exceeded",
    };
    Err(io::Error::new(io::ErrorKind::InvalidData, reason))
}

/// `bzip2`, or `bzip2 -d`, from a pipe, for tar, with the options in BZIP2 and BZIP. An
/// exit status says that bzip2 has ended with a message, or has only shown its help.
pub fn piped(decompress: bool, input: impl Read, output: impl Write) -> Result<io::Result<()>, u8> {
    let mut opts = Options::new("bzip2", "");
    let argv = ["bzip2", "-d"]
        .into_iter()
        .take(1 + usize::from(decompress));
    let files = opts.arguments(argv.map(OsString::from))?;
    if let Some(name) = files.first() {
        // The original converts that file, and tar gets nothing from it.
        opts.message(&[
            name.as_bytes(),
            b": tar takes no file name from BZIP2 or BZIP",
        ]);
        return Err(1);
    }
    if opts.contradicts() {
        return Err(1);
    }
    let result = match opts.convert(None, input, output) {
        Err(DecodeError::Io(e)) => return Ok(Err(e)),
        result => result,
    };
    match opts.report(None, None, result).code() {
        0 => Ok(Ok(())),
        status => {
            opts.advise(status);
            Err(status)
        }
    }
}

pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    run_with_args("bzip2", env!("CARGO_PKG_VERSION"), argv)
}

pub fn run_with_args(
    name: &'static str,
    version: &'static str,
    argv: impl Iterator<Item = std::ffi::OsString>,
) -> ExitCode {
    bu_sys::restore_sigpipe();
    let mut opts = Options::new(name, version);
    let status = opts.process(argv);
    opts.advise(status);
    status.into()
}
