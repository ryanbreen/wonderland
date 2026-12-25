//! What one frame is drawn from: the state of the system, and its change since the last.
use super::{
    fields::{Process, Row, Shared, Source},
    Options,
};
use bu_proc::Proc;
use bu_time::{Timestamp, Zone};
use std::{collections::BTreeMap, io, path::Path, rc::Rc, time::SystemTime};

// proc_stat(5): guest and guest_nice are already charged to user and nice.
pub(super) type Cpu = [u64; 8];
pub(super) struct History {
    snapshot: u64,
    source: Source,
    cpus: BTreeMap<Vec<u8>, Cpu>,
    // CPU ticks, minor faults and major faults at the previous sample.
    tasks: BTreeMap<(u32, i128), [u64; 3]>,
}
pub(super) struct Frame {
    pub source: Source,
    pub title: String,
    /// All processors, and then each.
    pub cpus: Vec<(Vec<u8>, Cpu)>,
    /// Total, free, used, and the last column, in KiB, of memory and of swap.
    pub memory: [[u64; 4]; 2],
    pub total: u64,
    pub rows: Vec<Row>,
}

pub(super) fn percent(n: u64, total: u64) -> f64 {
    if total == 0 {
        0.0
    } else {
        100.0 * n as f64 / total as f64
    }
}
/// The login sessions, as uptime(1) counts them, and the end of the word for them.
/// Copied files say nothing of sessions.
fn users(p: &Proc) -> (String, &'static str) {
    if p.procfs() != Path::new("/proc") {
        return ("0".into(), "s");
    }
    match bu_utmp::logins() {
        Ok(logins) => match logins.records.len() {
            1 => ("1".into(), ""),
            n => (n.to_string(), "s"),
        },
        Err(_) => ("?".into(), "s"),
    }
}

fn title(p: &Proc, uptime: f64, boot: Option<u64>) -> io::Result<String> {
    let [a, b, c] = p.loadavg()?.averages;
    let minutes = uptime as u64 / 60;
    let days = minutes / 1440;
    let prefix = match days {
        0 => String::new(),
        1 => "1 day, ".into(),
        _ => format!("{days} days, "),
    };
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default();
    let zone = Zone::load(std::env::var("TZ").ok().as_deref()).unwrap_or_else(|_| Zone::utc());
    let stamp = Timestamp::new(
        boot.map_or(now.as_secs(), |t| t.saturating_add(uptime as u64)) as i64,
        0,
    )
    .and_then(|t| zone.format(t, "%T"))
    .unwrap_or_default();
    let hours = minutes / 60 % 24;
    let elapsed = if hours == 0 {
        format!("{} min", minutes % 60)
    } else {
        format!("{hours:2}:{:02}", minutes % 60)
    };
    let (users, s) = users(p);
    Ok(format!(
        "top - {stamp} up {prefix}{elapsed},  {users} user{s},  load average: {a:.2}, {b:.2}, {c:.2}"
    ))
}

impl History {
    pub fn new(p: Proc) -> Self {
        Self {
            snapshot: 0,
            source: Source::new(p),
            cpus: BTreeMap::new(),
            tasks: BTreeMap::new(),
        }
    }
    // A newly visible task may already have a lifetime of CPU ticks.
    // Take the baseline in the new selection, preserving replay position.
    pub fn resample(
        &mut self,
        o: &Options,
        wait: impl FnOnce(u64) -> io::Result<()>,
    ) -> io::Result<()> {
        self.read(o)?;
        wait(200_000_000)
    }

    pub fn read(&mut self, o: &Options) -> io::Result<Frame> {
        let procfs = self.source.proc.procfs();
        let mut root = procfs.parent().unwrap_or(Path::new("/")).to_path_buf();
        if o.readonly {
            root.push(self.snapshot.to_string());
            self.snapshot += 1;
        }
        let source = self.source.at(Proc::new(root));
        let p = &source.proc;
        let mut current = BTreeMap::new();
        let mut cpus = Vec::new();
        let mut elapsed = 0;
        let mut boot = None;
        for (key, values) in p.system_stat()? {
            if key == b"btime" && o.readonly {
                boot = values.first().copied();
            }
            if !key.starts_with(b"cpu") || !key[3..].iter().all(u8::is_ascii_digit) {
                continue;
            }
            let now: Cpu = values
                .get(..8)
                .and_then(|s| s.try_into().ok())
                .ok_or(io::ErrorKind::InvalidData)?;
            let prev = self.cpus.get(&key).copied().unwrap_or_default();
            let delta = std::array::from_fn(|i| now[i].saturating_sub(prev[i]));
            if key == b"cpu" {
                elapsed = delta.iter().sum();
            }
            cpus.push((key.clone(), delta));
            current.insert(key, now);
        }
        if !current.contains_key(b"cpu".as_slice()) {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let cores = cpus.len().saturating_sub(1).max(1);
        let mem = p.meminfo()?;
        // proc_meminfo(5) KiB, top(1) summary in MiB, used per free(1).
        let m = |name: &str| mem.get(name.as_bytes()).copied().unwrap_or_default();
        let total = m("MemTotal");
        let available = m("MemAvailable");
        let swap = m("SwapTotal");
        let free = m("SwapFree");
        let memory = [
            [
                total,
                m("MemFree"),
                total.saturating_sub(available),
                m("Buffers") + m("Cached") + m("SReclaimable"),
            ],
            [swap, free, swap.saturating_sub(free), available],
        ];
        let uptime = String::from_utf8_lossy(&p.read("uptime")?)
            .split_ascii_whitespace()
            .next()
            .and_then(|s| s.parse::<f64>().ok())
            .ok_or(io::ErrorKind::InvalidData)?;
        let mut tasks = BTreeMap::new();
        let mut rows = Vec::new();
        for leader in p.select(|_| true)? {
            let pid = leader.pid;
            let selected = o.pids.is_empty() || o.pids.contains(&pid);
            let stats = if o.threads {
                let ids = match p.tasks(pid) {
                    Ok(ids) => ids,
                    Err(e) if gone(&e) => continue,
                    Err(e) => return Err(e),
                };
                if !selected && !ids.iter().any(|tid| o.pids.contains(tid)) {
                    continue;
                }
                let mut group = Vec::new();
                for tid in ids {
                    match p.task_stat(pid, tid) {
                        Ok(s) => group.push(s),
                        Err(e) if gone(&e) => continue,
                        Err(e) => return Err(e),
                    }
                }
                group
            } else if selected {
                vec![leader]
            } else {
                continue;
            };
            let shared = Rc::new(Shared::new(pid));
            for stat in stats {
                let tid = o.threads.then_some(stat.pid);
                let process = Rc::new(Process::new(p, &shared, tid));
                let ticks = (stat.field(14).unwrap_or(0) + stat.field(15).unwrap_or(0)) as u64;
                let key = (stat.pid, stat.field(22).unwrap_or(0));
                // top(1) Irix mode: one busy CPU is 100%, even on SMP.
                // Count from task creation for a new (task ID, start time) pair.
                let minor = stat.field(10).unwrap_or_default() as u64;
                let major = stat.field(12).unwrap_or_default() as u64;
                let [before, min, maj] = self.tasks.get(&key).copied().unwrap_or_default();
                let cpu = percent(ticks.saturating_sub(before), elapsed) * cores as f64;
                // A thread has at most one processor, though ticks are counted unevenly.
                let threads = stat.field(20).filter(|_| tid.is_none()).unwrap_or(1).max(1);
                let cpu = cpu.min(100. * threads as f64);
                tasks.insert(key, [ticks, minor, major]);
                let children = (stat.field(16).unwrap_or_default()
                    + stat.field(17).unwrap_or_default())
                .max(0) as u64;
                let age = (uptime * 100.0 - key.1 as f64).max(0.);
                rows.push(Row {
                    stat,
                    process,
                    faults: [minor.saturating_sub(min), major.saturating_sub(maj)],
                    age,
                    ticks,
                    children,
                    cpu,
                });
            }
        }
        self.tasks = tasks;
        self.cpus = current;
        Ok(Frame {
            title: title(p, uptime, boot)?,
            cpus,
            memory,
            total,
            rows,
            source,
        })
    }
}
fn gone(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::PermissionDenied
    )
}
