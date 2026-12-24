//! vmstat(8) reports from proc_stat(5), proc_vmstat(5) and proc_meminfo(5).
#![forbid(unsafe_code)]
mod disk;
use bu_proc::{Counters, Proc};
use bu_time::{Timestamp, Zone};
use std::time::{Duration, Instant, SystemTime};

struct Sample {
    mem: Counters,
    vm: Counters,
    stat: Counters,
    cpu: [u64; 10],
    page: u64,
}
fn unit_bytes(unit: u8) -> u64 {
    // vmstat(8) -S. Block I/O uses KiB.
    match unit {
        b'k' => 1000,
        b'K' => 1024,
        b'm' => 1000000,
        b'M' => 1048576,
        _ => unreachable!(),
    }
}
fn scale(kib: u64, unit: u8) -> u64 {
    kib.saturating_mul(1024) / unit_bytes(unit)
}
impl Sample {
    fn read(proc: &Proc) -> io::Result<Self> {
        let mut stat = Counters::new();
        let mut cpu = None;
        for (key, v) in proc.system_stat()? {
            if key == b"cpu" {
                cpu = v.get(..10).and_then(|v| v.try_into().ok())
            } else if let Some(&first) = v.first() {
                stat.insert(key, first);
            }
        }
        let missing = || io::Error::other("incomplete proc counters");
        let cpu = cpu.ok_or_else(missing)?;
        let mem = proc.meminfo()?;
        let vm = proc.vmstat()?;
        for (map, keys) in [
            (
                &stat,
                "intr ctxt processes procs_running procs_blocked btime",
            ),
            (
                &mem,
                "MemTotal MemFree MemAvailable Buffers Cached SwapTotal SwapFree",
            ),
            (&vm, "pgpgin pgpgout pswpin pswpout"),
        ] {
            if keys
                .split_whitespace()
                .any(|k| !map.contains_key(k.as_bytes()))
            {
                return Err(missing());
            }
        }
        Ok(Self {
            mem,
            vm,
            stat,
            cpu,
            page: proc.page(),
        })
    }
    fn m(&self, k: &str) -> u64 {
        self.mem[k.as_bytes()]
    }
    fn s(&self, k: &str) -> u64 {
        self.stat[k.as_bytes()]
    }
    fn v(&self, k: &str) -> u64 {
        self.vm[k.as_bytes()]
    }
    fn cache(&self) -> u64 {
        // FreeBSD has no SReclaimable.
        self.m("Cached") + self.mem.get(b"SReclaimable".as_slice()).unwrap_or(&0)
    }
    fn swapped(&self) -> u64 {
        self.m("SwapTotal").saturating_sub(self.m("SwapFree"))
    }
    fn optional(&self, k: &str, unit: u8) -> String {
        self.mem
            .get(k.as_bytes())
            .map_or_else(|| "-".into(), |&n| scale(n, unit).to_string())
    }
    fn values(&self, old: Option<&Self>, secs: f64, active: bool, unit: u8) -> Vec<String> {
        let size = |n| scale(n, unit).to_string();
        let mut cells = vec![
            // The scheduler includes the task reading procfs.
            self.s("procs_running").saturating_sub(1).to_string(),
            self.s("procs_blocked").to_string(),
            size(self.swapped()),
            size(self.m("MemFree")),
        ];
        if active {
            cells.extend([
                self.optional("Inactive", unit),
                self.optional("Active", unit),
            ])
        } else {
            cells.extend([size(self.m("Buffers")), size(self.cache())])
        }
        let rate = |f: fn(&Self, &str) -> u64, k: &str, factor: f64| {
            let delta = f(self, k).saturating_sub(old.map_or(0, |prev| f(prev, k)));
            let each = delta as f64 * factor / secs;
            // The averages since boot are cut to whole numbers, and the others rounded.
            let each = if old.is_some() { each.round() } else { each };
            (each as u64).to_string()
        };
        // proc_vmstat(5) swap counters count pages.
        for k in ["pswpin", "pswpout"] {
            cells.push(rate(Self::v, k, self.page as f64 / unit_bytes(unit) as f64))
        }
        for k in ["pgpgin", "pgpgout"] {
            cells.push(rate(Self::v, k, 1.))
        }
        for k in ["intr", "ctxt"] {
            cells.push(rate(Self::s, k, 1.))
        }
        // proc_stat(5) includes guest ticks in user and nice.
        let mut ticks = self.cpu;
        if let Some(prev) = old {
            for (t, last) in ticks.iter_mut().zip(prev.cpu) {
                *t = t.saturating_sub(last)
            }
        }
        if ticks[..8].iter().all(|&n| n == 0) {
            // No tick has passed, so nothing ran.
            ticks[3] = 1
        }
        let total = ticks[..8].iter().sum::<u64>();
        let [user, nice, sys, idle, wait, irq, soft, steal, guest, gnice] = ticks;
        for n in [
            (user + nice).saturating_sub(guest + gnice),
            sys + irq + soft,
            idle,
            wait,
            steal,
            guest + gnice,
        ] {
            cells.push(((n * 100 + total / 2) / total).to_string())
        }
        cells
    }
    fn summary(&self, out: &mut dyn Write, unit: u8) -> io::Result<()> {
        let u = char::from(unit);
        for (label, key) in [
            ("total memory", "MemTotal"),
            ("used memory", "used"),
            ("active memory", "Active"),
            ("inactive memory", "Inactive"),
            ("free memory", "MemFree"),
            ("buffer memory", "Buffers"),
            ("swap cache", "cache"),
            ("total swap", "SwapTotal"),
            ("used swap", "swapped"),
            ("free swap", "SwapFree"),
        ] {
            let n = match key {
                "used" => self.m("MemTotal").saturating_sub(self.m("MemAvailable")),
                "cache" => self.cache(),
                "swapped" => self.swapped(),
                _ => {
                    writeln!(out, "{:>13} {u} {label}", self.optional(key, unit))?;
                    continue;
                }
            };
            writeln!(out, "{:>13} {u} {label}", scale(n, unit))?
        }
        for (n, label) in self.cpu.iter().zip([
            "non-nice user",
            "nice user",
            "system",
            "idle",
            "IO-wait",
            "IRQ",
            "softirq",
            "stolen",
            "non-nice guest",
            "nice guest",
        ]) {
            writeln!(out, "{n:>13} {label} cpu ticks")?
        }
        for (key, label) in [
            ("pgpgin", "K paged in"),
            ("pgpgout", "K paged out"),
            ("pswpin", "pages swapped in"),
            ("pswpout", "pages swapped out"),
        ] {
            writeln!(out, "{:>13} {label}", self.v(key))?
        }
        for (key, label) in [
            ("intr", "interrupts"),
            ("ctxt", "CPU context switches"),
            ("btime", "boot time"),
            ("processes", "forks"),
        ] {
            writeln!(out, "{:>13} {label}", self.s(key))?
        }
        Ok(())
    }
}
// procps C-locale widths from the Linux captures.
fn columns(out: &mut dyn Write, cells: &[String], wide: bool) -> io::Result<()> {
    for (i, value) in cells.iter().enumerate() {
        let width = match i {
            0 | 1 | 12.. => {
                if wide {
                    3
                } else {
                    2
                }
            }
            2..=5 => {
                if wide {
                    12
                } else {
                    6
                }
            }
            8 | 9 => 5,
            _ => 4,
        };
        let width = width + usize::from(wide && i <= 1);
        if i != 0 {
            write!(out, " ")?
        }
        write!(out, "{value:>width$}")?
    }
    Ok(())
}
/// Where a report repeats its headings.
pub(crate) struct Heading {
    /// The rows between two headings, or none for one heading alone.
    every: Option<usize>,
    /// Whether an earlier table had the only heading.
    shown: bool,
}
impl Heading {
    /// The rows of the terminal less the headings and a line for the prompt. Output that
    /// goes elsewhere counts as a terminal of 24 rows.
    fn new(once: bool) -> Self {
        use std::os::fd::AsFd;
        let rows = match bu_sys::terminal::window_size(io::stdout().as_fd()) {
            Ok(size) if size.ws_row > 0 => usize::from(size.ws_row),
            _ => 24,
        };
        Self {
            every: rows.checked_sub(3).filter(|&rows| rows > 0 && !once),
            shown: false,
        }
    }
    pub(crate) fn due(&self, row: usize) -> bool {
        !self.shown && row == 0 || self.every.is_some_and(|every| row % every == 0)
    }
}
/// Cells set to the right in columns, each with a space before it.
pub(crate) fn write_row<T: std::fmt::Display>(
    out: &mut dyn Write,
    widths: &[usize],
    cells: impl IntoIterator<Item = T>,
) -> io::Result<()> {
    for (cell, width) in cells.into_iter().zip(widths) {
        write!(out, " {cell:>width$}")?
    }
    Ok(())
}
fn slabs(report: &[u8], heading: &Heading, out: &mut dyn Write) -> io::Result<()> {
    let rows = report
        .strip_prefix(b"slabinfo - version: 2.1\n")
        .ok_or_else(|| io::Error::other("unsupported slabinfo version"))?;
    let mut caches = rows
        .split(|&v| v == b'\n')
        .filter(|row| !row.is_empty() && !row.starts_with(b"#"))
        .map(|row| {
            let fields = row
                .split(u8::is_ascii_whitespace)
                .filter(|v| !v.is_empty())
                .collect::<Vec<_>>();
            if fields.len() != 16 {
                return Err(io::Error::other("malformed slabinfo"));
            }
            // Active objects, objects, the size of one, and the objects in a slab, which
            // the reference shows under Pages.
            let mut counts = [0u64; 4];
            for (count, field) in counts.iter_mut().zip(&fields[1..]) {
                *count = std::str::from_utf8(field)
                    .ok()
                    .and_then(|v| v.parse().ok())
                    .ok_or_else(|| io::Error::other("invalid slab count"))?
            }
            Ok((fields[0], counts))
        })
        .collect::<io::Result<Vec<_>>>()?;
    caches.sort_by_key(|(name, _)| *name);
    for (row, (name, counts)) in caches.iter().enumerate() {
        if heading.due(row) {
            writeln!(out, "Cache                       Num  Total   Size  Pages")?;
        }
        let name = &name[..name.len().min(24)];
        out.write_all(name)?;
        write!(out, "{:1$}", "", 24 - name.len())?;
        write_row(out, &[6; 4], counts)?;
        writeln!(out)?
    }
    Ok(())
}
/// The abbreviation of the zone, cut to its column, and the time now.
fn stamp(zone: &Zone) -> io::Result<(String, String)> {
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_err(io::Error::other)?;
    let now = Timestamp::new(now.as_secs() as i64, 0).ok();
    let part = |format| {
        now.and_then(|now| zone.format(now, format).ok())
            .ok_or_else(|| io::Error::other("invalid clock"))
    };
    let name = part("%Z")?.chars().take(19).collect();
    Ok((name, part("%Y-%m-%d %T")?))
}
fn run(parsed: bu_opt::Parsed<'_>) -> io::Result<u8> {
    let mut unit = b'K';
    let mut mode = "";
    let mut partition = None;
    let mut wide = false;
    let mut once = false;
    let mut timestamp = false;
    let mut skip = false;
    let mut active = false;
    for opt in parsed.options {
        match opt.name {
            "wide" => wide = true,
            "timestamp" => timestamp = true,
            "one-header" => once = true,
            "no-first" => skip = true,
            "unit" => match opt.value.unwrap().as_bytes() {
                [v @ (b'k' | b'K' | b'm' | b'M')] => unit = *v,
                _ => {
                    return Err(io::Error::other(
                        "-S requires k, K, m or M (default is KiB)",
                    ))
                }
            },
            "active" => active = true,
            // The count of forks is printed as soon as the option is seen.
            "forks" => {
                mode = "forks";
                break;
            }
            name => {
                if !mode.is_empty() && mode != name {
                    return Err(io::Error::other("conflicting report modes"));
                }
                mode = name;
                partition = opt.value
            }
        }
    }
    let operands = if mode == "forks" {
        &[]
    } else {
        parsed.operands.as_slice()
    };
    if operands.len() > 2 {
        return Err(io::Error::other("too many operands"));
    }
    let number = |i: usize, name: &str| {
        let Some(text) = operands.get(i) else {
            return Ok(None);
        };
        let words = text.to_string_lossy();
        match words.parse::<i128>() {
            Ok(n) if n < 0 => Err(format!("{name} must be positive integer")),
            Ok(n) => u32::try_from(n)
                .map(Some)
                .map_err(|_| format!("too large {name} value")),
            Err(_) => Err(format!("failed to parse argument: '{words}'")),
        }
        .map_err(io::Error::other)
    };
    let delay = number(0, "delay")?;
    if delay == Some(0) {
        return Err(io::Error::other("delay must be positive integer"));
    }
    let count = number(1, "count")?.unwrap_or(if delay.is_some() { u32::MAX } else { 1 });
    if cfg!(target_os = "macos") {
        return Err(io::Error::other("not supported on macOS"));
    }
    let proc = Proc::new("/");
    // Flush each sample together with its headings, including on pipes.
    let mut out = io::BufWriter::with_capacity(1 << 16, io::stdout().lock());
    if mode == "forks" {
        let n = proc
            .system_stat()?
            .into_iter()
            .find(|(k, _)| k == b"processes")
            .and_then(|(_, v)| v.first().copied())
            .ok_or_else(|| io::Error::other("missing processes"))?;
        writeln!(out, "{n:>13} forks")?;
        out.flush()?;
        return Ok(0);
    }
    let zone = Zone::load(std::env::var("TZ").ok().as_deref()).unwrap_or_else(|_| Zone::utc());
    let stamped = || timestamp.then(|| stamp(&zone)).transpose();
    let pause = || std::thread::sleep(Duration::from_secs(delay.unwrap_or(1).into()));
    let heading = Heading::new(once);
    match mode {
        "partition" => {
            let name = partition.unwrap_or_default().as_bytes();
            let name = name.strip_prefix(b"/dev/").unwrap_or(name);
            // A count of 0 still looks for the device, and prints the heading.
            for i in 0..count.max(1) {
                if i != 0 {
                    pause()
                }
                let disks = disk::read(&proc)?;
                match disk::find(&disks, name) {
                    Ok(disk) => disk::partition(&mut out, disk, i == 0, count != 0)?,
                    Err(message) => {
                        out.flush()?;
                        io::stderr()
                            .write_all(&[b"vmstat: ", message.as_slice(), b"\n"].concat())?;
                        return Ok(1);
                    }
                }
                out.flush()?;
            }
            return Ok(0);
        }
        "disk" | "slabs" => {
            for i in 0..count {
                if i != 0 {
                    pause()
                }
                // One heading is for the whole run, and not for each table.
                let heading = Heading {
                    shown: once && i != 0,
                    ..heading
                };
                if mode == "disk" {
                    let disks = disk::read(&proc)?;
                    disk::table(&mut out, &disks, &heading, wide, stamped()?.as_ref())?
                } else {
                    slabs(&proc.read("slabinfo")?, &heading, &mut out)?
                }
                out.flush()?;
            }
            return Ok(0);
        }
        "disk-sum" => {
            disk::sum(&mut out, &disk::read(&proc)?)?;
            out.flush()?;
            return Ok(0);
        }
        "stats" => {
            Sample::read(&proc)?.summary(&mut out, unit)?;
            out.flush()?;
            return Ok(0);
        }
        _ => {}
    }
    let mut labels = "r b swpd free buff cache si so bi bo in cs us sy id wa st gu"
        .split_whitespace()
        .map(String::from)
        .collect::<Vec<_>>();
    if active {
        labels[4] = "inact".into();
        labels[5] = "active".into()
    }
    let mut last = Instant::now();
    let mut prev = if skip {
        Some(Sample::read(&proc)?)
    } else {
        None
    };
    // The average since boot counts as a row, also when -y leaves it out.
    let first = usize::from(skip);
    for i in 0..count.max(1) as usize {
        if prev.is_some() {
            pause()
        }
        let now = Instant::now();
        let sample = Sample::read(&proc)?;
        let secs = if prev.is_some() {
            now.duration_since(last).as_secs_f64()
        } else {
            String::from_utf8_lossy(&proc.read("uptime")?)
                .split_whitespace()
                .next()
                .and_then(|s| s.parse::<f64>().ok())
                .filter(|n| n.is_finite() && *n > 0.)
                .ok_or_else(|| io::Error::other("invalid uptime"))?
        };
        let time = stamped()?;
        if i == 0 || heading.due(i + first) {
            write!(
                out,
                "{}",
                if wide {
                    "--procs-- -----------------------memory---------------------- ---swap-- -----io---- -system-- ----------cpu----------"
                } else {
                    "procs -----------memory---------- ---swap-- -----io---- -system-- -------cpu-------"
                }
            )?;
            if time.is_some() {
                write!(out, " -----timestamp-----")?
            }
            writeln!(out)?;
            columns(&mut out, &labels, wide)?;
            if let Some((zone, _)) = &time {
                write!(out, " {zone:>19}")?
            }
            writeln!(out)?
        }
        columns(
            &mut out,
            &sample.values(prev.as_ref(), secs, active, unit),
            wide,
        )?;
        if let Some((_, time)) = &time {
            write!(out, " {time}")?
        }
        writeln!(out)?;
        out.flush()?;
        last = now;
        prev = Some(sample)
    }
    Ok(0)
}

use bu_opt::{Arg, Spec};
use std::{
    io::{self, Write},
    os::unix::ffi::OsStrExt,
    process::ExitCode,
};
pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    if let Err(e) = bu_sys::default_sigpipe() {
        eprintln!("vmstat: {}", bu_diag::file_error(&e));
        return ExitCode::FAILURE;
    }
    let args = argv.skip(1).collect::<Vec<_>>();
    let specs = &[
        Spec::new("active", Some('a'), Arg::Flag),
        Spec::new("forks", Some('f'), Arg::Flag),
        Spec::new("slabs", Some('m'), Arg::Flag),
        Spec::new("one-header", Some('n'), Arg::Flag),
        Spec::new("stats", Some('s'), Arg::Flag),
        Spec::new("disk", Some('d'), Arg::Flag),
        Spec::new("disk-sum", Some('D'), Arg::Flag),
        Spec::new("partition", Some('p'), Arg::Required),
        Spec::new("unit", Some('S'), Arg::Required),
        Spec::new("timestamp", Some('t'), Arg::Flag),
        Spec::new("wide", Some('w'), Arg::Flag),
        Spec::new("no-first", Some('y'), Arg::Flag),
        Spec::new("help", Some('h'), Arg::Flag),
        Spec::new("version", Some('V'), Arg::Flag),
    ];
    let parsed = match bu_opt::parse_native(specs, &args, false, |_| false) {
        Ok(p) => p,
        Err(e) => {
            let _ = io::stderr().write_all(&[b"vmstat: ".as_slice(), e.as_bytes(), b"\n"].concat());
            return ExitCode::FAILURE;
        }
    };
    for o in &parsed.options {
        match o.name {
            "help" => {
                return bu_diag::Diagnostics("vmstat").report_help("Usage: vmstat [options] [SECONDS [COUNT]]\n-a active memory, -s summary, -f forks, -m slabs, -S k|K|m|M units\n-w widen columns, -t timestamp, -n one header, -y omit boot average\n-d disks, -D disk totals, -p DEVICE one disk or partition\n", 0);
            }
            "version" => {
                return bu_diag::Diagnostics("vmstat").report_version(env!("CARGO_PKG_VERSION"), 0);
            }
            _ => {}
        }
    }
    match run(parsed) {
        Ok(code) => ExitCode::from(code),
        Err(e) => {
            eprintln!("vmstat: {}", bu_diag::file_error(&e));
            ExitCode::FAILURE
        }
    }
}
#[cfg(test)]
mod tests;
