#![forbid(unsafe_code)]
use bu_locale::{
    charset::{self, Decoder, Encoder, Error},
    extra,
};
use bu_opt::{Arg, Spec};
use bu_sys::{Signal, SignalSet};
pub use locale::translit::transliterate;
use locale::translit::Translit;
use std::{
    cmp::Ordering,
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, BufRead, Read, Write},
    os::{
        fd::AsFd,
        unix::{ffi::OsStrExt, fs::MetadataExt},
    },
    process::ExitCode,
    rc::Rc,
};

mod bulk;
#[cfg(test)]
mod tests;

const OPTIONS: &[Spec] = &[
    Spec::new("from-code", Some('f'), Arg::Required),
    Spec::new("to-code", Some('t'), Arg::Required),
    Spec::new("list", Some('l'), Arg::Flag),
    Spec::short_only("discard", 'c'),
    Spec::new("output", Some('o'), Arg::Required),
    Spec::new("silent", Some('s'), Arg::Flag),
    Spec::new("verbose", None, Arg::Flag),
    Spec::new("help", Some('?'), Arg::Flag),
    Spec::new("usage", None, Arg::Flag),
    Spec::new("version", Some('V'), Arg::Flag),
];
const USAGE: &str = "Usage: iconv [-cs] [-f FROM] [-t TO] [-o OUTPUT] [FILE ...]\n";
const HELP: &str = "Usage: iconv [-cs] [-f FROM] [-t TO] [-o OUTPUT] [FILE ...]
Convert each FILE, or standard input for a dash or no operands.
  -f, --from-code=FROM    read this encoding
  -t, --to-code=TO        write this encoding, optionally with //IGNORE or //TRANSLIT
  -c                      drop invalid and unrepresentable characters
  -o, --output=OUTPUT     write to OUTPUT instead of standard output
  -l, --list              show supported character sets
  -s, --silent            accepted for compatibility
      --verbose           identify each input on standard error
  -?, --help              describe the options
      --usage             show the synopsis
  -V, --version           print the release
";

/// How the bytes of one file ended.
#[derive(Debug)]
enum End {
    Whole,
    /// Inside a character.
    Short,
    /// Bytes or characters were passed over, which //IGNORE reports here.
    Skipped(u64),
}

struct Converter {
    from: Decoder,
    to: Encoder,
    /// For most sets, what converts the plain parts of a text.
    bulk: Option<bulk::Bulk>,
    detect: bool,
    mark: bool,
    discard: bool,
    ignore: bool,
    /// What stands for a character that the set lacks, with //TRANSLIT.
    translit: Option<Rc<Translit>>,
    discarded: bool,
}
impl Converter {
    fn new(from: &str, to: &str) -> Option<Self> {
        let (from, _) = split(from);
        let (name, modes) = split(to);
        let has = |mode: &str| {
            let mut modes = modes.split([',', '/']);
            modes.any(|m| m.eq_ignore_ascii_case(mode))
        };
        let from_set = Decoder::new(extra::parse(from)?);
        let to = Encoder::new(extra::parse(name)?);
        let translit = has("TRANSLIT").then(|| Rc::new(locale::replacements()));
        Some(Self {
            bulk: bulk::Bulk::new(&from_set, &to, translit.as_ref()),
            from: from_set,
            to,
            detect: charset::has_mark(from),
            mark: charset::has_mark(name),
            discard: false,
            ignore: has("IGNORE"),
            translit,
            discarded: false,
        })
    }

    /// Convert one file. The state of the sets with shifts goes on from file
    /// to file, as it does in the reference.
    fn convert(&mut self, input: impl Read, out: &mut (impl Write + ?Sized)) -> io::Result<End> {
        let mut text = Vec::new();
        let result = self.run(input, out, &mut text);
        if result.is_err() {
            self.to.finish(&mut text);
        }
        out.write_all(&text)?;
        result
    }

    fn run(
        &mut self,
        mut input: impl Read,
        out: &mut (impl Write + ?Sized),
        text: &mut Vec<u8>,
    ) -> io::Result<End> {
        let mut buf = vec![0; 1 << 16];
        let mut left = 0;
        let mut pos = 0u64;
        let (mut skipped, mut replaced) = (false, false);
        loop {
            let count = input.read(&mut buf[left..])?;
            let end = left + count;
            let mut bytes = &buf[..end];
            if pos == 0 && self.detect && bytes.len() >= self.from.charset.unit_size() {
                // A file without a mark has the order of the one before it.
                if let Some((order, width)) = self.from.charset.by_mark(bytes) {
                    self.from.charset = order;
                    self.bulk = bulk::Bulk::new(&self.from, &self.to, self.translit.as_ref());
                    bytes = &bytes[width..];
                    pos += width as u64;
                }
            }
            while !bytes.is_empty() {
                if let Some(bulk) = self.bulk.as_mut().filter(|_| !self.mark) {
                    let mut seen = bulk::Seen::default();
                    let done = bulk.run(bytes, text, self.discard || self.ignore, &mut seen);
                    match self.discard {
                        true => self.discarded |= seen.dropped,
                        false => skipped |= seen.dropped,
                    }
                    replaced |= seen.replaced;
                    bytes = &bytes[done..];
                    pos += done as u64;
                    if bytes.is_empty() {
                        break;
                    }
                }
                let mut width;
                let looks_ahead = self.translit.is_some() || self.from.looks_ahead();
                let before = looks_ahead.then(|| self.from.clone());
                let taken = match self.from.next(bytes) {
                    Ok((Some(c), length))
                        if length == bytes.len() && count > 0 && self.from.goes_on(c) =>
                    {
                        self.from = before.unwrap_or_else(|| self.from.clone());
                        break;
                    }
                    Ok((Some(c), length)) => {
                        width = length;
                        if self.mark {
                            self.to.push('\u{feff}', text);
                            self.mark = false;
                        }
                        if self.to.push(c, text) || is_tag(c) {
                            true
                        } else if let Some(translit) = &self.translit {
                            let (chars, ended) = ahead(&self.from, c, &bytes[length..]);
                            // What comes next can change this. Nothing else waits
                            // for it, as it can be the answer to the output.
                            if count > 0 && ended && translit.goes_on(&chars) {
                                self.from = before.unwrap_or_else(|| self.from.clone());
                                break;
                            }
                            match translit.replace(&chars, &mut self.to, text) {
                                Some(used) => {
                                    replaced = true;
                                    let mut more = used - 1;
                                    while more > 0 {
                                        let next = self.from.next(&bytes[width..]);
                                        let (c, length) = next.unwrap_or_default();
                                        width += length;
                                        more -= usize::from(c.is_some() || length == 0);
                                    }
                                    true
                                }
                                None => false,
                            }
                        } else {
                            false
                        }
                    }
                    Ok((None, length)) => {
                        width = length;
                        true
                    }
                    Err(Error::Short) if count > 0 => break,
                    Err(Error::Short) => return Ok(End::Short),
                    Err(Error::Invalid(length)) => {
                        width = length;
                        false
                    }
                };
                if !taken {
                    if self.discard {
                        self.discarded = true;
                    } else if self.ignore {
                        skipped = true;
                    } else {
                        return Err(illegal(pos));
                    }
                }
                bytes = &bytes[width..];
                pos += width as u64;
            }
            out.write_all(text)?;
            text.clear();
            if count == 0 {
                // The reference does not say where it passed over something if
                // it replaced something too.
                self.discarded |= skipped;
                return Ok(match skipped && !replaced {
                    true => End::Skipped(pos),
                    false => End::Whole,
                });
            }
            left = bytes.len();
            buf.copy_within(end - left..end, 0);
        }
    }
}

/// The most characters that one replacement stands for.
const AHEAD: usize = 8;

/// A character and those after it, and whether the bytes ended before AHEAD.
fn ahead(from: &Decoder, first: char, mut rest: &[u8]) -> (Vec<char>, bool) {
    let mut from = from.clone();
    let mut chars = vec![first];
    while chars.len() < AHEAD {
        match from.next(rest) {
            Ok((c, length)) => {
                chars.extend(c);
                rest = &rest[length..];
            }
            Err(e) => return (chars, e == Error::Short),
        }
    }
    (chars, false)
}

/// The tags of Unicode change nothing that is seen, so a set that lacks them
/// loses nothing.
fn is_tag(c: char) -> bool {
    matches!(c, '\u{e0000}'..='\u{e007f}')
}

/// The order of -l: by bytes, but by its value for a number that does not start with a zero,
/// and zeros alone after those with more digits, as in strverscmp(3).
fn by_number(a: &[u8], b: &[u8]) -> Ordering {
    let same = a.iter().zip(b).take_while(|(a, b)| a == b).count();
    let digits = |text: &[u8]| text.iter().take_while(|b| b.is_ascii_digit()).count();
    let start = same
        - a[..same]
            .iter()
            .rev()
            .take_while(|b| b.is_ascii_digit())
            .count();
    let (a, b) = (&a[start..], &b[start..]);
    let (x, y) = (&a[..digits(a)], &b[..digits(b)]);
    let is_zero = |number: &[u8]| number.iter().all(|&b| b == b'0');
    let order = match (x.first(), y.first()) {
        (None, _) | (_, None) => Ordering::Equal,
        (Some(b'0'), _) | (_, Some(b'0')) => is_zero(x).cmp(&is_zero(y)),
        _ => x.len().cmp(&y.len()),
    };
    order.then_with(|| a.cmp(b))
}

/// A name, and what follows two slashes. One slash at the end does nothing.
fn split(code: &str) -> (&str, &str) {
    let whole = || (code.strip_suffix('/').unwrap_or(code), "");
    code.split_once("//").unwrap_or_else(whole)
}
fn finish(to: &mut Encoder, out: &mut (impl Write + ?Sized)) -> io::Result<()> {
    let mut text = Vec::new();
    to.finish(&mut text);
    out.write_all(&text)
}
fn illegal(pos: u64) -> io::Error {
    io::Error::other(format!("illegal input sequence at position {pos}"))
}

/// An input, and the file where it is open already.
type Input<'a> = (&'a OsStr, Option<Box<dyn BufRead>>);

/// The most inputs that are open at a time.
const OPEN: usize = 64;

/// The descriptors to leave free beside them: for a scratch file, the bytes of its name, and
/// an input that is opened in its turn.
const SPARE: usize = 3;

/// The limit of the process, or that of the system (ENFILE).
fn is_crowded(e: &io::Error) -> bool {
    matches!(e.raw_os_error(), Some(bu_sys::errno::EMFILE | 23))
}

/// The output, and whether the whole result has to be there before it changes, because it
/// is one of the inputs too, or because one of them could still turn out not to open. An
/// input that cannot be opened ends this before the output changes, as in the original.
fn output(path: &OsStr, inputs: &mut [Input]) -> io::Result<(File, bool)> {
    // Check the opened file before truncating it. A redirected stdin can
    // refer to the same inode even when no input path was supplied.
    let file = File::options()
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)
        .map_err(|e| bu_diag::labeled("cannot open output file", e))?;
    let dest = file.metadata()?;
    let holds = dest.is_file() && dest.len() > 0;
    let mut wait = false;
    let mut spare = Vec::new();
    // This takes a descriptor for a moment, so it comes before the inputs take theirs.
    let stdin = match inputs.iter().any(|(name, _)| *name == "-") {
        true => {
            let file = File::from(io::stdin().as_fd().try_clone_to_owned()?);
            file.metadata().ok()
        }
        false => None,
    };
    for (at, (name, opened)) in inputs.iter_mut().enumerate() {
        if at == 1 {
            spare.extend((0..SPARE).map_while(|_| file.try_clone().ok()));
        }
        let source = if *name == "-" {
            stdin.clone()
        } else {
            const READ: u32 = 4;
            let source = std::fs::metadata(&*name);
            let source = source.and_then(|source| {
                // A program can fill one pipe before it opens the next, so only the first
                // of them is opened before the ones ahead of it are read.
                if at == 0 || at < OPEN && source.is_file() {
                    *opened = match bu_io::input(&*name) {
                        Err(e) if at > 0 && is_crowded(&e) => None,
                        input => Some(input?),
                    };
                }
                if opened.is_none() {
                    bu_sys::check_access(name.as_bytes(), READ)?;
                    wait |= holds;
                }
                Ok(source)
            });
            Some(source.map_err(|e| no_input(name, e))?)
        };
        if dest.is_file() {
            wait |= source.is_some_and(|now| now.dev() == dest.dev() && now.ino() == dest.ino());
        }
    }
    if holds && !wait {
        file.set_len(0)?;
    }
    Ok((file, wait))
}

fn no_input(name: &OsStr, error: io::Error) -> io::Error {
    let name = bu_diag::option_value(name);
    bu_diag::labeled(format!("cannot open input file `{name}'"), error)
}

/// Write to a scratch file, for an output that is still to be read.
fn aside(run: impl FnOnce(&mut dyn Write) -> io::Result<()>) -> io::Result<bu_sys::ScratchFile> {
    let mut random = [0; 8];
    bu_sys::random_bytes(&mut random)?;
    let name = format!("iconv.{:016x}", u64::from_ne_bytes(random));
    let (scratch, file) = bu_sys::ScratchFile::create(std::env::temp_dir().join(name))
        .map_err(|e| bu_diag::labeled("cannot create a temporary file", e))?;
    bu_io::buffered(bu_diag::Labeled::new(WRITING, file), |out| run(out))?;
    Ok(scratch)
}

/// Put the whole result in the place of what the file held. Until that is done, the file
/// holds neither, so a signal that ends the program waits, and the result is kept when it
/// fails, as on a full disk.
fn replace(mut file: File, result: bu_sys::ScratchFile) -> io::Result<()> {
    let mut text = File::open(result.path())?;
    let mut held = SignalSet::default();
    // These would remove the result.
    for signal in [
        Signal::HUP,
        Signal::INT,
        Signal::QUIT,
        Signal::TERM,
        Signal::ALRM,
        Signal::PIPE,
        Signal::XCPU,
        Signal::XFSZ,
    ] {
        held.insert(signal);
    }
    let usual = held.block()?;
    let done = io::copy(&mut text, &mut file).and_then(|length| file.set_len(length));
    let placed = done.or_else(|e| {
        let name = result.path().to_owned();
        result.keep()?;
        let name = bu_diag::option_value(name.as_os_str());
        bu_sys::eprintln!("iconv: the whole result is in {name}");
        Err(bu_diag::labeled(WRITING, e))
    });
    usual.restore()?;
    placed
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    let diag = bu_diag::Diagnostics("iconv");
    if let Err(e) = bu_sys::default_sigpipe() {
        return diag.error(e, 1);
    }
    let args: Vec<_> = argv.skip(1).collect();
    let mut p = match bu_opt::getopt_native(OPTIONS, &args) {
        Ok(p) => p,
        Err(e) => return locale::option_error("iconv", &e, 64),
    };
    let has = |key| p.options.iter().any(|o| o.name == key);
    let val = |key| p.options.iter().rfind(|o| o.name == key)?.value;
    if has("help") {
        return diag.help(HELP, 0);
    }
    if has("usage") {
        return diag.help(USAGE, 0);
    }
    if has("version") {
        return diag.version(env!("CARGO_PKG_VERSION"), 0);
    }
    if has("list") {
        return diag.finish(
            bu_diag::stdout(|out| {
                let names = charset::names().chain(charset::aliases());
                let names = names.chain(extra::names());
                // Those with a slash in them have one at their end already.
                let mut names: Vec<_> = names
                    .map(|name| match name.ends_with('/') {
                        true => name.to_owned(),
                        false => format!("{name}//"),
                    })
                    .collect();
                names.sort_unstable_by(|a, b| by_number(a.as_bytes(), b.as_bytes()));
                for name in names {
                    writeln!(out, "{name}")?;
                }
                Ok(())
            }),
            0,
        );
    }
    let locale = locale::current_codeset();
    let default = &locale[..];
    let code = |key| {
        let code = val(key).map_or("", |v| v.to_str().unwrap_or("\0"));
        match split(code).0.is_empty() {
            true => [default, code].concat(),
            false => code.to_owned(),
        }
    };
    let (from, to) = (&code("from-code")[..], &code("to-code")[..]);
    let Some(mut cv) = Converter::new(from, to) else {
        let quoted = |key| {
            let name = val(key).unwrap_or_default().as_bytes();
            [b"\x60", name, b"'"].concat()
        };
        let known = |code| extra::parse(split(code).0).is_some();
        let what = match (known(from), known(to)) {
            (false, false) => {
                let (from, to) = (quoted("from-code"), quoted("to-code"));
                [&b"conversions from "[..], &from, b" and to ", &to, b" are"].concat()
            }
            (false, true) => [&b"conversion from "[..], &quoted("from-code"), b" is"].concat(),
            _ => [&b"conversion to "[..], &quoted("to-code"), b" is"].concat(),
        };
        let hint = "Try \x60iconv --help' or \x60iconv --usage' for more information.\n";
        let text = [b"iconv: ", &what[..], b" not supported\n", hint.as_bytes()].concat();
        let _ = io::stderr().write_all(&text);
        return ExitCode::FAILURE;
    };
    cv.discard = has("discard");
    // The one input that no operand names gets no line from --verbose.
    let named = !p.operands.is_empty();
    if !named {
        p.operands.push(OsStr::new("-"));
    }
    let mut inputs: Vec<Input> = p.operands.iter().map(|&name| (name, None)).collect();
    let target = val("output").map(|path| output(path, &mut inputs));
    let (mut failed, mut unread) = (false, false);
    let run = |out: &mut dyn Write| -> io::Result<()> {
        for (path, opened) in inputs {
            if named && has("verbose") {
                let _ = io::stderr().write_all(&[path.as_bytes(), b":\n"].concat());
            }
            let input = match opened.map_or_else(|| bu_io::input(path), Ok) {
                Ok(input) => bu_diag::Labeled::new("error while reading the input", input),
                Err(e) => {
                    diag.error(no_input(path, e), 1);
                    (failed, unread) = (true, true);
                    continue;
                }
            };
            match cv.convert(input, out)? {
                End::Whole => (),
                End::Short => {
                    failed = true;
                    diag.error(CUT, 1);
                }
                End::Skipped(pos) => {
                    finish(&mut cv.to, out)?;
                    return Err(illegal(pos));
                }
            }
        }
        // The next file could have gone on with a character of UTF-7.
        if cv.from.is_cut() {
            failed = true;
            diag.error(CUT, 1);
        }
        finish(&mut cv.to, out)
    };
    let result = match target {
        Some(target) => match target {
            Ok((file, false)) => {
                bu_io::buffered(bu_diag::Labeled::new(WRITING, file), |out| run(out))
            }
            Ok((file, true)) => match aside(|out| run(out)) {
                // An error leaves the file as it was, unless -c asks to go on.
                Ok(_) if unread || failed && !cv.discard => Ok(()),
                result => result.and_then(|result| replace(file, result)),
            },
            Err(e) => return diag.error(e, 1),
        },
        None => bu_diag::stdout(|out| run(out)),
    };
    match &result {
        Err(e) if bu_diag::is_write_error(e) => {
            let reason = bu_diag::write_reason(e).unwrap_or_default();
            diag.error(format!("{WRITING}: {reason}"), 1)
        }
        _ => diag.finish(result, u8::from(failed || cv.discarded)),
    }
}
const WRITING: &str = "conversion stopped due to problem in writing the output";
const CUT: &str = "incomplete character or shift sequence at end of buffer";
