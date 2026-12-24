//! lscpu(1): the processors, how they share cores, sockets, and caches, and
//! what the kernel says of their weaknesses.
#![forbid(unsafe_code)]
mod arm;
mod firmware;
#[cfg(all(target_arch = "x86_64", target_os = "breenix"))]
mod intel;
mod machine;
mod output;

use bu_opt::{Arg::*, Spec};
use bu_table::{Column, Format, Kind as Form, Table};
use machine::{Cache, Cpu, Kind, Machine, BOOK, CORE, DRAWER, SOCKET};
use output::{list, mask, size, Summary};
use std::{
    ffi::{OsStr, OsString},
    io::{self, IsTerminal, Write},
    os::{fd::AsFd, unix::ffi::OsStrExt},
    path::Path,
    process::ExitCode,
};

const HELP: &str = "\
Usage: lscpu [OPTION]...
Show the processors and how they are arranged.

  -e, --extended[=LIST]    a table of processors
  -p, --parse[=LIST]       the same for programs, separated by commas
  -C, --caches[=LIST]      a table of caches
  -H, --list-columns       the columns LIST can name
      --output-all         every column of -e, -p, or -C
  -a, --all                processors on and off line (the default of -e)
  -b, --online             only those on line (the default of -p)
  -c, --offline            only those off line
  -B, --bytes              sizes in bytes
  -J, --json               JSON, for the summary, -e, and -C
  -r, --raw                -e and -C without alignment
  -s, --sysroot DIR        read DIR/proc and DIR/sys
  -x, --hex                sets of processors as masks
  -y, --physical           the hardware's numbers, not lscpu's
      --hierarchic[=WHEN]  group the summary: auto, always, or never
  -h, --help               this help
  -V, --version            the version
";

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::restore_sigpipe();
    let mut out = bu_diag::Reports::default();
    let status = match run(argv, &mut out) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            // An empty list of columns fails without a word.
            if !message.is_empty() {
                let line = [b"lscpu: ", message.as_encoded_bytes(), b"\n"].concat();
                let _ = io::stderr().lock().write_all(&line);
            }
            ExitCode::FAILURE
        }
    };
    out.finish(&bu_diag::Diagnostics(env!("CARGO_PKG_NAME")), status)
}

fn usage(mut message: OsString) -> OsString {
    message.push("\nTry 'lscpu --help' for more information.");
    message
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum View {
    Summary,
    Extended,
    Parse,
    Caches,
    Columns,
}

/// What is known beyond the files under the root: they alone describe a
/// snapshot, and the running system can be asked.
#[derive(Default)]
struct Live {
    modes: Option<&'static str>,
    firmware: Option<firmware::Firmware>,
    hypervisor: Option<(&'static str, &'static str)>,
    /// The kernel calls each cluster of processors a package.
    clustered: bool,
}

struct Options<'a> {
    columns: Option<&'a OsStr>,
    every: bool,
    raw: bool,
    json: bool,
    hex: bool,
    bytes: bool,
    physical: bool,
}

fn run(argv: impl Iterator<Item = OsString>, out: &mut bu_diag::Reports) -> Result<(), OsString> {
    let args: Vec<_> = argv.skip(1).collect();
    let parsed = bu_opt::parse_native(
        &[
            Spec::new("extended", Some('e'), Optional),
            Spec::new("parse", Some('p'), Optional),
            Spec::new("all", Some('a'), Flag),
            Spec::new("online", Some('b'), Flag),
            Spec::new("offline", Some('c'), Flag),
            Spec::new("raw", Some('r'), Flag),
            Spec::new("sysroot", Some('s'), Required),
            Spec::new("hex", Some('x'), Flag),
            Spec::new("physical", Some('y'), Flag),
            Spec::new("caches", Some('C'), Optional),
            Spec::new("json", Some('J'), Flag),
            Spec::new("hierarchic", None, Optional),
            Spec::new("list-columns", Some('H'), Flag),
            Spec::new("bytes", Some('B'), Flag),
            Spec::new("output-all", None, Flag),
            Spec::new("help", Some('h'), Flag),
            Spec::new("version", Some('V'), Flag),
        ],
        &args,
        false,
        |_| false,
    )
    .map_err(usage)?;
    match parsed
        .options
        .iter()
        .find(|o| matches!(o.name, "help" | "version"))
        .map(|o| o.name)
    {
        Some("help") => {
            out.bytes(&[HELP.as_bytes()]);
            return Ok(());
        }
        Some(_) => {
            out.line(format_args!(
                "{}",
                bu_diag::version_line("lscpu", env!("CARGO_PKG_VERSION"))
            ));
            return Ok(());
        }
        None => {}
    }
    if !parsed.operands.is_empty() {
        return Err(usage("bad usage".into()));
    }
    let mut root = None;
    let mut view = View::Summary;
    let mut columns = None;
    let mut filter = None;
    let mut nested = io::stdout().is_terminal();
    for opt in &parsed.options {
        let chosen = match opt.name {
            "extended" => View::Extended,
            "parse" => View::Parse,
            "caches" => View::Caches,
            "list-columns" => View::Columns,
            "sysroot" => {
                root = opt.value.map(Path::new);
                continue;
            }
            "online" | "offline" | "all" => {
                if filter
                    .replace(opt.name)
                    .is_some_and(|name| name != opt.name)
                {
                    return Err("mutually exclusive arguments: --all --online --offline".into());
                }
                continue;
            }
            "hierarchic" => {
                nested = match opt.value.map(OsStr::as_bytes) {
                    None | Some(b"always") => true,
                    Some(b"never") => false,
                    Some(b"auto") => io::stdout().is_terminal(),
                    Some(_) => return Err("unsupported --flat argument".into()),
                };
                continue;
            }
            _ => continue,
        };
        if view != View::Summary && view != chosen {
            return Err("mutually exclusive arguments: --caches --extended --parse".into());
        }
        view = chosen;
        columns = opt.value;
    }
    if filter.is_some() && view == View::Summary {
        return Err("options --all, --online and --offline may only be used with options --extended or --parse.".into());
    }
    let has = |name| parsed.options.iter().any(|o| o.name == name);
    let options = Options {
        columns,
        every: has("output-all"),
        raw: has("raw"),
        json: has("json"),
        hex: has("hex"),
        bytes: has("bytes"),
        physical: has("physical"),
    };
    if view == View::Columns {
        return print(out, &inventory(), options.format());
    }
    #[allow(unused_mut)]
    let mut machine = Machine::read(root.unwrap_or(Path::new("/")))?;
    #[cfg(all(target_arch = "x86_64", target_os = "breenix"))]
    if root.is_none() {
        intel::probe(&mut machine).map_err(|e| e.to_string())?
    }
    let live = if root.is_some() {
        Live::default()
    } else {
        Live::of(&machine)
    };
    let result = match view {
        View::Extended | View::Parse => {
            let filter = filter.unwrap_or(if view == View::Parse { "online" } else { "all" });
            let cpus: Vec<&Cpu> = machine
                .cpus
                .iter()
                .filter(|cpu| filter == "all" || cpu.online == (filter == "online"))
                .collect();
            if view == View::Parse {
                parse(out, &machine, &cpus, live.clustered, &options)?;
                return Ok(());
            }
            print(
                out,
                &extended(&machine, &cpus, live.clustered, &options)?,
                options.format(),
            )
        }
        View::Caches => print(out, &caches(&machine, &options)?, options.format()),
        _ => {
            let summary = summarize(&machine, &live, nested, &options);
            let mut text = Vec::new();
            let columns =
                bu_sys::terminal::window_size(io::stdout().as_fd()).map_or(0, |size| size.ws_col);
            let printed = if options.json {
                summary.json(&mut text)
            } else {
                summary.print(
                    &mut text,
                    Some(columns.into()).filter(|&columns| columns > 0),
                )
            };
            printed.map_err(|e| e.to_string())?;
            out.bytes(&[&text]);
            Ok(())
        }
    };
    result
}

fn print(out: &mut bu_diag::Reports, table: &Table, format: Format) -> Result<(), OsString> {
    let mut text = Vec::new();
    table
        .print(&mut text, format, true)
        .map_err(|e| e.to_string())?;
    out.bytes(&[&text]);
    Ok(())
}

impl Options<'_> {
    fn format(&self) -> Format {
        match (self.json, self.raw) {
            (true, _) => Format::Json,
            (_, true) => Format::Raw,
            _ => Format::Table,
        }
    }

    /// The columns LIST names out of `known`, or else `default`. LIST can
    /// start with a plus sign to add to them.
    fn select<T: Copy>(
        &self,
        known: &[T],
        default: Vec<T>,
        name: impl Fn(&T) -> &str,
    ) -> Result<Vec<T>, OsString> {
        let default = if self.every { known.to_vec() } else { default };
        let Some(text) = self.columns.map(OsStr::as_bytes) else {
            return Ok(default);
        };
        let text = text.strip_prefix(b"=").unwrap_or(text);
        let find = |word: &[u8]| {
            known
                .iter()
                .find(|c| word.eq_ignore_ascii_case(name(c).as_bytes()))
                .copied()
        };
        let (mut chosen, text) = match text.strip_prefix(b"+") {
            Some(more) => (default, more),
            None => (vec![], text),
        };
        chosen.extend(bu_table::list(text, find).map_err(Option::unwrap_or_default)?);
        Ok(chosen)
    }
}

impl Live {
    fn of(machine: &Machine) -> Self {
        let firmware = firmware::read();
        // personality(2)'s PER_LINUX32 fails where no 32-bit program can run.
        const PER_LINUX32: u32 = 8;
        const ASK: u32 = u32::MAX;
        let both = cfg!(target_arch = "x86_64")
            || bu_sys::persona::personality(ASK).is_ok_and(|now| {
                bu_sys::persona::personality(PER_LINUX32).is_ok()
                    && bu_sys::persona::personality(now).is_ok()
            });
        Self {
            modes: Some(if both { "32-bit, 64-bit" } else { "64-bit" }),
            hypervisor: firmware::hypervisor(firmware.as_ref()),
            firmware,
            clustered: cfg!(all(target_arch = "aarch64", target_os = "linux"))
                && machine.kinds.len() == 1
                && !firmware::has_topology(),
        }
    }
}

fn summarize(machine: &Machine, live: &Live, nested: bool, options: &Options) -> Summary {
    let mut s = Summary::new(nested);
    let set = |cpus: &[usize]| if options.hex { mask(cpus) } else { list(cpus) };
    let form = if options.hex { "mask" } else { "list" };
    // uname(2) says what programs may be: setarch(8) can change it. The other
    // systems have their own names for the same machines.
    let own = bu_sys::system_fields()
        .ok()
        .filter(|_| cfg!(any(target_os = "linux", target_os = "breenix")));
    s.add(
        0,
        "Architecture",
        own.map_or_else(
            || std::env::consts::ARCH.into(),
            |[.., name, _]| name.into_encoded_bytes(),
        ),
    );
    let kinds = &machine.kinds;
    if let Some(modes) = kinds[0]
        .has("lm")
        .then_some("32-bit, 64-bit")
        .or(live.modes)
    {
        s.add(1, "CPU op-mode(s)", modes);
    }
    if let Some(sizes) = &machine.addresses {
        s.add(1, "Address sizes", sizes.clone());
    }
    s.add(
        1,
        "Byte Order",
        if cfg!(target_endian = "little") {
            "Little Endian"
        } else {
            "Big Endian"
        },
    );
    s.add(0, "CPU(s)", machine.cpus.len().to_string());
    for (online, label) in [(true, "On-line"), (false, "Off-line")] {
        let cpus: Vec<usize> = machine
            .cpus
            .iter()
            .filter(|cpu| cpu.online == online)
            .map(|cpu| cpu.id)
            .collect();
        if online || !cpus.is_empty() {
            s.add(1, format!("{label} CPU(s) {form}"), set(&cpus));
        }
    }
    if let Some(vendor) = &kinds[0].vendor {
        s.add(0, "Vendor ID", vendor.clone());
    }
    let firmware = live.firmware.as_ref().filter(|f| f.sockets > 0);
    if let Some(firmware) = firmware.filter(|f| !f.vendor.is_empty()) {
        s.add(1, "BIOS Vendor ID", firmware.vendor.clone());
    }
    for (k, kind) in kinds.iter().enumerate() {
        describe(&mut s, machine, k, kind, live);
    }
    let first = &kinds[0];
    let virtualization = [("vmx", "VT-x"), ("svm", "AMD-V")]
        .into_iter()
        .find(|(flag, _)| first.has(flag));
    if virtualization.is_some() || live.hypervisor.is_some() {
        s.heading("Virtualization features");
    }
    if let Some((_, name)) = virtualization {
        s.add(1, "Virtualization", name);
    }
    if let Some((vendor, kind)) = live.hypervisor {
        s.add(1, "Hypervisor vendor", vendor);
        s.add(1, "Virtualization type", kind);
    }
    let instances = |name: &str| {
        machine
            .caches
            .iter()
            .filter(|c| c.name == name)
            .collect::<Vec<_>>()
    };
    let caches: Vec<(&str, u64, usize)> = machine
        .cache_names()
        .into_iter()
        .map(|name| {
            (
                name,
                instances(name).iter().map(|c| c.size).sum(),
                instances(name).len(),
            )
        })
        .filter(|&(_, bytes, _)| bytes > 0)
        .collect();
    if !caches.is_empty() {
        s.heading("Caches (sum of all)");
    }
    for (name, bytes, count) in caches {
        let label = if nested {
            name.to_owned()
        } else {
            format!("{name} cache")
        };
        let plural = if count == 1 { "" } else { "s" };
        s.add(
            1,
            label,
            format!(
                "{} ({count} instance{plural})",
                size(bytes, options.bytes, true)
            ),
        );
    }
    if !machine.nodes.is_empty() {
        s.heading("NUMA");
        s.add(1, "NUMA node(s)", machine.nodes.len().to_string());
        for (id, cpus) in &machine.nodes {
            s.add(1, format!("NUMA node{id} CPU(s)"), set(cpus));
        }
    }
    if !machine.vulnerabilities.is_empty() {
        s.heading("Vulnerabilities");
    }
    for (name, text) in &machine.vulnerabilities {
        let mut label = name.replace('_', " ");
        if let Some(first) = label.get_mut(..1) {
            first.make_ascii_uppercase();
        }
        s.add(
            1,
            if nested {
                label
            } else {
                format!("Vulnerability {label}")
            },
            weakness(text),
        );
    }
    s
}

/// A vulnerability's state. A mitigation's first colon reads as a semicolon,
/// and any others are left out.
fn weakness(text: &[u8]) -> Vec<u8> {
    if !text.starts_with(b"Mitigation") {
        return text.to_vec();
    }
    let mut seen = false;
    text.iter()
        .filter_map(|&b| match b {
            b':' if seen => None,
            b':' => {
                seen = true;
                Some(b';')
            }
            _ => Some(b),
        })
        .collect()
}

/// The lines about the processors of one kind.
fn describe(s: &mut Summary, machine: &Machine, k: usize, kind: &Kind, live: &Live) {
    if kind.vendor.is_some() || kind.name.is_some() {
        s.add(
            1,
            "Model name",
            kind.name.clone().unwrap_or_else(|| b"-".to_vec()),
        );
    }
    let firmware = live.firmware.as_ref().filter(|f| f.sockets > 0);
    if let Some(firmware) = firmware {
        s.add(2, "BIOS Model name", firmware.name.clone());
        s.add(2, "BIOS CPU family", firmware.family.to_string());
    }
    let mut known = |label: &str, value: &Option<Vec<u8>>| {
        if let Some(value) = value {
            s.add(2, label, value.clone());
        }
    };
    known("CPU family", &kind.family);
    known("Model", &kind.model);
    let [cores, sockets, books, drawers] =
        [CORE, SOCKET, BOOK, DRAWER].map(|level| &kind.groups[level]);
    let threads = cores.iter().map(Vec::len).max();
    let unknown = || "-".to_owned();
    // How many groups each larger group holds.
    let per = |small: &[Vec<usize>], large: &[Vec<usize>]| {
        let count = small
            .len()
            .checked_div(large.len())
            .filter(|_| !machine.unplaced);
        count.map_or_else(unknown, |n| n.to_string())
    };
    s.add(
        2,
        "Thread(s) per core",
        threads.map_or_else(unknown, |n| n.to_string()),
    );
    let count = |groups: &[Vec<usize>]| {
        if groups.is_empty() || machine.unplaced {
            unknown()
        } else {
            groups.len().to_string()
        }
    };
    if live.clustered {
        s.add(2, "Core(s) per cluster", per(cores, sockets));
        s.add(
            2,
            "Socket(s)",
            firmware.map_or_else(unknown, |f| f.sockets.to_string()),
        );
        s.add(2, "Cluster(s)", count(sockets));
    } else {
        s.add(2, "Core(s) per socket", per(cores, sockets));
        if books.is_empty() {
            s.add(2, "Socket(s)", count(sockets));
        } else {
            s.add(2, "Socket(s) per book", per(sockets, books));
            if drawers.is_empty() {
                s.add(2, "Book(s)", count(books));
            } else {
                s.add(2, "Book(s) per drawer", per(books, drawers));
                s.add(2, "Drawer(s)", count(drawers));
            }
        }
    }
    if let Some(stepping) = &kind.stepping {
        s.add(2, "Stepping", stepping.clone());
    }
    if let Some(boost) = machine.boost.filter(|_| k == 0) {
        s.add(
            2,
            "Frequency boost",
            if boost { "enabled" } else { "disabled" },
        );
    }
    let cpus = || machine.cpus.iter().filter(|cpu| cpu.kind == k);
    let (now, most) = cpus()
        .filter_map(|cpu| Some((cpu.scaling?, cpu.most?)))
        .fold((0.0, 0.0), |(now, most), cpu| (now + cpu.0, most + cpu.1));
    if most > 0.0 {
        s.add(2, "CPU(s) scaling MHz", percent(now, most));
    }
    if let Some(most) = cpus().filter_map(|cpu| cpu.most).reduce(f32::max) {
        s.add(2, "CPU max MHz", format!("{most:.4}"));
    }
    if let Some(least) = cpus().filter_map(|cpu| cpu.least).reduce(f32::min) {
        s.add(2, "CPU min MHz", format!("{least:.4}"));
    }
    if let Some(bogomips) = &kind.bogomips {
        s.add(2, "BogoMIPS", bogomips.clone());
    }
    if let Some(flags) = &kind.flags {
        s.add(2, "Flags", flags.clone());
    }
}

fn percent(part: f32, whole: f32) -> String {
    format!("{:.0}%", part / whole * 100.0)
}

/// The columns of -e and -p, spelled as -p's heading spells them.
const COLUMNS: [&str; 18] = [
    "BOGOMIPS",
    "CPU",
    "Core",
    "Socket",
    "Cluster",
    "Node",
    "Book",
    "DRAWER",
    "Cache",
    "Polarization",
    "Address",
    "Configured",
    "Online",
    "Mhz",
    "SCALMHZ%",
    "Maxmhz",
    "Minmhz",
    "Modelname",
];

/// A processor's cell, or None where the machine does not say.
fn cell(
    machine: &Machine,
    cpu: &Cpu,
    column: &str,
    csv: bool,
    clustered: bool,
    physical: bool,
) -> Option<Vec<u8>> {
    let place = |level: usize| {
        if level > CORE && machine.unplaced {
            return None;
        }
        if physical {
            // The file is there for one that is off, but says nothing.
            cpu.physical[level]
                .map(|n| n.to_string())
                .or_else(|| csv.then(|| "-".into()))
        } else {
            machine.logical(cpu, level).map(|n| n.to_string())
        }
    };
    let mhz = |value: Option<f32>| value.map(|mhz| format!("{mhz:.4}"));
    let yes = |yes: bool| {
        let (long, short) = if yes { ("yes", "Y") } else { ("no", "N") };
        Some(if csv { short } else { long }.to_owned())
    };
    let text = match column {
        "CPU" => Some(cpu.id.to_string()),
        "Core" => place(CORE),
        "Socket" => place(SOCKET),
        "Cluster" if clustered => place(SOCKET),
        "Book" => place(BOOK),
        "DRAWER" => place(DRAWER),
        "Node" => machine
            .nodes
            .iter()
            .find(|(_, cpus)| cpus.contains(&cpu.id))
            .map(|(id, _)| id.to_string()),
        "Cache" => {
            let own = machine
                .caches
                .iter()
                .filter(|cache| cache.shared.contains(&cpu.id));
            let ids: Vec<String> = own.map(|cache| cache.id.to_string()).collect();
            (!ids.is_empty()).then(|| ids.join(":"))
        }
        "Polarization" => {
            let (long, short) = match cpu.polarization.as_deref() {
                Some(b"horizontal") => ("horizontal", "H"),
                Some(b"vertical:low") => ("vert-low", "VL"),
                Some(b"vertical:medium") => ("vert-medium", "VM"),
                Some(b"vertical:high") => ("vert-high", "VH"),
                _ => ("-", "U"),
            };
            Some(if csv { short } else { long }.to_owned())
        }
        "Configured" => cpu.configured.and_then(yes),
        "Online" => yes(cpu.online),
        "Mhz" => mhz(cpu.mhz),
        "SCALMHZ%" => cpu
            .scaling
            .zip(cpu.most)
            .map(|(now, most)| percent(now, most)),
        "Maxmhz" => mhz(cpu.most),
        "Minmhz" => mhz(cpu.least),
        "BOGOMIPS" => return cpu.bogomips.clone(),
        "Modelname" => return machine.kinds[cpu.kind].name.clone(),
        "Address" => return cpu.address.clone(),
        _ => None,
    };
    text.map(String::into_bytes)
}

fn extended(
    machine: &Machine,
    cpus: &[&Cpu],
    clustered: bool,
    options: &Options,
) -> Result<Table, OsString> {
    let any = |has: fn(&Cpu) -> bool| machine.cpus.iter().any(has);
    let grouped = |level: usize| {
        machine
            .kinds
            .iter()
            .any(|kind| !kind.groups[level].is_empty())
    };
    let default = [
        ("CPU", true),
        ("Node", !machine.nodes.is_empty()),
        ("DRAWER", grouped(DRAWER)),
        ("Book", grouped(BOOK)),
        (
            if clustered { "Cluster" } else { "Socket" },
            grouped(SOCKET),
        ),
        ("Core", grouped(CORE)),
        ("Cache", !machine.caches.is_empty()),
        ("Online", true),
        ("Configured", any(|cpu| cpu.configured.is_some())),
        ("Polarization", any(|cpu| cpu.polarization.is_some())),
        ("Address", any(|cpu| cpu.address.is_some())),
        ("Maxmhz", any(|cpu| cpu.most.is_some())),
        ("Minmhz", any(|cpu| cpu.least.is_some())),
        ("Mhz", any(|cpu| cpu.scaling.is_some())),
    ];
    let default = default
        .into_iter()
        .filter(|column| column.1)
        .map(|column| column.0)
        .collect();
    let chosen = options.select(&COLUMNS, default, |name| name)?;
    let rows: Vec<Vec<Option<Vec<u8>>>> = cpus
        .iter()
        .map(|cpu| {
            chosen
                .iter()
                .map(|column| cell(machine, cpu, column, false, clustered, options.physical))
                .collect()
        })
        .collect();
    let caches = machine.cache_names();
    let columns = chosen.iter().enumerate().map(|(n, &name)| {
        // JSON has numbers only in a column that has one in every cell.
        let full = rows.iter().all(|row| row[n].is_some());
        let left = matches!(
            name,
            "Cache" | "Polarization" | "Address" | "Configured" | "Modelname"
        );
        let kind = match name {
            "Online" => Form::Flag,
            "Configured" if full => Form::Flag,
            _ if left || !full || matches!(name, "DRAWER" | "SCALMHZ%") => Form::Text,
            _ => Form::Number,
        };
        let name = match name {
            // A table keeps its headings as long as the program runs.
            "Cache" if !caches.is_empty() => caches.join(":").leak(),
            name => name.to_uppercase().leak(),
        };
        Column {
            name,
            kind,
            right: !left,
            least: 0,
        }
    });
    Ok(Table {
        name: "cpus",
        columns: columns.collect(),
        rows: rows
            .iter()
            .map(|row| {
                row.iter()
                    .map(|cell| cell.clone().unwrap_or_else(|| b"-".to_vec()))
                    .collect()
            })
            .collect(),
        tree: None,
    })
}

/// The lines of -p. Without LIST the caches have a column each, after an
/// empty one, as they had before LIST could be given.
fn parse(
    out: &mut bu_diag::Reports,
    machine: &Machine,
    cpus: &[&Cpu],
    clustered: bool,
    options: &Options,
) -> Result<(), OsString> {
    let caches = machine.cache_names();
    let mut default = vec![
        "CPU",
        "Core",
        if clustered { "Cluster" } else { "Socket" },
        "Node",
    ];
    if !caches.is_empty() {
        default.push("Cache");
    }
    let mut chosen = options.select(&COLUMNS, default, |name| name)?;
    let apart = options.columns.is_none();
    chosen.retain(|&name| name != "Cache" || !caches.is_empty() || !apart);
    out.line(format_args!(
        "# The following is the parsable format, which can be fed to other\n\
         # programs. Each different item in every column has an unique ID\n\
         # starting usually from zero."
    ));
    let heading = chosen.iter().map(|&name| match name {
        "Cache" if caches.is_empty() => "CACHE".to_owned(),
        "Cache" if apart => format!(",{}", caches.join(",")),
        "Cache" => caches.join(":"),
        name => name.to_owned(),
    });
    out.line(format_args!("# {}", heading.collect::<Vec<_>>().join(",")));
    for cpu in cpus {
        let cells: Vec<Vec<u8>> = chosen
            .iter()
            .map(|&name| {
                let cell =
                    cell(machine, cpu, name, true, clustered, options.physical).unwrap_or_default();
                if name == "Cache" && apart {
                    let parts = cell.iter().map(|&b| if b == b':' { b',' } else { b });
                    return std::iter::once(b',').chain(parts).collect();
                }
                cell
            })
            .collect();
        out.bytes(&[&cells.join(&b','), b"\n"]);
    }
    Ok(())
}

/// The columns of -C, and what a cell of each shows.
type CacheColumn = (Column, fn(&[&Cache], bool) -> Option<Vec<u8>>);
const CACHES: [CacheColumn; 11] = [
    (
        Column {
            name: "ALL-SIZE",
            kind: Form::Text,
            right: true,
            least: 0,
        },
        |all, plain| amount(all.iter().map(|cache| cache.size).sum(), plain),
    ),
    (Column::number("LEVEL", 0), |all, _| {
        number(Some(all[0].level as u64))
    }),
    (Column::text("NAME"), |all, _| {
        Some(all[0].name.clone().into())
    }),
    (
        Column {
            name: "ONE-SIZE",
            kind: Form::Text,
            right: true,
            least: 0,
        },
        |all, plain| amount(all[0].size, plain),
    ),
    (Column::text("TYPE"), |all, _| Some(all[0].kind.clone())),
    (Column::number("WAYS", 0), |all, _| number(all[0].ways)),
    (Column::text("ALLOC-POLICY"), |all, _| {
        all[0].allocation.clone()
    }),
    (Column::text("WRITE-POLICY"), |all, _| all[0].write.clone()),
    (Column::number("PHY-LINE", 0), |all, _| {
        number(all[0].partitions)
    }),
    (Column::number("SETS", 0), |all, _| number(all[0].sets)),
    (Column::number("COHERENCY-SIZE", 0), |all, _| {
        number(all[0].line)
    }),
];

fn amount(bytes: u64, plain: bool) -> Option<Vec<u8>> {
    (bytes > 0).then(|| size(bytes, plain, false).into())
}

fn number(n: Option<u64>) -> Option<Vec<u8>> {
    n.map(|n| n.to_string().into())
}

fn caches(machine: &Machine, options: &Options) -> Result<Table, OsString> {
    let named = |name: &str| CACHES.into_iter().find(|column| column.0.name == name);
    let default = "NAME,ONE-SIZE,ALL-SIZE,WAYS,TYPE,LEVEL,SETS,PHY-LINE,COHERENCY-SIZE";
    let default = default.split(',').filter_map(named).collect();
    let chosen = options.select(&CACHES, default, |column| column.0.name)?;
    let rows = machine
        .caches
        .chunk_by(|a, b| a.name == b.name)
        .map(|same| {
            let same: Vec<&Cache> = same.iter().collect();
            chosen
                .iter()
                .map(|(_, cell)| cell(&same, options.bytes).unwrap_or_default())
                .collect()
        });
    Ok(Table {
        name: "caches",
        rows: rows.collect(),
        columns: chosen.iter().map(|c| c.0).collect(),
        tree: None,
    })
}

/// The names LIST can hold, for -H.
fn inventory() -> Table {
    let cpu = COLUMNS
        .iter()
        .map(|name| vec![name.to_uppercase().into(), b"CPU".to_vec()]);
    let cache = CACHES
        .iter()
        .map(|column| vec![column.0.name.into(), b"CACHE".to_vec()]);
    Table {
        name: "columns",
        columns: vec![Column::text("NAME"), Column::text("TABLE")],
        rows: cpu.chain(cache).collect(),
        tree: None,
    }
}

#[cfg(test)]
mod tests;
