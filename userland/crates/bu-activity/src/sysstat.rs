//! The data files of sadc(8) from sysstat 12, as in Debian 13.
//!
//! No description of them is published. What is here comes from files that the original
//! wrote of made up systems, where each counter has a value of its own, and from what
//! `sadf -H` says of the same files: the number and the form of each report, and how many
//! fields of 8 and of 4 bytes an item has.
//!
//! A file has a start, a table of the reports, and then records. A record has a head and
//! the items of each report, with a count before those whose number can change. `Reader`
//! gives each as a `Record`, whose fields are what proc(5) and our own tables would have
//! said, so that the reports do not know where a record is from.
use super::*;
use history::Record;
use std::{
    array,
    fmt::{Arguments, Write as _},
    io::Read,
};

pub(super) const MAGIC: [u8; 2] = 0xd596_u16.to_le_bytes();
/// The version of the format.
pub(super) const FORMAT: u16 = 0x2175;
/// More than a system has, so that a damaged number does not take all memory.
pub(super) const LIMIT: usize = 16 * 1024 * 1024;

/// A report in a file: its number, the version of its form, the length of an item, and how
/// many of an item's fields are `unsigned long long`, `unsigned long`, and `unsigned int`.
/// They are in that order, and text comes after them.
pub(super) type Form = (u32, u32, u32, [u32; 3]);
/// The forms that this program knows, with the reports that they are for and the names that
/// the original has for those.
#[rustfmt::skip]
pub(super) const FORMS: [(Form, &str, &str); 43] = [
    ((1, 0x8b, 80, [10, 0, 0]), "CPU", "A_CPU"),
    ((2, 0x8b, 16, [1, 1, 0]), "tasks", "A_PCSW"),
    ((3, 0x8c, 12, [0, 0, 1]), "intr", "A_IRQ"),
    ((4, 0x8a, 16, [0, 2, 0]), "swap-pages", "A_SWAP"),
    ((5, 0x8a, 80, [0, 10, 0]), "paging", "A_PAGE"),
    ((6, 0x8b, 56, [7, 0, 0]), "io", "A_IO"),
    ((7, 0x8b, 136, [17, 0, 0]), "memory", "A_MEMORY"),
    ((8, 0x8b, 32, [4, 0, 0]), "kernel", "A_KTABLES"),
    ((9, 0x8c, 40, [3, 0, 3]), "queue", "A_QUEUE"),
    ((10, 0x8b, 28, [0, 0, 7]), "serial", "A_SERIAL"),
    ((11, 0x8c, 80, [3, 3, 8]), "DEV", "A_DISK"),
    ((12, 0x8d, 80, [7, 0, 1]), "IFACE", "A_NET_DEV"),
    ((13, 0x8c, 88, [9, 0, 0]), "net-edev", "A_NET_EDEV"),
    ((14, 0x8a, 24, [0, 0, 6]), "net-nfs", "A_NET_NFS"),
    ((15, 0x8a, 44, [0, 0, 11]), "net-nfsd", "A_NET_NFSD"),
    ((16, 0x8a, 24, [0, 0, 6]), "net-sock", "A_NET_SOCK"),
    ((17, 0x8c, 64, [8, 0, 0]), "net-ip", "A_NET_IP"),
    ((18, 0x8c, 64, [8, 0, 0]), "net-eip", "A_NET_EIP"),
    ((19, 0x8a, 112, [0, 14, 0]), "net-icmp", "A_NET_ICMP"),
    ((20, 0x8a, 96, [0, 12, 0]), "net-eicmp", "A_NET_EICMP"),
    ((21, 0x8a, 32, [0, 4, 0]), "net-tcp", "A_NET_TCP"),
    ((22, 0x8a, 40, [0, 5, 0]), "net-etcp", "A_NET_ETCP"),
    ((23, 0x8a, 32, [0, 4, 0]), "net-udp", "A_NET_UDP"),
    ((24, 0x8a, 16, [0, 0, 4]), "net-sock6", "A_NET_SOCK6"),
    ((25, 0x8c, 80, [10, 0, 0]), "net-ip6", "A_NET_IP6"),
    ((26, 0x8c, 88, [11, 0, 0]), "net-eip6", "A_NET_EIP6"),
    ((27, 0x8a, 136, [0, 17, 0]), "net-icmp6", "A_NET_ICMP6"),
    ((28, 0x8a, 88, [0, 11, 0]), "net-eicmp6", "A_NET_EICMP6"),
    ((29, 0x8a, 32, [0, 4, 0]), "net-udp6", "A_NET_UDP6"),
    ((30, 0x8a, 8, [0, 1, 0]), "cpu-frequency", "A_PWR_CPU"),
    ((31, 0x8a, 40, [2, 0, 0]), "fan", "A_PWR_FAN"),
    ((32, 0x8a, 48, [3, 0, 0]), "temperature", "A_PWR_TEMP"),
    ((33, 0x8a, 48, [3, 0, 0]), "voltage", "A_PWR_IN"),
    ((34, 0x8b, 32, [4, 0, 0]), "hugepages", "A_HUGE"),
    ((35, 0x8b, 16, [1, 1, 0]), "cpu-weighted-frequency", "A_PWR_FREQ"),
    ((36, 0x8a, 88, [0, 0, 4]), "usb-devices", "A_PWR_USB"),
    ((37, 0x8b, 296, [5, 0, 0]), "filesystems", "A_FS"),
    ((38, 0x8a, 48, [0, 4, 0]), "fchost", "A_NET_FC"),
    ((39, 0x8a, 24, [0, 0, 6]), "softnet", "A_NET_SOFT"),
    ((40, 0x8a, 32, [1, 3, 0]), "psi-cpu", "A_PSI_CPU"),
    ((41, 0x8a, 64, [2, 6, 0]), "psi-io", "A_PSI_IO"),
    ((42, 0x8a, 64, [2, 6, 0]), "psi-mem", "A_PSI_MEM"),
    ((43, 0x8a, 3, [0, 0, 0]), "battery", "A_PWR_BAT"),
];

/// The order of the memory's amounts, by their names in proc(5).
pub(super) const MEMORY: [&str; 17] = [
    "MemFree",
    "Buffers",
    "Cached",
    "MemTotal",
    "SwapFree",
    "SwapTotal",
    "SwapCached",
    "Committed_AS",
    "Active",
    "Inactive",
    "Dirty",
    "AnonPages",
    "Slab",
    "KernelStack",
    "PageTables",
    "VmallocUsed",
    "MemAvailable",
];
/// The places in a line of net/dev of what an interface did, and of what went wrong.
pub(super) const IFACE: [usize; 7] = [1, 9, 0, 8, 6, 15, 7];
pub(super) const EDEV: [usize; 9] = [13, 2, 10, 3, 11, 4, 12, 5, 14];
/// What a battery does, by its number.
pub(super) const STATES: [&str; 5] = ["Unknown", "Charging", "Discharging", "Not charging", "Full"];

/// Our report for a name of the original's, such as A_CPU.
pub fn kind(name: &[u8]) -> Option<&'static str> {
    let of = |(_, _, known): &&(Form, &str, &str)| known.as_bytes() == name;
    FORMS.iter().find(of).map(|(_, kind, _)| *kind)
}

/// The original's name of a report, by ours.
pub fn name(kind: &str) -> &'static str {
    let found = FORMS.iter().find(|(_, known, _)| *known == kind);
    found.map_or("unknown", |(.., name)| name)
}

/// Our reports that a report of a file is for. The swap space is in that of the memory.
fn shown(kind: &'static str) -> &'static [&'static str] {
    match FORMS.iter().find(|(_, known, _)| *known == kind) {
        Some((_, "memory", _)) => &["memory", "swap"],
        Some((_, known, _)) => std::slice::from_ref(known),
        None => &[],
    }
}
/// A report of a file.
pub(super) struct Listed {
    pub form: Form,
    /// How many items it has, and of how many parts each is.
    pub count: [u32; 2],
    /// Whether each record says how many items it has.
    pub counted: bool,
}
impl Listed {
    /// The form of now for these items. Another version may have fewer or more fields of
    /// each kind.
    fn form(&self) -> Option<&'static (Form, &'static str, &'static str)> {
        let (id, magic, size, _) = self.form;
        let mut known = FORMS.iter();
        let known = known.find(|((of, form, ..), ..)| (*of, *form) == (id, magic))?;
        // An item has room for its fields.
        let [a, b, c] = self.form.3.map(u64::from);
        let whole = size > 0 && 8 * (a + b) + 4 * c <= size.into();
        whole.then_some(known)
    }
    pub fn known(&self) -> Option<&'static str> {
        self.form().map(|(_, kind, _)| *kind)
    }
    /// Whether items have just the form of now.
    pub fn same(&self) -> bool {
        self.form().is_some_and(|(form, ..)| *form == self.form)
    }
    /// Items as they are now: the fields that both have, zeros for others, and the text.
    fn renew(&self, data: Vec<u8>, now: &Form) -> Vec<u8> {
        if self.form == *now {
            return data;
        }
        let ends = |[a, b, c]: [u32; 3]| [0, 8 * a, 8 * (a + b), 8 * (a + b) + 4 * c, u32::MAX];
        let (from, to) = (ends(self.form.3), ends(now.3));
        let mut out = Vec::new();
        for old in data.chunks_exact(self.form.2 as usize) {
            let start = out.len();
            out.resize(start + now.2 as usize, 0);
            let item = &mut out[start..];
            for (from, to) in from.windows(2).zip(to.windows(2)) {
                let part = |ends: &[u32], len: usize| {
                    let [start, end] = [ends[0], ends[1]].map(|n| len.min(n as usize));
                    start..end
                };
                let (from, to) = (&old[part(from, old.len())], part(to, item.len()));
                let len = from.len().min(to.len());
                item[to][..len].copy_from_slice(&from[..len]);
            }
        }
        out
    }
}
/// A version such as 12.7.5.
pub(super) fn numbers([major, minor, patch, more]: [u8; 4]) -> String {
    let more = match more {
        0 => String::new(),
        n => format!(".{n}"),
    };
    format!("{major}.{minor}.{patch}{more}")
}
/// A record of a file as it is there.
pub(super) struct Raw {
    /// Since the system began, and what sort of record it is.
    hundredths: u64,
    time: u64,
    kind: u8,
    /// The items of each report, with how many there are.
    reports: Vec<(u32, Vec<u8>)>,
    /// The processors that a restart has, and the text of a comment.
    cpus: u32,
    comment: Vec<u8>,
}
/// A file, after its start.
pub(super) struct Reader {
    /// Such as 20261231.
    pub date: String,
    /// The time of the start of the file.
    time: u64,
    version: [u8; 4],
    /// The program that brought the file into this form, where another did.
    converted: u32,
    /// How many bytes the head of a record has after its times. The first files of this form
    /// had 11, which are now 12.
    tail: u32,
    /// The ticks of the processors' clocks in a second.
    hertz: u64,
    reports: Vec<Listed>,
    /// The kernel, the host, the release, and the machine.
    system: Vec<u8>,
    zone: Vec<u8>,
    /// The processors, among them those that are off line.
    cpus: u32,
    /// How many seconds local time was ahead of UTC at the last record.
    ahead: i64,
    /// The names of the disks by their numbers.
    disks: BTreeMap<[u32; 2], Vec<u8>>,
}
pub(super) fn text(bytes: &[u8]) -> &[u8] {
    bytes.split(|&b| b == 0).next().unwrap_or_default()
}
pub(super) fn u32_at(bytes: &[u8], at: usize) -> u32 {
    let part = bytes.get(at..at + 4).and_then(|part| part.try_into().ok());
    part.map_or(0, u32::from_le_bytes)
}
pub(super) fn u64_at(bytes: &[u8], at: usize) -> u64 {
    let part = bytes.get(at..at + 8).and_then(|part| part.try_into().ok());
    part.map_or(0, u64::from_le_bytes)
}
pub(super) fn read(r: &mut impl Read, n: usize) -> Result<Vec<u8>> {
    if n > LIMIT {
        return Err(invalid());
    }
    let mut bytes = Vec::new();
    r.take(n as u64).read_to_end(&mut bytes)?;
    match bytes.len() == n {
        true => Ok(bytes),
        false => Err(io::ErrorKind::UnexpectedEof.into()),
    }
}
/// Whether a file that begins with these bytes is one of sysstat, from any machine.
pub(super) fn begins(start: &[u8]) -> bool {
    let swapped = [MAGIC[1], MAGIC[0]];
    start.starts_with(&MAGIC) || start.starts_with(&swapped)
}
impl Reader {
    /// Reads the start of a file. One that this program cannot read says why.
    pub fn new(r: &mut impl Read) -> Result<Self> {
        let other = |why: &str| io::Error::other(format!("a data file of sysstat {why}"));
        let head = read(r, 76)?;
        if head[..2] != MAGIC {
            return Err(other("from a machine with another order of bytes"));
        }
        if head[2..4] != FORMAT.to_le_bytes() {
            return Err(other("in the form of another version"));
        }
        let size = u32_at(&head, 8) as usize;
        let start = read(r, size)?;
        // How many fields of each kind there are, in the start and in the head of a record.
        let forms = [16, 20, 24].map(|at| u32_at(&head, at));
        let counts: [u32; 9] = array::from_fn(|n| u32_at(&start, 28 + 4 * n));
        let tail = forms[2];
        // The date and the names follow, one field earlier in the first files of this form.
        let after = if tail == 11 { 60 } else { 64 };
        let known = [counts[..5] == [0, 0, 9, 2, 0], counts[6..8] == [36, 24]];
        let more = tail == 12 && counts[8] != 0;
        if size < 328
            || forms[..2] != [1, 1]
            || !matches!(tail, 11 | 12)
            || known != [true; 2]
            || more
        {
            return Err(other("in a form that is not known"));
        }
        if start[after + 2] != 8 {
            return Err(other("from a machine of 32 bits"));
        }
        let number = u32_at(&start, 20) as usize;
        let table = read(r, number.min(LIMIT) * 36)?;
        let reports = table.chunks_exact(36).map(|line| {
            let at = |n: usize| u32_at(line, 4 * n);
            Listed {
                form: (at(0), at(1), at(5), [at(6), at(7), at(8)]),
                count: [at(2), at(3)],
                counted: at(4) != 0,
            }
        });
        let zone = after + 3 + 4 * 65;
        let names: Vec<_> = start[after + 3..zone].chunks(65).map(text).collect();
        let time = u64_at(&start, 0);
        export::at(time, "%T")?;
        // The date of the start is a local one, so a time of day with it says how far ahead
        // of UTC the clock was. The first record gives that time.
        let (day, month) = (start[after], start[after + 1]);
        let year = i64::from(u32_at(&start, 24)) + 1900;
        let date = days(year, i64::from(month) + 1, day.into());
        Ok(Self {
            date: format!("{year:04}{:02}{day:02}", u16::from(month) + 1),
            time,
            version: array::from_fn(|n| head[4 + n]),
            converted: u32_at(&head, 12),
            tail,
            hertz: u64_at(&start, 8),
            reports: reports.collect(),
            system: names.join(&0),
            zone: text(&start[zone..size.min(zone + 8)]).to_vec(),
            cpus: u32_at(&start, 16),
            // Of the middle of that day, until a record gives the time of day.
            ahead: (date * 86400 + 43199).saturating_sub_unsigned(time),
            disks: BTreeMap::new(),
        })
    }
    /// The reports of the file, if a record of now can follow.
    pub fn reports(self) -> Option<Vec<Listed>> {
        (self.tail == 12).then_some(self.reports)
    }
    /// How long a sample is that has as many items as the start of the file says.
    pub fn size(&self) -> u64 {
        let size = |report: &Listed| {
            let [items, parts] = report.count.map(u64::from);
            let size = items.saturating_mul(parts);
            size.saturating_mul(report.form.2.into()).saturating_add(4)
        };
        let all = self.reports.iter().map(size).fold(24, u64::saturating_add);
        all.min(LIMIT as u64)
    }
    /// What sadf -H says of a file, before and after its host and its time.
    pub fn about(&self, path: &Path) -> [String; 2] {
        let genuine = if self.converted == 0 { "yes" } else { "no" };
        let start = format!(
            "{}Genuine sa datafile: {genuine} ({:x})\n",
            created(path, FORMAT, self.version),
            self.converted
        );
        let mut end = format!(
            "File composition: (1,1,{}),(0,0,9),(2,0,{})
Size of a long int: 8
HZ = {}
Number of activities in file: {}
Extra structures available: N
List of activities:
",
            self.tail,
            self.tail - 11,
            self.hertz,
            self.reports.len()
        );
        for report in &self.reports {
            let (id, magic, _, [a, b, c]) = report.form;
            let mut same = FORMS.iter().filter(|(form, ..)| form.0 == id);
            let name = same.next().map_or("unknown", |(.., name)| name);
            let many = if report.counted { 'Y' } else { 'N' };
            let [items, parts] = report.count;
            let parts = match parts {
                1 => String::new(),
                n => format!("x{n}"),
            };
            let line = format!("{id:02}: [{magic:02x}] {name:<20} {many}:{items:>4}{parts}");
            let form = match FORMS
                .iter()
                .any(|(form, ..)| (form.0, form.1) == (id, magic))
            {
                true => "",
                false => " \t[Unknown format]",
            };
            let _ = writeln!(end, "{line}\t({a},{b},{c}){form}");
        }
        [start, end]
    }
    /// A record with the time and the system of the start of the file.
    pub fn start(&self) -> Record {
        let mut rec = Record::new(self.time);
        let cpus = self.cpus.saturating_sub(1);
        rec.is_from(&self.system, self.ahead, &self.zone, cpus);
        rec
    }
    /// Whether the samples have a report, by its name among ours.
    pub fn has(&self, kind: &str) -> bool {
        let mut known = self.reports.iter().filter_map(Listed::known);
        known.any(|known| shown(known).contains(&kind))
    }
    /// How many items of a report the file began with.
    pub fn count(&self, kind: &str) -> Option<usize> {
        let mut found = self.reports.iter();
        let found = found.find(|report| report.known() == Some(kind))?;
        Some(found.count[0] as usize)
    }
    /// The reports that the file has in a form that is not known here.
    pub fn unknown(&self) -> impl Iterator<Item = &'static &'static str> + '_ {
        let unknown = self
            .reports
            .iter()
            .filter(|report| report.known().is_none());
        let unknown = unknown.filter_map(|report| {
            let mut same = FORMS.iter().filter(|(form, ..)| form.0 == report.form.0);
            same.next().map(|(_, kind, _)| shown(kind))
        });
        unknown.flatten()
    }
    /// The next record, if it is one that a report can show.
    pub fn next(&mut self, r: &mut impl Read) -> Result<Option<Raw>> {
        let mut head = vec![0; 24];
        if r.read(&mut head[..1])? == 0 {
            return Ok(None);
        }
        r.read_exact(&mut head[1..])?;
        let [hundredths, time] = [0, 8].map(|at| u64_at(&head, at));
        // What sort of record it is, and the time of day.
        let kind = if self.tail == 11 { 16 } else { 20 };
        let clock = head[kind + 1..kind + 4]
            .iter()
            .fold(0, |sum, &n| sum * 60 + i64::from(n));
        // The clock says the time of day, and the last record about how far ahead it was.
        let ahead = clock - (time % 86400) as i64;
        let turns = (self.ahead - ahead + 43200).div_euclid(86400);
        self.ahead = ahead + turns * 86400;
        // No file that the original writes here has more after its records.
        if self.tail == 12 && u32_at(&head, 16) != 0 || self.ahead.abs() > 86400 {
            return Err(invalid());
        }
        let mut raw = Raw {
            hundredths,
            time,
            kind: head[kind],
            reports: vec![],
            cpus: self.cpus,
            comment: vec![],
        };
        match raw.kind {
            1 => {
                for report in &self.reports {
                    let [mut items, parts] = report.count;
                    if report.counted {
                        items = u32_at(&read(r, 4)?, 0);
                    }
                    let size = report.form.2 as usize;
                    let all = (items as usize).checked_mul(parts as usize);
                    let all = all.and_then(|all| all.checked_mul(size));
                    let data = read(r, all.ok_or_else(invalid)?)?;
                    if let Some((form, ..)) = report.form() {
                        let all = (items as usize).saturating_mul(parts as usize);
                        if all > LIMIT / form.2 as usize {
                            return Err(invalid());
                        }
                    }
                    raw.reports.push((items, data));
                }
            }
            2 => raw.cpus = u32_at(&read(r, 4)?, 0),
            4 => raw.comment = text(&read(r, 64)?).to_vec(),
            _ => return Err(invalid()),
        }
        // A record has a time that a clock can show, and a sample one since the start.
        export::at(time, "%T")?;
        if raw.kind == 1 && hundredths == 0 {
            return Err(invalid());
        }
        Ok(Some(raw))
    }
    pub fn read(&mut self, r: &mut impl Read) -> Result<Option<Record>> {
        let Some(raw) = self.next(r)? else {
            return Ok(None);
        };
        let mut rec = Record::new(raw.time);
        match raw.kind {
            1 => {
                let mut fields = Fields::default();
                for (report, (_, data)) in self.reports.iter().zip(raw.reports) {
                    let parts = report.count[1];
                    if let Some((form, kind, _)) = report.form() {
                        let size = form.2 as usize;
                        let data = report.renew(data, form);
                        let items = data.chunks_exact(size).map(|data| Item {
                            data,
                            wide: 8 * (form.3[0] + form.3[1]) as usize,
                        });
                        fields.report(
                            kind,
                            &items.collect::<Vec<_>>(),
                            parts as usize,
                            &mut self.disks,
                        );
                    }
                }
                rec.fields = fields.finish(raw.hundredths);
            }
            4 => {
                rec.fields.insert(b"comment".to_vec(), raw.comment);
            }
            _ => (),
        }
        // The first is for all of them together.
        let cpus = raw.cpus.saturating_sub(1);
        rec.is_from(&self.system, self.ahead, &self.zone, cpus);
        Ok(Some(rec))
    }
}
/// The first lines of sadf -H, which a file of another form has alone.
pub(super) fn created(path: &Path, form: u16, version: [u8; 4]) -> String {
    let (path, version) = (path.display(), numbers(version));
    format!(
        "System activity data file: {path} ({form:#x})
File created by sar/sadc from sysstat version {version}
"
    )
}
/// The days from 1970 to a date.
pub(super) fn days(year: i64, month: i64, day: i64) -> i64 {
    // Years that begin in March end with the day that some of them have more.
    let year = year - i64::from(month < 3);
    let of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    year * 365 + year.div_euclid(4) - year.div_euclid(100) + year.div_euclid(400) + of_year
        - 719_468
}
/// The name of a disk. The file has only its numbers, and the original looks here for them
/// too, and then in a list of the kernel's fixed numbers.
fn disk(major: u32, minor: u32) -> Vec<u8> {
    let link = source::sys(&root(), &format!("dev/block/{major}:{minor}"));
    if let Some(name) = fs::read_link(link)
        .ok()
        .as_deref()
        .and_then(Path::file_name)
    {
        let name = name.as_bytes().iter();
        return name.map(|&b| if b == b'!' { b'/' } else { b }).collect();
    }
    let lettered = |start: &str, mut n: u32| {
        let mut letters = Vec::new();
        loop {
            letters.insert(0, b'a' + (n % 26) as u8);
            if n < 26 {
                break;
            }
            n = n / 26 - 1;
        }
        let letters = String::from_utf8_lossy(&letters);
        match minor % 16 {
            0 => format!("{start}{letters}"),
            part => format!("{start}{letters}{part}"),
        }
    };
    let name = match major {
        1 => format!("ram{minor}"),
        7 => format!("loop{minor}"),
        9 => format!("md{minor}"),
        43 => format!("nbd{minor}"),
        8 => lettered("sd", minor / 16),
        65..=71 => lettered("sd", (major - 64) * 16 + minor / 16),
        128..=135 => lettered("sd", (major - 120) * 16 + minor / 16),
        202 => lettered("xvd", minor / 16),
        _ => format!("dev{major}-{minor}"),
    };
    name.into_bytes()
}
struct Item<'a> {
    data: &'a [u8],
    /// Where the fields of 4 bytes begin.
    wide: usize,
}
impl Item<'_> {
    /// A field of 8 bytes, of 4 bytes, or of 8 bytes that is not whole.
    fn n(&self, n: usize) -> u64 {
        u64_at(self.data, 8 * n)
    }
    fn u(&self, n: usize) -> u32 {
        u32_at(self.data, self.wide + 4 * n)
    }
    fn f(&self, n: usize) -> f64 {
        f64::from_bits(self.n(n))
    }
    /// The text at a place, where a tab or the end of a line would end a field of ours.
    fn text(&self, at: usize) -> String {
        let text = String::from_utf8_lossy(text(self.data.get(at..).unwrap_or_default()));
        text.replace(['\t', '\n'], " ")
    }
    fn idle(&self) -> bool {
        self.data.iter().all(|&b| b == 0)
    }
}
/// The files of a sample, by the names of the sources.
#[derive(Default)]
struct Fields {
    files: BTreeMap<&'static str, String>,
    /// The processors that are on line. One that is not has nothing but zeros.
    on: BTreeSet<usize>,
    /// The place of each interface, and its counters in the order of net/dev.
    interfaces: BTreeMap<String, (usize, [u64; 16])>,
    /// The names and the values of the lines of net/snmp.
    snmp: BTreeMap<&'static str, [String; 2]>,
}
impl Fields {
    fn add(&mut self, file: &'static str, line: Arguments) {
        // A string takes all that is written to it.
        let _ = writeln!(self.files.entry(file).or_default(), "{line}");
    }
    /// Counters of a protocol, in the order of the columns of their report.
    fn protocol(&mut self, file: &'static str, protocol: &'static str, names: &str, item: &Item) {
        for (n, name) in names.split(' ').enumerate() {
            let value = item.n(n);
            if file == "net/snmp6" {
                self.add(file, format_args!("{protocol}{name} {value}"));
                continue;
            }
            let [names, values] = self.snmp.entry(protocol).or_default();
            let _ = write!(names, " {name}");
            let _ = write!(values, " {value}");
        }
    }
    fn interface(&mut self, name: String, places: &[usize], item: &Item) {
        let next = self.interfaces.len();
        let (_, counters) = self.interfaces.entry(name).or_insert((next, [0; 16]));
        for (n, &place) in places.iter().enumerate() {
            counters[place] = item.n(n);
        }
    }
    fn report(
        &mut self,
        kind: &'static str,
        items: &[Item],
        parts: usize,
        disks: &mut BTreeMap<[u32; 2], Vec<u8>>,
    ) {
        use activity as a;
        // The file exists, even without an item.
        let source = match kind {
            "IFACE" | "net-edev" => "net/dev",
            "intr" => "interrupts",
            "DEV" => "diskstats",
            "serial" => "tty/driver/serial",
            "softnet" => "net/softnet_stat",
            _ => "stat",
        };
        if !items.is_empty() || source != "stat" {
            self.files.entry(source).or_default();
        }
        if kind == "intr" {
            return self.interrupts(items, parts);
        }
        for (place, i) in items.iter().enumerate() {
            let (n, u) = (|at: usize| i.n(at), |at: usize| i.u(at));
            // Items of the processors begin with one for all of them.
            let cpu = (place / parts.max(1)).checked_sub(1);
            let on = cpu.is_none_or(|cpu| self.on.contains(&cpu));
            match kind {
                "CPU" => {
                    let id = cpu.map_or(String::new(), |cpu| cpu.to_string());
                    if cpu.is_some() && i.idle() {
                        continue;
                    }
                    self.on.extend(cpu);
                    let ticks = [0, 1, 2, 3, 4, 6, 7, 5, 8, 9].map(|k| n(k).to_string());
                    self.add("stat", format_args!("cpu{id} {}", ticks.join(" ")));
                }
                "tasks" => self.add("stat", format_args!("ctxt {}\nprocesses {}", n(0), n(1))),
                "swap-pages" => {
                    self.add("vmstat", format_args!("pswpin {}\npswpout {}", n(0), n(1)))
                }
                "paging" => {
                    let names = "pgpgin pgpgout pgfault pgmajfault pgfree pgscan_kswapd pgscan_direct pgsteal_kswapd pgpromote_success pgdemote_kswapd";
                    for (k, name) in names.split(' ').enumerate() {
                        self.add("vmstat", format_args!("{name} {}", n(k)));
                    }
                }
                "io" => {
                    let counts = [0, 1, 2, 5, 3, 4, 6].map(|k| n(k).to_string());
                    self.add("io", format_args!("{}", counts.join(" ")));
                }
                "memory" => {
                    for (k, name) in MEMORY.iter().enumerate() {
                        self.add("meminfo", format_args!("{name}: {} kB", n(k)));
                    }
                }
                "hugepages" => {
                    // The amounts are in kB.
                    let names = ["Free", "Total", "Rsvd", "Surp"];
                    for (k, name) in names.iter().enumerate() {
                        self.add("meminfo", format_args!("HugePages_{name}: {}", n(k)));
                    }
                    self.add("meminfo", format_args!("Hugepagesize: 1 kB"));
                }
                "kernel" => {
                    self.add("sys/fs/file-nr", format_args!("{} 0", n(0)));
                    self.add("sys/fs/inode-state", format_args!("{} 0", n(1)));
                    self.add("sys/fs/dentry-state", format_args!("0 {}", n(2)));
                    self.add("sys/kernel/pty/nr", format_args!("{}", n(3)));
                }
                "queue" => {
                    let load = [0, 1, 2].map(|k| f64::from(u(k)) / 100.);
                    let [one, five, more] = load;
                    let tasks = n(2);
                    self.add(
                        "loadavg",
                        format_args!("{one:.2} {five:.2} {more:.2} 0/{tasks}"),
                    );
                    let [running, blocked] = [0, 1].map(n);
                    self.add(
                        "stat",
                        format_args!("procs_running {running}\nprocs_blocked {blocked}"),
                    );
                }
                "serial" => {
                    let [rx, tx, fe, pe, brk, oe, line] = array::from_fn(u);
                    self.add(
                        source,
                        format_args!("{line}: rx:{rx} tx:{tx} fe:{fe} pe:{pe} brk:{brk} oe:{oe}"),
                    );
                }
                "DEV" => {
                    let numbers = [4, 5].map(u);
                    let name = disks
                        .entry(numbers)
                        .or_insert_with(|| disk(numbers[0], numbers[1]));
                    let name = String::from_utf8_lossy(name).into_owned();
                    // The transfers of all kinds have one count, which stands for those of
                    // reads. The times are for all kinds together in the reports too.
                    let [all, .., read, written, discarded] = array::from_fn::<_, 6, _>(n);
                    let [major, minor] = numbers;
                    let [reads, writes, busy, queue, .., discards] = array::from_fn::<_, 7, _>(u);
                    self.add(source, format_args!("{major} {minor} {name} {all} 0 {read} {reads} 0 0 {written} {writes} 0 {busy} {queue} 0 0 {discarded} {discards}"));
                }
                "IFACE" => {
                    let name = i.text(60);
                    let duplex = ["unknown", "half", "full"];
                    let duplex = duplex[usize::from(i.data[76]).min(3) % 3];
                    self.add("net/speed", format_args!("{name}\t{}\t{duplex}", u(0)));
                    self.interface(name, &IFACE, i);
                }
                "net-edev" => self.interface(i.text(72), &EDEV, i),
                "net-nfs" => {
                    let [calls, again, read, write, access, about] = array::from_fn(u);
                    self.add(
                        "net/rpc/nfs",
                        format_args!(
                            "rpc {calls} {again}\nproc3 0 0 {about} 0 0 {access} 0 {read} {write}"
                        ),
                    );
                }
                "net-nfsd" => {
                    let [calls, bad, packets, udp, tcp, hits, misses, read, write, access, about] =
                        array::from_fn(u);
                    self.add("net/rpc/nfsd", format_args!("rc {hits} {misses}\nnet {packets} {udp} {tcp}\nrpc {calls} {bad}\nproc3 0 0 {about} 0 0 {access} 0 {read} {write}"));
                }
                "net-sock" => {
                    let [all, tcp, waiting, udp, raw, parts] = array::from_fn(u);
                    self.add("net/sockstat", format_args!("sockets: used {all}\nTCP: inuse {tcp} tw {waiting}\nUDP: inuse {udp}\nRAW: inuse {raw}\nFRAG: inuse {parts}"));
                }
                "net-sock6" => {
                    let [tcp, udp, raw, parts] = array::from_fn(u);
                    self.add("net/sockstat6", format_args!("TCP6: inuse {tcp}\nUDP6: inuse {udp}\nRAW6: inuse {raw}\nFRAG6: inuse {parts}"));
                }
                "net-ip" => self.protocol("net/snmp", "Ip", a::IP, i),
                "net-eip" => self.protocol("net/snmp", "Ip", a::IP_ERRORS, i),
                "net-icmp" => self.protocol("net/snmp", "Icmp", a::ICMP, i),
                "net-eicmp" => self.protocol("net/snmp", "Icmp", a::ICMP_ERRORS, i),
                "net-tcp" => self.protocol("net/snmp", "Tcp", a::TCP, i),
                "net-etcp" => self.protocol("net/snmp", "Tcp", a::TCP_ERRORS, i),
                "net-udp" => self.protocol("net/snmp", "Udp", a::UDP, i),
                "net-ip6" => self.protocol("net/snmp6", "Ip6", a::IP6, i),
                "net-eip6" => self.protocol("net/snmp6", "Ip6", a::IP6_ERRORS, i),
                "net-icmp6" => self.protocol("net/snmp6", "Icmp6", a::ICMP6, i),
                "net-eicmp6" => self.protocol("net/snmp6", "Icmp6", a::ICMP6_ERRORS, i),
                "net-udp6" => self.protocol("net/snmp6", "Udp6", a::UDP, i),
                "fchost" => self.add(
                    "fc",
                    format_args!("{}\t{}\t{}\t{}\t{}", i.text(32), n(0), n(1), n(2), n(3)),
                ),
                "softnet" => {
                    let Some(cpu) = cpu.filter(|_| on || !i.idle()) else {
                        continue;
                    };
                    let [all, dropped, squeezed, steered, limited, waiting] = array::from_fn(u);
                    self.add(source, format_args!("{all:x} {dropped:x} {squeezed:x} 0 0 0 0 0 0 {steered:x} {limited:x} {waiting:x} {cpu:x}"));
                }
                "cpu-frequency" => {
                    let Some(cpu) = cpu.filter(|_| on || !i.idle()) else {
                        continue;
                    };
                    self.add(
                        "mhz",
                        format_args!("{cpu}\t{}.{:02}", n(0) / 100, n(0) % 100),
                    );
                }
                "cpu-weighted-frequency" => {
                    let Some(cpu) = cpu.filter(|_| on || !i.idle()) else {
                        continue;
                    };
                    let file = self.files.entry("freq").or_default();
                    if place % parts == 0 {
                        let _ = write!(file, "{cpu}");
                    }
                    if n(1) > 0 {
                        let _ = write!(file, "\t{}\t{}", n(1), n(0));
                    }
                    if place % parts == parts - 1 {
                        file.push('\n');
                    }
                }
                "fan" => {
                    let id = place + 1;
                    self.add(
                        "fan",
                        format_args!("{id}\t{}\t{}\t{}\t0", i.text(16), i.f(0), i.f(1)),
                    );
                }
                "temperature" | "voltage" => {
                    let (file, id) = match kind {
                        "voltage" => ("in", place),
                        _ => ("temp", place + 1),
                    };
                    // The kernel's units are thousandths.
                    let [value, low, high] = [0, 1, 2].map(|k| i.f(k) * 1000.);
                    self.add(
                        file,
                        format_args!("{id}\t{}\t{value}\t{low}\t{high}", i.text(24)),
                    );
                }
                "battery" => {
                    let state = STATES.get(usize::from(i.data[2])).unwrap_or(&STATES[0]);
                    self.add(
                        "battery",
                        format_args!("{}\t{}\t{state}", i.data[0], i.data[1]),
                    );
                }
                "usb-devices" => {
                    let [bus, vendor, product, power] = array::from_fn(u);
                    // The file has the units of USB 2, which are 2 mA.
                    let power = power.saturating_mul(2);
                    self.add(
                        "usb",
                        format_args!(
                            "{bus}\t{vendor:x}\t{product:x}\t{power}\t{}\t{}",
                            i.text(16),
                            i.text(40)
                        ),
                    );
                }
                "filesystems" => {
                    let sizes = [0, 1, 2, 3, 4].map(|k| n(k).to_string()).join("\t");
                    self.add(
                        "filesystems",
                        format_args!("{}\t{}\t{sizes}", i.text(40), i.text(168)),
                    );
                }
                "psi-cpu" | "psi-io" | "psi-mem" => {
                    let file = match kind {
                        "psi-cpu" => "pressure/cpu",
                        "psi-io" => "pressure/io",
                        _ => "pressure/memory",
                    };
                    let totals = if kind == "psi-cpu" { 1 } else { 2 };
                    for (k, name) in ["some", "full"].iter().enumerate().take(totals) {
                        let share = |at: usize| n(totals + 3 * k + at) as f64 / 100.;
                        let [short, middle, long] = [0, 1, 2].map(share);
                        self.add(
                            file,
                            format_args!(
                                "{name} avg10={short} avg60={middle} avg300={long} total={}",
                                n(k)
                            ),
                        );
                    }
                }
                _ => (),
            }
        }
    }
    /// The counts of each processor, `names` for each, after those of all together, which
    /// alone have the names.
    fn interrupts(&mut self, items: &[Item], names: usize) {
        let rows: Vec<_> = items.chunks(names.max(1)).collect();
        let Some((all, cpus)) = rows.split_first() else {
            return;
        };
        // Where the file does not say which are on line, one that counted something was.
        let on: Vec<_> = (0..cpus.len())
            .filter(|cpu| self.on.contains(cpu) || cpus[*cpu].iter().any(|item| !item.idle()))
            .collect();
        let head = on.iter().map(|cpu| format!("CPU{cpu}"));
        let mut table = head.collect::<Vec<_>>().join(" ") + "\n";
        // A file from before 11.7 has them for all processors together, and a sum of its own.
        let whole = cpus.is_empty();
        if whole {
            table = "all\n".into();
        }
        // The first is the sum of the others.
        for (n, item) in all.iter().enumerate().skip(usize::from(!whole)) {
            // Eight bytes, all of which a name can fill.
            let name = item.text(4);
            if name.is_empty() {
                continue;
            }
            let _ = write!(table, "{name}:");
            if whole {
                let _ = write!(table, " {}", item.u(0));
            }
            for &cpu in &on {
                let _ = write!(table, " {}", cpus[cpu].get(n).map_or(0, |item| item.u(0)));
            }
            table.push('\n');
        }
        self.files.insert("interrupts", table);
    }
    fn finish(mut self, hundredths: u64) -> BTreeMap<Vec<u8>, Vec<u8>> {
        let mut interfaces: Vec<_> = std::mem::take(&mut self.interfaces).into_iter().collect();
        interfaces.sort_by_key(|(_, (place, _))| *place);
        for (name, (_, counts)) in interfaces {
            let counts = counts.map(|n| n.to_string()).join(" ");
            self.add("net/dev", format_args!("{name}: {counts}"));
        }
        for (protocol, [names, values]) in std::mem::take(&mut self.snmp) {
            self.add(
                "net/snmp",
                format_args!("{protocol}:{names}\n{protocol}:{values}"),
            );
        }
        self.files.entry("stat").or_default();
        let (seconds, rest) = (hundredths / 100, hundredths % 100);
        self.add("uptime", format_args!("{seconds}.{rest:02}"));
        let files = self.files.into_iter();
        files
            .map(|(name, text)| (name.into(), text.into()))
            .collect()
    }
}
