//! ps(1) standard specifiers. Field numbers refer to proc_pid_stat(5).
use super::{Options, Row};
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
/// Names that the list L leaves out: obsolete sort fields, preset columns, and
/// fields newer than the reference. The reference has nothing to show for alarm and
/// tmout either.
const UNLISTED: &[Field] = &[
    ("addr", "ADDR", 4, false),
    ("addr_1", "ADDR", 1, true),
    ("alarm", "ALARM", 5, false),
    ("cmaj_flt", "CMAJFL", 6, false),
    ("cmin_flt", "CMINFL", 6, false),
    ("cpu", "CPU", 3, false),
    ("cstime", "CSTIME", 6, false),
    ("cutime", "CUTIME", 6, false),
    ("environ", "ENVIRONMENT", 11, true),
    ("fds", "FDS", 3, false),
    ("nwchan", "WCHAN", 6, false),
    ("share", "SHARE", 5, false),
    ("tmout", "TMOUT", 5, false),
    ("utime", "UTIME", 6, false),
];
/// An error that ps explains with its usage, as the reference does.
pub fn usage(message: &str) -> io::Error {
    Error::new(io::ErrorKind::InvalidInput, message)
}
pub struct Column {
    pub key: String,
    pub header: Vec<u8>,
    pub width: usize,
    pub left: bool,
    /// The places that a mask of signals takes, whatever the width, and 0 for other fields.
    pub mask: usize,
}
impl Column {
    pub fn list(list: &[u8]) -> io::Result<Vec<Self>> {
        let mut result = vec![];
        for item in list.split(|&b| b == b',') {
            let mut parts = item.splitn(2, |&b| b == b'=');
            let names = parts.next().unwrap().trim_ascii();
            if names.is_empty() {
                return Err(usage("improper format list"));
            }
            for key in names
                .split(u8::is_ascii_whitespace)
                .filter(|k| !k.is_empty())
            {
                result.push(Self::new(key)?);
            }
            if let Some(title) = parts.next() {
                let col = result.last_mut().unwrap();
                col.header = title.to_vec();
                col.width = col.width.max(title.len());
            }
        }
        Ok(result)
    }

    pub fn new(key: &[u8]) -> io::Result<Self> {
        let mut parts = key.splitn(2, |&b| b == b':');
        let key = std::str::from_utf8(parts.next().unwrap())
            .map_err(|_| usage("unknown user-defined format specifier"))?;
        // AIX descriptors, ps(1).
        let key = match key {
            "%C" => "pcpu",
            "%G" => "group",
            "%P" => "ppid",
            "%U" => "user",
            "%a" => "args",
            "%c" => "comm",
            "%g" => "rgroup",
            "%n" => "nice",
            "%p" => "pid",
            "%r" => "pgid",
            "%t" => "etime",
            "%u" => "ruser",
            "%x" => "time",
            "%y" => "tname",
            "%z" => "vsz",
            _ => key,
        };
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
            "longtname" | "tty4" | "tty8" => "tname",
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
            "cpu" | "cpuid" | "lastcpu" | "psr" => return stat(39),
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
            "tt" | "tty" | "tname" => a.stat.tty.cmp(&b.stat.tty),
            "user" | "euser" | "uname" => a.uid.cmp(&b.uid),
            "ruser" => a.ruid.cmp(&b.ruid),
            "group" | "egroup" => a.gid.cmp(&b.gid),
            "rgroup" => a.rgid.cmp(&b.rgid),
            "args" | "cmd" | "command" => a.args.cmp(&b.args),
            "comm" | "ucmd" | "ucomm" => a.stat.comm.cmp(&b.stat.comm),
            "state" | "stat" | "s" => a.stat.state.cmp(&b.stat.state),
            "cuc" | "cuu" => self.utilization(a).total_cmp(&self.utilization(b)),
            "class" | "cls" | "policy" => a.field(41).cmp(&b.field(41)),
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
                    | "cpu"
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
            let mut v = text.clone();
            let limit = room.unwrap_or(self.width).max(1);
            if v.len() > limit {
                v.truncate(limit - 1);
                v.push(b'+')
            }
            v
        };
        // Escape only for display. Selection and sorting use the original bytes.
        let display = |prefix: &[u8], value: &[u8]| {
            let mut out = prefix.to_vec();
            if !last {
                out.truncate(self.width);
            }
            let limit = if last {
                value.len()
            } else {
                self.width - out.len()
            };
            out.extend(value.iter().take(limit).map(|&b| match b {
                0..=31 | 127 => b'.',
                _ => b,
            }));
            out
        };
        let command = |value: &[u8]| display(prefix, value);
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
            "fname" => return command(&r.stat.comm[..r.stat.comm.len().min(8)]),
            "comm" | "ucmd" | "ucomm" => return command(&r.stat.comm),
            "args" | "cmd" | "command" => {
                let value = if opt.comm { &r.stat.comm } else { &r.args };
                if opt.environment {
                    if let Some(env) = r.details.text.get("environ").filter(|v| !v.is_empty()) {
                        return command(&[value.as_slice(), b" ", env].concat());
                    }
                }
                return command(value);
            }
            "tt" | "tty" | "tname" => bu_proc::terminal(r.stat.tty),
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
            "wchan" => return display(&[], if r.wchan.is_empty() { b"-" } else { &r.wchan }),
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
                        "supgrp" => "supgid",
                        _ => key,
                    }
                } else {
                    key
                };
                if let Some(n) = r.details.numbers.get(key) {
                    return n.to_string().into_bytes();
                }
                if let Some(v) = r.details.text.get(key) {
                    return display(&[], v);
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
