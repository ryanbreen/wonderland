//! pidstat(1): what each process or thread did.
use super::*;
use bu_proc::{Names, Stat, Status};
use bu_regex::Regex;
use look::{Ink, Kind, Look};
use source::{missing, processors, span, ticks, Live, Source};
use std::{cell::RefCell, process::Command};

/// The reports in the order that they are shown.
const REPORTS: &[u8] = b"ursdwvR";

#[derive(Default)]
pub(super) struct Options {
    /// The letters of the reports.
    reports: Vec<u8>,
    task: bool,
    child: bool,
    /// One line for all reports, for scripts.
    line: bool,
    epoch: bool,
    /// Divide the CPU use by the number of processors.
    share: bool,
    arguments: bool,
    threads: bool,
    names: bool,
    human: bool,
    dec: usize,
    user: Option<Vec<u8>>,
    /// -p, with nothing in it for ALL.
    pids: Option<BTreeSet<u32>>,
    command: Option<Regex>,
    process: Option<Regex>,
    run: Vec<OsString>,
    numbers: Vec<u32>,
}
impl Options {
    pub fn parse(args: Vec<OsString>) -> Result<Self> {
        let mut o = Self {
            dec: 2,
            ..Self::default()
        };
        let pattern = |text: &[u8]| {
            Regex::new_bytes(text, Default::default()).map_err(|_| {
                let text = String::from_utf8_lossy(text);
                io::Error::other(format!("{text}: invalid regular expression"))
            })
        };
        let mut every = false;
        let mut args = args.into_iter().peekable();
        while let Some(arg) = args.next() {
            let mut take = || args.next().ok_or_else(bad);
            match arg.as_bytes() {
                b"-C" => o.command = Some(pattern(take()?.as_bytes())?),
                b"-G" => o.process = Some(pattern(take()?.as_bytes())?),
                b"-p" => {
                    let pids = o.pids.get_or_insert_default();
                    for id in take()?.as_bytes().split(|&b| b == b',') {
                        match id {
                            b"ALL" => every = true,
                            b"SELF" => _ = pids.insert(std::process::id()),
                            _ => {
                                _ = pids
                                    .insert(parse(id).ok().filter(|&id| id > 0).ok_or_else(bad)?)
                            }
                        }
                    }
                }
                b"-T" => match take()?.as_bytes() {
                    b"TASK" => o.task = true,
                    b"CHILD" => o.child = true,
                    b"ALL" => (o.task, o.child) = (true, true),
                    _ => return Err(bad()),
                },
                b"-U" => {
                    o.names = true;
                    let name = args.next_if(|name| {
                        let name = name.as_bytes();
                        !name.starts_with(b"-") && !name.iter().all(u8::is_ascii_digit)
                    });
                    o.user = name.map(|name| name.as_bytes().to_vec()).or(o.user);
                }
                b"-e" => {
                    o.run = args.by_ref().collect();
                    if o.run.is_empty() {
                        return Err(bad());
                    }
                }
                b"--human" => o.human = true,
                word @ (b"--dec=0" | b"--dec=1" | b"--dec=2") => {
                    o.dec = usize::from(word[6] - b'0')
                }
                [b'-', flags @ ..] if !flags.is_empty() => {
                    for flag in flags {
                        match flag {
                            _ if REPORTS.contains(flag) => o.reports.push(*flag),
                            b'H' => o.epoch = true,
                            b'h' => o.line = true,
                            b'I' => o.share = true,
                            b'l' => o.arguments = true,
                            b't' => o.threads = true,
                            b'U' => o.names = true,
                            _ => return Err(bad()),
                        }
                    }
                }
                word if !word.is_empty() && word.iter().all(u8::is_ascii_digit) => {
                    o.numbers.push(parse(word)?)
                }
                _ => return Err(bad()),
            }
        }
        if every {
            o.pids = Some(BTreeSet::new());
        }
        if o.reports.is_empty() {
            o.reports.push(b'u');
        }
        o.task |= !o.child;
        if !o.task && !o.reports.iter().any(|r| matches!(r, b'u' | b'r')) {
            return Err(io::Error::other(
                "-T CHILD has only the reports of -u and -r",
            ));
        }
        if o.numbers.len() > 2
            || o.numbers.get(1) == Some(&0)
            || o.numbers.len() == 2 && o.numbers[0] == 0
        {
            return Err(bad());
        }
        Ok(o)
    }
    fn has(&self, report: u8) -> bool {
        self.reports.contains(&report)
    }
}

/// A process, one of its threads or none for the process as a whole, and when it began.
type Key = (u32, Option<u32>, i128);
/// The counters of a task, in the order of `Counter`.
type Counters = [u64; 16];
#[derive(Clone, Copy)]
enum Counter {
    User,
    System,
    Guest,
    Wait,
    ChildUser,
    ChildSystem,
    ChildGuest,
    Faults,
    MajorFaults,
    ChildFaults,
    ChildMajorFaults,
    Read,
    Written,
    Cancelled,
    /// Voluntary switches. The others follow.
    Switches,
    Delay = 15,
}
use Counter::*;
struct Task {
    counters: Counters,
    forced: u64,
    /// The virtual and the resident size and those of the stack in kB, the threads, and
    /// the descriptors.
    gauges: [i64; 6],
    /// The gauges of all readings added together, and how many there were.
    sums: ([i64; 6], i64),
    processor: Option<i128>,
    policy: [i128; 2],
    uid: u32,
    name: Vec<u8>,
    /// The process's name, for a thread that -C chose without its process.
    owner: Option<Vec<u8>>,
    /// Whether the system lets us see the transfers.
    io: bool,
    wait: bool,
}
type Tasks = BTreeMap<Key, Task>;
struct Reading {
    time: u64,
    ticks: u64,
    /// What all processors did, idle time included, for -I.
    work: u64,
    tasks: Tasks,
}

fn value(status: &Status, k: &[u8]) -> u64 {
    let first = status.get(k).and_then(|v| words(v).next());
    first.and_then(|v| parse(v).ok()).unwrap_or(0)
}
fn matches(re: &Option<Regex>, name: &[u8]) -> Result<bool> {
    match re {
        Some(r) => r.is_match_bytes(name).map_err(|_| bad()),
        None => Ok(true),
    }
}

pub(super) struct View {
    o: Options,
    look: Look,
    cpus: usize,
    memory: u64,
    uid: Option<u32>,
    names: Names,
    /// The processes that -p or -e chose. The others are not looked at.
    pids: RefCell<Option<BTreeSet<u32>>>,
}
impl View {
    pub fn new(o: Options, look: Look, p: &Proc) -> Result<Self> {
        supported(&o, p)?;
        let uid = match &o.user {
            None => None,
            Some(name) => Some(p.user_id(name)?.ok_or_else(|| {
                let name = String::from_utf8_lossy(name);
                io::Error::other(format!("{name}: no such user"))
            })?),
        };
        let memory = match o.has(b'r') {
            true => p.meminfo()?.get(b"MemTotal".as_slice()).copied(),
            false => Some(0),
        };
        let pids = o.pids.clone().filter(|pids| !pids.is_empty());
        Ok(Self {
            cpus: processors(p)?,
            memory: memory.ok_or_else(invalid)?,
            uid,
            names: p.names(false),
            pids: RefCell::new(pids),
            o,
            look,
        })
    }
    /// The tasks of this moment, with the gauges of `last` added to theirs.
    fn read(&self, source: &dyn Source, last: Option<&Reading>) -> Result<Reading> {
        let p = source.proc();
        let mut tasks = Tasks::new();
        let mut pids = self.pids.borrow_mut();
        let stats = match &*pids {
            None => p.select(|_| true)?,
            Some(pids) => {
                let found = pids.iter().map(|&pid| p.stat(pid));
                let gone = |e: &io::Error| e.kind() == io::ErrorKind::NotFound;
                let found = found.filter(|s| !s.as_ref().is_err_and(gone));
                found.collect::<Result<_>>()?
            }
        };
        if let Some(pids) = &mut *pids {
            // One that is not there now is not looked for again.
            *pids = stats.iter().map(|s| s.pid).collect();
        }
        for stat in stats {
            let pid = stat.pid;
            if !matches(&self.o.process, &stat.comm)? {
                continue;
            }
            // A process can end between two of its files.
            let Ok(status) = p.status(pid) else { continue };
            let uid = value(&status, b"Uid") as u32;
            if self.uid.is_some_and(|id| id != uid) {
                continue;
            }
            let own = matches(&self.o.command, &stat.comm)?;
            let comm = stat.comm.clone();
            if own {
                let key = (pid, None, stat.field(22).unwrap_or(0));
                let task = self.task(p, pid, None, &stat, &status, uid);
                tasks.extend(task.map(|task| (key, task)));
            }
            if !self.o.threads {
                continue;
            }
            for tid in p.tasks(pid).unwrap_or_default() {
                let Ok(stat) = p.task_stat(pid, tid) else {
                    continue;
                };
                if !matches(&self.o.command, &stat.comm)? {
                    continue;
                }
                let status = p.read(format!("{pid}/task/{tid}/status"));
                let status = status.and_then(Status::parse);
                let key = (pid, Some(tid), stat.field(22).unwrap_or(0));
                let status = status.unwrap_or_default();
                let task = self.task(p, pid, Some(tid), &stat, &status, uid);
                let Some(mut task) = task else {
                    continue;
                };
                task.owner = (!own).then(|| comm.clone());
                tasks.insert(key, task);
            }
        }
        // The averages are those of the intervals, so the first reading is not in them.
        for (key, task) in tasks.iter_mut().filter(|_| last.is_some()) {
            let last = last.and_then(|last| last.tasks.get(key));
            let (sums, count) = last.map_or(([0; 6], 0), |task| task.sums);
            task.sums = (
                std::array::from_fn(|i| sums[i].saturating_add(task.gauges[i])),
                count + 1,
            );
        }
        let work = match self.o.share {
            true => p
                .system_stat()?
                .first()
                .map_or(0, |(_, times)| times.iter().take(8).sum()),
            false => 0,
        };
        Ok(Reading {
            time: source.now()?,
            ticks: ticks(p)?,
            work,
            tasks,
        })
    }
    /// A task with its counters. One whose stack we may not look at has no size to report,
    /// and is in no report beside that of the stacks.
    fn task(
        &self,
        p: &Proc,
        pid: u32,
        tid: Option<u32>,
        stat: &Stat,
        status: &Status,
        uid: u32,
    ) -> Option<Task> {
        let folder = match tid {
            None => pid.to_string(),
            Some(tid) => format!("{pid}/task/{tid}"),
        };
        let read = |file: &str| p.read(format!("{folder}/{file}"));
        let field = |i| stat.field(i).unwrap_or(0);
        let mut counters = Counters::default();
        for (counter, i) in [
            (User, 14),
            (System, 15),
            (Guest, 43),
            (ChildUser, 16),
            (ChildSystem, 17),
            (ChildGuest, 44),
            (Faults, 10),
            (MajorFaults, 12),
            (ChildFaults, 11),
            (ChildMajorFaults, 13),
            (Delay, 42),
        ] {
            counters[counter as usize] = field(i).try_into().unwrap_or(0);
        }
        counters[Switches as usize] = value(status, b"voluntary_ctxt_switches");
        let mut gauges = [0; 6];
        let kb = |n: i128| i64::try_from(n / 1024).unwrap_or(0);
        gauges[0] = kb(field(23));
        gauges[1] = kb(field(24).saturating_mul(p.page().into()));
        let mut wait = false;
        if self.o.has(b'u') {
            let data = read("schedstat").unwrap_or_default();
            let ns: Option<u64> = words(&data).nth(1).and_then(|n| parse(n).ok());
            if let Some(ns) = ns {
                // In hundredths of a second, like the times beside it.
                counters[Wait as usize] = ns / 10_000_000;
                wait = true;
            }
        }
        if self.o.has(b's') {
            let data = read("smaps").ok()?;
            let mut stack = lines(&data).skip_while(|line| !line.ends_with(b"[stack]"));
            stack.next();
            for line in stack.take_while(|line| line[0].is_ascii_uppercase()) {
                let mut words = words(line);
                let i = match words.next() {
                    Some(b"Size:") => 2,
                    Some(b"Referenced:") => 3,
                    _ => continue,
                };
                gauges[i] = words.next().and_then(|n| parse(n).ok()).unwrap_or(0);
            }
        }
        let mut io = false;
        if self.o.has(b'd') {
            if let Ok(data) = read("io") {
                io = true;
                for line in lines(&data) {
                    let mut words = words(line);
                    let counter = match words.next() {
                        Some(b"read_bytes:") => Read,
                        Some(b"write_bytes:") => Written,
                        Some(b"cancelled_write_bytes:") => Cancelled,
                        _ => continue,
                    };
                    let n = words.next().and_then(|n| parse(n).ok());
                    counters[counter as usize] = n.unwrap_or(0);
                }
            }
        }
        if self.o.has(b'v') {
            gauges[4] = field(20) as i64;
            // A thread shares the descriptors of its process.
            gauges[5] = match tid {
                Some(_) => -1,
                None => p
                    .entries(format!("{pid}/fd"))
                    .map_or(-1, |list| list.len() as i64),
            };
        }
        let mut name = Vec::new();
        if self.o.arguments && tid.is_none() {
            name = p.cmdline(pid).unwrap_or_default().join(&b' ');
        }
        if name.is_empty() {
            name = stat.comm.clone();
        }
        Some(Task {
            counters,
            forced: value(status, b"nonvoluntary_ctxt_switches"),
            gauges,
            sums: ([0; 6], 0),
            processor: stat.field(39).filter(|_| !p.native()),
            policy: match p.native() && self.o.has(b'R') {
                true => host_policy(pid, tid),
                false => [field(40), field(41)],
            },
            uid,
            name,
            owner: None,
            io,
            wait,
        })
    }
    /// The reports of one interval. The averages are those of all `readings`.
    fn print(
        &self,
        w: &mut impl Write,
        now: &Reading,
        old: Option<&Reading>,
        times: [&str; 2],
        averages: Option<u32>,
        heading: bool,
    ) -> Result<()> {
        let (o, look) = (&self.o, &self.look);
        let dt = span(now.ticks, old.map_or(0, |old| old.ticks));
        let work = span(now.work, old.map_or(0, |old| old.work));
        let span = [dt, if o.share { work } else { dt }];
        let chosen = |child: bool| {
            let shown = REPORTS
                .iter()
                .filter(move |r| !child || matches!(r, b'u' | b'r'));
            shown
                .filter(|r| o.has(**r))
                .map(move |&r| (r, child))
                .collect::<Vec<_>>()
        };
        let mut tables = Vec::new();
        for child in [false, true] {
            if if child { o.child } else { o.task } {
                tables.push(chosen(child));
            }
        }
        if !o.line {
            // The two tables of a report follow one another.
            tables = tables
                .concat()
                .into_iter()
                .map(|report| vec![report])
                .collect();
            tables.sort_by_key(|table| REPORTS.iter().position(|&r| r == table[0].0));
        }
        for table in tables {
            if heading {
                let time = if o.line { "# Time" } else { times[0] };
                write!(w, "\n{time:<11}")?;
                write!(w, "{}", if o.names { "     USER" } else { "   UID" })?;
                write!(
                    w,
                    "{}",
                    if o.threads {
                        "      TGID       TID"
                    } else {
                        "       PID"
                    }
                )?;
                for &(report, child) in &table {
                    let cells =
                        self.cells(report, child, &Counters::default(), None, span, averages);
                    for cell in cells {
                        write!(w, " {:>width$}", cell.heading, width = cell.width)?;
                    }
                }
                writeln!(w, "  Command")?;
            }
            for (key, task) in &now.tasks {
                let before = old.and_then(|old| old.tasks.get(key));
                let zero = Counters::default();
                let past = before.map_or(&zero, |task| &task.counters);
                let mut change: Counters =
                    std::array::from_fn(|i| task.counters[i].saturating_sub(past[i]));
                // What we could not see before is not of this interval.
                let [io, wait] = task.seen(before);
                for (seen, counters) in [(io, &[Read, Written, Cancelled][..]), (wait, &[Wait])] {
                    for &counter in counters.iter().filter(|_| !seen) {
                        change[counter as usize] = 0;
                    }
                }
                let show = o.pids.is_some()
                    || !o.run.is_empty()
                    || table
                        .iter()
                        .any(|&(report, child)| task.active(report, child, &change, before));
                if !show {
                    continue;
                }
                write!(w, "{:<11}", times[1])?;
                match o.names.then(|| self.names.get(task.uid)).flatten() {
                    Some(name) => look.item(w, 9, &name)?,
                    // As narrow as in the UID column, also below USER.
                    None => look.item(w, 6, task.uid.to_string().as_bytes())?,
                }
                let (pid, tid) = (key.0, key.1);
                match tid {
                    Some(tid) if task.owner.is_some() => {
                        look.paint(w, Ink::Item, format!(" {pid:>9}").as_bytes())?;
                        look.paint(w, Ink::Item, format!(" {tid:>9}").as_bytes())?;
                    }
                    Some(tid) => {
                        look.paint(w, Ink::Item, format!(" {:>9} {tid:>9}", "-").as_bytes())?
                    }
                    None if o.threads => {
                        look.paint(w, Ink::Item, format!(" {pid:>9} {:>9}", "-").as_bytes())?
                    }
                    None => look.paint(w, Ink::Item, format!(" {pid:>9}").as_bytes())?,
                }
                for &(report, child) in &table {
                    let task = Some((task, before));
                    for cell in self.cells(report, child, &change, task, span, averages) {
                        cell.show(w, look)?;
                    }
                }
                let mut name = clean(&task.name);
                if let Some(owner) = &task.owner {
                    let owner = [b"  (", &clean(owner)[..], b")"].concat();
                    look.paint(w, Ink::Number, &owner)?;
                    name.splice(0..0, *b"__");
                } else if tid.is_some() {
                    name.splice(0..0, *b"  |__");
                } else {
                    name.splice(0..0, *b"  ");
                }
                let ink = if tid.is_some() {
                    Ink::Zero
                } else {
                    Ink::Number
                };
                name.push(b'\n');
                look.paint(w, ink, &name)?;
            }
        }
        w.flush()
    }
    /// The columns of a report, without a task for its heading. The task comes with its
    /// older reading.
    fn cells(
        &self,
        report: u8,
        child: bool,
        change: &Counters,
        task: Option<(&Task, Option<&Task>)>,
        [dt, work]: [f64; 2],
        averages: Option<u32>,
    ) -> Vec<Cell> {
        let (o, dec) = (&self.o, self.o.dec);
        let count = |c: Counter| change[c as usize] as f64;
        let rate = |heading, n: f64| {
            Cell::new(
                heading,
                9,
                Kind::Number,
                n / dt,
                format!("{:.dec$}", n / dt),
            )
        };
        let share = |heading, width, n: f64| {
            let text = match o.human {
                true => format!("{n:.*}%", dec.min(1)),
                false => format!("{n:.dec$}"),
            };
            Cell::new(heading, width, Kind::Percent, n, text)
        };
        let whole =
            |heading, width, n: f64| Cell::new(heading, width, Kind::Number, n, format!("{n:.0}"));
        // The averages of what is not a rate are for each reading.
        let gauges = task.map_or([0.; 6], |(task, _)| match (averages, task.sums) {
            (Some(_), (sums, count)) => sums.map(|sum| sum as f64 / count as f64),
            _ => task.gauges.map(|n| n as f64),
        });
        let readings = f64::from(averages.unwrap_or(1));
        let size = |heading, n: f64| {
            let text = if o.human {
                human(n, dec)
            } else {
                format!("{n:.0}")
            };
            Cell::new(heading, 7, Kind::Number, n, text)
        };
        if child {
            let all = |own, children, guest, more| {
                let guest = count(guest) + count(more);
                (count(own) + count(children) - guest).max(0.)
            };
            let guest = count(Guest) + count(ChildGuest);
            return match report {
                b'u' => vec![
                    whole(
                        "usr-ms",
                        9,
                        all(User, ChildUser, Guest, ChildGuest) * 10. / readings,
                    ),
                    whole(
                        "system-ms",
                        9,
                        (count(System) + count(ChildSystem)) * 10. / readings,
                    ),
                    whole("guest-ms", 9, guest * 10. / readings),
                ],
                _ => vec![
                    whole(
                        "minflt-nr",
                        9,
                        (count(Faults) + count(ChildFaults)) / readings,
                    ),
                    whole(
                        "majflt-nr",
                        9,
                        (count(MajorFaults) + count(ChildMajorFaults)) / readings,
                    ),
                ],
            };
        }
        match report {
            b'u' => {
                let mut cells = vec![
                    share("%usr", 7, (count(User) - count(Guest)).max(0.) / dt),
                    share("%system", 7, count(System) / dt),
                    share("%guest", 7, count(Guest) / dt),
                    share("%wait", 7, count(Wait) / dt),
                    share("%CPU", 7, (count(User) + count(System)) / work),
                ];
                if task.is_some_and(|(task, before)| !task.seen(before)[1]) {
                    cells[3].text = "-".into();
                }
                // A task can have run on several processors.
                let processor = task.and_then(|(task, _)| task.processor);
                let text = match processor.filter(|_| averages.is_none()) {
                    Some(n) => n.to_string(),
                    None => "-".into(),
                };
                cells.push(Cell::item("CPU", 5, text));
                cells
            }
            b'r' => vec![
                rate("minflt/s", count(Faults)),
                rate("majflt/s", count(MajorFaults)),
                size("VSZ", gauges[0]),
                size("RSS", gauges[1]),
                share("%MEM", 6, ratio(gauges[1], self.memory as f64) * 100.),
            ],
            b's' => vec![size("StkSize", gauges[2]), size("StkRef", gauges[3])],
            b'd' => {
                let mut cells = Vec::new();
                for (heading, counter) in [
                    ("kB_rd/s", Read),
                    ("kB_wr/s", Written),
                    ("kB_ccwr/s", Cancelled),
                ] {
                    let n = count(counter) / 1024. / dt;
                    cells.push(match task {
                        Some((task, before)) if !task.seen(before)[0] => {
                            Cell::new(heading, 9, Kind::Number, -1., format!("{:.dec$}", -1.))
                        }
                        _ if o.human => Cell::new(heading, 9, Kind::Number, n, human(n, dec)),
                        _ => Cell::new(heading, 9, Kind::Number, n, format!("{n:.dec$}")),
                    });
                }
                cells.push(whole("iodelay", 7, count(Delay) / readings));
                cells
            }
            b'w' => {
                let forced = task.map_or(0, |(task, before)| {
                    let before = before.map_or(0, |task| task.forced);
                    task.forced.saturating_sub(before)
                });
                vec![
                    rate("cswch/s", count(Switches)),
                    rate("nvcswch/s", forced as f64),
                ]
            }
            b'v' => vec![whole("threads", 7, gauges[4]), whole("fd-nr", 7, gauges[5])],
            _ => {
                let [priority, policy] = task.map_or([0; 2], |(task, _)| task.policy);
                let policy = match policy {
                    0 => "NORMAL",
                    1 => "FIFO",
                    2 => "RR",
                    3 => "BATCH",
                    4 => "ISO",
                    5 => "IDLE",
                    6 => "DEADLN",
                    7 => "EXT",
                    UNKNOWN => "-",
                    _ => "?",
                };
                let mut cells = vec![match priority {
                    UNKNOWN => Cell::new("prio", 4, Kind::Count, 0., "-".into()),
                    n => whole("prio", 4, n as f64),
                }];
                cells.push(Cell::new("policy", 6, Kind::Count, 0., policy.into()));
                cells
            }
        }
    }
}
impl Task {
    /// Whether the transfers and the time that it waited were there to see in both readings.
    fn seen(&self, before: Option<&Self>) -> [bool; 2] {
        [
            self.io && before.is_none_or(|task| task.io),
            self.wait && before.is_none_or(|task| task.wait),
        ]
    }
    /// Whether a report has something to say about the task.
    fn active(&self, report: u8, child: bool, change: &Counters, before: Option<&Task>) -> bool {
        let any = |list: &[Counter]| list.iter().any(|&c| change[c as usize] > 0);
        let gauges = before.map_or([0; 6], |task| task.gauges);
        let moved = |range: std::ops::Range<usize>| gauges[range.clone()] != self.gauges[range];
        match (report, child) {
            (b'u', false) => any(&[User, System]),
            (b'u', true) => any(&[User, System, ChildUser, ChildSystem]),
            (b'r', false) => any(&[Faults, MajorFaults]) || moved(0..2),
            (b'r', true) => any(&[Faults, MajorFaults, ChildFaults, ChildMajorFaults]),
            (b's', _) => moved(2..4),
            (b'd', _) => any(&[Read, Written, Cancelled]),
            (b'w', _) => any(&[Switches]) || before.map_or(0, |task| task.forced) != self.forced,
            (b'v', _) => moved(4..6),
            _ => {
                let old = before.map_or([0; 2], |task| task.policy);
                self.policy != [UNKNOWN; 2] && self.policy != old
            }
        }
    }
}
/// A size in kB with the unit that suits it.
fn human(kb: f64, dec: usize) -> String {
    let dec = dec.min(1);
    if kb != 0. && kb < 1. || kb == 0. {
        return format!("{:.dec$}B", kb * 1024.);
    }
    let mut n = kb;
    let mut unit = 'k';
    for next in "MGTP".chars() {
        if n < 1024. {
            break;
        }
        (n, unit) = (n / 1024., next);
    }
    format!("{n:.dec$}{unit}")
}
struct Cell {
    heading: &'static str,
    width: usize,
    kind: Option<Kind>,
    value: f64,
    text: String,
}
impl Cell {
    fn new(heading: &'static str, width: usize, kind: Kind, value: f64, text: String) -> Self {
        Self {
            heading,
            width,
            kind: Some(kind),
            value,
            text,
        }
    }
    fn item(heading: &'static str, width: usize, text: String) -> Self {
        Self {
            kind: None,
            ..Self::new(heading, width, Kind::Count, 0., text)
        }
    }
    fn show(&self, w: &mut impl Write, look: &Look) -> Result<()> {
        let text = format!(" {:>width$}", self.text, width = self.width);
        match self.kind {
            None => look.paint(w, Ink::Item, text.as_bytes()),
            Some(Kind::Count) => look.paint(w, Ink::Number, text.as_bytes()),
            Some(kind) => look.value(w, kind, self.value, &text),
        }
    }
}
/// A policy or a priority that the system does not tell.
const UNKNOWN: i128 = -1;
/// The priority and the policy of a task. FreeBSD tells them of a process as a whole, by
/// sched_getscheduler(2) and sched_getparam(2), and not of one thread of it. Process 0 is
/// the kernel, and to these calls 0 is the process that asks.
fn host_policy(pid: u32, tid: Option<u32>) -> [i128; 2] {
    let found = || {
        let policy = bu_sys::klog::sched_getscheduler(pid).ok()?;
        // The number that FreeBSD has for an ordinary process is no priority of its policy.
        let priority = match policy {
            0 => 0,
            _ => bu_sys::klog::sched_getparam(pid).ok()?,
        };
        Some([priority.into(), policy.into()])
    };
    let found = if tid.is_none() && pid != 0 {
        found()
    } else {
        None
    };
    found.unwrap_or([UNKNOWN; 2])
}
/// Refuses the reports of what this system does not count.
fn supported(o: &Options, p: &Proc) -> Result<()> {
    let own = std::process::id();
    let there = |file: &str| !p.native() && p.read(format!("{own}/{file}")).is_ok();
    let status = |key: &[u8]| p.status(own).is_ok_and(|status| status.get(key).is_some());
    if o.child && p.native() {
        return Err(missing(p, "-T CHILD, the counters of child processes"));
    }
    for (report, what, found) in [
        (b's', "-s, the use of stacks", there("smaps")),
        (b'd', "-d, the transfers of tasks", there("io")),
        (
            b'w',
            "-w, the switches of tasks",
            status(b"voluntary_ctxt_switches"),
        ),
        (
            b'R',
            "-R, the policies of tasks",
            !p.native() || cfg!(target_os = "freebsd"),
        ),
    ] {
        // A recorded tree does not have this process.
        if o.has(report) && !found && p.stat(own).is_ok() {
            return Err(missing(p, what));
        }
    }
    Ok(())
}

pub(super) fn run(args: Vec<OsString>, w: &mut impl Write) -> Result<u8> {
    let o = Options::parse(args)?;
    let command = o.run.clone();
    let mut source = Live::new(o.numbers.first().copied().unwrap_or(0))?;
    let view = View::new(o, Look::new(), &source.proc)?;
    if let Some((program, args)) = command.split_first() {
        if let Err(e) = source.start(Command::new(program).args(args)) {
            bu_sys::eprintln!(
                "pidstat: {}: {}",
                program.to_string_lossy(),
                bu_diag::file_error(&e)
            );
            return Ok(4);
        }
        // It is in the report together with those of -p. With ALL no list is needed.
        let mut pids = view.pids.borrow_mut();
        if view.o.pids.is_none() {
            *pids = Some(BTreeSet::new());
        }
        if let Some(pids) = &mut *pids {
            pids.extend(source.child());
        }
    }
    let reported = report(&view, &mut source, w);
    let status = source.finish();
    reported.and(status)
}
pub(super) fn report(view: &View, source: &mut dyn Source, w: &mut impl Write) -> Result<()> {
    let (o, look) = (&view.o, &view.look);
    let clock = |time: u64| match o.epoch {
        true => Ok(time.to_string()),
        false => stamp(time, "%T"),
    };
    let first = view.read(source, None)?;
    header(w, &look.date(first.time)?, view.cpus, &live_system()?)?;
    // Without an interval, the program's whole run is one.
    let whole = o.numbers.first().is_none_or(|&n| n == 0);
    if whole && o.run.is_empty() {
        let time = clock(first.time)?;
        return view.print(w, &first, None, [&time, &time], None, true);
    }
    w.flush()?;
    let count = o.numbers.get(1).copied();
    let count = count.unwrap_or(if whole { 1 } else { u32::MAX });
    // One process in one report needs its heading only once.
    let single = !o.run.is_empty() || o.pids.as_ref().is_some_and(|pids| pids.len() == 1);
    let repeated = o.reports.iter().collect::<BTreeSet<_>>().len() > 1 && !o.line
        || o.task && o.child
        || !single;
    let per_heading = readings_per_heading();
    let mut last: Option<Reading> = None;
    let mut readings = 0;
    while readings < count {
        if !source.next()? {
            if last.is_some() {
                writeln!(w)?;
            }
            break;
        }
        let old = last.as_ref().unwrap_or(&first);
        let now = view.read(source, Some(old))?;
        let heading = repeated || readings % per_heading == 0;
        let times = [&clock(old.time)?[..], &clock(now.time)?];
        view.print(w, &now, Some(old), times, None, heading)?;
        if o.run.is_empty() && view.pids.borrow().as_ref().is_some_and(BTreeSet::is_empty) {
            // All that -p named have ended.
            return Ok(());
        }
        last = Some(now);
        readings += 1;
    }
    match last {
        Some(last) if !o.line => {
            let times = ["Average:"; 2];
            view.print(w, &last, Some(&first), times, Some(readings), repeated)
        }
        _ => Ok(()),
    }
}

/// Threads have no policy to report there, and nor has the kernel.
#[cfg(target_os = "freebsd")]
#[test]
fn a_policy_that_freebsd_does_not_tell_is_no_news() {
    let report = |args: &[&str]| {
        let mut out = Vec::new();
        assert_eq!(
            run(args.iter().map(OsString::from).collect(), &mut out).unwrap(),
            0
        );
        String::from_utf8_lossy(&out).into_owned()
    };
    const NONE: &str = "    -      -  ";
    let all = report(&["-R", "-t"]);
    assert!(!all.contains(NONE), "{all}");
    let kernel = report(&["-R", "-p", "ALL"]);
    assert!(kernel.contains(&format!(" 0{NONE}kernel")), "{kernel}");
    let own = report(&["-R", "-p", "SELF"]);
    assert!(own.contains("    0 NORMAL  "), "{own}");
}
