//! top(1) §3a: what each field shows. Numbers stay unscaled for sorting. What costs a
//! read is read when it is first shown, and a process and its threads share it.
//! What a thread can have of its own is read for each thread.
use super::{
    columns::{Kind, FIELDS},
    number, Window,
};
use bu_proc::{Fields, Proc, Stat};
use std::{
    cell::{OnceCell, RefCell},
    collections::BTreeMap,
    os::unix::fs::MetadataExt,
    path::Path,
    rc::Rc,
};

type Names = RefCell<BTreeMap<u32, Vec<u8>>>;
/// Where to read, and the names that were read before.
pub(super) struct Source {
    pub proc: Proc,
    users: Rc<Names>,
    groups: Rc<Names>,
}
impl Source {
    pub fn new(proc: Proc) -> Self {
        Self {
            proc,
            users: Rc::default(),
            groups: Rc::default(),
        }
    }
    /// The same names, for another place.
    pub fn at(&self, proc: Proc) -> Self {
        Self {
            proc,
            users: self.users.clone(),
            groups: self.groups.clone(),
        }
    }
    fn name(&self, group: bool, id: u32) -> Vec<u8> {
        let cache = if group { &self.groups } else { &self.users };
        let read = || {
            let name = if group {
                self.proc.group(id)
            } else {
                self.proc.user(id)
            };
            name.unwrap_or_else(|_| id.to_string().into_bytes())
        };
        cache.borrow_mut().entry(id).or_insert_with(read).clone()
    }
}

pub(super) struct Process {
    shared: Rc<Shared>,
    /// Where to read what the thread has of its own.
    thread: Option<Proc>,
    status: OnceCell<Option<Vec<u8>>>,
    owner: OnceCell<[Option<u64>; 2]>,
    io: OnceCell<Fields>,
}
impl std::ops::Deref for Process {
    type Target = Shared;
    fn deref(&self) -> &Shared {
        &self.shared
    }
}
pub(super) struct Shared {
    pub pid: u32,
    args: OnceCell<Vec<Vec<u8>>>,
    pages: OnceCell<Vec<u64>>,
    env: OnceCell<Vec<Vec<u8>>>,
    exe: OnceCell<Vec<u8>>,
    maps: OnceCell<BTreeMap<&'static str, u64>>,
}
fn value(fields: &Fields, key: &[u8], n: usize) -> Option<u64> {
    item(fields.get(key)?, n)
}
fn item(raw: &[u8], n: usize) -> Option<u64> {
    number(
        raw.split(u8::is_ascii_whitespace)
            .filter(|b| !b.is_empty())
            .nth(n)?,
    )
}
impl Process {
    pub fn new(p: &Proc, shared: &Rc<Shared>, tid: Option<u32>) -> Self {
        Self {
            shared: shared.clone(),
            thread: tid.map(|tid| p.thread(shared.pid, tid)),
            status: OnceCell::new(),
            owner: OnceCell::new(),
            io: OnceCell::new(),
        }
    }
    /// `p`, with the thread's own files in place of its process's.
    pub fn own<'a>(&'a self, p: &'a Proc) -> &'a Proc {
        self.thread.as_ref().unwrap_or(p)
    }
    /// A line of proc_pid_status(5), without its name. Most tasks need a few of the
    /// many lines, which are found in the text and not taken apart.
    fn status(&self, p: &Proc, key: &[u8]) -> Option<&[u8]> {
        self.text(p)?
            .split(|&b| b == b'\n')
            .find_map(|line| line.strip_prefix(key)?.strip_prefix(b":"))
    }
    fn text(&self, p: &Proc) -> Option<&Vec<u8>> {
        let read = || {
            let mut text = self.own(p).record(format!("{}/status", self.pid)).ok()?;
            // The name of a process can hold anything, and is above its Pid.
            let marker = b"\nPid:\t";
            let from = text.windows(marker.len()).rposition(|w| w == marker);
            text.drain(..from.unwrap_or(0));
            Some(text)
        };
        self.status.get_or_init(read).as_ref()
    }
    /// Item `i` of a line of proc_pid_status(5).
    fn entry(&self, p: &Proc, key: &[u8], i: usize) -> Option<u64> {
        item(self.status(p, key)?, i)
    }
    /// The effective user and group, which own the directory of the task. The kernel takes
    /// long to write proc_pid_status(5), which is only read where the files are copies.
    fn owner(&self, p: &Proc) -> [Option<u64>; 2] {
        *self.owner.get_or_init(|| {
            if p.native() || p.procfs() != Path::new("/proc") {
                return [self.entry(p, b"Uid", 1), self.entry(p, b"Gid", 1)];
            }
            match self.own(p).metadata(self.pid.to_string()) {
                Ok(task) => [Some(task.uid().into()), Some(task.gid().into())],
                Err(_) => [None; 2],
            }
        })
    }
    /// Whether the process ended before what it shows was read.
    pub fn gone(&self, p: &Proc) -> bool {
        self.owner(p)[0].is_none() && self.own(p).stat(self.pid).is_err()
    }
    pub fn matches(&self, p: &Proc, w: &Window) -> bool {
        w.filter.as_ref().is_none_or(|f| {
            let is = |id: Option<u64>| id == Some(f.uid.into());
            let mut found = is(self.owner(p)[0]);
            if f.any && !found {
                found = [0, 2, 3].iter().any(|&i| is(self.entry(p, b"Uid", i)));
            }
            found != f.invert
        })
    }
}
impl Shared {
    pub fn new(pid: u32) -> Self {
        Self {
            pid,
            pages: OnceCell::new(),
            args: OnceCell::new(),
            env: OnceCell::new(),
            exe: OnceCell::new(),
            maps: OnceCell::new(),
        }
    }
    pub fn args(&self, p: &Proc) -> &[Vec<u8>] {
        self.args
            .get_or_init(|| p.cmdline(self.pid).unwrap_or_default())
    }
    /// Item `i` of proc_pid_statm(5), in KiB.
    fn pages(&self, p: &Proc, i: usize) -> Option<u64> {
        let pages = self.pages.get_or_init(|| {
            p.record(format!("{}/statm", self.pid))
                .unwrap_or_default()
                .split(u8::is_ascii_whitespace)
                .filter(|v| !v.is_empty())
                .map_while(number)
                .collect()
        });
        Some(pages.get(i)?.checked_mul(p.page())? / 1024)
    }
    // proc_pid_smaps(5). Breenix maps::report emits Anonymous as the whole
    // mapping's Rss for anonymous VMAs. Split those by the maps p/s flag.
    // Do not apportion Pss by guessing on a mixed mapping.
    fn totals(&self, p: &Proc) -> BTreeMap<&'static str, u64> {
        let Ok(maps) = p.smaps(self.pid) else {
            return BTreeMap::new();
        };
        let mut sums = BTreeMap::new();
        for name in [
            "RSS", "PSS", "USS", "SWAP", "RSan", "RSsh", "RSfd", "PSan", "PSsh", "PSfd",
        ] {
            let sum = maps.iter().try_fold(0u64, |total, m| {
                let get = |key: &[u8]| value(&m.details, key, 0);
                let n = match name {
                    "RSS" => get(b"Rss")?,
                    "PSS" => get(b"Pss")?,
                    "USS" => get(b"Private_Clean")?.checked_add(get(b"Private_Dirty")?)?,
                    "SWAP" => get(b"Swap")?,
                    _ => {
                        let rss = get(b"Rss")?;
                        let anon = get(b"Anonymous")?;
                        let shared = m.permissions.last() == Some(&b's');
                        let part = match &name[2..] {
                            "fd" => rss.checked_sub(anon)?,
                            "sh" if shared => anon,
                            "an" if !shared => anon,
                            _ => 0,
                        };
                        if name.starts_with("RS") || part == 0 {
                            part
                        } else if part == rss {
                            get(b"Pss")?
                        } else {
                            return None;
                        }
                    }
                };
                total.checked_add(n)
            });
            if let Some(n) = sum {
                sums.insert(name, n);
            }
        }
        sums
    }
}
impl Process {
    fn counter(&self, p: &Proc, name: &str) -> Option<u64> {
        let get = |key: &[u8], i| self.entry(p, key, i);
        let pages = |i| self.pages(p, i);
        let total = |key: &str| self.maps.get_or_init(|| self.totals(p)).get(key).copied();
        match name {
            "UID" => self.owner(p)[0],
            "GID" => self.owner(p)[1],
            "RUID" => get(b"Uid", 0),
            "SUID" => get(b"Uid", 2),
            "CODE" => get(b"VmCode", 0).or_else(|| pages(3)),
            "DATA" => pages(5).or_else(|| get(b"VmData", 0)?.checked_add(get(b"VmStk", 0)?)),
            "SHR" => pages(2),
            "RSlk" => get(b"VmLck", 0),
            "RSan" => get(b"RssAnon", 0).or_else(|| total(name)),
            "RSfd" => get(b"RssFile", 0).or_else(|| total(name)),
            "RSsh" => get(b"RssShmem", 0).or_else(|| total(name)),
            "SWAP" => get(b"VmSwap", 0).or_else(|| total(name)),
            "ioR" | "ioW" | "ioRop" | "ioWop" => {
                // proc_pid_io(5), byte totals vs syscall counts.
                let key: &[u8] = match name {
                    "ioR" => b"read_bytes",
                    "ioW" => b"write_bytes",
                    "ioRop" => b"syscr",
                    _ => b"syscw",
                };
                let io = self.io.get_or_init(|| {
                    self.own(p)
                        .read(format!("{}/io", self.pid))
                        .unwrap_or_default()
                        .split(|&b| b == b'\n')
                        .filter_map(|line| {
                            let mut pair = line.splitn(2, |&b| b == b':');
                            Some((pair.next()?.to_vec(), pair.next()?.to_vec()))
                        })
                        .collect()
                });
                value(io, key, 0)
            }
            "RSS" | "PSS" | "USS" | "PSan" | "PSsh" | "PSfd" => total(name),
            _ => None,
        }
    }
    // proc_pid_environ(5) and proc_pid_cmdline(5) use NUL boundaries.
    pub fn environ(&self, p: &Proc) -> &[Vec<u8>] {
        self.env.get_or_init(|| {
            p.text(format!("{}/environ", self.pid))
                .unwrap_or_default()
                .split(|&b| b == 0)
                .filter(|s| !s.is_empty())
                .map(<[u8]>::to_vec)
                .collect()
        })
    }
    pub fn bytes(&self, s: &Source, name: &str) -> Vec<u8> {
        let p = &s.proc;
        let name_of = |group, id: Option<u64>| {
            id.map_or_else(|| b"?".to_vec(), |id| s.name(group, id as u32))
        };
        let named = |group, key: &[u8], i| name_of(group, self.entry(p, key, i));
        match name {
            "USER" => name_of(false, self.owner(p)[0]),
            "RUSER" => named(false, b"Uid", 0),
            "SUSER" => named(false, b"Uid", 2),
            "GROUP" => name_of(true, self.owner(p)[1]),
            "SUPGIDS" | "SUPGRPS" => self
                .status(p, b"Groups")
                .into_iter()
                .flat_map(|s| s.split(u8::is_ascii_whitespace))
                .filter_map(number::<u32>)
                .map(|n| {
                    if name == "SUPGRPS" {
                        s.name(true, n)
                    } else {
                        n.to_string().into_bytes()
                    }
                })
                .collect::<Vec<_>>()
                .join(&b','),
            "ENVIRON" => self.environ(p).join(&b' '),
            "CGROUPS" => self
                .own(p)
                .control_groups(self.pid)
                .unwrap_or_default()
                .join(&b','),
            "CGNAME" => self
                .own(p)
                .control_groups(self.pid)
                .ok()
                .and_then(|mut groups| groups.pop())
                .unwrap_or_default(),
            "LXC" => self
                .own(p)
                .control_groups(self.pid)
                .ok()
                .and_then(|groups| Some(bu_proc::container(groups.last()?)?.to_vec()))
                .unwrap_or_default(),
            "EXE" => self
                .exe
                .get_or_init(|| {
                    p.read_link(format!("{}/exe", self.pid))
                        .unwrap_or_default()
                        .into_os_string()
                        .into_encoded_bytes()
                })
                .clone(),
            _ => Vec::new(),
        }
    }
}

pub(super) struct Row {
    pub stat: Stat,
    pub process: Rc<Process>,
    pub faults: [u64; 2],
    pub ticks: u64,
    pub children: u64,
    pub age: f64,
    pub cpu: f64,
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Value {
    Missing,
    Number(i128),
    // Nonnegative percentages sort in IEEE 754 bit order.
    Percent(u64),
    Text(Vec<u8>),
}
impl Row {
    /// proc_pid_stat(5) numbers its fields from 1. USER_HZ is 100.
    pub fn value(&self, s: &Source, w: &Window, field: usize) -> Value {
        use Value::*;
        let p = &s.proc;
        let stat = |i| self.stat.field(i).map_or(Missing, Number);
        let process = &self.process;
        // Linux keeps the count of proc_pid_stat(5) in batches for each processor, and
        // that of proc_pid_statm(5) and proc_pid_status(5) is exact. The second takes the
        // kernel longer to write.
        let rss = || {
            let status = || process.entry(p, b"VmRSS", 0);
            let exact = process.pages(p, 1).or_else(status).map(i128::from);
            exact.or_else(|| {
                let pages = self.stat.field(24)?.max(0);
                Some(pages * i128::from(p.page()) / 1024)
            })
        };
        let name = FIELDS[field].name;
        // macOS and FreeBSD count threads, times, sizes, and faults for all or for none.
        let untold = p.native() && self.stat.field(20) == Some(0);
        match name {
            "P" | "Flags" if p.native() => Missing,
            "nTH" | "VIRT" | "RES" | "%MEM" | "USED" | "nMin" | "nMaj" | "vMn" | "vMj" | "TIME"
            | "TIME+" | "%CPU" | "%CUU" | "%CUC"
                if untold =>
            {
                Missing
            }
            "PID" => stat(1),
            "PPID" => stat(4),
            "PGRP" => stat(5),
            "SID" => stat(6),
            "TTY" => stat(7),
            "TPGID" => stat(8),
            "Flags" => stat(9),
            "nMin" => stat(10),
            "nMaj" => stat(12),
            "PR" => stat(18),
            "NI" => stat(19),
            "nTH" => stat(20),
            "STARTED" => stat(22),
            "VIRT" => stat(23),
            "P" => stat(39),
            "TGID" => Number(process.pid.into()),
            "vMn" => Number(self.faults[0].into()),
            "vMj" => Number(self.faults[1].into()),
            "WCHAN" => {
                let task = (self.stat.pid != process.pid).then_some(self.stat.pid);
                Text(p.wait_channel(process.pid, task))
            }
            "NU" => self
                .stat
                .field(39)
                .filter(|_| !p.native())
                .map_or(Missing, |cpu| Number(bu_proc::memory_node(cpu))),
            "OOMa" => p
                .integer(process.pid, "oom_score_adj")
                .map_or(Missing, Number),
            "OOMs" => p.integer(process.pid, "oom_score").map_or(Missing, Number),
            "AGID" => p
                .autogroup(process.pid)
                .map_or(Missing, |(id, _)| Number(id)),
            "AGNI" => p.autogroup(process.pid).map_or(Missing, |(_, n)| Number(n)),
            "LOGID" => process
                .own(p)
                .login_user(process.pid)
                .map_or(Missing, |id| Number(id.into())),
            "nDRT" => Number(0), // top(1) §3a: obsolete, always zero.
            "S" => Number(self.stat.state.into()),
            "TIME" | "TIME+" => Number(
                self.ticks as i128
                    + if w.cumulative {
                        self.children as i128
                    } else {
                        0
                    },
            ),
            "ELAPSED" => Number(self.age as i128),
            "%CPU" => Percent(self.cpu.to_bits()),
            "%CUU" | "%CUC" => {
                let ticks = self.ticks as f64
                    + if name == "%CUC" {
                        self.children as f64
                    } else {
                        0.
                    };
                Percent((100. * ticks / self.age.max(1.)).to_bits())
            }
            "%MEM" | "RES" => rss().map_or(Missing, Number),
            "USED" => rss()
                .zip(process.counter(p, "SWAP"))
                .map_or(Missing, |(r, s)| Number(r + s as i128)),
            "COMMAND" => {
                let args = if w.args { process.args(p) } else { &[] };
                Text(if !args.is_empty() {
                    let mut text = args.join(&b' ');
                    let lines = text.iter_mut().filter(|b| **b == b'\n');
                    lines.for_each(|b| *b = b' ');
                    text
                } else if w.args {
                    // A task of the kernel, or one that has ended, has none.
                    let end: &[u8] = if self.stat.state == b'Z' {
                        b" <defunct>"
                    } else {
                        b""
                    };
                    [b"[", self.stat.comm.as_slice(), b"]", end].concat()
                } else {
                    self.stat.comm.clone()
                })
            }
            name if name.starts_with("ns") => process
                .own(p)
                .namespace(process.pid, &name[2..].to_ascii_lowercase())
                .map_or(Missing, |id| Number(id.into())),
            _ if FIELDS[field].kind == Kind::Text => Text(process.bytes(s, name)),
            _ => process
                .counter(p, name)
                .map_or(Missing, |n| Number(n.into())),
        }
    }
}

// top(1) §§3a, 4a time scales. USER_HZ is 100.
fn interval(ticks: i128, mut scale: usize, width: usize) -> String {
    let seconds = ticks / 100;
    loop {
        let s = match scale {
            0 => format!("{}:{:02}.{:02}", seconds / 60, seconds % 60, ticks % 100),
            1 => format!("{}:{:02}", seconds / 60, seconds % 60),
            2 => format!("{},{:02}", seconds / 3600, seconds / 60 % 60),
            3 => format!("{}+{:02}", seconds / 86400, seconds / 3600 % 24),
            _ => return format!("{}w{}d", seconds / 604800, seconds / 86400 % 7),
        };
        if s.len() <= width {
            return s;
        }
        scale += 1;
    }
}

/// As many of the decimals as the field has room for.
fn decimals(x: f64, most: usize, width: usize) -> String {
    let mut text = format!("{x:.most$}");
    for n in (0..most).rev() {
        if text.len() <= width {
            break;
        }
        text = format!("{x:.n$}");
    }
    text
}

/// `n` in units of 1024, from `scale` on, and the first with which it fits.
pub(super) fn scaled(n: u64, width: usize, scale: usize, units: &str, precision: usize) -> String {
    let mut text = n.to_string();
    let mut value = n as f64;
    for (level, suffix) in units.chars().enumerate() {
        if level >= scale && text.len() <= width {
            break;
        }
        value /= 1024.;
        text = format!("{value:.precision$}{suffix}");
    }
    text
}

impl Value {
    pub fn is_zero(&self) -> bool {
        matches!(self, Self::Number(0) | Self::Percent(0))
    }
    pub fn format(
        self,
        field: usize,
        width: usize,
        o: &super::Options,
        total: u64,
        cores: usize,
    ) -> Vec<u8> {
        let name = FIELDS[field].name;
        match self {
            Self::Missing if matches!(name, "NU" | "LOGID" | "AGID") => "-1".to_owned(),
            Self::Missing => "-".to_owned(),
            Self::Text(bytes) if bytes.is_empty() => "-".to_owned(),
            Self::Text(bytes) => return bytes,
            Self::Percent(bits) => {
                let x = f64::from_bits(bits);
                match name {
                    "%CPU" if o.solaris => decimals(x / cores as f64, 1, width),
                    "%CPU" => decimals(x, 1, width),
                    _ => decimals(x, 3, width),
                }
            }
            Self::Number(n) => match name {
                "S" => return vec![n as u8],
                "PR" if n == -100 => "rt".to_owned(),
                "TTY" => bu_proc::terminal(n as u32),
                "Flags" => format!("{n:08x}").replace('0', "."),
                "TIME+" | "TIME" | "STARTED" | "ELAPSED" => {
                    let min = match name {
                        "TIME+" => 0,
                        "TIME" => 1,
                        _ => 2,
                    };
                    interval(n, o.task_time.max(min), width)
                }
                "%MEM" => decimals(super::sample::percent(n as u64, total), 1, width),
                // top(1) §5e. Use six cells for bytes and four for counts
                // as procps 4.0.4 does.
                "ioR" | "ioW" => scaled(n as u64, width, 0, "kmgtpe", 1),
                "VIRT" => scaled((n / 1024) as u64, width, o.task_scale, "mgtpe", 1),
                _ => match FIELDS[field].kind {
                    Kind::Counter => scaled(n as u64, width.min(4), 0, "kmgtpe", 0),
                    Kind::Memory => scaled(n as u64, width, o.task_scale, "mgtpe", 1),
                    _ => n.to_string(),
                },
            },
        }
        .into_bytes()
    }
}
