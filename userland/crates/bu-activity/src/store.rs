//! What sadc(8) writes in a data file of sysstat 12: the other way of `sysstat`, which reads
//! such files and says how their form is known. A `Record` has what proc(5) and our own
//! tables say, and here each report takes its counters from there.
use super::*;
use activity as a;
use history::Record;
use sysstat::{Form, Listed, FORMAT, FORMS, MAGIC};

/// The reports in the order of a file, by their numbers.
const ORDER: [u32; 43] = [
    1, 2, 3, 4, 5, 6, 7, 34, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25,
    26, 27, 28, 29, 38, 39, 30, 31, 32, 33, 35, 43, 36, 37, 40, 41, 42,
];
/// Those of which each record says how many items they have.
pub(super) const COUNTED: [&str; 16] = [
    "CPU",
    "intr",
    "serial",
    "DEV",
    "IFACE",
    "net-edev",
    "fchost",
    "softnet",
    "cpu-frequency",
    "fan",
    "temperature",
    "voltage",
    "cpu-weighted-frequency",
    "battery",
    "usb-devices",
    "filesystems",
];
/// The version of sysstat whose form this is.
const VERSION: [u8; 4] = [12, 7, 5, 0];
/// How a file that was converted says by which version it was: 12.7.5 has 7 and 5 + 1.
const CONVERTED: u32 = 0x706;
pub(super) const COMMENT: usize = 64;
/// How long the start of a file is that has every report.
pub(super) const START: u64 = 76 + 336 + 36 * FORMS.len() as u64;

/// The start of a file, before the table of its reports.
pub(super) struct Start<'a> {
    /// Whether it had another form before.
    pub converted: bool,
    /// The version of the program that wrote it first.
    pub version: [u8; 4],
    pub time: u64,
    pub hertz: u64,
    /// The processors and one, the reports, and the years since 1900.
    pub numbers: [u32; 3],
    /// The day, and the months since January.
    pub date: [u8; 2],
    /// The kernel, the host, the release, and the machine.
    pub names: Vec<&'a [u8]>,
    pub zone: &'a [u8],
}
impl Start<'_> {
    /// The start and the table.
    pub fn bytes(&self, table: &[Listed]) -> Vec<u8> {
        let mut out = [&MAGIC[..], &FORMAT.to_le_bytes(), &self.version].concat();
        // How long the start is, and how many fields of 8, 4, and 8 bytes it has.
        let converted = if self.converted { CONVERTED } else { 0 };
        let head = [336, converted, 1, 1, 12];
        out.extend(head.iter().flat_map(|n| n.to_le_bytes()));
        out.resize(76, 0);
        out.extend([self.time, self.hertz].iter().flat_map(|n| n.to_le_bytes()));
        let fields = [0, 0, 9, 2, 0, 1, 36, 24, 0];
        let numbers = self.numbers.iter().chain(&fields);
        out.extend(numbers.flat_map(|n| n.to_le_bytes()));
        out.extend(self.date);
        out.push(8);
        let names = self.names.iter().map(|&name| (65, name));
        for (room, name) in names.chain([(8, self.zone)]) {
            let end = out.len() + room;
            out.extend(&name[..name.len().min(room - 1)]);
            out.resize(end, 0);
        }
        out.resize(76 + 336, 0);
        for report in table {
            let (id, magic, size, types) = report.form;
            let [items, parts] = report.count;
            let head = [id, magic, items, parts, report.counted.into(), size];
            out.extend(head.iter().chain(&types).flat_map(|n| n.to_le_bytes()));
        }
        out
    }
}

/// An item of a report: its fields of 8 and of 4 bytes, and its text by the place of each.
#[derive(Default)]
pub(super) struct Item<'a> {
    wide: Vec<u64>,
    ints: Vec<u64>,
    text: Vec<(usize, usize, &'a [u8])>,
    /// Fields of one byte, by their places.
    bytes: Vec<(usize, u64)>,
}
impl<'a> Item<'a> {
    fn wide(fields: &[u64]) -> Self {
        Self {
            wide: fields.to_vec(),
            ..Self::default()
        }
    }
    fn ints(fields: &[u64]) -> Self {
        Self::default().and(fields)
    }
    /// A counter of 4 bytes goes around, as it does in the kernel.
    fn and(mut self, fields: &[u64]) -> Self {
        self.ints = fields.to_vec();
        self
    }
    /// Text at a place, with room for so many bytes and the NUL after them.
    fn text(mut self, at: usize, room: usize, text: &'a [u8]) -> Self {
        self.text.push((at, room, text));
        self
    }
    fn byte(mut self, at: usize, n: u64) -> Self {
        self.bytes.push((at, n));
        self
    }
    /// The number at a place, where those of 4 bytes follow those of 8.
    pub fn number(&self, n: usize) -> u64 {
        let number = self.wide.get(n);
        let number = number.or_else(|| self.ints.get(n - self.wide.len()));
        number.copied().unwrap_or(0)
    }
    /// The first text of an item.
    pub fn name(&self) -> &'a [u8] {
        self.text_of(0)
    }
    pub fn text_of(&self, n: usize) -> &'a [u8] {
        self.text.get(n).map_or(&[], |(_, _, text)| text)
    }
    pub fn byte_at(&self, at: usize) -> u64 {
        let found = self.bytes.iter().find(|(place, _)| *place == at);
        found.map_or(0, |(_, n)| *n)
    }
    pub fn same(&self, other: &Item) -> bool {
        self.wide == other.wide && self.ints == other.ints
    }
    /// Whether nothing was counted, as for a processor that is off line.
    pub fn idle(&self) -> bool {
        self.wide.iter().chain(&self.ints).all(|&n| n == 0)
    }
    fn bytes(&self, (_, _, size, _): Form) -> Vec<u8> {
        let mut data = Vec::with_capacity(size as usize);
        data.extend(self.wide.iter().flat_map(|n| n.to_le_bytes()));
        data.extend(self.ints.iter().flat_map(|&n| (n as u32).to_le_bytes()));
        data.resize(size as usize, 0);
        for &(at, room, text) in &self.text {
            let text = &text[..text.len().min(room)];
            data[at..at + text.len()].copy_from_slice(text);
        }
        for &(at, n) in &self.bytes {
            data[at] = n.min(255) as u8;
        }
        data
    }
}
/// The fields of a line of one of our own tables.
fn columns(line: &[u8]) -> Vec<&[u8]> {
    line.split(|&b| b == b'\t').collect()
}
fn whole(text: Option<&&[u8]>) -> u64 {
    text.and_then(|text| parse(text).ok()).unwrap_or(0)
}
fn decimal(text: Option<&&[u8]>) -> f64 {
    let n = text.and_then(|text| parse::<f64>(text).ok());
    n.filter(|n| n.is_finite()).unwrap_or(0.)
}
/// The hundredths of a number such as 0.25, exactly.
fn hundredths(text: &[u8]) -> u64 {
    let mut parts = text.split(|&b| b == b'.');
    let mut part = |digits: usize| {
        let part = parts.next().unwrap_or_default();
        let part: Vec<u8> = part.iter().copied().chain(*b"00").take(digits).collect();
        parse::<u64>(&part).unwrap_or(0)
    };
    let units = text.split(|&b| b == b'.').next().map_or(0, <[u8]>::len);
    part(units).saturating_mul(100).saturating_add(part(2))
}
/// The names in the head of net/snmp's lines for a protocol, with their values.
fn protocol(data: &[u8], protocol: &str, names: &str) -> Vec<u64> {
    let map = a::protocol(data, protocol);
    let value = |name: &str| map.get(name.as_bytes()).copied().unwrap_or(0);
    names.split(' ').map(value).collect()
}
/// The place of a processor in a report, after that of all together.
fn placed<'a>(items: &mut Vec<Item<'a>>, cpu: Option<u32>, item: Item<'a>) {
    if let Some(place) = items.get_mut(cpu.map_or(0, |cpu| cpu as usize + 1)) {
        *place = item;
    }
}
fn empty<'a>(count: usize) -> Vec<Item<'a>> {
    (0..count).map(|_| Item::default()).collect()
}

/// What a record is written for.
pub(super) struct Sample<'a> {
    record: &'a Record,
    /// The processors, those that are off line among them, and all of them together.
    cpus: usize,
    /// Whether the partitions are among the disks.
    partitions: bool,
}
impl<'a> Sample<'a> {
    pub fn new(record: &'a Record, partitions: bool) -> Self {
        let numbers = lines(record.get(b"stat"))
            .filter_map(|line| words(line).next()?.strip_prefix(b"cpu"))
            .filter_map(|id| parse::<u16>(id).ok());
        let last = numbers.max().map_or(0, |last| usize::from(last) + 1);
        let cpus = record.cpus().unwrap_or(0).min(usize::from(u16::MAX));
        Self {
            record,
            cpus: cpus.max(last) + 1,
            partitions,
        }
    }
    /// Whether the reports with a part for each processor are not far larger than what they
    /// are from. A small file can say that it has any number of processors.
    pub fn bounded(&self) -> bool {
        const ROOM: usize = 1 << 18;
        let widest = |text: &[u8]| {
            let tabs = lines(text).map(|row| row.iter().filter(|&&b| b == b'\t').count());
            tabs.max().unwrap_or(0) / 2
        };
        let [table, times] = ["interrupts", "freq"].map(|source| self.get(source));
        let parts = [(table, lines(table).count()), (times, widest(times))];
        parts
            .iter()
            .all(|(text, parts)| self.cpus.saturating_mul(*parts) <= text.len().max(ROOM))
    }
    fn get(&self, source: &str) -> &'a [u8] {
        self.record.get(source.as_bytes())
    }
    fn has(&self, source: &str) -> bool {
        self.record.fields.contains_key(source.as_bytes())
    }
    /// The first number after each name. A name that ends in * is the sum of what starts
    /// with it.
    fn numbers(&self, source: &str, names: &[&str]) -> Vec<u64> {
        let map = a::counters(self.get(source));
        let number = |name: &&str| a::total(&map, name).unwrap_or(0);
        names.iter().map(number).collect()
    }
    fn protocol6(&self, protocol: &str, names: &str) -> Vec<Item<'a>> {
        let names: Vec<_> = names
            .split(' ')
            .map(|name| [protocol, name].concat())
            .collect();
        let names: Vec<_> = names.iter().map(String::as_str).collect();
        vec![Item::wide(&self.numbers("net/snmp6", &names))]
    }
    /// The disks that did something: their numbers, name, and counters.
    fn disks(&self) -> Vec<([u64; 2], &'a [u8], Disk)> {
        let table = lines(self.get("diskstats")).filter_map(|line| {
            let mut fields = words(line);
            let numbers = [fields.next()?, fields.next()?].map(|n| parse(n).unwrap_or(0));
            let name = fields.next()?;
            let counts: Vec<u64> = fields.map_while(|n| parse(n).ok()).collect();
            Some((numbers, name, array(&counts)))
        });
        table.collect()
    }
    /// The name of the disk with these numbers.
    pub fn disk(&self, numbers: [u64; 2]) -> &'a [u8] {
        let mut rows = lines(self.get("diskstats")).map(words);
        let name = rows.find_map(|mut row| {
            let own = [row.next()?, row.next()?].map(|n| parse(n).ok());
            row.next().filter(|_| own == numbers.map(Some))
        });
        name.unwrap_or_default()
    }
    /// What the disks that are hardware did together.
    fn transfers(&self) -> [u64; 7] {
        // A record of a file of sysstat has it.
        if self.has("io") {
            let sums = words(self.get("io")).map_while(|n| parse(n).ok());
            let sums: [u64; 7] = array(&sums.collect::<Vec<_>>());
            return [0, 1, 2, 4, 5, 3, 6].map(|n| sums[n]);
        }
        let physical = self.record.fields.get(history::PHYSICAL);
        let disks = self.disks();
        let names: BTreeSet<_> = disks.iter().map(|(_, name, _)| *name).collect();
        let mut sum = [0u64; 7];
        for (_, name, d) in &disks {
            let real = match physical {
                Some(list) => lines(list).any(|disk| disk == *name),
                None => !disk::partition(name, |disk| names.contains(disk)),
            };
            if real {
                let [reads, writes, discards] = [d[0], d[4], d[11]];
                let all = reads.saturating_add(writes).saturating_add(discards);
                let counts = [all, reads, writes, d[2], d[6], discards, d[13]];
                for (sum, n) in sum.iter_mut().zip(counts) {
                    *sum = sum.saturating_add(n);
                }
            }
        }
        sum
    }
    /// The sum of the interrupts and each by its name, for all processors and for each.
    fn interrupts(&self) -> Vec<Item<'a>> {
        let mut rows = lines(self.get("interrupts"));
        let head = words(rows.next().unwrap_or_default());
        if a::together(self.get("interrupts")) {
            let row = |row: &'a [u8]| {
                let mut row = words(row);
                let name = row.next()?.strip_suffix(b":")?;
                Some(Item::ints(&[whole(row.next().as_ref())]).text(4, 8, name))
            };
            return rows.filter_map(row).collect();
        }
        let cpus: Vec<Option<usize>> = head
            .map(|name| parse(name.strip_prefix(b"CPU")?).ok())
            .collect();
        let rows: Vec<_> = rows
            .filter_map(|row| {
                let mut row = words(row);
                Some((row.next()?.strip_suffix(b":")?, row))
            })
            .collect();
        let names: Vec<_> = rows.iter().map(|(name, _)| *name).collect();
        let parts = rows.len() + 1;
        let mut counts = vec![0u64; self.cpus * parts];
        for (n, (_, row)) in rows.into_iter().enumerate() {
            let values = row.map_while(|n| parse::<u64>(n).ok());
            for (cpu, value) in cpus.iter().zip(values) {
                let Some(cpu) = cpu.filter(|cpu| cpu + 1 < self.cpus) else {
                    continue;
                };
                for place in [0, n + 1] {
                    for of in [0, cpu + 1] {
                        let sum = &mut counts[of * parts + place];
                        *sum = sum.wrapping_add(value);
                    }
                }
            }
        }
        let mut items: Vec<_> = counts.iter().map(|&n| Item::ints(&[n])).collect();
        items[0].text.push((4, 8, b"sum"));
        for (item, name) in items[1..].iter_mut().zip(names) {
            item.text.push((4, 8, name));
        }
        items
    }
    /// The items of a report, those of each processor or state one after the other, and how
    /// many parts each item has.
    pub fn items(&self, kind: &str) -> (Vec<Item<'a>>, usize) {
        if kind == "intr" {
            let items = match self.has("interrupts") {
                true => self.interrupts(),
                false => vec![],
            };
            let cpus = match a::together(self.get("interrupts")) {
                true => 1,
                false => self.cpus,
            };
            let parts = (items.len() / cpus).max(1);
            return (items, parts);
        }
        if kind == "cpu-weighted-frequency" {
            return self.states();
        }
        (self.simple(kind), 1)
    }
    /// The time in each frequency. A processor that has fewer of them has zeros.
    fn states(&self) -> (Vec<Item<'a>>, usize) {
        let rows: Vec<_> = lines(self.get("freq")).map(columns).collect();
        let parts = rows.iter().map(|row| (row.len() - 1) / 2).max();
        let Some(parts) = parts.filter(|&n| n > 0) else {
            return (vec![], 1);
        };
        let mut items = empty(self.cpus * parts);
        let mut sums = vec![[0u64; 3]; parts];
        for row in rows {
            let Some(cpu) = parse::<usize>(row[0]).ok().filter(|n| n + 1 < self.cpus) else {
                continue;
            };
            for (n, pair) in row[1..].chunks_exact(2).enumerate() {
                let item = [whole(pair.get(1)), whole(pair.first())];
                items[(cpu + 1) * parts + n] = Item::wide(&item);
                for (sum, n) in sums[n].iter_mut().zip([item[0], item[1], 1]) {
                    *sum = sum.saturating_add(n);
                }
            }
        }
        // All processors together have the mean of them.
        for (item, [time, speed, count]) in items.iter_mut().zip(sums) {
            *item = Item::wide(&[time, speed].map(|n| n / count.max(1)));
        }
        (items, parts)
    }
    fn simple(&self, kind: &str) -> Vec<Item<'a>> {
        let table = |source: &str| lines(self.get(source)).map(columns);
        // One item, if the system has what it is from.
        let one = |source: &str, item: &dyn Fn() -> Item<'a>| match self.has(source) {
            true => vec![item()],
            false => vec![],
        };
        let snmp = |name: &str, names: &str| {
            one("net/snmp", &|| {
                Item::wide(&protocol(self.get("net/snmp"), name, names))
            })
        };
        let snmp6 = |name: &str, names: &str| match self.has("net/snmp6") {
            true => self.protocol6(name, names),
            false => vec![],
        };
        let calls = |source: &str, list: &[&[a::Call]]| {
            let map = a::counters(self.get(source));
            let sum = |list: &&[a::Call]| -> u64 {
                let count = |&(line, n): &a::Call| map.get(line.as_bytes())?.get(n).copied();
                list.iter().filter_map(count).fold(0, u64::saturating_add)
            };
            vec![Item::ints(&list.iter().map(sum).collect::<Vec<_>>())]
        };
        let sockets = |source: &str, list: &[(&str, &str)]| {
            one(source, &|| {
                let count = |&(name, key): &(&str, &str)| {
                    let n = a::sockets(self.get(source), name, key);
                    n.unwrap_or(0)
                };
                Item::ints(&list.iter().map(count).collect::<Vec<_>>())
            })
        };
        let pressure = |source: &str, kinds: &[&str]| {
            one(source, &|| {
                let mut totals = vec![];
                let mut shares = vec![];
                for kind in kinds {
                    let mut rows = lines(self.get(source)).map(words);
                    let row =
                        rows.find_map(|mut row| (row.next()? == kind.as_bytes()).then_some(row));
                    let value = |field: &'a [u8]| field.split(|&b| b == b'=').nth(1);
                    let mut values = row.into_iter().flatten().filter_map(value);
                    let mut next = || values.next().unwrap_or_default();
                    shares.extend([next(), next(), next()].map(hundredths));
                    totals.push(parse(next()).unwrap_or(0));
                }
                Item::wide(&[totals, shares].concat())
            })
        };
        let sensors = |source: &str| {
            table(source)
                .map(|row| {
                    // Our tables have the kernel's units, which are thousandths.
                    let values = [2, 3, 4].map(|n| (decimal(row.get(n)) / 1000.).to_bits());
                    Item::wide(&values).text(24, 19, row.get(1).copied().unwrap_or_default())
                })
                .collect()
        };
        match kind {
            "CPU" => {
                let mut items = empty(self.cpus);
                let rows = lines(self.get("stat")).filter(|line| line.starts_with(b"cpu"));
                for row in rows {
                    let mut row = words(row);
                    let name = row.next().unwrap_or_default();
                    let cpu = parse(&name[3..]).ok();
                    if name.len() > 3 && cpu.is_none() {
                        continue;
                    }
                    let ticks: Vec<_> = row.map_while(|n| parse(n).ok()).collect();
                    let ticks: [u64; 10] = array(&ticks);
                    let ticks = [0, 1, 2, 3, 4, 7, 5, 6, 8, 9].map(|n| ticks[n]);
                    placed(&mut items, cpu, Item::wide(&ticks));
                }
                items
            }
            "tasks" => vec![Item::wide(&self.numbers("stat", &["ctxt", "processes"]))],
            "swap-pages" => one("vmstat", &|| {
                Item::wide(&self.numbers("vmstat", &["pswpin", "pswpout"]))
            }),
            "paging" => one("vmstat", &|| {
                Item::wide(&self.numbers("vmstat", &a::PAGING))
            }),
            "io" => {
                let source = if self.has("io") { "io" } else { "diskstats" };
                one(source, &|| Item::wide(&self.transfers()))
            }
            "memory" => one("meminfo", &|| {
                Item::wide(&self.numbers("meminfo", &sysstat::MEMORY))
            }),
            "hugepages" => one("meminfo", &|| {
                let names = [
                    "HugePages_Free",
                    "HugePages_Total",
                    "HugePages_Rsvd",
                    "HugePages_Surp",
                    "Hugepagesize",
                ];
                let n = self.numbers("meminfo", &names);
                Item::wide(&[0, 1, 2, 3].map(|k| n[k].saturating_mul(n[4])))
            }),
            "kernel" => {
                let n = |source: &str, n: usize| whole(words(self.get(source)).nth(n).as_ref());
                let used = |source: &str| n(source, 0).saturating_sub(n(source, 1));
                let all = [
                    used("sys/fs/file-nr"),
                    used("sys/fs/inode-state"),
                    n("sys/fs/dentry-state", 1),
                    n("sys/kernel/pty/nr", 0),
                ];
                one("sys/fs/file-nr", &|| Item::wide(&all))
            }
            "queue" => one("loadavg", &|| {
                let load: Vec<_> = words(self.get("loadavg")).collect();
                let shares = [0, 1, 2].map(|n| hundredths(load.get(n).copied().unwrap_or(b"0")));
                let tasks = load
                    .get(3)
                    .and_then(|text| text.split(|&b| b == b'/').nth(1));
                let mut fields = self.numbers("stat", &["procs_running", "procs_blocked"]);
                fields.push(whole(tasks.as_ref()));
                Item::wide(&fields).and(&shares)
            }),
            "serial" => {
                let ports = a::ports(self.get("tty/driver/serial"));
                let item = |(port, counts): (Vec<u8>, [u64; 6])| {
                    let [rx, tx, frame, parity, brk, over] = counts;
                    let line = parse(&port).unwrap_or(0);
                    Item::ints(&[rx, tx, frame, parity, brk, over, line])
                };
                ports.map(item).collect()
            }
            "DEV" => {
                let disks = self.disks();
                let names: BTreeSet<_> = disks.iter().map(|(_, name, _)| *name).collect();
                let mut items = vec![];
                for ([major, minor], name, d) in &disks {
                    let part = disk::partition(name, |disk| names.contains(disk));
                    let all = d[0].saturating_add(d[4]).saturating_add(d[11]);
                    if all == 0 || part && !self.partitions {
                        continue;
                    }
                    let times = [d[3], d[7], d[9], d[10], *major, *minor, d[14]];
                    items.push(Item::wide(&[all, 0, 0, d[2], d[6], d[13]]).and(&times));
                }
                items
            }
            "IFACE" | "net-edev" => {
                let speeds: BTreeMap<_, _> = table("net/speed").map(|row| (row[0], row)).collect();
                let mut items = vec![];
                for line in lines(self.get("net/dev")) {
                    let Some((_, counts)) = a::interface(line) else {
                        continue;
                    };
                    let end = line.iter().rposition(|&b| b == b':').unwrap_or(0);
                    let name = line[..end].trim_ascii();
                    let pick = |places: &[usize]| {
                        Item::wide(&places.iter().map(|&n| counts[n]).collect::<Vec<_>>())
                    };
                    if kind == "net-edev" {
                        items.push(pick(&sysstat::EDEV).text(72, 15, name));
                        continue;
                    }
                    let speed = speeds.get(name);
                    let duplex = match speed.and_then(|row| row.get(2)) {
                        Some(&b"half") => 1,
                        Some(&b"full") => 2,
                        _ => 0,
                    };
                    let speed = whole(speed.and_then(|row| row.get(1)));
                    let item = pick(&sysstat::IFACE).and(&[speed]);
                    items.push(item.text(60, 15, name).byte(76, duplex));
                }
                items
            }
            "net-nfs" => calls("net/rpc/nfs", &a::NFS),
            "net-nfsd" => calls("net/rpc/nfsd", &a::NFSD),
            "net-sock" => sockets(
                "net/sockstat",
                &[
                    ("sockets", "used"),
                    ("TCP", "inuse"),
                    ("TCP", "tw"),
                    ("UDP", "inuse"),
                    ("RAW", "inuse"),
                    ("FRAG", "inuse"),
                ],
            ),
            "net-sock6" => sockets(
                "net/sockstat6",
                &["TCP6", "UDP6", "RAW6", "FRAG6"].map(|name| (name, "inuse")),
            ),
            "net-ip" => snmp("Ip", a::IP),
            "net-eip" => snmp("Ip", a::IP_ERRORS),
            "net-icmp" => snmp("Icmp", a::ICMP),
            "net-eicmp" => snmp("Icmp", a::ICMP_ERRORS),
            "net-tcp" => snmp("Tcp", a::TCP),
            "net-etcp" => snmp("Tcp", a::TCP_ERRORS),
            "net-udp" => snmp("Udp", a::UDP),
            "net-ip6" => snmp6("Ip6", a::IP6),
            "net-eip6" => snmp6("Ip6", a::IP6_ERRORS),
            "net-icmp6" => snmp6("Icmp6", a::ICMP6),
            "net-eicmp6" => snmp6("Icmp6", a::ICMP6_ERRORS),
            "net-udp6" => snmp6("Udp6", a::UDP),
            "fchost" => table("fc")
                .map(|row| {
                    let counts = [1, 2, 3, 4].map(|n| whole(row.get(n)));
                    Item::wide(&counts).text(32, 15, row[0])
                })
                .collect(),
            "softnet" => {
                if !self.has("net/softnet_stat") {
                    return vec![];
                }
                let mut items = empty(self.cpus);
                for (cpu, counts) in a::queues(self.get("net/softnet_stat")) {
                    placed(&mut items, Some(cpu), Item::ints(&counts));
                }
                items
            }
            "cpu-frequency" => {
                let mut items = empty(self.cpus);
                let mut all = vec![];
                for row in table("mhz") {
                    let speed = hundredths(row.get(1).copied().unwrap_or_default());
                    if let Ok(cpu) = parse(row[0]) {
                        all.push(speed);
                        placed(&mut items, Some(cpu), Item::wide(&[speed]));
                    }
                }
                if all.is_empty() {
                    return vec![];
                }
                let sum = all.iter().fold(0, |sum: u64, &n| sum.saturating_add(n));
                placed(&mut items, None, Item::wide(&[sum / all.len() as u64]));
                items
            }
            "fan" => table("fan")
                .map(|row| {
                    let values = [2, 3].map(|n| decimal(row.get(n)).to_bits());
                    Item::wide(&values).text(16, 19, row.get(1).copied().unwrap_or_default())
                })
                .collect(),
            "temperature" => sensors("temp"),
            "voltage" => sensors("in"),
            "battery" => table("battery")
                .map(|row| {
                    let state = |name: &&str| row.get(2) == Some(&name.as_bytes());
                    let state = sysstat::STATES.iter().position(state).unwrap_or(0);
                    let item = Item::default().byte(0, whole(row.first()));
                    item.byte(1, whole(row.get(1))).byte(2, state as u64)
                })
                .collect(),
            "usb-devices" => table("usb")
                .map(|row| {
                    let hex = |n: usize| {
                        let text = row.get(n).and_then(|text| std::str::from_utf8(text).ok());
                        let n = text.and_then(|text| u32::from_str_radix(text, 16).ok());
                        n.map_or(0, u64::from)
                    };
                    // Our table has mA, and the file the units of USB 2.
                    let power = whole(row.get(3)) / 2;
                    let text = |n: usize| row.get(n).copied().unwrap_or_default();
                    Item::ints(&[whole(row.first()), hex(1), hex(2), power])
                        .text(16, 23, text(4))
                        .text(40, 47, text(5))
                })
                .collect(),
            "filesystems" => table("filesystems")
                .map(|row| {
                    let sizes = [2, 3, 4, 5, 6].map(|n| whole(row.get(n)));
                    let mount = row.get(1).copied().unwrap_or_default();
                    Item::wide(&sizes)
                        .text(40, 127, row[0])
                        .text(168, 127, mount)
                })
                .collect(),
            "psi-cpu" => pressure("pressure/cpu", &["some"]),
            "psi-io" => pressure("pressure/io", &["some", "full"]),
            "psi-mem" => pressure("pressure/memory", &["some", "full"]),
            _ => vec![],
        }
    }
}
/// Whether a sample can go into such a file, which has the counters of Linux and no way to say
/// that one is not known.
pub(super) fn fits(record: &Record) -> bool {
    record.system().is_some_and(|[os, ..]| os == b"Linux")
}
/// The reports of a file.
pub(super) struct Table(Vec<Listed>);
impl Table {
    /// Those of `kinds` that the sample has something for.
    pub fn new(sample: &Record, kinds: &BTreeSet<&'static str>, partitions: bool) -> Self {
        let sample = Sample::new(sample, partitions);
        let form = |id: u32| FORMS.iter().find(|((known, ..), ..)| *known == id);
        let listed = |&(form, kind, _): &(Form, &'static str, &str)| {
            let (items, parts) = sample.items(kind);
            let count = match kind {
                // With the partitions go those that did nothing yet.
                "DEV" if partitions => sample.disks().len(),
                _ => items.len() / parts,
            };
            (!items.is_empty()).then(|| Listed {
                form,
                count: [count as u32, parts as u32],
                counted: COUNTED.contains(&kind),
            })
        };
        let known = ORDER.into_iter().filter_map(form);
        Self(
            known
                .filter(|(_, kind, _)| kinds.contains(kind))
                .filter_map(listed)
                .collect(),
        )
    }
    /// The reports of a file that is there, if all of them are known.
    pub fn of(reports: Vec<Listed>) -> Option<Self> {
        let known = reports.iter().all(|report| {
            let counted = |kind| COUNTED.contains(&kind) == report.counted;
            report.same() && report.known().is_some_and(counted)
        });
        // A damaged number of items would take all memory.
        let size = |report: &Listed| {
            let [items, parts] = report.count.map(u64::from);
            let size = items.saturating_mul(parts);
            size.saturating_mul(report.form.2.into())
        };
        let all = reports.iter().map(size).fold(0, u64::saturating_add);
        (known && all <= sysstat::LIMIT as u64).then_some(Self(reports))
    }
    pub fn kinds(&self) -> BTreeSet<&'static str> {
        self.0.iter().filter_map(Listed::known).collect()
    }
    /// The start of a file that this record begins, where `day` is a time of the file's day.
    /// The file of yesterday can begin after midnight. A reader takes the zone from the time
    /// and the date together, so then the time is the last of that day.
    pub fn start(&self, record: &Record, sample: &Record, day: u64) -> Result<Vec<u8>> {
        let ahead = record.offset().unwrap_or(0);
        let midnight = day - day % 86400;
        let local = record.time.saturating_add_signed(ahead);
        let local = local.clamp(midnight, midnight.saturating_add(86399));
        let date = |form: &str| -> Result<u32> { parse(export::at(local, form)?.as_bytes()) };
        let system = record.system().ok_or_else(invalid)?;
        let zone = record.zone().unwrap_or_default().into_bytes();
        let numbers = [
            Sample::new(sample, false).cpus as u32,
            self.0.len() as u32,
            date("%Y")?.saturating_sub(1900),
        ];
        let start = Start {
            converted: false,
            version: VERSION,
            time: local.saturating_add_signed(ahead.saturating_neg()),
            hertz: 100,
            numbers,
            date: [date("%d")? as u8, date("%m")?.saturating_sub(1) as u8],
            names: system.iter().map(Vec::as_slice).collect(),
            zone: &zone,
        };
        Ok(start.bytes(&self.0))
    }
    /// A record: a sample, a comment, or a restart.
    pub fn record(&self, record: &Record, partitions: bool) -> Result<Vec<u8>> {
        let comment = record.fields.get(b"comment".as_slice());
        let (kind, since) = match comment {
            Some(_) => (4, 0),
            None if record.is_restart() => (2, 0),
            None => (1, (record.uptime()? * 100.).round() as u64),
        };
        let local = record
            .time
            .saturating_add_signed(record.offset().unwrap_or(0))
            % 86400;
        let clock = [local / 3600, local / 60 % 60, local % 60].map(|n| n as u8);
        let mut out = [since, record.time].map(u64::to_le_bytes).concat();
        out.extend([&[0, 0, 0, 0, kind][..], &clock].concat());
        if let Some(text) = comment {
            let end = out.len() + COMMENT;
            out.extend(&text[..text.len().min(COMMENT - 1)]);
            out.resize(end, 0);
            return Ok(out);
        }
        if kind == 2 {
            out.extend((record.cpus().unwrap_or(0) as u32 + 1).to_le_bytes());
            return Ok(out);
        }
        let sample = Sample::new(record, partitions);
        for report in &self.0 {
            let kind = report.known().ok_or_else(invalid)?;
            let (items, own) = sample.items(kind);
            let [count, parts] = report.count.map(|n| n as usize);
            // What a file does not count, all of its records have as often as the first.
            let count = match report.counted {
                true => items.len() / own.max(1),
                false => count,
            };
            if report.counted {
                out.extend((count as u32).to_le_bytes());
            }
            let size = count.saturating_mul(parts);
            if size.saturating_mul(report.form.2 as usize) > sysstat::LIMIT {
                return Err(invalid());
            }
            // An item has as many parts as at the start: more interrupts than there were then
            // have no place.
            for item in 0..count {
                for part in 0..parts {
                    let there = (part < own).then(|| items.get(item * own + part)).flatten();
                    out.extend(there.unwrap_or(&Item::default()).bytes(report.form));
                }
            }
        }
        Ok(out)
    }
}
