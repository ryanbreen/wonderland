#![forbid(unsafe_code)]
use bu_diag::Diagnostics;
use bu_human::{BlockSize, Display, Scale, Units};
use bu_nls::Numbers;
use bu_opt::{Arg, Spec};
use bu_quote::Style;
use bu_time::{Times, Timestamp, Zone};
use bu_sys::Status;
use bu_walk::{
    tree::{At, Event, Next},
    Follow, Options,
};
use std::{
    collections::{HashMap, HashSet},
    env,
    ffi::{OsStr, OsString},
    fs,
    io::{self, BufRead, Write},
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    process::ExitCode,
};

const DIAG: Diagnostics<'static> = Diagnostics("du");
const HELP: &str = "Usage: du [OPTION]... [FILE]...
Count space under each FILE, defaulting to the working directory.
  -a, --all               Include ordinary files
  -s, --summarize         Print just the totals of the operands
  -d, --max-depth=N       Stop reporting below depth N
  -c, --total             Append a combined total
  -S, --separate-dirs     Omit descendant directories from each count
  -x, --one-file-system   Do not cross a device boundary
  -l, --count-links       Charge every name of a hard-linked file
  -D, -H, --dereference-args  Follow links given as operands
  -L, --dereference       Follow links throughout the walk
  -P, --no-dereference    Measure links themselves
      --apparent-size     Use file lengths instead of allocated space
  -b, --bytes             Show apparent bytes
      --inodes            Count objects instead of space
  -B, --block-size=SIZE   Select display units
  -k, -m                  Use 1024 or 1048576 byte units
  -h, --human-readable    Choose binary units for each result
      --si                Choose decimal units
  -t, --threshold=SIZE    Keep counts >= SIZE (<= magnitude if negative)
      --exclude=GLOB      Skip matching paths
  -X, --exclude-from=FILE Load one exclusion per line
      --files0-from=FILE  Read NUL-separated names (- for stdin)
      --time[=WORD]       Include latest mtime, atime or ctime
      --time-style=STYLE  Use full-iso, long-iso, iso or +FORMAT
  -0, --null              End each result with NUL
      --help, --version   Show usage or release
";
const OPTIONS: &[Spec] = &[
    Spec::new("null", Some('0'), Arg::Flag),
    Spec::new("all", Some('a'), Arg::Flag),
    Spec::new("apparent-size", None, Arg::Flag),
    Spec::new("block-size", None, Arg::Required),
    Spec::short_value("-B", 'B'),
    Spec::new("bytes", Some('b'), Arg::Flag),
    Spec::new("total", Some('c'), Arg::Flag),
    Spec::new("max-depth", Some('d'), Arg::Required),
    Spec::new("files0-from", None, Arg::Required),
    Spec::new("-H", Some('H'), Arg::Flag),
    Spec::new("-k", Some('k'), Arg::Flag),
    Spec::new("-m", Some('m'), Arg::Flag),
    Spec::new("dereference-args", Some('D'), Arg::Flag),
    Spec::new("human-readable", Some('h'), Arg::Flag),
    Spec::new("inodes", None, Arg::Flag),
    Spec::new("dereference", Some('L'), Arg::Flag),
    Spec::new("count-links", Some('l'), Arg::Flag),
    Spec::new("no-dereference", Some('P'), Arg::Flag),
    Spec::new("separate-dirs", Some('S'), Arg::Flag),
    Spec::new("si", None, Arg::Flag),
    Spec::new("summarize", Some('s'), Arg::Flag),
    Spec::new("threshold", None, Arg::Required),
    Spec::short_value("-t", 't'),
    Spec::new("time", None, Arg::Optional),
    Spec::new("time-style", None, Arg::Required),
    Spec::new("exclude-from", Some('X'), Arg::Required),
    Spec::new("exclude", None, Arg::Required),
    Spec::new("one-file-system", Some('x'), Arg::Flag),
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", None, Arg::Flag),
];

#[derive(Default)]
struct Settings {
    walk: Options,
    patterns: Vec<OsString>,
    all: bool,
    separate: bool,
    links: bool,
    apparent: bool,
    inodes: bool,
    total: bool,
    null: bool,
    depth: Option<usize>,
    threshold: Option<(bool, u128)>,
    unit: Option<Units>,
    numbers: Option<Numbers>,
    time: Option<&'static str>,
    format: Vec<u8>,
    zone: Option<Zone>,
    times: Option<Times>,
}

#[derive(Default, Clone, Copy)]
struct Usage {
    count: u128,
    latest: Option<Timestamp>,
}
impl Usage {
    fn add(&mut self, other: Self) {
        self.count += other.count;
        self.latest = self.latest.max(other.latest);
    }
}

impl Settings {
    fn usage(&self, m: &Status) -> Usage {
        let count = if self.inodes {
            1
        } else if self.apparent {
            if m.is_file() || m.is_symlink() {
                m.st_size as u128
            } else {
                0
            }
        } else {
            m.st_blocks as u128 * 512
        };
        let latest = self.time.and_then(|field| {
            let (sec, ns) = match field {
                "atime" => (m.st_atime, m.st_atime_nsec),
                "ctime" => (m.st_ctime, m.st_ctime_nsec),
                _ => (m.st_mtime, m.st_mtime_nsec),
            };
            Timestamp::new(sec, ns as u32).ok()
        });
        Usage { count, latest }
    }
    fn report(&self, out: &mut impl Write, path: &Path, usage: Usage) -> io::Result<()> {
        let size = match (&self.unit, &self.numbers) {
            (Some(unit), Some(numbers)) if self.inodes => unit.count(usage.count, numbers),
            (Some(unit), Some(numbers)) => unit.format(usage.count, numbers),
            _ => usage.count.to_string().into_bytes(),
        };
        out.write_all(&size)?;
        out.write_all(b"\t")?;
        if let (Some(zone), Some(times), Some(time)) = (&self.zone, &self.times, usage.latest) {
            let stamp = zone.format_in(time, &self.format, times);
            out.write_all(&stamp.map_err(|_| io::Error::other("time out of range"))?)?;
            out.write_all(b"\t")?;
        }
        out.write_all(path.as_os_str().as_bytes())?;
        out.write_all(if self.null { b"\0" } else { b"\n" })
    }
    fn excluded(&self, path: &Path) -> bool {
        let path = path.as_os_str().as_bytes();
        self.patterns
            .iter()
            .any(|pattern| bu_walk::matches_path_suffix(pattern.as_bytes(), path, bu_nls::own_places))
    }
}

/// A directory whose files are being counted.
struct Level {
    /// Where its name ends in the path.
    end: usize,
    usage: Usage,
}

struct Count<'a, W> {
    settings: &'a Settings,
    out: &'a mut W,
    seen: HashSet<(u64, u64)>,
    total: Usage,
    /// The last directory that was entered, and the total without it.
    looked: (u64, u64),
    before: Usage,
    levels: Vec<Level>,
}
impl<W: Write> Count<'_, W> {
    /// Add what has been counted for a path to the directory above it, and print it.
    fn done(&mut self, path: &Path, usage: Usage, is_dir: bool) -> io::Result<()> {
        let settings = self.settings;
        if !is_dir || !settings.separate {
            if let Some(above) = self.levels.last_mut() {
                above.usage.add(usage);
            }
        }
        if (is_dir || settings.all || self.levels.is_empty())
            && settings.depth.is_none_or(|d| self.levels.len() <= d)
            && settings.threshold.is_none_or(|(negative, n)| {
                if negative {
                    usage.count <= n
                } else {
                    usage.count >= n
                }
            })
        {
            settings.report(self.out, path, usage)?;
        }
        Ok(())
    }
    /// The last directory has nothing more.
    fn leave(&mut self, path: &Path) -> io::Result<()> {
        let level = self.levels.pop();
        level.map_or(Ok(()), |level| self.done(path, level.usage, true))
    }
}

fn walk(
    settings: &Settings,
    paths: &[PathBuf],
    out: &mut impl Write,
    code: &mut u8,
) -> io::Result<()> {
    let (seen, total, looked, before, levels) = Default::default();
    let mut count = Count { settings, out, seen, total, looked, before, levels };
    // The lines of what came before go out first.
    let failed = |out: &mut dyn Write, code: &mut u8, path: &Path, action, err| {
        let _ = out.flush();
        let name = bu_quote::diagnostic(path);
        DIAG.error(format!("cannot {action} {name}: {}", bu_diag::file_error(&err)), 1);
        *code = 1;
    };
    for root in paths {
        if root.as_os_str().is_empty() {
            count.out.flush()?;
            DIAG.error("invalid zero-length file name", 1);
            *code = 1;
            continue;
        }
        if settings.excluded(root) {
            continue;
        }
        let options = Options { direct: true, reads: true, ..settings.walk };
        let mut device = None;
        let mut result = Ok(());
        let mut last = OsString::new();
        bu_walk::tree::walk(root, options, false, |path, at, event| {
            let follow = match settings.walk.follow {
                Follow::Logical => true,
                Follow::Arguments => device.is_none(),
                Follow::Physical => false,
            };
            if let Event::Opened(dev, ino) = event {
                if count.looked == (dev, ino) {
                    return Next::On;
                }
                // An automount point is another directory once it is open, and that one counts.
                count.levels.pop();
                count.total = count.before;
                if count.levels.is_empty() {
                    device = None;
                }
            }
            let entered = matches!(event, Event::Enter | Event::Opened(..));
            let is_last = |levels: &[Level]| levels.last().is_some_and(|level| level.end == path.as_os_str().len());
            match event {
                Event::Enter | Event::Opened(..) | Event::Leaf(_) => {
                    if device.is_some() && settings.excluded(path) {
                        return Next::Skip;
                    }
                    let status = match at {
                        At::Open(dir) => dir.metadata().map(|m| Status::from(&m)),
                        At::Name(entry) | At::Own(entry) if follow => entry.status_through(),
                        At::Name(entry) | At::Own(entry) => entry.status(),
                    };
                    #[cfg(test)]
                    tests::looked(path);
                    let m = match status {
                        Ok(m) => m,
                        Err(err) => {
                            failed(count.out, code, path, "access", err);
                            return Next::Skip;
                        }
                    };
                    let id = (m.st_dev, m.st_ino);
                    let first = *device.get_or_insert(m.st_dev);
                    if settings.walk.one_file_system && first != m.st_dev {
                        return Next::Skip;
                    }
                    if !settings.links
                        && (m.st_nlink > 1 || settings.walk.follow == Follow::Logical || paths.len() > 1)
                        && !count.seen.insert(id)
                    {
                        return Next::Skip;
                    }
                    let usage = settings.usage(&m);
                    (count.looked, count.before) = (id, count.total);
                    count.total.add(usage);
                    if entered && m.is_dir() {
                        let end = path.as_os_str().len();
                        count.levels.push(Level { end, usage });
                        return Next::On;
                    }
                    result = count.done(path, usage, m.is_dir());
                }
                Event::Unread(err) => {
                    failed(count.out, code, path, "read directory", err);
                    last = path.as_os_str().into();
                    if is_last(&count.levels) {
                        result = count.leave(path);
                    }
                }
                Event::Leave => result = count.leave(path),
                Event::Cycle if is_last(&count.levels) => {
                    count.levels.pop();
                    count.total = count.before;
                }
                Event::Cycle | Event::Protected => {}
            }
            if result.is_err() { Next::Stop } else { Next::Skip }
        });
        // The walk ends where a directory is not below the one above it any more.
        while let (Ok(()), Some(level)) = (&result, count.levels.last()) {
            let path = Path::new(OsStr::from_bytes(&last.as_bytes()[..level.end]));
            result = count.leave(path);
        }
        result?;
    }
    if settings.total {
        settings.report(count.out, Path::new("total"), count.total)?;
    }
    Ok(())
}

/// Whether the value of `option` is negative, and its size. It takes fewer forms than --block-size.
fn threshold(option: &str, value: &str) -> Result<(bool, u128), String> {
    let shown = format!("'{value}'");
    let number = value.trim_start_matches([' ', '\t', '\n', '\x0b', '\x0c', '\r']);
    let unsigned = number.strip_prefix(['+', '-']).unwrap_or(number);
    let prefixed = |prefix: [&str; 2], radix| {
        let digits = prefix.iter().find_map(|p| unsigned.strip_prefix(p))?;
        digits
            .starts_with(|c: char| c.is_digit(radix))
            .then_some((digits, radix))
    };
    let (digits, radix) = prefixed(["0x", "0X"], 16)
        .or_else(|| prefixed(["0b", "0B"], 2))
        .unwrap_or((unsigned, if unsigned.starts_with('0') { 8 } else { 10 }));
    let unit = digits.trim_start_matches(|c: char| c.is_digit(radix));
    let digits = &digits[..digits.len() - unit.len()];
    let mut letters = unit.chars();
    let power = match letters.next() {
        Some('k') => Some(0),
        Some('m') => Some(1),
        Some(c) => "KMGTPEZYRQ".find(c),
        None => None,
    };
    if digits.is_empty() && (power.is_none() || unit != value) {
        return Err(format!("invalid {option} argument {shown}"));
    }
    let scale = match (power, letters.as_str()) {
        _ if unit.is_empty() => 1,
        (Some(power), "" | "iB") => 1024_u128.pow(power as u32 + 1),
        (Some(power), "B") => 1000_u128.pow(power as u32 + 1),
        _ => return Err(format!("invalid suffix in {option} argument {shown}")),
    };
    let count = match digits {
        "" => Ok(1),
        _ => u128::from_str_radix(digits, radix),
    };
    let negative = number.starts_with('-');
    let most = i64::MAX as u128 + u128::from(negative);
    let size = count.ok().and_then(|count| count.checked_mul(scale));
    match size.filter(|&size| size <= most) {
        Some(0) if value.starts_with('-') => Err("invalid --threshold argument '-0'".into()),
        // Every size is at least zero.
        Some(0) => Ok((false, 0)),
        Some(size) => Ok((negative, size)),
        None => Err(format!("{option} argument {shown} too large")),
    }
}

fn input(file: &OsStr) -> io::Result<Box<dyn BufRead>> {
    if file == "-" {
        Ok(Box::new(io::stdin().lock()))
    } else {
        Ok(Box::new(io::BufReader::new(fs::File::open(file)?)))
    }
}

pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    if let Err(e) = bu_sys::default_sigpipe() {
        return DIAG.error(e, 1);
    }
    let args: Vec<_> = argv.skip(1).collect();
    let parsed = match bu_opt::getopt_long(OPTIONS, &args) {
        Ok(p) => p,
        Err(e) => return DIAG.usage(e, 1),
    };
    let mut settings = Settings::default();
    let mut summary = false;
    let mut files = None;
    let mut style = None;
    for opt in parsed.options {
        let raw = opt.value.unwrap_or_default();
        let value = match raw.to_str() {
            Some(v) => v,
            None if matches!(
                opt.name,
                "exclude" | "exclude-from" | "files0-from" | "time-style"
            ) =>
            {
                ""
            }
            None => {
                return DIAG.usage(
                    format!(
                        "invalid argument {} for '--{}'",
                        String::from_utf8(Style::Locale.quote_bytes(raw.as_bytes()))
                            .expect("locale quoting escapes invalid bytes"),
                        opt.name
                    ),
                    1,
                )
            }
        };
        match opt.name {
            "help" => return DIAG.help(HELP, 0),
            "version" => return DIAG.version(env!("CARGO_PKG_VERSION"), 0),
            "null" => settings.null = true,
            "all" => settings.all = true,
            "total" => settings.total = true,
            "separate-dirs" => settings.separate = true,
            "summarize" => summary = true,
            "max-depth" => match value.strip_prefix('-').map_or_else(
                || value.parse::<usize>(),
                |digits| digits.parse::<usize>().map(|_| 0),
            ) {
                Ok(depth) => settings.depth = Some(depth),
                Err(_) => {
                    return DIAG.usage(
                        format!(
                            "invalid maximum depth {}",
                            String::from_utf8(Style::Locale.quote_bytes(raw.as_bytes()))
                                .expect("locale quoting escapes invalid bytes")
                        ),
                        1,
                    )
                }
            },
            "dereference" => settings.walk.follow = Follow::Logical,
            "-H" | "dereference-args" => settings.walk.follow = Follow::Arguments,
            "no-dereference" => settings.walk.follow = Follow::Physical,
            "one-file-system" => settings.walk.one_file_system = true,
            "count-links" => settings.links = true,
            "inodes" => settings.inodes = true,
            "apparent-size" => settings.apparent = true,
            "bytes" => {
                settings.apparent = true;
                settings.unit = bu_human::parse("1").map(Units::from);
            }
            "-k" => settings.unit = bu_human::parse("1024").map(Units::from),
            "-m" => settings.unit = bu_human::parse("1048576").map(Units::from),
            "si" => settings.unit = Some(BlockSize::Human(Scale::Si).into()),
            "human-readable" => settings.unit = Some(BlockSize::Human(Scale::Iec).into()),
            "block-size" | "-B" => {
                let option = if opt.name == "-B" {
                    "-B"
                } else {
                    "--block-size"
                };
                match bu_human::size(option, raw) {
                    Ok(unit) => settings.unit = Some(unit),
                    Err(e) => return DIAG.error(e, 1),
                }
            }
            "threshold" | "-t" => {
                let name = if opt.name == "-t" {
                    "-t"
                } else {
                    "--threshold"
                };
                match threshold(name, value) {
                    Ok(threshold) => settings.threshold = Some(threshold),
                    Err(e) => return DIAG.error(e, 1),
                }
            }
            "exclude" => settings.patterns.push(raw.to_owned()),
            "exclude-from" => {
                match input(raw).and_then(|f| f.split(b'\n').collect::<io::Result<Vec<_>>>()) {
                    Ok(patterns) => settings.patterns.extend(
                        patterns
                            .into_iter()
                            .map(std::os::unix::ffi::OsStringExt::from_vec),
                    ),
                    Err(e) => {
                        let problem = bu_diag::file_error(&e);
                        return DIAG.usage(format!("{}: {problem}", bu_diag::input_name(raw)), 1);
                    }
                }
            }
            "files0-from" => files = Some(raw),
            "time" => {
                let choices: bu_choice::Choices =
                    &[&["atime", "access", "use"], &["ctime", "status"]];
                settings.time = Some(match opt.value {
                    None => "mtime",
                    // Two more words for the default, which a message does not list.
                    Some(_) if matches!(value, "mtime" | "modification") => "mtime",
                    Some(_) => match bu_choice::choose("--time", raw, choices) {
                        Ok(time) => time,
                        Err(e) => return DIAG.usage(e, 1),
                    },
                })
            }
            "time-style" => style = Some(raw.to_owned()),
            _ => unreachable!(),
        }
    }
    if settings.inodes && settings.apparent {
        let text = "warning: options --apparent-size and -b are ineffective with --inodes";
        DIAG.error(text, 0);
    }
    if summary {
        if settings.all {
            return DIAG.usage("cannot both summarize and show all entries", 1);
        }
        if let Some(d) = settings.depth {
            if d > 0 {
                return DIAG.usage(
                    format!("warning: summarizing conflicts with --max-depth={d}"),
                    1,
                );
            }
            DIAG.error("warning: summarizing is the same as using --max-depth=0", 0);
        }
        settings.depth = Some(0);
    }
    if settings.unit.is_none() {
        let vars: HashMap<_, _> = env::vars_os().collect();
        settings.unit =
            Some(Display::Du.resolve(|k| vars.get(OsStr::new(k)).and_then(|s| s.to_str())));
    }
    settings.numbers = settings.unit.as_ref().map(Units::numbers);
    if settings.time.is_some() {
        settings.times = Some(Times::current());
        settings.zone =
            Some(Zone::load(env::var("TZ").ok().as_deref()).unwrap_or_else(|_| Zone::utc()));
        let env_style = env::var_os("TIME_STYLE");
        let style = match style.as_deref() {
            Some(option) => option.as_bytes(),
            None => {
                // Only the shared environment variable accepts ls conventions.
                let mut value = env_style
                    .as_deref()
                    .unwrap_or(OsStr::new("locale"))
                    .as_bytes();
                if value == b"locale" {
                    value = b"long-iso";
                }
                while let Some(rest) = value.strip_prefix(b"posix-") {
                    value = rest;
                }
                value
            }
        };
        let styles: bu_choice::Choices = &[&["full-iso"], &["long-iso"], &["iso"]];
        settings.format = match style.strip_prefix(b"+") {
            Some(format) => format,
            None => match bu_choice::choose("time style", OsStr::from_bytes(style), styles) {
                Ok("full-iso") => b"%F %T.%N %z".as_slice(),
                Ok("long-iso") => b"%F %R",
                Ok(_) => b"%F",
                Err(e) => return DIAG.usage(e, 1),
            },
        }
        .to_owned();
    }
    let mut paths: Vec<PathBuf> = parsed.operands.into_iter().map(PathBuf::from).collect();
    let mut status = 0;
    if let Some(file) = files {
        if !paths.is_empty() {
            return DIAG.usage(
                format!(
                    "extra operand {}\nfile operands cannot be combined with --files0-from",
                    bu_quote::locale(&paths[0])
                ),
                1,
            );
        }
        let reader = match input(file) {
            Ok(f) => f,
            Err(e) => {
                return DIAG.error(
                    format!(
                        "cannot open {} for reading: {}",
                        bu_quote::diagnostic(file),
                        bu_diag::file_error(&e)
                    ),
                    1,
                )
            }
        };
        for (index, entry) in reader.split(0).enumerate() {
            match entry {
                Ok(path) if path.is_empty() => {
                    DIAG.error(
                        format!(
                            "{}:{}: invalid zero-length file name",
                            bu_diag::input_name(file),
                            index + 1
                        ),
                        1,
                    );
                    status = 1;
                }
                Ok(path) if path == b"-" && file == "-" => {
                    let text = "when reading file names from stdin, no file name of '-' allowed";
                    DIAG.error(text, 1);
                    status = 1;
                }
                Ok(path) => paths.push(PathBuf::from(OsStr::from_bytes(&path))),
                Err(e) => {
                    let problem = bu_diag::file_error(&e);
                    let name = bu_diag::input_name(file);
                    return DIAG.error(format!("{name}: read error: {problem}"), 1);
                }
            }
        }
    } else if paths.is_empty() {
        paths.push(".".into());
    }
    let result = bu_diag::stdout(|out| walk(&settings, &paths, out, &mut status));
    DIAG.finish(result, status)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    thread_local! {
        /// A directory, and another one that takes its place once it has been looked at.
        static EXCHANGE: RefCell<Option<[PathBuf; 2]>> = const { RefCell::new(None) };
    }
    pub(super) fn looked(path: &Path) {
        if let Some([_, other]) = EXCHANGE.with_borrow_mut(|pair| pair.take_if(|pair| pair[0] == path)) {
            fs::rename(path, other.with_extension("before")).unwrap();
            fs::rename(other, path).unwrap();
        }
    }

    /// As an automount point, which is an operand or below one, and is given once or twice.
    #[test]
    fn what_was_opened_counts() -> io::Result<()> {
        let root = env::temp_dir().join(format!("du-opened-{}", std::process::id()));
        fs::create_dir(&root)?;
        let result = (|| {
            for (i, (place, twice)) in [("", false), ("", true), ("point", false)].into_iter().enumerate() {
                let (top, other) = (root.join(format!("top{i}")), root.join(format!("other{i}")));
                let point = top.join(place);
                fs::create_dir_all(&point)?;
                fs::create_dir_all(other.join("sub"))?;
                fs::write(other.join("sub/file"), "")?;
                let old = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1000);
                for name in ["sub/file", "sub", ""] {
                    fs::File::open(other.join(name))?.set_modified(old)?;
                }
                EXCHANGE.set(Some([point.clone(), other]));
                let mut settings = Settings { inodes: true, total: true, depth: Some(0), ..Settings::default() };
                if place.is_empty() {
                    settings.time = Some("mtime");
                    settings.format = b"%s".into();
                    (settings.zone, settings.times) = (Some(Zone::utc()), Some(Times::current()));
                }
                // The folder that was opened is on the same device, so this changes nothing.
                settings.walk.one_file_system = true;
                let (mut out, mut status) = (Vec::new(), 0);
                let paths = vec![top.clone(); 1 + usize::from(twice)];
                walk(&settings, &paths, &mut out, &mut status)?;
                let usage = if place.is_empty() { "3\t1000" } else { "4" };
                let expected = format!("{usage}\t{}\n{usage}\ttotal\n", top.display());
                assert_eq!((String::from_utf8_lossy(&out), status), (expected.into(), 0), "{place} {twice}");
            }
            Ok(())
        })();
        fs::remove_dir_all(&root)?;
        result
    }
}
