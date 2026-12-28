//! What the header shows of the system. Only the files of the meters in it are read.
use crate::settings::{follow, is_roots};
use bu_proc::Proc;
use std::{
    collections::BTreeMap,
    fs,
    io::{self, Read},
    os::unix::{fs::MetadataExt, process::CommandExt},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::mpsc,
    time::Duration,
};

/// Shares of the time of one processor since the last refresh, in percent.
#[derive(Clone, Copy, Default, Debug)]
pub struct Cpu {
    pub online: bool,
    pub nice: f64,
    pub user: f64,
    pub system: f64,
    pub irq: f64,
    pub soft_irq: f64,
    pub steal: f64,
    pub guest: f64,
    pub wait: f64,
    /// In MHz, and in degrees Celsius.
    pub frequency: Option<f64>,
    pub temperature: Option<f64>,
}

/// In KiB.
#[derive(Clone, Copy, Default, Debug)]
pub struct Memory {
    pub total: u64,
    pub used: u64,
    pub shared: u64,
    pub compressed: u64,
    pub buffers: u64,
    pub cache: u64,
    pub available: u64,
    pub swap: u64,
    pub swap_used: u64,
    pub swap_cache: u64,
    /// What a compressed part of the memory holds in place of swap.
    pub swap_front: u64,
}

#[derive(Clone, Default, Debug)]
pub struct Arc {
    pub max: u64,
    pub min: u64,
    pub size: u64,
    /// Used often, used lately, anonymous, headers, and the rest.
    pub parts: [u64; 5],
    pub compressed: Option<(u64, u64)>,
}

/// Bytes read and written in a second, and how many percent of it each of the disks was busy,
/// added up.
#[derive(Clone, Copy, Debug)]
pub struct Disks {
    pub read: f64,
    pub written: f64,
    pub busy: f64,
    pub count: usize,
}
/// Bytes and packets, received and sent in a second.
pub type Network = [f64; 4];

#[derive(Clone, Default, Debug)]
pub struct Units {
    pub state: String,
    pub failed: Option<u32>,
    pub units: Option<u32>,
    pub jobs: Option<u32>,
    pub installed: Option<u32>,
}

/// The files that the meters in the header are made from.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Source {
    Load,
    Uptime,
    Frequency,
    Temperature,
    Pressure,
    Disks,
    Network,
    Arc,
    Zram,
    HugePages,
    Files,
    Battery,
    Units,
    UserUnits,
}

#[derive(Default)]
pub struct System {
    /// All of them together, and then each.
    pub cpus: Vec<Cpu>,
    ticks: Vec<Option<[u64; 10]>>,
    /// Ticks that one processor had since the last refresh.
    pub elapsed: f64,
    /// Threads that run or wait for a processor, where the kernel counts them.
    running: Option<usize>,
    pub boot: i64,
    pub memory: Memory,
    pub load: [f64; 3],
    pub uptime: Option<f64>,
    /// Lines of proc(5) pressure/, by the name of the file and the first word.
    pub pressure: BTreeMap<String, [f64; 3]>,
    pub disks: Option<Disks>,
    disk_totals: Option<([u64; 3], f64)>,
    pub network: Option<Network>,
    network_totals: Option<([u64; 4], f64)>,
    pub arc: Option<Arc>,
    /// The size of all zram disks, and what they use for what they hold, in bytes.
    pub zram: [u64; 3],
    /// Size of a page, pages in all, and those in use.
    pub huge_pages: Vec<[u64; 3]>,
    /// Open files, the most there can be, and what a full bar stands for.
    pub files: Option<(u64, u64, u64)>,
    /// The charge in percent, and whether it is on the mains.
    pub battery: Option<(f64, Option<bool>)>,
    pub units: [Units; 2],
}

fn numbers(text: &[u8]) -> Vec<u64> {
    String::from_utf8_lossy(text)
        .split_whitespace()
        .map(|w| w.parse().unwrap_or(0))
        .collect()
}
fn number(path: impl AsRef<Path>) -> Option<u64> {
    fs::read_to_string(path).ok()?.trim().parse().ok()
}
fn names(folder: impl AsRef<Path>) -> Vec<String> {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    let mut names: Vec<_> = entries
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort_unstable();
    names
}
/// A folder of sysfs(5), which is beside proc.
fn sys(proc: &Proc, folder: &str) -> PathBuf {
    proc.procfs().with_file_name("sys").join(folder)
}
const PROCESSORS: &str = "devices/system/cpu";
/// Seconds that a rate is measured over at least.
const SHORTEST: f64 = 0.5;

impl System {
    pub fn processors(&self) -> usize {
        self.cpus.len().saturating_sub(1).max(1)
    }
    /// How many threads run now: never more than there are processors for them.
    pub fn running(&self, counted: usize) -> usize {
        let online = self.cpus.iter().skip(1).filter(|c| c.online).count();
        self.running.unwrap_or(counted).min(online.max(1))
    }

    /// `now` is in seconds on a clock that only goes on.
    pub fn read(&mut self, proc: &Proc, sources: &[Source], now: f64) {
        self.read_processors(proc);
        self.read_memory(proc);
        for source in sources {
            match source {
                Source::Load => {
                    if let Ok(load) = proc.loadavg() {
                        self.load = load.averages;
                    }
                }
                Source::Uptime => {
                    let text = proc.read("uptime").unwrap_or_default();
                    let text = String::from_utf8_lossy(&text);
                    let first = text.split_whitespace().next();
                    self.uptime = first.and_then(|w| w.parse().ok());
                }
                Source::Frequency => self.read_frequencies(proc),
                Source::Temperature => self.read_temperatures(proc),
                Source::Pressure => self.read_pressure(proc),
                Source::Disks => self.read_disks(proc, now),
                Source::Network => self.read_network(proc, now),
                Source::Arc => {
                    self.arc = arc(&proc.read("spl/kstat/zfs/arcstats").unwrap_or_default())
                }
                Source::Zram => self.zram = zram(&sys(proc, "block")),
                Source::HugePages => {
                    self.huge_pages = huge_pages(&sys(proc, "kernel/mm/hugepages"))
                }
                Source::Files => {
                    let raw = proc.read("sys/fs/file-nr").unwrap_or_default();
                    let last = self.files.map_or(0, |f| f.2);
                    self.files = match numbers(&raw)[..] {
                        // The most is far away, so the bar is for a power of two above.
                        [open, _, most] => {
                            let near = 1 << (open.max(1).ilog2() + 5).min(62);
                            Some((open, most, near.max(last).min(most)))
                        }
                        _ => None,
                    };
                }
                Source::Battery => self.battery = battery(&sys(proc, "class/power_supply")),
                Source::Units => self.units[0] = units("--system"),
                Source::UserUnits => self.units[1] = units("--user"),
            }
        }
        if let Some(arc) = &self.arc {
            // The kernel counts what ZFS keeps as used, although it gives it back.
            let kept = arc.size.saturating_sub(arc.min) / 1024;
            self.memory.used = self.memory.used.saturating_sub(kept);
            self.memory.cache += kept;
            self.memory.available += kept;
        }
    }

    fn read_processors(&mut self, proc: &Proc) {
        let rows = proc.system_stat().unwrap_or_default();
        let mut all: Vec<Option<[u64; 10]>> = Vec::new();
        for (key, values) in &rows {
            if key == b"btime" {
                self.boot = values.first().map_or(0, |&n| n as i64);
            } else if key == b"procs_running" {
                self.running = values.first().map(|&n| n as usize);
            }
            let Some(name) = key.strip_prefix(b"cpu") else {
                continue;
            };
            let place = match std::str::from_utf8(name)
                .ok()
                .and_then(|n| n.parse::<usize>().ok())
            {
                Some(n) => n + 1,
                None if name.is_empty() => 0,
                None => continue,
            };
            if all.len() <= place {
                all.resize(place + 1, None);
            }
            let mut ticks = [0; 10];
            for (into, &n) in ticks.iter_mut().zip(values) {
                *into = n;
            }
            all[place] = Some(ticks);
        }
        // Those that are switched off have no line.
        if self.cpus.is_empty() && !proc.native() {
            let number = |n: &String| n.strip_prefix("cpu")?.parse::<usize>().ok();
            let known = names(sys(proc, PROCESSORS)).iter().filter_map(number).max();
            self.cpus.resize(known.map_or(0, |n| n + 2), Cpu::default());
        }
        let count = all.len().max(self.cpus.len());
        all.resize(count, None);
        self.cpus.resize(count, Cpu::default());
        self.ticks.resize(count, None);
        for ((cpu, new), old) in self.cpus.iter_mut().zip(&all).zip(&self.ticks) {
            let (Some(new), old) = (new, old.unwrap_or_default()) else {
                *cpu = Cpu::default();
                continue;
            };
            let d: [f64; 10] = std::array::from_fn(|n| new[n].saturating_sub(old[n]) as f64);
            let [user, nice, system, _, wait, irq, soft_irq, steal, guest, guest_nice] = d;
            // proc_stat(5): what guests used counts as user and nice time too.
            let total: f64 = d[..8].iter().sum();
            let share = |n: f64| {
                if total > 0. {
                    (n * 100. / total).max(0.)
                } else {
                    0.
                }
            };
            *cpu = Cpu {
                online: true,
                nice: share(nice - guest_nice),
                user: share(user - guest),
                system: share(system),
                irq: share(irq),
                soft_irq: share(soft_irq),
                steal: share(steal),
                guest: share(guest + guest_nice),
                wait: share(wait),
                frequency: cpu.frequency,
                temperature: cpu.temperature,
            };
        }
        let online = all.iter().skip(1).flatten().count().max(1);
        let total = |t: &Option<[u64; 10]>| t.map_or(0, |t| t[..8].iter().sum::<u64>());
        let sum = |all: &[Option<_>]| all.first().map_or(0, total);
        self.elapsed = sum(&all).saturating_sub(sum(&self.ticks)) as f64 / online as f64;
        self.ticks = all;
    }

    fn read_memory(&mut self, proc: &Proc) {
        let table = proc.meminfo().unwrap_or_default();
        let get = |key: &str| table.get(key.as_bytes()).copied();
        let kib = |key: &str| get(key).unwrap_or(0);
        let (total, free) = (kib("MemTotal"), kib("MemFree"));
        let (buffers, shared) = (kib("Buffers"), kib("Shmem"));
        let cached = kib("Cached") + kib("SReclaimable");
        let (zswap, front) = (kib("Zswap"), kib("Zswapped"));
        let taken = total.saturating_sub(free + buffers + cached);
        let swap = kib("SwapTotal");
        let swap_used = swap.saturating_sub(kib("SwapFree") + kib("SwapCached"));
        self.memory = Memory {
            total,
            used: taken.saturating_sub(zswap),
            shared,
            compressed: zswap,
            buffers,
            cache: cached.saturating_sub(shared),
            available: get("MemAvailable").unwrap_or(free + buffers + cached),
            swap,
            swap_used: swap_used.saturating_sub(front),
            swap_cache: kib("SwapCached"),
            swap_front: front,
        };
    }

    fn read_frequencies(&mut self, proc: &Proc) {
        let folder = sys(proc, PROCESSORS);
        let mut all: Vec<Option<f64>> = (0..self.cpus.len().saturating_sub(1))
            .map(|n| {
                let file = folder.join(format!("cpu{n}/cpufreq/scaling_cur_freq"));
                Some(number(file)? as f64 / 1000.)
            })
            .collect();
        if all.iter().all(Option::is_none) {
            // Some systems have the speeds only here.
            let raw = proc.read("cpuinfo").unwrap_or_default();
            let text = String::from_utf8_lossy(&raw);
            let speeds = text.lines().filter(|line| line.starts_with("cpu MHz"));
            let speeds = speeds.map(|line| line.rsplit(':').next()?.trim().parse().ok());
            for (into, speed) in all.iter_mut().zip(speeds) {
                *into = speed;
            }
        }
        self.spread(&all, |cpu, value| cpu.frequency = value);
    }

    /// The sensors of the processors, by the core that each belongs to.
    fn read_temperatures(&mut self, proc: &Proc) {
        const CHIPS: [&str; 6] = [
            "coretemp",
            "k10temp",
            "zenpower",
            "cpu_thermal",
            "cpu0_thermal",
            "soc_thermal",
        ];
        let mut whole = None;
        let mut cores = BTreeMap::new();
        let sensors = sys(proc, "class/hwmon");
        for folder in names(&sensors) {
            let read = |file: &str| fs::read_to_string(sensors.join(&folder).join(file)).ok();
            let chip = read("name").unwrap_or_default();
            if !CHIPS.contains(&chip.trim()) {
                continue;
            }
            for n in 1..=128 {
                let Some(value) = read(&format!("temp{n}_input")) else {
                    continue;
                };
                let degrees = value.trim().parse::<f64>().ok().map(|t| t / 1000.);
                let label = read(&format!("temp{n}_label")).unwrap_or_default();
                match label
                    .trim()
                    .strip_prefix("Core ")
                    .and_then(|n| n.parse::<u64>().ok())
                {
                    Some(core) => drop(cores.insert(core, degrees)),
                    None => whole = whole.or(degrees),
                }
            }
        }
        let folder = sys(proc, PROCESSORS);
        let all: Vec<Option<f64>> = (0..self.cpus.len().saturating_sub(1))
            .map(|n| {
                let core = number(folder.join(format!("cpu{n}/topology/core_id")));
                core.and_then(|core| *cores.get(&core)?).or(whole)
            })
            .collect();
        self.spread(&all, |cpu, value| cpu.temperature = value);
        if let (Some(cpu), Some(_)) = (self.cpus.first_mut(), whole) {
            cpu.temperature = whole;
        }
    }
    /// Give each processor its value, and all together the average.
    fn spread(&mut self, all: &[Option<f64>], set: fn(&mut Cpu, Option<f64>)) {
        let known: Vec<f64> = all.iter().flatten().copied().collect();
        let average = (!known.is_empty()).then(|| known.iter().sum::<f64>() / known.len() as f64);
        for (cpu, value) in self.cpus.iter_mut().zip([average].iter().chain(all)) {
            set(cpu, *value);
        }
    }

    fn read_pressure(&mut self, proc: &Proc) {
        self.pressure.clear();
        for file in ["cpu", "io", "irq", "memory"] {
            let raw = proc.read(format!("pressure/{file}")).unwrap_or_default();
            for line in String::from_utf8_lossy(&raw).lines() {
                let mut words = line.split_whitespace();
                let kind = words.next().unwrap_or_default();
                let mut values = words.map(|w| w.split_once('=')?.1.parse::<f64>().ok());
                let mut next = || values.next().flatten().unwrap_or(0.);
                let three = [next(), next(), next()];
                self.pressure.insert(format!("{kind} {file}"), three);
            }
        }
    }

    fn read_disks(&mut self, proc: &Proc, now: f64) {
        let raw = proc.read("diskstats").unwrap_or_default();
        let mut totals = [0; 3];
        let text = String::from_utf8_lossy(&raw);
        let mut whole = "";
        let mut count = 0;
        for line in text.lines() {
            // proc_diskstats(5): numbers, name, and the counters, sectors being 512 bytes.
            let words: Vec<&str> = line.split_whitespace().collect();
            let Some(&name) = words.get(2) else { continue };
            let made = ["dm-", "loop", "md", "zram", "ram"]
                .iter()
                .any(|m| name.starts_with(m));
            // A partition follows its disk, and has the disk's name with a number.
            let part = !whole.is_empty()
                && name.strip_prefix(whole).is_some_and(|rest| {
                    let rest = rest.strip_prefix('p').unwrap_or(rest);
                    !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit())
                });
            if made || part {
                continue;
            }
            whole = name;
            count += 1;
            for (total, n) in totals.iter_mut().zip([5, 9, 12]) {
                *total += words
                    .get(n)
                    .and_then(|w| w.parse::<u64>().ok())
                    .unwrap_or(0);
            }
        }
        if self.disk_totals.is_some_and(|t| now < t.1 + SHORTEST) {
            return;
        }
        if let Some((old, time)) = self.disk_totals {
            let d = |n: usize| totals[n].saturating_sub(old[n]) as f64 / (now - time);
            self.disks = Some(Disks {
                read: d(0) * 512.,
                written: d(1) * 512.,
                // Milliseconds in a second.
                busy: d(2) / 10.,
                count,
            });
        }
        self.disk_totals = Some((totals, now));
    }

    fn read_network(&mut self, proc: &Proc, now: f64) {
        let raw = proc.read("net/dev").unwrap_or_default();
        let mut totals = [0; 4];
        for line in String::from_utf8_lossy(&raw).lines().skip(2) {
            let Some((name, counters)) = line.rsplit_once(':') else {
                continue;
            };
            if name.trim() == "lo" {
                continue;
            }
            let counters = numbers(counters.as_bytes());
            for (total, n) in totals.iter_mut().zip([0, 1, 8, 9]) {
                *total += counters.get(n).copied().unwrap_or(0);
            }
        }
        if self.network_totals.is_some_and(|t| now < t.1 + SHORTEST) {
            return;
        }
        if let Some((old, time)) = self.network_totals {
            let d = |n: usize| totals[n].saturating_sub(old[n]) as f64 / (now - time);
            self.network = Some([d(0), d(1), d(2), d(3)]);
        }
        self.network_totals = Some((totals, now));
    }
}

/// The statistics of the cache of OpenZFS: a name, a type, and a value in each line.
fn arc(raw: &[u8]) -> Option<Arc> {
    let text = String::from_utf8_lossy(raw);
    let get = |key: &str| {
        text.lines().find_map(|line| {
            let mut words = line.split_whitespace();
            (words.next() == Some(key)).then(|| words.nth(1)?.parse::<u64>().ok())?
        })
    };
    let sum = |keys: &[&str]| keys.iter().filter_map(|k| get(k)).sum::<u64>();
    Some(Arc {
        size: get("size")?,
        max: get("c_max")?,
        min: get("c_min").unwrap_or(0),
        parts: [
            sum(&["mfu_size"]),
            sum(&["mru_size"]),
            sum(&["anon_size"]),
            sum(&["hdr_size"]),
            sum(&["dbuf_size", "dnode_size", "bonus_size"]),
        ],
        compressed: get("compressed_size").zip(get("uncompressed_size")),
    })
}

fn zram(disks: &Path) -> [u64; 3] {
    let mut all = [0; 3];
    for name in names(disks).iter().filter(|n| n.starts_with("zram")) {
        let folder = disks.join(name);
        // The first two numbers are what it holds, before and after it is compressed.
        let held = numbers(&fs::read(folder.join("mm_stat")).unwrap_or_default());
        all[0] += number(folder.join("disksize")).unwrap_or(0);
        all[1] += held.get(1).copied().unwrap_or(0);
        all[2] += held.first().copied().unwrap_or(0);
    }
    all
}

fn huge_pages(folder: &Path) -> Vec<[u64; 3]> {
    let mut all: Vec<_> = names(folder)
        .iter()
        .filter_map(|name| {
            let size = name.strip_prefix("hugepages-")?.strip_suffix("kB")?;
            let count = |file| number(folder.join(name).join(file));
            let (pages, free) = (count("nr_hugepages")?, count("free_hugepages")?);
            Some([size.parse().ok()?, pages, pages.saturating_sub(free)])
        })
        .filter(|h| h[1] > 0)
        .collect();
    all.sort_unstable();
    all
}

fn battery(folder: &Path) -> Option<(f64, Option<bool>)> {
    let (mut full, mut now, mut mains) = (0., 0., None);
    for name in names(folder) {
        let read = |file: &str| fs::read_to_string(folder.join(&name).join(file)).ok();
        let value = |file: &str| read(file)?.trim().parse::<f64>().ok();
        match read("type").unwrap_or_default().trim() {
            "Battery" => {
                let level =
                    |kind| value(&format!("energy_{kind}")).or(value(&format!("charge_{kind}")));
                match level("full").zip(level("now")) {
                    Some((all, left)) => (full, now) = (full + all, now + left),
                    None => {
                        let Some(percent) = value("capacity") else {
                            continue;
                        };
                        (full, now) = (full + 100., now + percent);
                    }
                }
            }
            "Mains" => mains = Some(mains == Some(true) || value("online") == Some(1.)),
            _ => (),
        }
    }
    (full > 0.).then(|| (now * 100. / full, mains))
}

/// A program of the PATH. For root it does not come from a folder that anybody else can change.
pub fn program(name: &str) -> io::Result<Command> {
    let root = bu_sys::user_ids().1 == 0;
    let path = std::env::var_os("PATH").unwrap_or("/usr/bin:/bin".into());
    for folder in std::env::split_paths(&path) {
        let file = std::path::absolute(folder.join(name))?;
        let is = |path: &Path, right: fn(&fs::Metadata) -> bool| {
            fs::metadata(path).is_ok_and(|found| right(&found))
        };
        let runs = is(&file, |f| f.is_file() && f.mode() & 0o111 != 0);
        let roots =
            || follow(&file, true).is_ok() && file.parent().is_some_and(|f| is(f, is_roots));
        if runs && (!root || roots()) {
            let mut command = Command::new(&file);
            command.arg0(name);
            return Ok(command);
        }
    }
    Err(io::ErrorKind::NotFound.into())
}

/// What a program writes, if it ends in time. One that waits for a disk or a service that does
/// not answer is left behind, because no key does anything until this is done.
pub fn output(command: &mut Command, limit: Duration) -> io::Result<Vec<u8>> {
    let mut child = command.stdout(Stdio::piped()).spawn()?;
    let from = child.stdout.take();
    let (sender, all) = mpsc::channel();
    std::thread::spawn(move || {
        let mut output = Vec::new();
        let done = from.map_or(Ok(0), |mut from| from.read_to_end(&mut output));
        let _ = sender.send(done.map(|_| output));
    });
    match all.recv_timeout(limit) {
        Ok(output) => {
            // It ends with its last word.
            std::thread::spawn(move || child.wait());
            output
        }
        Err(_) => {
            let _ = child.kill();
            std::thread::spawn(move || child.wait());
            Err(io::Error::other("It does not answer"))
        }
    }
}

/// What the manager of the services says of itself, as systemctl(1) prints its properties.
fn units(whose: &str) -> Units {
    let mut units = Units::default();
    let Ok(mut command) = program("systemctl") else {
        return units;
    };
    command
        .args(["show", whose])
        .args(
            [
                "SystemState",
                "NFailedUnits",
                "NNames",
                "NJobs",
                "NInstalledJobs",
            ]
            .map(|p| format!("--property={p}")),
        )
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    let Ok(output) = output(&mut command, Duration::from_secs(2)) else {
        return units;
    };
    for line in String::from_utf8_lossy(&output).lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let count = value.parse().ok();
        match key {
            "SystemState" => units.state = value.into(),
            "NFailedUnits" => units.failed = count,
            "NNames" => units.units = count,
            "NJobs" => units.jobs = count,
            "NInstalledJobs" => units.installed = count,
            _ => (),
        }
    }
    units
}
