//! hugetop(1): the huge pages of the system and of each process that holds
//! some.
//!
//! The summary comes from each NUMA node's pools,
//! `/sys/devices/system/node/nodeN/hugepages/hugepages-<size>kB/` with its
//! `nr_hugepages` and `free_hugepages`: one line for all nodes, or one per
//! node with -n, each pool as its page size and free/total pages. A kernel
//! that lists no nodes, or a node without the pools, has no per-node huge
//! page attributes, and hugetop reports that, as the reference does. The
//! process list comes from the `Shared_Hugetlb` and `Private_Hugetlb` lines of
//! each process's `smaps_rollup` (proc(5)).
#![forbid(unsafe_code)]
use bu_opt::{Arg, Spec};
use bu_screen::{Event, InputMode, Screen, Terminal};
use std::ffi::OsString;
use std::fs;
use std::io::{self, Write};
use std::num::IntErrorKind;
use std::os::fd::AsFd;
use std::path::Path;
use std::process::ExitCode;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const NAME: &str = "hugetop";
const USAGE: &str = "
Usage:
 hugetop [options]

Options:
 -d, --delay <secs>  delay updates
 -n, --numa          display per NUMA nodes Huge pages information
 -o, --once          only display once, then exit
 -H, --human         display human-readable output

 -h, --help     display this help and exit
 -V, --version  output version information and exit
";
const UNSUPPORTED: &str = "Per NUMA node huge page attributes not supported";
const HEADER: &str = "     PID     SHARED    PRIVATE COMMAND";
/// The width of the display when the standard output is not a terminal.
const WIDTH: usize = 80;

/// One pool of a node: its page size in KiB, and its free and total pages.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Pool {
    size: u64,
    free: u64,
    total: u64,
}

#[derive(Debug, PartialEq, Eq)]
struct Node {
    name: String,
    pools: Vec<Pool>,
}

/// A process's huge pages, in KiB.
#[derive(Debug, PartialEq, Eq)]
struct Holder {
    pid: u32,
    shared: u64,
    private: u64,
    command: String,
}

struct Options {
    numa: bool,
    human: bool,
    once: bool,
    delay: u64,
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let args: Vec<OsString> = argv.skip(1).collect();
    let mut out = bu_sys::stdout();
    let o = match options(&args, &mut out, &mut bu_sys::messages()) {
        Ok(o) => o,
        Err(status) => return ExitCode::from(status),
    };
    let sys = Path::new("/sys");
    if nodes(sys).is_none() {
        let _ = out.write_all(UNSUPPORTED.as_bytes());
        let _ = out.flush();
        return ExitCode::from(1);
    }
    let result = if o.once {
        let width = if bu_sys::isatty(out.as_fd()) {
            bu_sys::terminal_columns(out.as_fd()).map_or(WIDTH, usize::from)
        } else {
            WIDTH
        };
        let lines = display(sys, Path::new("/proc"), &o, &title(), width);
        lines.iter().try_for_each(|line| out.write_all(line).and_then(|()| out.write_all(b"\n")))
    } else {
        drop(out);
        interactive(sys, &o)
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            let _ = writeln!(io::stderr(), "{NAME}: {}", bu_diag::file_error(&e));
            ExitCode::from(1)
        }
    }
}

fn options(args: &[OsString], out: &mut dyn Write, err: &mut dyn Write) -> Result<Options, u8> {
    let table = [
        Spec::new("delay", Some('d'), Arg::Required),
        Spec::new("numa", Some('n'), Arg::Flag),
        Spec::new("once", Some('o'), Arg::Flag),
        Spec::new("human", Some('H'), Arg::Flag),
        Spec::new("help", Some('h'), Arg::Flag),
        Spec::new("version", Some('V'), Arg::Flag),
    ];
    let parsed = bu_opt::parse_native(&table, args, false, |_| false).map_err(|reason| {
        let _ = err.write_all(format!("{NAME}: ").as_bytes());
        let _ = err.write_all(reason.as_encoded_bytes());
        let _ = err.write_all(b"\n");
        let _ = err.write_all(USAGE.as_bytes());
        1
    })?;
    let mut o = Options { numa: false, human: false, once: false, delay: 3 };
    for option in &parsed.options {
        match option.name {
            "delay" => {
                let text = option.value.unwrap_or_default().to_string_lossy();
                // strtol(3) skips blanks before the number.
                let delay = match text.trim_start().parse::<i64>() {
                    Ok(delay) => delay,
                    Err(e) => {
                        let large = matches!(e.kind(), IntErrorKind::PosOverflow | IntErrorKind::NegOverflow);
                        let reason = if large { ": Numerical result out of range" } else { "" };
                        let _ = writeln!(err, "{NAME}: illegal delay: '{text}'{reason}");
                        return Err(1);
                    }
                };
                if delay <= 0 {
                    let _ = writeln!(err, "{NAME}: delay must be positive integer");
                    return Err(1);
                }
                o.delay = delay as u64;
            }
            "numa" => o.numa = true,
            "once" => o.once = true,
            "human" => o.human = true,
            "help" => {
                let _ = out.write_all(USAGE.as_bytes());
                return Err(0);
            }
            _ => {
                let _ = writeln!(out, "{}", bu_diag::version_line(NAME, env!("CARGO_PKG_VERSION")));
                return Err(0);
            }
        }
    }
    Ok(o)
}

fn interactive(sys: &Path, o: &Options) -> io::Result<()> {
    let mut terminal = Terminal::open_in(InputMode::Cbreak)?;
    let mut screen = Screen::new(bu_sys::stdout(), false)?;
    loop {
        let (rows, cols) = terminal.window();
        let mut lines = display(sys, Path::new("/proc"), o, &title(), cols);
        lines.truncate(rows);
        // The names of the columns stand out on a terminal.
        for line in lines.iter_mut().filter(|line| line.starts_with(b"     PID")) {
            *line = [b"\x1b[7m", line.as_slice(), b"\x1b[m"].concat();
        }
        screen.draw(rows, cols, &lines, false)?;
        match terminal.wait(Duration::from_secs(o.delay))? {
            Event::Key(b'q' | b'Q') | Event::Eof | Event::Signal(_) => return Ok(()),
            Event::Suspend => screen.suspend(&terminal, false)?,
            _ => {}
        }
    }
}

/// `hugetop - ` and the time as ctime(3) writes it, in the zone TZ names.
fn title() -> String {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    let tz = std::env::var("TZ").ok();
    let zone = bu_time::Zone::load(tz.as_deref()).unwrap_or_else(|_| bu_time::Zone::utc());
    let time = bu_time::Timestamp::new(now, 0)
        .ok()
        .and_then(|t| zone.format(t, "%a %b %e %H:%M:%S %Y").ok())
        .unwrap_or_default();
    format!("{NAME} - {time}")
}

/// The lines of one display, each cut one column short of the width, the
/// column header filled to two short of it.
fn display(sys: &Path, proc: &Path, o: &Options, title: &str, width: usize) -> Vec<Vec<u8>> {
    let nodes = nodes(sys).unwrap_or_default();
    let mut lines = vec![title.to_owned()];
    if o.numa {
        lines.extend(nodes.iter().map(|node| summary(&node.name, &node.pools)));
    } else {
        let mut all: Vec<Pool> = Vec::new();
        for pool in nodes.iter().flat_map(|n| &n.pools) {
            match all.iter_mut().find(|p| p.size == pool.size) {
                Some(p) => {
                    p.free += pool.free;
                    p.total += pool.total;
                }
                None => all.push(*pool),
            }
        }
        all.sort_by_key(|p| p.size);
        lines.push(summary("node(s)", &all));
    }
    let fill = width.saturating_sub(2);
    lines.push(format!("{HEADER:<fill$}"));
    for holder in holders(proc) {
        let amount = |kib: u64| if o.human { size(kib) } else { kib.to_string() };
        lines.push(format!("{:>8} {:>10} {:>10} {}", holder.pid, amount(holder.shared), amount(holder.private), holder.command));
    }
    lines
        .into_iter()
        .map(|line| {
            let mut bytes = line.into_bytes();
            bytes.truncate(width.saturating_sub(1));
            bytes
        })
        .collect()
}

fn summary(label: &str, pools: &[Pool]) -> String {
    let pools: Vec<String> = pools.iter().map(|p| format!("{} - {}/{}", size(p.size), p.free, p.total)).collect();
    [label, ":", if pools.is_empty() { "" } else { " " }, &pools.join(", ")].concat()
}

/// A size in KiB in the first unit in which it takes three characters: one
/// decimal below 10, and otherwise a whole number, rounded down.
fn size(kib: u64) -> String {
    const UNITS: [&str; 5] = ["Ki", "Mi", "Gi", "Ti", "Pi"];
    if kib == 0 {
        return "0B".into();
    }
    let mut value = kib as f64;
    let mut unit = 0;
    while value >= 1000.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    let exact = format!("{value:.1}");
    let text = if exact.len() > 3 { format!("{value:.0}", value = value.trunc()) } else { exact };
    text + UNITS[unit]
}

fn number(path: &Path) -> u64 {
    fs::read_to_string(path).ok().and_then(|t| t.trim().parse().ok()).unwrap_or(0)
}

/// Each node in the order the directory gives them, its pools by size;
/// `None` when the kernel lists no nodes or a node has no pools.
fn nodes(sys: &Path) -> Option<Vec<Node>> {
    let mut nodes = Vec::new();
    for entry in fs::read_dir(sys.join("devices/system/node")).ok()?.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.strip_prefix("node").is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit())) {
            continue;
        }
        let mut pools = Vec::new();
        for pool in fs::read_dir(entry.path().join("hugepages")).ok()?.flatten() {
            let pool_name = pool.file_name().to_string_lossy().into_owned();
            let Some(size) = pool_name.strip_prefix("hugepages-").and_then(|s| s.strip_suffix("kB")).and_then(|s| s.parse().ok()) else {
                continue;
            };
            let dir = pool.path();
            pools.push(Pool { size, free: number(&dir.join("free_hugepages")), total: number(&dir.join("nr_hugepages")) });
        }
        pools.sort_by_key(|p| p.size);
        nodes.push(Node { name, pools });
    }
    if nodes.is_empty() {
        return None;
    }
    Some(nodes)
}

/// The processes that hold huge pages, by process ID.
fn holders(proc: &Path) -> Vec<Holder> {
    let Ok(entries) = fs::read_dir(proc) else { return Vec::new() };
    let mut holders: Vec<Holder> = entries
        .flatten()
        .filter_map(|entry| {
            let pid: u32 = entry.file_name().to_str()?.parse().ok()?;
            let rollup = fs::read_to_string(entry.path().join("smaps_rollup")).ok()?;
            let field = |key: &str| -> u64 {
                rollup
                    .lines()
                    .find_map(|line| line.strip_prefix(key))
                    .and_then(|rest| rest.split_whitespace().next()?.parse().ok())
                    .unwrap_or(0)
            };
            let (shared, private) = (field("Shared_Hugetlb:"), field("Private_Hugetlb:"));
            if shared == 0 && private == 0 {
                return None;
            }
            let command = shown(&fs::read(entry.path().join("comm")).unwrap_or_default());
            Some(Holder { pid, shared, private, command })
        })
        .collect();
    holders.sort_by_key(|h| h.pid);
    holders
}

/// A process's name from its comm file, with a question mark for each control
/// character and for what is not UTF-8. A process names itself, and must not
/// move the cursor or add rows.
fn shown(comm: &[u8]) -> String {
    let name = comm.strip_suffix(b"\n").unwrap_or(comm);
    let mark = |c: char| if c.is_control() || c == char::REPLACEMENT_CHARACTER { '?' } else { c };
    String::from_utf8_lossy(name).chars().map(mark).collect()
}

#[cfg(test)]
mod tests;
