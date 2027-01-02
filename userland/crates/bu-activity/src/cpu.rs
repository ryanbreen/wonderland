//! mpstat(1): what each processor did, as text and as JSON.
use super::*;
use look::{Ink, Kind, Look};
use source::{missing, processors, span, sys, ticks, Source};

/// A list of processors or of NUMA nodes.
#[derive(Default)]
struct Chosen {
    /// The row for all of them together.
    sum: bool,
    ids: BTreeSet<u32>,
    every: bool,
}
impl Chosen {
    /// A list such as 0,2-4,8- or ALL, where `all` is the row for all of them. `known` is
    /// how many there are.
    fn add(&mut self, list: &[u8], known: u32) -> Result<()> {
        if list == b"ALL" {
            (self.sum, self.every) = (true, true);
            return Ok(());
        }
        for item in list.split(|&b| b == b',').filter(|item| !item.is_empty()) {
            if item == b"all" {
                self.sum = true;
                continue;
            }
            let end = item.iter().position(|&b| b == b'-');
            let (first, last) = item.split_at(end.unwrap_or(item.len()));
            let first = parse(first)?;
            let last = match last {
                b"" => first,
                b"-" => known.max(1) - 1,
                _ => parse(&last[1..])?,
            };
            if first > last || last >= known {
                let list = String::from_utf8_lossy(list);
                return Err(io::Error::other(format!(
                    "{list}: no such processor or node"
                )));
            }
            self.ids.extend(first..=last);
        }
        Ok(())
    }
    fn has(&self, id: u32) -> bool {
        self.every || self.ids.contains(&id)
    }
}

#[derive(Default)]
pub(super) struct Options {
    /// -A, which leaves out what the system does not count.
    every: bool,
    usage: bool,
    nodes: bool,
    topology: bool,
    /// -I SUM, CPU, and SCPU.
    sum: bool,
    hard: bool,
    soft: bool,
    hotplug: bool,
    json: bool,
    dec: usize,
    cpus: Option<Vec<Vec<u8>>>,
    node: Option<Vec<Vec<u8>>>,
    numbers: Vec<u32>,
}
impl Options {
    pub fn parse(args: Vec<OsString>) -> Result<Self> {
        let mut o = Self {
            dec: 2,
            ..Self::default()
        };
        let mut args = args.into_iter();
        while let Some(arg) = args.next() {
            let mut take = || args.next().ok_or_else(bad).map(|v| v.as_bytes().to_vec());
            match arg.as_bytes() {
                b"-P" => o.cpus.get_or_insert_default().push(take()?),
                b"-N" => {
                    o.node.get_or_insert_default().push(take()?);
                    o.nodes = true;
                }
                b"-I" => {
                    for kind in take()?.split(|&b| b == b',') {
                        match kind {
                            b"SUM" => o.sum = true,
                            b"CPU" => o.hard = true,
                            b"SCPU" => o.soft = true,
                            b"ALL" => (o.sum, o.hard, o.soft) = (true, true, true),
                            _ => return Err(bad()),
                        }
                    }
                }
                b"-o" if take()? == b"JSON" => o.json = true,
                word @ (b"--dec=0" | b"--dec=1" | b"--dec=2") => {
                    o.dec = usize::from(word[6] - b'0')
                }
                [b'-', flags @ ..] if !flags.is_empty() => {
                    for flag in flags {
                        match flag {
                            b'A' => o.every = true,
                            b'H' => o.hotplug = true,
                            b'n' => o.nodes = true,
                            b'T' => o.topology = true,
                            b'u' => o.usage = true,
                            _ => return Err(bad()),
                        }
                    }
                }
                word if word.iter().all(u8::is_ascii_digit) => o.numbers.push(parse(word)?),
                _ => return Err(bad()),
            }
        }
        if o.every {
            (o.usage, o.nodes) = (true, true);
            (o.sum, o.hard, o.soft) = (true, true, true);
            o.cpus.get_or_insert_with(|| vec![b"ALL".to_vec()]);
            o.node.get_or_insert_with(|| vec![b"ALL".to_vec()]);
        }
        // A topology needs the processors' table, and so does a line without any report.
        o.usage |= o.topology || !(o.nodes || o.sum || o.hard || o.soft);
        if o.numbers.len() > 2
            || o.numbers.get(1) == Some(&0)
            || o.numbers.len() == 2 && o.numbers[0] == 0
        {
            return Err(bad());
        }
        Ok(o)
    }
}

/// Where a processor is: its core, its socket, and its NUMA node.
struct Place {
    core: u32,
    socket: i64,
    node: Option<u32>,
}
/// The place of each processor, with its core named after the core's first processor.
fn places(p: &Proc) -> BTreeMap<u32, Place> {
    let number = |path: PathBuf| {
        let data = fs::read(path).ok()?;
        let digits = data.trim_ascii();
        let end = digits
            .iter()
            .position(|b| !b.is_ascii_digit())
            .unwrap_or(digits.len());
        parse::<u32>(&digits[..end]).ok()
    };
    let mut places = BTreeMap::new();
    let nodes = p.memory_nodes();
    let folder = sys(p, "devices/system/cpu");
    for item in fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = item.file_name();
        let Some(id) = name
            .as_bytes()
            .strip_prefix(b"cpu")
            .and_then(|id| parse(id).ok())
        else {
            continue;
        };
        let topology = item.path().join("topology");
        let node = fs::read_dir(item.path())
            .into_iter()
            .flatten()
            .flatten()
            .find_map(|item| parse(item.file_name().as_bytes().strip_prefix(b"node")?).ok())
            // Breenix names the processors in the folder of the node alone.
            .or_else(|| {
                let has = |cpus: &BTreeSet<usize>| cpus.contains(&(id as usize));
                let (&node, _) = nodes.iter().find(|(_, cpus)| has(cpus))?;
                u32::try_from(node).ok()
            });
        places.insert(
            id,
            Place {
                core: number(topology.join("thread_siblings_list")).unwrap_or(id),
                socket: number(topology.join("physical_package_id")).map_or(-1, i64::from),
                node,
            },
        );
    }
    places
}

pub(super) type Ticks = [u64; 10];
/// The counters of /proc/interrupts or /proc/softirqs: the names, and each processor's.
#[derive(Clone, Default)]
struct Interrupts {
    names: Vec<Vec<u8>>,
    counts: BTreeMap<u32, Vec<u64>>,
}
impl Interrupts {
    /// `cpus` are the processors that have a row when the file is there with nothing in it, as
    /// in some containers.
    fn read(p: &Proc, file: &str, cpus: impl Iterator<Item = u32>) -> Result<Self> {
        let data = p.read(file).map_err(|_| missing(p, file))?;
        let mut rows = lines(&data);
        let Some(heading) = rows.next() else {
            return Ok(Self {
                names: Vec::new(),
                counts: cpus.map(|id| (id, Vec::new())).collect(),
            });
        };
        let ids = words(heading)
            .map(|word| parse(word.strip_prefix(b"CPU").ok_or_else(invalid)?))
            .collect::<Result<Vec<u32>>>()?;
        let mut table = Self::default();
        for row in rows {
            let Some(end) = row.iter().position(|&b| b == b':') else {
                continue;
            };
            let name = row[..end].trim_ascii().to_vec();
            // ERR and MIS have one count, which stands under the first processor.
            let mut counts = words(&row[end + 1..]).map_while(|word| parse(word).ok());
            for id in &ids {
                let column = table.counts.entry(*id).or_default();
                column.push(counts.next().unwrap_or(0));
            }
            table.names.push(name);
        }
        Ok(table)
    }
}
struct Reading {
    time: u64,
    /// How many processors the system has.
    count: u32,
    ticks: u64,
    /// The processors that are on line.
    online: BTreeMap<u32, Ticks>,
    /// The last known counters of each processor.
    known: BTreeMap<u32, Ticks>,
    interrupts: u64,
    hard: Interrupts,
    soft: Interrupts,
}

/// What a processor or a group of them did in an interval.
#[derive(Default)]
pub(super) struct Work {
    parts: [f64; 10],
    total: f64,
}
impl Work {
    /// `dt` is the time between the two, in seconds.
    pub fn between(old: &Ticks, now: &Ticks, dt: f64) -> Self {
        let mut old = *old;
        // The idle time of a processor that went and came back counts from zero, and cannot
        // be longer than the interval. The two readings are not of quite the same moments.
        let idle = now[3] as f64 + now[4] as f64;
        // One that is only a moment behind did not start again, however short its history is.
        let again = now[3].saturating_add(10) < old[3] && idle <= dt * 110. + 10.;
        for i in [3, 4] {
            // The kernel also takes back a little of what it counted, which is no change.
            if now[i] < old[i] {
                old[i] = if again { 0 } else { now[i] };
            }
        }
        let parts = std::array::from_fn(|i| now[i] as f64 - old[i] as f64);
        let mut total: f64 = parts[..8].iter().sum();
        // A guest's time is in its host's too, and the two do not change at one moment.
        for (own, guest) in [(0, 8), (1, 9)] {
            total += (parts[guest] - parts[own]).max(0.);
        }
        Self { parts, total }
    }
    pub fn add(&mut self, other: &Self) {
        for (sum, n) in self.parts.iter_mut().zip(other.parts) {
            *sum += n;
        }
        self.total += other.total;
    }
    /// The percentages of sar -u: a guest's time is in that of its host, and interrupts
    /// are in the time of the system.
    pub fn compact(&self) -> [f64; 6] {
        let [user, nice, system, idle, wait, irq, soft, steal, ..] = self.parts;
        if self.total == 0. {
            return [0., 0., 0., 0., 0., 100.];
        }
        [user, nice, system + irq + soft, wait, steal, idle]
            .map(|n| ratio(n.max(0.) * 100., self.total))
    }
    /// The percentages, in the order of the columns.
    pub fn shares(&self) -> [f64; 10] {
        let [user, nice, system, idle, wait, irq, soft, steal, guest, gnice] = self.parts;
        if self.total == 0. {
            let mut quiet = [0.; 10];
            quiet[9] = 100.;
            return quiet;
        }
        [
            user - guest,
            nice - gnice,
            system,
            wait,
            irq,
            soft,
            steal,
            guest,
            gnice,
            idle,
        ]
        .map(|n| ratio(n.max(0.) * 100., self.total))
    }
}
const SHARES: [&str; 10] = [
    "usr", "nice", "sys", "iowait", "irq", "soft", "steal", "guest", "gnice", "idle",
];

struct View {
    o: Options,
    look: Look,
    cpus: Chosen,
    nodes: Chosen,
    /// Whether each processor has a row in the report of -I SUM.
    single: bool,
    /// The processors there at the start.
    count: u32,
    places: BTreeMap<u32, Place>,
}
/// A row of interrupts for a processor.
type Rates = (u32, Vec<f64>);
/// The tables of one interval.
struct Report {
    usage: Vec<(Option<u32>, [f64; 10])>,
    nodes: Vec<(Option<u32>, [f64; 10])>,
    sum: Vec<(Option<u32>, f64)>,
    hard: (Vec<Vec<u8>>, Vec<Rates>),
    soft: (Vec<Vec<u8>>, Vec<Rates>),
}
impl View {
    fn new(mut o: Options, look: Look, p: &Proc) -> Result<Self> {
        let count = processors(p)? as u32;
        let places = if o.topology || o.nodes || o.node.is_some() {
            places(p)
        } else {
            BTreeMap::new()
        };
        let last = places.values().filter_map(|place| place.node).max();
        if last.is_none() {
            // Without nodes the original takes no notice of what the line says about them.
            (o.nodes, o.node) = (false, None);
            o.usage |= !(o.sum || o.hard || o.soft);
        }
        if o.every {
            o.sum &= p.system_stat()?.iter().any(|(name, _)| name == b"intr");
            o.hard &= Interrupts::read(p, "interrupts", 0..0).is_ok();
            o.soft &= Interrupts::read(p, "softirqs", 0..0).is_ok();
        }
        let mut cpus = Chosen::default();
        for list in o.cpus.iter().flatten() {
            cpus.add(list, count)?;
        }
        cpus.sum |= o.cpus.is_none();
        let single = o.sum && (cpus.every || !cpus.ids.is_empty());
        let mut nodes = Chosen::default();
        for list in o.node.iter().flatten() {
            nodes.add(list, last.map_or(0, |n| n + 1))?;
        }
        nodes.sum |= o.node.is_none();
        Ok(Self {
            single: single && (o.hard || o.soft || !o.every),
            o,
            look,
            cpus,
            nodes,
            count,
            places,
        })
    }
    fn read(&self, source: &dyn Source, last: Option<&Reading>) -> Result<Reading> {
        let p = source.proc();
        let mut online = BTreeMap::new();
        let mut interrupts = None;
        let mut all = None;
        for (name, values) in p.system_stat()? {
            if let Some(id) = name.strip_prefix(b"cpu") {
                if values.len() < 4 {
                    return Err(invalid());
                }
                if id.is_empty() {
                    all = Some(array(&values));
                } else {
                    online.insert(parse(id)?, array(&values));
                }
            } else if name == b"intr" {
                interrupts = values.first().copied();
            }
        }
        if online.is_empty() {
            online.insert(0, all.ok_or_else(invalid)?);
        }
        if self.o.sum && interrupts.is_none() {
            return Err(missing(p, "interrupts"));
        }
        let mut known = last.map(|last| last.known.clone()).unwrap_or_default();
        // A processor that is new to the system counts from the reading after it came, and
        // only for -H.
        let count = last.map_or(self.count, |last| last.count);
        known.extend(online.iter().filter(|(&id, _)| id < count));
        let read = |wanted, file| match wanted {
            true => Interrupts::read(p, file, known.keys().copied()),
            false => Ok(Interrupts::default()),
        };
        // The sums of the processors are of soft interrupts where those are read.
        let hard = read(self.o.hard || self.single && !self.o.soft, "interrupts")?;
        let soft = read(self.o.soft, "softirqs")?;
        Ok(Reading {
            time: source.now()?,
            count: if self.o.hotplug {
                count.max(processors(p)? as u32)
            } else {
                count
            },
            ticks: ticks(p)?,
            online,
            known,
            interrupts: interrupts.unwrap_or(0),
            hard,
            soft,
        })
    }
    /// What happened between two readings, or since boot. The averages leave out the
    /// processors that were not there at the first.
    fn report(&self, old: Option<&Reading>, now: &Reading, average: bool) -> Report {
        let zero = [0; 10];
        let dt = span(now.ticks, old.map_or(0, |old| old.ticks));
        let mut work = BTreeMap::new();
        for (&id, ticks) in &now.known {
            let before = match old {
                None => Some(&zero),
                Some(old) => old.known.get(&id),
            };
            if let Some(before) = before {
                let on = now.online.contains_key(&id);
                let ticks = if on { ticks } else { before };
                work.insert(id, (on, Work::between(before, ticks, dt)));
            }
        }
        let total = |member: &dyn Fn(u32) -> bool| {
            let mut sum = Work::default();
            for (_, (on, work)) in work.iter().filter(|(id, _)| member(**id)) {
                if *on {
                    sum.add(work);
                }
            }
            sum.shares()
        };
        let all = total(&|_| true);
        let mut usage = Vec::new();
        usage.extend(self.cpus.sum.then_some((None, all)));
        let chosen = |id: u32| self.cpus.has(id);
        // A processor that went off line is in no reading after that, but in the averages.
        let shown = |id: u32| {
            now.online.contains_key(&id)
                || average && old.is_some_and(|old| old.online.contains_key(&id))
        };
        usage.extend(
            work.iter()
                .filter(|(&id, _)| chosen(id) && shown(id))
                .map(|(&id, (_, work))| (Some(id), work.shares())),
        );
        let mut nodes = Vec::new();
        nodes.extend(self.nodes.sum.then_some((None, all)));
        let there: BTreeSet<_> = self
            .places
            .values()
            .filter_map(|place| place.node)
            .collect();
        for node in there.into_iter().filter(|&node| self.nodes.has(node)) {
            let inside = |id| {
                self.places
                    .get(&id)
                    .is_some_and(|place| place.node == Some(node))
            };
            nodes.push((Some(node), total(&inside)));
        }
        let since = old.map_or(0, |old| old.interrupts);
        let mut sum = Vec::new();
        let mut rate = |id, n: u64| sum.push((id, n as f64 / dt));
        if self.cpus.sum {
            rate(None, now.interrupts.saturating_sub(since));
        }
        let table = |now: &Interrupts, old: Option<&Interrupts>| -> Vec<(u32, Vec<u64>)> {
            let rows = now
                .counts
                .iter()
                .filter(|(&id, _)| work.contains_key(&id) && shown(id));
            rows.map(|(id, counts)| {
                let change = counts
                    .iter()
                    .zip(&now.names)
                    .enumerate()
                    .map(|(i, (&n, name))| {
                        let before = old.and_then(|old| {
                            let same = old.names.get(i) == Some(name);
                            let at = if same {
                                Some(i)
                            } else {
                                old.names.iter().position(|n| n == name)
                            };
                            old.counts.get(id)?.get(at?).copied()
                        });
                        n.saturating_sub(before.unwrap_or(0))
                    });
                (*id, change.collect())
            })
            .collect()
        };
        let hard = table(&now.hard, old.map(|old| &old.hard));
        let soft = table(&now.soft, old.map(|old| &old.soft));
        for (id, counts) in if self.o.soft { &soft } else { &hard } {
            if chosen(*id) {
                let on = now.online.contains_key(id);
                rate(Some(*id), if on { counts.iter().sum() } else { 0 });
            }
        }
        let listed = |id| self.o.cpus.is_none() || chosen(id);
        let rates = |rows: Vec<(u32, Vec<u64>)>| -> Vec<Rates> {
            rows.into_iter()
                .filter(|(id, _)| listed(*id))
                .map(|(id, counts)| (id, counts.iter().map(|&n| n as f64 / dt).collect()))
                .collect()
        };
        Report {
            usage,
            nodes,
            sum,
            hard: (now.hard.names.clone(), rates(hard)),
            soft: (now.soft.names.clone(), rates(soft)),
        }
    }
    fn text<W: Write>(
        &self,
        w: &mut W,
        r: &Report,
        head: &str,
        time: &str,
        heading: bool,
    ) -> Result<()> {
        let (o, look, dec) = (&self.o, &self.look, self.o.dec);
        let id = |id: Option<u32>| id.map_or("all".into(), |id| id.to_string());
        let shares = |w: &mut W, values: &[f64; 10]| -> Result<()> {
            for (i, &v) in values.iter().enumerate() {
                let kind = if i == 9 { Kind::Free } else { Kind::Percent };
                look.value(w, kind, v, &format!(" {v:7.dec$}"))?;
            }
            writeln!(w)
        };
        for (wanted, rows, name) in [(o.usage, &r.usage, "CPU"), (o.nodes, &r.nodes, "NODE")] {
            if !wanted {
                continue;
            }
            let places = o.topology && name == "CPU";
            if heading {
                write!(w, "\n{head:<11}{name:>5}")?;
                if places {
                    write!(w, " CORE SOCK NODE")?;
                }
                for name in SHARES {
                    write!(w, " {:>7}", format!("%{name}"))?;
                }
                writeln!(w)?;
            }
            for (key, values) in rows {
                write!(w, "{time:<11}")?;
                look.item(w, 5, id(*key).as_bytes())?;
                if places {
                    for place in self.place(*key) {
                        look.paint(w, Ink::Item, format!("{place:>5}").as_bytes())?;
                    }
                }
                shares(w, values)?;
            }
        }
        if o.sum {
            if heading {
                writeln!(w, "\n{head:<11}{:>5}    intr/s", "CPU")?;
            }
            for (key, v) in &r.sum {
                write!(w, "{time:<11}")?;
                look.item(w, 5, id(*key).as_bytes())?;
                look.value(w, Kind::Number, *v, &format!(" {v:9.dec$}"))?;
                writeln!(w)?;
            }
        }
        for (wanted, (names, rows)) in [(o.hard, &r.hard), (o.soft, &r.soft)] {
            if !wanted {
                continue;
            }
            if heading {
                write!(w, "\n{head:<11}{:>5}", "CPU")?;
                for name in names {
                    write!(w, " {:>8}/s", String::from_utf8_lossy(name))?;
                }
                writeln!(w)?;
            }
            for (key, values) in rows {
                write!(w, "{time:<11}")?;
                look.item(w, 5, key.to_string().as_bytes())?;
                for v in values {
                    look.value(w, Kind::Number, *v, &format!(" {v:10.dec$}"))?;
                }
                writeln!(w)?;
            }
        }
        w.flush()
    }
    /// The core, the socket, and the node of a processor, or nothing for all of them.
    fn place(&self, id: Option<u32>) -> [String; 3] {
        let Some(id) = id else {
            return Default::default();
        };
        match self.places.get(&id) {
            Some(p) => [
                p.core.to_string(),
                p.socket.to_string(),
                p.node.map_or("-1".into(), |node| node.to_string()),
            ],
            None => [id.to_string(), "-1".into(), "-1".into()],
        }
    }
    fn json(&self, w: &mut impl Write, r: &Report, time: &str) -> Result<()> {
        const TAB: &str = "\t\t\t\t\t";
        let o = &self.o;
        let id = |id: Option<u32>| id.map_or("all".into(), |id| id.to_string());
        let mut tables = Vec::new();
        for (wanted, rows, name) in [(o.usage, &r.usage, "cpu"), (o.nodes, &r.nodes, "node")] {
            if !wanted {
                continue;
            }
            let rows = rows.iter().map(|(key, values)| {
                let mut row = format!("{{\"{name}\": \"{}\"", id(*key));
                if o.topology && name == "cpu" {
                    let [core, socket, node] = self.place(*key);
                    row += &format!(
                        ", \"core\": \"{core}\", \"socket\": \"{socket}\", \"node\": \"{node}\""
                    );
                }
                for (name, v) in SHARES.iter().zip(values) {
                    row += &format!(", \"{name}\": {v:.2}");
                }
                row + "}"
            });
            tables.push((format!("{name}-load"), rows.collect::<Vec<_>>()));
        }
        if o.sum {
            let rows = r.sum.iter();
            let rows =
                rows.map(|(key, v)| format!("{{\"cpu\": \"{}\", \"intr\": {v:.2}}}", id(*key)));
            tables.push(("sum-interrupts".into(), rows.collect()));
        }
        for (wanted, (names, rows), name) in
            [(o.hard, &r.hard, "individual"), (o.soft, &r.soft, "soft")]
        {
            if !wanted {
                continue;
            }
            let rows = rows.iter().map(|(key, values)| {
                let list = names.iter().zip(values).map(|(name, v)| {
                    let name = String::from_utf8_lossy(name);
                    format!("\n{TAB}\t\t{{\"name\": \"{name}\", \"value\": {v:.2}}}")
                });
                let mut list = list.collect::<Vec<_>>().join(",");
                if list.is_empty() {
                    list.push('\n');
                }
                format!("{{\"cpu\": \"{key}\", \"intr\": [{list}\n{TAB}\t] }}")
            });
            tables.push((format!("{name}-interrupts"), rows.collect()));
        }
        write!(w, "\t\t\t\t{{\n{TAB}\"timestamp\": \"{time}\"")?;
        for (name, rows) in tables {
            let rows = rows.iter().map(|row| format!("\n{TAB}\t{row}"));
            let rows = rows.collect::<Vec<_>>().join(",");
            write!(w, ",\n{TAB}\"{name}\": [{rows}\n{TAB}]")?;
        }
        write!(w, "\n\t\t\t\t}}")?;
        w.flush()
    }
}

pub(super) fn run(args: Vec<OsString>, w: &mut impl Write) -> Result<()> {
    let o =
        Options::parse(args).map_err(|_| io::Error::other("invalid option, interval, or count"))?;
    let interval = o.numbers.first().copied().unwrap_or(0);
    report(o, Look::new(), &mut source::Live::new(interval)?, w)
}
pub(super) fn report(
    o: Options,
    look: Look,
    source: &mut dyn Source,
    w: &mut impl Write,
) -> Result<()> {
    let count = o.numbers.get(1).copied().unwrap_or(u32::MAX);
    let live = o.numbers.first().is_some_and(|&n| n > 0);
    let view = View::new(o, look, source.proc())?;
    let (o, look) = (&view.o, &view.look);
    let clock = |time| stamp(time, "%T");
    let first = view.read(source, None)?;
    let system = live_system()?;
    if o.json {
        json_start(w, &look.date(first.time)?, view.count as usize, &system)?;
    } else {
        header(w, &look.date(first.time)?, view.count as usize, &system)?;
    }
    if !live {
        let r = view.report(None, &first, false);
        let time = clock(first.time)?;
        if !o.json {
            return view.text(w, &r, &time, &time, true);
        }
        view.json(w, &r, &time)?;
        return json_end(w);
    }
    w.flush()?;
    let tables = [o.usage, o.nodes, o.sum, o.hard, o.soft];
    // One row for all processors needs its heading only once.
    let repeated =
        o.cpus.is_some() || o.node.is_some() || tables.iter().filter(|&&on| on).count() > 1;
    let per_heading = readings_per_heading();
    let mut last: Option<Reading> = None;
    for reading in 0..count {
        if !source.next()? {
            break;
        }
        let old = last.as_ref().unwrap_or(&first);
        let now = view.read(source, Some(old))?;
        let r = view.report(Some(old), &now, false);
        let time = clock(now.time)?;
        if o.json {
            if reading > 0 {
                writeln!(w, ",")?;
            }
            view.json(w, &r, &time)?;
        } else {
            let heading = repeated || reading % per_heading == 0;
            view.text(w, &r, &clock(old.time)?, &time, heading)?;
        }
        last = Some(now);
    }
    if o.json {
        return json_end(w);
    }
    let Some(last) = last else { return Ok(()) };
    let r = view.report(Some(&first), &last, true);
    view.text(w, &r, "Average:", "Average:", repeated)
}
