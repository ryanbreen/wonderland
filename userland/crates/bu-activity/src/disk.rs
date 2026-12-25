//! iostat(1): processor and device reports, as text and as JSON.
use super::*;
use look::{Ink, Kind as Color, Look};
use source::{processors, span, ticks, Source};

/// A group's name, without one for the devices before the first -g.
type Group = (Option<Vec<u8>>, Vec<Vec<u8>>);

#[derive(Default)]
pub(super) struct Options {
    cpu: bool,
    disk: bool,
    extended: bool,
    short: bool,
    skip_idle: bool,
    skip_first: bool,
    human: bool,
    pretty: bool,
    compact: bool,
    only_groups: bool,
    json: bool,
    /// Show the names of device-mapper devices.
    mapper: bool,
    time: bool,
    epoch: bool,
    decimals: usize,
    /// m and G for larger units than kB.
    unit: Option<u8>,
    /// ALL, as an operand or for -p, also shows the devices that nothing has used.
    all: bool,
    /// -p with devices, or without any for every device and partition.
    partitions: Option<Vec<Vec<u8>>>,
    /// -p ALL, which shows the devices that have a name on the command line first.
    every: bool,
    /// The kind of name under /dev/disk/by-KIND.
    persistent: Option<Vec<u8>>,
    directory: Option<PathBuf>,
    extra: Option<PathBuf>,
    groups: Vec<Group>,
    numbers: Vec<u32>,
}

impl Options {
    pub(super) fn parse(args: Vec<OsString>) -> Result<Self> {
        let mut o = Self {
            decimals: 2,
            groups: vec![(None, Vec::new())],
            ..Self::default()
        };
        let mut args = args.into_iter().peekable();
        while let Some(arg) = args.next() {
            let word = arg.as_bytes();
            let mut take = || args.next().ok_or_else(bad);
            match word {
                b"--human" => o.human = true,
                b"--pretty" => o.pretty = true,
                b"--compact" => o.compact = true,
                b"--dec=0" | b"--dec=1" | b"--dec=2" => o.decimals = usize::from(word[6] - b'0'),
                b"-f" => o.directory = Some(take()?.into()),
                b"+f" => o.extra = Some(take()?.into()),
                b"-o" => {
                    if take()? != "JSON" {
                        return Err(bad());
                    }
                    o.json = true;
                }
                b"-j" => {
                    o.persistent = Some(persistent_kind(take()?.as_bytes())?);
                    o.pretty = true;
                }
                b"-g" => {
                    let name = [b" ", take()?.as_bytes()].concat();
                    o.groups.push((Some(name), Vec::new()));
                }
                b"-p" => {
                    let list = args.next_if(|v| {
                        !v.as_bytes().starts_with(b"-")
                            && !v.as_bytes().iter().all(u8::is_ascii_digit)
                    });
                    o.every |= list.as_ref().is_some_and(|v| v == "ALL");
                    let list = list.filter(|v| v != "ALL");
                    let devices = o.partitions.get_or_insert_with(Vec::new);
                    for name in list.iter().flat_map(|v| v.as_bytes().split(|&b| b == b',')) {
                        devices.push(device(name));
                    }
                }
                [b'-', flags @ ..] if !flags.is_empty() && !flags.starts_with(b"-") => {
                    for flag in flags {
                        match flag {
                            b'c' => o.cpu = true,
                            b'd' => o.disk = true,
                            b'h' => (o.human, o.pretty) = (true, true),
                            b'k' | b'm' | b'G' => {
                                if o.unit.is_some_and(|unit| unit != *flag) {
                                    return Err(bad());
                                }
                                o.unit = Some(*flag);
                            }
                            b'N' => o.mapper = true,
                            b'p' => {
                                o.partitions.get_or_insert_with(Vec::new);
                            }
                            b's' => o.short = true,
                            b't' => o.time = true,
                            b'U' => o.epoch = true,
                            b'x' => o.extended = true,
                            b'y' => o.skip_first = true,
                            b'z' => o.skip_idle = true,
                            b'H' => o.only_groups = true,
                            _ => return Err(bad()),
                        }
                    }
                }
                _ if word.starts_with(b"-") || word.is_empty() => return Err(bad()),
                _ if word.iter().all(u8::is_ascii_digit) => o.numbers.push(parse(word)?),
                _ => o.groups.last_mut().unwrap().1.push(device(word)),
            }
        }
        if o.numbers.len() > 2
            || o.numbers.get(1) == Some(&0)
            || o.numbers.len() == 2 && o.numbers[0] == 0
            || o.directory.is_some() && o.extra.is_some()
            || o.only_groups && o.groups.len() == 1
        {
            return Err(bad());
        }
        let device = o.disk || o.extended || o.partitions.is_some();
        (o.cpu, o.disk) = (o.cpu || !o.disk, device || !o.cpu);
        if let Some(kind) = &o.persistent {
            // Devices may go by their persistent names too.
            for name in o.groups.iter_mut().flat_map(|g| &mut g.1) {
                if let Some(target) = target(&by(kind).join(OsStr::from_bytes(name))) {
                    *name = target;
                }
            }
        }
        o.all |= o.every || o.named().iter().any(|name| name == b"ALL");
        // A bare -g NAME takes every device.
        if o.groups.len() == 2 && o.named().is_empty() {
            o.groups[1].1.push(b"ALL".to_vec());
        }
        Ok(o)
    }
    fn named(&self) -> Vec<Vec<u8>> {
        self.groups.iter().flat_map(|g| g.1.clone()).collect()
    }
}
/// Checks the kind of name that -j wants.
pub(super) fn persistent_kind(kind: &[u8]) -> Result<Vec<u8>> {
    let kind = kind.to_ascii_lowercase();
    if kind.is_empty() || kind.contains(&b'/') {
        return Err(bad());
    }
    if !by(&kind).is_dir() {
        return Err(io::Error::other("Invalid type of persistent device name"));
    }
    Ok(kind)
}
fn by(kind: &[u8]) -> PathBuf {
    Path::new("/dev/disk").join(OsStr::from_bytes(&[b"by-", kind].concat()))
}
/// The device under /dev that a link leads to.
fn target(link: &Path) -> Option<Vec<u8>> {
    let path = fs::canonicalize(link).ok()?;
    let name = path.strip_prefix("/dev").ok()?.as_os_str();
    Some(name.as_bytes().to_vec())
}
fn device(name: &[u8]) -> Vec<u8> {
    name.strip_prefix(b"/dev/").unwrap_or(name).to_vec()
}

/// Counters by device, in the order of the source.
type Table = Vec<(Vec<u8>, Disk)>;

fn stat_file(path: &Path) -> Result<Disk> {
    let data = fs::read(path)?;
    let v = words(&data).map(parse).collect::<Result<Vec<u64>>>()?;
    if v.len() < 11 {
        return Err(invalid());
    }
    Ok(array(&v))
}
fn diskstats(data: &[u8]) -> Result<Table> {
    lines(data)
        .map(|line| {
            let name = words(line).nth(2).ok_or_else(invalid)?.to_vec();
            let row = disks(line)?.remove(&name).ok_or_else(invalid)?;
            Ok((name, row))
        })
        .collect()
}
fn directory(dir: &Path) -> Result<Table> {
    if dir.join("diskstats").exists() {
        return diskstats(&fs::read(dir.join("diskstats"))?);
    }
    let block = dir.join("block");
    let mut table = Table::new();
    for item in fs::read_dir(if block.is_dir() { &block } else { dir })? {
        let item = item?;
        let path = item.path().join("stat");
        if path.is_file() {
            table.push((item.file_name().as_bytes().to_vec(), stat_file(&path)?));
        }
    }
    table.sort();
    Ok(table)
}
/// The disk that `name` is a partition of, if there is such a disk: a partition has the
/// name of its disk and a number, with a p between them where the disk's name ends in a
/// digit too, as in sda1, nvme0n1p2, md127p1, and nbd0p1.
fn disk_of(name: &[u8]) -> Option<&[u8]> {
    let end = name.iter().rposition(|b| !b.is_ascii_digit())? + 1;
    if end == name.len() {
        return None;
    }
    let disk = &name[..end];
    match disk.strip_suffix(b"p") {
        Some(short) if short.last().is_some_and(u8::is_ascii_digit) => Some(short),
        _ => Some(disk),
    }
}
/// Whether `name` is a partition of one of the devices listed with it. A name alone does
/// not tell: a Xen guest can have an xvda1 that is a disk.
pub(super) fn partition(name: &[u8], listed: impl Fn(&[u8]) -> bool) -> bool {
    disk_of(name).is_some_and(listed)
}
/// Whether `name` is `disk` or one of its partitions.
fn within(name: &[u8], disk: &[u8]) -> bool {
    name == disk || disk_of(name) == Some(disk)
}
/// sysfs(5): the whole devices under /sys/block, which has those that /proc/diskstats
/// leaves out because they have never been used. A slash in a name is a ! there. A disk's
/// partitions are below it, and come along when they or -p with the disk asks for them.
pub(super) fn block_devices(block: &Path, o: &Options) -> Result<Table> {
    let there = |names: &[Vec<u8>]| -> Vec<Vec<u8>> {
        let mut names = names.to_vec();
        for b in names.iter_mut().flatten().filter(|b| **b == b'/') {
            *b = b'!';
        }
        names
    };
    let whole = there(o.partitions.as_deref().unwrap_or_default());
    let named = [there(&o.named()), whole.clone()].concat();
    let mut table = Table::new();
    for item in fs::read_dir(block)?.flatten() {
        let disk = item.file_name().as_bytes().to_vec();
        let Ok(row) = stat_file(&item.path().join("stat")) else {
            continue;
        };
        let every = whole.contains(&disk);
        if every || named.iter().any(|n| *n != disk && n.starts_with(&disk)) {
            for part in fs::read_dir(item.path())?.flatten() {
                let name = part.file_name().as_bytes().to_vec();
                if name.starts_with(&disk) && (every || named.contains(&name)) {
                    if let Ok(row) = stat_file(&part.path().join("stat")) {
                        table.push((name, row));
                    }
                }
            }
        }
        table.push((disk, row));
    }
    for (name, _) in &mut table {
        name.iter_mut()
            .filter(|b| **b == b'!')
            .for_each(|b| *b = b'/');
    }
    table.sort();
    Ok(table)
}
/// The devices to report, chosen by the options but not yet by group.
fn read(o: &Options, p: &Proc) -> Result<Table> {
    let block = p.procfs().with_file_name("sys").join("block");
    let every = o.every || o.partitions.as_ref().is_some_and(Vec::is_empty);
    let whole = |table: Table| -> Table {
        let named = o.named();
        let names: BTreeSet<_> = table.iter().map(|(name, _)| name.clone()).collect();
        table
            .into_iter()
            .filter(|(name, _)| {
                every
                    || named.contains(name)
                    || !partition(name, |disk| names.contains(disk))
                    || o.partitions
                        .as_ref()
                        .is_some_and(|list| list.iter().any(|disk| within(name, disk)))
            })
            .collect()
    };
    // Without a readable sysfs the counters are those of proc(5) alone.
    let devices = (o.directory.is_none() && !p.native() && !every)
        .then(|| block_devices(&block, o).ok())
        .flatten();
    let mut table = match &o.directory {
        Some(dir) => whole(directory(dir)?),
        None if p.native() && cfg!(target_os = "macos") => {
            return Err(io::Error::other(
                "disk statistics are not supported on macOS; iostat -c reports the CPU",
            ))
        }
        None => match devices {
            Some(devices) => devices,
            None => whole(diskstats(&p.read("diskstats")?)?),
        },
    };
    if let Some(extra) = &o.extra {
        table.extend(whole(directory(extra)?));
    }
    let named = o.named();
    let all = o.every || named.iter().any(|name| name == b"ALL");
    if let Some(list) = o.partitions.as_ref().filter(|v| !v.is_empty() && !all) {
        table
            .retain(|(name, _)| named.contains(name) || list.iter().any(|disk| within(name, disk)));
    }
    Ok(table)
}
/// A device's name in /dev/disk/by-KIND.
pub(super) fn persistent(kind: &[u8], name: &[u8]) -> Option<Vec<u8>> {
    let links = fs::read_dir(by(kind)).into_iter().flatten().flatten();
    let mut links = links.filter(|link| target(&link.path()).as_deref() == Some(name));
    Some(links.next()?.file_name().as_bytes().to_vec())
}
/// The World Wide Name of a disk, which it keeps in any place, from its wwn- link.
pub(super) fn stable(name: &[u8]) -> Option<Vec<u8>> {
    let links = fs::read_dir(by(b"id")).into_iter().flatten().flatten();
    let mut links = links.filter(|link| target(&link.path()).as_deref() == Some(name));
    links.find_map(|link| Some(link.file_name().as_bytes().strip_prefix(b"wwn-")?.to_vec()))
}
/// The name to show: a device-mapper name for -N, or a persistent name for -j.
fn label(o: &Options, name: &[u8]) -> Vec<u8> {
    if let Some(kind) = &o.persistent {
        if let Some(name) = persistent(kind, name) {
            return name;
        }
    } else if o.mapper && name.starts_with(b"dm-") {
        let file = Path::new("/sys/block")
            .join(OsStr::from_bytes(name))
            .join("dm/name");
        if let Ok(data) = fs::read(file) {
            return data.trim_ascii_end().to_vec();
        }
    }
    name.to_vec()
}

/// What a value is, for its width, decimals, and unit.
#[derive(Clone, Copy)]
enum Kind {
    Number,
    Percent,
    /// Sectors, or sectors a second, as the report's unit.
    Size,
    /// kB for each request, whatever the report's unit.
    Request,
    /// Sectors as a whole number of the report's unit.
    Total,
}
/// One column: its heading, its width, its name in JSON, and its value.
struct Cell {
    heading: String,
    width: usize,
    json: String,
    kind: Kind,
    value: f64,
}
fn cell(heading: impl Into<String>, width: usize, kind: Kind, value: f64) -> Cell {
    let heading = heading.into();
    Cell {
        json: heading.trim_start_matches('%').to_owned(),
        heading,
        width,
        kind,
        value,
    }
}

/// The report's columns. Each inner list is one of the parts that --pretty separates.
fn columns(o: &Options, d: &Disk, dt: f64, unit: &str, devices: f64) -> Vec<Vec<Cell>> {
    use Kind::*;
    let count = |i: usize| d[i] as f64;
    // In hundredths of a second, as the reference divides, so that halves round alike.
    let rate = |n: f64| ratio(n, (dt * 100.).round()) * 100.;
    let operations = count(0) + count(4) + count(11);
    let sectors = count(2) + count(6) + count(13);
    let queue = cell("aqu-sz", 7, Number, rate(count(10)) / 1000.);
    let busy = cell("%util", 6, Percent, rate(count(9)) / 10. / devices);
    if o.extended && (!o.short || o.json) {
        let mut parts: Vec<_> = [('r', 0), ('w', 4), ('d', 11)]
            .into_iter()
            .map(|(c, i)| {
                let (ios, merged) = (count(i), count(i + 1));
                vec![
                    cell(format!("{c}/s"), 7, Number, rate(ios)),
                    cell(format!("{c}{unit}/s"), 9, Size, rate(count(i + 2))),
                    cell(format!("{c}rqm/s"), 8, Number, rate(merged)),
                    cell(
                        format!("%{c}rqm"),
                        6,
                        Percent,
                        ratio(merged * 100., ios + merged),
                    ),
                    cell(format!("{c}_await"), 7, Number, await_ms(d, i)),
                    cell(
                        format!("{c}areq-sz"),
                        8,
                        Request,
                        ratio(count(i + 2) / 2., ios),
                    ),
                ]
            })
            .collect();
        parts.push(vec![
            cell("f/s", 7, Number, rate(count(15))),
            cell("f_await", 7, Number, ratio(count(16), count(15))),
            queue,
            busy,
        ]);
        return parts;
    }
    let tps = cell("tps", 8, Number, rate(operations));
    if o.extended {
        let ticks = count(3) + count(7) + count(14);
        return vec![vec![
            tps,
            cell(format!("{unit}/s"), 9, Size, rate(sectors)),
            cell("rqm/s", 8, Number, rate(count(1) + count(5) + count(12))),
            cell("await", 7, Number, ratio(ticks, operations)),
            cell("areq-sz", 8, Request, ratio(sectors / 2., operations)),
            queue,
            busy,
        ]];
    }
    let mut kinds = vec![("read", count(2))];
    if o.short && !o.json {
        kinds.push(("w+d", count(6) + count(13)));
    } else {
        kinds.extend([("wrtn", count(6)), ("dscd", count(13))]);
    }
    let rates = kinds
        .iter()
        .map(|&(name, n)| cell(format!("{unit}_{name}/s"), 12, Size, rate(n)));
    let totals = kinds
        .iter()
        .map(|&(name, n)| cell(format!("{unit}_{name}"), 10, Total, n));
    vec![std::iter::once(tps).chain(rates).chain(totals).collect()]
}
impl Cell {
    fn text(&self, o: &Options, scale: f64) -> String {
        let (width, dec) = (self.width, o.decimals);
        let short = dec.min(1);
        match self.kind {
            Kind::Percent if o.human => format!(" {:w$.short$}%", self.value, w = width - 1),
            Kind::Number | Kind::Percent => format!(" {:width$.dec$}", self.value),
            Kind::Size | Kind::Total | Kind::Request if o.human => {
                let mut n = match self.kind {
                    Kind::Request => self.value,
                    _ => self.value / 2.,
                };
                let mut suffix = "kMGTP".chars();
                let mut unit = suffix.next().unwrap();
                while n >= 1024. {
                    let Some(next) = suffix.next() else { break };
                    (n, unit) = (n / 1024., next);
                }
                format!(" {n:w$.short$}{unit}", w = width - 1)
            }
            Kind::Request => format!(" {:width$.dec$}", self.value),
            Kind::Size => format!(" {:width$.dec$}", self.value / scale),
            // What does not fill a unit is not counted.
            Kind::Total => format!(" {:width$.0}", (self.value / scale).trunc()),
        }
    }
    fn json(&self, scale: f64) -> String {
        match self.kind {
            Kind::Total => format!("\"{}\": {:.0}", self.json, (self.value / scale).trunc()),
            Kind::Size => format!("\"{}\": {:.2}", self.json, self.value / scale),
            _ => format!("\"{}\": {:.2}", self.json, self.value),
        }
    }
}

/// The rows of one report: a name, the counters to show, and the devices in them.
fn rows(o: &Options, now: &Table, old: &BTreeMap<Vec<u8>, Disk>) -> Vec<(Vec<u8>, Disk, f64)> {
    let change =
        |name: &Vec<u8>, value: &Disk| delta(*value, old.get(name).copied().unwrap_or_default());
    let idle = |d: &Disk| d[0] == 0 && d[4] == 0 && d[11] == 0 && d[15] == 0;
    let mut out = Vec::new();
    let listed = o.all || o.partitions.as_ref().is_some_and(|list| !list.is_empty());
    let unnamed = o.groups.len() == 1 && o.groups[0].1.is_empty();
    for (group, names) in &o.groups {
        let every = unnamed || names.iter().any(|n| n == b"ALL");
        let members: Vec<_> = if o.every && group.is_none() {
            let first = o.partitions.iter().flatten().chain(names);
            let first = first.filter_map(|name| now.iter().find(|(n, _)| n == name));
            let mut seen = BTreeSet::new();
            first.chain(now).filter(|row| seen.insert(&row.0)).collect()
        } else if every {
            now.iter()
                .filter(|(_, value)| listed || value.iter().any(|&n| n != 0))
                .collect()
        } else {
            // Only a group keeps the order of its operands.
            let find = |name| now.iter().find(|(n, _)| n == name);
            match group {
                Some(_) => names.iter().filter_map(find).collect(),
                None => now
                    .iter()
                    .filter(|(name, _)| o.partitions.is_some() || names.contains(name))
                    .collect(),
            }
        };
        let mut sum = [0u64; 17];
        // One that -g names and the system does not have is in the mean.
        let count = if every { members.len() } else { names.len() };
        for (name, value) in members {
            let d = change(name, value);
            for (total, n) in sum.iter_mut().zip(d) {
                *total = total.saturating_add(n)
            }
            if !(o.only_groups || o.skip_idle && idle(&d)) {
                out.push((label(o, name), d, 1.));
            }
        }
        if let Some(group) = group {
            out.push((group.clone(), sum, count.max(1) as f64));
        }
    }
    out
}

pub(super) fn run(args: Vec<OsString>, w: &mut impl Write) -> Result<()> {
    let o = Options::parse(args)?;
    let interval = o.numbers.first().copied().unwrap_or(0);
    report(&o, &Look::new(), &mut source::Live::new(interval)?, w)
}
pub(super) fn report(
    o: &Options,
    look: &Look,
    source: &mut dyn Source,
    w: &mut impl Write,
) -> Result<()> {
    let (unit, scale) = match o.unit {
        Some(b'm') => ("MB", 2048.),
        Some(b'G') => ("GB", 2097152.),
        None if env::var_os("POSIXLY_CORRECT").is_some() => {
            (if o.extended { "sec" } else { "Blk" }, 1.)
        }
        _ => ("kB", 2.),
    };
    let interval = o.numbers.first().copied().unwrap_or(0);
    let count = o
        .numbers
        .get(1)
        .copied()
        .unwrap_or(if interval == 0 { 1 } else { u32::MAX });
    let mut old = BTreeMap::new();
    let mut prev = [0; 10];
    let mut last = 0;
    let skip = o.skip_first && interval > 0;
    for i in 0..u64::from(count) + u64::from(skip) {
        if i > 0 && !source.next()? {
            break;
        }
        let p = source.proc();
        let time = source.now()?;
        let stats = p.system_stat()?;
        let counters = array(
            &stats
                .iter()
                .find(|(k, _)| k == b"cpu")
                .ok_or_else(invalid)?
                .1,
        );
        let now = if o.disk { read(o, p)? } else { Table::new() };
        let read = ticks(p)?;
        let dt = span(read, last);
        last = read;
        if i == 0 {
            let cpus = processors(p)?;
            let system = live_system()?;
            if o.json {
                json_start(w, &look.date(time)?, cpus, &system)?
            } else {
                header(w, &look.date(time)?, cpus, &system)?
            }
        }
        if i > 0 || !skip {
            let shares = o.cpu.then(|| compact(cpu(counters, prev)));
            let rows = o.disk.then(|| rows(o, &now, &old));
            let stamp = if o.epoch {
                Some(time.to_string())
            } else if o.time {
                let form = if look.iso {
                    "%Y-%m-%dT%T%z"
                } else {
                    "%m/%d/%y %T"
                };
                Some(stamp(time, form)?)
            } else {
                None
            };
            let report = Report {
                stamp,
                shares,
                rows,
                dt,
                unit,
                scale,
            };
            if o.json {
                if i > u64::from(skip) {
                    writeln!(w, ",")?;
                }
                report.json(o, w)?
            } else {
                report.text(o, look, w)?
            }
            w.flush()?;
        }
        if i == 0 && skip && !o.json {
            writeln!(w)?;
        }
        prev = counters;
        old = now.into_iter().collect();
    }
    if o.json {
        json_end(w)?;
    } else {
        writeln!(w)?;
    }
    Ok(())
}

struct Report<'a> {
    stamp: Option<String>,
    shares: Option<[f64; 6]>,
    rows: Option<Vec<(Vec<u8>, Disk, f64)>>,
    dt: f64,
    unit: &'a str,
    scale: f64,
}
impl Report<'_> {
    fn text(&self, o: &Options, look: &Look, w: &mut impl Write) -> Result<()> {
        writeln!(w)?;
        if let Some(stamp) = &self.stamp {
            writeln!(w, "{stamp}")?;
        }
        if let Some(shares) = self.shares {
            writeln!(w, "avg-cpu:  %user   %nice %system %iowait  %steal   %idle")?;
            write!(w, "       ")?;
            for (i, n) in shares.into_iter().enumerate() {
                let share = cell("", 7, Kind::Percent, n);
                let color = if i == 5 { Color::Free } else { Color::Percent };
                look.value(w, color, n, &share.text(o, self.scale))?;
            }
            writeln!(w, "\n")?;
        }
        let Some(rows) = &self.rows else {
            return writeln!(w);
        };
        let heading = columns(o, &[0; 17], 1., self.unit, 1.);
        // --pretty puts the parts of -x under one another, with the device at the end.
        let parts: Vec<Vec<usize>> = if o.pretty && !o.compact {
            (0..heading.len()).map(|i| vec![i]).collect()
        } else {
            vec![(0..heading.len()).collect()]
        };
        for part in parts {
            if !o.pretty {
                write!(w, "{:13}", "Device")?;
            }
            for column in part.iter().flat_map(|&i| &heading[i]) {
                write!(w, " {:>width$}", column.heading, width = column.width)?;
            }
            writeln!(w, "{}", if o.pretty { " Device" } else { "" })?;
            for (name, disk, devices) in rows {
                let values = columns(o, disk, self.dt, self.unit, *devices);
                if !o.pretty {
                    let mut name = clean(name);
                    name.resize(name.len().max(13), b' ');
                    look.paint(w, Ink::Item, &name)?;
                }
                for column in part.iter().flat_map(|&i| &values[i]) {
                    let color = match column.kind {
                        Kind::Percent if column.heading.ends_with("rqm") => Color::Merged,
                        Kind::Percent => Color::Percent,
                        _ => Color::Number,
                    };
                    look.value(w, color, column.value, &column.text(o, self.scale))?;
                }
                if o.pretty {
                    look.paint(w, Ink::Item, &[b" ", &clean(name)[..]].concat())?;
                }
                writeln!(w)?;
            }
            writeln!(w)?;
        }
        Ok(())
    }
    fn json(&self, o: &Options, w: &mut impl Write) -> Result<()> {
        const INDENT: &str = "\t\t\t\t\t";
        let mut items: Vec<Vec<u8>> = Vec::new();
        if let Some(stamp) = &self.stamp {
            items.push(format!("\"timestamp\": \"{stamp}\"").into_bytes());
        }
        if let Some(shares) = self.shares {
            let names = ["user", "nice", "system", "iowait", "steal", "idle"];
            let list: Vec<_> = names
                .iter()
                .zip(shares)
                .map(|(name, n)| format!("\"{name}\": {n:.2}"))
                .collect();
            items.push(format!("\"avg-cpu\":  {{{}}}", list.join(", ")).into_bytes());
        }
        if let Some(rows) = &self.rows {
            let mut text = b"\"disk\": [".to_vec();
            for (i, (name, disk, devices)) in rows.iter().enumerate() {
                text.extend(if i > 0 { ",\n" } else { "\n" }.bytes());
                text.extend(format!("{INDENT}\t{{\"disk_device\": \"").bytes());
                text.extend(quoted(name));
                text.push(b'"');
                let cells = columns(o, disk, self.dt, self.unit, *devices);
                let mut list: Vec<_> = cells.iter().flatten().collect();
                if o.extended {
                    // The parts side by side: every r, w, and d of one measure in turn.
                    list = Vec::new();
                    for measure in 0..6 {
                        for (part, cells) in cells.iter().enumerate() {
                            let own = if part < 3 {
                                measure
                            } else {
                                [0, 9, 9, 9, 1, 9][measure]
                            };
                            list.extend(cells.get(own));
                        }
                    }
                    list.extend(&cells[3][2..]);
                }
                for column in list {
                    text.extend(format!(", {}", column.json(self.scale)).bytes());
                }
                text.push(b'}');
            }
            text.extend(format!("\n{INDENT}]").bytes());
            items.push(text);
        }
        write!(w, "\t\t\t\t{{")?;
        for (i, item) in items.iter().enumerate() {
            write!(w, "{}\n{INDENT}", if i > 0 { "," } else { "" })?;
            w.write_all(item)?;
        }
        write!(w, "\n\t\t\t\t}}")
    }
}
/// One report of `stats` as the first reading after boot, for the tests.
#[cfg(test)]
pub(super) fn sample(args: &[&str], stats: &[u8], uptime: f64) -> Result<String> {
    let o = Options::parse(args.iter().map(OsString::from).collect())?;
    let report = Report {
        stamp: None,
        shares: None,
        rows: Some(rows(&o, &diskstats(stats)?, &BTreeMap::new())),
        dt: uptime,
        unit: "kB",
        scale: 2.,
    };
    let mut out = Vec::new();
    if o.json {
        report.json(&o, &mut out)?
    } else {
        report.text(&o, &Look::default(), &mut out)?
    }
    String::from_utf8(out).map_err(|_| invalid())
}
