use super::{columns::usage, help, Column, Row};
use std::io::{self, Error};

#[derive(Default)]
pub struct Options {
    pub columns: Vec<Column>,
    pub sort: Vec<(Column, bool)>,
    pub threads: bool,
    pub mixed: bool,
    pub environment: bool,
    pub signames: bool,
    pub date: Option<Vec<u8>>,
    pub quick: Vec<u32>,
    pub list_fields: bool,
    pub forest: bool,
    pub indent: bool,
    pub repeat: bool,
    pub height: Option<usize>,
    pub hide: bool,
    pub cumulative: bool,
    pub numeric: bool,
    pub comm: bool,
    pub width: Option<usize>,
    pub delimiter: Option<u8>,
    /// A text to print in place of a listing.
    pub text: Option<String>,
    /// --info: what ps takes from the system.
    pub info: bool,
    all: bool,
    bsd: bool,
    others: bool,
    detached: bool,
    nonleaders: bool,
    attached: bool,
    terminal: bool,
    running: bool,
    invert: bool,
    filters: Vec<(u8, Vec<u8>)>,
}

pub static VERSION: std::sync::LazyLock<String> =
    std::sync::LazyLock::new(|| bu_diag::version_line("ps", env!("CARGO_PKG_VERSION")));

fn value<'a>(tail: &'a [u8], words: &mut impl Iterator<Item = &'a [u8]>) -> io::Result<&'a [u8]> {
    if tail.is_empty() {
        words.next().ok_or_else(|| usage("option requires a value"))
    } else {
        Ok(tail)
    }
}

fn parts(list: &[u8]) -> impl Iterator<Item = &[u8]> {
    list.split(|b| *b == b',' || b.is_ascii_whitespace())
        .filter(|v| !v.is_empty())
}

fn dimension(v: &[u8], message: &str) -> io::Result<usize> {
    std::str::from_utf8(v)
        .ok()
        .and_then(|s| s.parse().ok())
        .filter(|n| *n > 0)
        .ok_or_else(|| usage(message))
}
impl Options {
    pub fn needs(&self, keys: &[&str]) -> bool {
        self.columns
            .iter()
            .chain(self.sort.iter().map(|(c, _)| c))
            .any(|c| keys.contains(&c.key.as_str()))
    }
    fn quick_list(&mut self, list: &[u8]) -> io::Result<()> {
        let before = self.quick.len();
        for item in parts(list) {
            self.quick.push(
                std::str::from_utf8(item)
                    .ok()
                    .and_then(|v| v.parse().ok())
                    .filter(|&n| n > 0)
                    .ok_or_else(|| usage("process ID list syntax error"))?,
            );
        }
        if before == self.quick.len() {
            return Err(usage("List of process IDs must follow -q."));
        }
        Ok(())
    }
    // ps(1), obsolete BSD sort keys.
    fn old_order(&mut self, list: &[u8]) -> io::Result<()> {
        let mut desc = false;
        for &key in list {
            let field = match key {
                b'+' | b'-' => {
                    desc = key == b'-';
                    continue;
                }
                b'c' => "comm",
                b'C' => "pcpu",
                b'f' => "flags",
                b'g' => "pgrp",
                b'G' => "tpgid",
                b'j' => "cutime",
                b'J' => "cstime",
                b'k' => "utime",
                b'm' => "min_flt",
                b'M' => "maj_flt",
                b'n' => "cmin_flt",
                b'N' => "cmaj_flt",
                b'o' => "session",
                b'p' => "pid",
                b'P' => "ppid",
                b'r' | b'R' => "rss",
                b's' => "size",
                b'S' => "share",
                b't' => "tty",
                b'T' => "start_time",
                b'U' | b'u' => "uid",
                b'v' => "vsize",
                b'y' => "priority",
                _ => return Err(usage("bad sorting code")),
            };
            self.sort.push((Column::new(field.as_bytes())?, desc));
            desc = false;
        }
        Ok(())
    }
    fn order(&mut self, list: &[u8]) -> io::Result<()> {
        if list.trim_ascii().is_empty() {
            return Err(usage("long sort specification must follow --sort"));
        }
        for k in list.split(|&c| c == b',') {
            let key = k
                .strip_prefix(b"-")
                .or_else(|| k.strip_prefix(b"+"))
                .unwrap_or(k);
            let column = Column::new(key).map_err(|_| usage("unknown sort specifier"))?;
            self.sort.push((column, k.starts_with(b"-")));
        }
        Ok(())
    }

    fn filter(&mut self, kind: u8, list: &[u8]) -> io::Result<()> {
        if list.trim_ascii().is_empty() {
            return Err(usage(match kind {
                b'p' | b'P' => "list of process IDs must follow -p",
                b'C' => "list of command names must follow -C",
                b's' | b'g' => "list of session IDs must follow -s",
                b't' => "list of terminals (pty, tty...) must follow -t",
                b'G' | b'E' => "list of groups must follow -G",
                _ => "list of users must follow -u",
            }));
        }
        if list.starts_with(b",") || list.ends_with(b",") || list.windows(2).any(|s| s == b",,") {
            return Err(usage("improper list"));
        }
        for item in parts(list) {
            let mut v = item.to_vec();
            if matches!(kind, b'p' | b'P' | b's' | b'g') {
                v = std::str::from_utf8(item)
                    .ok()
                    .and_then(|s| s.parse::<u32>().ok())
                    .ok_or_else(|| usage("process ID list syntax error"))?
                    .to_string()
                    .into_bytes();
            }
            if kind == b'C' && v.len() > 15 {
                // Match Breenix pid_path::command_name at a UTF-8 boundary.
                let mut end = 15;
                if let Ok(name) = std::str::from_utf8(&v) {
                    while !name.is_char_boundary(end) {
                        end -= 1;
                    }
                }
                v.truncate(end);
            }
            self.filters.push((kind, v));
        }
        Ok(())
    }
    /// Refuse the name of a user or a group that the system does not have.
    pub fn check_names(&self, proc: &bu_proc::Proc) -> io::Result<()> {
        for (kind, name) in &self.filters {
            let (found, message) = match kind {
                b'u' | b'U' => (proc.user_id(name), "user name does not exist"),
                b'G' | b'E' => (proc.group_id(name), "group name does not exist"),
                _ => continue,
            };
            if !matches!(found, Ok(Some(_))) {
                return Err(usage(message));
            }
        }
        Ok(())
    }
    pub fn matches(&self, row: &Row, uid: u32, tty: u32) -> bool {
        let s = &row.stat;
        let leader = row.field(6) == s.pid as i64;
        let selected = self.all
            || (self.nonleaders && !leader)
            || (self.attached && !leader && s.tty != 0)
            || (self.terminal && s.tty == tty)
            || self.filters.iter().any(|(kind, v)| match *kind {
                b'C' => *v == s.comm,
                b'p' => *v == s.pid.to_string().as_bytes(),
                b'P' => *v == s.ppid.to_string().as_bytes(),
                b'g' => *v == row.field(5).to_string().as_bytes(),
                b's' => *v == row.field(6).to_string().as_bytes(),
                b't' => {
                    let name = bu_proc::terminal(s.tty);
                    let t = v.strip_prefix(b"/dev/").unwrap_or(v);
                    t == name.as_bytes()
                        || name.strip_prefix("tty").is_some_and(|n| n.as_bytes() == t)
                        || (s.tty == 0 && t == b"-")
                }
                b'u' => *v == row.uid.to_string().as_bytes() || *v == row.user,
                b'U' => *v == row.ruid.to_string().as_bytes() || *v == row.ruser,
                b'G' => *v == row.rgid.to_string().as_bytes() || *v == row.rgroup,
                b'E' => *v == row.gid.to_string().as_bytes() || *v == row.group,
                _ => false,
            });
        let implicit =
            self.filters.is_empty() && !self.nonleaders && !self.attached && !self.terminal;
        let default = if self.bsd {
            (implicit || self.others || self.detached)
                && (self.others || row.uid == uid)
                && (self.detached || s.tty != 0)
        } else {
            implicit && s.tty == tty && row.uid == uid
        };
        (!self.running || s.state == b'R') && ((selected || default) != self.invert)
    }

    pub fn parse(args: Vec<&[u8]>, width: Option<usize>) -> io::Result<Self> {
        let mut opt = Self::default();
        let mut wide = false;
        // --context names a format of its own.
        let mut context = false;
        let mut format = None;
        let (mut extra, mut full, mut long, mut scheduler, mut rss, mut processor, mut jobs) =
            (false, false, false, false, false, false, false);
        let mut label = false;
        let mut task_column = None;
        let mut preload = false;
        let mut tasks = None;
        let mut modifier = false;
        // A BSD format goes with no other. Those of -f, -F, and -l add up.
        let (mut bsd_format, mut clash, mut listed) = (None, false, false);
        opt.width = width;
        opt.height = std::env::var("LINES")
            .ok()
            .and_then(|v| dimension(v.as_bytes(), "").ok());
        let alone = args.len() == 1;
        let mut words = args.into_iter();
        while let Some(word) = words.next() {
            if word.is_empty() {
                return Err(usage("garbage option"));
            }
            let mut split = word.splitn(2, |&x| x == b'=');
            let key = split.next().unwrap();
            let mut take = || {
                split.next().or_else(|| words.next()).ok_or_else(|| {
                    usage(match key {
                        b"--format" => "format specification must follow --format",
                        b"--user" => "list of effective users must follow --user",
                        _ => "option requires a value",
                    })
                })
            };
            if key.starts_with(b"--") {
                match key {
                    b"--help" => {
                        let topic = split.next().or_else(|| words.next());
                        opt.text = Some(help::section(topic.unwrap_or_default()));
                        return Ok(opt);
                    }
                    b"--info" if alone => opt.info = true,
                    b"--info" => return Err(usage("the option is exclusive: --info")),
                    b"--version" => opt.text = Some(VERSION.clone()),
                    b"--quick-pid" => opt.quick_list(take()?)?,
                    b"--date-format" => opt.date = Some(take()?.to_vec()),
                    b"--signames" => opt.signames = true,
                    b"--forest" => opt.forest = true,
                    b"--deselect" => opt.invert = true,
                    b"--no-headers" | b"--no-heading" => opt.hide = true,
                    b"--cumulative" => opt.cumulative = true,
                    b"--pid" => opt.filter(b'p', take()?)?,
                    b"--ppid" => opt.filter(b'P', take()?)?,
                    b"--sid" => opt.filter(b's', take()?)?,
                    b"--tty" => opt.filter(b't', take()?)?,
                    b"--user" => opt.filter(b'u', take()?)?,
                    b"--User" => opt.filter(b'U', take()?)?,
                    b"--group" => opt.filter(b'E', take()?)?,
                    b"--Group" => opt.filter(b'G', take()?)?,
                    b"--format" => {
                        listed = true;
                        opt.columns.extend(Column::list(take()?)?)
                    }
                    b"--cols" | b"--columns" | b"--width" => {
                        opt.width = Some(dimension(
                            take()?,
                            "number of columns must follow --cols, --width, or --columns",
                        )?);
                    }
                    b"--delimiter" => {
                        let [d] = take()? else {
                            return Err(Error::other("expected one delimiter"));
                        };
                        opt.delimiter = Some(*d)
                    }
                    b"--sort" => opt.order(take()?)?,
                    b"--headers" => opt.repeat = true,
                    b"--lines" | b"--rows" => {
                        opt.height = {
                            Some(dimension(
                                take()?,
                                "number of rows must follow --rows or --lines",
                            )?)
                        }
                    }
                    b"--context" => {
                        context = true;
                        format = Some("pid,context,args")
                    }
                    _ => return Err(usage("unknown gnu long option")),
                }
                continue;
            }
            let flags = word.strip_prefix(b"-").unwrap_or(word);
            // A standalone -au lacks the Unix user operand. Keep -u USER
            // and -au USER as selectors when an operand follows.
            let dashed_bsd = flags.starts_with(b"ax")
                || flags == b"aux"
                || (flags == b"au" && words.as_slice().first().is_none_or(|v| v.starts_with(b"-")));
            let unix = word.starts_with(b"-") && !dashed_bsd;
            if flags.is_empty() {
                return Err(usage("garbage option"));
            }
            if flags.iter().all(u8::is_ascii_digit) {
                opt.bsd |= !unix;
                opt.filter(if unix { b'g' } else { b'p' }, flags)?;
                continue;
            }
            if let Some(s) = word.strip_prefix(b"+") {
                opt.filter(b's', s)?;
                continue;
            }
            opt.bsd |= !unix;
            for (i, &flag) in flags.iter().enumerate() {
                match (unix, flag) {
                    (false, b'k') => {
                        opt.order(value(&flags[i + 1..], &mut words)?)?;
                        break;
                    }
                    (true, b'H') => {
                        opt.forest = true;
                        opt.indent = true
                    }
                    (_, b'w') => {
                        // ps(1) wide output, then unlimited with the second w.
                        opt.width = if wide {
                            None
                        } else {
                            opt.width.map(|n| n.max(132))
                        };
                        wide = true;
                    }
                    (true, b'A' | b'e') => opt.all = true,
                    (true, b'a') => opt.attached = true,
                    (true, b'd') => opt.nonleaders = true,
                    (true, b'N') => opt.invert = true,
                    (false, b'a') => opt.others = true,
                    (false, b'x') => opt.detached = true,
                    (false, b'T') => opt.terminal = true,
                    (false, b'r') => opt.running = true,
                    (false, b'n') => opt.numeric = true,
                    (false, b'S') => opt.cumulative = true,
                    (false, b'c') => opt.comm = true,
                    (false, b'h') => opt.hide = true,
                    (false, b'f') => opt.forest = true,
                    (true, b'f') => full = true,
                    (true, b'F') => {
                        extra = true;
                        full = true
                    }
                    (true, b'j') => {
                        jobs = true;
                        modifier = true;
                    }
                    (true, b'l') => long = true,
                    (true, b'c') => scheduler = true,
                    (true, b'y') => rss = true,
                    (true, b'P') => {
                        processor = true;
                        modifier = true;
                    }
                    (false, b'g') => {} // ps(1) obsolete, meaningful only with SunOS personality
                    (false, b'L') => {
                        opt.list_fields = true;
                        if alone && flags.len() == 1 {
                            return Ok(opt);
                        }
                        return Err(usage("the option is exclusive: L"));
                    }
                    (false, b'l') => {
                        clash |= bsd_format.replace(flag).is_some_and(|f| f != flag);
                        format =
                            Some("f,uid,pid,ppid,priority,ni,vsz,rss,wchan,stat,tname,bsdtime,args")
                    }
                    (false, b's') => {
                        clash |= bsd_format.replace(flag).is_some_and(|f| f != flag);
                        format =
                            Some("uid,pid,pending,blocked,ignored,caught,stat,tname,bsdtime,args")
                    }
                    (false, b'v') => {
                        clash |= bsd_format.replace(flag).is_some_and(|f| f != flag);
                        format = Some("pid,tname,stat,bsdtime,maj_flt,m_trs,drs,rss,pmem,args")
                    }
                    (false, b'X') => {
                        clash |= bsd_format.replace(flag).is_some_and(|f| f != flag);
                        format = Some("pid,stackp,esp,eip,tmout,alarm,stat,tname,bsdtime,args")
                    }
                    (true, b'D') => {
                        opt.date = Some(value(&flags[i + 1..], &mut words)?.to_vec());
                        break;
                    }
                    (_, b'q') => {
                        opt.quick_list(value(&flags[i + 1..], &mut words)?)?;
                        break;
                    }
                    (_, b'O') => {
                        let fields = value(&flags[i + 1..], &mut words)?;
                        if !unix
                            && (fields.starts_with(b"-")
                                || fields.starts_with(b"+")
                                || Column::list(fields).is_err())
                        {
                            opt.old_order(fields)?;
                        } else {
                            opt.columns.extend(Column::list(fields)?);
                            listed = true;
                            preload = true;
                        }
                        break;
                    }
                    (false, b't')
                        if i + 1 == flags.len()
                            && words
                                .as_slice()
                                .first()
                                .is_none_or(|v| v.starts_with(b"-") && *v != b"-") =>
                    {
                        opt.terminal = true
                    }
                    (false, b'u') => {
                        clash |= bsd_format.replace(flag).is_some_and(|f| f != flag);
                        format =
                            Some("user,pid,%cpu,%mem,vsz,rss,tname,stat,start_time,bsdtime,args")
                    }
                    (false, b'j') => {
                        clash |= bsd_format.replace(flag).is_some_and(|f| f != flag);
                        format = Some("ppid,pid,pgid,sid,tname,tpgid,stat,uid,bsdtime,args")
                    }
                    (_, b'o') => {
                        listed = true;
                        opt.columns
                            .extend(Column::list(value(&flags[i + 1..], &mut words)?)?);
                        break;
                    }
                    (_, b'p' | b't')
                    | (true, b'C' | b'G' | b'g' | b's' | b'u' | b'U')
                    | (false, b'U') => {
                        let list = value(&flags[i + 1..], &mut words)?;
                        let kind = match (unix, flag) {
                            (false, b'U') => b'u',
                            (true, b'g')
                                if parts(list).all(|v| v.iter().all(u8::is_ascii_digit)) =>
                            {
                                b's'
                            }
                            (true, b'g') => b'E',
                            _ => flag,
                        };
                        opt.filter(kind, list)?;
                        break;
                    }
                    (_, b'V') => opt.text = Some(VERSION.clone()),
                    (true, b'L' | b'T') => {
                        let other = if flag == b'T' { "lwp" } else { "spid" };
                        if task_column == Some(other) {
                            return Err(usage("thread flags conflict; can't use both -L and -T"));
                        }
                        opt.threads = true;
                        task_column = Some(if flag == b'T' { "spid" } else { "lwp" });
                    }
                    (_, b'm') | (false, b'H') => {
                        if tasks.is_some_and(|t| t != (unix, flag)) {
                            return Err(usage(if flag == b'H' || tasks == Some((false, b'H')) {
                                "thread flags conflict; can't use H with m or -m"
                            } else {
                                "thread flags conflict; can't use both m and -m"
                            }));
                        }
                        tasks = Some((unix, flag));
                        opt.threads = true;
                        opt.mixed = flag == b'm';
                    }
                    (_, b'Z') | (true, b'M') => {
                        label = true;
                        modifier |= flag == b'Z';
                    }
                    (false, b'e') => opt.environment = true,
                    (true, _) => return Err(usage("unsupported SysV option")),
                    _ => return Err(usage("unsupported option (BSD syntax)")),
                }
            }
        }
        if !opt.quick.is_empty()
            && (opt.all
                || opt.others
                || opt.detached
                || opt.nonleaders
                || opt.attached
                || opt.terminal
                || opt.running
                || opt.invert
                || !opt.filters.is_empty()
                || !opt.sort.is_empty()
                || opt.forest)
        {
            return Err(Error::other(
                "quick selection conflicts with sorting, hierarchy or other selectors",
            ));
        }
        if opt.threads && opt.forest {
            return Err(usage("thread display conflicts with forest display"));
        }
        let conflict = format != Some("pid,context,args")
            || long
            || extra
            || jobs
            || full && opt.threads
            || !opt.columns.is_empty();
        let unix_format = full || long;
        clash |= bsd_format.is_some() && unix_format;
        clash |= listed && (bsd_format.is_some() || long || extra || opt.bsd && full);
        if context && conflict || clash {
            return Err(usage("conflicting format options"));
        }
        if listed && (modifier || rss || opt.bsd && (scheduler || label)) {
            return Err(usage(
                "can not use output modifiers with user-defined output",
            ));
        }
        if rss && !long && bsd_format.is_none() {
            return Err(usage("modifier -y without format -l makes no sense"));
        }
        if preload {
            opt.columns.insert(0, Column::new(b"pid")?);
            opt.columns.extend(Column::list(if opt.bsd {
                b"s,tname,time,ucomm"
            } else {
                b"s,tname,time,args"
            })?);
        }
        if opt.columns.is_empty() {
            // What -j, -L, and -P add comes after the process and its parent. The result
            // is where more can follow.
            let modifiers = |fields: &mut Vec<&str>| {
                let above = fields.iter().position(|&k| k == "ppid");
                let at = above.or_else(|| fields.iter().position(|&k| k == "pid"));
                let at = at.map_or(0, |i| i + 1);
                let mut own = Vec::new();
                if jobs {
                    own.extend(["pgid", "sid"]);
                }
                let task = task_column.filter(|&k| k == "lwp");
                match fields.iter().position(|&k| k == "sid" && !jobs).zip(task) {
                    // The format j has them itself.
                    Some((sid, task)) => fields.insert(sid + 1, task),
                    None => own.extend(task),
                }
                if processor && bsd_format.is_none() {
                    own.push("psr");
                }
                let next = at + own.len();
                fields.splice(at..at, own);
                next
            };
            let mut fields = if let Some(f) = format {
                let mut fields: Vec<_> = f.split(',').collect();
                modifiers(&mut fields);
                if let Some(at) = fields.iter().position(|&k| k == "priority" && scheduler) {
                    fields.splice(at..at + 2, ["class", "pri"]);
                }
                fields.retain(|&k| !(k == "f" && rss));
                fields
            } else if opt.bsd && !full && !long {
                let mut fields = vec!["pid", "tname", "stat", "bsdtime", "args"];
                let at = modifiers(&mut fields);
                if scheduler {
                    fields.splice(at..at, ["class", "pri"]);
                }
                fields
            } else {
                let mut keys = Vec::new();
                if long {
                    if !rss {
                        keys.push("f")
                    }
                    keys.push("s");
                }
                if full {
                    keys.push("user=UID")
                } else if long {
                    keys.push("uid")
                }
                keys.push("pid");
                if full || long {
                    keys.push("ppid")
                }
                modifiers(&mut keys);
                if scheduler {
                    keys.extend(["class", "pri"])
                } else if full || long {
                    keys.push("c");
                    if long {
                        keys.extend(["pri", "ni"])
                    }
                }
                if long {
                    if rss {
                        keys.extend(["rss", "sz"])
                    } else {
                        keys.extend(["addr_1", "sz"])
                    }
                    keys.push("wchan");
                }
                if extra && !long {
                    keys.push("sz")
                }
                if extra && !rss {
                    keys.push("rss")
                }
                if extra && !processor {
                    keys.push("psr")
                }
                if full {
                    keys.push("stime")
                }
                keys.push("tname");
                keys.extend(match opt.bsd && !long {
                    true => ["stat", "bsdtime"].iter(),
                    false => ["time"].iter(),
                });
                keys.push(if full { "args=CMD" } else { "ucmd" });
                keys
            };
            let position = |name| fields.iter().position(|&k| k == name);
            if task_column == Some("spid") {
                let at = position("pid").map_or(0, |i| i + 1);
                fields.insert(at, "spid");
            } else if task_column.is_some() {
                // The task count stands after C, but before CLS and PRI.
                let count = match (full, scheduler) {
                    (true, true) => position("class"),
                    (true, false) => position("c").map(|i| i + 1),
                    _ => position("%cpu").map(|i| i + 1),
                };
                if let Some(at) = count {
                    fields.insert(at, "nlwp");
                }
            }
            if label {
                fields.insert(0, "label")
            }
            opt.columns = Column::list(fields.join(",").as_bytes())?;
            // System V long format offsets the raw priority. Keep -c and
            // explicit -o pri on the inverse scale.
            if long && !scheduler {
                if let Some(pri) = opt.columns.iter_mut().find(|c| c.key == "pri") {
                    pri.key = "sysv_pri".into();
                }
            }
        }
        if opt.signames {
            for c in opt.columns.iter_mut().filter(|c| c.mask > 0) {
                (c.width, c.mask, c.left) = (27, 0, true);
            }
        }
        // A line that its columns do not fit runs over onto the next, so its length is the
        // least multiple of the screen's width that holds them.
        let own = opt.columns.iter().rev().enumerate();
        let own = own.map(|(i, c)| if i == 0 { c.least() } else { c.width } + 1);
        let least = own.sum::<usize>().saturating_sub(1);
        if let Some(width) = &mut opt.width {
            *width = width.saturating_mul(least.div_ceil(*width).max(1));
        }
        // Where there is room, a mask shows all 64 signals.
        const MORE: usize = 7;
        let masks = opt.columns.iter().filter(|c| c.mask > 0).count();
        if opt.width.is_none_or(|w| least + masks * MORE <= w) {
            for c in opt.columns.iter_mut().filter(|c| c.mask > 0) {
                c.width += MORE;
                c.mask += MORE;
            }
        }
        Ok(opt)
    }
}
