//! The columns: their numbers in htoprc, names, titles, and values.
use crate::{
    cells::{Line, Style},
    cgroup,
    number::{self, Colors},
    process::{Extra, Task},
    settings::{Opt, Settings},
    theme::{El, Theme},
};
use bu_time::{Timestamp, Zone};
use std::{borrow::Cow, cmp::Ordering, ops::Range};

pub struct Field {
    /// The number of the column in an htoprc that lists numbers.
    pub id: u16,
    pub name: &'static str,
    /// The title. A `#` stands for the room that process IDs need on this system.
    pub title: &'static str,
    pub about: &'static str,
    /// Whether the largest value comes first when the list is sorted by it.
    pub largest_first: bool,
}
const fn field(
    id: u16,
    name: &'static str,
    title: &'static str,
    largest_first: bool,
    about: &'static str,
) -> Field {
    Field {
        id,
        name,
        title,
        about,
        largest_first,
    }
}
pub const PID: u16 = 0;
pub const COMMAND: u16 = 1;
pub const STATE: u16 = 2;
pub const PPID: u16 = 3;
pub const PGRP: u16 = 4;
pub const SESSION: u16 = 5;
pub const TTY: u16 = 6;
pub const TPGID: u16 = 7;
pub const MINFLT: u16 = 9;
pub const CMINFLT: u16 = 10;
pub const MAJFLT: u16 = 11;
pub const CMAJFLT: u16 = 12;
pub const UTIME: u16 = 13;
pub const STIME: u16 = 14;
pub const CUTIME: u16 = 15;
pub const CSTIME: u16 = 16;
pub const PRIORITY: u16 = 17;
pub const NICE: u16 = 18;
pub const STARTTIME: u16 = 20;
pub const PROCESSOR: u16 = 37;
pub const M_VIRT: u16 = 38;
pub const M_RESIDENT: u16 = 39;
pub const M_SHARE: u16 = 40;
pub const M_TRS: u16 = 41;
pub const M_DRS: u16 = 42;
pub const M_LRS: u16 = 43;
pub const ST_UID: u16 = 45;
pub const PERCENT_CPU: u16 = 46;
pub const PERCENT_MEM: u16 = 47;
pub const USER: u16 = 48;
pub const TIME: u16 = 49;
pub const NLWP: u16 = 50;
pub const TGID: u16 = 51;
pub const PERCENT_NORM_CPU: u16 = 52;
pub const ELAPSED: u16 = 53;
pub const SCHEDULERPOLICY: u16 = 54;
pub const CTID: u16 = 99;
pub const VPID: u16 = 100;
pub const VXID: u16 = 101;
pub const RCHAR: u16 = 102;
pub const WCHAR: u16 = 103;
pub const SYSCR: u16 = 104;
pub const SYSCW: u16 = 105;
pub const RBYTES: u16 = 106;
pub const WBYTES: u16 = 107;
pub const CNCLWB: u16 = 108;
pub const IO_READ_RATE: u16 = 109;
pub const IO_WRITE_RATE: u16 = 110;
pub const IO_RATE: u16 = 111;
pub const CGROUP: u16 = 112;
pub const OOM: u16 = 113;
pub const IO_PRIORITY: u16 = 114;
pub const PERCENT_CPU_DELAY: u16 = 115;
pub const PERCENT_IO_DELAY: u16 = 116;
pub const PERCENT_SWAP_DELAY: u16 = 117;
pub const M_PSS: u16 = 118;
pub const M_SWAP: u16 = 119;
pub const M_PSSWP: u16 = 120;
pub const CTXT: u16 = 121;
pub const SECATTR: u16 = 122;
pub const COMM: u16 = 123;
pub const EXE: u16 = 124;
pub const CWD: u16 = 125;
pub const AUTOGROUP_ID: u16 = 126;
pub const AUTOGROUP_NICE: u16 = 127;
pub const CCGROUP: u16 = 128;
pub const CONTAINER: u16 = 129;
pub const M_PRIV: u16 = 130;
pub const GPU_TIME: u16 = 131;
pub const GPU_PERCENT: u16 = 132;
pub const ISCONTAINER: u16 = 133;
/// In the order that the setup screen offers them in.
#[rustfmt::skip]
pub const FIELDS: [Field; 71] = [
    field(PID, "PID", "#PID ", false, "ID of the process or thread"),
    field(COMMAND, "Command", "Command ", false, "Command line (it takes the rest of the row, so put it last)"),
    field(STATE, "STATE", "S ", false, "State: R runs, S sleeps, D waits for a disk, I is idle, T is stopped, t is traced, Z is a zombie"),
    field(PPID, "PPID", "#PPID ", false, "ID of the parent"),
    field(PGRP, "PGRP", "#PGRP ", false, "Process group"),
    field(SESSION, "SESSION", "#SID ", false, "Session"),
    field(TTY, "TTY", "TTY      ", false, "Terminal it belongs to"),
    field(TPGID, "TPGID", "#TPGID ", false, "Process group in the foreground of its terminal"),
    field(MINFLT, "MINFLT", "     MINFLT ", true, "Page faults served from memory"),
    field(CMINFLT, "CMINFLT", "    CMINFLT ", true, "Page faults served from memory, of children that ended"),
    field(MAJFLT, "MAJFLT", "     MAJFLT ", true, "Page faults that had to read a disk"),
    field(CMAJFLT, "CMAJFLT", "    CMAJFLT ", true, "Page faults that had to read a disk, of children that ended"),
    field(UTIME, "UTIME", " UTIME+  ", true, "Processor time in its own code"),
    field(STIME, "STIME", " STIME+  ", true, "Processor time in the kernel for it"),
    field(CUTIME, "CUTIME", " CUTIME+ ", true, "Processor time in their own code, of children that ended"),
    field(CSTIME, "CSTIME", " CSTIME+ ", true, "Processor time in the kernel, of children that ended"),
    field(PRIORITY, "PRIORITY", "PRI ", false, "Priority as the kernel sees it"),
    field(NICE, "NICE", " NI ", false, "Nice value: a higher one gives way to the others"),
    field(STARTTIME, "STARTTIME", "START ", false, "When it started"),
    field(PROCESSOR, "PROCESSOR", "CPU ", false, "Processor it ran on last"),
    field(M_VIRT, "M_VIRT", " VIRT ", true, "Address space in use"),
    field(M_RESIDENT, "M_RESIDENT", "  RES ", true, "Memory in use now"),
    field(M_SHARE, "M_SHARE", "  SHR ", true, "Memory in use that others can share"),
    field(M_TRS, "M_TRS", " CODE ", true, "Memory for code"),
    field(M_DRS, "M_DRS", " DATA ", true, "Memory for data and stack"),
    field(M_LRS, "M_LRS", "  LIB ", true, "Memory for libraries, added up from its map"),
    field(ST_UID, "ST_UID", "  UID ", false, "User ID"),
    field(PERCENT_CPU, "PERCENT_CPU", " CPU% ", true, "Share of one processor since the last refresh"),
    field(PERCENT_MEM, "PERCENT_MEM", "MEM% ", true, "Share of the memory of the system"),
    field(USER, "USER", "USER       ", false, "User, or the user ID where it has no name"),
    field(TIME, "TIME", "  TIME+  ", true, "Processor time in all"),
    field(NLWP, "NLWP", "NLWP ", true, "Threads"),
    field(TGID, "TGID", "#TGID ", false, "ID of the process that a thread belongs to"),
    field(PERCENT_NORM_CPU, "PERCENT_NORM_CPU", "NCPU% ", true, "Share of all processors since the last refresh"),
    field(ELAPSED, "ELAPSED", "ELAPSED  ", false, "How long it has been there"),
    field(SCHEDULERPOLICY, "SCHEDULERPOLICY", "SCHED ", false, "How the kernel schedules it"),
    field(CTID, "CTID", " CTID    ", false, "OpenVZ container"),
    field(VPID, "VPID", "#VPID ", false, "Process ID inside its container"),
    field(VXID, "VXID", " VXID ", false, "VServer context"),
    field(RCHAR, "RCHAR", "RCHAR ", true, "Bytes it asked to read"),
    field(WCHAR, "WCHAR", "WCHAR ", true, "Bytes it asked to write"),
    field(SYSCR, "SYSCR", "  READ_SYSC ", true, "Calls of read(2)"),
    field(SYSCW, "SYSCW", " WRITE_SYSC ", true, "Calls of write(2)"),
    field(RBYTES, "RBYTES", " IO_R ", true, "Bytes read from a disk"),
    field(WBYTES, "WBYTES", " IO_W ", true, "Bytes written to a disk"),
    field(CNCLWB, "CNCLWB", " IO_C ", true, "Bytes that it had written and then dropped before they reached a disk"),
    field(IO_READ_RATE, "IO_READ_RATE", "  DISK READ ", true, "Bytes read from a disk in a second"),
    field(IO_WRITE_RATE, "IO_WRITE_RATE", " DISK WRITE ", true, "Bytes written to a disk in a second"),
    field(IO_RATE, "IO_RATE", "   DISK R/W ", true, "Bytes read from and written to a disk in a second"),
    field(CGROUP, "CGROUP", "CGROUP (raw) ", false, "Control group"),
    field(OOM, "OOM", " OOM ", true, "How likely the kernel ends it when memory runs out"),
    field(IO_PRIORITY, "IO_PRIORITY", "IO ", false, "Priority for disks"),
    field(PERCENT_CPU_DELAY, "PERCENT_CPU_DELAY", "CPUD% ", true, "Share of the time it waited for a processor"),
    field(PERCENT_IO_DELAY, "PERCENT_IO_DELAY", " IOD% ", true, "Share of the time it waited for a disk"),
    field(PERCENT_SWAP_DELAY, "PERCENT_SWAP_DELAY", "SWPD% ", true, "Share of the time it waited for swap"),
    field(M_PSS, "M_PSS", "  PSS ", true, "Memory in use, with each shared page divided among those that share it"),
    field(M_SWAP, "M_SWAP", " SWAP ", true, "Memory that is in swap"),
    field(M_PSSWP, "M_PSSWP", " PSSWP ", true, "Memory that is in swap, with each shared page divided among those that share it"),
    field(CTXT, "CTXT", " CTXT ", true, "Context switches since the last refresh"),
    field(SECATTR, "SECATTR", "Security Attribute ", false, "Security label, such as that of SELinux or AppArmor"),
    field(COMM, "COMM", "COMM            ", false, "Short name that the kernel keeps"),
    field(EXE, "EXE", "EXE             ", false, "File name of the program"),
    field(CWD, "CWD", "CWD                       ", false, "Working directory"),
    field(AUTOGROUP_ID, "AUTOGROUP_ID", "AGRP", false, "Autogroup"),
    field(AUTOGROUP_NICE, "AUTOGROUP_NICE", " ANI", false, "Nice value of its autogroup"),
    field(CCGROUP, "CCGROUP", "CGROUP (compressed) ", false, "Control group, shortened to what tells it apart"),
    field(CONTAINER, "CONTAINER", "CONTAINER ", false, "Container, guessed from the control group"),
    field(M_PRIV, "M_PRIV", " PRIV ", true, "Memory in use that is not shared"),
    field(GPU_TIME, "GPU_TIME", "GPU_TIME ", true, "Time on a graphics processor"),
    field(GPU_PERCENT, "GPU_PERCENT", " GPU% ", true, "Share of a graphics processor since the last refresh"),
    field(ISCONTAINER, "ISCONTAINER", "CONT ", false, "Whether it runs in a container"),
];

pub fn get(id: u16) -> &'static Field {
    // Every number in use comes from the table.
    FIELDS.iter().find(|f| f.id == id).unwrap_or(&FIELDS[0])
}
pub fn named(name: &str) -> Option<u16> {
    FIELDS.iter().find(|f| f.name == name).map(|f| f.id)
}
/// Whether macOS and FreeBSD tell the values of a column. They have no more than these.
fn is_native(id: u16) -> bool {
    matches!(
        id,
        PID..=TPGID | MINFLT | MAJFLT | UTIME | STIME | PRIORITY | NICE | STARTTIME | M_VIRT
            | M_RESIDENT | ST_UID | PERCENT_CPU..=PERCENT_NORM_CPU | ELAPSED | COMM..=CWD
    )
}
/// The columns that have values on this system.
pub fn offered(native: bool) -> impl Iterator<Item = &'static Field> {
    FIELDS.iter().filter(move |f| !native || is_native(f.id))
}
/// A column by its number in the file.
pub fn numbered(number: i32) -> Option<u16> {
    FIELDS
        .iter()
        .map(|f| f.id)
        .find(|&id| i32::from(id) == number)
}

/// What the values are shown with.
pub struct View<'a> {
    pub theme: &'a Theme,
    pub settings: &'a Settings,
    pub colors: Colors,
    pub names: &'a bu_proc::Names,
    /// Our own user.
    pub user: u32,
    pub pid_width: usize,
    /// Memory in KiB, and the processors.
    pub memory: u64,
    pub processors: usize,
    /// Now and the start of the system, in seconds since 1970.
    pub now: f64,
    pub boot: i64,
    pub zone: &'a Zone,
    /// The widths of the columns that are as wide as their longest value.
    pub widths: Widths,
    pub ascii: bool,
}
/// Of `CGROUP`, `CCGROUP`, `CONTAINER`, and `SECATTR`.
#[derive(Clone, Copy, Default)]
pub struct Widths([usize; 4]);
impl Widths {
    fn index(id: u16) -> Option<usize> {
        [CGROUP, CCGROUP, CONTAINER, SECATTR]
            .iter()
            .position(|&f| f == id)
    }
    /// The longest values of the columns in view.
    pub fn of<'a>(columns: &[u16], tasks: impl Iterator<Item = &'a Task>) -> Self {
        let mut widths = Self::default();
        let used: Vec<_> = columns
            .iter()
            .filter_map(|&c| Some((c, Self::index(c)?)))
            .collect();
        if used.is_empty() {
            return widths;
        }
        for &(id, n) in &used {
            widths.0[n] = get(id).title.len() - 1;
        }
        for task in tasks {
            for &(id, n) in &used {
                let text = task.extra.text(id);
                widths.0[n] = widths.0[n].max(text.map_or(3, |t| columns_of(&t)));
            }
        }
        widths
    }
    fn get(&self, id: u16) -> usize {
        Self::index(id).map_or(0, |n| self.0[n])
    }
}

/// Columns on the screen.
pub fn columns_of(text: &str) -> usize {
    text.chars()
        .map(bu_locale::wcwidth)
        .map(|w| w.max(0) as usize)
        .sum()
}
/// Text in a column of its own: cut where it is too long.
fn padded(line: &mut Line, text: &str, width: usize, style: Style) {
    let mut used = 0;
    for c in text.chars() {
        let own = bu_locale::wcwidth(c).max(0) as usize;
        if used + own > width {
            break;
        }
        used += own;
        line.0.push((c, style));
    }
    line.push(&" ".repeat(width - used + 1), style);
}

impl Extra {
    fn text(&self, id: u16) -> Option<Cow<'_, str>> {
        match id {
            CGROUP => self.cgroup.as_deref().map(Cow::from),
            CCGROUP => self.cgroup.as_deref().map(|g| cgroup::short(g).into()),
            CONTAINER => self.cgroup.as_deref().map(|g| cgroup::container(g).into()),
            _ => self.label.as_deref().map(Cow::from),
        }
    }
}

impl View<'_> {
    pub fn title(&self, id: u16) -> String {
        if id == COMMAND && self.settings.on(Opt::ShowMergedCommand) {
            return "Command (merged) ".into();
        }
        let title = get(id).title;
        match title.strip_prefix('#') {
            Some(name) => format!("{name:>0$}", self.pid_width + 1),
            None if Widths::index(id).is_some() => {
                format!("{:1$} ", title.trim_end(), self.widths.get(id))
            }
            None => title.into(),
        }
    }

    fn part(&self, el: El) -> Style {
        self.theme.get(el)
    }

    /// Add the value of a column to a line.
    pub fn value(&self, line: &mut Line, id: u16, task: &Task, guide: &str) {
        let c = &self.colors;
        let extra = &task.extra;
        let kib = |n: u64| Some(n / 1024);
        let right = |line: &mut Line, n: i64, width: usize| {
            line.push(&format!("{n:width$} "), c.plain);
        };
        // Of the processes of other users, macOS keeps the counters to itself.
        let counted = |id| {
            matches!(
                id,
                MINFLT
                    ..=STIME
                        | M_VIRT
                        | M_RESIDENT
                        | PERCENT_CPU
                        | PERCENT_MEM
                        | TIME
                        | NLWP
                        | PERCENT_NORM_CPU
            )
        };
        let hidden = || task.number(20) == 0 && counted(id);
        if self.settings.native && (!is_native(id) || hidden()) {
            let width = columns_of(&self.title(id)).saturating_sub(1);
            return line.push(&format!("{:>width$} ", "N/A"), c.zero);
        }
        match id {
            PID => right(line, task.pid.into(), self.pid_width),
            PPID => right(line, task.parent_shown(), self.pid_width),
            PGRP => right(line, task.number(5), self.pid_width),
            SESSION => right(line, task.number(6), self.pid_width),
            TPGID => right(line, task.number(8), self.pid_width),
            VPID => right(line, extra.vpid.unwrap_or(0).into(), self.pid_width),
            TGID => {
                let style = if task.is_thread() { c.plain } else { c.zero };
                line.push(&format!("{:1$} ", task.tgid, self.pid_width), style);
            }
            STATE => {
                let (letter, el) = match task.state {
                    s @ (b'R' | b't') => (s, El::Running),
                    s @ (b'S' | b'I') => (s, El::Shadow),
                    s @ (b'D' | b'Z' | b'T' | b'X') => (s, El::Blocked),
                    b'P' => (b'B', El::Blocked),
                    _ => (b'?', El::Text),
                };
                line.push(&format!("{} ", char::from(letter)), self.part(el));
                if let Some(space) = line.0.last_mut() {
                    space.1 = c.plain;
                }
            }
            TTY => match task.number(7) as u32 {
                0 => padded(line, "(no tty)", 8, c.zero),
                tty => padded(line, &bu_proc::terminal(tty), 8, c.plain),
            },
            MINFLT => number::count(line, Some(task.counter(10)), c),
            CMINFLT => number::count(line, Some(task.counter(11)), c),
            MAJFLT => number::count(line, Some(task.counter(12)), c),
            CMAJFLT => number::count(line, Some(task.counter(13)), c),
            UTIME => number::time(line, task.counter(14), c),
            STIME => number::time(line, task.counter(15), c),
            CUTIME => number::time(line, task.counter(16), c),
            CSTIME => number::time(line, task.counter(17), c),
            TIME => number::time(line, task.ticks(), c),
            PRIORITY => match task.number(18) {
                ..=-100 => line.push(" RT ", c.plain),
                n => right(line, n, 3),
            },
            NICE | AUTOGROUP_NICE => {
                let nice = match id {
                    NICE => Some(task.number(19)),
                    _ => extra.autogroup.map(|g| g.1),
                };
                let style = match nice {
                    Some(i64::MIN..=-1) => self.part(El::NiceHigh),
                    Some(1..) => self.part(El::NiceLow),
                    _ => c.zero,
                };
                line.push(&nice.map_or("N/A ".into(), |n| format!("{n:3} ")), style);
            }
            AUTOGROUP_ID => match extra.autogroup {
                Some((id, _)) => right(line, id, 4),
                None => line.push(" N/A ", c.zero),
            },
            STARTTIME => line.push(&format!("{} ", self.started(task)), c.plain),
            ELAPSED => {
                let elapsed = self.now - self.boot as f64 - task.counter(22) as f64 / 100.;
                number::time(line, (elapsed.max(0.) * 100.) as u64, c);
            }
            PROCESSOR => {
                let first = i64::from(self.settings.on(Opt::CpuCountFromOne));
                right(line, task.number(39) + first, 3);
            }
            M_VIRT => number::size(line, Some(task.size), c),
            M_RESIDENT => number::size(line, Some(task.resident), c),
            M_SHARE => number::size(line, Some(extra.memory[0]), c),
            M_TRS => number::size(line, Some(extra.memory[1]), c),
            M_DRS => number::size(line, Some(extra.memory[2]), c),
            M_LRS => number::size(line, extra.libraries, c),
            M_PRIV => number::size(line, Some(task.private()), c),
            M_PSS => number::size(line, extra.shares.map(|s| s[0]), c),
            M_SWAP => number::size(line, extra.shares.map(|s| s[1]), c),
            M_PSSWP => number::size(line, extra.shares.map(|s| s[2]), c),
            ST_UID => right(line, task.uid.into(), 5),
            USER => {
                let name = self.names.get(task.uid);
                let name = name.map(|n| String::from_utf8_lossy(&n).into_owned());
                let style = match task.uid {
                    _ if task.privileged => self.part(El::Privileged),
                    uid if uid == self.user => c.plain,
                    _ => c.zero,
                };
                padded(line, &name.unwrap_or(task.uid.to_string()), 10, style);
            }
            PERCENT_CPU => number::percent(line, Some(task.cpu), 5, c),
            PERCENT_NORM_CPU => {
                number::percent(line, Some(task.cpu / self.processors as f32), 5, c);
            }
            PERCENT_MEM => number::percent(line, Some(self.share(task)), 4, c),
            NLWP => {
                let style = if task.number(20) == 1 {
                    c.zero
                } else {
                    c.plain
                };
                line.push(&format!("{:4} ", task.number(20)), style);
            }
            SCHEDULERPOLICY => line.push(&format!("{:<5} ", self.policy(task)), c.plain),
            CTID => padded(line, "", 8, c.plain),
            VXID => right(line, 0, 5),
            RCHAR | WCHAR | RBYTES | WBYTES | CNCLWB => {
                let n = [RCHAR, WCHAR, SYSCR, SYSCW, RBYTES, WBYTES, CNCLWB]
                    .iter()
                    .position(|&f| f == id)
                    .unwrap_or(0);
                number::size(line, extra.io.and_then(|io| kib(io[n])), c);
            }
            SYSCR => number::count(line, extra.io.map(|io| io[2]), c),
            SYSCW => number::count(line, extra.io.map(|io| io[3]), c),
            IO_READ_RATE => number::rate(line, extra.rates.map(|r| r[0]), c),
            IO_WRITE_RATE => number::rate(line, extra.rates.map(|r| r[1]), c),
            IO_RATE => number::rate(line, extra.rates.map(|r| r[0] + r[1]), c),
            CGROUP | CCGROUP | CONTAINER | SECATTR => {
                let text = extra.text(id).unwrap_or("N/A".into());
                padded(line, &text, self.widths.get(id), c.plain);
            }
            OOM => match extra.oom {
                Some(n) => right(line, n as i64, 4),
                None => line.push(" N/A ", c.zero),
            },
            IO_PRIORITY => {
                let (text, style) = self.io_priority(task);
                line.push(&format!("{text} "), style);
            }
            PERCENT_CPU_DELAY | PERCENT_IO_DELAY | PERCENT_SWAP_DELAY => {
                let waited = extra.waited.map(|w| w[usize::from(id - PERCENT_CPU_DELAY)]);
                number::percent(line, waited, 5, c);
            }
            CTXT => {
                let new = extra.switches.map_or(0, |s| s.1);
                line.push(&format!("{new:5} "), c.plain);
            }
            COMM => {
                let el = if task.is_thread() {
                    El::ThreadComm
                } else {
                    El::Comm
                };
                padded(line, &task.comm, 15, self.part(el));
            }
            EXE => match task.command.exe.as_deref().filter(|_| !task.is_thread()) {
                None => padded(line, "N/A", 15, c.zero),
                Some(exe) => {
                    let el = self.replaced(task).unwrap_or(El::BaseName);
                    let name = exe.rsplit('/').next().unwrap_or(exe);
                    padded(line, name, 15, self.part(el));
                }
            },
            CWD => match &extra.cwd {
                None => padded(line, "N/A", 25, c.zero),
                Some(cwd) => padded(line, cwd, 25, c.plain),
            },
            GPU_TIME => number::nanoseconds(line, extra.graphics.as_ref().map(|g| g.time), c),
            GPU_PERCENT => number::percent(line, extra.graphics.as_ref().map(|g| g.share), 5, c),
            ISCONTAINER => match extra.in_container {
                None => line.push("N/A  ", c.zero),
                Some(true) => line.push("YES  ", c.plain),
                Some(false) => line.push("NO   ", c.plain),
            },
            _ => {
                line.push(guide, self.part(El::Tree));
                self.command(line, task);
            }
        }
    }

    fn started(&self, task: &Task) -> String {
        let start = self.boot + (task.counter(22) / 100) as i64;
        let now = self.now as i64;
        let show = |time, format| {
            let time = Timestamp::new(time, 0).and_then(|t| self.zone.format(t, format));
            time.unwrap_or_default()
        };
        const DAY: i64 = 86_400;
        match now - start {
            ..DAY => show(start, "%R"),
            age if age < 364 * DAY => show(start, "%b%d"),
            _ => show(start, " %Y"),
        }
    }
    fn share(&self, task: &Task) -> f32 {
        task.resident as f32 * 100. / self.memory.max(1) as f32
    }
    fn policy(&self, task: &Task) -> &'static str {
        // sched(7).
        match task.number(41) {
            0 => "OTHER",
            1 => "FIFO",
            2 => "RR",
            3 => "BATCH",
            4 => "ISO",
            5 => "IDLE",
            6 => "EDF",
            7 => "EXT",
            _ => "???",
        }
    }
    /// ioprio_set(2): a class, and a level in it. Without one the nice value counts.
    fn io_priority(&self, task: &Task) -> (String, Style) {
        let plain = self.colors.plain;
        let Some(priority) = task.extra.io_priority else {
            return ("??".into(), plain);
        };
        let level = priority & 7;
        match priority >> 13 {
            0 => (format!("B{}", (task.number(19) + 20) / 5), plain),
            1 => (format!("R{level}"), self.part(El::NiceHigh)),
            2 => (format!("B{level}"), plain),
            3 => ("id".into(), self.part(El::NiceLow)),
            _ => ("??".into(), plain),
        }
    }

    /// The mark of a process whose program or one of whose libraries has been replaced.
    fn replaced(&self, task: &Task) -> Option<El> {
        if !self.settings.on(Opt::HighlightDeletedExe) || task.is_thread() {
            None
        } else if task.command.deleted {
            Some(El::Large)
        } else {
            (task.outdated == Some(true)).then_some(El::Outdated)
        }
    }

    /// The command line, with the program and the short name that the kernel keeps where the
    /// settings ask for them.
    fn command(&self, line: &mut Line, task: &Task) {
        let on = |option| self.settings.on(option);
        let command = &*task.command;
        let thread = task.is_thread() || task.kernel;
        let plain = match thread && on(Opt::HighlightThreads) {
            true => self.part(El::Thread),
            false => self.colors.plain,
        };
        let base = match (on(Opt::HighlightBaseName), task.is_thread()) {
            (false, _) => None,
            (_, true) => Some(self.part(El::ThreadBase)),
            (_, false) => (!task.kernel).then(|| self.part(El::BaseName)),
        };
        let deleted = self.replaced(task).map(|el| self.part(el));
        let separator = self.part(El::Separator);
        let bar = if self.ascii { "|" } else { "\u{2502}" };
        let paths = on(Opt::ShowProgramPath);
        let own = if task.kernel { El::Thread } else { El::Comm };

        // The arguments, from the name of the program on, or with the path before it.
        let mut text = Piece {
            text: &command.text,
            base: command.base.clone(),
        };
        let merged = on(Opt::ShowMergedCommand);
        let names = on(Opt::ShowThreadNames);
        if task.is_thread() {
            // The name of a thread says more than that of its program, unless it is the same.
            let named = (merged || names) && !text.name().starts_with(task.comm.as_str());
            if named {
                line.push(&task.comm, self.part(El::ThreadComm));
                if !merged {
                    return;
                }
                line.push(bar, separator);
            }
            return text.push(line, self, paths, plain, base, None);
        }
        let exe = command.exe.as_deref().filter(|_| merged);
        let Some(exe) = exe else {
            return text.push(line, self, paths, plain, deleted.or(base), None);
        };
        let start = exe.rfind('/').map_or(0, |n| n + 1);
        let program = Piece {
            text: exe,
            base: start..exe.len(),
        };
        let comm = self.part(own);
        // The kernel keeps 15 bytes of the name.
        let mut shown = program.name().get(..task.comm.len()) == Some(task.comm.as_str())
            && (program.name().len() == task.comm.len() || task.comm.len() == 15);
        let look = deleted.or(base).or(shown.then_some(comm));
        program.push(line, self, paths, plain, look, None);
        // Arguments that begin with the program don't say it again.
        let first = command.text.get(..command.base.end).unwrap_or_default();
        let after = &command.text[first.len()..];
        let same = on(Opt::StripExeFromCmdline)
            && (first == exe || first == program.name())
            && (after.is_empty() || after.starts_with(' '));
        let mut found = None;
        if !shown && on(Opt::FindCommInCmdline) {
            found = find(&command.text, &task.comm);
        }
        shown |= found.is_some();
        if !shown {
            line.push(bar, separator);
            line.push(&task.comm, comm);
        }
        if same {
            text.text = &command.text[command.base.end..];
            text.base = 0..0;
            found = found.and_then(|n| n.checked_sub(command.base.end));
            if !shown && !text.text.is_empty() {
                line.push(bar, separator);
            }
        } else {
            line.push(bar, separator);
        }
        let found = found.map(|n| (n..n + task.comm.len(), comm));
        text.push(line, self, true, plain, None, found);
    }

    /// Which of two processes comes first where the smallest value does.
    pub fn compare(&self, id: u16, a: &Task, b: &Task) -> Ordering {
        let number = |n: usize| a.number(n).cmp(&b.number(n));
        let counter = |n: usize| a.counter(n).cmp(&b.counter(n));
        let started = |t: &Task| t.counter(22) / 100;
        let by = |f: fn(&Extra) -> Option<u64>| f(&a.extra).cmp(&f(&b.extra));
        let io = |n: usize| {
            let value = |t: &Task| t.extra.io.map(|io| io[n]);
            value(a).cmp(&value(b))
        };
        let rate = |f: fn([f64; 2]) -> f64| {
            let value = |t: &Task| t.extra.rates.map_or(-1., f);
            value(a).total_cmp(&value(b))
        };
        match id {
            PID => a.pid.cmp(&b.pid),
            STATE => state_rank(a.state).cmp(&state_rank(b.state)),
            PPID => a.parent_shown().cmp(&b.parent_shown()),
            PGRP => number(5),
            SESSION => number(6),
            TTY => {
                let name = |t: &Task| match t.number(7) as u32 {
                    0 => (true, String::new()),
                    tty => (false, bu_proc::terminal(tty)),
                };
                name(a).cmp(&name(b))
            }
            TPGID => number(8),
            MINFLT => counter(10),
            CMINFLT => counter(11),
            MAJFLT => counter(12),
            CMAJFLT => counter(13),
            UTIME => counter(14),
            STIME => counter(15),
            CUTIME => counter(16),
            CSTIME => counter(17),
            TIME => a.ticks().cmp(&b.ticks()),
            PRIORITY => number(18),
            NICE => number(19),
            NLWP => number(20),
            // In whole seconds. Those that began together are in the order of their numbers.
            STARTTIME => started(a).cmp(&started(b)).then(a.pid.cmp(&b.pid)),
            ELAPSED => started(b).cmp(&started(a)).then(a.pid.cmp(&b.pid)),
            PROCESSOR => number(39),
            SCHEDULERPOLICY => number(41),
            M_VIRT => a.size.cmp(&b.size),
            M_RESIDENT | PERCENT_MEM => a.resident.cmp(&b.resident),
            M_SHARE => a.extra.memory[0].cmp(&b.extra.memory[0]),
            M_TRS => a.extra.memory[1].cmp(&b.extra.memory[1]),
            M_DRS => a.extra.memory[2].cmp(&b.extra.memory[2]),
            M_PRIV => a.private().cmp(&b.private()),
            M_LRS => by(|e| e.libraries),
            M_PSS => by(|e| e.shares.map(|s| s[0])),
            M_SWAP => by(|e| e.shares.map(|s| s[1])),
            M_PSSWP => by(|e| e.shares.map(|s| s[2])),
            CTXT => by(|e| e.switches.map(|s| s.1)),
            OOM => by(|e| e.oom),
            PERCENT_CPU_DELAY | PERCENT_IO_DELAY | PERCENT_SWAP_DELAY => {
                let n = usize::from(id - PERCENT_CPU_DELAY);
                let waited = |t: &Task| t.extra.waited.map_or(-1., |w| w[n]);
                waited(a).total_cmp(&waited(b))
            }
            GPU_TIME => by(|e| e.graphics.as_ref().map(|g| g.time)),
            GPU_PERCENT => {
                let share = |t: &Task| t.extra.graphics.as_ref().map_or(-1., |g| g.share);
                share(a).total_cmp(&share(b))
            }
            VPID => by(|e| e.vpid.map(u64::from)),
            ISCONTAINER => by(|e| e.in_container.map(u64::from)),
            ST_UID => a.uid.cmp(&b.uid),
            USER => self.names.get(a.uid).cmp(&self.names.get(b.uid)),
            PERCENT_CPU | PERCENT_NORM_CPU => {
                let known = |cpu: f32| if cpu.is_nan() { -1. } else { cpu };
                known(a.cpu).total_cmp(&known(b.cpu))
            }
            TGID => a.tgid.cmp(&b.tgid),
            RCHAR => io(0),
            WCHAR => io(1),
            SYSCR => io(2),
            SYSCW => io(3),
            RBYTES => io(4),
            WBYTES => io(5),
            CNCLWB => io(6),
            IO_READ_RATE => rate(|r| r[0]),
            IO_WRITE_RATE => rate(|r| r[1]),
            IO_RATE => rate(|r| r[0] + r[1]),
            IO_PRIORITY => a.extra.io_priority.cmp(&b.extra.io_priority),
            AUTOGROUP_ID => a.extra.autogroup.cmp(&b.extra.autogroup),
            AUTOGROUP_NICE => {
                let nice = |t: &Task| t.extra.autogroup.map(|g| g.1);
                nice(a).cmp(&nice(b))
            }
            CGROUP | CCGROUP | CONTAINER | SECATTR => a.extra.text(id).cmp(&b.extra.text(id)),
            CWD => a.extra.cwd.cmp(&b.extra.cwd),
            COMM => a.comm.cmp(&b.comm),
            EXE => {
                let name = |t: &Task| {
                    let exe = t.command.exe.as_ref().filter(|_| !t.is_thread());
                    exe.map(|e| e.rsplit('/').next().map(String::from))
                };
                name(a).cmp(&name(b))
            }
            COMMAND => a.command.text.cmp(&b.command.text),
            _ => Ordering::Equal,
        }
    }
}
fn state_rank(state: u8) -> usize {
    b"RDPTtZXIS"
        .iter()
        .position(|&s| s == state)
        .map_or(0, |n| n + 1)
}
/// Where a short name is in the arguments, as one of them or the last part of a path.
fn find(text: &str, comm: &str) -> Option<usize> {
    text.match_indices(comm).map(|m| m.0).find(|&n| {
        let (before, after) = (&text[..n], &text[n + comm.len()..]);
        before
            .chars()
            .next_back()
            .is_none_or(|c| c == '/' || c == ' ')
            && (after.is_empty() || after.starts_with(' ') || comm.len() == 15)
    })
}

/// A path or a command line, and the name in it.
struct Piece<'a> {
    text: &'a str,
    base: Range<usize>,
}
/// Where a distribution keeps its programs.
const DISTRIBUTION: [&str; 16] = [
    "/bin/",
    "/lib/",
    "/lib32/",
    "/lib64/",
    "/libx32/",
    "/sbin/",
    "/usr/bin/",
    "/usr/lib/",
    "/usr/lib32/",
    "/usr/lib64/",
    "/usr/libexec/",
    "/usr/libx32/",
    "/usr/local/bin/",
    "/usr/local/lib/",
    "/usr/local/sbin/",
    "/usr/sbin/",
];
impl Piece<'_> {
    fn name(&self) -> &str {
        &self.text[self.base.clone()]
    }
    fn push(
        &self,
        line: &mut Line,
        view: &View,
        path: bool,
        plain: Style,
        base: Option<Style>,
        found: Option<(Range<usize>, Style)>,
    ) {
        let start = if path { 0 } else { self.base.start };
        let shadow = path && view.settings.on(Opt::ShadowDistributionPath);
        let common = DISTRIBUTION
            .iter()
            .find(|d| shadow && self.text.starts_with(**d));
        let common = common.map_or(0, |d| d.len());
        for (n, c) in self.text.char_indices().skip_while(|&(n, _)| n < start) {
            let style = match (&found, base) {
                (Some((range, style)), _) if range.contains(&n) => *style,
                (_, Some(style)) if self.base.contains(&n) => style,
                _ if n < common => view.part(El::ShadowBase),
                _ => plain,
            };
            line.0.push((c, style));
        }
    }
}
