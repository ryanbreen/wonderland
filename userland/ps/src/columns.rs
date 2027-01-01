//! ps(1) standard specifiers. Field numbers refer to proc_pid_stat(5).
use super::{Options, Row};
use bu_bytes::{Charset, Unit};
use std::{
    cmp::Ordering,
    io::{self, Error},
};

// ps(1) standard keywords and C locale minimum widths from bcapture --linux.
type Field = (&'static str, &'static str, usize, bool);
pub const FIELDS: &[Field] = &[
    ("%cpu", "%CPU", 4, false),
    ("%mem", "%MEM", 4, false),
    ("ag_id", "AGID", 5, false),
    ("ag_nice", "AGNI", 4, false),
    ("args", "COMMAND", 27, true),
    ("atime", "TIME", 8, false),
    ("blocked", "BLOCKED", 9, false),
    ("bsdstart", "START", 6, false),
    ("bsdtime", "TIME", 6, false),
    ("c", "C", 2, false),
    ("caught", "CAUGHT", 9, false),
    ("cgname", "CGNAME", 27, true),
    ("cgroup", "CGROUP", 27, true),
    ("cgroupns", "CGROUPNS", 10, false),
    ("class", "CLS", 3, true),
    ("cls", "CLS", 3, false),
    ("cmd", "CMD", 27, true),
    ("comm", "COMMAND", 15, true),
    ("command", "COMMAND", 27, true),
    ("context", "CONTEXT", 31, true),
    ("cp", "CP", 3, false),
    ("cpuid", "CPUID", 5, false),
    ("cputime", "TIME", 8, false),
    ("cputimes", "TIME", 8, false),
    ("cuc", "%CUC", 7, false),
    ("cuu", "%CUU", 6, false),
    ("drs", "DRS", 5, false),
    ("dsiz", "DSIZ", 4, false),
    ("egid", "EGID", 5, false),
    ("egroup", "EGROUP", 8, true),
    ("eip", "EIP", 16, false),
    ("esp", "ESP", 16, false),
    ("etime", "ELAPSED", 11, false),
    ("etimes", "ELAPSED", 7, false),
    ("euid", "EUID", 5, false),
    ("euser", "EUSER", 8, true),
    ("exe", "EXE", 27, true),
    ("f", "F", 1, false),
    ("fgid", "FGID", 5, false),
    ("fgroup", "FGROUP", 8, true),
    ("flag", "F", 1, false),
    ("flags", "F", 1, false),
    ("fname", "COMMAND", 8, true),
    ("fsgid", "FSGID", 5, false),
    ("fsgroup", "FSGROUP", 8, true),
    ("fsuid", "FSUID", 5, false),
    ("fsuser", "FSUSER", 8, true),
    ("fuid", "FUID", 5, false),
    ("fuser", "FUSER", 8, true),
    ("gid", "GID", 5, false),
    ("group", "GROUP", 8, true),
    ("ignored", "IGNORED", 9, false),
    ("intpri", "PRI", 3, false),
    ("ipcns", "IPCNS", 10, false),
    ("label", "LABEL", 31, true),
    ("lastcpu", "C", 3, false),
    ("lim", "LIM", 5, false),
    ("longtname", "TTY", 8, true),
    ("lsession", "SESSION", 11, true),
    ("lstart", "STARTED", 24, false),
    ("luid", "LUID", 5, false),
    ("lwp", "LWP", 7, false),
    ("lxc", "LXC", 8, true),
    ("m_drs", "DRS", 5, false),
    ("m_size", "SIZE", 5, false),
    ("m_trs", "TRS", 5, false),
    ("machine", "MACHINE", 31, true),
    ("maj_flt", "MAJFL", 6, false),
    ("majflt", "MAJFLT", 6, false),
    ("min_flt", "MINFL", 6, false),
    ("minflt", "MINFLT", 6, false),
    ("mntns", "MNTNS", 10, false),
    ("netns", "NETNS", 10, false),
    ("ni", "NI", 3, false),
    ("nice", "NI", 3, false),
    ("nlwp", "NLWP", 4, false),
    ("numa", "NUMA", 4, false),
    ("oom", "OOM", 4, false),
    ("oomadj", "OOMADJ", 5, false),
    ("opri", "PRI", 3, false),
    ("ouid", "OWNER", 5, true),
    ("pagein", "PAGEIN", 6, false),
    ("pcpu", "%CPU", 4, false),
    ("pending", "PENDING", 9, false),
    ("pgid", "PGID", 7, false),
    ("pgrp", "PGRP", 7, false),
    ("pid", "PID", 7, false),
    ("pidns", "PIDNS", 10, false),
    ("pmem", "%MEM", 4, false),
    ("policy", "POL", 3, true),
    ("ppid", "PPID", 7, false),
    ("pri", "PRI", 3, false),
    ("pri_api", "API", 3, false),
    ("pri_bar", "BAR", 3, false),
    ("pri_baz", "BAZ", 3, false),
    ("pri_foo", "FOO", 3, false),
    ("priority", "PRI", 3, false),
    ("psr", "PSR", 3, false),
    ("pss", "PSS", 5, false),
    ("rbytes", "RBYTES", 5, false),
    ("rchars", "RCHARS", 5, false),
    ("rgid", "RGID", 5, false),
    ("rgroup", "RGROUP", 8, true),
    ("rops", "ROPS", 5, false),
    ("rss", "RSS", 5, false),
    ("rssize", "RSS", 5, false),
    ("rsz", "RSZ", 5, false),
    ("rtprio", "RTPRIO", 6, false),
    ("ruid", "RUID", 5, false),
    ("ruser", "RUSER", 8, true),
    ("s", "S", 1, true),
    ("sched", "SCH", 3, false),
    ("seat", "SEAT", 11, true),
    ("sess", "SESS", 7, false),
    ("session", "SESS", 7, false),
    ("sgi_p", "P", 1, false),
    ("sgi_rss", "RSS", 4, true),
    ("sgid", "SGID", 5, false),
    ("sgroup", "SGROUP", 8, true),
    ("sid", "SID", 7, false),
    ("sig", "PENDING", 9, false),
    ("sig_block", "BLOCKED", 9, false),
    ("sig_catch", "CATCHED", 9, false),
    ("sig_ignore", "IGNORED", 9, false),
    ("sig_pend", "SIGNAL", 9, false),
    ("sigcatch", "CAUGHT", 9, false),
    ("sigignore", "IGNORED", 9, false),
    ("sigmask", "BLOCKED", 9, false),
    ("size", "SIZE", 5, false),
    ("slice", "SLICE", 31, true),
    ("spid", "SPID", 7, false),
    ("stackp", "STACKP", 16, false),
    ("start", "STARTED", 8, false),
    ("start_stack", "STACKP", 16, false),
    ("start_time", "START", 5, false),
    ("stat", "STAT", 4, true),
    ("state", "S", 1, true),
    ("stime", "STIME", 5, false),
    ("suid", "SUID", 5, false),
    ("supgid", "SUPGID", 20, true),
    ("supgrp", "SUPGRP", 40, true),
    ("suser", "SUSER", 8, true),
    ("svgid", "SVGID", 5, false),
    ("svgroup", "SVGROUP", 8, true),
    ("svuid", "SVUID", 5, false),
    ("svuser", "SVUSER", 8, true),
    ("sz", "SZ", 5, false),
    ("tgid", "TGID", 7, false),
    ("thcount", "THCNT", 5, false),
    ("tid", "TID", 7, false),
    ("time", "TIME", 8, false),
    ("timens", "TIMENS", 10, false),
    ("times", "TIME", 8, false),
    ("tname", "TTY", 8, true),
    ("tpgid", "TPGID", 7, false),
    ("trs", "TRS", 4, false),
    ("trss", "TRSS", 4, false),
    ("tsig", "PENDING", 9, false),
    ("tsiz", "TSIZ", 4, false),
    ("tt", "TT", 8, true),
    ("tty", "TT", 8, true),
    ("tty4", "TTY", 4, true),
    ("tty8", "TTY", 8, true),
    ("ucmd", "CMD", 15, true),
    ("ucomm", "COMMAND", 15, true),
    ("uid", "UID", 5, false),
    ("uid_hack", "UID", 8, true),
    ("uname", "USER", 8, true),
    ("unit", "UNIT", 31, true),
    ("user", "USER", 8, true),
    ("userns", "USERNS", 10, false),
    ("uss", "USS", 5, false),
    ("util", "C", 2, false),
    ("utsns", "UTSNS", 10, false),
    ("uunit", "UUNIT", 31, true),
    ("vsize", "VSZ", 6, false),
    ("vsz", "VSZ", 6, false),
    ("wbytes", "WBYTES", 5, false),
    ("wcbytes", "WCBYTES", 5, false),
    ("wchan", "WCHAN", 6, true),
    ("wchars", "WCHARS", 5, false),
    ("wname", "WCHAN", 6, true),
    ("wops", "WOPS", 5, false),
    ("zone", "ZONE", 31, true),
];
/// Names that the list L leaves out: obsolete sort fields, preset columns, fields of
/// other systems, and fields newer than the reference. The reference has nothing to show
/// for alarm, cpu, cursig, jobc, re, sl, and tmout either.
const UNLISTED: &[Field] = &[
    ("addr", "ADDR", 4, false),
    ("addr_1", "ADDR", 1, true),
    ("alarm", "ALARM", 5, false),
    ("cmaj_flt", "CMAJFL", 6, false),
    ("cmin_flt", "CMINFL", 6, false),
    ("cpu", "CPU", 3, false),
    ("cstime", "CSTIME", 6, false),
    ("cursig", "CURSIG", 6, false),
    ("cutime", "CUTIME", 6, false),
    ("environ", "ENVIRONMENT", 11, true),
    ("fds", "FDS", 3, false),
    ("jobc", "JOBC", 4, false),
    ("m_dt", "DT", 4, false),
    ("m_lrs", "LIB", 5, false),
    ("m_share", "SHRD", 5, false),
    ("m_swap", "SWAP", 5, false),
    ("nwchan", "WCHAN", 6, false),
    ("re", "RE", 3, false),
    ("share", "SHARE", 5, false),
    ("sl", "SL", 3, false),
    ("tmout", "TMOUT", 5, false),
    ("utime", "UTIME", 6, false),
];
/// An error that ps explains with its usage, as the reference does.
pub fn usage(message: &str) -> io::Error {
    Error::new(io::ErrorKind::InvalidInput, message)
}
/// An error that the reference tells without its name or its usage.
pub fn plain(message: &str) -> io::Error {
    Error::new(io::ErrorKind::Unsupported, message)
}
pub struct Column {
    pub key: String,
    pub header: Vec<u8>,
    pub width: usize,
    pub left: bool,
    /// The places that a mask of signals takes, whatever the width, and 0 for other fields.
    pub mask: usize,
    /// A column of an AIX format keeps its width, and has text of its own around it.
    pub aix: bool,
    pub before: usize,
    /// What stands between this column and the next, where it is not one space.
    pub after: Option<String>,
}
impl Column {
    pub fn list(list: &[u8]) -> io::Result<Vec<Self>> {
        // ps(1) AIX FORMAT DESCRIPTORS, for a list that makes no sense without them.
        Self::standard(list).or_else(|e| match list.contains(&b'%') {
            true => Self::aix(list),
            false => Err(e),
        })
    }

    fn standard(list: &[u8]) -> io::Result<Vec<Self>> {
        let mut result = vec![];
        let apart = |b: &u8| *b == b',' || b.is_ascii_whitespace();
        let mut rest = list;
        loop {
            let end = rest.iter().position(|b| apart(b) || *b == b'=');
            let (key, more) = rest.split_at(end.unwrap_or(rest.len()));
            match key {
                b"" => return Err(usage("improper format list")),
                b"DefSysV" => result.extend(Self::standard(b"pid,tname,time,cmd")?),
                b"DefBSD" => result.extend(Self::standard(b"pid,tname,stat,bsdtime,args")?),
                _ => result.push(Self::new(key)?),
            }
            rest = more;
            if let Some(more) = rest.strip_prefix(b"=") {
                let end = more.iter().position(apart);
                let (title, more) = more.split_at(end.unwrap_or(more.len()));
                let col = result.last_mut().unwrap();
                col.header = title.to_vec();
                col.width = col.width.max(title.len());
                rest = more;
            }
            // One comma or blank stands between two names, and may end the list.
            rest = match rest {
                [] | [_] => return Ok(result),
                [_, more @ ..] => more,
            };
        }
    }

    /// Letters after percent signs, with nothing but spaces around them.
    fn aix(list: &[u8]) -> io::Result<Vec<Self>> {
        let mut result = Vec::<Self>::new();
        let mut rest = list;
        loop {
            let spaces = rest.iter().take_while(|b| **b == b' ').count();
            rest = &rest[spaces..];
            let before = match result.last_mut() {
                Some(last) => {
                    let least = usize::from(!rest.is_empty());
                    last.after = Some(" ".repeat(spaces.max(least)));
                    0
                }
                None => spaces,
            };
            let letter = match rest {
                [] => return Ok(result),
                [b'%', letter, ..] if !matches!(letter, b'%' | b' ') => letter,
                [b'%', ..] => return Err(usage("missing AIX field descriptor")),
                _ => return Err(usage("improper AIX field descriptor")),
            };
            let key = match letter {
                b'C' => "pcpu",
                b'G' => "group",
                b'P' => "ppid",
                b'U' => "user",
                b'a' => "args",
                b'c' => "comm",
                b'g' => "rgroup",
                b'n' => "nice",
                b'p' => "pid",
                b'r' => "pgid",
                b't' => "etime",
                b'u' => "ruser",
                b'x' => "time",
                b'y' => "tname",
                b'z' => "vsz",
                _ => return Err(usage("unknown AIX field descriptor")),
            };
            let mut column = Self::new(key.as_bytes())?;
            (column.aix, column.before) = (true, before);
            result.push(column);
            rest = &rest[2..];
        }
    }

    pub fn new(key: &[u8]) -> io::Result<Self> {
        let mut parts = key.splitn(2, |&b| b == b':');
        let key = std::str::from_utf8(parts.next().unwrap())
            .map_err(|_| usage("unknown user-defined format specifier"))?;
        let &(_, header, width, left) = FIELDS
            .iter()
            .chain(UNLISTED)
            .find(|f| f.0 == key)
            .ok_or_else(|| usage(&format!("unknown user-defined format specifier \"{key}\"")))?;
        let given = parts.next().map(|n| {
            std::str::from_utf8(n)
                .ok()
                .and_then(|v| v.parse().ok())
                .filter(|n| (1..=65536).contains(n))
                .ok_or_else(|| usage("column widths must be unsigned decimal numbers"))
        });
        let given: Option<usize> = given.transpose()?;
        // Names that show another field under a heading or width of their own.
        let key = match key {
            "addr_1" => "addr",
            "atime" => "cputime",
            "context" | "zone" => "label",
            "dsiz" | "m_drs" => "drs",
            "fsuid" => "fuid",
            "fsuser" => "fuser",
            "fsgid" => "fgid",
            "fsgroup" => "fgroup",
            "intpri" | "opri" => "sysv_pri",
            "longtname" | "tty8" => "tname",
            "m_trs" | "trss" | "tsiz" => "trs",
            "majflt" | "pagein" => "maj_flt",
            "minflt" => "min_flt",
            "sgi_rss" => "rss",
            "sig_block" => "blocked",
            "sig_catch" => "caught",
            "sig_ignore" => "ignored",
            "sig_pend" | "tsig" => "pending",
            "start_stack" => "stackp",
            "svgroup" => "sgroup",
            "svuser" => "suser",
            "uid_hack" => "euser",
            "util" => "c",
            "wname" => "wchan",
            _ => key,
        };
        let mut column = Self {
            key: key.into(),
            header: header.as_bytes().to_vec(),
            width: given.unwrap_or(width),
            left,
            mask: 0,
            aix: false,
            before: 0,
            after: None,
        };
        if column.signal().is_some() {
            column.mask = width;
        }
        Ok(column)
    }
    /// The room that a line needs for this column as its last one. Text that can be of any
    /// length does with little.
    pub fn least(&self) -> usize {
        match self.key.as_str() {
            "args" | "cmd" | "command" | "comm" | "ucmd" | "ucomm" | "exe" | "environ"
            | "cgroup" | "cgname" | "supgid" | "supgrp" | "label" => 3,
            _ => self.width,
        }
    }
    /// Whether the option n has a number for this field. It then stands at the right.
    pub fn has_number(&self) -> bool {
        matches!(
            self.key.as_str(),
            "user"
                | "euser"
                | "uname"
                | "ruser"
                | "suser"
                | "fuser"
                | "group"
                | "egroup"
                | "rgroup"
                | "sgroup"
                | "fgroup"
                | "wchan"
        )
    }
    pub fn signal(&self) -> Option<&'static str> {
        Some(match self.key.as_str() {
            "sig" | "pending" => "pending",
            "sigmask" | "blocked" => "blocked",
            "sigignore" | "ignored" => "ignored",
            "sigcatch" | "caught" => "caught",
            _ => return None,
        })
    }
    fn number(&self, r: &Row) -> Option<i128> {
        let stat = |n| r.stat.field(n);
        let extra = |key: &str| r.details.numbers.get(key).copied();
        match self.key.as_str() {
            "svuid" => return extra("suid"),
            "svgid" => return extra("sgid"),
            "trs" | "drs" => {
                // proc_pid_stat(5) gives byte offsets. Hidden bounds are both zero.
                let text = stat(27)? - stat(26)?;
                let bytes = if self.key == "trs" {
                    text
                } else {
                    stat(23)? - text
                };
                return Some(bytes / 1024);
            }
            "sz" => return Some(stat(23)? / i128::from(r.page)),
            "cpuid" | "lastcpu" | "psr" => return stat(39),
            "sched" => return stat(41),
            "rtprio" => return stat(40).filter(|n| *n != 0),
            "pri" => return Some(39 - stat(18)?), // ps(1) high first, inverse of 0..39 in proc_pid_stat(5)
            "priority" => return stat(18),
            "sysv_pri" => return Some(60 + stat(18)?),
            "pri_foo" => return Some(stat(18)? - 20),
            "pri_bar" => return Some(stat(18)? + 1),
            "pri_baz" => return Some(stat(18)? + 100),
            "pri_api" => return Some(-1 - stat(18)?),
            "m_size" => return stat(23),
            "min_flt" | "maj_flt" => {
                let n = if self.key == "min_flt" { 10 } else { 12 };
                return Some(stat(n)? + if r.cumulative { stat(n + 1)? } else { 0 });
            }
            "cmin_flt" => return stat(11),
            "cmaj_flt" => return stat(13),
            "utime" => return stat(14),
            "cutime" => return stat(16),
            "cstime" => return stat(17),
            "cp" => return Some(((r.pcpu * 10.) as i128).min(999)),
            // ps(1) PROCESS FLAGS: 1 for a fork that has not run exec, and 4 for
            // superuser privileges used. proc_pid_stat(5) field 9 carries them as
            // 0x40 and 0x100. A system that does not keep them writes 0.
            "f" | "flags" | "flag" => {
                let flags = stat(9).filter(|&n| n != 0)?;
                return Some(flags >> 6 & 5);
            }
            _ => (),
        }
        let value: i64 = match self.key.as_str() {
            "pid" | "tgid" => r.stat.pid.into(),
            "lwp" | "tid" | "spid" => r.tid.into(),
            "ppid" => r.stat.ppid.into(),
            "pgrp" | "pgid" => r.field(5),
            "sess" | "session" | "sid" => r.field(6),
            "tpgid" => r.field(8),
            "uid" | "euid" => r.uid.into(),
            "ruid" => r.ruid.into(),
            "gid" | "egid" => r.gid.into(),
            "rgid" => r.rgid.into(),
            "ni" | "nice" => r.field(19),
            "nlwp" | "thcount" => r.field(20),
            "vsize" | "vsz" => r.field(23) / 1024,
            "rss" | "rssize" | "rsz" => r.rss,
            "etimes" => r.elapsed / 100,
            "times" | "cputimes" => r.cpu / 100,
            "c" => (r.pcpu as i64).min(99),
            _ => return extra(&self.key),
        };
        Some(value.into())
    }
    pub fn compare(&self, a: &Row, b: &Row) -> Ordering {
        match self.key.as_str() {
            "pcpu" | "%cpu" | "c" => a.pcpu.total_cmp(&b.pcpu),
            "pmem" | "%mem" => a.rss.cmp(&b.rss),
            "etime" | "etimes" => a.elapsed.cmp(&b.elapsed),
            "time" | "times" | "cputime" | "cputimes" | "bsdtime" => a.cpu.cmp(&b.cpu),
            "start" | "bsdstart" | "stime" | "start_time" | "lstart" => {
                a.field(22).cmp(&b.field(22))
            }
            "tt" | "tty" | "tname" | "tty4" => a.stat.tty.cmp(&b.stat.tty),
            "user" | "euser" | "uname" => a.user.cmp(&b.user),
            "ruser" => a.ruser.cmp(&b.ruser),
            "group" | "egroup" => a.group.cmp(&b.group),
            "rgroup" => a.rgroup.cmp(&b.rgroup),
            // The most urgent first, by the number of the kernel, and all bits of the flags.
            "pri" | "pri_api" => a.field(18).cmp(&b.field(18)),
            "f" | "flag" | "flags" => a.field(9).cmp(&b.field(9)),
            "args" | "cmd" | "command" => a.args.cmp(&b.args),
            "comm" | "ucmd" | "ucomm" | "fname" => a.stat.comm.cmp(&b.stat.comm),
            "wchan" => a.wchan.cmp(&b.wchan),
            "stackp" => a.stat.field(28).cmp(&b.stat.field(28)),
            "state" | "stat" | "s" => a.stat.state.cmp(&b.stat.state),
            "cuc" | "cuu" => self.utilization(a).total_cmp(&self.utilization(b)),
            "class" | "cls" | "policy" => a.field(41).cmp(&b.field(41)),
            _ if self.signal().is_some() => {
                let mask = |r: &Row| r.details.numbers.get(self.signal()?).copied();
                mask(a).cmp(&mask(b))
            }
            _ => self.number(a).cmp(&self.number(b)).then_with(|| {
                a.details
                    .text
                    .get(self.key.as_str())
                    .cmp(&b.details.text.get(self.key.as_str()))
            }),
        }
    }
    fn utilization(&self, r: &Row) -> f64 {
        let children = if self.key == "cuc" {
            r.field(16) + r.field(17)
        } else {
            0
        };
        (r.field(14) + r.field(15) + children) as f64 * 100. / r.elapsed.max(1) as f64
    }
    /// `room` is what the line has left for its last column.
    pub fn render(&self, r: &Row, opt: &Options, prefix: &[u8], room: Option<usize>) -> Vec<u8> {
        let last = room.is_some();
        let key = self.key.as_str();
        if (r.summary
            && matches!(
                key,
                "tid"
                    | "spid"
                    | "lwp"
                    | "psr"
                    | "cpuid"
                    | "lastcpu"
                    | "stat"
                    | "state"
                    | "s"
                    | "ni"
                    | "nice"
                    | "pri"
                    | "priority"
                    | "sysv_pri"
                    | "class"
                    | "cls"
                    | "policy"
                    | "sched"
                    | "rtprio"
                    | "pri_api"
                    | "pri_bar"
                    | "pri_baz"
                    | "pri_foo"
                    | "sgi_p"
                    | "wchan"
                    | "eip"
                    | "esp"
                    | "oom"
                    | "oomadj"
                    | "blocked"
                    | "sigmask"
                    | "ignored"
                    | "sigignore"
                    | "caught"
                    | "sigcatch"
                    | "rchars"
                    | "wchars"
                    | "rops"
                    | "wops"
                    | "rbytes"
                    | "wbytes"
                    | "wcbytes"
            ))
            || (opt.mixed
                && r.task
                && matches!(
                    key,
                    "pid"
                        | "tgid"
                        | "ppid"
                        | "pgid"
                        | "pgrp"
                        | "sid"
                        | "sess"
                        | "session"
                        | "tty"
                        | "tt"
                        | "tname"
                        | "tty4"
                        | "nlwp"
                        | "thcount"
                        | "args"
                        | "command"
                        | "cmd"
                        | "comm"
                        | "ucmd"
                        | "ucomm"
                        | "fname"
                        | "exe"
                        | "tpgid"
                        | "supgid"
                        | "supgrp"
                        | "stackp"
                        | "rss"
                        | "rssize"
                        | "rsz"
                        | "vsz"
                        | "vsize"
                        | "sz"
                        | "size"
                        | "m_size"
                        | "trs"
                        | "drs"
                        | "pss"
                        | "uss"
                        | "pmem"
                        | "%mem"
                ))
        {
            return vec![b'-'];
        }
        if let Some(signal) = self.signal() {
            let signal = match signal {
                "pending" if r.task => "own pending",
                signal => signal,
            };
            let Some(&bits) = r.details.numbers.get(signal) else {
                return vec![b'-'];
            };
            let bits = bits as u64;
            if !opt.signames {
                if self.mask == 9 {
                    let high = if bits > u32::MAX.into() { "+" } else { "" };
                    return format!("{high}{:08x}", bits as u32).into_bytes();
                }
                return format!("{bits:016x}").into_bytes();
            }
            if bits == 0 {
                return vec![b'-'];
            }
            // signal(7) numbers are one-based.
            let names: Vec<String> = (1..=64)
                .filter(|n| bits & (1u64 << (n - 1)) != 0)
                .map(signal_name)
                .collect();
            let mut names = names.join(",").into_bytes();
            let limit = room.unwrap_or(self.width).max(1);
            if names.len() > limit {
                names.truncate(limit - 1);
                names.push(b'+')
            }
            return names;
        }
        if let Some(n) = self.number(r) {
            return n.to_string().into_bytes();
        }
        let name = |id: u32, text: &Vec<u8>| {
            if opt.numeric {
                return id.to_string().into_bytes();
            }
            let mut v = shown(text, false, opt.charset);
            let limit = room.unwrap_or(self.width).max(1);
            if places(&v, opt.charset) > limit {
                v.truncate(fitting(&v, limit - 1, opt.charset));
                v.push(b'+')
            }
            v
        };
        // Escape only for display. Selection and sorting use the original bytes.
        let display = |prefix: &[u8], value: &[u8], line: bool| {
            let mut out = prefix.to_vec();
            out.extend(shown(value, line, opt.charset));
            if !last {
                out.truncate(fitting(&out, self.width, opt.charset));
            }
            out
        };
        // Threads can use more than one processor. The decimal goes, so that the
        // number still fits its column.
        let percent = |ratio: f64| {
            if ratio >= 100. {
                format!("{ratio:.0}", ratio = ratio.floor())
            } else {
                format!("{:.1}", (ratio * 10.).floor() / 10.)
            }
        };
        match self.key.as_str() {
            "user" | "euser" | "uname" => return name(r.uid, &r.user),
            "ruser" => return name(r.ruid, &r.ruser),
            "group" | "egroup" => return name(r.gid, &r.group),
            "rgroup" => return name(r.rgid, &r.rgroup),
            "suser" | "fuser" | "sgroup" | "fgroup" if !opt.numeric => {
                return match r.details.text.get(key) {
                    Some(text) => name(0, text),
                    None => vec![b'-'],
                };
            }
            "fname" => {
                let name = shown(&r.stat.comm, false, opt.charset);
                return display(prefix, &name[..fitting(&name, 8, opt.charset)], false);
            }
            "comm" | "ucmd" | "ucomm" | "args" | "cmd" | "command" => {
                let line = matches!(self.key.as_str(), "args" | "cmd" | "command");
                let named = !line || opt.comm;
                let value = if named { &r.stat.comm } else { &*r.args };
                let command = |value: &[u8]| display(prefix, value, line);
                if opt.environment {
                    if let Some(env) = r.details.text.get("environ").filter(|v| !v.is_empty()) {
                        return command(&[value.as_slice(), b" ", env].concat());
                    }
                }
                return command(value);
            }
            "tt" | "tty" | "tname" => bu_proc::terminal(r.stat.tty),
            "tty4" => {
                let name = bu_proc::terminal(r.stat.tty);
                let short = ["pts/", "tty"].iter().find_map(|p| name.strip_prefix(p));
                short.unwrap_or(&name).into()
            }
            "state" | "s" => return vec![r.stat.state],
            "stat" => {
                let mut state = vec![r.stat.state];
                if r.field(19) < 0 {
                    state.push(b'<')
                } else if r.field(19) > 0 {
                    state.push(b'N')
                }
                if r.field(6) == r.stat.pid as i64 {
                    state.push(b's')
                }
                if r.field(20) > 1 {
                    state.push(b'l')
                }
                if r.stat.tty != 0 && r.field(5) == r.field(8) {
                    state.push(b'+')
                }
                return state;
            }
            "%cpu" | "pcpu" => percent(r.pcpu),
            "%mem" | "pmem" => percent(r.pmem),
            "etime" => duration(r.elapsed / 100, true),
            "time" | "cputime" => duration(r.cpu / 100, false),
            "bsdtime" => format!("{}:{:02}", r.cpu / 6000, r.cpu / 100 % 60),
            "stime" | "start_time" => return r.short.clone(),
            "lstart" => return r.long.clone(),
            "start" => r.started.clone(),
            "bsdstart" => r.bsdstart.clone(),
            "class" | "cls" | "policy" => match r.stat.field(41) {
                Some(0) => "TS",
                Some(1) => "FF",
                Some(2) => "RR",
                Some(3) => "B",
                Some(5) => "IDL",
                Some(6) => "DLN",
                _ => "-",
            }
            .into(), // ps(1), sched(7)
            "eip" | "esp" | "stackp" => {
                // proc_pid_stat(5) fields 30, 29, and 28.
                let field = match key {
                    "eip" => 30,
                    "esp" => 29,
                    _ => 28,
                };
                r.stat
                    .field(field)
                    .map_or("-".into(), |n| format!("{n:016x}"))
            }
            // These keep their full names, whatever the width.
            "unit" | "uunit" | "slice" | "lsession" | "ouid" | "lxc" => {
                return r.details.text.get(key).cloned().unwrap_or(b"-".to_vec());
            }
            "lim" => "xx".into(), // no limit on resident memory
            "wchan" => {
                return display(&[], if r.wchan.is_empty() { b"-" } else { &r.wchan }, false)
            }
            "sgi_p" if r.stat.state != b'R' => "*".into(),
            "sgi_p" => r.stat.field(39).map_or("-".into(), |n| n.to_string()),
            "cuc" | "cuu" => format!("{:.3}", self.utilization(r).min(99.999)),
            _ => {
                let key = if opt.numeric {
                    match key {
                        "fuser" => "fuid",
                        "suser" => "suid",
                        "fgroup" => "fgid",
                        "sgroup" => "sgid",
                        _ => key,
                    }
                } else {
                    key
                };
                if let Some(n) = r.details.numbers.get(key) {
                    return n.to_string().into_bytes();
                }
                if let Some(v) = r.details.text.get(key) {
                    return display(&[], v, false);
                }
                return vec![b'-'];
            }
        }
        .into_bytes()
    }
    /// The places that a number takes however narrow its column is.
    pub fn places(&self) -> usize {
        match self.key.as_str() {
            "c" => 2,
            "cp" => 3,
            "%mem" | "pmem" => 4,
            "bsdtime" | "bsdstart" => 6,
            _ => self.mask,
        }
    }
}

/// Text without what would move the cursor of a terminal. A command line has a space where
/// one of its words has a newline.
fn shown(text: &[u8], line: bool, charset: Charset) -> Vec<u8> {
    let plain = |b: &u8| matches!(b, b' '..=b'~');
    if text.iter().all(plain) {
        return text.to_vec();
    }
    let mut out = Vec::with_capacity(text.len());
    for (at, unit) in charset.unit_indices(text) {
        let own = &text[at..at + unit.width()];
        match unit {
            Unit::Scalar('\n') if line => out.push(b' '),
            Unit::Scalar(c) if charset == Charset::Bytes && c.is_ascii_control() => out.push(b'.'),
            Unit::Scalar(c) if bu_locale::wcwidth(c) >= 0 && c != '\0' => out.extend(own),
            _ => out.resize(out.len() + own.len(), b'?'),
        }
    }
    out
}

/// The places on the screen of text that is fit to be shown.
pub fn places(text: &[u8], charset: Charset) -> usize {
    if text.is_ascii() {
        return text.len();
    }
    charset.units(text).map(wide).sum()
}

fn wide(unit: Unit) -> usize {
    let width = unit.scalar().map(bu_locale::wcwidth);
    width.map_or(1, |n| usize::try_from(n).unwrap_or(0))
}

/// The bytes at the start of a text that fit into so many places.
pub fn fitting(text: &[u8], limit: usize, charset: Charset) -> usize {
    if text.is_ascii() {
        return text.len().min(limit);
    }
    let mut used = 0;
    let past = charset.unit_indices(text).find(|&(_, unit)| {
        used += wide(unit);
        used > limit
    });
    past.map_or(text.len(), |(at, _)| at)
}

/// A signal by its short name. Linux has two that the C library keeps for itself, and
/// after them those for real-time use, which count up from the first.
fn signal_name(n: i32) -> String {
    let linux = !cfg!(any(target_os = "macos", target_os = "freebsd"));
    match n {
        29 if linux => "POLL".into(),
        32 | 33 if linux => format!("LIBC+{:02}", n - 32),
        34 if linux => "RTMIN".into(),
        35..=64 if linux => format!("RTMIN+{:02}", n - 34),
        _ => {
            let name = bu_sys::signal::signame(n);
            name.strip_prefix("SIG")
                .map_or_else(|| n.to_string(), str::to_owned)
        }
    }
}
fn duration(t: i64, elapsed: bool) -> String {
    let mut s = format!("{:02}:{:02}", t / 60 % 60, t % 60);
    if !elapsed || t >= 3600 {
        s = format!("{:02}:{s}", t / 3600 % 24)
    }
    if t >= 86400 {
        s = format!("{}-{s}", t / 86400)
    }
    s
}
