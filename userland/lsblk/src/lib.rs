#![forbid(unsafe_code)]
mod device;
mod rows;
mod values;
use bu_diag::Diagnostics;
use bu_filter::Filter;
use bu_opt::{Arg, Parsed, Spec};
use bu_table::{Column, Format, Group, Kind, Table, Tree};
use device::{Device, Method, System};
use rows::{Found, Place, Row, Walk};
use std::{
    collections::{HashMap, HashSet},
    ffi::{OsStr, OsString},
    io::{self, IsTerminal, Write},
    os::{fd::AsFd, unix::ffi::OsStrExt},
    path::Path,
    process::ExitCode,
};
use values::{Cell, Report, COLUMNS};

const OPTIONS: &[Spec] = &[
    Spec::new("all", Some('a'), Arg::Flag),
    Spec::new("ascii", Some('i'), Arg::Flag),
    Spec::new("bytes", Some('b'), Arg::Flag),
    Spec::new("ct", None, Arg::Required),
    Spec::new("ct-filter", None, Arg::Required),
    Spec::new("dedup", Some('E'), Arg::Required),
    Spec::new("discard", Some('D'), Arg::Flag),
    Spec::new("exclude", Some('e'), Arg::Required),
    Spec::new("filter", Some('Q'), Arg::Required),
    Spec::new("fs", Some('f'), Arg::Flag),
    Spec::new("highlight", None, Arg::Required),
    Spec::new("include", Some('I'), Arg::Required),
    Spec::new("inverse", Some('s'), Arg::Flag),
    Spec::new("json", Some('J'), Arg::Flag),
    Spec::new("list", Some('l'), Arg::Flag),
    Spec::new("list-columns", Some('H'), Arg::Flag),
    Spec::new("merge", Some('M'), Arg::Flag),
    Spec::new("nodeps", Some('d'), Arg::Flag),
    Spec::new("noempty", Some('A'), Arg::Flag),
    Spec::new("noheadings", Some('n'), Arg::Flag),
    Spec::new("nvme", Some('N'), Arg::Flag),
    Spec::new("output", Some('o'), Arg::Required),
    Spec::new("output-all", Some('O'), Arg::Flag),
    Spec::new("pairs", Some('P'), Arg::Flag),
    Spec::new("paths", Some('p'), Arg::Flag),
    Spec::new("perms", Some('m'), Arg::Flag),
    Spec::new("properties-by", None, Arg::Required),
    Spec::new("raw", Some('r'), Arg::Flag),
    Spec::new("scsi", Some('S'), Arg::Flag),
    Spec::new("shell", Some('y'), Arg::Flag),
    Spec::new("sort", Some('x'), Arg::Required),
    Spec::new("sysroot", None, Arg::Required),
    Spec::new("topology", Some('t'), Arg::Flag),
    Spec::new("tree", Some('T'), Arg::Optional),
    Spec::new("virtio", Some('v'), Arg::Flag),
    Spec::new("width", Some('w'), Arg::Required),
    Spec::new("zoned", Some('z'), Arg::Flag),
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("version", Some('V'), Arg::Flag),
];
const HELP: &str = "Usage: lsblk [OPTIONS] [DEVICE ...]
List disks, partitions, and the devices built on them.
  -A, --noempty        Leave out devices without a size
  -a, --all            Show RAM disks and unused loop devices too
  -b, --bytes          Show sizes in bytes
      --ct NAME[:COLUMN[:FUNCTION]]
                       Print a count, sum, min, or max below the table
      --ct-filter EXPR Count only the devices that match, in what follows
  -D, --discard        Show discard capabilities
  -d, --nodeps         Omit dependent devices
  -E, --dedup COLUMN   Show only the first device with each value
  -e, --exclude LIST   Leave out these major numbers instead of RAM disks
  -f, --fs             Show filesystem identity, usage, and mount points
  -H, --list-columns   List the columns
      --highlight EXPR Color the devices that match
  -I, --include LIST   Show only these major numbers
  -i, --ascii          Use ASCII tree branches
  -J, --json           Print JSON
  -l, --list           Print a flat list
  -M, --merge          Show a device on several others once, below them all
  -m, --perms          Show owners and permissions
  -N, --nvme           Show NVMe disks
  -n, --noheadings     Hide the column labels
  -O, --output-all     Show every column
  -o, --output LIST    Select columns, or add them after a +
  -P, --pairs          Print KEY=\"value\" pairs
  -p, --paths          Prefix names with /dev/
      --properties-by LIST
                       Where to look for a file system: file, udev, blkid, none
  -Q, --filter EXPR    Show only the devices that match
  -r, --raw            Escape separators and omit alignment
  -S, --scsi           Show SCSI disks
  -s, --inverse        Show what each device is built on
  -T, --tree[=COLUMN]  Print a tree, drawn in this column
  -t, --topology       Show I/O limits and schedulers
  -v, --virtio         Show virtio disks
  -w, --width N        Fit the table into N characters
  -x, --sort COLUMN    Sort by a column
  -y, --shell          Use column names that a shell takes as variables
  -z, --zoned          Show zones
      --sysroot DIR    Read an alternate system tree
  -h, --help           Show this guide
  -V, --version        Show the version
";

/// Why lsblk stops before its table.
enum Stop {
    /// What is wrong, unless the reference refuses it in silence.
    Error(Option<String>),
    /// The same, with a hint at --help.
    Usage(String),
    Io(io::Error),
}
impl From<io::Error> for Stop {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}
fn stop<T>(text: impl Into<String>) -> Result<T, Stop> {
    Err(Stop::Error(Some(text.into())))
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    let diag = Diagnostics("lsblk");
    bu_sys::quiet_sigpipe();
    let args: Vec<_> = argv.skip(1).collect();
    let p = match bu_opt::getopt_native(OPTIONS, &args) {
        Ok(p) => p,
        Err(e) => return diag.usage_os(&e, 1),
    };
    for o in &p.options {
        match o.name {
            "help" => return diag.help(HELP, 0),
            "version" => return diag.version(env!("CARGO_PKG_VERSION"), 0),
            _ => {}
        }
    }
    let mut out = bu_sys::stdout();
    match run(&p, &mut out).and_then(|code| Ok(out.flush().map(|()| code)?)) {
        Ok(code) => ExitCode::from(code),
        Err(Stop::Error(None)) => ExitCode::from(1),
        Err(Stop::Error(Some(text))) => diag.error(text, 1),
        Err(Stop::Usage(text)) => diag.usage(text, 1),
        Err(Stop::Io(e)) => diag.error(e, 1),
    }
}

/// The major numbers in a list. A comma may end it, as in the reference.
fn majors(list: &str) -> Option<Vec<i64>> {
    let list = list.strip_suffix(',').unwrap_or(list);
    list.split(',')
        .map(|n| n.trim_start().parse().ok())
        .collect()
}

fn methods(list: &OsStr) -> Result<Vec<Method>, Stop> {
    let mut found = Vec::new();
    let mut open = true;
    for word in list.to_string_lossy().split(',') {
        let method = match word.to_ascii_lowercase().as_str() {
            "file" => Method::File,
            "udev" => Method::Udev,
            "blkid" => Method::Blkid,
            // Nothing is asked of the methods after it.
            "none" => {
                open = false;
                continue;
            }
            _ => {
                return Err(Stop::Usage(format!(
                    "unknown properties probing method: {word}"
                )));
            }
        };
        if open {
            found.push(method)
        }
    }
    Ok(found)
}

const DEFAULT: &str = "NAME,MAJ:MIN,RM,SIZE,RO,TYPE,MOUNTPOINTS";
/// The options that choose columns.
#[rustfmt::skip]
const PRESETS: &[(&str, &str)] = &[
    ("discard", "NAME,DISC-ALN,DISC-GRAN,DISC-MAX,DISC-ZERO"),
    ("fs", "NAME,FSTYPE,FSVER,LABEL,UUID,FSAVAIL,FSUSE%,MOUNTPOINTS"),
    ("nvme", "NAME,TYPE,MODEL,SERIAL,REV,TRAN,RQ-SIZE,MQ"),
    ("perms", "NAME,SIZE,OWNER,GROUP,MODE"),
    ("scsi", "NAME,HCTL,TYPE,VENDOR,MODEL,REV,SERIAL,TRAN"),
    ("topology", "NAME,ALIGNMENT,MIN-IO,OPT-IO,PHY-SEC,LOG-SEC,ROTA,SCHED,RQ-SIZE,RA,WSAME"),
    ("virtio", "NAME,TYPE,TRAN,SIZE,RQ-SIZE,MQ"),
    ("zoned", "NAME,ZONED,ZONE-SZ,ZONE-NR,ZONE-AMAX,ZONE-OMAX,ZONE-APP,ZONE-WGRAN"),
];

/// Options that cannot be given together.
const CONFLICTS: &[&[&str]] = &[
    &["include", "exclude"],
    &["json", "pairs", "raw"],
    &["pairs", "tree", "list", "raw"],
    &["discard", "output-all"],
    &["output-all", "scsi"],
    &["output-all", "fs"],
    &["output-all", "perms"],
    &["output-all", "output"],
    &["output-all", "topology"],
];

/// The options as given.
struct Options<'a>(&'a Parsed<'a>);
impl<'a> Options<'a> {
    fn has(&self, name: &str) -> bool {
        self.0.options.iter().any(|o| o.name == name)
    }
    fn value(&self, name: &str) -> Option<&'a OsStr> {
        let mut options = self.0.options.iter().rev();
        options.find(|o| o.name == name).and_then(|o| o.value)
    }

    fn columns(&self) -> Result<Vec<Column>, Stop> {
        if self.has("output-all") {
            return Ok(COLUMNS.iter().map(|(column, _)| *column).collect());
        }
        let list = |text: &[u8]| bu_table::list(text, values::find).map_err(Stop::Error);
        let output = self.value("output").map(OsStr::as_bytes);
        let more = output.and_then(|text| text.strip_prefix(b"+"));
        if let (Some(text), None) = (output, more) {
            return list(text);
        }
        let mut chosen: Vec<Column> = Vec::new();
        for o in &self.0.options {
            if let Some((_, preset)) = PRESETS.iter().find(|(name, _)| *name == o.name) {
                for column in list(preset.as_bytes())? {
                    if !chosen.contains(&column) {
                        chosen.push(column)
                    }
                }
            }
        }
        if chosen.is_empty() {
            chosen = list(DEFAULT.as_bytes())?
        }
        if let Some(text) = more {
            chosen.extend(list(text)?)
        }
        Ok(chosen)
    }

    /// The column that an option names.
    fn column(&self, option: &str) -> Result<Option<&'static str>, Stop> {
        let Some(name) = self.value(option) else {
            return Ok(None);
        };
        match values::find(name.as_bytes()) {
            Some(column) => Ok(Some(column.name)),
            None => Err(Stop::Usage(unknown(name.as_bytes()))),
        }
    }

    /// The width that the table has to fit in.
    fn width(&self) -> Result<Option<usize>, Stop> {
        let Some(text) = self.value("width") else {
            let size = bu_sys::terminal::window_size(io::stdout().as_fd());
            return Ok(size.ok().map(|size| match size.ws_col {
                0 => 80,
                columns => columns.into(),
            }));
        };
        let text = text.to_string_lossy();
        let what = format!("invalid output width number argument: '{text}'");
        let digits = text.trim_start();
        let digits = digits.strip_prefix('+').unwrap_or(digits);
        let magnitude = digits.strip_prefix('-').unwrap_or(digits);
        if magnitude.is_empty() || !magnitude.bytes().all(|b| b.is_ascii_digit()) {
            return stop(what);
        }
        match digits.parse::<u32>() {
            Ok(width) => Ok(Some(width as usize).filter(|&width| width > 0)),
            Err(_) => stop(what + ": Numerical result out of range"),
        }
    }
}

fn unknown(name: &[u8]) -> String {
    format!("unknown column: {}", String::from_utf8_lossy(name))
}

/// A column that a filter names and lsblk does not have.
#[derive(Debug)]
struct NoColumn(String);
impl std::fmt::Display for NoColumn {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}\nlsblk: failed to initialize filter", self.0)
    }
}
impl std::error::Error for NoColumn {}

/// Read a filter. Its syntax has to be right in any case, and `checked`
/// tells whether its columns have to be there too.
fn filter(text: &OsStr, checked: bool) -> Result<Option<Filter>, Stop> {
    if text.is_empty() {
        return Ok(None);
    }
    let known = |word: &[u8]| {
        let Some(column) = values::find(word) else {
            if !checked {
                return Ok((String::new(), bu_filter::Kind::Text));
            }
            return Err(io::Error::other(NoColumn(unknown(word))));
        };
        let kind = match column.kind {
            Kind::Number => bu_filter::Kind::Number,
            Kind::Flag => bu_filter::Kind::Flag,
            _ if values::is_size(column.name) => bu_filter::Kind::Number,
            _ => bu_filter::Kind::Text,
        };
        Ok((column.name.to_owned(), kind))
    };
    match bu_filter::parse(text.as_bytes(), &known) {
        Ok(filter) => Ok(Some(filter)),
        Err(e) if e.get_ref().is_some_and(|e| e.is::<NoColumn>()) => stop(e.to_string()),
        Err(e) => stop(format!(
            "failed to parse \"{}\": {e}",
            text.to_string_lossy()
        )),
    }
}

/// A line of the summary: --ct NAME[:COLUMN[:FUNCTION]].
struct Counter<'a> {
    name: String,
    column: Option<&'static str>,
    function: Function,
    /// The filter that was last given before it.
    filter: Option<&'a OsStr>,
}
#[derive(Clone, Copy)]
enum Function {
    Count,
    Least,
    Most,
    Sum,
}

fn counters<'a>(p: &'a Parsed<'a>) -> Result<Vec<Counter<'a>>, Stop> {
    let mut found = Vec::new();
    let mut last = None;
    for o in &p.options {
        let Some(value) = o.value else { continue };
        if o.name == "ct-filter" {
            filter(value, true)?;
            last = Some(value);
        }
        if o.name != "ct" {
            continue;
        }
        let text = value.to_string_lossy();
        let words: Vec<&str> = text.split(':').collect();
        if text.is_empty() {
            return stop("counter not properly specified");
        }
        if words.len() > 3 {
            return stop(format!("unexpected counter specification: {text}"));
        }
        let word = |n: usize| words.get(n).copied().filter(|word| !word.is_empty());
        let column = match word(1).map(|name| (name, values::find(name.as_bytes()))) {
            Some((name, None)) => {
                return stop(NoColumn(unknown(name.as_bytes())).to_string());
            }
            Some((_, Some(column))) => Some(column.name),
            None => None,
        };
        let function = match word(2) {
            None | Some("count") => Function::Count,
            Some("min") => Function::Least,
            Some("max") => Function::Most,
            Some("sum") => Function::Sum,
            Some(other) => return stop(format!("unsupported counter type: {other}")),
        };
        found.push(Counter {
            name: word(0).or(word(1)).unwrap_or_default().to_owned(),
            column,
            function,
            filter: last,
        });
    }
    Ok(found)
}

/// Whether a device passes a filter. Without one, all do.
fn passes(
    report: &Report<'_>,
    filter: &Option<Filter>,
    (device, above): Place,
) -> Result<bool, Stop> {
    let Some(filter) = filter else {
        return Ok(true);
    };
    let d = &report.system.devices[device];
    let get = |name: &str| report.value(d, above, name).plain();
    match filter.test(&get) {
        Ok(yes) => Ok(yes),
        Err(_) => stop("failed to apply filter: Invalid argument"),
    }
}

fn summary(
    out: &mut impl Write,
    report: &Report<'_>,
    places: &[Place],
    counters: &[Counter<'_>],
) -> Result<(), Stop> {
    writeln!(out, "\nSummary:")?;
    for counter in counters {
        let filter = match counter.filter {
            Some(text) => filter(text, true)?,
            None => None,
        };
        // Each device counts once, however often the tree shows it, if one of
        // its places there matches.
        let mut seen = HashSet::new();
        let mut count = 0;
        let mut values = Vec::new();
        for &place in places {
            let (device, above) = place;
            if seen.contains(&device) || !passes(report, &filter, place)? {
                continue;
            }
            seen.insert(device);
            count += 1;
            if let Some(name) = counter.column {
                let d = &report.system.devices[device];
                let value = report.value(d, above, name).plain();
                values.extend(String::from_utf8_lossy(&value).parse::<u64>());
            }
        }
        let result = match counter.function {
            Function::Count => count,
            Function::Least => values.into_iter().min().unwrap_or(0),
            Function::Most => values.into_iter().max().unwrap_or(0),
            Function::Sum => values.into_iter().fold(0, u64::saturating_add),
        };
        writeln!(out, "{result:>16} {}", counter.name)?;
    }
    Ok(())
}

/// Put these rows in the order given, and leave out the others. A row whose
/// parent goes becomes the root of a tree.
fn pick(found: &mut Found, order: &[usize]) {
    let place: HashMap<usize, usize> = order.iter().enumerate().map(|(n, &row)| (row, n)).collect();
    let moved = |row: &usize| place.get(row).copied();
    let mut rows: Vec<Option<Row>> = std::mem::take(&mut found.rows)
        .into_iter()
        .map(Some)
        .collect();
    for &n in order {
        found.rows.extend(rows[n].take().map(|mut row| {
            row.parent = row.parent.as_ref().and_then(moved);
            row
        }))
    }
    for group in &mut found.groups {
        *group = Group {
            members: group.members.iter().filter_map(moved).collect(),
            children: group.children.iter().filter_map(moved).collect(),
        }
    }
    found
        .groups
        .retain(|g| !g.members.is_empty() && !g.children.is_empty());
}

fn run(p: &Parsed<'_>, out: &mut impl Write) -> Result<u8, Stop> {
    let options = Options(p);
    let has = |name: &str| options.has(name);
    if has("list-columns") {
        for (column, text) in COLUMNS {
            let (kind, note) = match column.kind {
                Kind::Number => ("<integer>", ""),
                Kind::Flag => ("<boolean>", ""),
                _ if values::is_size(column.name) => {
                    ("<string|number>", ", use <number> if --bytes is given")
                }
                _ => ("<string>", ""),
            };
            writeln!(out, "{:>12} {kind:<15} {text}{note}", column.name)?;
        }
        return Ok(0);
    }
    for set in CONFLICTS {
        if set.iter().filter(|name| has(name)).count() > 1 {
            let names: String = set.iter().map(|name| format!(" --{name}")).collect();
            return stop(format!("mutually exclusive arguments:{names}"));
        }
    }
    // RAM disks stay out by default.
    let (mut include, mut exclude) = (None, if has("all") { vec![] } else { vec![1] });
    let list = options.value("include").or(options.value("exclude"));
    if let Some(list) = list.filter(|list| !list.is_empty()) {
        let list = list.to_string_lossy();
        let Some(numbers) = majors(&list) else {
            return stop(format!("failed to parse list '{list}'"));
        };
        if has("include") {
            include = Some(numbers);
            exclude.clear();
        } else {
            exclude = numbers;
        }
    }
    let methods = match options.value("properties-by") {
        Some(list) => methods(list)?,
        None => vec![Method::File, Method::Udev, Method::Blkid],
    };
    let mut columns = options.columns()?;
    let sort = options.column("sort")?;
    let dedup = options.column("dedup")?;
    let width = options.width()?;
    let format = match () {
        () if has("json") => Format::Json,
        () if has("pairs") => Format::Pairs,
        () if has("raw") => Format::Raw,
        () => Format::Table,
    };
    let color = format == Format::Table
        && io::stdout().is_terminal()
        && std::env::var_os("TERM").is_some_and(|term| !term.is_empty() && term != "dumb");
    let shown = options.value("filter").map(|text| filter(text, true));
    let shown = shown.transpose()?.flatten();
    let marked = options.value("highlight").map(|text| filter(text, color));
    let marked = marked.transpose()?.flatten().filter(|_| color);
    let counters = counters(p)?;

    let flat = matches!(format, Format::Raw | Format::Pairs);
    let by_bus: Vec<&str> = ["scsi", "nvme", "virtio"]
        .into_iter()
        .filter(|o| has(o))
        .collect();
    // A sorted or filtered list has no branches, unless they are asked for.
    let plain = sort.is_some() || !by_bus.is_empty() || has("filter");
    let listed = has("list") || plain && !has("tree");
    let mut stem = Some("NAME");
    if let Some(name) = options.value("tree") {
        let name = name.as_bytes();
        let name = OsStr::from_bytes(name.strip_prefix(b"=").unwrap_or(name));
        stem = values::find(name.as_bytes()).map(|column| column.name);
        if stem.is_none() {
            // As in the reference, there is a list all the same.
            Diagnostics("lsblk").error(unknown(name.as_bytes()), 0);
        }
    }
    let stem = columns
        .iter()
        .position(|c| Some(c.name) == stem)
        .filter(|_| !listed && !flat);

    let root = Path::new(options.value("sysroot").unwrap_or(OsStr::new("/")));
    let copy = has("sysroot");
    if cfg!(target_os = "macos") && !copy {
        return stop("not supported on macOS");
    }
    if cfg!(target_os = "freebsd") && !copy {
        return stop("not supported on FreeBSD");
    }
    if let Err(e) = std::fs::metadata(root) {
        let reason = bu_diag::file_error(&e);
        return stop(format!("{}: {reason}", root.display()));
    }
    let system = System::read(root, copy, methods)?;
    let on_bus = |d: &Device| {
        by_bus.iter().all(|&bus| match bus {
            "scsi" => !d.scsi_address().is_empty(),
            bus => d.transport() == bus,
        })
    };
    let mut roots = Vec::new();
    let mut failed = false;
    for path in &p.operands {
        match system.find(path) {
            Some(i) if on_bus(&system.devices[i]) => roots.push(i),
            Some(_) => failed = true,
            None => {
                Diagnostics("lsblk").plain_operand(path, "not a block device");
                failed = true;
            }
        }
    }
    let missing = failed && roots.is_empty();
    let inverse = has("inverse");
    // The major numbers are those of whole devices, and a partition follows its
    // disk. In the reference a device built on a chosen one follows or not as
    // the kernel happens to order them; here its own number counts. With
    // --inverse only the devices where a tree starts are tested.
    let left_out = |d: &Device| {
        let among = |list: &[i64]| list.contains(&(d.major as i64));
        among(&exclude) || include.as_ref().is_some_and(|list| !among(list))
    };
    let hidden = |d: &Device| {
        // An empty device stays out even if it is named, as in the reference.
        let empty = d.is_empty_loop() || has("noempty") && d.bytes() == 0;
        let other = p.operands.is_empty() && !inverse && !d.partition && left_out(d);
        other || empty && !has("all")
    };
    let devices = system.devices.iter().enumerate();
    let hidden: HashSet<usize> = devices.filter(|(_, d)| hidden(d)).map(|(i, _)| i).collect();
    if p.operands.is_empty() {
        let wanted = |d: &Device| !left_out(d) && on_bus(d);
        for (i, d) in system.devices.iter().enumerate() {
            let end = if inverse { &d.children } else { &d.parents };
            if end.is_empty() && wanted(d) {
                roots.push(i)
            }
        }
    }
    roots.sort_unstable();
    roots.dedup();
    let report = Report {
        system: &system,
        bytes: has("bytes"),
        paths: has("paths"),
        format,
    };
    let walk = Walk {
        report: &report,
        inverse,
        alone: has("nodeps") || !by_bus.is_empty(),
        dedup,
        sort,
    };
    let mut found = walk.rows(&roots, hidden, has("merge") && !listed)?;
    if flat {
        // These show no lines to a group, so its children are roots.
        found.groups.clear()
    }
    let mut order = Vec::with_capacity(found.rows.len());
    // As in the reference, only a list shows a device once, and not where
    // --inverse puts the same disk below each of its partitions. It is shown at
    // the first place that matches the filter.
    let mut seen = HashSet::new();
    let mut places = Vec::new();
    for (n, row) in found.rows.iter().enumerate() {
        if passes(&report, &shown, row.place())? {
            let again = listed && !inverse && !flat && seen.contains(&row.device);
            if !again {
                order.push(n)
            }
            seen.insert(row.device);
            places.push(row.place());
        }
    }
    let list = stem.is_none() && !flat;
    if !(list && inverse && listed) {
        // What a filter leaves of a tree has new roots. Children are sorted
        // already.
        let kept: HashSet<usize> = order.iter().copied().collect();
        order.sort_by_cached_key(|&n| {
            let row = &found.rows[n];
            let root = row.parent.is_none_or(|p| !kept.contains(&p));
            let key = if inverse && list {
                Cell::default()
            } else {
                row.key.clone()
            };
            (list || root).then(|| (key, system.devices[row.device].order()))
        });
    }
    pick(&mut found, &order);

    let mut table = Table {
        name: "blockdevices",
        width,
        shell: has("shell"),
        ..Table::default()
    };
    for (n, row) in found.rows.iter().enumerate() {
        let d = &system.devices[row.device];
        let cells = columns.iter().map(|c| report.value(d, row.above, c.name));
        table.rows.push(cells.map(|cell| cell.text).collect());
        if marked.is_some() && passes(&report, &marked, row.place())? {
            table.marked.push(n)
        }
    }
    if stem.is_some() || flat {
        table.tree = Some(Tree {
            // Raw lines keep the order of the tree without its branches.
            column: stem.unwrap_or(usize::MAX),
            parents: found.rows.iter().map(|row| row.parent).collect(),
            groups: found.groups,
            ascii: has("ascii") || bu_table::ascii_only(),
        });
    }
    if report.bytes {
        for column in &mut columns {
            if values::is_size(column.name) {
                column.kind = Kind::Number
            }
        }
    }
    table.columns = columns;
    if !missing || format == Format::Json {
        table.print(out, format, !has("noheadings"))?;
    }
    if has("ct") || has("ct-filter") {
        summary(out, &report, &places, &counters)?;
    }
    Ok(match (missing, failed) {
        (true, _) => 32,
        (_, true) => 64,
        _ => 0,
    })
}

#[test]
fn sizes_and_major_lists() {
    let shown: Vec<_> = [0, 512, 4096, 568406016, 1 << 41]
        .into_iter()
        .map(values::human)
        .collect();
    assert_eq!(shown, ["0B", "512B", "4K", "542.1M", "2T"]);
    assert_eq!(majors("7, 254,"), Some(vec![7, 254]));
    assert_eq!(majors("7,,8"), None);
    assert_eq!(majors("x"), None);
}
