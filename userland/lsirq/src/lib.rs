//! lsirq(1) of util-linux 2.41.5, with -i as 2.42.4 has it, and irqtop(1) of 2.42.4, from their
//! manual pages and their output. The counters are those of proc_interrupts(5) and
//! proc_softirqs(5).
#![forbid(unsafe_code)]
use bu_diag::Diagnostics;
use bu_opt::{Arg, Parsed, Spec};
use bu_table::{Column, Format, Table};
use std::{
    cmp::Ordering,
    ffi::{OsStr, OsString},
    fs::File,
    io::{Read, Write},
    os::unix::ffi::OsStrExt,
    path::Path,
    process::ExitCode,
    time::Duration,
};
mod top;

/// What the kernel calls the soft interrupts, whose table names none.
const SOFT: [(&[u8], &str); 10] = [
    (b"HI", "high priority tasklet softirq"),
    (b"TIMER", "timer softirq"),
    (b"NET_TX", "network transmit softirq"),
    (b"NET_RX", "network receive softirq"),
    (b"BLOCK", "block device softirq"),
    (b"IRQ_POLL", "IO poll softirq"),
    (b"TASKLET", "normal priority tasklet softirq"),
    (b"SCHED", "schedule softirq"),
    (b"HRTIMER", "high resolution timer softirq"),
    (b"RCU", "RCU softirq"),
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Key {
    Irq,
    Total,
    Delta,
    Name,
}
impl Key {
    fn named(word: &[u8]) -> Option<Self> {
        let all = [(Self::Irq, "IRQ"), (Self::Total, "TOTAL"), (Self::Delta, "DELTA"), (Self::Name, "NAME")];
        all.into_iter().find(|(_, name)| name.as_bytes().eq_ignore_ascii_case(word)).map(|(key, _)| key)
    }

    fn column(self) -> Column {
        match self {
            Self::Irq => Column { right: true, ..Column::text("IRQ") },
            Self::Total => Column::number("TOTAL", 0),
            Self::Delta => Column::number("DELTA", 0),
            Self::Name => Column::text("NAME"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Interrupt {
    id: Vec<u8>,
    name: Vec<u8>,
    total: u64,
    /// The number of each processor that is counted, and its counter.
    counts: Vec<(u32, u64)>,
    /// How many came since the last reading.
    delta: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Processor {
    number: u32,
    total: u64,
    delta: u64,
}

/// The counters of one reading.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Reading {
    cpus: Vec<Processor>,
    rows: Vec<Interrupt>,
}

/// Processors, as FIRST, LAST, and STEP.
type CpuList = Vec<(u32, u32, u32)>;

fn cpu_list(text: &str) -> Option<CpuList> {
    // A plain run of digits: str::parse alone would take a leading plus.
    let number = |word: &str| word.bytes().all(|b| b.is_ascii_digit()).then(|| word.parse().ok())?;
    let item = |item: &str| {
        let Some((first, rest)) = item.split_once('-') else { return number(item).map(|cpu| (cpu, cpu, 1)) };
        let (last, step) = rest.split_once(':').unwrap_or((rest, "1"));
        let range = (number(first)?, number(last)?, number(step)?);
        (range.0 <= range.1 && range.2 > 0).then_some(range)
    };
    text.split(',').map(item).collect()
}

fn words(text: &[u8]) -> impl Iterator<Item = &[u8]> {
    text.split(u8::is_ascii_whitespace).filter(|word| !word.is_empty())
}

impl Reading {
    /// Add up the counters of the processors in `list`, or of all of them. None is a text that is
    /// not such a table.
    fn parse(data: &[u8], soft: bool, list: Option<&CpuList>) -> Option<Self> {
        let mut lines = data.split(|&b| b == b'\n');
        let number = |word: &[u8]| std::str::from_utf8(word.strip_prefix(b"CPU")?).ok()?.parse().ok();
        // The numbers that the first line gives: a processor that is off has no column.
        let numbers = words(lines.next()?).map(number).collect::<Option<Vec<u32>>>()?;
        if numbers.is_empty() {
            return None;
        }
        let wanted = |cpu: u32| {
            let holds = |&(first, last, step): &(u32, u32, u32)| {
                (first..=last).contains(&cpu) && (cpu - first).is_multiple_of(step)
            };
            list.is_none_or(|list| list.iter().any(holds))
        };
        let mut cpus: Vec<_> = numbers.iter().map(|&number| Processor { number, total: 0, delta: 0 }).collect();
        let mut rows = Vec::new();
        for line in lines {
            let Some(colon) = line.iter().position(|&b| b == b':') else { continue };
            let id = line[..colon].trim_ascii().to_vec();
            let mut rest = words(&line[colon + 1..]).peekable();
            let (mut total, mut counts) = (0u64, Vec::new());
            for cpu in &mut cpus {
                // Some rows have fewer counters than there are processors, or only one.
                let count = |word: &&[u8]| std::str::from_utf8(word).ok()?.parse::<u64>().ok();
                let Some(n) = rest.peek().and_then(count) else { break };
                rest.next();
                if wanted(cpu.number) {
                    total = total.wrapping_add(n);
                    cpu.total = cpu.total.wrapping_add(n);
                    counts.push((cpu.number, n));
                }
            }
            let name = if soft {
                let known = SOFT.iter().find(|(name, _)| *name == id);
                known.map(|(_, meaning)| meaning.as_bytes().to_vec()).unwrap_or_default()
            } else {
                rest.collect::<Vec<_>>().join(&b' ')
            };
            rows.push(Interrupt { id, name, total, counts, delta: 0 });
        }
        cpus.retain(|cpu| wanted(cpu.number));
        Some(Self { cpus, rows })
    }

    fn sort(&mut self, key: Key) {
        self.rows.sort_by(|a, b| {
            let first = match key {
                Key::Irq => bu_mount::order::versions(&a.id, &b.id),
                Key::Total => b.total.cmp(&a.total),
                Key::Delta => b.delta.cmp(&a.delta),
                Key::Name => Ordering::Equal,
            };
            first.then_with(|| if key == Key::Irq { Ordering::Equal } else { a.name.cmp(&b.name) })
        });
    }

    fn table(&self, keys: &[Key], threshold: u64) -> Table {
        let cell = |row: &Interrupt, key: &Key| match key {
            Key::Irq => row.id.clone(),
            Key::Total => row.total.to_string().into(),
            Key::Delta => row.delta.to_string().into(),
            Key::Name => row.name.clone(),
        };
        let shown = self.rows.iter().filter(|row| row.total >= threshold);
        let rows = shown.map(|row| keys.iter().map(|key| cell(row, key)).collect()).collect();
        let columns = keys.iter().map(|key| key.column()).collect();
        Table { name: "interrupts", columns, rows, ..Table::default() }
    }
}

/// The message to end with, or None where the original says nothing.
type Failure = Option<String>;

/// What both programs take.
struct Choice {
    keys: Vec<Key>,
    sort: Key,
    threshold: u64,
    soft: bool,
    cpus: Option<CpuList>,
}
impl Choice {
    fn new(parsed: &Parsed, usual: &[Key]) -> Result<Self, Failure> {
        let mut choice = Self { keys: usual.to_vec(), sort: Key::Total, threshold: 0, soft: false, cpus: None };
        let mut list = None;
        for option in &parsed.options {
            let value = option.value.unwrap_or_default();
            match option.name {
                "softirq" => choice.soft = true,
                "sort" => {
                    let sort = Key::named(value.as_bytes()).ok_or("unsupported column name to sort output".to_owned())?;
                    choice.sort = sort;
                }
                "threshold" => {
                    let shown = format!("error: --threshold: '{}'", value.to_string_lossy());
                    choice.threshold = bu_intarg::size(value).map_err(|bad| match bad {
                        bu_intarg::Bad::Range => format!("{shown}: {}", bu_intarg::RANGE_TEXT),
                        _ => format!("{shown}: Invalid argument"),
                    })?;
                }
                "cpu-list" => {
                    let cpus = value.to_str().and_then(cpu_list);
                    let failed = || format!("failed to parse CPU list: {}", value.to_string_lossy());
                    choice.cpus = Some(cpus.ok_or_else(failed)?);
                }
                "output" => list = Some(value.as_bytes()),
                _ => {}
            }
        }
        if let Some(list) = list {
            let more = list.strip_prefix(b"+");
            if more.is_none() {
                choice.keys.clear();
            }
            choice.keys.extend(bu_table::list(more.unwrap_or(list), Key::named)?);
        }
        Ok(choice)
    }

    fn read(&self, file: Option<&OsStr>) -> Result<Reading, Failure> {
        const LIMIT: u64 = 16 * 1024 * 1024;
        let live = if self.soft { "proc/softirqs" } else { "proc/interrupts" };
        let path = file.map(OsStr::to_owned).unwrap_or_else(|| root().join(live).into());
        if file.is_none() && cfg!(target_os = "macos") && !Path::new(&path).exists() {
            return Err(Some("not supported on macOS".into()));
        }
        if file.is_none() && cfg!(target_os = "freebsd") {
            return Err(Some("not supported on FreeBSD".into()));
        }
        let failed = |verb: &str, why: &str| Some(format!("cannot {verb} {}: {why}", path.to_string_lossy()));
        let file = File::open(&path).map_err(|e| failed("open", &bu_diag::file_error(&e)))?;
        let mut data = Vec::new();
        file.take(LIMIT + 1).read_to_end(&mut data).map_err(|e| failed("read", &bu_diag::file_error(&e)))?;
        if data.len() as u64 > LIMIT {
            return Err(failed("read", "it is larger than 16 MiB"));
        }
        if data.is_empty() {
            // So a container hides it.
            return Err(failed("read", "it is empty"));
        }
        let reading = Reading::parse(&data, self.soft, self.cpus.as_ref());
        reading.ok_or_else(|| failed("read", "it is not a table of interrupts"))
    }
}

/// Where the live tables are. Only a test build (feature `fixture-root`) takes them from a
/// recorded tree that the environment names.
fn root() -> std::path::PathBuf {
    #[cfg(feature = "fixture-root")]
    return std::env::var_os("BREENIX_SYSROOT").unwrap_or_else(|| "/".into()).into();
    #[cfg(not(feature = "fixture-root"))]
    "/".into()
}

const HELP: &str = "Usage: lsirq [OPTION]...
List how often each interrupt came.
  -C, --cpu-list LIST    Count only these processors, such as 0,2-5 or 0-7:2
  -i, --input FILE       Read a saved table
  -J, --json             Write JSON
  -n, --noheadings       Leave out the column names
  -o, --output LIST      Show these columns, or with a leading + add them to the usual ones
  -P, --pairs            Write NAME=\"value\" pairs
  -s, --sort COLUMN      Sort by this column instead of TOTAL
  -S, --softirq          List the soft interrupts
  -t, --threshold COUNT  Show only what came at least COUNT times
  -h, --help             Show this summary
  -V, --version          Show the release
Columns: IRQ, TOTAL, DELTA, and NAME
";
const TOP_HELP: &str = "Usage: irqtop [OPTION]...
Watch how often each interrupt comes.
  -b, --batch            Write one table after another instead of a screen
  -c, --cpu-stat WHEN    Show the share of each processor: auto, always, or never
  -C, --cpu-list LIST    Count only these processors, such as 0,2-5 or 0-7:2
  -d, --delay SECONDS    Wait this long between readings
  -J, --json             Write JSON, one table after another
  -n, --iter COUNT       Stop after this many readings
  -o, --output LIST      Show these columns, or with a leading + add them to the usual ones
  -s, --sort COLUMN      Sort by this column instead of TOTAL
  -S, --softirq          Watch the soft interrupts
  -t, --threshold COUNT  Show only what came at least COUNT times
  -h, --help             Show this summary
  -V, --version          Show the release
Keys: i, t, d, and n sort by IRQ, TOTAL, DELTA, and NAME, and q quits
Columns: IRQ, TOTAL, DELTA, and NAME
";
const OPTIONS: &[Spec] = &[
    Spec::new("json", Some('J'), Arg::Flag),
    Spec::new("pairs", Some('P'), Arg::Flag),
    Spec::new("noheadings", Some('n'), Arg::Flag),
    Spec::new("output", Some('o'), Arg::Required),
    Spec::new("sort", Some('s'), Arg::Required),
    Spec::new("softirq", Some('S'), Arg::Flag),
    Spec::new("threshold", Some('t'), Arg::Required),
    Spec::new("cpu-list", Some('C'), Arg::Required),
    Spec::new("input", Some('i'), Arg::Required),
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("version", Some('V'), Arg::Flag),
];
const TOP_OPTIONS: &[Spec] = &[
    Spec::new("batch", Some('b'), Arg::Flag),
    Spec::new("cpu-stat", Some('c'), Arg::Required),
    Spec::new("cpu-list", Some('C'), Arg::Required),
    Spec::new("delay", Some('d'), Arg::Required),
    Spec::new("json", Some('J'), Arg::Flag),
    Spec::new("iter", Some('n'), Arg::Required),
    Spec::new("output", Some('o'), Arg::Required),
    Spec::new("sort", Some('s'), Arg::Required),
    Spec::new("softirq", Some('S'), Arg::Flag),
    Spec::new("threshold", Some('t'), Arg::Required),
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("version", Some('V'), Arg::Flag),
];

fn list(parsed: &Parsed) -> Result<(), Failure> {
    let has = |name| parsed.options.iter().any(|option| option.name == name);
    let format = match (has("json"), has("pairs")) {
        (true, true) => return Err(Some("mutually exclusive arguments: --json --pairs".into())),
        (true, false) => Format::Json,
        (false, true) => Format::Pairs,
        (false, false) => Format::Table,
    };
    let choice = Choice::new(parsed, &[Key::Irq, Key::Total, Key::Name])?;
    let file = parsed.options.iter().rev().find(|option| option.name == "input").and_then(|option| option.value);
    let mut reading = choice.read(file)?;
    reading.sort(choice.sort);
    let table = reading.table(&choice.keys, choice.threshold);
    let mut out = bu_sys::stdout();
    let written = table.print(&mut out, format, !has("noheadings")).and_then(|()| out.flush());
    written.map_err(|e| Some(bu_diag::file_error(&e).to_string()))
}

type Run = fn(&Parsed) -> Result<(), Failure>;

fn start(name: &str, options: &[Spec], help: &str, run: Run, argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let diag = Diagnostics(name);
    let args: Vec<_> = argv.skip(1).collect();
    let (parsed, end) = bu_opt::getopt_partial(options, &args);
    match parsed.options.iter().find(|o| matches!(o.name, "help" | "version")).map(|o| o.name) {
        Some("help") => return diag.help(help, 0),
        Some(_) => return diag.version(env!("CARGO_PKG_VERSION"), 0),
        None => {}
    }
    if let Err(e) = end {
        return diag.usage_os(&e, 1);
    }
    match run(&parsed) {
        Ok(()) => ExitCode::SUCCESS,
        Err(Some(message)) => diag.error(message, 1),
        Err(None) => ExitCode::FAILURE,
    }
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    start("lsirq", OPTIONS, HELP, list, argv)
}
pub fn top(argv: impl Iterator<Item = OsString>) -> ExitCode {
    start("irqtop", TOP_OPTIONS, TOP_HELP, top::run, argv)
}

/// A wait in seconds, as strtod(3) reads one. A wait of 0 has no end.
fn delay(value: &OsStr) -> Option<Duration> {
    let seconds = value.to_str()?.trim_start().parse().ok()?;
    let wait = Duration::try_from_secs_f64(seconds).ok()?;
    Some(if wait.is_zero() { Duration::MAX } else { wait })
}
#[cfg(test)]
mod tests;
