#![forbid(unsafe_code)]
use bu_diag::Diagnostics;
use bu_opt::{Arg, Spec};
use std::process::ExitCode;
const HELP: &str = "Usage: wc [OPTION]... [FILE]...
Count input from files or standard input.
  -l --lines  Newlines   -w --words  Words   -m --chars  Characters
  -c --bytes  Bytes   -L --max-line-length  Widest display line
  --files0-from=FILE  Read NUL-separated names
  --total=auto|always|only|never  Control the summary
  --debug  Report the counting method
  --help  Show usage
  --version  Show the release
";
const OPTIONS: &[Spec] = &[
    Spec::new("lines", Some('l'), Arg::Flag),
    Spec::new("words", Some('w'), Arg::Flag),
    Spec::new("chars", Some('m'), Arg::Flag),
    Spec::new("bytes", Some('c'), Arg::Flag),
    Spec::new("max-line-length", Some('L'), Arg::Flag),
    Spec::new("files0-from", None, Arg::Required),
    Spec::new("total", None, Arg::Required),
    Spec::new("debug", None, Arg::Flag),
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", None, Arg::Flag),
];
pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    let name = "wc";
    let diag = Diagnostics(name);
    if let Err(e) = bu_sys::default_sigpipe() {
        return diag.error(e, 1);
    }
    let args: Vec<_> = argv.skip(1).collect();

    let parsed = match bu_opt::getopt_long(OPTIONS, &args) {
        Ok(p) => p,
        Err(e) => return diag.usage(e, 1),
    };
    for opt in &parsed.options {
        match opt.name {
            "help" => return diag.help(HELP, 0),
            "version" => return diag.version(env!("CARGO_PKG_VERSION"), 0),
            _ => {}
        }
    }
    let files = parsed.operands;

    let mut show = [false; 5];
    const TOTALS: bu_choice::Choices = &[&["auto"], &["always"], &["only"], &["never"]];
    let mut total = "auto";
    let mut list = None;
    let mut debug = false;
    for o in parsed.options {
        match o.name {
            "lines" => show[0] = true,
            "words" => show[1] = true,
            "chars" => show[2] = true,
            "bytes" => show[3] = true,
            "max-line-length" => show[4] = true,
            "files0-from" => list = o.value,
            "debug" => debug = true,
            "total" => {
                let value = o.value.unwrap_or_default();
                total = match bu_choice::choose("--total", value, TOTALS) {
                    Ok(total) => total,
                    Err(e) => return diag.usage(e, 1),
                }
            }
            _ => {}
        }
    }
    if !show.contains(&true) {
        show = [true, true, false, true, false]
    }
    if debug && show == [true, false, false, false, false] {
        diag.error("using scalar line counting", 0);
    }
    let implicit = files.is_empty() && list.is_none();
    // A name of the list that names nothing is kept as its message, in its turn.
    let mut refused = std::collections::BTreeMap::new();
    let mut streamed = false;
    let mut names: Vec<OsString> = files.into_iter().map(OsStr::to_owned).collect();
    if let Some(path) = list {
        if !names.is_empty() {
            let extra = bu_quote::diagnostic(&names[0]);
            return diag.usage(
                format!(
                    "extra operand {extra}\nfile operands cannot be combined with --files0-from"
                ),
                1,
            );
        }
        let from_stdin = path == "-";
        let file = if from_stdin {
            stdin()
        } else {
            File::open(path)
        };
        let mut data = Vec::new();
        let read = match file {
            Err(e) if !from_stdin => {
                return diag.error(
                    format!(
                        "cannot open {} for reading: {}",
                        bu_quote::diagnostic(path),
                        bu_diag::file_error(&e)
                    ),
                    1,
                );
            }
            file => file.and_then(|mut f| {
                // The columns are only as wide as they must be when the list is
                // a pipe, which the original reads as it counts.
                streamed = !f.metadata()?.is_file();
                f.read_to_end(&mut data)
            }),
        };
        if let Err(e) = read {
            return diag.error(
                format!(
                    "{}: read error: {}",
                    bu_diag::input_name(path),
                    bu_diag::file_error(&e)
                ),
                1,
            );
        }
        for (index, field) in data.split_inclusive(|&b| b == 0).enumerate() {
            let field = field.strip_suffix(&[0]).unwrap_or(field);
            if field.is_empty() {
                let name = bu_diag::input_name(path);
                let at = index + 1;
                refused.insert(index, format!("{name}:{at}: invalid zero-length file name"));
            } else if field == b"-" && path == "-" {
                let text = "when reading file names from stdin, no file name of '-' allowed";
                refused.insert(index, text.into());
            }
            names.push(OsString::from_vec(field.into()))
        }
    } else if implicit {
        names.push("-".into())
    }
    let width = if streamed
        || total == "only"
        || names.len() == 1 && show.iter().filter(|&&v| v).count() == 1
    {
        1
    } else {
        let mut size = 0u128;
        let mut minimum = 1;
        for (index, n) in names.iter().enumerate() {
            if refused.contains_key(&index) {
                continue;
            }
            let metadata = if n == "-" {
                stdin().and_then(|f| f.metadata())
            } else {
                fs::metadata(n)
            };
            match metadata {
                Ok(m) if m.is_file() => size += u128::from(m.len()),
                Ok(_) => minimum = 7,
                Err(_) => (),
            }
        }
        minimum.max(size.to_string().len())
    };
    let mut sums = [0u128; 5];
    let mut failed = false;
    let bytes_only = show == [false, false, false, true, false];
    let single_byte = ["LC_ALL", "LC_CTYPE", "LANG"]
        .into_iter()
        .filter_map(std::env::var_os)
        .find(|v| !v.is_empty())
        .is_none_or(|v| v == "C" || v == "POSIX");
    let mut buffer = vec![0u8; 128 * 1024];
    let result = bu_diag::stdout(|out| {
        let mut print = |counts: [u128; 5], label: Option<&OsStr>| -> io::Result<()> {
            let mut sep = "";
            for (i, value) in counts.iter().enumerate() {
                if show[i] {
                    write!(out, "{sep}{value:width$}")?;
                    sep = " "
                }
            }
            if let Some(s) = label {
                out.write_all(b" ")?;
                // Measured: only a newline has a name quoted, so that it stays on its line.
                match s.as_bytes().contains(&b'\n') {
                    true => out.write_all(bu_quote::diagnostic(s).as_bytes())?,
                    false => out.write_all(s.as_bytes())?,
                }
            }
            writeln!(out)?;
            // Each line goes out before the errors that follow it.
            out.flush()
        };
        for (index, name) in names.iter().enumerate() {
            if let Some(message) = refused.get(&index) {
                diag.error(message, 1);
                failed = true;
                continue;
            }
            let dash = name == "-";
            let file = if dash { stdin() } else { File::open(name) };
            // What was read before a failure counts, and a standard input
            // that was closed counts as an empty one.
            let shown = dash || file.is_ok();
            let (values, error) = match file {
                Ok(mut f) => {
                    let passed = if bytes_only { pass(&mut f) } else { 0 };
                    let (mut counts, error) = count(f, single_byte, show, &mut buffer);
                    counts[3] += u128::from(passed);
                    (counts, error)
                }
                Err(e) => ([0; 5], Some(e)),
            };
            if shown {
                for i in 0..4 {
                    sums[i] += values[i]
                }
                sums[4] = sums[4].max(values[4]);
                if total != "only" {
                    print(values, (!implicit).then_some(name.as_os_str()))?
                }
            }
            if name.is_empty() {
                diag.error("invalid zero-length file name", 1);
                failed = true;
                continue;
            }
            if let Some(e) = error {
                let label = if implicit {
                    "'standard input'".into()
                } else {
                    bu_diag::input_name(name)
                };
                diag.error(format!("{label}: {}", bu_diag::file_error(&e)), 1);
                failed = true
            }
        }
        if matches!(total, "always" | "only") || total == "auto" && names.len() > 1 {
            print(sums, (total != "only").then_some(OsStr::new("total")))?
        }
        Ok(())
    });
    if names.iter().any(|name| name == "-") {
        if let Err(e) = bu_sys::stdin() {
            diag.error(format!("-: {}", bu_diag::file_error(&e)), 1);
            failed = true
        }
    }
    diag.finish(result, failed.into())
}

/// Go to the end that the size of a file gives, and return how many bytes that
/// passed. The kernel's own files give sizes that are not theirs, so the last
/// byte must be there.
fn pass(file: &mut File) -> u64 {
    let Ok(at) = file.stream_position() else {
        return 0;
    };
    let size = file
        .metadata()
        .ok()
        .filter(|m| m.is_file())
        .map_or(0, |m| m.len());
    if size <= at {
        return 0;
    }
    if file.seek(SeekFrom::Start(size - 1)).is_ok() && matches!(file.read(&mut [0]), Ok(1)) {
        return size - at;
    }
    let _ = file.seek(SeekFrom::Start(at));
    0
}

/// Standard input itself. Std reports one that it cannot read as empty.
fn stdin() -> io::Result<File> {
    Ok(bu_sys::stdin()?.as_fd().try_clone_to_owned()?.into())
}
use std::{
    ffi::{OsStr, OsString},
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom, Write},
    os::{
        fd::AsFd,
        unix::ffi::{OsStrExt, OsStringExt},
    },
};

/// How many bytes satisfy `test`. Short blocks keep the sums narrow enough
/// for the compiler to add many bytes at a time.
fn tally(bytes: &[u8], test: impl Fn(u8) -> bool) -> u64 {
    bytes
        .chunks(255)
        .map(|block| {
            u64::from(
                block
                    .iter()
                    .fold(0u8, |n, &b| n.wrapping_add(u8::from(test(b)))),
            )
        })
        .sum()
}

struct Counter {
    /// Lines, words, characters, and the widest line.
    lines: u64,
    words: u64,
    chars: u64,
    widest: u64,
    column: u64,
    /// The last character belonged to a word.
    word: bool,
    posix: bool,
    show: [bool; 5],
}
impl Counter {
    /// Count bytes that are one character each. Bytes past ASCII have no width.
    fn single(&mut self, bytes: &[u8]) {
        let Some(&last) = bytes.last() else { return };
        self.chars += bytes.len() as u64;
        if self.show[0] {
            self.lines += tally(bytes, |b| b == b'\n');
        }
        if self.show[1] {
            // GNU wc's extra separators include 0xa0 even in byte mode.
            let nbsp = if self.posix { b' ' } else { 0xa0 };
            let space = |b: u8| (b == b' ') | (b.wrapping_sub(b'\t') < 5) | (b == nbsp);
            self.words += u64::from(!self.word && !space(bytes[0]));
            // A word starts at each byte that follows a separator.
            for (before, block) in bytes.chunks(255).zip(bytes[1..].chunks(255)) {
                let starts = before.iter().zip(block);
                self.words += u64::from(starts.fold(0u8, |n, (&a, &b)| {
                    n.wrapping_add(u8::from(space(a) & !space(b)))
                }));
            }
            self.word = !space(last);
        }
        if self.show[4] {
            for &b in bytes {
                match b {
                    b'\n' | b'\r' | 0x0c => self.column = 0,
                    b'\t' => self.column += 8 - self.column % 8,
                    b' '..=b'~' => self.column += 1,
                    _ => (),
                }
                self.widest = self.widest.max(self.column);
            }
        }
    }
    fn text(&mut self, text: &str) {
        for c in text.chars() {
            self.chars += 1;
            self.column += bu_locale::wcwidth(c).max(0) as u64;
            let space = if matches!(c, '\u{a0}' | '\u{2007}' | '\u{202f}' | '\u{2060}') {
                !self.posix
            } else {
                c != '\u{85}' && c.is_whitespace()
            };
            self.words += u64::from(!space && !self.word);
            self.word = !space;
        }
        self.widest = self.widest.max(self.column);
    }
    /// Count UTF-8. Return the length of a character cut off at the end.
    fn utf8(&mut self, mut bytes: &[u8]) -> usize {
        while !bytes.is_empty() {
            let ascii = bytes
                .iter()
                .position(|b| !b.is_ascii())
                .unwrap_or(bytes.len());
            self.single(&bytes[..ascii]);
            bytes = &bytes[ascii..];
            let end = bytes.iter().position(u8::is_ascii).unwrap_or(bytes.len());
            let mut run = &bytes[..end];
            while !run.is_empty() {
                let (text, skip) = match std::str::from_utf8(run) {
                    Ok(s) => (s, 0),
                    Err(e) => {
                        let valid = std::str::from_utf8(&run[..e.valid_up_to()]).unwrap_or("");
                        let rest = run.len() - valid.len();
                        match e.error_len() {
                            None if end == bytes.len() => {
                                self.text(valid);
                                return rest;
                            }
                            length => (valid, length.unwrap_or(rest)),
                        }
                    }
                };
                self.text(text);
                // Malformed bytes belong to words, and are not characters.
                if skip > 0 {
                    self.words += u64::from(!self.word);
                    self.word = true
                }
                run = &run[text.len() + skip..];
            }
            bytes = &bytes[end..];
        }
        0
    }
}

/// Count to the end of the input, or to the failure that is returned.
fn count(
    mut input: impl Read,
    single_byte: bool,
    show: [bool; 5],
    buf: &mut [u8],
) -> ([u128; 5], Option<io::Error>) {
    let mut counter = Counter {
        lines: 0,
        words: 0,
        chars: 0,
        widest: 0,
        column: 0,
        word: false,
        posix: std::env::var_os("POSIXLY_CORRECT").is_some(),
        show,
    };
    let mut total = 0u64;
    let mut carry = 0;
    let mut error = None;
    // Newlines and bytes are the same in every encoding.
    let single_byte = single_byte || !(show[1] || show[2] || show[4]);
    loop {
        let n = match input.read(&mut buf[carry..]) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => {
                error = Some(e);
                break;
            }
        };
        total += n as u64;
        if single_byte {
            counter.single(&buf[..n]);
            continue;
        }
        let end = carry + n;
        carry = counter.utf8(&buf[..end]);
        buf.copy_within(end - carry..end, 0);
    }
    // A character cut off by the end of the input belongs to a word.
    if carry > 0 {
        counter.words += u64::from(!counter.word);
    }
    let counts = [
        counter.lines,
        counter.words,
        counter.chars,
        total,
        counter.widest,
    ];
    (counts.map(u128::from), error)
}
