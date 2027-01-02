#![forbid(unsafe_code)]
use bu_diag::Diagnostics;
use bu_opt::{Arg, Spec};
use std::io::{self, Write};
use std::process::ExitCode;

const HELP: &str = r#"Usage: sort [OPTION]... [FILE]...
  +F[.C] [-F[.C]] selects a zero-based key with an exclusive end.
Order records from files or stdin. Use -z for NUL records and -t SEP for fields.
  -k F[.C][OPTS][,F[.C][OPTS]] compare a key (fields and bytes start at 1)
  -b skip blanks   -d dictionary   -f fold case   -i printable only   -r reverse
  -g floating point   -h scaled sizes   -M months   -n decimals   -V versions
  -R random key order   --random-source=FILE supply seed bytes
  -s preserve ties   -u keep first equal key   -m merge sorted inputs
  -c report first disorder   -C only set status   -o FILE write results
  -S SIZE buffer budget   -T DIR scratch area   --batch-size=N merge fan-in
  --compress-program=PROG pack runs   --parallel=N sort in N threads
  --files0-from=FILE read NUL-separated paths   --debug mark key spans
  --help  Show usage     --version  Show release
"#;
const OPTIONS: &[Spec] = &[
    Spec::new("ignore-leading-blanks", Some('b'), Arg::Flag),
    Spec::new("dictionary-order", Some('d'), Arg::Flag),
    Spec::new("ignore-case", Some('f'), Arg::Flag),
    Spec::new("general-numeric-sort", Some('g'), Arg::Flag),
    Spec::new("ignore-nonprinting", Some('i'), Arg::Flag),
    Spec::new("month-sort", Some('M'), Arg::Flag),
    Spec::new("human-numeric-sort", Some('h'), Arg::Flag),
    Spec::new("numeric-sort", Some('n'), Arg::Flag),
    Spec::new("random-sort", Some('R'), Arg::Flag),
    Spec::new("random-source", None, Arg::Required),
    Spec::new("reverse", Some('r'), Arg::Flag),
    Spec::new("sort", None, Arg::Required),
    Spec::new("version-sort", Some('V'), Arg::Flag),
    Spec::new("batch-size", None, Arg::Required),
    // Only the long form takes a method. In -cu the u is a second flag.
    Spec::new("check", None, Arg::Optional),
    Spec::new("", Some('c'), Arg::Flag),
    Spec::short_only("quiet-check", 'C'),
    Spec::new("compress-program", None, Arg::Required),
    Spec::new("debug", None, Arg::Flag),
    Spec::new("files0-from", None, Arg::Required),
    Spec::new("key", Some('k'), Arg::Required),
    Spec::new("merge", Some('m'), Arg::Flag),
    Spec::new("output", Some('o'), Arg::Required),
    Spec::new("stable", Some('s'), Arg::Flag),
    Spec::new("buffer-size", None, Arg::Required),
    Spec::short_value("S", 'S'),
    Spec::new("field-separator", Some('t'), Arg::Required),
    Spec::new("temporary-directory", Some('T'), Arg::Required),
    Spec::new("parallel", None, Arg::Required),
    Spec::new("unique", Some('u'), Arg::Flag),
    Spec::short_optional("y", 'y'),
    Spec::new("zero-terminated", Some('z'), Arg::Flag),
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", None, Arg::Flag),
];

// Convert the GNU manual's zero-based, half-open positions to -k.
fn position(s: &str, start: bool) -> Option<String> {
    let s = s.strip_prefix(if start { '+' } else { '-' })?;
    let flags = s.trim_start_matches(|c: char| c.is_ascii_digit() || c == '.');
    if !flags.bytes().all(|b| b"bdfighMnRrV".contains(&b)) {
        return None;
    }
    let number = &s[..s.len() - flags.len()];
    let (field, column) = number.split_once('.').unwrap_or((number, "0"));
    // A count past the largest integer means the end of the line. Leave room
    // for the conversion below (CVE-2025-5278).
    let count = |digits: &str| -> Option<usize> {
        if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        Some(digits.parse().unwrap_or(usize::MAX).min(usize::MAX - 1))
    };
    let (field, column) = (count(field)?, count(column)?);
    if !start && column == 0 {
        return Some(format!("{field}{flags}"));
    }
    Some(format!(
        "{}.{}{flags}",
        field + 1,
        column + usize::from(start)
    ))
}

fn traditional_keys(args: &mut Vec<std::ffi::OsString>) {
    let posix = std::env::var_os("POSIXLY_CORRECT").is_some();
    let mut traditional = bu_sys::configuration::posix2_version() != 200112;
    let mut i = 0;
    while i < args.len() {
        let word = &args[i];
        if word == "--" {
            break;
        }
        if let Some(mut key) = word.to_str().and_then(|s| position(s, true)) {
            let end = args
                .get(i + 1)
                .and_then(|w| w.to_str())
                .and_then(|s| position(s, false));
            traditional |= !posix && end.is_some();
            if traditional {
                if let Some(end) = end {
                    key.push(',');
                    key.push_str(&end);
                    args.remove(i + 1);
                }
                args[i] = format!("-k{key}").into();
                i += 1;
                continue;
            }
        }
        // The old -y takes the next word only where that is a number, or empty.
        let is_y = match word.as_encoded_bytes() {
            [b'-', flags @ .., b'y'] => !flags.iter().any(|b| b"-koStTy".contains(b)),
            _ => false,
        };
        let is_number = |w: &OsString| w.as_encoded_bytes().iter().all(u8::is_ascii_digit);
        if is_y && args.get(i + 1).is_some_and(is_number) {
            args.remove(i + 1);
        }
        // Do not interpret a separator, output path, or other required value as a key.
        let takes_next = match args[i].as_encoded_bytes() {
            [b'-', b'-', long @ ..] => {
                !long.contains(&b'=')
                    && matches!(bu_opt::long_option(OPTIONS, long), Ok((_, Arg::Required)))
            }
            [b'-', short @ ..] if !short.is_empty() => {
                short.iter().position(|b| b"koStT".contains(b)) == Some(short.len() - 1)
            }
            _ if posix => break,
            _ => false,
        };
        i += 1 + usize::from(takes_next);
    }
}

pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    let diag = Diagnostics("sort");
    if let Err(e) = bu_sys::default_sigpipe() {
        return diag.error(e, 2);
    }
    let mut args: Vec<_> = argv.skip(1).collect();
    traditional_keys(&mut args);

    let parsed = match bu_opt::getopt_long(OPTIONS, &args) {
        Ok(p) => p,
        Err(e) => return diag.usage(e, 2),
    };
    for o in &parsed.options {
        match o.name {
            "help" => return diag.report_help(HELP, 0),
            "version" => return diag.report_version(env!("CARGO_PKG_VERSION"), 0),
            _ => {}
        }
    }
    match run(parsed) {
        Ok(status) => status.into(),
        Err(e) => diag.error(e, 2),
    }
}

mod key;
mod runs;

use bu_sys::{Signal, SignalSet};
use key::{Key, Order};
use runs::{exhausted, Rows, Step, Storage};
use std::ffi::{OsStr, OsString};
use std::fs::File;
use std::io::{BufRead, BufReader, Read};
use std::num::NonZero;
use std::os::{
    fd::{AsFd, BorrowedFd},
    unix::{ffi::OsStringExt, fs::MetadataExt},
};

fn failure(action: &str, path: &OsStr, e: io::Error) -> io::Error {
    io::Error::other(format!(
        "{action} failed: {}: {}",
        bu_diag::input_name(path),
        bu_diag::file_error(&e)
    ))
}
/// The device and the number of a regular file.
type Place = (u64, u64);
fn place(file: BorrowedFd) -> Option<Place> {
    let meta = File::from(file.try_clone_to_owned().ok()?)
        .metadata()
        .ok()?;
    meta.is_file().then(|| (meta.dev(), meta.ino()))
}
type Input = (Box<dyn BufRead>, Option<Place>);
fn input(name: &OsStr, action: &str) -> io::Result<Input> {
    if name == "-" {
        let step = if action == "open failed" {
            "read"
        } else {
            "stat"
        };
        let input = bu_io::input(name).map_err(|e| failure(step, name, e))?;
        return Ok((input, place(io::stdin().as_fd())));
    }
    match File::open(name) {
        Ok(f) => {
            let place = place(f.as_fd());
            Ok((Box::new(BufReader::new(f)), place))
        }
        Err(e) => Err(io::Error::other(format!(
            "{action}: {}: {}",
            bu_diag::input_name(name),
            bu_diag::file_error(&e)
        ))),
    }
}
/// Writes the result, and takes no more memory for it.
type Sender<'a> = Box<dyn FnOnce(&mut dyn Write) -> io::Result<()> + 'a>;
/// The output, and how much it was given.
struct Counted<'a> {
    out: &'a mut dyn Write,
    size: usize,
}
impl Write for Counted<'_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.size += bytes.len();
        self.out.write(bytes)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}
#[cfg(any(target_os = "macos", target_os = "linux", target_os = "freebsd"))]
#[test]
fn percentage_budget() {
    let pages = bu_sys::configuration::system(85).unwrap().unwrap();
    let size = bu_sys::configuration::system(30).unwrap().unwrap();
    assert_eq!(budget("25%", "-S").unwrap(), (pages * size / 4) as usize);
}

/// A number at the front of `s`, and the rest. `None` stands for one that is too large.
fn number<'a>(s: &'a str, option: &str) -> io::Result<(Option<usize>, &'a str)> {
    let digits = s.strip_prefix('+').unwrap_or(s);
    let (digits, suffix) = digits.split_at(digits.bytes().take_while(u8::is_ascii_digit).count());
    if digits.is_empty() {
        return Err(io::Error::other(format!(
            "invalid {option} argument {}",
            bu_quote::diagnostic(s)
        )));
    }
    Ok((digits.parse().ok(), suffix))
}
fn bad_suffix(s: &str, option: &str) -> io::Error {
    io::Error::other(format!(
        "invalid suffix in {option} argument {}",
        bu_quote::diagnostic(s)
    ))
}

/// A number of bytes that the kernel tells of.
fn meminfo(name: &str) -> Option<usize> {
    let text = std::fs::read_to_string("/proc/meminfo").ok()?;
    let value = text.lines().find_map(|line| line.strip_prefix(name))?;
    let count: usize = value.split_whitespace().next()?.parse().ok()?;
    Some(count.saturating_mul(1024))
}

fn budget(s: &str, option: &str) -> io::Result<usize> {
    let (count, suffix) = number(s, option)?;
    let large = || {
        io::Error::other(format!(
            "{option} argument {} too large",
            bu_quote::diagnostic(s)
        ))
    };
    if suffix == "%" {
        #[cfg(any(target_os = "macos", target_os = "linux", target_os = "freebsd"))]
        let bytes = bu_sys::configuration::physical_memory()?;
        #[cfg(not(any(target_os = "macos", target_os = "linux", target_os = "freebsd")))]
        let bytes = meminfo("MemTotal:").ok_or_else(large)?;
        return Ok(bytes.saturating_mul(count.ok_or_else(large)?) / 100);
    }
    let power = match suffix {
        "b" => 0,
        "" | "k" | "K" => 1,
        "m" | "M" => 2,
        "g" | "G" => 3,
        "t" | "T" => 4,
        "P" => 5,
        "E" => 6,
        "Z" | "Y" | "R" | "Q" => 7,
        _ => return Err(bad_suffix(s, option)),
    };
    1024_usize
        .checked_pow(power)
        .zip(count)
        .and_then(|(unit, count)| unit.checked_mul(count))
        .or((count == Some(0)).then_some(0))
        .ok_or_else(large)
}
fn check(file: &OsStr, order: &Order, end: u8, quiet: bool) -> io::Result<u8> {
    let mut rows = Rows::new(1, end);
    let (mut input, _) = input(file, "open failed")?;
    let found = rows
        .disorder(&mut *input, order)
        .map_err(|e| failure("read", file, e))?;
    let Some((number, line)) = found else {
        return Ok(0);
    };
    if !quiet {
        let mut err = io::stderr().lock();
        err.write_all(b"sort: ")?;
        err.write_all(file.as_encoded_bytes())?;
        write!(err, ":{number}: disorder: ")?;
        err.write_all(line)?;
        err.write_all(&[end])?
    }
    Ok(1)
}
/// Whether the output can begin before the inputs, which are in these places,
/// end. An input that grows by what is written to it has no end.
fn streams(inputs: &[Option<Place>]) -> bool {
    // The name of -o can stand for standard output too.
    let place = place(io::stdout().as_fd());
    place.is_none() || !inputs.contains(&place)
}
/// How many files can be merged at once: this many are wanted, but a limit of
/// descriptors (ulimit -n) leaves room for fewer. Beside them are the three
/// standard streams, the result, and two for a moment: a look at standard output, and
/// random bytes for the name of a scratch file.
fn room_for(files: usize) -> usize {
    use bu_sys::shell::{limit, Limit};
    let most = limit(Limit::Files).ok().and_then(|[soft, _]| soft);
    let most = most.map_or(usize::MAX, |most| most as usize);
    files.min(most.saturating_sub(6)).max(2)
}
/// The memory to use without -S, for rows that need more than this.
const LEAST: usize = 8 << 20;
/// That for the other rows: an eighth of all memory, and up to a quarter while twice as much is free.
fn room() -> usize {
    let part = |percent| budget(percent, "-S").unwrap_or(LEAST);
    let free = meminfo("MemAvailable:").unwrap_or(0) / 2;
    free.min(part("25%")).max(part("12%")).max(LEAST)
}

fn run(p: bu_opt::Parsed) -> io::Result<u8> {
    let mut order = Order::default();
    let mut store = Storage::default();
    let mut max = None;
    let mut threads = None;
    let mut quiet = None;
    let mut merge = false;
    let mut output = None;
    let mut list = None;
    let mut source = None;
    for o in p.options {
        let s = o.value.and_then(OsStr::to_str).unwrap_or("");
        let option = format!("--{}", o.name);
        let s = if matches!(o.name, "sort" | "check") && o.value.is_some() {
            let choices: bu_choice::Choices = if o.name == "check" {
                &[&["quiet", "silent"], &["diagnose-first"]]
            } else {
                &[
                    &["general-numeric"],
                    &["human-numeric"],
                    &["month"],
                    &["numeric"],
                    &["random"],
                    &["version"],
                ]
            };
            let option = bu_diag::Message::from("--") + o.name;
            match bu_choice::choose(option, o.value.unwrap_or_default(), choices) {
                Ok(word) => word,
                Err(message) => {
                    Diagnostics("sort").usage(message, 1);
                    return Ok(1);
                }
            }
        } else {
            s
        };
        let whole = || match number(s, &option)? {
            (_, suffix) if !suffix.is_empty() => Err(bad_suffix(s, &option)),
            (n, _) => Ok(n.unwrap_or(usize::MAX)),
        };
        match o.name {
            "stable" => order.stable = true,
            "unique" => order.unique = true,
            "merge" => merge = true,
            "key" => order.keys.push(Key::parse(s)?),
            "field-separator" => {
                if s.is_empty() && o.value.is_some_and(OsStr::is_empty) {
                    return Err(io::Error::other("empty tab"));
                }
                let sep = match o.value.unwrap().as_encoded_bytes() {
                    b"\\0" => 0,
                    [c] => *c,
                    _ => {
                        return Err(io::Error::other(format!(
                            "multi-character tab {}",
                            bu_quote::locale(s)
                        )));
                    }
                };
                if order.sep.replace(sep).is_some_and(|old| old != sep) {
                    return Err(io::Error::other("incompatible tabs"));
                }
            }
            "check" | "" => {
                let q = match s {
                    "" | "diagnose-first" => false,
                    "quiet" => true,
                    _ => unreachable!(),
                };
                if quiet.replace(q).is_some_and(|old| old != q) {
                    return Err(io::Error::other("options '-cC' are incompatible"));
                }
            }
            "quiet-check" => {
                if quiet.replace(true) == Some(false) {
                    return Err(io::Error::other("options '-cC' are incompatible"));
                }
            }
            "output" => {
                if output.is_some() && output != o.value {
                    return Err(io::Error::other("multiple output files specified"));
                }
                output = o.value
            }
            "files0-from" => list = o.value,
            "zero-terminated" => store.end = 0,
            "temporary-directory" => store.dirs.push(o.value.unwrap().into()),
            "buffer-size" => max = Some(budget(s, &option)?),
            "S" => max = Some(budget(s, "-S")?),
            "parallel" => {
                threads = NonZero::new(whole()?);
                if threads.is_none() {
                    return Err(io::Error::other("number in parallel must be nonzero"));
                }
            }
            "batch-size" => {
                store.fan = whole()?.min(32);
                if store.fan < 2 {
                    let problem = format!("invalid --batch-size argument {}", bu_quote::locale(s));
                    Diagnostics("sort").error(problem, 2);
                    return Err(io::Error::other(format!(
                        "minimum --batch-size argument is {}",
                        bu_quote::locale("2")
                    )));
                }
            }
            "compress-program" => {
                let old = store.compressor.replace(o.value.unwrap().into());
                if old.is_some() && old != store.compressor {
                    return Err(io::Error::other("multiple compress programs specified"));
                }
            }
            // Once a size of memory. It has no effect.
            "y" => {}
            "random-source" => {
                if source.is_some() && source != o.value {
                    return Err(io::Error::other("multiple random sources specified"));
                }
                source = o.value
            }
            "debug" => order.debug = true,
            "sort" => order.flags.set(match s {
                "numeric" => 'n',
                "human-numeric" => 'h',
                "general-numeric" => 'g',
                "month" => 'M',
                "version" => 'V',
                "random" => 'R',
                _ => {
                    return Err(io::Error::other(format!(
                        "invalid argument for {}",
                        bu_quote::locale("--sort")
                    )));
                }
            })?,
            name => order.flags.set(match name {
                "ignore-leading-blanks" => 'b',
                "dictionary-order" => 'd',
                "ignore-case" => 'f',
                "ignore-nonprinting" => 'i',
                "reverse" => 'r',
                "month-sort" => 'M',
                "version-sort" => 'V',
                "human-numeric-sort" => 'h',
                "numeric-sort" => 'n',
                "general-numeric-sort" => 'g',
                "random-sort" => 'R',
                _ => unreachable!(),
            })?,
        }
    }
    order.validate()?;
    let numbers = order.localize();
    let check_option = if quiet == Some(true) { "-C" } else { "-c" };
    if order.debug && (quiet.is_some() || output.is_some()) {
        let other = if quiet.is_some() { check_option } else { "-o" };
        return Err(io::Error::other(format!(
            "options '{other} --debug' are incompatible"
        )));
    }
    if order.random() {
        order.seed.resize(16, 0);
        if let Some(path) = source {
            File::open(path)
                .map_err(|e| failure("open", path, e))?
                .read_exact(&mut order.seed)
                .map_err(|e| {
                    let problem = match e.kind() {
                        io::ErrorKind::UnexpectedEof => "end of file".into(),
                        _ => format!("read error: {}", bu_diag::file_error(&e)),
                    };
                    io::Error::other(format!("{}: {problem}", bu_quote::locale(path)))
                })?
        } else if !matches!(bu_sys::random_bytes(&mut order.seed), Ok(16)) {
            return Err(io::Error::other("cannot obtain random bytes"));
        }
    }
    if store.dirs.is_empty() {
        store.dirs.push(std::env::temp_dir())
    }
    let mut files: Vec<OsString> = p.operands.into_iter().map(OsStr::to_owned).collect();
    if let Some(path) = list {
        if let Some(extra) = files.first() {
            let problem = format!(
                "extra operand {}\nfile operands cannot be combined with --files0-from",
                bu_quote::diagnostic(extra)
            );
            Diagnostics("sort").usage(problem, 2);
            return Ok(2);
        }
        let names: Box<dyn BufRead> = if path == "-" {
            bu_io::input(path)?
        } else {
            Box::new(BufReader::new(
                File::open(path).map_err(|e| failure("open", path, e))?,
            ))
        };
        let shown = bu_quote::diagnostic(path);
        for (at, item) in names.split(0).enumerate() {
            let name =
                item.map_err(|_| io::Error::other(format!("cannot read file names from {shown}")))?;
            if name.is_empty() {
                return Err(io::Error::other(format!(
                    "{}:{}: invalid zero-length file name",
                    bu_diag::input_name(path),
                    at + 1
                )));
            }
            if path == "-" && name == b"-" {
                return Err(io::Error::other(
                    "when reading file names from stdin, no file name of '-' allowed",
                ));
            }
            files.push(OsString::from_vec(name))
        }
        if files.is_empty() {
            return Err(io::Error::other(format!("no input from {shown}")));
        }
    } else if files.is_empty() {
        files.push("-".into())
    }
    if let Some(q) = quiet {
        if let Some(extra) = files.get(1) {
            return Err(io::Error::other(format!(
                "extra operand {} not allowed with {check_option}",
                bu_quote::diagnostic(extra)
            )));
        }
        if output.is_some() {
            return Err(io::Error::other(format!(
                "options '{check_option}o' are incompatible"
            )));
        }
        return check(&files[0], &order, store.end, q);
    }
    if order.debug {
        order.explain(&numbers);
    }
    let (mut most, mut grows) = (max.unwrap_or(LEAST), max.is_none());
    let threads = threads.unwrap_or_else(|| {
        // More than these make little difference.
        let all = std::thread::available_parallelism();
        all.map_or(NonZero::<usize>::MIN, |all| {
            all.min(NonZero::new(8).unwrap_or(all))
        })
    });
    let mut rows = Rows::new(threads.get(), store.end);
    let many = files.len() > 1;
    // Operands that share standard input take turns with it.
    let shared = files.iter().filter(|name| *name == "-").count() > 1;
    let mut opened = vec![];
    let mut places = vec![];
    store.fan = room_for(store.fan);
    // A file of -o keeps what it holds until the result is sure. A merge of several files,
    // which writes as it reads, then goes to a scratch file first.
    let old = output.and_then(|name| std::fs::metadata(name).ok());
    let old = old.filter(|meta| meta.is_file());
    let old = old.map(|meta| (meta.dev(), meta.ino()));
    let kept = old.is_some();
    // The rows of a file that is sorted onto itself are nowhere else, so the result is whole
    // in a scratch file from the first byte that goes over them until the last.
    let itself = kept
        && files.iter().any(|name| match name == "-" {
            true => place(io::stdin().as_fd()) == old,
            false => std::fs::metadata(name).ok().map(|m| (m.dev(), m.ino())) == old,
        });
    if merge && !shared && (many || !kept) && files.len() <= store.fan {
        for file in std::mem::take(&mut files) {
            let (input, place) = input(&file, "cannot read")?;
            opened.push((file, input));
            places.push(place);
        }
    }
    let direct = !opened.is_empty() && (kept || streams(&places));
    let rest = if direct {
        vec![]
    } else {
        std::mem::take(&mut opened)
    };
    let files = files
        .into_iter()
        .map(|file| input(&file, "cannot read").map(|(input, _)| (file, input)));
    for file in rest.into_iter().map(Ok).chain(files) {
        let (file, mut input) = file?;
        while let Step::Full = rows
            .read(&mut *input, &order, most)
            .map_err(|e| failure("read", &file, e))?
        {
            if std::mem::take(&mut grows) {
                most = room();
                continue;
            }
            // Without the memory to go on, sort what there is.
            if rows.is_empty() {
                return Err(exhausted());
            }
            store.spill(&mut rows, &order, merge)?
        }
        if merge && many && !rows.is_empty() {
            store.spill(&mut rows, &order, true)?
        }
    }
    // Unless the output streams, no input is still being read by now.
    // Finish all scratch writes, and all that needs memory for each row,
    // before -o can truncate an input.
    let send: Sender = if direct {
        Box::new(store.direct(opened, &order)?)
    } else if store.spilled() {
        if !rows.is_empty() {
            store.spill(&mut rows, &order, merge)?
        }
        drop(rows);
        Box::new(store.prepare(&order)?)
    } else {
        Box::new(rows.prepare(&order, merge, true)?)
    };
    let mut size = 0;
    let send = |out: &mut dyn Write| {
        let mut out = Counted { out, size: 0 };
        let result = send(&mut out);
        size = out.size;
        result
    };
    let result = match output {
        // A signal that ends the program waits until the file has all of the rows.
        Some(path) if itself || direct && kept => {
            let whole = store.whole(send)?;
            let file = File::options().write(true).open(path);
            let file = file.map_err(|e| failure("open", path, e))?;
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
            let sent = whole.replace(file, &mut size);
            usual.restore()?;
            sent
        }
        // What sends the lines has its buffer. One more could find no memory.
        Some(path) => {
            let mut file = File::create(path).map_err(|e| failure("open", path, e))?;
            send(&mut file)
        }
        None => bu_io::stdout(|w| send(w)),
    };
    match result {
        // All other errors have their own text.
        Err(e) if e.raw_os_error().is_some() => {
            // The original finds out about a small output when it closes it.
            let action = if size > 4096 { "write" } else { "fflush" };
            let name = output.map_or("'standard output'".into(), bu_diag::input_name);
            Diagnostics("sort").error(
                format_args!("{action} failed: {name}: {}", bu_diag::file_error(&e)),
                2,
            );
            Err(io::Error::other("write error"))
        }
        result => result.map(|()| 0),
    }
}
