//! What the kernel says about the processors: proc_cpuinfo(5), and sysfs's
//! `devices/system/cpu` and `devices/system/node` (the kernel's
//! Documentation/ABI/stable/sysfs-devices-system-cpu and -node, and
//! Documentation/admin-guide/cputopology.rst).
//!
//! Breenix and FreeBSD have no sysfs, so there the records of /proc/cpuinfo
//! are all there is, and Breenix on x86-64 adds what CPUID says.
use crate::arm;
use bu_proc::Proc;
use std::{
    collections::BTreeMap,
    ffi::OsString,
    fs,
    io::{self, Read},
    os::unix::ffi::OsStringExt,
    path::{Path, PathBuf},
};

const CPU: &str = "sys/devices/system/cpu";
const NODE: &str = "sys/devices/system/node";

/// The levels at which processors are grouped, from the smallest.
pub const CORE: usize = 0;
pub const SOCKET: usize = 1;
pub const BOOK: usize = 2;
pub const DRAWER: usize = 3;
/// Each level's files under `topology`: the processors in the group, under
/// the newer name first, and the number the hardware gives it.
const LEVELS: [(&[&str], &str); 4] = [
    (&["core_cpus", "thread_siblings"], "core_id"),
    (&["package_cpus", "core_siblings"], "physical_package_id"),
    (&["book_siblings"], "book_id"),
    (&["drawer_siblings"], "drawer_id"),
];

/// A record of /proc/cpuinfo: its keys and values in order.
type Record = Vec<(Vec<u8>, Vec<u8>)>;

fn value<'a>(record: &'a Record, keys: &[&str]) -> Option<&'a [u8]> {
    let named = |key: &[u8]| keys.iter().any(|k| key.eq_ignore_ascii_case(k.as_bytes()));
    record
        .iter()
        .find(|(key, _)| named(key))
        .map(|(_, value)| value.as_slice())
}

/// The processors of one design. A machine can mix several.
#[derive(Clone, Default, Debug)]
pub struct Kind {
    vendor_key: Option<Vec<u8>>,
    pub vendor: Option<Vec<u8>>,
    pub family: Option<Vec<u8>>,
    model_key: Option<Vec<u8>>,
    pub model: Option<Vec<u8>>,
    pub name: Option<Vec<u8>>,
    stepping_key: Option<Vec<u8>>,
    pub stepping: Option<Vec<u8>>,
    pub bogomips: Option<Vec<u8>>,
    pub flags: Option<Vec<u8>>,
    /// The groups at each level that hold its processors.
    pub groups: [Vec<Vec<usize>>; 4],
}

impl Kind {
    fn new(record: &Record) -> Self {
        let get = |keys: &[&str]| value(record, keys).map(<[u8]>::to_vec);
        let common = Self {
            name: get(&["model name"]),
            bogomips: get(&["bogomips"]),
            flags: get(&["flags", "features"]),
            ..Self::default()
        };
        let Some(implementer) = get(&["cpu implementer"]) else {
            let (vendor, model, stepping) =
                (get(&["vendor_id"]), get(&["model"]), get(&["stepping"]));
            return Self {
                vendor_key: vendor.clone(),
                vendor,
                family: get(&["cpu family"]),
                model_key: model.clone(),
                model,
                stepping_key: stepping.clone(),
                stepping,
                ..common
            };
        };
        let (part, variant, revision) = (
            get(&["cpu part"]),
            get(&["cpu variant"]),
            get(&["cpu revision"]),
        );
        let maker = hex(&implementer);
        let known = maker
            .zip(part.as_deref().and_then(hex))
            .and_then(|(maker, part)| arm::part(maker, part));
        // Arm's own designs number a revision rNpM.
        let stepping = match (maker, variant.as_deref().and_then(hex), &revision) {
            (Some(0x41), Some(major), Some(minor)) => {
                Some([format!("r{major}p").as_bytes(), minor].concat())
            }
            _ => variant.clone(),
        };
        Self {
            vendor: Some(
                maker
                    .and_then(arm::vendor)
                    .map_or_else(|| implementer.clone(), |name| name.into()),
            ),
            vendor_key: Some(implementer),
            model_key: part,
            model: revision,
            name: known.map(|name| name.into()).or(common.name.clone()),
            stepping_key: variant,
            stepping,
            ..common
        }
    }

    /// Processors with equal keys are of one kind, and the kinds are listed in
    /// this order.
    fn key(&self) -> [&Option<Vec<u8>>; 4] {
        [
            &self.vendor_key,
            &self.model_key,
            &self.name,
            &self.stepping_key,
        ]
    }

    pub fn has(&self, flag: &str) -> bool {
        self.flags
            .iter()
            .flat_map(|f| f.split(|&b| b == b' '))
            .any(|word| word == flag.as_bytes())
    }
}

#[derive(Clone, Default, Debug)]
pub struct Cpu {
    pub id: usize,
    pub online: bool,
    /// Which of the machine's kinds it is.
    pub kind: usize,
    /// The number the hardware gives its group at each level.
    pub physical: [Option<i64>; 4],
    pub bogomips: Option<Vec<u8>>,
    pub mhz: Option<f32>,
    /// The frequency now and its limits, where the kernel scales it.
    pub scaling: Option<f32>,
    pub most: Option<f32>,
    pub least: Option<f32>,
    pub polarization: Option<Vec<u8>>,
    pub address: Option<Vec<u8>>,
    pub configured: Option<bool>,
}

#[derive(Clone, Default, Debug, PartialEq)]
pub struct Cache {
    /// `L1d`, `L1i`, `L2`, and so on.
    pub name: String,
    pub id: usize,
    pub level: usize,
    pub kind: Vec<u8>,
    pub size: u64,
    pub ways: Option<u64>,
    pub sets: Option<u64>,
    pub line: Option<u64>,
    pub partitions: Option<u64>,
    pub allocation: Option<Vec<u8>>,
    pub write: Option<Vec<u8>>,
    pub shared: Vec<usize>,
}

#[derive(Default, Debug)]
pub struct Machine {
    pub cpus: Vec<Cpu>,
    pub kinds: Vec<Kind>,
    pub caches: Vec<Cache>,
    pub nodes: Vec<(usize, Vec<usize>)>,
    pub vulnerabilities: Vec<(String, Vec<u8>)>,
    pub addresses: Option<Vec<u8>>,
    pub boost: Option<bool>,
    /// The running system does not say which socket a processor is in.
    pub unplaced: bool,
}

impl Machine {
    pub fn read(root: &Path) -> Result<Self, OsString> {
        let proc = Proc::new(root);
        let info = proc.read("cpuinfo").map(|data| records(&data));
        let failed = |path: PathBuf, e: &io::Error| {
            let mut text = b"failed to determine number of CPUs: ".to_vec();
            text.extend(path.as_os_str().as_encoded_bytes());
            text.extend(b": ");
            text.extend(bu_diag::file_error(e).as_bytes());
            OsString::from_vec(text)
        };
        match Dir(root.join(CPU)).list("possible") {
            Some(possible) => Ok(Self::sysfs(root, possible, info.unwrap_or_default())),
            None => Self::plain(
                info.map_err(|e| failed(root.join("proc/cpuinfo"), &e))?,
                proc.native(),
            ),
        }
    }

    /// The kinds the records describe, and each processor's own part of them.
    fn kinds(&mut self, records: &[(usize, Record)]) {
        let kinds: Vec<Kind> = records
            .iter()
            .map(|(_, record)| Kind::new(record))
            .collect();
        for kind in &kinds {
            if !self.kinds.iter().any(|k| k.key() == kind.key()) {
                self.kinds.push(kind.clone());
            }
        }
        self.kinds.sort_by(|a, b| a.key().cmp(&b.key()));
        if self.kinds.is_empty() {
            self.kinds.push(Kind::default());
        }
        for ((id, record), kind) in records.iter().zip(kinds) {
            if let Some(cpu) = self.cpus.iter_mut().find(|cpu| cpu.id == *id) {
                cpu.kind = self
                    .kinds
                    .iter()
                    .position(|k| k.key() == kind.key())
                    .unwrap_or(0);
                cpu.bogomips = kind.bogomips;
                cpu.mhz = value(record, &["cpu mhz"]).and_then(float);
            }
        }
        for cpu in &mut self.cpus {
            // One that is off has no record.
            cpu.bogomips = cpu
                .bogomips
                .take()
                .or_else(|| self.kinds[cpu.kind].bogomips.clone());
        }
        self.addresses = records
            .iter()
            .find_map(|(_, r)| value(r, &["address sizes"]))
            .map(<[u8]>::to_vec);
    }

    fn sysfs(root: &Path, possible: Vec<usize>, records: Vec<(usize, Record)>) -> Self {
        let top = Dir(root.join(CPU));
        let present = top.list("present").unwrap_or(possible);
        let online = top.list("online").unwrap_or_else(|| present.clone());
        let cpu = |&id| Cpu {
            id,
            online: online.contains(&id),
            ..Cpu::default()
        };
        let mut machine = Self {
            cpus: present.iter().map(cpu).collect(),
            boost: top.number("cpufreq/boost").map(|n| n != 0),
            ..Self::default()
        };
        machine.kinds(&records);
        let mut caches: BTreeMap<String, Vec<Cache>> = BTreeMap::new();
        // The machines with the last two levels are those that give a processor a
        // polarization, too, and what one processor has not, no other has.
        let first = top.cpu(present.first().copied().unwrap_or(0));
        let special = first.0.join("polarization").exists();
        let levels = if special {
            &LEVELS[..]
        } else {
            &LEVELS[..BOOK]
        };
        for cpu in &mut machine.cpus {
            let dir = top.cpu(cpu.id);
            for (level, (masks, id)) in levels.iter().enumerate() {
                cpu.physical[level] = dir.number(&format!("topology/{id}")).filter(|&id| id >= 0);
                let group = masks
                    .iter()
                    .find_map(|name| dir.mask(&format!("topology/{name}")));
                let groups = &mut machine.kinds[cpu.kind].groups[level];
                if let Some(group) = group.filter(|group| cpu.online && !groups.contains(group)) {
                    groups.push(group);
                }
            }
            // A float has room for seven digits, and the last ones show.
            let mhz = |name: &str| {
                dir.number(&format!("cpufreq/{name}"))
                    .map(|khz| khz as f32 / 1000.0)
            };
            cpu.scaling = mhz("scaling_cur_freq");
            cpu.most = mhz("cpuinfo_max_freq");
            cpu.least = mhz("cpuinfo_min_freq");
            cpu.mhz = cpu.scaling.or(cpu.mhz);
            if special {
                cpu.polarization = dir.text("polarization");
                cpu.address = dir.text("address");
                cpu.configured = dir.number("configure").map(|n| n != 0);
            }
            for index in 0.. {
                let dir = Dir(dir.0.join(format!("cache/index{index}")));
                let Some((name, cache)) = dir.cache(&caches) else {
                    break;
                };
                let same = caches.entry(name).or_default();
                if let Some(cache) = cache {
                    let id = dir
                        .number("id")
                        .and_then(|id| usize::try_from(id).ok())
                        .unwrap_or(same.len());
                    same.push(Cache { id, ..cache });
                }
            }
        }
        if machine
            .kinds
            .iter()
            .all(|kind| kind.groups[CORE].is_empty())
        {
            machine.group(&records, true);
        }
        machine.caches = caches.into_values().flatten().collect();
        let nodes = Dir(root.join(NODE));
        for name in nodes.names(".") {
            if let Some(id) = name.strip_prefix("node").and_then(|id| id.parse().ok()) {
                if let Some(cpus) = nodes.mask(&format!("{name}/cpumap")) {
                    machine.nodes.push((id, cpus));
                }
            }
        }
        machine.nodes.sort();
        let mut names = top.names("vulnerabilities");
        names.sort();
        for name in names {
            if let Some(text) = top.text(&format!("vulnerabilities/{name}")) {
                machine.vulnerabilities.push((name, text));
            }
        }
        machine
    }

    /// A machine whose only source is the records of /proc/cpuinfo.
    fn plain(records: Vec<(usize, Record)>, native: bool) -> Result<Self, OsString> {
        if records.is_empty() {
            return Err("no CPUs found".into());
        }
        let cpu = |&(id, _): &(usize, Record)| Cpu {
            id,
            online: true,
            ..Cpu::default()
        };
        let mut machine = Self {
            cpus: records.iter().map(cpu).collect(),
            ..Self::default()
        };
        machine.kinds(&records);
        machine.group(&records, native);
        Ok(machine)
    }

    /// Put each processor in the core and the socket its record names. One
    /// without a core has its own. A native record without a `physical id`
    /// leaves the socket unknown. A file without one is from a machine with a
    /// single socket or an Arm kernel, and counts as one.
    fn group(&mut self, records: &[(usize, Record)], native: bool) {
        for (id, record) in records {
            let number =
                |key| value(record, &[key]).and_then(|v| std::str::from_utf8(v).ok()?.parse().ok());
            let socket = number("physical id");
            self.unplaced |= native && socket.is_none();
            let core = number("core id").unwrap_or(*id as i64);
            self.place(*id, core, socket.unwrap_or(0));
        }
        self.regroup();
    }

    /// The processors that can run a thread.
    #[cfg_attr(
        not(all(target_arch = "x86_64", target_os = "breenix")),
        allow(dead_code)
    )]
    pub fn online(&self) -> Vec<usize> {
        self.cpus
            .iter()
            .filter(|cpu| cpu.online)
            .map(|cpu| cpu.id)
            .collect()
    }

    /// Say which core of which socket a processor is in.
    pub fn place(&mut self, id: usize, core: i64, socket: i64) {
        if let Some(cpu) = self.cpus.iter_mut().find(|cpu| cpu.id == id) {
            cpu.physical[CORE] = Some(core);
            cpu.physical[SOCKET] = Some(socket);
        }
    }

    /// Group the processors by the cores and sockets they were placed in.
    pub fn regroup(&mut self) {
        for (k, kind) in self.kinds.iter_mut().enumerate() {
            type Keyed = ([Option<i64>; 2], Vec<usize>);
            let mut groups: [Vec<Keyed>; 2] = Default::default();
            for cpu in self.cpus.iter().filter(|cpu| cpu.kind == k && cpu.online) {
                let [core, socket, ..] = cpu.physical;
                for (level, key) in [[core, socket], [None, socket]].into_iter().enumerate() {
                    match groups[level].iter_mut().find(|(k, _)| *k == key) {
                        Some((_, cpus)) => cpus.push(cpu.id),
                        None => groups[level].push((key, vec![cpu.id])),
                    }
                }
            }
            let [cores, sockets] =
                groups.map(|level| level.into_iter().map(|(_, cpus)| cpus).collect());
            kind.groups = [cores, sockets, vec![], vec![]];
        }
    }

    /// The place of a processor's group at `level` among those of its kind.
    pub fn logical(&self, cpu: &Cpu, level: usize) -> Option<usize> {
        self.kinds[cpu.kind].groups[level]
            .iter()
            .position(|group| group.contains(&cpu.id))
    }

    /// Each cache's name once, in order.
    pub fn cache_names(&self) -> Vec<&str> {
        let mut names: Vec<&str> = self
            .caches
            .iter()
            .map(|cache| cache.name.as_str())
            .collect();
        names.dedup();
        names
    }
}

/// The records of /proc/cpuinfo by processor. Some Arm kernels give what is
/// the same for all of them once, at the end.
fn records(data: &[u8]) -> Vec<(usize, Record)> {
    let mut records: Vec<(usize, Record)> = Vec::new();
    let mut shared: Record = Vec::new();
    let mut inside = false;
    for line in data.split(|&b| b == b'\n') {
        let Some(colon) = line.iter().position(|&b| b == b':') else {
            inside &= !line.trim_ascii().is_empty();
            continue;
        };
        let (key, value) = (
            line[..colon].trim_ascii().to_vec(),
            line[colon + 1..].trim_ascii().to_vec(),
        );
        if key == b"processor" {
            if let Some(id) = std::str::from_utf8(&value)
                .ok()
                .and_then(|v| v.parse().ok())
            {
                records.push((id, Vec::new()));
                inside = true;
                continue;
            }
        }
        match records.last_mut().filter(|_| inside) {
            Some((_, record)) => record.push((key, value)),
            None => shared.push((key, value)),
        }
    }
    shared.retain(|(key, _)| key == b"Features" || key.starts_with(b"CPU "));
    for (_, record) in &mut records {
        record.extend(shared.iter().cloned());
    }
    records
}

fn hex(text: &[u8]) -> Option<u32> {
    u32::from_str_radix(std::str::from_utf8(text).ok()?.strip_prefix("0x")?, 16).ok()
}

fn float(text: &[u8]) -> Option<f32> {
    std::str::from_utf8(text).ok()?.parse().ok()
}

/// A directory of small text files.
struct Dir(PathBuf);

impl Dir {
    fn cpu(&self, id: usize) -> Dir {
        Dir(self.0.join(format!("cpu{id}")))
    }

    fn text(&self, name: &str) -> Option<Vec<u8>> {
        let mut file = fs::File::open(self.0.join(name)).ok()?;
        // The kernel gives a file of up to a page whole. There are thousands of them
        // on a large machine, so nothing more is asked about each.
        let mut page = [0; 4096];
        let length = file.read(&mut page).ok()?;
        let mut text = page[..length].to_vec();
        if length == page.len() {
            file.read_to_end(&mut text).ok()?;
        }
        Some(text.trim_ascii().to_vec()).filter(|text| !text.is_empty())
    }

    fn number(&self, name: &str) -> Option<i64> {
        std::str::from_utf8(&self.text(name)?).ok()?.parse().ok()
    }

    /// A list such as `0-3,7`.
    fn list(&self, name: &str) -> Option<Vec<usize>> {
        let mut ids = Vec::new();
        for range in std::str::from_utf8(&self.text(name)?).ok()?.split(',') {
            let (first, last) = range.split_once('-').unwrap_or((range, range));
            let (first, last): (usize, usize) = (first.parse().ok()?, last.parse().ok()?);
            // The kernel can be built for at most 8192 processors.
            if last >= 1 << 16 {
                return None;
            }
            ids.extend(first..=last);
        }
        Some(ids)
    }

    /// A mask in hexadecimal, in words of 32 bits, the highest first.
    fn mask(&self, name: &str) -> Option<Vec<usize>> {
        let digits: Vec<u8> = self
            .text(name)?
            .into_iter()
            .filter(|&b| b != b',')
            .collect();
        let mut ids = Vec::new();
        for (place, &digit) in digits.iter().rev().enumerate() {
            let bits = (digit as char).to_digit(16)?;
            ids.extend(
                (0..4)
                    .filter(|bit| bits >> bit & 1 != 0)
                    .map(|bit| place * 4 + bit),
            );
        }
        Some(ids)
    }

    fn names(&self, dir: &str) -> Vec<String> {
        let entries = fs::read_dir(self.0.join(dir))
            .into_iter()
            .flatten()
            .flatten();
        entries
            .filter_map(|entry| entry.file_name().into_string().ok())
            .collect()
    }

    /// A cache, or its name alone when it is among those that are KNOWN.
    fn cache(&self, known: &BTreeMap<String, Vec<Cache>>) -> Option<(String, Option<Cache>)> {
        let kind = self.text("type")?;
        let level = usize::try_from(self.number("level")?).ok()?;
        let count = |name| self.number(name).and_then(|n| u64::try_from(n).ok());
        let suffix = match kind.as_slice() {
            b"Data" => "d",
            b"Instruction" => "i",
            _ => "",
        };
        let name = format!("L{level}{suffix}");
        let shared = self.mask("shared_cpu_map").unwrap_or_default();
        let same = known.get(&name).into_iter().flatten();
        if same.into_iter().any(|c| c.shared == shared) {
            return Some((name, None));
        }
        let cache = Cache {
            name: name.clone(),
            id: 0,
            level,
            size: self.text("size").and_then(|text| size(&text)).unwrap_or(0),
            ways: count("ways_of_associativity"),
            sets: count("number_of_sets"),
            line: count("coherency_line_size"),
            partitions: count("physical_line_partition"),
            allocation: self.text("allocation_policy"),
            write: self.text("write_policy"),
            shared,
            kind,
        };
        Some((name, Some(cache)))
    }
}

/// A size such as `32K`.
fn size(text: &[u8]) -> Option<u64> {
    let text = std::str::from_utf8(text).ok()?;
    let digits = text.trim_end_matches(['K', 'M', 'G']);
    let shift = match &text[digits.len()..] {
        "" => 0,
        "K" => 10,
        "M" => 20,
        "G" => 30,
        _ => return None,
    };
    digits.parse::<u64>().ok()?.checked_mul(1 << shift)
}

#[cfg(test)]
impl Machine {
    pub fn from_cpuinfo(data: &[u8], native: bool) -> Self {
        Self::plain(records(data), native).unwrap()
    }
}
