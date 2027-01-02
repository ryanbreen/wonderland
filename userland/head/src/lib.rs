#![forbid(unsafe_code)]
use bu_diag::Diagnostics;
use bu_opt::{Arg, Spec};
use std::process::ExitCode;
const HELP: &str = "Usage: head [OPTION]... [FILE]...
  -NUM first counts lines. Append b, k, m, or c for blocks, KiB, MiB, or bytes.
  -n --lines=N  Count records   -c --bytes=N  Count bytes
  -q --quiet --silent  Hide headings   -v --verbose  Always show headings
  -z --zero-terminated  Separate records with NUL
Print the first ten lines by default. A negative count omits that much from the end.
  --help  Show usage
  --version  Show the release
";
const OPTIONS: &[Spec] = &[
    Spec::new("bytes", Some('c'), Arg::Required),
    Spec::new("lines", Some('n'), Arg::Required),
    Spec::new("quiet", Some('q'), Arg::Flag),
    Spec::new("silent", None, Arg::Flag),
    Spec::new("verbose", Some('v'), Arg::Flag),
    Spec::new("zero-terminated", Some('z'), Arg::Flag),
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", None, Arg::Flag),
];
pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    let name = "head";
    let diag = Diagnostics(name);
    if let Err(e) = bu_sys::default_sigpipe() {
        return diag.error(e, 1);
    }
    let mut args: Vec<_> = argv.skip(1).collect();
    // Only argv[1] admits this syntax. Keep later options in command order.
    if let Some(body) = args
        .first()
        .and_then(|w| w.to_str())
        .and_then(|s| s.strip_prefix('-'))
    {
        let (digits, flags) = body.split_at(body.bytes().take_while(u8::is_ascii_digit).count());
        if !digits.is_empty() {
            if let Some(other) = flags.chars().find(|&c| !"bkmlcqvz".contains(c)) {
                return diag.usage(format!("invalid trailing option -- {other}"), 1);
            }
            let mut unit = 'n';
            let mut scale = "";
            let mut headers = String::new();
            for flag in flags.chars() {
                match flag {
                    'q' | 'v' | 'z' => headers.push(flag),
                    'l' => unit = 'n',
                    'c' => {
                        unit = 'c';
                        scale = "";
                    }
                    other => {
                        unit = 'c';
                        scale = match other {
                            'b' => "b",
                            'k' => "K",
                            _ => "M",
                        };
                    }
                }
            }
            args[0] = format!("-{headers}{unit}{digits}{scale}").into();
        }
    }
    let parsed = match bu_opt::getopt_long(OPTIONS, &args) {
        Ok(p) => p,
        // A count without a letter stands only in the first word.
        Err(e) => {
            let digit = e
                .strip_prefix("invalid option -- '")
                .and_then(|rest| rest.chars().next())
                .filter(char::is_ascii_digit);
            return match digit {
                Some(digit) => diag.usage(format!("invalid trailing option -- {digit}"), 1),
                None => diag.usage(e, 1),
            };
        }
    };
    for opt in &parsed.options {
        match opt.name {
            "help" => return diag.help(HELP, 0),
            "version" => return diag.version(env!("CARGO_PKG_VERSION"), 0),
            _ => {}
        }
    }
    let files = parsed.operands;

    let mut files = files;
    if files.is_empty() {
        files.push(OsStr::new("-"))
    }
    let mut headers = files.len() > 1;
    let mut bytes = false;
    let mut delimiter = b'\n';
    let mut count = 10;
    let mut special = false;

    for o in parsed.options {
        match o.name {
            "quiet" | "silent" => headers = false,
            "verbose" => headers = true,
            "zero-terminated" => delimiter = 0,
            "bytes" | "lines" => {
                bytes = o.name == "bytes";
                let Some(s) = o.value.unwrap().to_str() else {
                    return diag.error(
                        format!("invalid count: {}", bu_quote::diagnostic(o.value.unwrap())),
                        1,
                    );
                };
                special = s.starts_with('-');
                // As strtoumax(3) reads a number, blanks and a plus can come first.
                let amount = s.strip_prefix('-').unwrap_or(s);
                let digits = amount.trim_start_matches([' ', '\t', '\n', '\x0b', '\x0c', '\r']);
                // A second plus is left, so that it is wrong.
                let plain = digits.strip_prefix('+').filter(|d| !d.starts_with('+'));
                let digits = plain.unwrap_or(digits);
                count = match digits.parse::<usize>().ok().or_else(|| {
                    match bu_fmt::BlockSize::parse(digits) {
                        Some(bu_fmt::BlockSize::Fixed(n, _)) => {
                            Some(n.get().try_into().unwrap_or(usize::MAX))
                        }
                        _ => {
                            let scale = digits.trim_start_matches(|c: char| c.is_ascii_digit());
                            let number = digits.strip_suffix(scale).filter(|n| !n.is_empty())?;
                            let one = format!("1{scale}");
                            if !scale.is_empty() && bu_fmt::BlockSize::parse(&one).is_none() {
                                return None;
                            }
                            // More than there can be is all there is.
                            let zero = number.bytes().all(|b| b == b'0');
                            Some(if zero { 0 } else { usize::MAX })
                        }
                    }
                }) {
                    Some(n) => n,
                    None => {
                        let unit = if bytes { "bytes" } else { "lines" };
                        return diag.error(
                            format!("invalid number of {unit}: {}", bu_quote::locale(&amount)),
                            1,
                        );
                    }
                };
            }

            _ => {}
        }
    }
    let mut failed = false;
    let result = bu_diag::stdout(|out| {
        let mut first = true;
        for file in files {
            // Unbuffered, since whoever shares this descriptor reads the rest.
            let opened = if file == "-" {
                bu_sys::stdin_file()
            } else {
                File::open(file)
            };
            let mut input = match opened {
                Ok(f) => Ok(f),
                Err(e) if file == "-" => Err(e),
                Err(e) => {
                    diag.error(
                        format!(
                            "cannot open {} for reading: {}",
                            label(file),
                            bu_diag::file_error(&e)
                        ),
                        1,
                    );
                    failed = true;
                    continue;
                }
            };
            if headers {
                if !first {
                    writeln!(out)?
                }
                first = false;
                out.write_all(b"==> ")?;
                out.write_all(if file == "-" {
                    b"standard input"
                } else {
                    file.as_encoded_bytes()
                })?;
                out.write_all(b" <==\n")?
            }
            let unreadable = |e: &io::Error| {
                let reason = bu_diag::file_error(e);
                diag.error(format!("error reading {}: {reason}", label(file)), 1);
            };
            let input = match &mut input {
                Ok(input) => input,
                Err(e) => {
                    out.flush()?;
                    unreadable(e);
                    failed = true;
                    continue;
                }
            };
            let mut last = Last::new(count, (!bytes).then_some(delimiter));
            // Without its last part, a file is read up to the end that it has now, so that one
            // to which the output goes does not grow without end.
            let mut limit = u64::MAX;
            let meta = input.metadata()?;
            let (mut special, mut bytes, mut left) = (special, bytes, count);
            if special && meta.is_file() && meta.len() != 0 {
                let start = input.stream_position()?;
                limit = meta.len().saturating_sub(start);
                // In a large file, the last part is found from the end, and what is before it
                // is so many bytes. A small one can be a device's, with less in it than it says.
                if limit > PIECE as u64 {
                    let end = match bytes {
                        true => Ok(meta.len().saturating_sub(count as u64).max(start)),
                        false => before_last(input, start, meta.len(), delimiter, count),
                    };
                    input.seek(SeekFrom::Start(start))?;
                    // One that ends early is read as a pipe is.
                    if let Ok(end) = end {
                        (special, bytes, left) = (false, true, (end - start) as usize);
                    }
                }
            }
            let mut text = (&*input).take(limit);
            let mut unused = 0;
            // Often the first lines of a file are all that is asked for. What is read from a
            // pipe is gone for the next reader, so little is, and as much as in the reference.
            let mut size = if meta.is_file() { 1 << 15 } else { 1 << 13 };
            let mut buf = Vec::new();
            while special || left > 0 {
                // A pipe cannot take bytes back, so a byte count stops at its end.
                let want = match bytes && !special {
                    true => left.min(size),
                    false => size,
                };
                buf.resize(want, 0);
                let block = match text.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => n,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    Err(e) => {
                        out.flush()?;
                        unreadable(&e);
                        failed = true;
                        break;
                    }
                };
                if special || meta.is_file() {
                    size = PIECE;
                }
                if special {
                    buf.truncate(block);
                    buf = last.add(std::mem::take(&mut buf), out)?;
                    // The next lines of a pipe can wait until someone has seen these.
                    out.flush()?;
                    continue;
                }
                let text = &buf[..block];
                let used = if bytes {
                    left -= block;
                    block
                } else {
                    match bu_bytes::nth_byte(text, delimiter, left) {
                        Ok(at) => {
                            left = 0;
                            at + 1
                        }
                        Err(passed) => {
                            left -= passed;
                            block
                        }
                    }
                };
                out.write_all(&text[..used])?;
                unused = block - used
            }
            // Leave a seekable input just after the output. Pipes refuse this.
            unused += last.end(out)?;
            if unused > 0 {
                let _ = input.seek_relative(-(unused as i64));
            }
        }
        Ok(())
    });
    diag.finish(result, failed.into())
}
use std::{
    collections::VecDeque,
    ffi::OsStr,
    fs::File,
    io::{self, Read, Seek, SeekFrom, Write},
};
/// How much is read at a time.
const PIECE: usize = 1 << 16;

/// The last units of an input so far, which are not to be shown: lines with this end, or
/// bytes.
struct Last {
    count: usize,
    delimiter: Option<u8>,
    /// Blocks, with the number of units that end in each, and in all of them.
    blocks: VecDeque<(Vec<u8>, usize)>,
    /// How much of the first block is written. Its units no longer count.
    shown: usize,
    total: usize,
}
impl Last {
    fn new(count: usize, delimiter: Option<u8>) -> Self {
        Self {
            count,
            delimiter,
            blocks: VecDeque::new(),
            shown: 0,
            total: 0,
        }
    }
    /// Hold a block, and write each unit that enough others follow. Give a block to use again.
    fn add(&mut self, block: Vec<u8>, out: &mut impl Write) -> io::Result<Vec<u8>> {
        let units = match self.delimiter {
            Some(b) => bu_bytes::count_byte(&block, b),
            None => block.len(),
        };
        self.total += units;
        let mut spare = Vec::new();
        match self.blocks.back_mut() {
            // A pipe can give little at a time.
            Some((last, n)) if last.capacity() - last.len() >= block.len() => {
                last.extend_from_slice(&block);
                *n += units;
                spare = block;
            }
            _ => self.blocks.push_back((block, units)),
        }
        while let Some((_, first)) = self.blocks.front() {
            if self.total - first <= self.count {
                break;
            }
            self.total -= first;
            if let Some((block, _)) = self.blocks.pop_front() {
                out.write_all(&block[std::mem::take(&mut self.shown)..])?;
                spare = block;
            }
        }
        if let Some((block, units)) = self.blocks.front_mut().filter(|_| self.total > self.count) {
            let rest = &block[self.shown..];
            let show = self.total - self.count;
            let end = match self.delimiter {
                None => show,
                Some(b) => bu_bytes::nth_byte(rest, b, show).map_or(rest.len(), |at| at + 1),
            };
            out.write_all(&rest[..end])?;
            self.shown += end;
            *units -= show;
            self.total = self.count;
        }
        Ok(spare)
    }
    /// Write what is before the last units, and return how much is left.
    fn end(self, out: &mut impl Write) -> io::Result<usize> {
        let last = self.blocks.back().and_then(|(block, _)| block.last());
        let open = last.is_some_and(|&last| self.delimiter.is_some_and(|b| b != last));
        let mut show = (self.total + usize::from(open)).saturating_sub(self.count);
        let mut left = 0;
        let mut shown = self.shown;
        for (block, units) in &self.blocks {
            let block = &block[std::mem::take(&mut shown)..];
            let end = match self.delimiter {
                _ if show == 0 => 0,
                None => show.min(block.len()),
                Some(b) => bu_bytes::nth_byte(block, b, show).map_or(block.len(), |at| at + 1),
            };
            show = show.saturating_sub(*units);
            // Of the rest of a line that ends in a later block, all goes with it.
            out.write_all(&block[..end])?;
            left += block.len() - end;
        }
        Ok(left)
    }
}
/// Where the last lines of the text between two places in a file begin.
fn before_last(
    mut file: &File,
    start: u64,
    end: u64,
    delimiter: u8,
    count: usize,
) -> io::Result<u64> {
    let mut buf = vec![0; PIECE];
    let mut at = end;
    let mut left = count;
    while at > start {
        let text = &mut buf[..PIECE.min((at - start) as usize)];
        at -= text.len() as u64;
        file.seek(SeekFrom::Start(at))?;
        file.read_exact(text)?;
        if at + text.len() as u64 == end {
            // The end of the last line is not between two lines.
            left = left.saturating_add(usize::from(text.last() == Some(&delimiter)));
            if left == 0 {
                return Ok(end);
            }
        }
        match bu_bytes::nth_last_byte(text, delimiter, left) {
            Ok(place) => return Ok(at + place as u64 + 1),
            Err(passed) => left -= passed,
        }
    }
    Ok(start)
}
fn label(file: &OsStr) -> bu_quote::Quoted {
    if file == "-" {
        "'standard input'".into()
    } else {
        bu_quote::diagnostic(file)
    }
}
