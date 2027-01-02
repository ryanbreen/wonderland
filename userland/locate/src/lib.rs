#![forbid(unsafe_code)]
use bu_opt::{Arg, Parsed, Spec};
use std::{
    ffi::OsString,
    io::{self, Write},
    process::ExitCode,
};

const HELP: &str = "Usage: locate [OPTION]... PATTERN...
       locate -S [OPTION]... [PATTERN]...
Find indexed names by substring, shell pattern, or regular expression.
  -d, --database PATH       Search a colon-separated list of databases.
  -i, --ignore-case         Fold letter case.
  -c, --count               Print the number of matches.
  -l, --limit N             Stop after N results.
  -r, --regex               Treat patterns as regular expressions.
  --regextype TYPE          Read them in the syntax that find names TYPE.
  -e, --existing            Require the path to exist now.
  -E, --non-existing        Require the path to be absent.
  -L, --follow              With -e or -E, test what a link points to.
  -P, -H, --nofollow        With -e or -E, test the link itself.
  -b, --basename            Search only the last path component.
  -w, --wholename           Search the complete name.
  -0, --null                Terminate paths with a zero byte.
  -A, --all                 Require every pattern to match.
  -p, --print               Print paths even when counting.
  -S, --statistics          Describe each database instead.
  --max-database-age DAYS   Warn about a database that is older than this.
  -m, --mmap, -s, --stdio   Accepted, and change nothing.
  --help                    Show this summary.
  --version                 Print the release.
";

const OPTIONS: &[Spec] = &[
    Spec::new("database", Some('d'), Arg::Required),
    Spec::new("ignore-case", Some('i'), Arg::Flag),
    Spec::new("count", Some('c'), Arg::Flag),
    Spec::new("limit", Some('l'), Arg::Required),
    Spec::new("regex", Some('r'), Arg::Flag),
    Spec::new("existing", Some('e'), Arg::Flag),
    Spec::new("non-existing", Some('E'), Arg::Flag),
    Spec::new("basename", Some('b'), Arg::Flag),
    Spec::new("wholename", Some('w'), Arg::Flag),
    Spec::new("null", Some('0'), Arg::Flag),
    Spec::new("all", Some('A'), Arg::Flag),
    Spec::new("print", Some('p'), Arg::Flag),
    Spec::new("statistics", Some('S'), Arg::Flag),
    Spec::new("follow", Some('L'), Arg::Flag),
    Spec::new("nofollow", Some('P'), Arg::Flag),
    Spec::short_only("nofollow", 'H'),
    Spec::new("max-database-age", None, Arg::Required),
    Spec::new("regextype", None, Arg::Required),
    Spec::new("mmap", Some('m'), Arg::Flag),
    Spec::new("stdio", Some('s'), Arg::Flag),
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", Some('v'), Arg::Flag),
];

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    let diag = bu_diag::Diagnostics("locate");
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
    if parsed.operands.is_empty() && !parsed.options.iter().any(|o| o.name == "statistics") {
        return diag.usage("pattern argument expected", 1);
    }
    match run(parsed) {
        Ok(status) => ExitCode::from(status),
        Err(e) => diag.error(e, 1),
    }
}

use bu_bytes::{ByteSlice, Unit};
use bu_regex::Regex;
use bu_time::{Timestamp, Zone};
use std::{
    ffi::OsStr,
    fs::{File, Metadata},
    io::{BufRead, BufReader, Read},
    num::IntErrorKind,
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

fn corrupt() -> io::Error {
    io::ErrorKind::InvalidData.into()
}

fn read_name(input: &mut impl BufRead, name: &mut Vec<u8>, prefix: &mut usize) -> io::Result<bool> {
    let mut b = [0];
    if input.read(&mut b)? == 0 {
        return Ok(false);
    }
    let delta = if b[0] == 128 {
        let mut long = [0; 2];
        input.read_exact(&mut long)?;
        i16::from_be_bytes(long)
    } else {
        b[0] as i8 as i16
    };
    *prefix = prefix
        .checked_add_signed(delta as isize)
        .filter(|&n| n <= name.len())
        .ok_or_else(corrupt)?;
    name.truncate(*prefix);
    if input.read_until(0, name)? == 0 || name.pop() != Some(0) {
        return Err(corrupt());
    }
    Ok(true)
}

enum Pattern<'a> {
    Regex(Box<Regex>),
    Glob(&'a [u8]),
    Text(Text<'a>),
}

/// A pattern without special characters, which a name has somewhere.
struct Text<'a> {
    units: Vec<Unit>,
    /// The same as bytes, if those are in a name just where the characters are.
    bytes: Option<&'a [u8]>,
}

impl<'a> Text<'a> {
    fn new(text: &'a [u8], fold: bool) -> Self {
        let bytes = match fold {
            true => text.is_ascii(),
            // No valid character starts within another one.
            false => std::str::from_utf8(text).is_ok(),
        };
        Self {
            units: units(text, fold),
            bytes: bytes.then_some(text),
        }
    }
    fn is_in(&self, name: &[u8], fold: bool) -> bool {
        match self.bytes {
            _ if self.units.is_empty() => true,
            Some(text) if !fold => has(name, text),
            Some(text) if name.is_ascii() => name
                .windows(text.len())
                .any(|part| part.eq_ignore_ascii_case(text)),
            _ => units(name, fold)
                .windows(self.units.len())
                .any(|part| part == self.units),
        }
    }
}

/// Whether a text is in a name. It is not empty.
fn has(mut name: &[u8], text: &[u8]) -> bool {
    while let Some(at) = bu_bytes::find_byte(name, text[0]) {
        name = &name[at..];
        if name.starts_with(text) {
            return true;
        }
        name = &name[1..];
    }
    false
}

fn units(text: &[u8], fold: bool) -> Vec<Unit> {
    text.units()
        .map(|u| match u {
            Unit::Scalar(c) if fold => Unit::Scalar(bu_regex::fold(c)),
            _ => u,
        })
        .collect()
}

impl Pattern<'_> {
    fn matches(&self, path: &[u8], fold: bool) -> io::Result<bool> {
        Ok(match self {
            Self::Regex(r) => r
                .is_match_bytes(path)
                .map_err(|_| io::Error::other("regex match failed"))?,
            Self::Glob(s) => bu_walk::matches_bytes(s, path, fold),
            Self::Text(text) => text.is_in(path, fold),
        })
    }
}

/// What -S says about the names of one database that match.
#[derive(Default)]
struct Statistics {
    names: u64,
    bytes: u64,
    spaces: u64,
    newlines: u64,
    high: u64,
}

impl Statistics {
    fn add(&mut self, name: &[u8]) {
        let count = |test: fn(&u8) -> bool| u64::from(name.iter().any(test));
        self.names += 1;
        self.bytes += name.len() as u64;
        self.spaces += count(|&b| b.is_ascii_whitespace() || b == 0x0b);
        self.newlines += count(|&b| b == b'\n');
        self.high += count(|&b| b >= 0x80);
    }

    fn print(
        &self,
        out: &mut impl Write,
        meta: &Metadata,
        patterns: bool,
        filtered: bool,
    ) -> io::Result<()> {
        let zone = Zone::load(std::env::var("TZ").ok().as_deref()).unwrap_or_else(|_| Zone::utc());
        let time = Timestamp::new(meta.mtime(), meta.mtime_nsec() as u32)
            .and_then(|time| zone.format(time, "%Y:%m:%d %H:%M:%S.%N %z"))
            .map_err(|_| io::Error::other("the time of the database is out of range"))?;
        writeln!(out, "Database was last modified at {time}")?;
        writeln!(out, "Locate database size: {} bytes", meta.len())?;
        let which = if patterns || filtered {
            "Matching"
        } else {
            "All"
        };
        writeln!(out, "{which} Filenames: {}", self.names)?;
        writeln!(
            out,
            "File names have a cumulative length of {} bytes.\n\
             Of those file names,\n\n\
             \t{} contain whitespace, \n\
             \t{} contain newline characters, \n\
             \tand {} contain characters with the high bit set.",
            self.bytes, self.spaces, self.newlines, self.high
        )?;
        if patterns {
        } else if filtered {
            writeln!(out, "Some filenames may have been filtered out, so we cannot compute the compression ratio.")?
        } else if self.bytes == 0 {
            writeln!(out, "Compression ratio is undefined")?
        } else {
            let (before, after) = (self.bytes as f64, meta.len() as f64);
            let ratio = 100.0 * (before - after) / before;
            writeln!(out, "Compression ratio {ratio:.2}% (higher is better)")?
        }
        writeln!(out)
    }
}

/// The number that `text` starts with. The reference reads no further.
fn limit(text: &OsStr) -> io::Result<usize> {
    let word = text.as_bytes().trim_ascii_start();
    let word = word.strip_prefix(b"+").unwrap_or(word);
    let digits = word.iter().take_while(|b| b.is_ascii_digit()).count();
    std::str::from_utf8(&word[..digits])
        .ok()
        .and_then(|digits| digits.parse().ok())
        .ok_or_else(|| {
            let text = bu_diag::option_value(text);
            io::Error::other(format!("invalid -l argument '{text}'"))
        })
}

fn days(text: &OsStr) -> io::Result<i64> {
    const OPTION: &str = "--max-database-age";
    if text.is_empty() {
        let text = format!("The argument for option {OPTION} must not be empty");
        return Err(io::Error::other(text));
    }
    let word = text.to_str().unwrap_or("x").trim_start();
    word.parse::<i64>().map_err(|e| {
        let reason = match e.kind() {
            IntErrorKind::PosOverflow | IntErrorKind::NegOverflow => {
                ": Numerical result out of range"
            }
            _ => "",
        };
        let text = bu_quote::locale(text);
        io::Error::other(format!(
            "Invalid argument {text} for option {OPTION}{reason}"
        ))
    })
}

const DATABASE: &str = "/var/cache/locate/locatedb";

fn run(p: Parsed) -> io::Result<u8> {
    let mut db = std::env::var_os("LOCATE_PATH").unwrap_or_default();
    let mut most = usize::MAX;
    let mut exists = None;
    let mut base = false;
    let mut follow = true;
    let mut oldest = 8;
    let mut syntax = "emacs";
    let has = |name| p.options.iter().any(|o| o.name == name);
    for o in &p.options {
        match (o.name, o.value) {
            ("database", Some(value)) => db = value.into(),
            ("limit", Some(value)) => most = limit(value)?,
            ("max-database-age", Some(value)) => oldest = days(value)?,
            ("regextype", Some(value)) => {
                syntax = value.to_str().unwrap_or("\u{fffd}");
                bu_regex::known_syntax(syntax).map_err(io::Error::other)?;
            }
            ("existing" | "non-existing", _) => exists = Some(o.name == "existing"),
            ("basename" | "wholename", _) => base = o.name == "basename",
            ("follow" | "nofollow", _) => follow = o.name == "follow",
            _ => (),
        }
    }
    let fold = has("ignore-case");
    let mut patterns = Vec::new();
    for arg in &p.operands {
        let s = arg.as_bytes();
        patterns.push(if has("regex") {
            Pattern::Regex(Box::new(
                bu_regex::in_syntax(syntax, s, fold, bu_nls::own_places)
                    .map_err(|e| io::Error::other(e.regcomp(s)))?,
            ))
        } else if s.iter().any(|c| b"*?[\\".contains(c)) {
            Pattern::Glob(s)
        } else {
            Pattern::Text(Text::new(s, fold))
        })
    }
    let mut out = io::BufWriter::new(bu_diag::FilterOutput);
    let mut hits = 0;
    let mut failed = false;
    let diag = bu_diag::Diagnostics("locate");
    let all = has("all") || patterns.is_empty();
    let statistics = has("statistics");
    let print = !has("count") && !statistics || has("print");
    let end = if has("null") { 0 } else { b'\n' };
    if patterns.is_empty() {
        // The reference counts all names then, whatever the limit is.
        most = usize::MAX;
    }
    for file in std::env::split_paths(&db) {
        if hits == most {
            break;
        }
        let file = if file.as_os_str().is_empty() {
            PathBuf::from(DATABASE)
        } else {
            file
        };
        let opened = if file == Path::new("-") {
            bu_sys::stdin_file()
        } else {
            File::open(&file)
        };
        let name = if file == Path::new("-") {
            OsStr::new("<stdin>")
        } else {
            file.as_os_str()
        };
        // One database that cannot be used leaves the others.
        let shown = bu_quote::locale(name);
        let (stream, meta) = match opened.and_then(|file| file.metadata().map(|meta| (file, meta)))
        {
            Ok(opened) => opened,
            Err(e) => {
                diag.error(bu_diag::labeled(&shown, e), 1);
                failed = true;
                continue;
            }
        };
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        let now = now.map_or(0, |now| now.as_secs() as i64);
        let age = (now - meta.mtime()) as f64 / 86_400.0;
        if oldest >= 0 && age > oldest as f64 {
            diag.error(
                format!("warning: database {shown} is more than {oldest} days old (actual age is {age:.1} days)"),
                1,
            );
        }
        let mut input = BufReader::new(bu_diag::Labeled::new(&shown, stream));
        let mut header = Vec::new();
        input.by_ref().take(10).read_to_end(&mut header)?;
        if header.len() < 10 {
            let text = format!("Old-format locate database {shown} is too short to be valid");
            return Err(io::Error::other(text));
        }
        if header != b"\0LOCATE02\0" {
            let text = format!("locate database {shown} is not in the LOCATE02 format");
            return Err(io::Error::other(text));
        }
        if statistics {
            out.write_all(b"Database ")?;
            out.write_all(name.as_bytes())?;
            writeln!(out, " is in the GNU LOCATE02 format.")?;
        }
        let mut found = Statistics::default();
        let mut name = Vec::new();
        let mut prefix = 0;
        let mut next = |name: &mut Vec<u8>| {
            read_name(&mut input, name, &mut prefix).map_err(|e| match e.kind() {
                io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof => {
                    io::Error::other(format!("locate database {shown} is corrupt or invalid"))
                }
                _ => e,
            })
        };
        while hits < most && next(&mut name)? {
            let text = if base {
                name.rsplit(|&c| c == b'/').next().unwrap()
            } else {
                &name
            };
            let mut matched = all;
            for pat in &patterns {
                matched = pat.matches(text, fold)?;
                if matched != all {
                    break;
                }
            }
            let path = Path::new(OsStr::from_bytes(&name));
            let there = || match follow {
                true => path.exists(),
                false => path.symlink_metadata().is_ok(),
            };
            if !matched || exists.is_some_and(|wanted| there() != wanted) {
                continue;
            }
            hits += 1;
            found.add(&name);
            if print {
                out.write_all(&name)?;
                out.write_all(&[end])?
            }
        }
        if statistics {
            found.print(&mut out, &meta, !patterns.is_empty(), exists.is_some())?;
        }
    }
    if has("count") {
        writeln!(out, "{hits}")?
    }
    out.flush()?;
    Ok(u8::from(hits == 0 && !statistics || failed))
}
