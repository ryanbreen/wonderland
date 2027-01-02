#![forbid(unsafe_code)]
mod options;
use bu_diag::Diagnostics;
use std::{
    ffi::OsStr,
    fs::File,
    io::{self, BufRead, BufReader, Read, Seek, Write},
    os::{fd::AsFd, unix::fs::MetadataExt},
    process::ExitCode,
};
pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    let diag = Diagnostics("cmp");
    if let Err(e) = bu_sys::default_sigpipe() {
        return diag.error(e, 2);
    }
    let args: Vec<_> = argv.skip(1).collect();
    let parsed = match bu_opt::getopt_long(options::OPTIONS, &args) {
        Ok(p) => p,
        Err(e) => return diag.error(format_args!("{e}\n{HINT}"), 2),
    };
    for o in &parsed.options {
        match o.name {
            "help" => return diag.help(HELP, 0),
            "version" => return diag.version(env!("CARGO_PKG_VERSION"), 0),
            _ => {}
        }
    }
    match run(parsed, &args) {
        Ok(s) => ExitCode::from(s),
        Err(e) => {
            let _ = io::stderr().write_all(&[b"cmp: ".as_slice(), &e, b"\n"].concat());
            2.into()
        }
    }
}

const HELP: &str = "Usage: cmp [OPTION]... FILE1 [FILE2 [SKIP1 [SKIP2]]]
Compare bytes, reading stdin for an omitted second file or a dash.
  -b, --print-bytes       include character representations
  -l, --verbose           list every mismatch in octal
  -s, --quiet, --silent   report through exit status alone
  -i, --ignore-initial=N[:M]  skip leading bytes
  -n, --bytes=N           compare at most N bytes
  --help                  show usage    -v, --version  show release
";
const HINT: &str = "cmp: Try 'cmp --help' for more information.";
/// A usage error that quotes a word.
fn usage(reason: &str, word: &[u8]) -> Vec<u8> {
    [reason.as_bytes(), b" '", word, b"'\n", HINT.as_bytes()].concat()
}
fn count(raw: &[u8], option: &str) -> Result<u64, Vec<u8>> {
    let invalid = || usage(&format!("invalid {option} value"), raw);
    let s = std::str::from_utf8(raw).map_err(|_| invalid())?;
    let s = s.trim_ascii_start();
    let s = s.strip_prefix('+').unwrap_or(s);
    // As strtoimax(3) reads a number of any base: 0x and 0b need a digit after them.
    let prefixed = |marks: [&str; 2], radix| {
        let rest = marks.iter().find_map(|mark| s.strip_prefix(mark))?;
        rest.starts_with(|c: char| c.is_digit(radix))
            .then_some((rest, radix))
    };
    let (s, radix) = prefixed(["0x", "0X"], 16)
        .or_else(|| prefixed(["0b", "0B"], 2))
        .unwrap_or((s, if s.starts_with('0') { 8 } else { 10 }));
    let unit = s.trim_start_matches(|c: char| c.is_digit(radix));
    let number = match &s[..s.len() - unit.len()] {
        // A unit alone, as in -n K, is one of them.
        "" if !unit.is_empty() => 1,
        digits => u64::from_str_radix(digits, radix).map_err(|_| invalid())?,
    };
    let size = match unit {
        "" => 1,
        // Of the lowercase letters only k is a unit, and a B needs a unit before it.
        _ if unit.starts_with(['k', 'K', 'M', 'G', 'T', 'P', 'E', 'Z', 'Y']) => {
            // The D of kD stands for decimal, as the B of kB does.
            let decimal = unit.strip_suffix('D').filter(|unit| unit.len() == 1);
            let decimal = decimal.map(|unit| format!("{unit}B"));
            match bu_human::parse(decimal.as_deref().unwrap_or(unit)) {
                Some(bu_human::BlockSize::Fixed(n, _)) => n.get(),
                _ => return Err(invalid()),
            }
        }
        _ => return Err(invalid()),
    };
    // The largest file offset is the largest count.
    let count = u128::from(number).checked_mul(size);
    count
        .and_then(|n| i64::try_from(n).ok()?.try_into().ok())
        .ok_or_else(invalid)
}
fn show(b: u8) -> String {
    let mut s = String::new();
    if b >= 128 {
        s.push_str("M-");
    }
    match b & 127 {
        127 => s.push_str("^?"),
        c @ 0..=31 => {
            s.push('^');
            s.push((64 + c) as char)
        }
        c => s.push(c as char),
    }
    s
}
fn position_unit(print_bytes: bool) -> &'static str {
    // GNU uses the POSIX wording only in the plain first-difference message.
    let locale = ["LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .filter_map(std::env::var_os)
        .find(|value| !value.is_empty());
    if !print_bytes && locale.is_none_or(|value| value == "C" || value == "POSIX") {
        "char"
    } else {
        "byte"
    }
}
/// Standard input is read without a shared buffer, so that a limit leaves the
/// bytes past it to whoever reads it next.
fn open(name: &OsStr) -> io::Result<File> {
    if name == "-" {
        Ok(bu_sys::stdin()?.as_fd().try_clone_to_owned()?.into())
    } else {
        File::open(name)
    }
}
fn failure(name: &OsStr, reason: &str) -> Vec<u8> {
    [name.as_encoded_bytes(), b": ", reason.as_bytes()].concat()
}
/// The bytes that are ready, or none at the end of the input.
fn ready(input: &mut impl BufRead) -> io::Result<&[u8]> {
    loop {
        match input.fill_buf() {
            Ok([]) => return Ok(&[]),
            Ok(_) => return input.fill_buf(),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
}
/// Short blocks keep each sum in one byte, so many bytes are added at a time.
fn newlines(bytes: &[u8]) -> u64 {
    bytes
        .chunks(255)
        .map(|block| {
            u64::from(
                block
                    .iter()
                    .fold(0u8, |n, &b| n.wrapping_add(u8::from(b == b'\n'))),
            )
        })
        .sum()
}
/// The length of the equal bytes at the front of two slices.
fn common(left: &[u8], right: &[u8]) -> usize {
    let (words, _) = left.as_chunks::<8>();
    let (others, _) = right.as_chunks::<8>();
    let mut from = 0;
    for (l, r) in words.iter().zip(others) {
        let bits = u64::from_le_bytes(*l) ^ u64::from_le_bytes(*r);
        if bits != 0 {
            return from + bits.trailing_zeros() as usize / 8;
        }
        from += 8;
    }
    let pairs = left[from..].iter().zip(&right[from..]);
    from + pairs.take_while(|(l, r)| l == r).count()
}
fn run(p: bu_opt::Parsed, argv: &[std::ffi::OsString]) -> Result<u8, Vec<u8>> {
    let (mut list, mut quiet, mut bytes, mut limit, mut skip) =
        (false, false, false, u64::MAX, [0, 0]);
    for o in p.options {
        let v = o.value.unwrap_or_default().as_encoded_bytes();
        match o.name {
            "verbose" => list = true,
            "quiet" | "silent" => quiet = true,
            "print-bytes" | "print-chars" => bytes = true,
            "ignore-initial" => {
                const NAME: &str = "--ignore-initial";
                let colon = v.iter().position(|&c| c == b':');
                let first = count(&v[..colon.unwrap_or(v.len())], NAME)
                    .map_err(|_| usage(&format!("invalid {NAME} value"), v))?;
                skip[0] = skip[0].max(first);
                // One number skips as much of the second file as of the first by now.
                skip[1] = skip[1].max(match colon {
                    Some(at) => count(&v[at + 1..], NAME)?,
                    None => skip[0],
                });
            }
            "bytes" => limit = limit.min(count(v, "--bytes")?),
            _ => {}
        }
    }
    if list && quiet {
        return Err(format!("options -l and -s are incompatible\n{HINT}").into());
    }
    let args = p.operands;
    if args.is_empty() {
        let last = argv
            .last()
            .map_or(b"cmp".as_slice(), |s| s.as_encoded_bytes());
        return Err(usage("missing operand after", last));
    }
    for (i, s) in args.iter().skip(2).take(2).enumerate() {
        skip[i] = skip[i].max(count(s.as_encoded_bytes(), "--ignore-initial")?);
    }
    if let Some(extra) = args.get(4) {
        return Err(usage("extra operand", extra.as_encoded_bytes()));
    }
    let names = [
        args[0],
        args.get(1).copied().unwrap_or_else(|| OsStr::new("-")),
    ];
    let twice = names.iter().all(|s| *s == "-");
    if twice {
        // Only a file can be read from two places at once.
        let file = open(names[0]).and_then(|f| f.metadata());
        if skip[0] == skip[1] || !file.is_ok_and(|m| m.is_file()) {
            return Ok(0);
        }
    }
    // An operand that does not open comes before a standard input that is closed.
    // It also leaves the next one alone, which can wait for a writer to open.
    let mut files = [None, None];
    for i in if names[0] == "-" { [1, 0] } else { [0, 1] } {
        match open(names[i]) {
            Err(_) if quiet && names[i] != "-" => return Ok(2),
            Err(e) => return Err(failure(names[i], &bu_diag::file_error(&e))),
            file => files[i] = file.ok(),
        }
    }
    let mut files = files.into_iter().flatten().collect::<Vec<_>>();
    let mut length = limit;
    let mut sizes = [None; 2];
    let mut places = [None; 2];
    let mut directory = None;
    for (i, f) in files.iter_mut().enumerate() {
        let fail = |e| failure(names[i], &bu_diag::file_error(&e));
        // What was opened, and not what the name stands for by now.
        let m = f.metadata().map_err(fail)?;
        if let Ok(start) = f.stream_position() {
            let start = start.saturating_add(skip[i]);
            places[i] = Some((m.dev(), m.ino(), start));
            if m.is_file() {
                let size = m.len().saturating_sub(start).min(limit);
                sizes[i] = Some(size);
                length = length.min(size);
            }
        }
        if m.is_dir() {
            directory = directory.or(Some(names[i]));
        } else {
            io::copy(&mut f.take(skip[i]), &mut io::sink()).map_err(fail)?;
            // The place in a device can stay where it was.
            if let (Some(place), Ok(at)) = (&mut places[i], f.stream_position()) {
                place.2 = at;
            }
        }
    }
    // The same bytes of the same file need no reading.
    if places[0].is_some() && places[0] == places[1] {
        return Ok(0);
    }
    if let Some(name) = directory {
        return Err(failure(name, "Is a directory"));
    }
    if quiet && matches!(sizes,[Some(x),Some(y)] if x != y) {
        return Ok(1);
    }
    // A file offset, the widest number here, has 19 digits.
    let width = length.min(i64::MAX as u64).to_string().len();
    let (a, b) = (names[0].as_encoded_bytes(), names[1].as_encoded_bytes());
    let (mut line, mut status) = (1u64, 0);
    let mut last_lf = false;
    let mut files = files
        .into_iter()
        .map(|f| BufReader::with_capacity(64 * 1024, f.take(limit)));
    let (Some(mut x), Some(mut y)) = (files.next(), files.next()) else {
        return Ok(2);
    };
    // GNU cmp keeps the comparison status when stdout was closed at exec.
    // Still scan all of -l so later input errors and EOF reach stderr.
    let stdout_open = bu_sys::stdout_ready().is_ok();
    // Nobody sees a list of the differences there. So the first one is enough, as in GNU cmp.
    let unseen = stdout_open && bu_io::goes_nowhere(io::stdout());
    let mut unread = None;
    bu_io::stdout(|out| {
        let mut i = 0;
        'input: while i < limit {
            // A first operand that fails leaves the second one unread.
            let both = ready(&mut x)
                .map_err(|e| (names[0], e))
                .and_then(|left| Ok((left, ready(&mut y).map_err(|e| (names[1], e))?)));
            let (left, right) = match both {
                Ok(both) => both,
                Err(error) => {
                    unread = Some(error);
                    break;
                }
            };
            let length = left.len().min(right.len());
            if length == 0 {
                if left.len() != right.len() {
                    status = 1;
                    if !quiet {
                        let file = if left.is_empty() { &a } else { &b };
                        let mut err = io::stderr().lock();
                        err.write_all(b"cmp: EOF on ")?;
                        err.write_all(file)?;
                        if i == 0 {
                            writeln!(err, " which is empty")?
                        } else if list || unseen {
                            writeln!(err, " after byte {i}")?
                        } else {
                            let prep = if last_lf { "" } else { "in " };
                            writeln!(
                                err,
                                " after byte {i}, {prep}line {}",
                                line - u64::from(last_lf)
                            )?
                        }
                    }
                }
                break;
            }
            let (left, right) = (&left[..length], &right[..length]);
            let mut from = 0;
            loop {
                let at = from + common(&left[from..], &right[from..]);
                if at == length {
                    break;
                }
                line += newlines(&left[from..at]);
                let (l, r) = (left[at], right[at]);
                status = 1;
                let n = i + at as u64 + 1;
                if quiet || !stdout_open || unseen {
                    if !list || unseen {
                        break 'input;
                    }
                } else if list {
                    if bytes {
                        writeln!(out, "{n:width$} {l:3o} {:4} {r:3o} {}", show(l), show(r))?
                    } else {
                        writeln!(out, "{n:width$} {l:3o} {r:3o}")?
                    }
                } else {
                    out.write_all(names[0].as_encoded_bytes())?;
                    out.write_all(b" ")?;
                    out.write_all(names[1].as_encoded_bytes())?;
                    write!(out, " differ: {} {n}, line {line}", position_unit(bytes))?;
                    if bytes {
                        write!(out, " is {l:3o} {} {r:3o} {}", show(l), show(r))?
                    }
                    writeln!(out)?;
                    break 'input;
                }
                line += u64::from(l == b'\n');
                from = at + 1;
            }
            if !quiet {
                line += newlines(&left[from..]);
            }
            last_lf = left.last() == Some(&b'\n');
            i += length as u64;
            x.consume(length);
            y.consume(length);
        }
        Ok(())
    })
    .map_err(|e| failure(OsStr::new("standard output"), &bu_diag::file_error(&e)))?;
    match unread {
        Some((name, e)) => Err(failure(name, &bu_diag::file_error(&e))),
        // Both operands are the one descriptor, which cannot be closed twice.
        None if twice && !quiet => Err(b"-: Bad file descriptor".to_vec()),
        None => Ok(status),
    }
}
