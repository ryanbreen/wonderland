//! Activity reporters. Proc counters use the same guest accounting and
//! time conventions as mpstat. Names and paths remain arbitrary bytes.
#![forbid(unsafe_code)]
use bu_proc::Proc;
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    env,
    ffi::{OsStr, OsString},
    fs,
    io::{self, IsTerminal, Result, Write},
    os::{fd::AsFd, unix::ffi::OsStrExt},
    path::{Path, PathBuf},
    process::ExitCode,
    time::{SystemTime, UNIX_EPOCH},
};
mod activity;
mod args;
mod cpu;
mod daily;
mod disk;
mod export;
mod history;
mod look;
mod old;
mod picture;
mod raw;
mod report;
mod sar;
mod source;
mod store;
mod sysstat;
mod task;
#[cfg(test)]
mod tests;
fn bad() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, "invalid option or operand")
}
fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid activity data")
}
fn parse<T: std::str::FromStr>(s: &[u8]) -> Result<T> {
    std::str::from_utf8(s)
        .ok()
        .and_then(|s| s.parse().ok())
        .ok_or_else(bad)
}
fn words(line: &[u8]) -> impl Iterator<Item = &[u8]> {
    line.split(u8::is_ascii_whitespace)
        .filter(|v| !v.is_empty())
}
fn lines(data: &[u8]) -> impl Iterator<Item = &[u8]> {
    data.split(|&b| b == 10).filter(|s| !s.is_empty())
}
/// The reporters read proc(5) from /. Only a build with the test-only
/// `fixture-root` feature reads a recorded tree from BREENIX_SYSROOT, for
/// tests/userland_activity.py; no workspace member enables that feature.
fn root() -> Proc {
    #[cfg(feature = "fixture-root")]
    if let Some(root) = env::var_os("BREENIX_SYSROOT") {
        return Proc::new(root);
    }
    Proc::new("/")
}
fn seconds() -> Result<u64> {
    Ok(SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_secs())
}
fn stamp(time: u64, fmt: &str) -> Result<String> {
    let zone = if env::var_os("S_TIME_DEF_TIME").as_deref() == Some(OsStr::new("UTC")) {
        bu_time::Zone::utc()
    } else {
        bu_time::Zone::load(env::var("TZ").ok().as_deref()).unwrap_or_else(|_| bu_time::Zone::utc())
    };
    bu_time::Timestamp::new(time.try_into().map_err(|_| invalid())?, 0)
        .and_then(|t| zone.format(t, fmt))
        .map_err(|_| invalid())
}
/// A system's operating system, host, release, and machine names.
type System = [Vec<u8>; 4];
fn live_system() -> Result<System> {
    let [os, host, release, _, arch, _] = bu_sys::system_fields()?;
    Ok([os, host, release, arch].map(|s| s.as_bytes().to_vec()))
}
/// The system line. It names the CPU count only when one is known.
fn header(
    w: &mut impl Write,
    date: &str,
    count: impl Into<Option<usize>>,
    system: &System,
) -> Result<()> {
    let [os, host, release, arch] = system.each_ref().map(|name| clean(name));
    for part in [os, release] {
        w.write_all(&part)?;
        write!(w, " ")?
    }
    write!(w, "(")?;
    w.write_all(&host)?;
    write!(w, ") \t{date} \t_")?;
    w.write_all(&arch)?;
    write!(w, "_")?;
    if let Some(count) = count.into() {
        write!(w, "\t({count} CPU)")?
    }
    writeln!(w)
}
/// A name for a line of text, with a question mark for each control character. Processes,
/// USB devices, and data files bring names that others chose, and those must neither reach
/// the terminal as commands nor start a line of their own.
fn clean(name: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(name.len());
    for chunk in name.utf8_chunks() {
        let valid = chunk.valid().chars();
        out.extend(
            valid
                .map(|c| if c.is_control() { '?' } else { c })
                .collect::<String>()
                .bytes(),
        );
        // Some terminals also take the bytes from 128 to 159 for control characters.
        let other = |&b: &u8| if b < 160 { b'?' } else { b };
        out.extend(chunk.invalid().iter().map(other));
    }
    out
}
/// A name in a JSON string, which cannot hold a quote, a backslash, a control, or a byte
/// that is not UTF-8 as it is.
fn quoted(name: &[u8]) -> Vec<u8> {
    let mut out = String::new();
    for c in String::from_utf8_lossy(name).chars() {
        match c {
            '"' | '\\' => out.extend(['\\', c]),
            c if c.is_control() => out += &format!("\\u{:04x}", c as u32),
            c => out.push(c),
        }
    }
    out.into_bytes()
}
/// The start of the JSON reports of iostat and mpstat, up to the first reading.
fn json_start(w: &mut impl Write, date: &str, cpus: usize, system: &System) -> Result<()> {
    write!(w, "{{\"sysstat\": {{\n\t\"hosts\": [\n\t\t{{\n")?;
    let [os, host, release, machine] = system;
    for (key, value) in [
        ("nodename", host),
        ("sysname", os),
        ("release", release),
        ("machine", machine),
    ] {
        write!(w, "\t\t\t\"{key}\": \"")?;
        w.write_all(&quoted(value))?;
        writeln!(w, "\",")?;
    }
    write!(
        w,
        "\t\t\t\"number-of-cpus\": {cpus},\n\t\t\t\"date\": \"{date}\",\n\t\t\t\"statistics\": [\n"
    )
}

fn json_end(w: &mut impl Write) -> Result<()> {
    write!(w, "\n\t\t\t]\n\t\t}}\n\t]\n}}}}\n")
}
fn uptime(p: &Proc) -> Result<f64> {
    let data = p.read("uptime")?;
    let value = parse::<f64>(words(&data).next().ok_or_else(invalid)?)?;
    if value > 0. && value.is_finite() {
        Ok(value)
    } else {
        Err(invalid())
    }
}
fn wait(interval: u32) -> Result<()> {
    bu_sys::wait_interval(u64::from(interval) * 1_000_000_000)
}
/// How many readings follow a heading on a terminal, where it comes again
/// before it scrolls away. A file has it once.
fn readings_per_heading() -> u32 {
    let stdout = io::stdout();
    if !stdout.is_terminal() {
        return u32::MAX;
    }
    let rows = bu_sys::terminal::window_size(stdout.as_fd()).map_or(0, |size| size.ws_row);
    if rows > 2 {
        u32::from(rows) - 2
    } else {
        u32::MAX
    }
}
fn ratio(n: f64, d: f64) -> f64 {
    if d > 0. {
        n / d
    } else {
        0.
    }
}
fn delta<const N: usize>(a: [u64; N], b: [u64; N]) -> [u64; N] {
    std::array::from_fn(|i| a[i].saturating_sub(b[i]))
}
fn cpu(now: [u64; 10], old: [u64; 10]) -> [f64; 10] {
    let d = delta(now, old);
    let total = d[..8].iter().map(|&v| v as f64).sum::<f64>();
    let [u, n, s, idle, wait, irq, soft, steal, g, gn] = d;
    if total == 0. {
        let mut a = [0.; 10];
        a[9] = 100.;
        return a;
    }
    [
        u.saturating_sub(g),
        n.saturating_sub(gn),
        s,
        wait,
        irq,
        soft,
        steal,
        g,
        gn,
        idle,
    ]
    .map(|v| v as f64 * 100. / total)
}
fn compact(p: [f64; 10]) -> [f64; 6] {
    [
        p[0] + p[7],
        p[1] + p[8],
        p[2] + p[4] + p[5],
        p[3],
        p[6],
        p[9],
    ]
}
fn array<const N: usize>(values: &[u64]) -> [u64; N] {
    std::array::from_fn(|i| values.get(i).copied().unwrap_or_default())
}
type Disk = [u64; 17];
type Disks = BTreeMap<Vec<u8>, Disk>;
fn disks(data: &[u8]) -> Result<Disks> {
    let mut result = Disks::new();
    for line in lines(data) {
        let mut fields = words(line);
        let name = fields.nth(2).ok_or_else(invalid)?;
        let v = fields.map(parse).collect::<Result<Vec<u64>>>()?;
        if v.len() < 11 {
            return Err(invalid());
        }
        result.insert(name.to_vec(), array(&v));
    }
    Ok(result)
}
fn rates(d: &Disk, duration: f64, scale: f64) -> [f64; 4] {
    [
        d[0] as f64 + d[4] as f64 + d[11] as f64,
        d[2] as f64 / scale,
        d[6] as f64 / scale,
        d[13] as f64 / scale,
    ]
    .map(|v| ratio(v, duration))
}
fn await_ms(d: &Disk, i: usize) -> f64 {
    ratio(d[i + 3] as f64, d[i] as f64)
}
pub fn main(name: &str, version: &str, argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let args: Vec<_> = argv.skip(1).collect();
    if args.first().is_some_and(|v| v == "--version" || v == "-V") {
        bu_sys::println!("{}", bu_diag::version_line(name, version));
        return ExitCode::SUCCESS;
    }
    if args.first().is_some_and(|v| v == "--help") {
        let usage=match name{
 "iostat"=>"[-cdGhkmNstUxyz] [--compact] [--human] [--pretty] [--dec=0|1|2] [-f DIR|+f DIR] [-j ID|LABEL|PATH|UUID] [-o JSON] [-p [DEVICE,...|ALL]] [[-H] -g NAME] [DEVICE ...] [INTERVAL [COUNT]]\nReport CPU usage and disk transfers. Use -x for latency and queue statistics.",
 "mpstat"=>"[-AHnTu] [-I SUM|CPU|SCPU|ALL] [-N LIST|ALL] [-P LIST|ALL] [-o JSON] [--dec=0|1|2] [INTERVAL [COUNT]]\nReport what each processor, each NUMA node, and all of them together did.",
 "pidstat"=>"[-dHhIlRrstuvw] [-C PATTERN] [-G PATTERN] [-p PID,...|SELF|ALL] [-T TASK|CHILD|ALL] [-U [USER]] [--dec=0|1|2] [--human] [INTERVAL [COUNT]] [-e PROGRAM ARGUMENT...]\nReport what each process or thread did.",
 "sadc"=>"[-DFfL] [-C TEXT] [-S DISK|INT|IPV6|POWER|SNMP|XDISK|ALL|XALL] [INTERVAL [COUNT]] [FILE]\nCollect activity in binary records. A dash selects the daily file.",
 "sa1"=>"[--boot|--rotate [iso]|--sleep [TEXT]] [SADC OPTIONS] [INTERVAL [COUNT]]\nAdd samples or a marker to the daily log. sysstat(5) has the settings.",
 "sa2"=>"[-DAYS] [REPORT OPTIONS]\nWrite the report of the day before, and compress and remove old files. sysstat(5) has the settings.",
 "sadf"=>"[-c|-d|-g|-j|-J|-p|-r|-x] [-ChHTtU] [-O WORD,...] [-P LIST|ALL] [-s [TIME]] [-e [TIME]] [--dev=LIST] [--fs=LIST] [--iface=LIST] [--int=LIST] [INTERVAL [COUNT]] [FILE|-DAYS] [-- REPORT OPTIONS]\nExport stored activity as delimited text, JSON, XML, raw counters, or SVG pictures. sadf(1) lists the words of -O.",
 _=>"[-ABbCDdHhprStuvWwxyz] [-F [MOUNT]] [-I [SUM|ALL]] [-j TYPE] [-m KEYWORD,...|ALL] [-n KEYWORD,...|ALL] [-P LIST|ALL] [-q [KEYWORD,...|ALL]] [-r [ALL]] [-u [ALL]] [--dec=0|1|2] [--human] [--pretty] [--dev=LIST] [--fs=LIST] [--iface=LIST] [--int=LIST] [-o [FILE]|-f [FILE]|-DAYS] [-s [TIME]] [-e [TIME]] [-i SECONDS] [INTERVAL [COUNT]]\nRead saved records or sample live counters. sar(1) lists the keywords."
 };
        bu_sys::println!("Usage: {name} {usage}");
        return ExitCode::SUCCESS;
    }
    let mut out = bu_sys::stdout();
    let result = match name {
        "iostat" => disk::run(args, &mut out).map(|_| 0),
        "mpstat" => cpu::run(args, &mut out).map(|_| 0),
        "pidstat" => task::run(args, &mut out),
        "sa1" => daily::sa1(args, &mut out),
        "sa2" => daily::sa2(args),
        _ => args::Args::parse(name, args).and_then(|o| match name {
            "sadc" => history::collect(&o, None, &mut out).map(|_| 0),
            _ => report::run(name, &o, &mut out),
        }),
    }
    .and_then(|status| out.flush().map(|_| status));
    match result {
        Ok(status) => ExitCode::from(status),
        Err(e) => {
            if let Some(f) = history::FileError::of(&e) {
                return f.print();
            }
            bu_sys::eprintln!("{name}: {}", bu_diag::file_error(&e));
            ExitCode::from(if e.kind() == io::ErrorKind::NotFound {
                2
            } else {
                1
            })
        }
    }
}
