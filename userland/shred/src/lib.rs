//! GNU shred(1). What it writes is in [`passes`].
#![forbid(unsafe_code)]
mod passes;

use bu_diag::Diagnostics;
use bu_opt::{Arg, Spec};
use bu_sys::Entry;
use passes::{Pass, Stream};
use std::{
    ffi::{OsStr, OsString},
    fmt::Display,
    fs::{self, File, Metadata},
    io::{self, IsTerminal, Read, Seek, Write},
    os::{
        fd::AsFd,
        unix::{
            ffi::OsStrExt,
            fs::{FileTypeExt, MetadataExt, PermissionsExt},
        },
    },
    path::Path,
    process::ExitCode,
};

const HELP: &str = "Usage: shred [OPTION]... FILE...
Overwrite each file in place. A dash selects standard output.
  -n, --iterations N   Make N passes (default 3). Patterns are between random passes if N > 3
  -z, --zero           Finish with an additional pass of zeros
  -s, --size SIZE      Write only SIZE bytes per pass. A suffix such as K or MB is a unit
  -x, --exact          Leave the final partial block at its original length
  -v, --verbose        Describe progress on standard error
  -u, --remove[=HOW]   Remove after writing. HOW is unlink, wipe, or wipesync
  -f, --force          Make a protected file writable, for its owner alone, if necessary
      --random-source FILE  Read overwrite bytes from FILE
      --help, --version     Show usage or release
Copies can survive on snapshots, copy-on-write filesystems, and flash media.
";

#[derive(Clone, Copy, PartialEq)]
enum Remove {
    Unlink,
    Wipe,
    Sync,
}

struct Plan {
    passes: u64,
    zero: bool,
    exact: bool,
    force: bool,
    verbose: bool,
    remove: Option<Remove>,
    size: Option<u64>,
    source: Option<(File, String)>,
    stream: Stream,
}

/// Why a file was not shredded.
enum Failure {
    /// The rest of the message after the file's name.
    File(String),
    /// A whole message. The other files would fail too.
    All(String),
}
impl Failure {
    fn new(what: &str, e: &io::Error) -> Self {
        Self::File(format!("{what}: {}", bu_diag::file_error(e)))
    }
}
impl From<io::Error> for Failure {
    fn from(e: io::Error) -> Self {
        Self::File(bu_diag::file_error(&e).to_string())
    }
}

fn label(path: &Path) -> String {
    String::from_utf8(bu_quote::Style::ShellEscape.quote_bytes(path.as_os_str().as_bytes()))
        .unwrap()
}
fn open(path: &Path, force: bool) -> Result<File, Failure> {
    if path == Path::new("-") {
        let file = File::from(io::stdout().as_fd().try_clone_to_owned()?);
        // Every write would go to the end, and nothing be overwritten.
        let append = bu_sys::shell::O_APPEND as i32;
        if bu_sys::change_status(file.as_fd(), 0, 0)? & append != 0 {
            return Err(Failure::File(
                "cannot shred append-only file descriptor".into(),
            ));
        }
        return Ok(file);
    }
    let write = || File::options().write(true).open(path);
    match write() {
        Err(e) if force && e.kind() == io::ErrorKind::PermissionDenied => {
            fs::set_permissions(path, fs::Permissions::from_mode(0o200))
                .map_err(|e| Failure::new("failed to open for writing", &e))?;
            write()
        }
        result => result,
    }
    .map_err(|e| Failure::new("failed to open for writing", &e))
}

/// Write out what a pass wrote. Some devices have nothing to do for that, and say EINVAL.
fn sync(file: &File) -> io::Result<()> {
    match file.sync_all() {
        Err(e) if e.kind() == io::ErrorKind::InvalidInput => Ok(()),
        result => result,
    }
}

impl Plan {
    /// How much to write, unless -s says so.
    fn length(&self, file: &File, meta: &Metadata) -> Result<u64, Failure> {
        let kind = meta.file_type();
        if kind.is_file() {
            // An empty file has no block to fill either.
            return match meta.len() {
                len if self.exact => Ok(len),
                len => Ok(len
                    .checked_next_multiple_of(meta.blksize().max(1))
                    .ok_or(io::ErrorKind::InvalidInput)
                    .map_err(io::Error::from)?),
            };
        }
        let block = || bu_sys::disk::Block::Size.apply(file.as_fd());
        match kind.is_block_device().then(block) {
            Some(Ok(size)) => Ok(size),
            // The original writes to a device like /dev/null without end.
            _ => Err(Failure::File("cannot determine file size".into())),
        }
    }

    fn overwrite(&mut self, file: &mut File, path: &Path) -> Result<(), Failure> {
        let meta = file.metadata()?;
        let kind = meta.file_type();
        if kind.is_fifo() || kind.is_socket() || kind.is_char_device() && file.is_terminal() {
            return Err(Failure::File("invalid file type".into()));
        }
        let len = match self.size {
            Some(size) => size,
            None => self.length(file, &meta)?,
        };
        if len > 0 {
            let too_many = || Failure::All("memory exhausted".into());
            let mut passes = passes::plan(self.passes, &mut self.stream).ok_or_else(too_many)?;
            passes.extend(self.zero.then_some(Pass::Fixed([0; 3])));
            let total = passes.len();
            for (at, pass) in (1..).zip(passes) {
                if self.verbose {
                    let what = pass.name();
                    bu_sys::eprintln!("shred: {}: pass {at}/{total} ({what})...", label(path));
                }
                file.rewind()?;
                self.pass(pass, file, len)?;
            }
        }
        if let Some(how) = self.remove {
            // Only the name of a device goes.
            if kind.is_file() {
                file.set_len(0)
                    .map_err(|e| Failure::new("error truncating", &e))?;
            }
            if path != Path::new("-") {
                sync(file)?;
                self.erase_name(path, how)
                    .map_err(|e| Failure::new("failed to remove", &e))?;
            }
        }
        Ok(())
    }

    fn pass(&mut self, pass: Pass, file: &mut File, len: u64) -> Result<(), Failure> {
        // A multiple of 1536, for `Pass::fill`.
        const SIZE: usize = 96 << 10;
        let mut buf = vec![0; len.min(SIZE as u64) as usize];
        pass.fill(&mut buf);
        let mut done = 0;
        while done < len {
            let part = (len - done).min(SIZE as u64) as usize;
            let bytes = &mut buf[..part];
            if pass == Pass::Random {
                match &mut self.source {
                    None => self.stream.fill(bytes),
                    Some((source, name)) => source.read_exact(bytes).map_err(|e| {
                        let reason = match e.kind() {
                            io::ErrorKind::UnexpectedEof => "end of file".into(),
                            _ => format!("read error: {}", bu_diag::file_error(&e)),
                        };
                        Failure::All(format!("{name}: {reason}"))
                    })?,
                }
            }
            let mut left = &bytes[..];
            while !left.is_empty() {
                let result = match file.write(left) {
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Ok(0) => Err(io::ErrorKind::WriteZero.into()),
                    result => result,
                };
                let count = result
                    .map_err(|e| Failure::new(&format!("error writing at offset {done}"), &e))?;
                left = &left[count..];
                done += count as u64;
            }
        }
        sync(file).map_err(|e| Failure::new("fdatasync failed", &e))
    }

    fn erase_name(&self, path: &Path, how: Remove) -> io::Result<()> {
        let original = label(path);
        if self.verbose {
            bu_sys::eprintln!("shred: {original}: removing");
        }
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."));
        let dir = File::open(parent)?;
        let mut name = path
            .file_name()
            .ok_or(io::ErrorKind::InvalidInput)?
            .to_owned();
        if how != Remove::Unlink {
            for width in (1..=name.as_bytes().len()).rev() {
                // Atomic no-replace publication prevents destroying a neighboring file.
                let old = Entry {
                    parent: Some(&dir),
                    name: Path::new(&name),
                };
                for digit in '0'..='9' {
                    let next = format!("{}{digit}", "0".repeat(width - 1));
                    let entry = Entry {
                        parent: Some(&dir),
                        name: Path::new(&next),
                    };
                    match old.publish(&entry, false) {
                        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                        result => result?,
                    }
                    if how == Remove::Sync {
                        dir.sync_all()?;
                    }
                    if self.verbose {
                        bu_sys::eprintln!(
                            "shred: {}: renamed to {}",
                            label(&path.with_file_name(&name)),
                            label(&path.with_file_name(&next))
                        );
                    }
                    name = next.into();
                    break;
                }
            }
        }
        Entry {
            parent: Some(&dir),
            name: Path::new(&name),
        }
        .remove(false)?;
        if how == Remove::Sync {
            dir.sync_all()?;
        }
        if self.verbose {
            bu_sys::eprintln!("shred: {original}: removed");
        }
        Ok(())
    }
}
/// The largest number for -n and -s that has a meaning.
const TOO_LARGE: &str = ": Value too large for defined data type";

/// A size as the original reads it: decimal, octal after 0, or hexadecimal after 0x, and a
/// unit. A unit alone is one of it. The error is what follows the value in the message.
fn size(text: &OsStr) -> Result<u64, &'static str> {
    let text = text.to_str().ok_or("")?;
    let text = text.trim_start_matches(|c: char| c.is_ascii_whitespace());
    let text = text.strip_prefix('+').unwrap_or(text);
    let lower = text.get(..2).unwrap_or("").to_ascii_lowercase();
    let (radix, digits) = match text.strip_prefix('0') {
        Some(_) if lower == "0x" => (16, &text[2..]),
        Some(_) => (8, text),
        None => (10, text),
    };
    let unit = digits.trim_start_matches(|c: char| c.is_digit(radix));
    let digits = &digits[..digits.len() - unit.len()];
    let count = match digits {
        "" if radix != 10 || unit.is_empty() => return Err(""),
        "" => Ok(1),
        _ => u64::from_str_radix(digits, radix),
    };
    let power = |letter| "KMGTPEZYRQ".find(letter).map(|at| at as u32 + 1);
    let scale = match unit.as_bytes() {
        b"" | b"c" => Some(1),
        b"b" => Some(512),
        b"B" => Some(1024),
        [letter, rest @ ..] => {
            let letter = if *letter == b'k' {
                'K'
            } else {
                char::from(*letter)
            };
            let base: u64 = match rest {
                b"" | b"iB" => 1024,
                b"B" | b"D" => 1000,
                _ => return Err(""),
            };
            base.checked_pow(power(letter).ok_or("")?)
        }
    };
    let count = count.map_err(|_| TOO_LARGE)?;
    let bytes = if count == 0 {
        Some(0)
    } else {
        scale.and_then(|scale| scale.checked_mul(count))
    };
    bytes.filter(|&n| i64::try_from(n).is_ok()).ok_or(TOO_LARGE)
}

fn iterations(text: &OsStr) -> Result<u64, &'static str> {
    match bu_intarg::decimal(text, 0, i64::MAX - 1) {
        Ok(n) => Ok(n as u64),
        Err(bu_intarg::Bad::Range) if !text.as_bytes().contains(&b'-') => Err(TOO_LARGE),
        Err(_) => Err(""),
    }
}

const OPTIONS: &[Spec] = &[
    Spec::new("exact", Some('x'), Arg::Flag),
    Spec::new("force", Some('f'), Arg::Flag),
    Spec::new("iterations", Some('n'), Arg::Required),
    Spec::new("size", Some('s'), Arg::Required),
    Spec::new("random-source", None, Arg::Required),
    Spec::short_only("remove", 'u'),
    Spec::new("remove", None, Arg::Optional),
    Spec::new("verbose", Some('v'), Arg::Flag),
    Spec::new("zero", Some('z'), Arg::Flag),
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", None, Arg::Flag),
];
pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    let diag = Diagnostics("shred");
    if let Err(e) = bu_sys::default_sigpipe() {
        return diag.error(e, 1);
    }
    let args: Vec<_> = argv.skip(1).collect();
    let parsed = match bu_opt::getopt_native(OPTIONS, &args) {
        Ok(p) => p,
        Err(e) => return diag.usage_os(&e, 1),
    };
    for o in &parsed.options {
        match o.name {
            "help" => return diag.help(HELP, 0),
            "version" => return diag.version(env!("CARGO_PKG_VERSION"), 0),
            _ => {}
        }
    }

    let stream = match Stream::new() {
        Ok(stream) => stream,
        Err(e) => return diag.error(e, 1),
    };
    let mut plan = Plan {
        stream,
        passes: 3,
        zero: false,
        exact: false,
        force: false,
        verbose: false,
        remove: None,
        size: None,
        source: None,
    };
    let mut source = None;
    let wrong = |what: &str, value: &OsStr, reason: &str| {
        let value = bu_quote::locale(value);
        diag.error(format_args!("invalid {what}: {value}{reason}"), 1)
    };
    for o in parsed.options {
        let value = o.value.unwrap_or_default();
        match o.name {
            "iterations" => match iterations(value) {
                Ok(n) => plan.passes = n,
                Err(reason) => return wrong("number of passes", value, reason),
            },
            "zero" => plan.zero = true,
            "exact" => plan.exact = true,
            "force" => plan.force = true,
            "verbose" => plan.verbose = true,
            "size" => match size(value) {
                Ok(n) => plan.size = Some(n),
                Err(reason) => return wrong("file size", value, reason),
            },
            "remove" => {
                let ways = &[&["unlink"][..], &["wipe"], &["wipesync"]];
                let way = o.value.map(|v| bu_choice::choose("--remove", v, ways));
                plan.remove = Some(match way {
                    None | Some(Ok("wipesync")) => Remove::Sync,
                    Some(Ok("wipe")) => Remove::Wipe,
                    Some(Ok(_)) => Remove::Unlink,
                    Some(Err(reason)) => return diag.usage(reason, 1),
                })
            }
            "random-source" => {
                if source.is_some_and(|first| first != value) {
                    return diag.error("multiple random sources specified", 1);
                }
                source = Some(value);
            }
            _ => unreachable!(),
        }
    }
    if parsed.operands.is_empty() {
        return diag.usage("missing file operand", 1);
    }
    if let Some(path) = source {
        plan.source = Some(match File::open(path) {
            Ok(file) => (file, bu_quote::locale(path)),
            Err(e) => {
                let name = label(Path::new(path));
                return diag.error(format_args!("{name}: {}", bu_diag::file_error(&e)), 1);
            }
        });
    }
    let mut status = ExitCode::SUCCESS;
    for operand in parsed.operands {
        let path = Path::new(operand);
        let result = open(path, plan.force).and_then(|mut f| plan.overwrite(&mut f, path));
        let fail = |message: &dyn Display| diag.error(message.to_string(), 1);
        match result {
            Ok(()) => {}
            Err(Failure::File(reason)) => {
                status = fail(&format_args!("{}: {reason}", label(path)));
            }
            Err(Failure::All(reason)) => return fail(&reason),
        }
    }
    status
}
#[cfg(test)]
mod tests;
