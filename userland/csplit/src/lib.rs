#![forbid(unsafe_code)]
use bu_diag::Diagnostics;
use bu_opt::{Arg, Spec};
use bu_regex::{Options, Regex};
use bu_sys::ScratchFile;
use std::{
    collections::VecDeque,
    fs::File,
    io::{BufRead, BufWriter},
};
use std::{
    ffi::{OsStr, OsString},
    io::{self, Write},
    os::unix::ffi::OsStrExt,
    process::ExitCode,
};

const HELP: &str = "Usage: csplit [OPTION]... FILE PATTERN...
Write consecutive pieces of FILE (or - for stdin) and print their byte counts.
A line number starts the next piece there. /BRE/ cuts before a matching
line and %BRE% discards the preceding piece. Append a signed line offset
to either expression. Follow a pattern with {N} or {*} to repeat it.
  -f, --prefix TEXT        Start output names with TEXT (default xx)
  -b, --suffix-format FMT   Use one integer conversion instead of -n
  -n, --digits N           Pad sequence numbers to N digits (default 2)
  -z, --elide-empty-files  Omit empty pieces and reuse their numbers
  -s, -q, --quiet, --silent  Omit byte counts
  -k, --keep-files         Leave pieces in place after an error
      --suppress-matched   Discard each boundary line
      --help, --version    Show usage or release
";

enum Cut {
    Line(usize),
    Match(Box<Regex>, isize),
}
struct Pattern<'a> {
    word: &'a OsStr,
    cut: Cut,
    discard: bool,
    repeats: Option<usize>,
}

/// The patterns, or what is wrong with the first faulty one. `warn` gets what
/// is only doubtful.
fn patterns<'a>(
    words: &[&'a OsStr],
    mut warn: impl FnMut(String),
) -> Result<Vec<Pattern<'a>>, String> {
    let mut words = words.iter().copied().peekable();
    let mut result = Vec::new();
    let mut last = 0;
    while let Some(word) = words.next() {
        let bytes = word.as_bytes();
        let error = || format!("{}: invalid pattern", bu_quote::locale(word));
        let cut = if let [mark @ (b'/' | b'%'), rest @ ..] = bytes {
            let end = rest.iter().rposition(|c| c == mark).ok_or_else(|| {
                let name = bu_diag::input_name(word);
                format!("{name}: closing delimiter '{}' missing", *mark as char)
            })?;
            let offset = match &rest[end + 1..] {
                [] => 0,
                s => std::str::from_utf8(s)
                    .ok()
                    .and_then(|s| s.parse().ok())
                    .ok_or_else(|| {
                        let word = bu_quote::locale(word);
                        format!("{word}: integer expected after delimiter")
                    })?,
            };
            let re = Regex::new_bytes(
                &rest[..end],
                Options {
                    extended: false,
                    ..Options::default()
                },
            )
            .map_err(|e| {
                format!(
                    "{}: invalid regular expression: {e}",
                    bu_quote::locale(word)
                )
            })?;
            Cut::Match(Box::new(re), offset)
        } else {
            let n = word
                .to_str()
                .and_then(|s| s.parse().ok())
                .ok_or_else(error)?;
            if n == 0 {
                return Err("0: line number must be greater than zero".into());
            }
            let line = bu_quote::locale(word);
            if n < last {
                return Err(format!(
                    "line number {line} is smaller than preceding line number, {last}"
                ));
            }
            if n == last {
                warn(format!(
                    "line number {line} is the same as preceding line number"
                ));
            }
            last = n;
            Cut::Line(n)
        };
        let mut repeats = Some(0);
        if let Some(count) = words.next_if(|w| w.as_bytes().starts_with(b"{")) {
            let Some(inner) = count.as_bytes()[1..].strip_suffix(b"}") else {
                let count = bu_quote::locale(count);
                return Err(format!("{count}: '}}' is required in repeat count"));
            };
            repeats = if inner == b"*" {
                None
            } else {
                let number = std::str::from_utf8(inner).ok().and_then(|s| s.parse().ok());
                // The quotation marks leave out the brace, as the reference's do.
                Some(number.ok_or_else(|| {
                    let start =
                        bu_quote::locale(OsStr::from_bytes(&count.as_bytes()[..count.len() - 1]));
                    format!("{start}}}: integer required between '{{' and '}}'")
                })?)
            };
        }
        result.push(Pattern {
            word,
            cut,
            discard: bytes[0] == b'%',
            repeats,
        });
    }
    Ok(result)
}

struct Suffix {
    before: Vec<u8>,
    conversion: String,
    after: Vec<u8>,
}

impl Suffix {
    fn parse(mut bytes: &[u8]) -> Option<Self> {
        let mut before = Vec::new();
        let mut after = Vec::new();
        let mut conversion = None;
        while let Some((&byte, rest)) = bytes.split_first() {
            bytes = rest;
            if byte == b'%' && !rest.starts_with(b"%") {
                if conversion.is_some() {
                    return None;
                }
                let n = rest
                    .iter()
                    .take_while(|&&b| matches!(b, b'#' | b'0'..=b'9' | b'.' | b'-'))
                    .count();
                let (&kind, tail) = rest[n..].split_first()?;
                if !b"diuoxX".contains(&kind) {
                    return None;
                }
                let spec = format!("%{}{}", std::str::from_utf8(&rest[..n]).ok()?, kind as char);
                bu_fmt::number(&spec, "0")?;
                conversion = Some(spec);
                bytes = tail;
            } else {
                if byte == b'%' {
                    bytes = &rest[1..];
                }
                if conversion.is_some() {
                    after.push(byte)
                } else {
                    before.push(byte)
                }
            }
        }
        Some(Self {
            before,
            conversion: conversion?,
            after,
        })
    }
}

struct Outputs<'a> {
    suffix: Option<Suffix>,
    prefix: &'a OsStr,
    digits: usize,
    elide: bool,
    quiet: bool,
    suppress: bool,
    created: usize,
    /// Those to remove after an error or a signal.
    pieces: Vec<ScratchFile>,
    keep: bool,
}
impl Outputs<'_> {
    fn path(&self, i: usize) -> OsString {
        let mut path = self.prefix.to_owned();
        if let Some(fmt) = &self.suffix {
            path.push(OsStr::from_bytes(&fmt.before));
            path.push(
                bu_fmt::number(&fmt.conversion, &i.to_string()).expect("validated integer format"),
            );
            path.push(OsStr::from_bytes(&fmt.after));
        } else {
            path.push(format!("{i:0width$}", width = self.digits));
        }
        path
    }
    fn piece(
        &mut self,
        discard: bool,
        action: impl FnOnce(&mut dyn Write) -> io::Result<()>,
        counts: &mut impl Write,
    ) -> io::Result<()> {
        if discard {
            return action(&mut io::sink());
        }
        let mut piece = Piece {
            path: self.path(self.created),
            file: None,
            written: 0,
            keep: self.keep,
            pieces: &mut self.pieces,
        };
        // With -z a file is made for the first byte, so a number that stays
        // unused touches nothing that is there.
        if !self.elide {
            piece.open()?;
        }
        let result = action(&mut piece);
        piece.flush()?;
        let len = piece.written;
        if piece.file.take().is_none() {
            return result;
        }
        self.created += 1;
        if let Some(piece) = self.pieces.last() {
            piece.settle()?;
        }
        if !self.quiet {
            writeln!(counts, "{len}")?;
        }
        result
    }
}

/// One output file, which `open` or the first byte makes.
struct Piece<'a> {
    path: OsString,
    file: Option<BufWriter<File>>,
    written: u64,
    keep: bool,
    pieces: &'a mut Vec<ScratchFile>,
}
impl Piece<'_> {
    fn open(&mut self) -> io::Result<&mut BufWriter<File>> {
        let named = |e| bu_diag::labeled(bu_diag::input_name(&self.path), e);
        let file = if self.keep {
            File::create(&self.path).map_err(named)?
        } else {
            let opened = ScratchFile::overwrite(self.path.clone().into());
            let (piece, file) = opened.map_err(named)?;
            self.pieces.push(piece);
            file
        };
        Ok(self.file.insert(BufWriter::new(file)))
    }
}
impl Write for Piece<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if bytes.is_empty() {
            return Ok(0);
        }
        let n = match &mut self.file {
            Some(file) => file.write(bytes)?,
            None => self.open()?.write(bytes)?,
        };
        self.written += n as u64;
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.file.as_mut().map_or(Ok(()), |file| file.flush())
    }
}

// Retain only the lookbehind required by a negative offset. The next
// search may start beyond the first line still waiting to be written.
struct Input {
    reader: bu_diag::Labeled<Box<dyn BufRead>>,
    pending: VecDeque<Vec<u8>>,
    first: usize,
    search: usize,
}
impl Input {
    fn load(&mut self, index: usize) -> io::Result<bool> {
        while self.first + self.pending.len() <= index {
            let mut line = Vec::new();
            if self.reader.read_until(b'\n', &mut line)? == 0 {
                return Ok(false);
            }
            self.pending.push_back(line);
        }
        Ok(true)
    }
    fn emit(&mut self, out: &mut dyn Write) -> io::Result<bool> {
        if !self.load(self.first)? {
            return Ok(false);
        }
        out.write_all(&self.pending.pop_front().unwrap())?;
        self.first += 1;
        Ok(true)
    }
    fn rest(&mut self, out: &mut dyn Write) -> io::Result<()> {
        while let Some(line) = self.pending.pop_front() {
            out.write_all(&line)?;
        }
        io::copy(&mut self.reader, out)?;
        Ok(())
    }
    fn cut(
        &mut self,
        p: &Pattern<'_>,
        rep: usize,
        suppress: bool,
        out: &mut dyn Write,
    ) -> io::Result<bool> {
        let failure = |reason: &str| {
            let mut msg = format!("{}: {reason}", bu_quote::locale(p.word));
            if rep != 0 {
                msg.push_str(&format!(" on repetition {rep}"));
            }
            io::Error::other(msg)
        };
        let range = || failure("line number out of range");
        let boundary = match &p.cut {
            Cut::Line(n) => n.checked_mul(rep + 1).ok_or_else(range)?,
            Cut::Match(re, offset) => {
                let mut index = self.search.max(self.first);
                let behind = (*offset).min(0).unsigned_abs();
                loop {
                    while self.first < index.saturating_sub(behind) {
                        if !self.emit(out)? {
                            break;
                        }
                    }
                    if !self.load(index)? {
                        self.rest(out)?;
                        if p.repeats.is_none() {
                            return Ok(false);
                        }
                        return Err(failure("match not found"));
                    }
                    let line = &self.pending[index - self.first];
                    if re
                        .is_match_bytes(line.strip_suffix(b"\n").unwrap_or(line))
                        .map_err(io::Error::other)?
                    {
                        self.search = index + 1;
                        break index.checked_add_signed(*offset).ok_or_else(range)?;
                    }
                    index += 1;
                }
            }
        };
        // A line that is behind already gives an empty piece.
        if boundary < self.first && matches!(p.cut, Cut::Match(..)) {
            return Err(range());
        }
        while self.first < boundary {
            if !self.emit(out)? {
                return Err(range());
            }
        }
        // After an expression, the reference also wants a line behind those
        // that the expression has seen.
        let seen = self.search > 1;
        if matches!(p.cut, Cut::Line(_))
            && (!self.load(boundary)? || seen && !self.load(self.search)?)
        {
            return Err(range());
        }
        if suppress {
            self.emit(&mut io::sink())?;
        }
        // Numeric cuts leave the boundary unexamined.
        if matches!(p.cut, Cut::Match(..)) {
            self.search = self.search.max(boundary + 1);
        }
        Ok(true)
    }
}

const OPTIONS: &[Spec] = &[
    Spec::new("prefix", Some('f'), Arg::Required),
    Spec::new("suffix-format", Some('b'), Arg::Required),
    Spec::new("digits", Some('n'), Arg::Required),
    Spec::new("quiet", Some('q'), Arg::Flag),
    Spec::new("silent", Some('s'), Arg::Flag),
    Spec::new("elide-empty-files", Some('z'), Arg::Flag),
    Spec::new("keep-files", Some('k'), Arg::Flag),
    Spec::new("suppress-matched", None, Arg::Flag),
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", None, Arg::Flag),
];
pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    let diag = Diagnostics("csplit");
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

    let [file, words @ ..] = parsed.operands.as_slice() else {
        return diag.usage("missing operand", 1);
    };
    if words.is_empty() {
        return diag.usage("missing pattern operand", 1);
    }
    let mut files = Outputs {
        prefix: OsStr::new("xx"),
        suffix: None,
        digits: 2,
        elide: false,
        quiet: false,
        suppress: false,
        created: 0,
        pieces: Vec::new(),
        keep: false,
    };
    for o in parsed.options {
        match o.name {
            "prefix" => files.prefix = o.value.unwrap(),
            "suffix-format" => {
                let Some(fmt) = Suffix::parse(o.value.unwrap().as_bytes()) else {
                    return diag.error("invalid suffix format", 1);
                };
                files.suffix = Some(fmt);
            }
            "digits" => {
                let Some(n) = o
                    .value
                    .and_then(OsStr::to_str)
                    .and_then(|s| s.parse().ok())
                    .filter(|n: &usize| *n <= 255)
                else {
                    return diag.error("invalid number of digits", 1);
                };
                files.digits = n;
            }
            "quiet" | "silent" => files.quiet = true,
            "keep-files" => files.keep = true,
            "elide-empty-files" => files.elide = true,
            "suppress-matched" => files.suppress = true,
            _ => unreachable!(),
        }
    }
    let warn = |text| {
        diag.error(format_args!("warning: {text}"), 0);
    };

    let cuts = match patterns(words, warn) {
        Ok(p) => p,
        Err(e) => return diag.error(e, 1),
    };
    let reader = match bu_io::input(file) {
        Ok(r) => r,
        Err(e) if *file == "-" => return diag.error(bu_diag::labeled("read error", e), 1),
        Err(e) => {
            let name = bu_quote::diagnostic(file);
            return diag.error(
                bu_diag::labeled(format!("cannot open {name} for reading"), e),
                1,
            );
        }
    };
    let mut input = Input {
        reader: bu_diag::Labeled::new("read error", reader),
        pending: VecDeque::new(),
        first: 1,
        search: 1,
    };
    let result = bu_diag::stdout(|counts| {
        for pattern in cuts {
            for rep in 0..=pattern.repeats.unwrap_or(usize::MAX) {
                let mut more = true;
                let suppress = files.suppress;
                files.piece(
                    pattern.discard,
                    |out| {
                        more = input.cut(&pattern, rep, suppress, out)?;
                        Ok(())
                    },
                    counts,
                )?;
                if !more {
                    return Ok(());
                }
            }
        }
        files.piece(false, |out| input.rest(out), counts)
    });
    if let Err(e) = result {
        // This removes the pieces.
        drop(files);
        return diag.error(e, 1);
    }
    for piece in files.pieces.into_iter().rev() {
        if let Err(e) = piece.keep() {
            return diag.error(e, 1);
        }
    }
    ExitCode::SUCCESS
}
