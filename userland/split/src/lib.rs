#![forbid(unsafe_code)]
use bu_diag::Diagnostics;
use bu_opt::{Arg, Spec};
use std::io::{self, Write};
use std::process::ExitCode;

const HELP: &str = r#"Usage: split [OPTION]... [INPUT [PREFIX]]
Write consecutive pieces under PREFIX (default x). Read stdin by default.
  -l N lines (default 1000)   -b SIZE bytes   -C SIZE pack whole lines when possible
  -n [l/|r/][K/]N divide by size, align records (l), or cycle records (r)
  -t SEP record delimiter   -u flush each record   -e omit empty pieces
  -a N suffix width   -d decimal   -x hexadecimal   --additional-suffix=TEXT
  --numeric-suffixes[=FROM] or --hex-suffixes[=FROM] set starting digits
  --filter=COMMAND pipe each piece to COMMAND with FILE set   --verbose show names
  --help  Show usage     --version  Show release
"#;
const OPTIONS: &[Spec] = &[
    Spec::new("suffix-length", Some('a'), Arg::Required),
    Spec::new("additional-suffix", None, Arg::Required),
    Spec::new("bytes", Some('b'), Arg::Required),
    Spec::new("line-bytes", Some('C'), Arg::Required),
    Spec::short_only("decimal", 'd'),
    Spec::short_only("hexadecimal", 'x'),
    Spec::new("number", Some('n'), Arg::Required),
    Spec::new("numeric-suffixes", None, Arg::Optional),
    Spec::new("hex-suffixes", None, Arg::Optional),
    Spec::new("elide-empty-files", Some('e'), Arg::Flag),
    Spec::new("filter", None, Arg::Required),
    Spec::new("lines", Some('l'), Arg::Required),
    Spec::new("separator", Some('t'), Arg::Required),
    Spec::new("unbuffered", Some('u'), Arg::Flag),
    Spec::new("verbose", None, Arg::Flag),
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", None, Arg::Flag),
];

pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    let diag = Diagnostics("split");
    if let Err(e) = bu_sys::default_sigpipe() {
        return diag.error(e, 1);
    }
    let args = plain_counts(argv.skip(1));
    let (parsed, rest) = bu_opt::getopt_partial(OPTIONS, &args);
    for o in &parsed.options {
        match o.name {
            "help" => return diag.report_help(HELP, 0),
            "version" => return diag.report_version(env!("CARGO_PKG_VERSION"), 0),
            _ => {}
        }
    }
    match run(parsed, rest) {
        Ok(status) => status.into(),
        Err(e) => match e
            .get_ref()
            .and_then(|cause| cause.downcast_ref::<FilterExit>())
        {
            Some(code) => code.0.into(),
            None => diag.error(e, 1),
        },
    }
}

/// Write the old form of -l, digits among the letters of a word, as -l. The digits of one
/// word are one number, and a later word with digits takes the place of an earlier one.
fn plain_counts(argv: impl Iterator<Item = OsString>) -> Vec<OsString> {
    let mut args: Vec<_> = argv.collect();
    let mut value = false;
    let mut options = 0;
    let mut last = None;
    while let Some(word) = args.get_mut(options).filter(|word| *word != "--") {
        options += 1;
        // The value of an option can look like the old form.
        if std::mem::take(&mut value) {
            continue;
        }
        if let Some(long) = word.as_bytes().strip_prefix(b"--") {
            value = !long.contains(&b'=')
                && matches!(bu_opt::long_option(OPTIONS, long), Ok((_, Arg::Required)));
            continue;
        }
        let Some(letters) = word.as_bytes().strip_prefix(b"-") else {
            continue;
        };
        let taker = letters.iter().position(|b| b"abClnt".contains(b));
        value = taker.is_some_and(|at| at + 1 == letters.len());
        let (letters, rest) = letters.split_at(taker.unwrap_or(letters.len()));
        let (digits, letters): (Vec<u8>, Vec<u8>) =
            letters.iter().partition(|b| b.is_ascii_digit());
        if !digits.is_empty() {
            *word = OsString::from_vec([b"-", letters.as_slice(), rest].concat());
            if word == "-" {
                args.remove(options - 1);
                options -= 1;
            }
            last = Some(digits);
        }
    }
    if let Some(digits) = last {
        args.insert(0, OsString::from_vec([b"-l", digits.as_slice()].concat()));
    }
    args
}

use std::ffi::{OsStr, OsString};
use std::fs::{File, Metadata, OpenOptions};
use std::io::{BufRead, BufReader, BufWriter, Read, Seek};
use std::os::fd::AsFd;
use std::os::unix::{
    ffi::{OsStrExt, OsStringExt},
    fs::MetadataExt,
    process::{CommandExt, ExitStatusExt},
};
use std::path::Path;
use std::process::{Command, Stdio};

enum Mode {
    Lines(usize),
    Bytes(usize),
    Pack(usize),
    Chunks(Chunks),
}
/// A chunk of bytes goes to the file -, as the reference calls it.
fn standard_output(e: io::Error) -> io::Error {
    match bu_diag::write_reason(&e) {
        Some(reason) => io::Error::new(e.kind(), format!("-: {reason}")),
        None => e,
    }
}
fn wrong(what: &str, value: &str) -> io::Error {
    io::Error::other(format!("invalid {what}: {}", bu_quote::locale(value)))
}
/// An error whose message ends with a hint at --help.
fn misuse(text: String) -> io::Error {
    io::Error::other(text + "\nTry 'split --help' for more information.")
}
fn size(s: &str, what: &str) -> io::Result<usize> {
    // A unit of bytes needs a prefix, as in KB.
    let bare = s
        .strip_suffix('B')
        .is_some_and(|n| n.ends_with(|c: char| c.is_ascii_digit()));
    // The digits are decimal, zeros in front or not.
    let digits = after_blanks(s);
    let digits = digits.strip_prefix('+').unwrap_or(digits);
    let zeros = digits.len() - digits.trim_start_matches('0').len();
    let hex = zeros == 1 && digits[1..].starts_with(['x', 'X']);
    let decimal = &digits[zeros..];
    let s = if decimal.starts_with(|c: char| c.is_ascii_digit()) {
        decimal
    } else {
        s
    };
    let parsed = match s.strip_suffix('b') {
        _ if bare || hex => None,
        Some(n) => n.parse::<usize>().ok().and_then(|n| n.checked_mul(512)),
        None => match bu_human::parse(s) {
            Some(bu_human::BlockSize::Fixed(n, _)) => {
                Some(n.get().try_into().unwrap_or(usize::MAX))
            }
            _ => None,
        },
    };
    parsed.filter(|&n| n > 0).ok_or_else(|| wrong(what, s))
}
/// A number can have blanks before it.
fn after_blanks(s: &str) -> &str {
    s.trim_start_matches(|c: char| c.is_ascii_whitespace() || c == '\x0b')
}
/// A count, where one that is too large stands for the largest.
fn count(s: &str) -> Option<usize> {
    let s = after_blanks(s);
    let digits = s.strip_prefix('+').unwrap_or(s);
    let number = !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit());
    number.then(|| digits.parse().unwrap_or(usize::MAX))
}
fn positive(s: &str, what: &str) -> io::Result<usize> {
    count(s).filter(|&n| n > 0).ok_or_else(|| wrong(what, s))
}
// A filter may consume just a prefix. Continue counting the rest of this
// piece so the next filter starts at the correct input boundary.
#[derive(Debug)]
struct FilterExit(u8);
impl std::fmt::Display for FilterExit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "filter exited with {}", self.0)
    }
}
impl std::error::Error for FilterExit {}
struct Filter(std::process::ChildStdin);
impl Write for Filter {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        match self.0.write(bytes) {
            Err(e) if e.kind() == io::ErrorKind::BrokenPipe => Ok(bytes.len()),
            result => result,
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}
struct Piece {
    output: Option<BufWriter<Box<dyn Write>>>,
    child: Option<(std::process::Child, OsString, OsString)>,
}
impl Piece {
    fn finish(&mut self) -> io::Result<()> {
        let result = self.output.take().map_or(Ok(()), |mut out| out.flush());
        if let Some((mut child, name, cmd)) = self.child.take() {
            let status = child.wait()?;
            if !status.success() {
                let signal = status.signal().unwrap_or(0);
                if signal == bu_sys::signal::SIGPIPE {
                    return Ok(());
                }
                let code = status.code().unwrap_or(128 + signal);
                let mut err = io::stderr().lock();
                err.write_all(b"split: with FILE=")?;
                err.write_all(bu_diag::input_name(&name).as_bytes())?;
                match bu_sys::signal::signame(signal).strip_prefix("SIG") {
                    _ if signal == 0 => write!(err, ", exit {code}")?,
                    Some(name) => write!(err, ", signal {name}")?,
                    None => write!(err, ", signal {signal}")?,
                }
                err.write_all(b" from command: ")?;
                err.write_all(cmd.as_encoded_bytes())?;
                writeln!(err)?;
                return Err(io::Error::other(FilterExit(code as u8)));
            }
            if matches!(&result, Err(e) if e.kind() == io::ErrorKind::BrokenPipe) {
                return Ok(());
            }
        }
        result
    }
}
impl Drop for Piece {
    fn drop(&mut self) {
        if self.output.is_some() || self.child.is_some() {
            let _ = self.finish();
        }
    }
}
/// The lines of -v about the commands. On a terminal they come before what each command
/// writes. Elsewhere they wait until there are 4096 bytes of them, or until the end, as in the
/// original. The original can break a line there, and this keeps it whole.
#[derive(Default)]
struct Later(Vec<u8>);
impl Later {
    const MOST: usize = 4096;
    fn add(&mut self, line: &str) -> io::Result<()> {
        let full = self.0.len() + line.len() > Self::MOST;
        let sent = if full { self.send() } else { Ok(()) };
        self.0.extend(line.bytes());
        match bu_sys::isatty_fd(1) {
            true => sent.and(self.send()),
            false => sent,
        }
    }
    fn send(&mut self) -> io::Result<()> {
        let lines = std::mem::take(&mut self.0);
        bu_diag::stdout(|out| out.write_all(&lines))
    }
}
impl Drop for Later {
    fn drop(&mut self) {
        let _ = self.send();
    }
}
struct Names {
    later: Later,
    prefix: OsString,
    extra: OsString,
    alphabet: &'static [u8],
    digits: Vec<usize>,
    grow: bool,
    exhausted: bool,
    filter: Option<OsString>,
    verbose: bool,
    original: Option<(Metadata, u64)>,
    /// Why a name could not be reported, which ends the work with an error, but not early.
    unreported: Option<io::Error>,
}
impl Names {
    fn next(&mut self) -> io::Result<OsString> {
        if self.exhausted {
            return Err(io::Error::other("output file suffixes exhausted"));
        }
        let mut name = self.prefix.clone();
        for &d in &self.digits {
            name.push((self.alphabet[d] as char).to_string())
        }
        name.push(&self.extra);
        for i in (0..self.digits.len()).rev() {
            self.digits[i] += 1;
            if i == 0 && self.grow && self.digits[i] == self.alphabet.len() - 1 {
                self.prefix
                    .push((self.alphabet[self.digits[i]] as char).to_string());
                self.digits = vec![0; self.digits.len() + 1];
                break;
            }
            if self.digits[i] < self.alphabet.len() {
                break;
            }
            self.digits[i] = 0;
            if i == 0 {
                self.exhausted = true
            }
        }
        Ok(name)
    }
    fn piece(&mut self, send: impl FnOnce(&mut dyn Write) -> io::Result<()>) -> io::Result<()> {
        let mut piece = self.open(false)?;
        send(piece.output.as_mut().unwrap())?;
        piece.finish()
    }
    fn open(&mut self, round_robin: bool) -> io::Result<Piece> {
        let name = self.next()?;
        if self.verbose {
            let report = if self.filter.is_some() {
                let line = format!("executing with FILE={}\n", bu_diag::input_name(&name));
                self.later.add(&line)
            } else {
                bu_diag::stdout(|w| writeln!(w, "creating file {}", bu_quote::diagnostic(&name)))
            };
            self.unreported = self.unreported.take().or(report.err());
        }
        if let Some(cmd) = &self.filter {
            // Ignored dispositions survive exec. Restore the child's default
            // before each spawn, then handle EPIPE in the parent alone.
            bu_sys::default_sigpipe()?;
            let shell = std::env::var_os("SHELL").unwrap_or_else(|| "/bin/sh".into());
            let name0 = Path::new(&shell).file_name().unwrap_or(&shell);
            let mut child = Command::new(&shell)
                .arg0(name0)
                .arg("-c")
                .arg(cmd)
                .env("FILE", &name)
                .stdin(Stdio::piped())
                .spawn()?;
            bu_sys::ignore_sigpipe()?;
            let pipe = child.stdin.take().unwrap();
            return Ok(Piece {
                output: Some(BufWriter::new(if round_robin {
                    Box::new(pipe)
                } else {
                    Box::new(Filter(pipe))
                })),
                child: Some((child, name, cmd.clone())),
            });
        }
        let f = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .open(&name)
            .map_err(|e| bu_diag::labeled(bu_diag::input_name(&name), e))?;
        let meta = f.metadata()?;
        if self
            .original
            .as_ref()
            .is_some_and(|(m, _)| m.dev() == meta.dev() && m.ino() == meta.ino())
        {
            return Err(io::Error::other(format!(
                "{} would overwrite input; aborting",
                bu_quote::diagnostic(&name)
            )));
        }
        if meta.is_file() {
            f.set_len(0)?
        }
        Ok(Piece {
            output: Some(BufWriter::new(Box::new(bu_diag::Labeled::new(
                bu_diag::input_name(&name),
                f,
            )))),
            child: None,
        })
    }
}
struct Chunks {
    kind: char,
    n: usize,
    pick: Option<usize>,
}
impl Chunks {
    fn parse(s: &str) -> io::Result<Self> {
        let (kind, s) = if let Some(t) = s.strip_prefix("l/") {
            ('l', t)
        } else if let Some(t) = s.strip_prefix("r/") {
            ('r', t)
        } else {
            ('b', s)
        };
        const CHUNKS: &str = "number of chunks";
        let Some((k, total)) = s.split_once('/') else {
            let n = positive(s, CHUNKS)?;
            return Ok(Self {
                kind,
                n,
                pick: None,
            });
        };
        // A first part that is no number makes the whole of it wrong.
        if count(k.strip_prefix('-').unwrap_or(k)).is_none() {
            return Err(wrong(CHUNKS, s));
        }
        let n = positive(total, CHUNKS)?;
        match count(k) {
            Some(k @ 1..) if k <= n => Ok(Self {
                kind,
                n,
                pick: Some(k - 1),
            }),
            _ => Err(wrong("chunk number", k)),
        }
    }
    fn write(
        &self,
        input: &mut dyn BufRead,
        names: &mut Names,
        sep: u8,
        elide: bool,
        flush: bool,
    ) -> io::Result<()> {
        if self.kind == 'r' {
            let mut pieces = Vec::new();
            let mut record = Vec::new();
            let mut index = 0;
            let mut closed = 0;
            // Round robin can consume an unbounded pipe. Open destinations lazily.
            while input.read_until(sep, &mut record)? != 0 {
                if let Some(k) = self.pick {
                    if k == index {
                        bu_diag::stdout(|w| w.write_all(&record))?
                    }
                } else {
                    if index == pieces.len() {
                        pieces.push(names.open(true)?)
                    }
                    let piece = &mut pieces[index];
                    if let Some(out) = &mut piece.output {
                        let result = out.write_all(&record).and_then(|()| {
                            if flush {
                                out.flush()
                            } else {
                                Ok(())
                            }
                        });
                        if let Err(e) = result {
                            if piece.child.is_none() || e.kind() != io::ErrorKind::BrokenPipe {
                                return Err(e);
                            }
                            // Keep this slot in the rotation, but stop reading
                            // once no filter can consume another record.
                            piece.output = None;
                            closed += 1;
                            if closed == self.n {
                                break;
                            }
                        }
                    }
                }
                record.clear();
                index = (index + 1) % self.n;
            }
            if self.pick.is_none() && !elide {
                for _ in pieces.len()..self.n {
                    names.piece(|_| Ok(()))?
                }
            }
            for piece in &mut pieces {
                piece.finish()?
            }
            return Ok(());
        }
        // Only streams of unknown length need buffering to locate boundaries.
        let mut data = Vec::new();
        let mut slice;
        let (input, len): (&mut dyn BufRead, usize) =
            if let Some((file, offset)) = names.original.as_ref().filter(|(m, _)| m.is_file()) {
                (input, file.len().saturating_sub(*offset) as usize)
            } else {
                input.read_to_end(&mut data)?;
                slice = data.as_slice();
                (&mut slice, data.len())
            };
        let mut pos = 0;
        for i in 0..self.n {
            let end = (i + 1) * (len / self.n) + (i + 1).min(len % self.n);
            let empty = pos >= end;
            let mut send = |out: &mut dyn Write| {
                // A record crossing several boundaries belongs entirely to
                // its first piece. Never buffer even a single long record.
                let mut extend = false;
                while pos < end || extend {
                    let buf = input.fill_buf()?;
                    if buf.is_empty() {
                        return Err(io::ErrorKind::UnexpectedEof.into());
                    }
                    let n = if extend {
                        buf.iter()
                            .position(|&b| b == sep)
                            .map_or(buf.len(), |j| j + 1)
                    } else {
                        (end - pos).min(buf.len())
                    };
                    out.write_all(&buf[..n])?;
                    pos += n;
                    extend = self.kind == 'l' && pos >= end && pos < len && buf[n - 1] != sep;
                    input.consume(n);
                }
                Ok(())
            };
            if self.pick == Some(i) {
                let sent = bu_diag::stdout(|w| send(w));
                return if self.kind == 'b' {
                    sent.map_err(standard_output)
                } else {
                    sent
                };
            } else if self.pick.is_some() {
                send(&mut io::sink())?
            } else if !elide || !empty {
                names.piece(send)?
            }
        }
        Ok(())
    }
}

/// What can be read without a wait, or nothing at the end. It asks twice, so only an input
/// that remembers its end will do.
fn ready<R: BufRead>(input: &mut bu_io::ToEnd<R>) -> io::Result<&[u8]> {
    loop {
        match input.fill_buf() {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
            Ok(_) => break,
        }
    }
    input.fill_buf()
}

fn run(p: bu_opt::Parsed, rest: Result<(), OsString>) -> io::Result<u8> {
    let mut mode = None;
    let mut names = Names {
        later: Later::default(),
        prefix: p
            .operands
            .get(1)
            .map_or_else(|| "x".into(), |x| x.to_os_string()),
        extra: OsString::new(),
        alphabet: b"abcdefghijklmnopqrstuvwxyz",
        digits: vec![],
        grow: true,
        exhausted: false,
        filter: None,
        verbose: false,
        original: None,
        unreported: None,
    };
    let mut width = None;
    let mut from = None;
    let mut sep = None;
    let mut elide = false;
    let mut flush = false;
    for o in p.options {
        let s = o.value.and_then(|v| v.to_str()).unwrap_or("");
        if mode.is_some() && matches!(o.name, "lines" | "bytes" | "line-bytes" | "number") {
            return Err(misuse("cannot split in more than one way".into()));
        }
        let choice = match o.name {
            "lines" => Some(Mode::Lines(positive(s, "number of lines")?)),
            "bytes" => Some(Mode::Bytes(size(s, "number of bytes")?)),
            // The reference calls these lines, too.
            "line-bytes" => Some(Mode::Pack(size(s, "number of lines")?)),
            "number" => Some(Mode::Chunks(Chunks::parse(s)?)),
            _ => None,
        };
        if let Some(choice) = choice {
            mode = Some(choice);
            continue;
        }
        match o.name {
            "verbose" => names.verbose = true,
            "filter" => names.filter = o.value.map(OsString::from),
            "additional-suffix" => {
                let value = o.value.unwrap();
                if value.as_encoded_bytes().contains(&b'/') {
                    let value = bu_quote::locale(value);
                    return Err(misuse(format!(
                        "invalid suffix {value}, contains directory separator"
                    )));
                }
                names.extra = value.into()
            }
            "suffix-length" => {
                let n = after_blanks(s).parse::<usize>().map_err(|e| {
                    let large = matches!(e.kind(), std::num::IntErrorKind::PosOverflow)
                        || s.strip_prefix('-').is_some_and(|s| count(s).is_some());
                    let reason = if large {
                        ": Value too large for defined data type"
                    } else {
                        ""
                    };
                    let s = bu_quote::locale(s);
                    io::Error::other(format!("invalid suffix length: {s}{reason}"))
                })?;
                // Zero asks for a length that is enough, as without this option.
                width = Some(n).filter(|&n| n != 0)
            }
            "decimal" | "numeric-suffixes" | "hexadecimal" | "hex-suffixes" => {
                names.alphabet = if o.name.starts_with("hex") {
                    b"0123456789abcdef"
                } else {
                    b"0123456789"
                };
                if o.value.is_some() {
                    from = o.value.filter(|v| !v.is_empty())
                }
                let digits: &[u8] = names.alphabet;
                if let Some(v) =
                    from.filter(|v| !v.as_encoded_bytes().iter().all(|b| digits.contains(b)))
                {
                    let kind = if o.name.starts_with("hex") {
                        "hexadecimal"
                    } else {
                        "numerical"
                    };
                    let v = bu_quote::locale(v);
                    return Err(misuse(format!(
                        "{v}: invalid start value for {kind} suffix"
                    )));
                }
            }
            "separator" => {
                let value = o.value.unwrap();
                let new = match value.as_encoded_bytes() {
                    [] => return Err(io::Error::other("empty record separator")),
                    b"\\0" => 0,
                    [b] => *b,
                    _ => {
                        let value = bu_quote::locale(value);
                        return Err(io::Error::other(format!(
                            "multi-character separator {value}"
                        )));
                    }
                };
                if sep.replace(new).is_some_and(|old| old != new) {
                    let text = "multiple separator characters specified";
                    return Err(io::Error::other(text));
                }
            }
            "elide-empty-files" => elide = true,
            "unbuffered" => flush = true,
            _ => {}
        }
    }
    rest.map_err(|e| misuse(e.to_string_lossy().into_owned()))?;
    let sep = sep.unwrap_or(b'\n');
    if let Some(extra) = p.operands.get(2) {
        let extra = bu_quote::locale(extra);
        return Err(misuse(format!("extra operand {extra}")));
    }
    let mode = mode.unwrap_or(Mode::Lines(1000));
    let chunks = match &mode {
        Mode::Chunks(chunks) => Some(chunks),
        _ => None,
    };
    if chunks.is_some_and(|c| c.pick.is_some()) && names.filter.is_some() {
        return Err(misuse(
            "--filter does not process a chunk extracted to stdout".into(),
        ));
    }
    let base = names.alphabet.len();
    let from_digits = from.map_or(&[][..], OsStr::as_encoded_bytes);
    let zeros = from_digits.iter().take_while(|&&b| b == b'0').count();
    let from_digits = &from_digits[zeros..];
    let start = from_digits.iter().fold(0usize, |n, b| {
        let digit = names.alphabet.iter().position(|c| c == b).unwrap_or(0);
        n.saturating_mul(base).saturating_add(digit)
    });
    let max = start.saturating_add(chunks.map_or(0, |c| c.n - 1));
    let minimum = max.checked_ilog(base).unwrap_or(0) as usize + 1;
    let minimum = minimum.max(from_digits.len());
    let width_value = width.unwrap_or(if chunks.is_some() { minimum.max(2) } else { 2 });
    if width_value < minimum && chunks.is_some() && width_value >= from_digits.len() {
        return Err(io::Error::other(format!(
            "the suffix length needs to be at least {minimum}"
        )));
    }
    if width_value < minimum {
        return Err(misuse(
            "numerical suffix start value is too large for the suffix length".into(),
        ));
    }
    // No system has names this long, and the reference fails to open them.
    if width_value > 4096 {
        return Err(io::Error::other("File name too long"));
    }
    names.grow = width.is_none() && from.is_none() && chunks.is_none();
    names.digits = vec![0; width_value];
    for (d, b) in names.digits.iter_mut().rev().zip(from_digits.iter().rev()) {
        *d = names.alphabet.iter().position(|c| c == b).unwrap_or(0);
    }
    let input: Box<dyn BufRead> = match p.operands.first() {
        Some(&path) if path != "-" => {
            let file = File::open(path).map_err(|e| {
                io::Error::other(format!(
                    "cannot open {} for reading: {}",
                    bu_quote::diagnostic(path),
                    bu_diag::file_error(&e)
                ))
            })?;
            let meta = file.metadata()?;
            if meta.is_dir() && chunks.is_some_and(|c| c.kind != 'r') {
                let name = bu_diag::input_name(path);
                return Err(bu_diag::labeled(
                    format!("{name}: cannot determine file size"),
                    io::ErrorKind::IsADirectory.into(),
                ));
            }
            names.original = Some((meta, 0));
            Box::new(BufReader::with_capacity(4 * bu_io::PIECE, file))
        }
        _ => {
            let input = bu_io::stdin().map_err(|e| bu_diag::labeled("-", e))?;
            // Redirection can start partway through a regular file, which no piece may replace.
            let mut file = File::from(io::stdin().as_fd().try_clone_to_owned()?);
            let meta = file.metadata()?;
            if meta.is_file() {
                names.original = Some((meta, file.stream_position()?));
            }
            input
        }
    };
    let name = p
        .operands
        .first()
        .map_or("-".into(), |path| bu_diag::input_name(path));
    let mut input = bu_io::ToEnd::new(bu_diag::Labeled::new(name, input));
    if let Some(c) = chunks {
        c.write(&mut input, &mut names, sep, elide, flush)?;
    } else {
        let mut pending = Vec::new();
        while !pending.is_empty() || !input.fill_buf()?.is_empty() {
            names.piece(|out| {
                match mode {
                    Mode::Bytes(n) => {
                        let mut left = n;
                        while left > 0 {
                            let ready = ready(&mut input)?;
                            let count = ready.len().min(left);
                            if count == 0 {
                                break;
                            }
                            out.write_all(&ready[..count])?;
                            input.consume(count);
                            left -= count;
                        }
                    }
                    Mode::Lines(n) => {
                        let mut left = n;
                        while left > 0 {
                            let ready = ready(&mut input)?;
                            if ready.is_empty() {
                                break;
                            }
                            let count = match bu_bytes::nth_byte(ready, sep, left) {
                                Ok(last) => {
                                    left = 0;
                                    last + 1
                                }
                                Err(lines) => {
                                    left -= lines;
                                    ready.len()
                                }
                            };
                            out.write_all(&ready[..count])?;
                            input.consume(count);
                        }
                    }
                    Mode::Pack(n) => {
                        let mut left = n;
                        while left > 0 {
                            if pending.is_empty() {
                                // All whole lines that are ready and have room go at once.
                                let ready = ready(&mut input)?;
                                let room = &ready[..ready.len().min(left)];
                                if let Ok(last) = bu_bytes::nth_last_byte(room, sep, 1) {
                                    out.write_all(&room[..=last])?;
                                    input.consume(last + 1);
                                    left -= last + 1;
                                    continue;
                                }
                                let mut line = input.by_ref().take(n as u64);
                                if bu_io::read_until(&mut line, sep, &mut pending)? == 0 {
                                    break;
                                }
                            }
                            // At the boundary an unterminated fragment may still
                            // continue. Start it in a fresh piece.
                            if pending.len() > left
                                || (left < n
                                    && pending.len() == left
                                    && pending.last() != Some(&sep))
                            {
                                break;
                            }
                            out.write_all(&pending)?;
                            left -= pending.len();
                            pending.clear()
                        }
                    }
                    Mode::Chunks(_) => unreachable!(),
                }
                Ok(())
            })?
        }
    }
    names.later.send()?;
    names.unreported.map_or(Ok(0), Err)
}
