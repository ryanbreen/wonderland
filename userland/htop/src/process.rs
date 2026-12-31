//! The processes and their threads, read again at each refresh. A process costs one record
//! of it and the owner of its directory; everything else is read once, or only for a column
//! that is on the screen.
use crate::{delays::Delays, fields as f};
use bu_proc::Proc;
use std::{collections::HashMap, path::Path, rc::Rc};

/// The numbers of proc_pid_stat(5) from the fourth on, by their place in the manual.
const FIRST: usize = 4;
const LAST: usize = 42;
/// proc_pid_stat(5), flags: a thread of the kernel.
const KERNEL_THREAD: i64 = 0x20_0000;

/// Text as the locale reads it. A locale of bytes shows a blank for what is not ASCII.
pub fn decode(raw: &[u8]) -> String {
    if bu_bytes::Charset::of_locale() == bu_bytes::Charset::Bytes {
        let mut text = String::with_capacity(raw.len());
        for (n, &b) in raw.iter().enumerate() {
            match b {
                b' '..=b'~' => text.push(b as char),
                0x80.. if n > 0 && raw[n - 1] >= 0x80 => (),
                _ => text.push(' '),
            }
        }
        return text;
    }
    let shown = |c: char| match c {
        // The marks that turn the direction of a text round would do so with the rest of the row.
        '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => {
            '\u{fffd}'
        }
        c if c.is_control() => '\u{fffd}',
        c => c,
    };
    String::from_utf8_lossy(raw).chars().map(shown).collect()
}

/// Whether two starts of a process are the same one. macOS and FreeBSD count them from the start
/// of the system, which they correct with their clock.
pub fn same_start(one: i64, other: i64) -> bool {
    one.abs_diff(other) <= 1
}

/// The command line and the program, which change only when the program does.
#[derive(Default, Debug)]
pub struct Command {
    /// The arguments with a space between them, and the short name where there are none.
    pub text: String,
    /// Where the name of the program is in the text.
    pub base: std::ops::Range<usize>,
    pub exe: Option<String>,
    /// Whether the file of the program is gone, or has been replaced.
    pub deleted: bool,
}
/// Whether the link of a program, or a line of a map, names a file that is gone.
fn is_deleted(name: &[u8]) -> bool {
    name.ends_with(b" (deleted)")
}
/// Whether an argument begins with this program, and not with another whose name goes on.
fn program_is(argument: &[u8], exe: &[u8]) -> bool {
    let rest = argument.strip_prefix(exe);
    rest.is_some_and(|rest| rest.first().is_none_or(|b| matches!(b, b' ' | b':')))
}
impl Command {
    fn new(raw: &[u8], comm: &str, link: Option<String>) -> Self {
        let deleted = link.as_ref().is_some_and(|l| is_deleted(l.as_bytes()));
        let exe = link.map(|mut l| {
            if deleted {
                l.truncate(l.len() - " (deleted)".len());
            }
            l
        });
        let end = raw
            .iter()
            .rposition(|&b| b != 0 && b != b' ')
            .map_or(0, |n| n + 1);
        if end == 0 {
            return Self {
                text: comm.into(),
                base: 0..comm.len(),
                exe,
                deleted,
            };
        }
        let raw = &raw[..end];
        let text = |raw: &[u8]| {
            let spaced: Vec<u8> = raw.iter().map(|&b| if b == 0 { b' ' } else { b }).collect();
            decode(&spaced)
        };
        let first = raw.split(|&b| b == 0).next().unwrap_or(raw);
        // The name ends with its argument. Many programs write a title in place of their
        // arguments: a name, and a colon or a space after it.
        let program = match &exe {
            Some(exe) if program_is(first, exe.as_bytes()) => exe.len(),
            _ => first
                .iter()
                .enumerate()
                .position(|(n, &b)| {
                    b == b' ' || b == b':' && first.get(n + 1).is_none_or(|&b| b == b' ')
                })
                .unwrap_or(first.len()),
        };
        let start = first[..program]
            .iter()
            .rposition(|&b| b == b'/')
            .map_or(0, |n| n + 1);
        let base = text(&raw[..start]).len()..text(&raw[..program]).len();
        Self {
            text: text(raw),
            base,
            exe: exe.map(|e| decode(e.as_bytes())),
            deleted,
        }
    }
}

/// What only some columns show.
#[derive(Clone, Default, Debug)]
pub struct Extra {
    /// Shared memory, code, and data, in KiB.
    pub memory: [u64; 3],
    /// proc_pid_io(5) in its order, and the bytes of a disk read and written in a second.
    pub io: Option<[u64; 7]>,
    pub rates: Option<[f64; 2]>,
    pub cgroup: Option<String>,
    pub oom: Option<u64>,
    pub io_priority: Option<u32>,
    /// PSS, swap, and its share, in KiB.
    pub shares: Option<[u64; 3]>,
    pub libraries: Option<u64>,
    /// Context switches in all, and since the last refresh.
    pub switches: Option<(u64, u64)>,
    pub vpid: Option<u32>,
    pub in_container: Option<bool>,
    pub label: Option<String>,
    pub cwd: Option<String>,
    pub autogroup: Option<(i64, i64)>,
    pub graphics: Option<Graphics>,
    /// Nanoseconds waited for a processor, for a disk, and for swap, and the percent of the
    /// time since the last refresh that this was.
    pub delays: Option<[u64; 3]>,
    pub waited: Option<[f32; 3]>,
    /// How long after the last refresh the counters of `io` and of `delays` were read, where a
    /// column needed them in between.
    late: [f64; 2],
}
/// When the counters of a process are read.
#[derive(Clone, Copy)]
enum When {
    /// At a refresh, so many seconds after the last one.
    Refresh(f64),
    /// At a refresh from which on they are of another kind.
    Switched,
    /// So many seconds after a refresh, because of other columns.
    Between(f64),
}
impl When {
    /// The time that counters grew since they were read, or None where this is no measurement.
    /// `late` is that of the counters, and `known` whether there are any.
    fn since(self, late: &mut f64, known: bool) -> Option<f64> {
        match self {
            Self::Refresh(elapsed) => Some(elapsed - std::mem::take(late)),
            Self::Switched => {
                *late = 0.;
                None
            }
            Self::Between(time) => {
                if !known {
                    *late = time;
                }
                None
            }
        }
    }
    /// Whether what is known stays, so that the next refresh measures from the last one.
    fn keeps(self, known: bool) -> bool {
        known && matches!(self, Self::Between(_))
    }
}
/// Time on graphics processors.
#[derive(Clone, Default, Debug)]
pub struct Graphics {
    /// Nanoseconds in all, by engine, and percent of one engine since the last refresh.
    pub time: u64,
    engines: Vec<(String, u64)>,
    pub share: f32,
}
impl Graphics {
    /// drm-usage-stats of the kernel's documentation: a driver tells in fdinfo what each of
    /// its clients used. Several files of a process can be of one client.
    fn read(proc: &Proc, pid: u32) -> Option<Self> {
        let mut seen = Vec::new();
        let mut found = Self::default();
        for file in proc.entries(format!("{pid}/fdinfo")).ok()? {
            let name = format!("{pid}/fdinfo/{}", file.to_string_lossy());
            let raw = proc.record(name).unwrap_or_default();
            let text = String::from_utf8_lossy(&raw);
            let value = |key| text.lines().find_map(|l| l.strip_prefix(key));
            let Some(client) = value("drm-client-id:") else {
                continue;
            };
            let client = [client, value("drm-pdev:").unwrap_or_default()].map(String::from);
            if seen.contains(&client) {
                continue;
            }
            seen.push(client);
            let engines = text.lines().filter_map(|l| l.strip_prefix("drm-engine-"));
            for (engine, time) in engines.filter_map(|l| l.split_once(':')) {
                // How many there are of an engine is no time.
                let Some(time) = time.trim().strip_suffix(" ns") else {
                    continue;
                };
                add(&mut found.engines, engine, time.parse().unwrap_or(0));
            }
        }
        found.time = found.engines.iter().map(|e| e.1).sum();
        Some(found)
    }
}
fn add(engines: &mut Vec<(String, u64)>, name: &str, time: u64) {
    match engines.iter_mut().find(|e| e.0 == name) {
        Some(engine) => engine.1 += time,
        None => engines.push((name.into(), time)),
    }
}

pub struct Task {
    pub pid: u32,
    /// The process that a thread belongs to, and its own ID for a process.
    pub tgid: u32,
    pub kernel: bool,
    pub state: u8,
    pub uid: u32,
    /// Whether it may do more than its user, capabilities(7).
    pub privileged: bool,
    pub comm: String,
    numbers: [i64; LAST - FIRST + 1],
    /// The memory it may use and the one it does, in KiB.
    pub size: u64,
    pub resident: u64,
    /// Percent of one processor since the last refresh. NAN before there is one.
    pub cpu: f32,
    pub command: Rc<Command>,
    /// Whether a library that it runs is gone, or has been replaced, once that was looked up.
    pub outdated: Option<bool>,
    pub extra: Extra,
    /// The last scan that saw it, and the last one that read all threads of the process.
    seen: u32,
    listed: u32,
    pub born: f64,
    /// When it was found to be gone.
    pub gone: Option<f64>,
    pub tagged: bool,
}
impl Task {
    pub fn number(&self, n: usize) -> i64 {
        self.numbers[n - FIRST]
    }
    /// Show another nice value until the next look at the process. The priority goes with it,
    /// but for one of real time, which is below 0.
    pub fn set_nice(&mut self, nice: i32) {
        let more = i64::from(nice) - self.number(19);
        self.numbers[19 - FIRST] += more;
        if self.number(18) >= 0 {
            self.numbers[18 - FIRST] += more;
        }
    }
    /// When it began, in ticks since the start of the system.
    pub fn start(&self) -> i64 {
        self.number(22)
    }
    /// A counter, which the kernel writes without a sign.
    pub fn counter(&self, n: usize) -> u64 {
        self.number(n) as u64
    }
    pub fn is_thread(&self) -> bool {
        self.pid != self.tgid
    }
    pub fn parent(&self) -> u32 {
        // A thread stands below its process.
        if self.is_thread() {
            self.tgid
        } else {
            self.number(4) as u32
        }
    }
    /// Memory in use that is not shared, in KiB. A thread has none of its own.
    pub fn private(&self) -> u64 {
        if self.is_thread() {
            0
        } else {
            self.resident.saturating_sub(self.extra.memory[0])
        }
    }
    /// What the kernel says the parent is, which for a thread is that of its process.
    pub fn parent_shown(&self) -> i64 {
        self.number(4)
    }
    /// Time on a processor in hundredths of a second.
    pub fn ticks(&self) -> u64 {
        self.counter(14).wrapping_add(self.counter(15))
    }
}

/// What the columns on the screen need beyond the record of each process.
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug)]
pub struct Needs(u16);
impl Needs {
    const MEMORY: u16 = 1;
    const IO: u16 = 2;
    const CGROUP: u16 = 4;
    const OOM: u16 = 8;
    const PRIORITY: u16 = 16;
    const SHARES: u16 = 32;
    const LIBRARIES: u16 = 64;
    const STATUS: u16 = 128;
    const LABEL: u16 = 256;
    const FOLDER: u16 = 512;
    const AUTOGROUP: u16 = 1024;
    const GRAPHICS: u16 = 2048;
    const DELAYS: u16 = 4096;

    /// The need of these columns, of hiding containers, and of the meter for graphics.
    pub fn of(columns: impl Iterator<Item = u16>, containers: bool, graphics: bool) -> Self {
        let start =
            if containers { Self::STATUS } else { 0 } | if graphics { Self::GRAPHICS } else { 0 };
        Self(columns.fold(start, |needs, column| {
            needs
                | match column {
                    f::M_VIRT | f::M_RESIDENT | f::PERCENT_MEM => Self::MEMORY,
                    f::M_SHARE | f::M_TRS | f::M_DRS | f::M_PRIV => Self::MEMORY,
                    f::RCHAR..=f::IO_RATE => Self::IO,
                    f::CGROUP | f::CCGROUP | f::CONTAINER => Self::CGROUP,
                    f::OOM => Self::OOM,
                    f::IO_PRIORITY => Self::PRIORITY,
                    f::M_PSS | f::M_SWAP | f::M_PSSWP => Self::SHARES,
                    f::M_LRS => Self::LIBRARIES,
                    f::VPID | f::CTXT | f::ISCONTAINER => Self::STATUS,
                    f::SECATTR => Self::LABEL,
                    f::CWD => Self::FOLDER,
                    f::AUTOGROUP_ID | f::AUTOGROUP_NICE => Self::AUTOGROUP,
                    f::GPU_TIME | f::GPU_PERCENT => Self::GRAPHICS,
                    f::PERCENT_CPU_DELAY..=f::PERCENT_SWAP_DELAY => Self::DELAYS,
                    _ => 0,
                }
        }))
    }
    fn has(self, need: u16) -> bool {
        self.0 & need != 0
    }
}

/// How a scan is done.
pub struct Scan {
    /// Leave out the processes in containers, also where they are counted.
    pub no_containers: bool,
    pub threads: bool,
    pub needs: Needs,
    /// Ticks that one processor had since the last scan.
    pub ticks: f64,
    /// Percent that all processors together have.
    pub limit: f32,
    /// Seconds on a clock that only goes on.
    pub now: f64,
    /// How long a process that ended stays, if it does.
    pub linger: Option<f64>,
    /// Read the command lines again, for programs that write their state there.
    pub names: bool,
    /// Look for programs whose libraries have been replaced.
    pub libraries: bool,
}

#[derive(Default)]
pub struct Table {
    pub tasks: HashMap<u32, Task>,
    scan: u32,
    last: f64,
    /// Whether the last scan read threads.
    threads: bool,
    /// Whether the counters of processes are of another kind than at the last scan: with the
    /// threads in view they are those of the first thread, and else those of all of them.
    switched: bool,
    page: u64,
    /// Processes, threads of processes, kernel threads, and those that run.
    pub counts: [usize; 4],
    /// What each engine for graphics worked for all processes since the last scan, in
    /// nanoseconds, and that time in seconds.
    pub engines: Vec<(String, u64)>,
    pub span: f64,
    delays: Delays,
}

impl Table {
    pub fn read(&mut self, proc: &Proc, how: &Scan) {
        if self.scan == 0 {
            self.page = proc.page() / 1024;
        }
        self.scan += 1;
        self.counts = [0; 4];
        self.span = how.now - self.last;
        self.last = how.now;
        self.switched = self.threads != how.threads && !proc.native();
        self.threads = how.threads;
        self.engines.iter_mut().for_each(|e| e.1 = 0);
        for pid in proc.pids().unwrap_or_default() {
            self.read_process(proc, pid, how);
        }
        let scan = self.scan;
        self.tasks.retain(|_, task| {
            if task.seen == scan {
                return true;
            }
            let gone = *task.gone.get_or_insert(how.now);
            how.linger.is_some_and(|time| how.now - gone < time)
        });
    }

    fn read_process(&mut self, proc: &Proc, pid: u32, how: &Scan) {
        // With the threads in view, the line of a process is that of its first one.
        let whole = pid.to_string();
        let first = format!("{pid}/task/{pid}");
        let mut threads = None;
        if how.threads && !proc.native() {
            threads = self.read_task(proc, pid, pid, &first, how, true);
        }
        // On Breenix the first thread has a number of its own, so the line of the process is its own.
        let apart = threads.is_none();
        let threads = threads.or_else(|| self.read_task(proc, pid, pid, &whole, how, true));
        let Some(threads) = threads else {
            return;
        };
        let scan = self.scan;
        let Some(task) = self.tasks.get_mut(&pid) else {
            return;
        };
        if how.no_containers && task.extra.in_container == Some(true) {
            return;
        }
        self.counts[0] += 1;
        self.counts[3] += usize::from(task.state == b'R');
        if task.kernel {
            self.counts[2] += 1;
        } else {
            self.counts[1] += threads.saturating_sub(1);
        }
        if !how.threads {
            return;
        }
        // A thread that was out of view until now is not new, and did not use its time just now.
        let fresh = task.listed + 1 == scan || task.born == how.now;
        task.listed = scan;
        if threads < 2 {
            return;
        }
        // The lowest number is that of the first thread, which the line of the process stands for.
        let skip = usize::from(apart && !proc.native());
        for tid in proc.tasks(pid).unwrap_or_default().into_iter().skip(skip) {
            // On macOS and FreeBSD threads have numbers above those of processes. On Breenix a
            // number can be that of a thread and of another process, whose row comes first.
            let another = || self.tasks.get(&tid).is_some_and(|t| !t.is_thread());
            if tid != pid && !(apart && another()) {
                let place = format!("{pid}/task/{tid}");
                self.read_task(proc, tid, pid, &place, how, fresh);
                let runs = self.tasks.get(&tid).is_some_and(|t| t.state == b'R');
                self.counts[3] += usize::from(runs);
            }
        }
    }

    /// Read one process or thread, and give the number of its threads. One that is `fresh`, if
    /// it is not known, began since the last scan.
    fn read_task(
        &mut self,
        proc: &Proc,
        pid: u32,
        tgid: u32,
        place: &str,
        how: &Scan,
        fresh: bool,
    ) -> Option<usize> {
        // Counters of another kind tell nothing of the time since the last scan.
        let switched = self.switched && pid == tgid;
        let when = match switched {
            true => When::Switched,
            false => When::Refresh(self.span),
        };
        let stat = if place.contains('/') {
            proc.task_stat(tgid, pid)
        } else {
            proc.stat(pid)
        };
        let stat = stat.ok()?;
        let uid = if pid != tgid {
            self.tasks.get(&tgid)?.uid
        } else if proc.native() || proc.procfs() != Path::new("/proc") {
            user(proc, pid)?
        } else {
            use std::os::unix::fs::MetadataExt;
            proc.metadata(pid.to_string()).ok()?.uid()
        };
        let mut numbers = [0; LAST - FIRST + 1];
        for (into, n) in numbers.iter_mut().zip(stat.numbers()) {
            *into = n as i64;
        }
        let comm = decode(&stat.comm);
        let start = numbers[22 - FIRST];
        // An ID can come back for another process.
        let known = self
            .tasks
            .get_mut(&pid)
            .filter(|t| t.tgid == tgid && same_start(t.start(), start) && t.gone.is_none());
        let kernel = numbers[9 - FIRST] & KERNEL_THREAD != 0;
        let share = |ran: i64| match how.ticks > 0. {
            true => (ran.max(0) as f64 * 100. / how.ticks).min(how.limit.into()) as f32,
            false => f32::NAN,
        };
        let task = match known {
            Some(task) => {
                let before = task.ticks();
                task.numbers = numbers;
                let ran = task.ticks().wrapping_sub(before) as i64;
                if !switched {
                    task.cpu = share(ran);
                }
                if task.comm != comm || how.names {
                    task.comm = comm;
                    task.command = command(proc, place, &task.comm, kernel);
                    task.uid = u32::MAX;
                    task.outdated = None;
                }
                task
            }
            None => {
                let command = match self.tasks.get(&tgid) {
                    Some(process) if pid != tgid => process.command.clone(),
                    _ => command(proc, place, &comm, kernel),
                };
                let mut new = Task {
                    pid,
                    tgid,
                    kernel,
                    state: 0,
                    uid: u32::MAX,
                    privileged: false,
                    comm,
                    numbers,
                    size: 0,
                    resident: 0,
                    cpu: f32::NAN,
                    command,
                    outdated: None,
                    extra: Extra::default(),
                    seen: 0,
                    listed: 0,
                    // Those of the first scan are not new.
                    born: if self.scan == 1 || !fresh {
                        f64::NEG_INFINITY
                    } else {
                        how.now
                    },
                    gone: None,
                    tagged: false,
                };
                // A process that began since the last look used all its time since then.
                if self.scan > 1 && fresh {
                    new.cpu = share(new.ticks() as i64);
                }
                self.tasks.insert(pid, new);
                self.tasks.get_mut(&pid)?
            }
        };
        if task.uid != uid && pid == tgid {
            // It is another user's now, or runs another program.
            task.privileged = uid != 0 && !kernel && privileged(proc, pid);
        }
        if pid == tgid && !kernel && how.libraries {
            // An upgrade is no hurry, and the list of what a large program maps is long.
            let again = self.scan.wrapping_add(pid) % 16 == 0;
            if again {
                let exe = proc.read_link(format!("{place}/exe")).ok();
                let exe = exe.as_ref().map(|exe| exe.as_os_str().as_encoded_bytes());
                if exe.is_some_and(is_deleted) != task.command.deleted {
                    task.command = command(proc, place, &task.comm, kernel);
                }
            }
            if task.outdated.is_none() || again {
                task.outdated = Some(outdated(proc, pid));
            }
        } else {
            task.outdated = None;
        }
        (task.state, task.uid, task.seen) = (stat.state, uid, self.scan);
        let page = self.page;
        task.size = task.counter(23) / 1024;
        task.resident = task.number(24).max(0) as u64 * page;
        if how.needs.has(Needs::DELAYS) {
            task.delay(&mut self.delays, proc, when);
        }
        if pid == tgid {
            task.fill(proc, place, how.needs, when, page);
            if how.needs.has(Needs::GRAPHICS) {
                let mut now = Graphics::read(proc, pid);
                let before = std::mem::take(&mut task.extra.graphics);
                if let Some(now) = &mut now {
                    let mut worked = 0;
                    for (name, time) in &now.engines {
                        let old = before.as_ref().map(|b| &b.engines);
                        let old = old.map(|b| b.iter().find(|e| e.0 == *name).map_or(0, |e| e.1));
                        let more = time.saturating_sub(old.unwrap_or(*time));
                        worked += more;
                        add(&mut self.engines, name, more);
                    }
                    now.share = (worked as f64 / 1e7 / self.span) as f32;
                }
                task.extra.graphics = now;
            }
            return usize::try_from(task.number(20)).ok();
        }
        // A thread shares the program and the memory of its process.
        let process = self.tasks.get(&tgid)?;
        let (command, privileged) = (process.command.clone(), process.privileged);
        let (size, resident, memory) = (process.size, process.resident, process.extra.memory);
        // The files are those of the process, so its threads cannot be told apart.
        let time = process.extra.graphics.as_ref().map(|g| g.time);
        let graphics = time.map(|time| Graphics {
            time,
            ..Graphics::default()
        });
        let task = self.tasks.get_mut(&pid)?;
        (task.command, task.privileged) = (command, privileged);
        (task.size, task.resident) = (size, resident);
        task.extra.memory = [0, memory[1], memory[2]];
        task.extra.graphics = graphics;
        task.fill(proc, place, how.needs, when, page);
        None
    }

    /// Read what other columns need, between two refreshes. `now` is as in `Scan`.
    pub fn complete(&mut self, proc: &Proc, needs: Needs, now: f64) {
        let when = When::Between(now - self.last);
        for task in self.tasks.values_mut().filter(|t| t.gone.is_none()) {
            let place = if task.is_thread() {
                format!("{}/task/{}", task.tgid, task.pid)
            } else {
                task.pid.to_string()
            };
            if needs.has(Needs::DELAYS) {
                task.delay(&mut self.delays, proc, when);
            }
            task.fill(proc, &place, needs, when, self.page);
        }
    }
}

fn command(proc: &Proc, place: &str, comm: &str, kernel: bool) -> Rc<Command> {
    if kernel {
        return Command::new(b"", comm, None).into();
    }
    let raw = proc.text(format!("{place}/cmdline")).unwrap_or_default();
    let exe = proc.read_link(format!("{place}/exe")).ok();
    Command::new(&raw, comm, exe.map(|p| p.to_string_lossy().into_owned())).into()
}

/// Whether code of a file that is gone still runs in a process, other than what never had a
/// name: proc_pid_maps(5).
fn outdated(proc: &Proc, pid: u32) -> bool {
    if proc.native() {
        return false;
    }
    let raw = proc.read(format!("{pid}/maps")).unwrap_or_default();
    raw.split(|&b| b == b'\n').any(|line| {
        let Some(line) = line.strip_suffix(b" (deleted)") else {
            return false;
        };
        let mut fields = line.split(|&b| b == b' ').filter(|f| !f.is_empty());
        let code = fields.nth(1).and_then(|f| f.get(2)) == Some(&b'x');
        let file = fields.nth(2).is_some_and(|inode| inode != b"0");
        let path = fields.next().unwrap_or_default();
        let nameless = [&b"/memfd:"[..], b"/dev/zero", b"/SYSV"];
        code && file && path.starts_with(b"/") && !nameless.iter().any(|n| path.starts_with(n))
    })
}

/// The user whose rights a process has, where its folder does not tell.
fn user(proc: &Proc, pid: impl std::fmt::Display) -> Option<u32> {
    let raw = proc.record(format!("{pid}/status")).ok()?;
    let line = raw
        .split(|&b| b == b'\n')
        .find_map(|l| l.strip_prefix(b"Uid:\t"))?;
    let effective = line.split(|&b| b == b'\t').nth(1)?;
    std::str::from_utf8(effective).ok()?.parse().ok()
}

/// Whether the files are those of HTOP_ROOT, whose IDs are not those of processes here.
pub fn is_saved(proc: &Proc) -> bool {
    !proc.native() && proc.procfs() != Path::new("/proc")
}

/// The user who looks: with another root, whose `self` stands there.
pub fn own_user(proc: &Proc) -> u32 {
    let own = || bu_sys::user_ids().1;
    if !is_saved(proc) {
        return own();
    }
    user(proc, "self").unwrap_or_else(own)
}

/// Whether a process that is not root's has a right of root, or may take one.
fn privileged(proc: &Proc, pid: u32) -> bool {
    let raw = proc.record(format!("{pid}/status")).unwrap_or_default();
    let line = raw
        .split(|&b| b == b'\n')
        .find_map(|l| l.strip_prefix(b"CapPrm:"));
    line.is_some_and(|l| l.trim_ascii().iter().any(|&b| b != b'0'))
}

/// The number after a key at the start of a line.
fn after(text: &[u8], key: &str) -> Option<u64> {
    let mut lines = text.split(|&b| b == b'\n');
    let value = lines.find_map(|line| line.strip_prefix(key.as_bytes()))?;
    let digits = value.trim_ascii().split(|b| !b.is_ascii_digit()).next()?;
    std::str::from_utf8(digits).ok()?.parse().ok()
}

impl Task {
    /// Ask how long it has waited. The counters are of the one thread, so that of a process has
    /// those of its first.
    fn delay(&mut self, delays: &mut Delays, proc: &Proc, when: When) {
        let extra = &mut self.extra;
        let before = extra.delays;
        if when.keeps(before.is_some()) {
            return;
        }
        let elapsed = when.since(&mut extra.late[1], before.is_some());
        let known = !proc.native() && !is_saved(proc);
        extra.delays = known.then(|| delays.of(self.pid)).flatten();
        if let Some(elapsed) = elapsed {
            extra.waited = extra.delays.map(|now| match before {
                Some(old) if elapsed > 0. => std::array::from_fn(|n| {
                    let waited = now[n].wrapping_sub(old[n]) as f64;
                    (waited / 1e7 / elapsed).min(100.) as f32
                }),
                _ => [0.; 3],
            });
        }
    }

    /// Read what the columns need.
    fn fill(&mut self, proc: &Proc, place: &str, needs: Needs, when: When, page: u64) {
        let measured = matches!(when, When::Refresh(_));
        if measured {
            // What nobody looks at now is no start to measure from later.
            if !needs.has(Needs::IO) {
                (self.extra.io, self.extra.rates) = (None, None);
            }
            if !needs.has(Needs::STATUS) {
                self.extra.switches = None;
            }
            if !needs.has(Needs::GRAPHICS) {
                self.extra.graphics = None;
            }
            if !needs.has(Needs::DELAYS) {
                (self.extra.delays, self.extra.waited) = (None, None);
            }
        }
        if needs == Needs::default() {
            return;
        }
        let file = |name: &str| proc.record(format!("{place}/{name}")).ok();
        let string = |raw: Vec<u8>| decode(raw.trim_ascii_end());
        let extra = &mut self.extra;
        if needs.has(Needs::MEMORY) && self.pid == self.tgid {
            // proc_pid_statm(5): size, resident, shared, text, lib, and data.
            let raw = file("statm").unwrap_or_default();
            let text = String::from_utf8_lossy(&raw);
            let pages: Vec<u64> = text.split_whitespace().flat_map(str::parse).collect();
            let at = |n| pages.get(n).map_or(0, |p: &u64| p * page);
            extra.memory = [at(2), at(3), at(5)];
            // Those in the record are an estimate since Linux 6.2, and not in whole pages.
            if let [all, resident, ..] = pages[..] {
                (self.size, self.resident) = (all * page, resident * page);
            }
        }
        if needs.has(Needs::IO) && !when.keeps(extra.io.is_some()) {
            const KEYS: [&str; 7] = [
                "rchar:",
                "wchar:",
                "syscr:",
                "syscw:",
                "read_bytes:",
                "write_bytes:",
                "cancelled_write_bytes:",
            ];
            let before = extra.io;
            let elapsed = when.since(&mut extra.late[0], before.is_some());
            extra.io = file("io")
                .filter(|raw| !raw.is_empty())
                .map(|raw| KEYS.map(|key| after(&raw, key).unwrap_or(0)));
            if let Some(elapsed) = elapsed {
                extra.rates = extra.io.map(|now| match before {
                    Some(old) if elapsed > 0. => {
                        [4, 5].map(|n| now[n].saturating_sub(old[n]) as f64 / elapsed)
                    }
                    _ => [0.; 2],
                });
            }
        }
        if needs.has(Needs::CGROUP) {
            // cgroups(7): number:controllers:path. The unified one is the last.
            extra.cgroup = proc.read(format!("{place}/cgroup")).ok().and_then(|raw| {
                let line = raw.trim_ascii_end().split(|&b| b == b'\n').next_back()?;
                line.splitn(3, |&b| b == b':').last().map(decode)
            });
        }
        if needs.has(Needs::OOM) {
            extra.oom = file("oom_score").and_then(|raw| string(raw).parse().ok());
        }
        if needs.has(Needs::PRIORITY) && !is_saved(proc) {
            // ioprio_get(2): 1 is a single process or thread.
            extra.io_priority = bu_sys::klog::ioprio(1, self.pid, None).ok();
        }
        if needs.has(Needs::SHARES) {
            extra.shares = file("smaps_rollup")
                .filter(|raw| !raw.is_empty())
                .map(|raw| ["Pss:", "Swap:", "SwapPss:"].map(|key| after(&raw, key).unwrap_or(0)));
        }
        if needs.has(Needs::STATUS) {
            let raw = file("status").unwrap_or_default();
            let count = |key| after(&raw, key);
            let voluntary = count("voluntary_ctxt_switches:");
            let all = voluntary.map(|n| n + count("nonvoluntary_ctxt_switches:").unwrap_or(0));
            extra.switches = all.map(|now| match extra.switches {
                Some((old, last)) if !measured => (old, last),
                Some((old, _)) => (now, now.saturating_sub(old)),
                None => (now, 0),
            });
            let text = String::from_utf8_lossy(&raw);
            let ids: Option<Vec<u32>> = text
                .lines()
                .find_map(|line| line.strip_prefix("NSpid:"))
                .map(|ids| ids.split_whitespace().flat_map(str::parse).collect());
            extra.in_container = ids.as_ref().map(|ids| ids.len() > 1);
            extra.vpid = ids.and_then(|ids| ids.last().copied());
        }
        if needs.has(Needs::LABEL) {
            let raw = proc.read(format!("{}/attr/current", self.tgid)).ok();
            extra.label = raw.map(string).filter(|s| !s.is_empty());
        }
        if needs.has(Needs::FOLDER) {
            let link = proc.read_link(format!("{place}/cwd")).ok();
            extra.cwd = link.map(|p| decode(p.as_os_str().as_encoded_bytes()));
        }
        if needs.has(Needs::AUTOGROUP) {
            let group = proc.autogroup(self.tgid);
            extra.autogroup = group.map(|(id, nice)| (id as i64, nice as i64));
        }
        if needs.has(Needs::LIBRARIES) {
            extra.libraries = proc.maps(self.tgid).ok().map(|maps| {
                // Files that some part of can run are the program and its libraries.
                let code = |m: &bu_proc::Mapping| m.permissions.get(2) == Some(&b'x');
                let files: std::collections::HashSet<_> = maps
                    .iter()
                    .filter(|m| m.inode != 0 && code(m))
                    .map(|m| (m.device, m.inode))
                    .collect();
                maps.iter()
                    .filter(|m| files.contains(&(m.device, m.inode)))
                    .map(|m| (m.end - m.start) / 1024)
                    .sum()
            });
            extra.libraries = extra.libraries.filter(|&size| size > 0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base(raw: &str, exe: Option<&str>) -> String {
        let command = Command::new(raw.as_bytes(), "comm", exe.map(String::from));
        command.text[command.base].into()
    }

    /// A process 7 with a thread 8 in a made-up proc(5). Its time is that of both.
    struct World(std::path::PathBuf);
    impl World {
        fn new(name: &str) -> Self {
            let name = format!("htop-{name}-{}", std::process::id());
            let world = Self(std::env::temp_dir().join(name));
            for id in [7, 8] {
                std::fs::create_dir_all(world.0.join(format!("proc/7/task/{id}"))).unwrap();
            }
            std::fs::write(world.0.join("proc/7/status"), "Uid:\t0\t0\t0\t0\n").unwrap();
            world
        }
        fn write(&self, first: u64, second: u64) {
            for (place, id, time) in [
                ("", 7, first + second),
                ("task/7/", 7, first),
                ("task/8/", 8, second),
            ] {
                // The fields from the 14th to the 22nd: times, priority, nice, threads, and start.
                let text = format!(
                    "{id} (x) S 1 7 7 0 -1 0 0 0 0 0 {time} 0 0 0 20 0 2 0 5{}",
                    " 0".repeat(20)
                );
                std::fs::write(self.0.join(format!("proc/7/{place}stat")), text).unwrap();
            }
        }
        fn exe(&self, to: &str) {
            for place in ["", "task/7/"] {
                let link = self.0.join(format!("proc/7/{place}exe"));
                let _ = std::fs::remove_file(&link);
                std::os::unix::fs::symlink(to, link).unwrap();
            }
        }
    }
    impl Drop for World {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn what_a_process_did_before_is_not_of_this_refresh() {
        let world = World::new("table");
        let proc = Proc::new(&world.0);
        let mut table = Table::default();
        let mut now = 0.;
        let mut read = |table: &mut Table, threads| {
            now += 1.;
            let how = Scan {
                no_containers: false,
                threads,
                needs: Needs::default(),
                ticks: 100.,
                limit: 400.,
                now,
                linger: None,
                names: false,
                libraries: true,
            };
            table.read(&proc, &how);
        };
        let cpu = |table: &Table, id| table.tasks[&id].cpu;
        world.exe("/bin/x");
        world.write(3000, 5000);
        read(&mut table, false);
        world.write(3010, 5000);
        read(&mut table, false);
        assert_eq!(cpu(&table, 7), 10.);
        // The thread that comes into view is an old one. The process has another counter now.
        read(&mut table, true);
        assert_eq!(cpu(&table, 7), 10.);
        assert!(cpu(&table, 8).is_nan());
        world.write(3010, 5020);
        read(&mut table, true);
        assert_eq!((cpu(&table, 7), cpu(&table, 8)), (0., 20.));
        read(&mut table, false);
        assert_eq!(cpu(&table, 7), 0.);

        assert!(!table.tasks[&7].command.deleted);
        world.exe("/bin/x (deleted)");
        (0..16).for_each(|_| read(&mut table, false));
        assert!(table.tasks[&7].command.deleted);

        let task = table.tasks.get_mut(&7).unwrap();
        task.set_nice(5);
        assert_eq!((task.number(18), task.number(19)), (25, 5));
    }

    #[test]
    fn a_column_shown_between_two_refreshes_measures_the_right_time() {
        let world = World::new("between");
        world.write(0, 0);
        let proc = Proc::new(&world.0);
        let mut table = Table::default();
        let mut refresh = |table: &mut Table, needs, now, bytes: u64| {
            let text = format!("read_bytes: {bytes}\nwrite_bytes: 0\n");
            std::fs::write(world.0.join("proc/7/io"), text).unwrap();
            let how = Scan {
                no_containers: false,
                threads: false,
                needs,
                ticks: 100.,
                limit: 400.,
                now,
                linger: None,
                names: false,
                libraries: false,
            };
            table.read(&proc, &how);
            table.tasks[&7].extra.rates.map(|rates| rates[0])
        };
        let (none, io) = (Needs::default(), Needs(Needs::IO));
        refresh(&mut table, none, 10., 0);
        // The column comes at 13, and at 14 another one too: 200 bytes in two seconds, not in five.
        table.complete(&proc, io, 13.);
        table.complete(&proc, io, 14.);
        assert_eq!(refresh(&mut table, io, 15., 200), Some(100.));
        // Counters that are known stay those of the refresh.
        std::fs::write(world.0.join("proc/7/io"), "read_bytes: 900\n").unwrap();
        table.complete(&proc, io, 19.);
        assert_eq!(refresh(&mut table, io, 20., 1200), Some(200.));
    }

    #[test]
    fn a_first_thread_with_a_number_of_its_own_is_no_row_beside_its_process() {
        // As on Breenix: the threads of process 7 are 20, 21, and 22, and that of process 21 is 40.
        let root = std::env::temp_dir().join(format!("htop-apart-{}", std::process::id()));
        let write = |place: &str, id: u32, threads: u32| {
            let folder = root.join("proc").join(place);
            std::fs::create_dir_all(&folder).unwrap();
            let text = format!(
                "{id} (x) R 1 7 7 0 -1 0 0 0 0 0 9 0 0 0 20 0 {threads} 0 5{}",
                " 0".repeat(20)
            );
            std::fs::write(folder.join("stat"), text).unwrap();
            std::fs::write(folder.join("status"), "Uid:\t0\t0\t0\t0\n").unwrap();
        };
        write("7", 7, 3);
        write("7/task/20", 20, 3);
        write("7/task/21", 21, 3);
        write("7/task/22", 22, 3);
        write("21", 21, 1);
        write("21/task/40", 40, 1);
        let mut table = Table::default();
        for now in [1., 2., 3.] {
            let how = Scan {
                no_containers: false,
                threads: true,
                needs: Needs::default(),
                ticks: 100.,
                limit: 400.,
                now,
                linger: None,
                names: false,
                libraries: false,
            };
            table.read(&Proc::new(&root), &how);
            let mut rows: Vec<_> = table.tasks.values().map(|t| (t.pid, t.tgid)).collect();
            rows.sort_unstable();
            assert_eq!(rows, [(7, 7), (21, 21), (22, 7)]);
            assert_eq!(table.counts[..3], [2, 2, 0]);
        }
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn the_name_of_the_program_is_found_in_the_command_line() {
        for (raw, exe, name) in [
            (
                "/usr/bin/python3\0/srv/x.py\0",
                Some("/usr/bin/python3.13"),
                "python3",
            ),
            ("-bash\0", Some("/usr/bin/bash"), "-bash"),
            ("sshd: /usr/sbin/sshd -D [listener]\0", None, "sshd"),
            (
                "/opt/My App/code\0--type=x\0",
                Some("/opt/My App/code"),
                "code",
            ),
            ("/usr/bin/a:b\0c\0", Some("/usr/bin/a:b"), "a:b"),
            ("/usr/lib/e/e --x=/usr/bin/y\0", Some("/usr/lib/e/e"), "e"),
            ("/tmp/\u{65e5}/\u{672c}\0", None, "\u{672c}"),
            ("\0\0", None, "comm"),
        ] {
            assert_eq!(base(raw, exe), name, "{raw:?}");
        }
        let command = Command::new(
            b"/opt/old\0a\tb\0\0",
            "old",
            Some("/opt/old (deleted)".into()),
        );
        assert_eq!(command.text, "/opt/old a\u{fffd}b");
        assert_eq!(command.exe.as_deref(), Some("/opt/old"));
        assert!(command.deleted);
    }
}
