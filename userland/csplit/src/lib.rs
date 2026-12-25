#![forbid(unsafe_code)]
use bu_diag::Diagnostics;
use bu_opt::{Arg, Spec};
use bu_regex::{Options, Regex};
use bu_sys::ScratchFile;
use std::{
    collections::VecDeque,
    fs::{File, Metadata},
    io::{BufRead, BufWriter},
};
use std::{
    ffi::{OsStr, OsString},
    io::{self, Write},
    os::{
        fd::AsFd,
        unix::{ffi::OsStrExt, fs::MetadataExt},
    },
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

/// The number that `bytes` stand for. Blanks and a plus sign can come before it.
fn number<T: std::str::FromStr>(bytes: &[u8]) -> Option<T> {
    std::str::from_utf8(bytes.trim_ascii_start())
        .ok()?
        .parse()
        .ok()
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
                let word = word.to_string_lossy();
                format!("{word}: closing delimiter '{}' missing", *mark as char)
            })?;
            let offset = match &rest[end + 1..] {
                [] => 0,
                s => number(s).ok_or_else(|| {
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
                    "{}: invalid regular expression: {}",
                    bu_quote::locale(word),
                    e.regcomp(&rest[..end])
                )
            })?;
            Cut::Match(Box::new(re), offset)
        } else {
            let n = number(bytes).ok_or_else(error)?;
            if n == 0 {
                let word = word.to_string_lossy();
                return Err(format!("{word}: line number must be greater than zero"));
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
                // The quotation marks leave out the brace, as the reference's do.
                Some(number(inner).ok_or_else(|| {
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
    fn parse(mut bytes: &[u8]) -> Result<Self, String> {
        let mut before = Vec::new();
        let mut after = Vec::new();
        let mut conversion = None;
        while let Some((&byte, rest)) = bytes.split_first() {
            bytes = rest;
            if byte == b'%' && !rest.starts_with(b"%") {
                if conversion.is_some() {
                    return Err("too many % conversion specifications in suffix".into());
                }
                let is_flag = |b: &&u8| matches!(b, b'#' | b'0' | b'-' | b'\'');
                let flags = rest.iter().take_while(is_flag).count();
                let digits = rest[flags..].iter();
                let n = flags
                    + digits
                        .take_while(|b| matches!(b, b'0'..=b'9' | b'.'))
                        .count();
                let Some((&kind, tail)) = rest[n..].split_first() else {
                    return Err("missing conversion specifier in suffix".into());
                };
                let sharp = match kind {
                    b'd' | b'i' | b'u' => b'#',
                    b'o' | b'x' | b'X' => b'\'',
                    _ => {
                        let kind = if matches!(kind, b' '..=b'~') {
                            (kind as char).to_string()
                        } else {
                            format!("\\{kind:03o}")
                        };
                        return Err(format!("invalid conversion specifier in suffix: {kind}"));
                    }
                };
                // These bytes are all ASCII. No locale here groups digits, so ' does nothing.
                let spec = String::from_utf8_lossy(&rest[..=n]);
                if rest[..flags].contains(&sharp) {
                    return Err(format!(
                        "invalid flags in conversion specification: %{spec}"
                    ));
                }
                let spec = format!("%{}", spec.replace('\'', ""));
                bu_fmt::number(&spec, "0").ok_or("invalid suffix format")?;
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
        Ok(Self {
            before,
            conversion: conversion.ok_or("missing % conversion specification in suffix")?,
            after,
        })
    }
}

/// The number of digits in a name, or what is wrong with the one asked for.
fn width(word: &OsStr) -> Result<usize, String> {
    // Longer names than this are too long for every file system.
    const LONGEST: usize = 4096;
    let bytes = word.as_bytes().trim_ascii_start();
    let digits = bytes.strip_prefix(b"-").unwrap_or(bytes);
    let digits = digits.strip_prefix(b"+").unwrap_or(digits);
    let word = bu_quote::locale(word);
    if digits.is_empty() || !digits.iter().all(u8::is_ascii_digit) {
        return Err(format!("invalid number: {word}"));
    }
    match number::<i32>(bytes) {
        Some(n) if n >= 0 => Ok(LONGEST.min(n as usize)),
        _ => Err(format!(
            "invalid number: {word}: Value too large for defined data type"
        )),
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
    /// The input, if it is a file, which no piece may replace.
    input: Option<Metadata>,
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
            input: self.input.as_ref(),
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
    input: Option<&'a Metadata>,
}
impl Piece<'_> {
    fn open(&mut self) -> io::Result<&mut BufWriter<File>> {
        let named = |e| bu_diag::labeled(bu_diag::input_name(&self.path), e);
        let there = std::fs::metadata(&self.path);
        let same = |m: &Metadata| {
            there.is_ok_and(|there| (there.dev(), there.ino()) == (m.dev(), m.ino()))
        };
        if self.input.is_some_and(same) {
            let name = bu_quote::diagnostic(&self.path);
            return Err(io::Error::other(format!(
                "{name} would overwrite input; aborting"
            )));
        }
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

    let (file, words) = match parsed.operands.as_slice() {
        [] => return diag.usage("missing operand", 1),
        [file] => {
            let file = bu_quote::locale(file);
            return diag.usage(format_args!("missing operand after {file}"), 1);
        }
        [file, words @ ..] => (file, words),
    };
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
        input: None,
    };
    for o in parsed.options {
        match o.name {
            "prefix" => files.prefix = o.value.unwrap(),
            "suffix-format" => {
                files.suffix = match Suffix::parse(o.value.unwrap().as_bytes()) {
                    Ok(suffix) => Some(suffix),
                    Err(e) => return diag.error(e, 1),
                }
            }
            "digits" => {
                files.digits = match width(o.value.unwrap()) {
                    Ok(n) => n,
                    Err(e) => return diag.error(e, 1),
                }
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
    let opened = if *file == "-" {
        let input = io::stdin().as_fd().try_clone_to_owned();
        input.and_then(|input| File::from(input).metadata())
    } else {
        std::fs::metadata(file)
    };
    files.input = opened.ok().filter(Metadata::is_file);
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
