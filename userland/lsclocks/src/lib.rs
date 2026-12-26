//! lsclocks(1) of util-linux 2.42.4, from its manual page and its output.
#![forbid(unsafe_code)]
use bu_diag::Diagnostics;
use bu_opt::{Arg, Parsed, Spec};
use bu_table::{Column, Format, Table};
use bu_time::{Timestamp, Zone};
use std::{
    ffi::{OsStr, OsString},
    fs::{self, File},
    io::{self, Write},
    os::{fd::AsRawFd, unix::ffi::OsStrExt},
    path::Path,
    process::ExitCode,
};

const COLUMNS: [Column; 10] = [
    Column::text("TYPE"),
    Column::number("ID", 0),
    Column::text("CLOCK"),
    Column::text("NAME"),
    Column::number("TIME", 0),
    right("ISO_TIME"),
    right("RESOL"),
    Column::number("RESOL_RAW", 0),
    right("REL_TIME"),
    Column::number("NS_OFFSET", 0),
];
const USUAL: &[u8] = b"ID,NAME,TYPE,TIME,RESOL,ISO_TIME";
/// The clocks of clock_gettime(2), by their numbers.
const SYSTEM: [(i32, &str); 9] = [
    (0, "realtime"),
    (1, "monotonic"),
    (4, "monotonic-raw"),
    (5, "realtime-coarse"),
    (6, "monotonic-coarse"),
    (7, "boottime"),
    (8, "realtime-alarm"),
    (9, "boottime-alarm"),
    (11, "tai"),
];

const fn right(name: &'static str) -> Column {
    Column { right: true, ..Column::text(name) }
}

/// Seconds and nanoseconds.
type Time = [i64; 2];

struct Clock {
    kind: &'static str,
    id: Option<i32>,
    label: OsString,
    name: OsString,
    time: Option<Time>,
    resolution: Option<Time>,
}

fn label(name: &str) -> String {
    format!("CLOCK_{}", name.to_ascii_uppercase().replace('-', "_"))
}
fn number([seconds, nanos]: Time) -> String {
    format!("{seconds}.{nanos:09}")
}
/// A time in UTC, whatever zone the machine is in.
fn iso([seconds, nanos]: Time) -> String {
    let time = u32::try_from(nanos).ok().and_then(|nanos| Timestamp::new(seconds, nanos).ok());
    time.and_then(|time| Zone::utc().format(time, "%Y-%m-%dT%H:%M:%S.%N+00:00").ok()).unwrap_or_default()
}
/// How long a clock has run, in years of 365.25 days. A part that is 0 is left out.
fn relative([seconds, nanos]: Time) -> String {
    const DAY: i64 = 86400;
    const YEAR: i64 = DAY * 1461 / 4;
    let days = seconds % YEAR / DAY;
    let rest = seconds % YEAR % DAY;
    let parts = [
        (seconds / YEAR, "y", 0),
        (days, "d", 3),
        (rest / 3600, "h", 2),
        (rest / 60 % 60, "m", 2),
        (rest % 60, "s", 2),
        (nanos, "ns", 9),
    ];
    let shown = parts.iter().filter(|(part, ..)| *part != 0);
    let words: Vec<_> = shown.map(|(part, unit, width)| format!("{part:>width$}{unit}")).collect();
    words.join(" ").trim_start().to_owned()
}
fn resolution([seconds, nanos]: Time) -> String {
    match (seconds, nanos) {
        (1.., _) => format!("{seconds}s"),
        _ if nanos % 1_000_000 == 0 => format!("{}ms", nanos / 1_000_000),
        _ if nanos % 1000 == 0 => format!("{}us", nanos / 1000),
        _ => format!("{nanos}ns"),
    }
}

impl Clock {
    fn system(id: i32, name: &str) -> Option<Self> {
        let [time, resolution] = bu_sys::util::clock(id).ok()?;
        Some(Self {
            kind: "sys",
            id: Some(id),
            label: label(name).into(),
            name: name.into(),
            time: Some(time),
            resolution: Some(resolution),
        })
    }

    /// The clock of an open device, such as that of a network card. A device without one is
    /// shown with nothing.
    fn dynamic(path: &OsStr, file: &File) -> Self {
        let read = bu_sys::util::clock((!file.as_raw_fd() << 3) | 3).ok();
        let [time, resolution] = [0, 1].map(|at| read.map(|read| read[at]));
        Self { kind: "ptp", id: None, label: path.into(), name: path.into(), time, resolution }
    }

    fn hardware(path: &OsStr, file: &File) -> Result<Self, String> {
        let time = read_rtc(file).map_err(|e| {
            let path = path.to_string_lossy();
            format!("ioctl(RTC_RD_NAME) to {path} to read the time failed: {}", bu_diag::file_error(&e))
        })?;
        let time = Some([time, 0]);
        Ok(Self { kind: "rtc", id: None, label: path.into(), name: path.into(), time, resolution: None })
    }

    fn process(pid: i32) -> Result<Self, String> {
        // A clock has 29 bits for the process. Linux gives no PID that needs more.
        let clock = if pid < 1 << 28 {
            bu_sys::util::clock((!pid << 3) | 2)
        } else {
            Err(io::ErrorKind::InvalidInput.into())
        };
        let failed = |e: io::Error| {
            // The clock of a process that is not there is no clock (clock_gettime(2)).
            let gone = e.kind() == io::ErrorKind::InvalidInput && bu_sys::process_gone(pid);
            let reason = if gone { "No such process".into() } else { bu_diag::file_error(&e).to_string() };
            format!("Could not get CPU clock of process {pid}: {reason}")
        };
        let [time, resolution] = clock.map_err(failed)?;
        let name = pid.to_string().into();
        let (time, resolution) = (Some(time), Some(resolution));
        Ok(Self { kind: "cpu", id: None, label: OsString::new(), name, time, resolution })
    }

    fn cell(&self, column: &Column, offsets: &str) -> Vec<u8> {
        let text = match column.name {
            "TYPE" => self.kind.into(),
            "ID" => self.id.map(|id| id.to_string()).unwrap_or_default(),
            "CLOCK" => return self.label.as_bytes().to_vec(),
            "NAME" => return self.name.as_bytes().to_vec(),
            "TIME" => self.time.map(number).unwrap_or_default(),
            "ISO_TIME" => self.time.map(iso).unwrap_or_default(),
            "RESOL" => self.resolution.map(resolution).unwrap_or_default(),
            "RESOL_RAW" => self.resolution.map(number).unwrap_or_default(),
            "REL_TIME" => self.time.map(relative).unwrap_or_default(),
            _ if self.id.is_none() => String::new(),
            _ => offset(offsets, &self.name).unwrap_or_default(),
        };
        text.into_bytes()
    }
}

/// By how many seconds a time namespace moves a clock (time_namespaces(7)).
fn offset(offsets: &str, name: &OsStr) -> Option<String> {
    let mut found = offsets.lines().map(str::split_ascii_whitespace);
    found.find_map(|mut words| if words.next()? == name { words.next().map(str::to_owned) } else { None })
}

/// The message to end with, or None where the original says nothing.
type Failure = Option<String>;

type Add<'a> = &'a mut dyn FnMut(&OsStr, &File) -> Result<(), Failure>;

/// The devices in /dev whose names start so, and after them the ones that were asked for.
fn devices(start: &str, search: bool, asked: &[&OsStr], add: Add) -> Result<(), Failure> {
    let entries = if search { fs::read_dir("/dev").ok() } else { None };
    let names = entries.into_iter().flatten().flatten().map(|entry| entry.file_name());
    let mut names: Vec<_> = names.filter(|name| name.as_bytes().starts_with(start.as_bytes())).collect();
    names.sort();
    for name in names {
        let path = Path::new("/dev").join(name);
        // Who may not read a clock that was only found does not see it.
        if let Ok(file) = File::open(&path) {
            add(path.as_os_str(), &file)?;
        }
    }
    // The original shows the last one that was asked for first.
    for path in asked.iter().rev() {
        let failed = |e| format!("Could not open {}: {}", path.to_string_lossy(), bu_diag::file_error(&e));
        add(path, &File::open(path).map_err(failed)?)?;
    }
    Ok(())
}

fn columns(parsed: &Parsed) -> Result<Vec<Column>, Failure> {
    let find = |word: &[u8]| COLUMNS.into_iter().find(|column| column.name.as_bytes().eq_ignore_ascii_case(word));
    if parsed.options.iter().any(|option| option.name == "output-all") {
        return Ok(COLUMNS.to_vec());
    }
    let list = parsed.options.iter().rev().find(|option| option.name == "output").and_then(|option| option.value);
    let usual = std::env::var_os("LSCLOCKS_COLUMNS");
    let usual = usual.as_deref().map_or(USUAL, OsStr::as_bytes);
    let Some(list) = list.map(OsStr::as_bytes) else { return bu_table::list(usual, find) };
    let Some(more) = list.strip_prefix(b"+") else { return bu_table::list(list, find) };
    let mut columns = bu_table::list(usual, find)?;
    columns.extend(bu_table::list(more, find)?);
    Ok(columns)
}

fn run(parsed: &Parsed) -> Result<(), Failure> {
    let failed = |e: io::Error| Some(bu_diag::file_error(&e).to_string());
    let has = |name| parsed.options.iter().any(|option| option.name == name);
    let values = |name| parsed.options.iter().filter(move |option| option.name == name).filter_map(|option| option.value);
    let pid = |value: &OsStr| {
        bu_intarg::decimal(value, 1, i32::MAX.into())
            .map(|pid| pid as i32)
            .map_err(|bad| bu_intarg::message("invalid PID argument", value, bad))
    };
    let pids = values("cpu-clock").map(pid).collect::<Result<Vec<_>, _>>()?;
    let mut out = bu_sys::stdout();
    if let Some(wanted) = values("time").next_back() {
        let is = |(id, name): &&(i32, &str)| {
            [id.to_string(), (*name).to_owned(), label(name)].iter().any(|known| wanted == known.as_str())
        };
        let clock = SYSTEM.iter().find(is).and_then(|(id, name)| Clock::system(*id, name));
        let time = clock.and_then(|clock| clock.time).ok_or(format!("Unknown clock: {}", wanted.to_string_lossy()))?;
        return writeln!(out, "{}", number(time)).and_then(|()| out.flush()).map_err(failed);
    }
    let columns = columns(parsed)?;
    let mut clocks: Vec<_> = SYSTEM.iter().filter_map(|(id, name)| Clock::system(*id, name)).collect();
    let asked: Vec<_> = values("dynamic-clock").collect();
    devices("ptp", !has("no-discover-dynamic"), &asked, &mut |path, file| {
        clocks.push(Clock::dynamic(path, file));
        Ok(())
    })?;
    let asked: Vec<_> = values("rtc").collect();
    devices("rtc", !has("no-discover-rtc"), &asked, &mut |path, file| {
        clocks.push(Clock::hardware(path, file)?);
        Ok(())
    })?;
    for pid in pids.into_iter().rev() {
        clocks.push(Clock::process(pid)?);
    }
    let offsets = fs::read_to_string("/proc/self/timens_offsets").unwrap_or_default();
    let row = |clock: &Clock| columns.iter().map(|column| clock.cell(column, &offsets)).collect();
    let rows = clocks.iter().map(row).collect();
    let format = match () {
        _ if has("raw") => Format::Raw,
        _ if has("json") => Format::Json,
        _ => Format::Table,
    };
    let table = Table { name: "clocks", columns, rows, ..Table::default() };
    table.print(&mut out, format, !has("noheadings")).and_then(|()| out.flush()).map_err(failed)
}

/// The time of a hardware clock (rtc(4)), taken for UTC.
#[cfg(any(target_os = "linux", target_os = "breenix"))]
fn read_rtc(file: &File) -> io::Result<i64> {
    use std::os::fd::AsFd;
    let [s, m, h, d, month, year, ..] = bu_sys::klog::rtc_read(file.as_fd())?;
    let text = format!("{:04}-{:02}-{d:02} {h:02}:{m:02}:{s:02}", i64::from(year) + 1900, i64::from(month) + 1);
    let start = Timestamp::new(0, 0).map_err(|_| io::ErrorKind::InvalidData)?;
    let time = Zone::utc().parse(&text, start).map_err(|_| io::ErrorKind::InvalidData)?;
    Ok(time.seconds())
}
#[cfg(not(any(target_os = "linux", target_os = "breenix")))]
fn read_rtc(_file: &File) -> io::Result<i64> {
    Err(io::ErrorKind::Unsupported.into())
}

const HELP: &str = "Usage: lsclocks [OPTION]...
List the clocks of the system, with the time and the resolution of each.
  -J, --json                Write JSON
  -n, --noheadings          Leave out the column names
  -o, --output LIST         Show these columns, or with a leading + add them to the usual ones
      --output-all          Show every column
  -r, --raw                 Separate the values with one space
  -t, --time CLOCK          Show only the time of this clock of the system
      --no-discover-dynamic Do not look for clocks of network cards and such in /dev
  -d, --dynamic-clock PATH  Show the clock of this device too
      --no-discover-rtc     Do not look for hardware clocks in /dev
  -x, --rtc PATH            Show this hardware clock too
  -c, --cpu-clock PID       Show the processor time of this process too
  -h, --help                Show this summary
  -V, --version             Show the release
Columns: TYPE, ID, CLOCK, NAME, TIME, ISO_TIME, RESOL, RESOL_RAW, REL_TIME, and NS_OFFSET
";
const OPTIONS: &[Spec] = &[
    Spec::new("json", Some('J'), Arg::Flag),
    Spec::new("noheadings", Some('n'), Arg::Flag),
    Spec::new("output", Some('o'), Arg::Required),
    Spec::new("output-all", None, Arg::Flag),
    Spec::new("raw", Some('r'), Arg::Flag),
    Spec::new("time", Some('t'), Arg::Required),
    Spec::new("no-discover-dynamic", None, Arg::Flag),
    Spec::new("no-discover-rtc", None, Arg::Flag),
    Spec::new("dynamic-clock", Some('d'), Arg::Required),
    Spec::new("cpu-clock", Some('c'), Arg::Required),
    Spec::new("rtc", Some('x'), Arg::Required),
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("version", Some('V'), Arg::Flag),
];

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let diag = Diagnostics("lsclocks");
    let args: Vec<_> = argv.skip(1).collect();
    let (parsed, end) = bu_opt::getopt_partial(OPTIONS, &args);
    match parsed.options.iter().find(|o| matches!(o.name, "help" | "version")).map(|o| o.name) {
        Some("help") => return diag.help(HELP, 0),
        Some(_) => return diag.version(env!("CARGO_PKG_VERSION"), 0),
        None => {}
    }
    if let Err(e) = end {
        return diag.usage_os(&e, 1);
    }
    if !parsed.operands.is_empty() {
        // The original gives no reason.
        bu_sys::eprintln!("Try 'lsclocks --help' for more information.");
        return ExitCode::FAILURE;
    }
    match run(&parsed) {
        Ok(()) => ExitCode::SUCCESS,
        Err(Some(message)) => diag.error(message, 1),
        Err(None) => ExitCode::FAILURE,
    }
}

#[cfg(test)]
mod tests;
