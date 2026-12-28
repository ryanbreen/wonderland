//! The meters of the header: what each says, and how it is drawn as a bar, as text, as a
//! graph, or in large digits.
use crate::{
    cells::{Grid, Line, Style},
    number::human,
    settings::{Opt, Settings},
    system::{Source, System, Units},
    theme::{El, Theme},
};
use bu_time::{Timestamp, Zone};
use std::collections::{HashMap, VecDeque};

pub const BAR: u8 = 1;
pub const TEXT: u8 = 2;
pub const GRAPH: u8 = 3;
pub const LED: u8 = 4;

/// Name, title, what the list of available meters says where that is more, and first mode.
/// In the order of that list.
#[rustfmt::skip]
pub const METERS: [(&str, &str, &str, u8); 44] = [
    ("Clock", "Clock", "", TEXT),
    ("Date", "Date", "", TEXT),
    ("DateTime", "Date and Time", "", TEXT),
    ("LoadAverage", "Load average", "Load averages: 1 minute, 5 minutes, 15 minutes", TEXT),
    ("Load", "Load", "Load: average of ready processes in the last minute", TEXT),
    ("Memory", "Memory", "", BAR),
    ("Swap", "Swap", "", BAR),
    ("MemorySwap", "Memory & Swap", "Combined memory and swap usage", BAR),
    ("System", "System", "", TEXT),
    ("HugePages", "HugePages", "", BAR),
    ("Tasks", "Task counter", "", TEXT),
    ("Uptime", "Uptime", "", TEXT),
    ("Battery", "Battery", "", TEXT),
    ("Hostname", "Hostname", "", TEXT),
    ("AllCPUs", "CPUs (1/1)", "CPUs (1/1): all CPUs", BAR),
    ("AllCPUs2", "CPUs (1&2/2)", "CPUs (1&2/2): all CPUs in 2 shorter columns", BAR),
    ("AllCPUs4", "CPUs (1&2&3&4/4)", "CPUs (1&2&3&4/4): all CPUs in 4 shorter columns", BAR),
    ("AllCPUs8", "CPUs (1-8/8)", "CPUs (1-8/8): all CPUs in 8 shorter columns", BAR),
    ("LeftCPUs", "CPUs (1/2)", "CPUs (1/2): first half of list", BAR),
    ("RightCPUs", "CPUs (2/2)", "CPUs (2/2): second half of list", BAR),
    ("LeftCPUs2", "CPUs (1&2/4)", "CPUs (1&2/4): first half in 2 shorter columns", BAR),
    ("RightCPUs2", "CPUs (3&4/4)", "CPUs (3&4/4): second half in 2 shorter columns", BAR),
    ("LeftCPUs4", "CPUs (1-4/8)", "CPUs (1-4/8): first half in 4 shorter columns", BAR),
    ("RightCPUs4", "CPUs (5-8/8)", "CPUs (5-8/8): second half in 4 shorter columns", BAR),
    ("LeftCPUs8", "CPUs (1-8/16)", "CPUs (1-8/16): first half in 8 shorter columns", BAR),
    ("RightCPUs8", "CPUs (9-16/16)", "CPUs (9-16/16): second half in 8 shorter columns", BAR),
    ("Blank", "Blank", "", TEXT),
    ("PressureStallCPUSome", "PSI some CPU", "Pressure Stall Information, some cpu", TEXT),
    ("PressureStallIOSome", "PSI some IO", "Pressure Stall Information, some io", TEXT),
    ("PressureStallIOFull", "PSI full IO", "Pressure Stall Information, full io", TEXT),
    ("PressureStallIRQFull", "PSI full IRQ", "Pressure Stall Information, full irq", TEXT),
    ("PressureStallMemorySome", "PSI some memory", "Pressure Stall Information, some memory", TEXT),
    ("PressureStallMemoryFull", "PSI full memory", "Pressure Stall Information, full memory", TEXT),
    ("ZFSARC", "ZFS ARC", "", TEXT),
    ("ZFSCARC", "ZFS CARC", "ZFS CARC: Compressed ARC statistics", TEXT),
    ("Zram", "Zram", "", BAR),
    ("DiskIO", "Disk IO", "", TEXT),
    ("NetworkIO", "Network IO", "", TEXT),
    ("SELinux", "SELinux", "SELinux state overview", TEXT),
    ("Systemd", "Systemd state", "Systemd system state and unit overview", TEXT),
    ("SystemdUser", "Systemd user state", "Systemd user state and unit overview", TEXT),
    ("FileDescriptors", "File Descriptors", "Number of allocated/available file descriptors", TEXT),
    ("GPU", "GPU usage", "", BAR),
    ("CPU", "CPU", "CPU average", BAR),
];

/// The meters that have a source on this system. macOS and FreeBSD have none for the others.
pub fn offered(native: bool) -> impl Iterator<Item = &'static str> {
    let names = METERS.iter().map(|m| m.0);
    names.filter(move |name| known(name, native))
}
pub fn known(name: &str, native: bool) -> bool {
    let linux = || {
        name.starts_with("PressureStall")
            || name.starts_with("ZFS")
            || name.starts_with("Systemd")
            || ["HugePages", "Battery", "Zram", "DiskIO", "NetworkIO"].contains(&name)
            || ["SELinux", "FileDescriptors", "GPU"].contains(&name)
    };
    (listed(name).is_some() || processor(name).is_some()) && (!native || !linux())
}

/// The number of the processor in `CPU(1)`.
fn processor(name: &str) -> Option<usize> {
    name.strip_prefix("CPU(")?.strip_suffix(')')?.parse().ok()
}
fn listed(name: &str) -> Option<&'static (&'static str, &'static str, &'static str, u8)> {
    METERS.iter().find(|m| m.0 == name)
}
pub fn default_mode(name: &str) -> u8 {
    listed(name).map_or(BAR, |m| m.3)
}
/// What the setup screen calls a meter. The file counts processors from 1.
pub fn title(name: &str, from_one: bool) -> String {
    match (listed(name), processor(name)) {
        (Some(meter), _) => meter.1.into(),
        (_, Some(n)) => format!("CPU {}", n.saturating_sub(usize::from(!from_one))),
        _ => name.into(),
    }
}
/// What the list of all meters says of one.
pub fn about(name: &str, from_one: bool) -> String {
    match listed(name) {
        Some(meter) if !meter.2.is_empty() => meter.2.into(),
        _ => title(name, from_one),
    }
}
/// Whether it can only be text, or text and large digits.
fn text_only(name: &str) -> bool {
    const ONLY: [&str; 9] = [
        "Uptime",
        "Clock",
        "Date",
        "DateTime",
        "Hostname",
        "System",
        "SELinux",
        "Systemd",
        "SystemdUser",
    ];
    ONLY.contains(&name) || name == "Blank"
}
fn has_digits(name: &str) -> bool {
    !text_only(name) || ["Uptime", "Clock", "Date", "DateTime"].contains(&name)
}
/// The mode that Space changes it to in the setup screen.
pub fn next_mode(name: &str, mode: u8) -> u8 {
    let modes: &[u8] = match (text_only(name), has_digits(name)) {
        (false, _) => &[BAR, TEXT, GRAPH, LED],
        (_, true) => &[TEXT, LED],
        _ => &[TEXT],
    };
    let at = modes.iter().position(|&m| m == mode).map_or(0, |n| n + 1);
    modes[at % modes.len()]
}
pub fn mode_name(mode: u8) -> &'static str {
    match mode {
        BAR => "Bar",
        GRAPH => "Graph",
        LED => "LED",
        _ => "Text",
    }
}

/// The files that a meter needs.
pub fn sources(name: &str, settings: &Settings) -> Vec<Source> {
    match name {
        "LoadAverage" | "Load" => vec![Source::Load],
        "Uptime" => vec![Source::Uptime],
        "HugePages" => vec![Source::HugePages],
        "Battery" => vec![Source::Battery],
        "ZFSARC" | "ZFSCARC" | "Memory" | "MemorySwap" => vec![Source::Arc],
        "Zram" => vec![Source::Zram],
        "DiskIO" => vec![Source::Disks],
        "NetworkIO" => vec![Source::Network],
        "Systemd" => vec![Source::Units],
        "SystemdUser" => vec![Source::UserUnits],
        "FileDescriptors" => vec![Source::Files],
        _ if name.starts_with("Pressure") => vec![Source::Pressure],
        _ if name.contains("CPU") => {
            let shown = [
                (Opt::ShowCpuFrequency, Source::Frequency),
                (Opt::ShowCpuTemperature, Source::Temperature),
            ];
            let shown = shown.into_iter().filter(|s| settings.on(s.0));
            shown.map(|s| s.1).collect()
        }
        _ => Vec::new(),
    }
}

/// What a meter says.
#[derive(Default)]
struct Reading {
    caption: String,
    parts: Vec<(f64, Style)>,
    total: f64,
    /// Beside the bar.
    text: String,
    /// In place of it.
    line: Line,
}

/// What the meters are drawn from.
pub struct Header<'a> {
    pub system: &'a System,
    pub settings: &'a Settings,
    pub theme: &'a Theme,
    /// Processes, threads, kernel threads, and those that run.
    pub counts: [usize; 4],
    /// Of graphics processors: what each engine worked in nanoseconds, in this many seconds.
    pub engines: &'a [(String, u64)],
    pub span: f64,
    pub zone: &'a Zone,
    pub now: i64,
    pub host: &'a str,
    pub about: &'a str,
    pub ascii: bool,
}

/// The past of each graph, the newest last, in sixteenths.
#[derive(Default)]
pub struct History {
    past: HashMap<(String, usize, usize), VecDeque<f64>>,
}
const KEPT: usize = 1024;
const UNLIMITED: u64 = i32::MAX as u64;

/// A line in pieces that have different looks: `caption|text` and so on.
fn pieces(theme: &Theme, parts: &[(El, &str)]) -> Line {
    let mut line = Line::default();
    for (el, text) in parts {
        line.push(text, theme.get(*el));
    }
    line
}
fn per_second(bytes: f64) -> String {
    format!("{}iB/s", human(bytes / 1024.))
}

impl Header<'_> {
    fn line(&self, parts: &[(El, &str)]) -> Line {
        pieces(self.theme, parts)
    }
    fn style(&self, el: El) -> Style {
        self.theme.get(el)
    }

    /// The processors that a meter of many shows, and in how many columns.
    fn group(&self, name: &str) -> Option<(std::ops::Range<usize>, usize)> {
        let all = self.system.processors();
        let half = all.div_ceil(2);
        let (range, rest) = if let Some(rest) = name.strip_prefix("AllCPUs") {
            (0..all, rest)
        } else if let Some(rest) = name.strip_prefix("LeftCPUs") {
            (0..half, rest)
        } else {
            (half..all, name.strip_prefix("RightCPUs")?)
        };
        // A file can have any number there.
        Some((range, rest.parse().unwrap_or(1).max(1)))
    }

    pub fn height(&self, name: &str, mode: u8) -> usize {
        let one = match mode {
            _ if !known(name, self.settings.native) => 0,
            _ if name == "Blank" => 1,
            LED if has_digits(name) => 3,
            GRAPH if !text_only(name) => 4,
            _ => 1,
        };
        match self.group(name) {
            Some((range, columns)) => range.len().div_ceil(columns).max(1) * one,
            None => one,
        }
    }

    /// Draw a meter, whose text can go on until `end`.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &self,
        grid: &mut Grid,
        history: &mut History,
        (row, col): (usize, usize),
        (width, end): (usize, usize),
        (name, mode): (&str, u8),
        key: usize,
        sample: bool,
    ) {
        if !known(name, self.settings.native) {
            return;
        }
        let mut one = |place: (usize, usize), size: (usize, usize), reading, n| {
            let key = (name.to_string(), key, n);
            self.draw_one(
                grid,
                history,
                place,
                size,
                (name, mode),
                (reading, key),
                sample,
            );
        };
        if name == "MemorySwap" {
            let half = width / 2;
            one((row, col), (half, col + half), self.memory(), 0);
            let col = col + width - half;
            return one((row, col), (half, end), self.swap(), 1);
        }
        let Some((range, columns)) = self.group(name) else {
            return one((row, col), (width, end), self.reading(name), 0);
        };
        // The room that does not divide goes to the first columns.
        let (own, more) = (width / columns, width % columns);
        let rows = range.len().div_ceil(columns);
        let height = match mode {
            LED => 3,
            GRAPH => 4,
            _ => 1,
        };
        for (n, cpu) in range.enumerate() {
            let (column, line) = (n / rows, n % rows);
            let left = col + column * own + column.min(more);
            let end = if column + 1 == columns {
                end
            } else {
                left + own
            };
            one(
                (row + line * height, left),
                (own, end),
                self.cpu(cpu + 1),
                n,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_one(
        &self,
        grid: &mut Grid,
        history: &mut History,
        (row, col): (usize, usize),
        (width, end): (usize, usize),
        (name, mode): (&str, u8),
        (reading, key): (Reading, (String, usize, usize)),
        sample: bool,
    ) {
        match mode {
            LED if has_digits(name) => {
                // The long text of a battery has no digits after the first.
                let text = match name {
                    "Battery" => format!("Battery: {}", reading.text),
                    _ => reading.line.text(),
                };
                let line = Line::new(&text, self.style(El::Led));
                // The number of a processor is a name.
                let name = match name.contains("CPU") && !name.starts_with("Pressure") {
                    true => reading.caption.chars().count(),
                    false => 0,
                };
                self.digits(grid, (row, col), end, &line, name);
            }

            GRAPH if !text_only(name) => {
                let past = history.past.entry(key).or_default();
                if sample || past.is_empty() {
                    let value: f64 = reading.parts.iter().map(|p| p.0).sum();
                    past.push_back((value / reading.total.max(f64::MIN_POSITIVE)).clamp(0., 1.));
                    if past.len() > KEPT {
                        past.pop_front();
                    }
                }
                self.graph(grid, (row, col), width, &reading.caption, past);
            }
            BAR if !text_only(name) => self.bar(grid, (row, col), width, &reading),
            _ => drop(grid.line(row, col, end, &reading.line, 0)),
        }
    }

    fn bar(&self, grid: &mut Grid, (row, col): (usize, usize), width: usize, reading: &Reading) {
        // Where there is no room, the next one goes over the end of this one.
        let end = col + width.max(4) - 1;
        grid.text(row, col, col + 3, &reading.caption, self.style(El::Caption));
        let border = self.style(El::Border);
        grid.put(row, col + 3, end, '[', border);
        grid.put(row, end, end + 1, ']', border);
        let (start, inner) = (col + 4, width.saturating_sub(5));
        // Without colors each part has a sign of its own.
        let signs = if self.theme.monochrome {
            "|#*@$%&."
        } else {
            "||||||||"
        };
        let mut looks = Vec::with_capacity(inner);
        for (n, (value, style)) in reading.parts.iter().enumerate() {
            if *value > 0. && reading.total > 0. {
                let cells = (value / reading.total * inner as f64).ceil() as usize;
                let sign = signs.chars().nth(n % signs.len()).unwrap_or('|');
                let room = (inner - looks.len()).min(cells);
                looks.extend(std::iter::repeat_n((sign, *style), room));
            }
        }
        // Of a text that is too long, the words at its end are left out.
        let mut text: Vec<char> = reading.text.chars().collect();
        if text.len() > inner {
            let word = text[..=inner].iter().rposition(|&c| c == ' ');
            text.truncate(word.unwrap_or(inner));
            while text.last() == Some(&' ') {
                text.pop();
            }
        }
        let first = inner - text.len();
        for n in 0..inner {
            let (mut ch, style) = match looks.get(n) {
                Some(&look) => look,
                None => (' ', self.style(El::BarText)),
            };
            if n >= first && (text[n - first] != ' ' || looks.len() <= n) {
                ch = text[n - first];
            }
            grid.put(row, start + n, end, ch, style);
        }
    }

    fn graph(
        &self,
        grid: &mut Grid,
        (row, col): (usize, usize),
        width: usize,
        caption: &str,
        past: &VecDeque<f64>,
    ) {
        grid.text(row, col, col + 3, caption, self.style(El::Caption));
        let inner = width.saturating_sub(3);
        let empty = (2 * inner).saturating_sub(past.len());
        let level = |n: usize| {
            let value = n
                .checked_sub(empty)
                .and_then(|n| past.get(n + past.len().saturating_sub(2 * inner)));
            // The lowest dots are always there.
            ((value.copied().unwrap_or(0.) * 16.).round() as usize).max(1)
        };
        for x in 0..inner {
            let pair = [level(2 * x), level(2 * x + 1)];
            for line in 0..4 {
                let dots = pair.map(|l| l.saturating_sub(4 * (3 - line)).min(4));
                let el = if line == 0 {
                    El::GraphHigh
                } else {
                    El::GraphLow
                };
                if dots != [0, 0] {
                    let ch = if self.ascii {
                        ascii_dots(dots)
                    } else {
                        braille(dots)
                    };
                    grid.put(row + line, col + 3 + x, col + width, ch, self.style(el));
                }
            }
        }
    }

    /// Digits of three rows, but not in the first `name` characters.
    fn digits(
        &self,
        grid: &mut Grid,
        (row, col): (usize, usize),
        end: usize,
        line: &Line,
        name: usize,
    ) {
        let mut col = col;
        let (shapes, base) = if self.ascii {
            (ASCII_DIGITS, 2)
        } else {
            (DIGITS, 1)
        };
        for (at, &(c, style)) in line.0.iter().enumerate() {
            match c.to_digit(10).filter(|_| at >= name) {
                // One that has no room is not there at all.
                Some(_) if col + 4 > end => break,
                Some(digit) => {
                    for (n, shape) in shapes.iter().enumerate() {
                        let part = shape.chars().skip(digit as usize * 4).take(4);
                        for (x, c) in part.enumerate() {
                            grid.put(row + n, col + x, end, c, style);
                        }
                    }
                    col += 4;
                }
                None => col = grid.put(row + base, col, end, c, style),
            }
        }
    }

    fn cpu(&self, n: usize) -> Reading {
        let on = |option| self.settings.on(option);
        let single = self.system.processors() == 1;
        let caption = match n {
            0 => "Avg".into(),
            _ if single => "CPU".into(),
            n => format!("{:3}", n - usize::from(!on(Opt::CpuCountFromOne))),
        };
        let Some(cpu) = self.system.cpus.get(n).filter(|c| c.online) else {
            let mut line = Line::new(&caption, self.style(El::Caption));
            line.push(" offline", self.style(El::BarText));
            return Reading {
                caption,
                line,
                text: "offline".into(),
                total: 100.,
                ..Default::default()
            };
        };
        let detailed = on(Opt::DetailedCpuTime);
        let guests = cpu.steal + cpu.guest;
        let system = cpu.system + cpu.irq + cpu.soft_irq;
        let mut parts = vec![
            (cpu.nice, self.style(El::CpuNice)),
            (cpu.user, self.style(El::CpuUser)),
        ];
        let mut line = self.line(&[(El::Caption, &caption), (El::Caption, ":")]);
        let mut say = |label: &str, value: f64, el: El| {
            line.push(label, self.style(El::Caption));
            line.push(&format!("{value:5.1}% "), self.style(el));
        };
        say("", cpu.user, El::CpuUser);
        if detailed {
            parts.extend([
                (cpu.system, self.style(El::CpuSystem)),
                (cpu.irq, self.style(El::CpuIrq)),
                (cpu.soft_irq, self.style(El::CpuSoftIrq)),
                (cpu.steal, self.style(El::CpuGuest)),
                (cpu.guest, self.style(El::CpuGuest)),
                (cpu.wait, self.style(El::CpuWait)),
            ]);
            say("sy:", cpu.system, El::CpuSystem);
            say("ni:", cpu.nice, El::CpuNiceValue);
            say("hi:", cpu.irq, El::CpuIrq);
            say("si:", cpu.soft_irq, El::CpuSoftIrq);
            say("st:", cpu.steal, El::CpuGuest);
            say("gu:", cpu.guest, El::CpuGuest);
            say("wa:", cpu.wait, El::CpuWait);
        } else {
            parts.extend([
                (system, self.style(El::CpuSystem)),
                (guests, self.style(El::CpuIrq)),
            ]);
            say("sys:", system, El::CpuSystem);
            say("low:", cpu.nice, El::CpuNiceValue);
            say("vir:", guests, El::CpuGuest);
        }
        line.0.pop();
        let mut used = cpu.nice + cpu.user + system;
        if !detailed || on(Opt::AccountGuest) {
            used += guests;
        }
        let mut text = Vec::new();
        if on(Opt::ShowCpuUsage) {
            text.push(format!("{used:.1}%"));
        }
        if on(Opt::ShowCpuFrequency) {
            let speed = cpu
                .frequency
                .map_or("N/A".into(), |mhz| format!("{mhz:.0}MHz"));
            line.push(" freq: ", self.style(El::Caption));
            line.push(&speed, self.style(El::Value));
            text.push(speed);
        }
        if on(Opt::ShowCpuTemperature) {
            let degrees = cpu.temperature.map_or("N/A".into(), |c| {
                if on(Opt::DegreeFahrenheit) {
                    format!("{:.0}\u{b0}F", c * 9. / 5. + 32.)
                } else {
                    format!("{c:.0}\u{b0}C")
                }
            });
            let degrees = if self.ascii {
                degrees.replace('\u{b0}', "")
            } else {
                degrees
            };
            line.push(" temp:", self.style(El::Caption));
            line.push(&degrees, self.style(El::Value));
            text.push(degrees);
        }
        Reading {
            caption,
            parts,
            total: 100.,
            text: text.join(" "),
            line,
        }
    }

    fn memory(&self) -> Reading {
        let m = &self.system.memory;
        let size = |n: u64| human(n as f64);
        let cached = self.settings.on(Opt::ShowCachedMemory);
        let mut parts = vec![
            (m.used as f64, self.style(El::MemoryUsed)),
            (m.shared as f64, self.style(El::MemoryShared)),
            (m.compressed as f64, self.style(El::Compressed)),
        ];
        if cached {
            parts.push((m.buffers as f64, self.style(El::Buffers)));
            parts.push((m.cache as f64, self.style(El::Cache)));
        }
        let (label, buffers, cache) = match cached {
            true => (El::Caption, El::BuffersValue, El::Cache),
            false => (El::Shadow, El::Shadow, El::Shadow),
        };
        Reading {
            caption: "Mem".into(),
            parts,
            total: m.total as f64,
            text: format!(
                "{}/{}",
                size(m.used + m.shared + m.compressed),
                size(m.total)
            ),
            line: self.line(&[
                (El::Caption, "Mem:"),
                (El::Value, &size(m.total)),
                (El::Caption, " used:"),
                (El::MemoryUsed, &size(m.used)),
                (El::Caption, " shared:"),
                (El::MemoryShared, &size(m.shared)),
                (El::Caption, " compressed:"),
                (El::Compressed, &size(m.compressed)),
                (label, " buffers:"),
                (buffers, &size(m.buffers)),
                (label, " cache:"),
                (cache, &size(m.cache)),
                (El::Caption, " available:"),
                (El::Value, &size(m.available)),
            ]),
        }
    }

    fn swap(&self) -> Reading {
        let m = &self.system.memory;
        let size = |n: u64| human(n as f64);
        Reading {
            caption: "Swp".into(),
            parts: vec![
                (m.swap_used as f64, self.style(El::SwapUsed)),
                (m.swap_cache as f64, self.style(El::Cache)),
                (m.swap_front as f64, self.style(El::Compressed)),
            ],
            total: m.swap as f64,
            text: format!("{}/{}", size(m.swap_used), size(m.swap)),
            line: self.line(&[
                (El::Caption, "Swp:"),
                (El::Value, &size(m.swap)),
                (El::Caption, " used:"),
                (El::Value, &size(m.swap_used)),
                (El::Caption, " cache:"),
                (El::Cache, &size(m.swap_cache)),
                (El::Caption, " frontswap:"),
                (El::Compressed, &size(m.swap_front)),
            ]),
        }
    }

    fn load(&self, all: bool) -> Reading {
        let [one, five, fifteen] = self.system.load;
        let processors = self.system.processors() as f64;
        // The bar is full at the next step above the load.
        let (el, total) = match one {
            n if n < 1. => (El::LoadLow, 1.),
            n if n < processors => (El::LoadMedium, processors),
            _ => (El::LoadHigh, 2. * processors),
        };
        let (first, second, third) = (
            format!("{one:.2}"),
            format!("{five:.2}"),
            format!("{fifteen:.2}"),
        );
        let (text, line) = if all {
            let line = self.line(&[
                (El::Caption, "Load average: "),
                (El::AverageOne, &first),
                (El::AverageFive, &format!(" {second}")),
                (El::AverageFifteen, &format!(" {third}")),
            ]);
            (format!("{first}/{second}/{third}"), line)
        } else {
            let line = self.line(&[(El::Caption, "Load: "), (El::LoadValue, &first)]);
            (first, line)
        };
        Reading {
            caption: "Loa".into(),
            parts: vec![(one, self.style(el))],
            total,
            text,
            line,
        }
    }

    fn tasks(&self) -> Reading {
        let [processes, threads, kernel, running] = self.counts;
        let running = self.system.running(running);
        let hidden = |option| self.settings.on(option);
        let count = |hide: bool| if hide { El::KernelCount } else { El::Good };
        let caption = |hide: bool| if hide { El::KernelCount } else { El::Caption };
        let (no_threads, no_kernel) =
            (hidden(Opt::HideUserThreads), hidden(Opt::HideKernelThreads));
        let own = processes - kernel;
        let total = (processes + threads) as f64;
        Reading {
            caption: "Tas".into(),
            parts: vec![
                (kernel as f64, self.style(El::CpuSystem)),
                (threads as f64, self.style(El::ThreadBar)),
                (own as f64, self.style(El::TaskBar)),
            ],
            total,
            text: format!("{running}/{total}"),
            line: self.line(&[
                (El::Caption, "Tasks: "),
                (El::Value, &own.to_string()),
                (caption(no_threads), ", "),
                (count(no_threads), &threads.to_string()),
                (caption(no_threads), " thr"),
                (caption(no_kernel), ", "),
                (count(no_kernel), &kernel.to_string()),
                (caption(no_kernel), " kthr"),
                (El::Caption, "; "),
                (El::Good, &running.to_string()),
                (El::Caption, " running"),
            ]),
        }
    }

    fn pressure(&self, name: &str) -> Reading {
        let kind = if name.ends_with("Some") {
            "some"
        } else {
            "full"
        };
        let what = name.trim_start_matches("PressureStall");
        let what = &what[..what.len() - 4];
        let label = if what == "Memory" { "memory" } else { what };
        let file = what.to_ascii_lowercase();
        let values = self.system.pressure.get(&format!("{kind} {file}"));
        let [a, b, c] = values
            .copied()
            .unwrap_or_default()
            .map(|v| format!("{v:5.2}%"));
        Reading {
            caption: "PSI".into(),
            parts: vec![(values.map_or(0., |v| v[0]), self.style(El::AverageOne))],
            total: 100.,
            text: format!("{kind} {file} {a} {b} {c}"),
            line: self.line(&[
                (
                    El::Caption,
                    &format!("PSI {kind} {:<8}", format!("{label}:")),
                ),
                (El::AverageOne, &a),
                (El::AverageFive, &format!(" {b}")),
                (El::AverageFifteen, &format!(" {c}")),
            ]),
        }
    }

    fn arc(&self) -> Reading {
        let caption = "ARC".to_string();
        let size = |n: u64| human(n as f64 / 1024.);
        let Some(arc) = &self.system.arc else {
            return Reading {
                caption,
                text: "0K/0K".into(),
                line: self.line(&[(El::Caption, "ARC:  "), (El::Unknown, "Unavailable")]),
                ..Default::default()
            };
        };
        let parts = [
            El::ArcFrequent,
            El::Cache,
            El::ArcOther,
            El::ArcHeaders,
            El::ArcOther,
        ];
        let [mfu, mru, anon, headers, rest] = arc.parts.map(size);
        Reading {
            caption,
            parts: arc
                .parts
                .iter()
                .zip(parts)
                .map(|(&n, el)| (n as f64, self.style(el)))
                .collect(),
            total: arc.max as f64,
            text: format!("{}/{}", size(arc.size), size(arc.max)),
            line: self.line(&[
                (El::Caption, "ARC: "),
                (El::Value, &size(arc.max)),
                (El::Caption, " Used:"),
                (El::Value, &size(arc.size)),
                (El::Caption, " MFU:"),
                (El::ArcFrequent, &mfu),
                (El::Caption, " MRU:"),
                (El::Cache, &mru),
                (El::Caption, " Anon:"),
                (El::ArcOther, &anon),
                (El::Caption, " Hdr:"),
                (El::ArcHeaders, &headers),
                (El::Caption, " Oth:"),
                (El::ArcOther, &rest),
            ]),
        }
    }

    fn compressed_arc(&self) -> Reading {
        let caption = "ARC".to_string();
        let sizes = self.system.arc.as_ref().and_then(|a| a.compressed);
        let Some((packed, whole)) = sizes.filter(|s| s.0 > 0) else {
            return Reading {
                caption,
                text: "N/A".into(),
                line: self.line(&[
                    (El::Caption, "ARC:  "),
                    (El::Unknown, "Compression Unavailable"),
                ]),
                ..Default::default()
            };
        };
        let size = |n: u64| human(n as f64 / 1024.);
        let ratio = format!("{:.2}:1", whole as f64 / packed as f64);
        Reading {
            caption,
            parts: vec![(packed as f64, self.style(El::ArcPacked))],
            total: whole as f64,
            line: self.line(&[
                (El::Caption, "ARC: "),
                (El::Value, &size(whole)),
                (El::Caption, " Uncompressed, "),
                (El::Value, &size(packed)),
                (El::Caption, " Compressed, "),
                (El::ArcRatio, &ratio),
                (El::Caption, " Ratio"),
            ]),
            text: ratio,
        }
    }

    fn huge_pages(&self) -> Reading {
        const COLORS: [El; 4] = [El::MemoryUsed, El::Cache, El::Buffers, El::SwapUsed];
        let size = |n: u64| human(n as f64);
        let all = &self.system.huge_pages;
        let total: u64 = all.iter().map(|h| h[0] * h[1]).sum();
        let used: u64 = all.iter().map(|h| h[0] * h[2]).sum();
        let mut line = self.line(&[(El::Caption, "HP:"), (El::Value, &size(total))]);
        let mut parts = Vec::new();
        for (&[page, _, taken], el) in all.iter().zip(COLORS) {
            let label = match page {
                1_048_576.. => format!(" {}G:", page >> 20),
                1024.. => format!(" {}M:", page >> 10),
                _ => format!(" {page}K:"),
            };
            line.push(&label, self.style(El::Caption));
            line.push(&size(page * taken), self.style(el));
            parts.push(((page * taken) as f64, self.style(el)));
        }
        if all.is_empty() {
            line.push(" used:", self.style(El::Caption));
            line.push("0K", self.style(El::MemoryUsed));
        }
        Reading {
            caption: "HP ".into(),
            parts,
            total: total as f64,
            text: format!("{}/{}", size(used), size(total)),
            line,
        }
    }

    fn zram(&self) -> Reading {
        let [disk, used, held] = self.system.zram;
        let size = |n: u64| human(n as f64 / 1024.);
        Reading {
            caption: "zrm".into(),
            parts: vec![
                (used as f64, self.style(El::Zram)),
                (held.saturating_sub(used) as f64, self.style(El::ZramHeld)),
            ],
            total: disk as f64,
            text: format!("{}({})/{}", size(used), size(held), size(disk)),
            line: self.line(&[
                (El::Caption, "zrm:"),
                (El::Value, &size(disk)),
                (El::Caption, " used:"),
                (El::Value, &size(used)),
                (El::Caption, " uncompressed:"),
                (El::Value, &size(held)),
            ]),
        }
    }

    fn disks(&self) -> Reading {
        let caption = "Dis".to_string();
        let Some(disks) = self.system.disks else {
            return Reading {
                caption,
                text: "init".into(),
                line: self.line(&[(El::Caption, "Disk IO: "), (El::Value, "initializing...")]),
                ..Default::default()
            };
        };
        let (read, written) = (per_second(disks.read), per_second(disks.written));
        let busy = format!("{:.1}%", disks.busy);
        Reading {
            caption,
            // The text is the sum of all disks, and the bar their mean.
            parts: vec![(
                disks.busy / disks.count.max(1) as f64,
                self.style(El::AverageOne),
            )],
            total: 100.,
            text: format!("r:{read} w:{written} {busy}"),
            line: self.line(&[
                (El::Caption, "Disk IO: "),
                (El::AverageOne, &busy),
                (El::Caption, " read: "),
                (El::CpuUser, &read),
                (El::Caption, " write: "),
                (El::Buffers, &written),
            ]),
        }
    }

    fn network(&self) -> Reading {
        let caption = "Net".to_string();
        let Some([received, packets_in, sent, packets_out]) = self.system.network else {
            return Reading {
                caption,
                text: "init".into(),
                line: self.line(&[(El::Caption, "Network: "), (El::Value, "initializing...")]),
                ..Default::default()
            };
        };
        let (rx, tx) = (per_second(received), per_second(sent));
        let packets = format!("{packets_in:.0}/{packets_out:.0}");
        Reading {
            caption,
            parts: vec![
                (received, self.style(El::CpuUser)),
                (sent, self.style(El::Buffers)),
            ],
            total: (received + sent).max(1.),
            text: format!("rx:{rx} tx:{tx} {packets}pkts/s"),
            line: self.line(&[
                (El::Caption, "Network: rx: "),
                (El::CpuUser, &rx),
                (El::Caption, " tx: "),
                (El::Buffers, &tx),
                (El::Caption, &format!(" ({packets} pkts/s)")),
            ]),
        }
    }

    /// The first engines have a color each.
    fn graphics(&self) -> Reading {
        const COLORS: [El; 4] = [
            El::GraphicsOne,
            El::GraphicsTwo,
            El::GraphicsThree,
            El::GraphicsFour,
        ];
        let share = |time: u64| time as f64 / 1e7 / self.span.max(1e-3);
        let all: u64 = self.engines.iter().map(|e| e.1).sum();
        let first = || self.engines.iter().take(COLORS.len());
        let shown: u64 = first().map(|e| e.1).sum();
        let mut parts: Vec<_> = first()
            .zip(COLORS)
            .map(|(e, el)| (share(e.1), self.style(el)))
            .collect();
        parts.push((share(all - shown), self.style(El::GraphicsRest)));
        let mut line = Line::default();
        let total = [("GPU", all)].into_iter();
        for (n, (name, time)) in total.chain(first().map(|e| (&*e.0, e.1))).enumerate() {
            let gap = if n > 0 { " " } else { "" };
            line.push(&format!("{gap}{name}:"), self.style(El::Caption));
            line.push(&format!("{:4.1}", share(time)), self.style(El::Value));
            line.push("%(", self.style(El::Caption));
            line.push(&crate::number::short(time), self.style(El::Value));
            line.push(")", self.style(El::Caption));
        }
        Reading {
            caption: "GPU".into(),
            parts,
            total: 100.,
            text: format!("{:.1}%", share(all)),
            line,
        }
    }

    fn units(&self, user: bool) -> Line {
        let units: &Units = &self.system.units[usize::from(user)];
        let count = |n: Option<u32>, el: El| match n {
            Some(n) => (el, n.to_string()),
            None => (El::Unknown, "?".into()),
        };
        let (failed_el, failed) = count(units.failed, El::Failed);
        let (all_el, all) = count(units.units, El::Value);
        let (jobs_el, jobs) = count(units.jobs, El::Failed);
        let (installed_el, installed) = count(units.installed, El::Value);
        let (state_el, state) = match units.state.as_str() {
            "" => (El::Unknown, "N/A"),
            s @ "running" => (El::Good, s),
            s => (El::ErrorValue, s),
        };
        self.line(&[
            (
                El::Caption,
                if user { "Systemd User: " } else { "Systemd: " },
            ),
            (state_el, state),
            (El::Caption, " ("),
            (failed_el, &failed),
            (El::Caption, "/"),
            (all_el, &all),
            (El::Caption, " failed) ("),
            (jobs_el, &jobs),
            (El::Caption, "/"),
            (installed_el, &installed),
            (El::Caption, " jobs)"),
        ])
    }

    fn reading(&self, name: &str) -> Reading {
        let time = |format: &str| {
            Timestamp::new(self.now, 0)
                .and_then(|t| self.zone.format(t, format))
                .unwrap_or_default()
        };
        let line = match name {
            "Memory" => return self.memory(),
            "Swap" => return self.swap(),
            "LoadAverage" => return self.load(true),
            "Load" => return self.load(false),
            "Tasks" => return self.tasks(),
            "ZFSARC" => return self.arc(),
            "ZFSCARC" => return self.compressed_arc(),
            "HugePages" => return self.huge_pages(),
            "Zram" => return self.zram(),
            "DiskIO" => return self.disks(),
            "NetworkIO" => return self.network(),
            _ if name.starts_with("Pressure") => return self.pressure(name),
            "CPU" => return self.cpu(0),
            _ if processor(name).is_some() => return self.cpu(processor(name).unwrap_or(0)),
            "GPU" => return self.graphics(),
            "FileDescriptors" => {
                let (open, most, full) = self.system.files.unwrap_or_default();
                // The kernel has a number even where it sets no limit.
                let most = match most {
                    UNLIMITED.. => "unlimited".into(),
                    _ => most.to_string(),
                };
                return Reading {
                    caption: "FDs".into(),
                    parts: vec![(open as f64, self.style(El::MemoryUsed))],
                    total: full as f64,
                    text: format!("{open}/{most}"),
                    line: self.line(&[
                        (El::Caption, "FDs: used: "),
                        (El::MemoryUsed, &open.to_string()),
                        (El::Caption, " max: "),
                        (El::FilesMost, &most),
                    ]),
                };
            }
            "Battery" => {
                let (value, short, long) = match self.system.battery {
                    None => (0., "N/A".into(), "N/A".into()),
                    Some((percent, mains)) => {
                        let (short, long) = match mains {
                            Some(true) => ("(A/C)", " (Running on A/C)"),
                            Some(false) => ("(bat)", " (Running on battery)"),
                            None => ("", ""),
                        };
                        (
                            percent,
                            format!("{percent:.1}%{short}"),
                            format!("{percent:.1}%{long}"),
                        )
                    }
                };
                return Reading {
                    caption: "Bat".into(),
                    parts: vec![(value, self.style(El::UptimeValue))],
                    total: 100.,
                    text: short,
                    line: self.line(&[(El::Caption, "Battery: "), (El::UptimeValue, &long)]),
                };
            }
            "Uptime" => {
                let text = self.system.uptime.map_or("(unknown)".into(), |seconds| {
                    let seconds = seconds as u64;
                    let days = seconds / 86_400;
                    // Such a long time asks for an update of the kernel.
                    let mark = if days > 100 { "(!)" } else { "" };
                    let days = match days {
                        0 => String::new(),
                        1 => "1 day, ".into(),
                        n => format!("{n} days{mark}, "),
                    };
                    let (hours, minutes) = (seconds / 3600 % 24, seconds / 60 % 60);
                    format!("{days}{hours:02}:{minutes:02}:{:02}", seconds % 60)
                });
                self.line(&[(El::Caption, "Uptime: "), (El::UptimeValue, &text)])
            }
            "Clock" => self.line(&[(El::Caption, "Time: "), (El::ClockValue, &time("%T"))]),
            "Date" => self.line(&[(El::Caption, "Date: "), (El::DateValue, &time("%F"))]),
            "DateTime" => self.line(&[
                (El::Caption, "Date & Time: "),
                (El::DateValue, &time("%F")),
                (El::DateValue, " "),
                (El::ClockValue, &time("%T")),
            ]),
            "Hostname" => self.line(&[(El::Caption, "Hostname: "), (El::ClockValue, self.host)]),
            "System" => self.line(&[(El::Caption, "System: "), (El::ClockValue, self.about)]),
            "SELinux" => {
                let mode = std::fs::read_to_string("/sys/fs/selinux/enforce").ok();
                let text = match mode.as_deref().map(str::trim) {
                    None => "disabled",
                    Some("1") => "enabled; mode: enforcing",
                    Some(_) => "enabled; mode: permissive",
                };
                self.line(&[(El::Caption, "SELinux: "), (El::Caption, text)])
            }
            "Systemd" => self.units(false),
            "SystemdUser" => self.units(true),
            _ => Line::default(),
        };
        Reading {
            line,
            ..Default::default()
        }
    }
}

/// U+2800 and a bit for each dot, of which the first row has 1 and 8.
fn braille([left, right]: [usize; 2]) -> char {
    const LEFT: [u32; 5] = [0, 0x40, 0x44, 0x46, 0x47];
    const RIGHT: [u32; 5] = [0, 0x80, 0xa0, 0xb0, 0xb8];
    char::from_u32(0x2800 + LEFT[left] + RIGHT[right]).unwrap_or(' ')
}
fn ascii_dots([left, right]: [usize; 2]) -> char {
    match left.max(right) {
        0 => ' ',
        1 | 2 => '.',
        _ => ':',
    }
}
/// The three rows of the digits from 0 to 9, four columns each.
const DIGITS: [&str; 3] = [
    "┌──┐  ┐ ╶──┐╶──┐╷  ╷┌──╴┌──╴╶──┐┌──┐┌──┐",
    "│  │  │ ┌──┘ ──┤└──┤└──┐├──┐   │├──┤└──┤",
    "└──┘  ╵ └──╴╶──┘   ╵╶──┘└──┘   ╵└──┘╶──┘",
];
const ASCII_DIGITS: [&str; 3] = [
    " __      __  __      __  __  __  __  __ ",
    "|  |   | __| __||__||__ |__    ||__||__|",
    "|__|   ||__  __|   | __||__|   ||__| __|",
];
