#![forbid(unsafe_code)]
use bu_diag::Diagnostics;
use bu_human::{BlockSize, Display, Scale, Units};
use bu_nls::Numbers;
use bu_opt::{Arg, Spec};
use bu_quote::Style;
use bu_time::{Times, Timestamp, Zone};
use bu_walk::{Disk, Event, FileSystem, Follow, Node, Options};
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    env,
    ffi::{OsStr, OsString},
    fs::{self, Metadata},
    io::{self, BufRead, Write},
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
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
    fn usage(&self, m: &Metadata) -> Usage {
        let count = if self.inodes {
            1
        } else if self.apparent {
            if m.is_file() || m.is_symlink() {
                u128::from(m.len())
            } else {
                0
            }
        } else {
            u128::from(m.blocks()) * 512
        };
        let latest = self.time.and_then(|field| {
            let (sec, ns) = match field {
                "atime" => (m.atime(), m.atime_nsec()),
                "ctime" => (m.ctime(), m.ctime_nsec()),
                _ => (m.mtime(), m.mtime_nsec()),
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

// Keep the metadata used to decide descent, so accounting sees that same inode.
struct Scan<'a> {
    settings: &'a Settings,
    current: RefCell<Option<Metadata>>,
    duplicate: Cell<bool>,
}
impl FileSystem for Scan<'_> {
    fn stat(&self, path: &Path, follow: bool) -> io::Result<Node> {
        let m = if follow {
            bu_walk::far::metadata(path)?
        } else {
            bu_walk::far::symlink_metadata(path)?
        };
        let node = Node {
            dev: m.dev(),
            ino: m.ino(),
            directory: m.is_dir(),
            symlink: m.is_symlink(),
        };
        self.current.replace(Some(m));
        Ok(node)
    }
    fn children(&self, path: &Path) -> io::Result<Vec<PathBuf>> {
        // No descendants means the next event is this directory's Leave.
        if self.duplicate.get() {
            return Ok(Vec::new());
        }
        let mut children = Disk.children(path)?;
        children.retain(|p| !self.settings.excluded(p));
        Ok(children)
    }
}

fn walk(
    settings: &Settings,
    paths: &[PathBuf],
    out: &mut impl Write,
    status: &mut u8,
) -> io::Result<()> {
    let mut seen = HashSet::new();
    let mut total = Usage::default();
    let scan = Scan {
        settings,
        current: RefCell::new(None),
        duplicate: Cell::new(false),
    };
    for root in paths {
        if settings.excluded(root) {
            continue;
        }
        let mut stack: Vec<Usage> = Vec::new();
        let mut result = Ok(());
        let options = Options {
            unsorted: true,
            ..settings.walk
        };
        bu_walk::walk(&scan, root, options, |path, event| {
            if result.is_err() {
                return;
            }
            let (usage, is_dir) = match event {
                Err(err) => {
                    let name = bu_quote::diagnostic(path);
                    let action = if bu_walk::far::is_dir(path) {
                        "read directory"
                    } else {
                        "access"
                    };
                    DIAG.error(
                        format!("cannot {action} {name}: {}", bu_diag::file_error(&err)),
                        1,
                    );
                    *status = 1;
                    return;
                }
                Ok(Event::Enter | Event::Leaf(_)) => {
                    let m = scan.current.take().expect("fresh metadata");
                    if !settings.links
                        && (m.nlink() > 1
                            || settings.walk.follow == Follow::Logical
                            || paths.len() > 1)
                        && !seen.insert((m.dev(), m.ino()))
                    {
                        scan.duplicate.set(m.is_dir());
                        return;
                    }
                    let usage = settings.usage(&m);
                    total.add(usage);
                    if m.is_dir() {
                        stack.push(usage);
                        return;
                    }
                    (usage, false)
                }
                Ok(Event::Leave) if scan.duplicate.replace(false) => return,
                Ok(Event::Leave) => (stack.pop().expect("entered directory"), true),
                Ok(Event::Cycle | Event::Boundary | Event::Protected) => return,
            };
            if !is_dir || !settings.separate {
                if let Some(parent) = stack.last_mut() {
                    parent.add(usage);
                }
            }
            if (is_dir || settings.all || stack.is_empty())
                && settings.depth.is_none_or(|d| stack.len() <= d)
                && settings.threshold.is_none_or(|(negative, n)| {
                    if negative {
                        usage.count <= n
                    } else {
                        usage.count >= n
                    }
                })
            {
                result = settings.report(out, path, usage);
            }
        });
        result?;
    }
    if settings.total {
        settings.report(out, Path::new("total"), total)?;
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
