use super::{
    columns::{plain, usage},
    help, Column, Row, Settings,
};
use bu_bytes::Charset;
use std::ffi::OsStr;
use std::io::{self, Error};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{FileTypeExt, MetadataExt};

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
    /// What is wrong with PS_FORMAT.
    pub warning: Option<String>,
    pub charset: Charset,
    all: bool,
    bsd: bool,
    /// The leaders of sessions are not selected.
    no_leaders: bool,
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

/// How ps complains of an option without its list.
fn missing(option: &str) -> String {
    let what = match option {
        "-q" | "q" | "--quick-pid" => return format!("List of process IDs must follow {option}."),
        "k" => return "long sort specification must follow 'k'".into(),
        "-p" | "p" | "--pid" | "--ppid" => "list of process IDs",
        "-C" => "list of command names",
        "-s" => "list of session IDs",
        "--sid" => "some sid thing(s)",
        "-g" => "list of session leaders OR effective group names",
        "-t" => "list of terminals (pty, tty...)",
        "--tty" => "list of ttys",
        "-u" | "U" => "list of users",
        "--user" => "list of effective users",
        "-U" | "--User" => "list of real users",
        "-G" | "--Group" => "list of real groups",
        "--group" => "list of effective groups",
        "-o" | "o" | "--format" => "format specification",
        "-O" | "O" => "format or sort specification",
        "-D" | "--date-format" => "date format",
        "--sort" => "long sort specification",
        "--cols" | "--columns" | "--width" => return COLUMNS.into(),
        "--lines" | "--rows" => return ROWS.into(),
        _ => return format!("option {option} requires a value"),
    };
    format!("{what} must follow {option}")
}
const COLUMNS: &str = "number of columns must follow --cols, --width, or --columns";
const ROWS: &str = "number of rows must follow --rows or --lines";

fn is_break(b: &u8) -> bool {
    *b == b',' || b.is_ascii_whitespace()
}

/// Refuse a list with a place that has no item.
fn check_list(list: &[u8]) -> io::Result<()> {
    let end = |b: Option<&u8>| b.is_some_and(is_break);
    let twice = list.windows(2).any(|s| s.iter().all(is_break));
    if end(list.first()) || end(list.last()) || twice {
        return Err(usage("improper list"));
    }
    Ok(())
}

fn parts(list: &[u8]) -> impl Iterator<Item = &[u8]> {
    list.split(is_break).filter(|v| !v.is_empty())
}

/// A number as the C language writes it: 0x comes before one in base 16, and 0 before one
/// in base 8.
fn number(text: &[u8]) -> Option<i128> {
    let text = std::str::from_utf8(text).ok()?;
    let (minus, digits) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text.strip_prefix('+').unwrap_or(text)),
    };
    let (digits, base) = match digits.strip_prefix('0') {
        Some(rest) if rest.starts_with(['x', 'X']) => (&rest[1..], 16),
        Some(rest) if !rest.is_empty() => (rest, 8),
        _ => (digits, 10),
    };
    if digits.starts_with(['+', '-']) {
        return None;
    }
    let value = i128::from_str_radix(digits, base).ok()?;
    Some(if minus { -value } else { value })
}

fn process(text: &[u8]) -> io::Result<u32> {
    let id = number(text).ok_or_else(|| usage("process ID list syntax error"))?;
    let id = i32::try_from(id).ok().filter(|&id| id > 0);
    Ok(id.ok_or_else(|| usage("process ID out of range"))? as u32)
}

fn dimension(v: &[u8], message: &str) -> io::Result<usize> {
    std::str::from_utf8(v)
        .ok()
        .and_then(|s| s.parse().ok())
        .filter(|n| *n > 0)
        .ok_or_else(|| usage(message))
}

/// What a command line asks for, before it is made into columns.
#[derive(Default)]
struct Asked<'a> {
    /// A second w takes away the limit of the first.
    wide: bool,
    unlimited: bool,
    headings: usize,
    /// --context names a format of its own.
    context: bool,
    full: bool,
    extra: bool,
    long: bool,
    scheduler: bool,
    rss: bool,
    processor: bool,
    jobs: bool,
    label: bool,
    /// -x of HP-UX: whole command lines.
    extend: bool,
    /// The options P and j, and the letter Z, which go with no list of fields.
    modifier: bool,
    task_column: Option<&'static str>,
    /// The option O, and whether it had a dash.
    preload: Option<bool>,
    /// A BSD format goes with no other. Those of -f, -F, and -l add up.
    bsd_format: Option<u8>,
    clash: bool,
    lists: Vec<&'a [u8]>,
}

/// The name of a terminal as ps shows it, from one that can be short of its start.
fn terminal(proc: &bu_proc::Proc, name: &[u8]) -> io::Result<Vec<u8>> {
    if matches!(name, b"-" | b"?") {
        return Ok(b"?".to_vec());
    }
    let name = name.strip_prefix(b"/dev/").unwrap_or(name);
    let device = proc.procfs().with_file_name("dev");
    for start in ["pts/", "tty", ""] {
        let own = [start.as_bytes(), name].concat();
        let Ok(file) = std::fs::metadata(device.join(OsStr::from_bytes(&own))) else {
            continue;
        };
        if cfg!(any(target_os = "macos", target_os = "freebsd"))
            && file.file_type().is_char_device()
        {
            return Ok(own);
        }
        // stat(2) and proc_pid_stat(5) have the same numbers in the low 32 bits.
        let shown = bu_proc::terminal(file.rdev() as u32);
        if !file.file_type().is_char_device() {
            return Err(usage("list member was not a TTY"));
        }
        return Ok(shown.into_bytes());
    }
    Err(usage("TTY could not be found"))
}
impl Options {
    pub fn needs(&self, keys: &[&str]) -> bool {
        self.keys().any(|key| keys.contains(&key))
    }
    fn keys(&self) -> impl Iterator<Item = &str> {
        let sorts = self.sort.iter().map(|(c, _)| c);
        self.columns.iter().chain(sorts).map(|c| c.key.as_str())
    }
    /// Whether a column or a sort key can ask for `Details::own`. The usual listings do not,
    /// and a machine has thousands of processes.
    pub fn needs_own(&self) -> bool {
        self.keys().any(|key| {
            !matches!(
                key,
                "pid"
                    | "ppid"
                    | "pgid"
                    | "sid"
                    | "lwp"
                    | "nlwp"
                    | "uid"
                    | "user"
                    | "euser"
                    | "ruser"
                    | "group"
                    | "tty"
                    | "tt"
                    | "tname"
                    | "s"
                    | "state"
                    | "stat"
                    | "f"
                    | "c"
                    | "%cpu"
                    | "pcpu"
                    | "%mem"
                    | "pmem"
                    | "vsz"
                    | "rss"
                    | "ni"
                    | "pri"
                    | "time"
                    | "bsdtime"
                    | "etime"
                    | "etimes"
                    | "stime"
                    | "start_time"
                    | "start"
                    | "bsdstart"
                    | "lstart"
                    | "wchan"
                    | "comm"
                    | "args"
                    | "cmd"
                    | "command"
            )
        })
    }
    fn quick_list(&mut self, option: &str, list: &[u8]) -> io::Result<()> {
        if list.is_empty() {
            return Err(usage(&missing(option)));
        }
        if !self.quick.is_empty() {
            return Err(plain("q/-q/--quick-pid can only be used once."));
        }
        // A list without an ID would select as if there were no list.
        check_list(list)?;
        for item in parts(list) {
            self.quick.push(process(item)?);
        }
        Ok(())
    }
    // ps(1), obsolete BSD sort keys.
    /// One option can name the fields to sort by.
    fn sorts_once(&self) -> io::Result<()> {
        match self.sort.is_empty() {
            true => Ok(()),
            false => Err(usage("multiple sort options")),
        }
    }
    fn old_order(&mut self, list: &[u8]) -> io::Result<()> {
        let mut desc = false;
        self.sorts_once()?;
        if list.iter().all(|key| matches!(key, b'+' | b'-')) {
            return Err(usage("bad sorting code"));
        }
        for (at, &key) in list.iter().enumerate() {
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
            if list[..at].contains(&key) {
                return Err(usage("bad sorting code"));
            }
            self.sort.push((Column::new(field.as_bytes())?, desc));
            desc = false;
        }
        Ok(())
    }
    fn order(&mut self, option: &str, list: &[u8]) -> io::Result<()> {
        if list.trim_ascii().is_empty() {
            return Err(usage(&missing(option)));
        }
        self.sorts_once()?;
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

    fn filter(&mut self, kind: u8, option: &str, list: &[u8]) -> io::Result<()> {
        if list.is_empty() {
            return Err(usage(&missing(option)));
        }
        check_list(list)?;
        for item in parts(list) {
            let mut v = item.to_vec();
            if matches!(kind, b'p' | b'P' | b's' | b'g') {
                v = process(item)?.to_string().into_bytes();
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
    /// Refuse the name of a user, a group, or a terminal that the system does not have.
    pub fn check_names(&mut self, proc: &bu_proc::Proc) -> io::Result<()> {
        for (kind, name) in &mut self.filters {
            let session = *kind == b'e';
            let (found, what) = match kind {
                b'u' | b'U' => (proc.user_id(name), "user"),
                b'G' | b'E' | b'e' => (proc.group_id(name), "group"),
                b't' => {
                    *name = terminal(proc, name)?;
                    continue;
                }
                _ => continue,
            };
            let known = matches!(found, Ok(Some(_)));
            let digits = name.iter().all(u8::is_ascii_digit);
            let small = digits && number(name).is_some_and(|id| id < u32::MAX.into());
            if session && !known && !small {
                let what = "list of session leaders OR effective group IDs was invalid";
                return Err(usage(what));
            } else if digits && !small {
                return Err(usage(&format!("{what} ID out of range")));
            } else if !digits && !known {
                return Err(usage(&format!("{what} name does not exist")));
            }
        }
        Ok(())
    }
    /// Whether a process that is named by the option q is shown.
    pub fn wants(&self, stat: &bu_proc::Stat) -> bool {
        !self.running || stat.state == b'R'
    }
    pub fn matches(&self, row: &Row, uid: u32, tty: u32) -> bool {
        let s = &row.stat;
        let leader = row.field(6) == s.pid as i64;
        let hidden = leader && self.no_leaders;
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
                b't' => *v == bu_proc::terminal(s.tty).as_bytes(),
                b'u' => *v == row.uid.to_string().as_bytes() || *v == row.user,
                b'U' => *v == row.ruid.to_string().as_bytes() || *v == row.ruser,
                b'G' => *v == row.rgid.to_string().as_bytes() || *v == row.rgroup,
                b'E' | b'e' => *v == row.gid.to_string().as_bytes() || *v == row.group,
                _ => false,
            });
        let implicit =
            self.filters.is_empty() && !self.nonleaders && !self.attached && !self.terminal;
        let default = if self.bsd {
            !hidden
                && (implicit || self.others || self.detached)
                && (self.others || row.uid == uid)
                && (self.detached || s.tty != 0)
        } else {
            implicit && s.tty == tty && row.uid == uid
        };
        self.wants(s) && ((selected || default) != self.invert)
    }

    /// Read the command line. One that makes no sense with the options of System V has a
    /// second chance as BSD options with dashes, as in "ps -aux", and in "ps -ef -o pid", which
    /// is the tree of this terminal with the environment.
    pub fn read(args: &[&[u8]], settings: &Settings, proc: &bu_proc::Proc) -> io::Result<Self> {
        let read = |bsd| -> io::Result<_> {
            let (mut opt, asked) = Self::scan(args, settings, bsd)?;
            opt.check_names(proc)?;
            Ok((opt, asked))
        };
        let own = settings.personality.dashes;
        let ready = |(mut opt, asked): (Self, _)| {
            if opt.text.is_none() && !opt.list_fields && !opt.info {
                opt.arrange(asked, settings)?;
            }
            Ok(opt)
        };
        let first = match read(own).and_then(ready) {
            Ok(opt) => return Ok(opt),
            Err(e) => e,
        };
        let dashes = args
            .iter()
            .any(|w| w.starts_with(b"-") && !w.starts_with(b"--"));
        if own || !dashes || first.kind() != io::ErrorKind::InvalidInput {
            return Err(first);
        }
        read(true).and_then(ready).map_err(|_| first)
    }

    /// Take in each word. With DASHES the options are those of BSD, and all have dashes
    /// but where the personality is BSD.
    fn scan<'a>(
        args: &[&'a [u8]],
        settings: &Settings,
        dashes: bool,
    ) -> io::Result<(Self, Asked<'a>)> {
        let mut opt = Self {
            width: settings.width,
            height: std::env::var("LINES")
                .ok()
                .and_then(|v| dimension(v.as_bytes(), "").ok()),
            charset: settings.charset,
            no_leaders: settings.personality.leaders,
            bsd: settings.personality.bsd,
            ..Self::default()
        };
        let mut asked = Asked::default();
        let mut tasks = None;
        let exclusive = |option: &str| usage(&format!("the option is exclusive: {option}"));
        let mut words = args.iter().copied();
        while let Some(word) = words.next() {
            let mut split = word.splitn(2, |&x| x == b'=');
            let key = split.next().unwrap();
            if key.starts_with(b"--") && word != b"--" {
                let name = std::str::from_utf8(key).unwrap_or_default();
                let given = split.next();
                match name {
                    "--help" => {
                        let topic = given.or_else(|| words.next());
                        opt.text = Some(help::section(topic.unwrap_or_default()));
                        return Ok((opt, asked));
                    }
                    "--info" if args == [b"--info"] => opt.info = true,
                    "--version" if args == [b"--version"] => opt.text = Some(VERSION.clone()),
                    "--info" | "--version" => return Err(exclusive(name)),
                    "--context" => asked.context = true,
                    _ => {
                        let flag = match name {
                            "--signames" => &mut opt.signames,
                            "--forest" => &mut opt.forest,
                            "--deselect" => &mut opt.invert,
                            "--no-headers" | "--no-heading" | "--no-headings" | "--no-header"
                            | "--noheader" | "--noheaders" | "--noheading" | "--noheadings" => {
                                &mut opt.hide
                            }
                            "--headers" | "--header" | "--heading" | "--headings" => {
                                &mut opt.repeat
                            }
                            "--cumulative" => &mut opt.cumulative,
                            _ => {
                                let mut take = || {
                                    given
                                        .or_else(|| words.next())
                                        .ok_or_else(|| usage(&missing(name)))
                                };
                                opt.long(&mut asked, name, &mut take)?;
                                continue;
                            }
                        };
                        if given.is_some() {
                            return Err(usage(&format!("option {name} does not take an argument")));
                        }
                        let headings = name.contains("head");
                        *flag = true;
                        if headings {
                            asked.headings += 1;
                        }
                    }
                }
                continue;
            }
            let dash = word.starts_with(b"-");
            let flags = word.strip_prefix(b"-").unwrap_or(word);
            let unix = dash && !dashes;
            // In a second reading, a word without a dash is not an option.
            if flags.is_empty() || flags == b"-" || dashes && !dash && !settings.personality.dashes
            {
                return Err(usage("garbage option"));
            }
            let session = word.strip_prefix(b"+");
            if session.is_some() || flags[0].is_ascii_digit() {
                // Numbers go last. A dash is for a process group, and a plus for a session.
                opt.bsd = true;
                for word in std::iter::once(word).chain(words.by_ref()) {
                    let (kind, list) = match word {
                        [b'-', list @ ..] => (b'g', list),
                        [b'+', list @ ..] => (b's', list),
                        _ => (b'p', word),
                    };
                    let id = process(list)?.to_string();
                    opt.filters.push((kind, id.into_bytes()));
                }
                break;
            }
            opt.bsd |= !unix;
            for (i, &flag) in flags.iter().enumerate() {
                let letter = char::from(flag);
                let name = if dash {
                    format!("-{letter}")
                } else {
                    letter.into()
                };
                let rest = &flags[i + 1..];
                let next = words.clone().next();
                let bare = next.is_none_or(|v| v.starts_with(b"-") && v != b"-");
                let mut value = || match rest {
                    [] => words.next().ok_or_else(|| usage(&missing(&name))),
                    _ => Ok(rest),
                };
                match (unix, flag) {
                    (false, b'k') => {
                        opt.order(&name, value()?)?;
                        break;
                    }
                    (true, b'H') => {
                        opt.forest = true;
                        opt.indent = true
                    }
                    (_, b'w') => {
                        // ps(1) wide output, then unlimited with the second w.
                        asked.unlimited = asked.wide;
                        asked.wide = true;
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
                    (false, b'h') => {
                        asked.headings += 1;
                        opt.hide = !settings.personality.headings
                    }
                    (false, b'f') => opt.forest = true,
                    (true, b'f') => asked.full = true,
                    (true, b'F') => {
                        asked.extra = true;
                        asked.full = true
                    }
                    (true, b'j') => {
                        asked.jobs = true;
                        asked.modifier = true;
                    }
                    (true, b'l') => asked.long = true,
                    (true, b'c') => asked.scheduler = true,
                    (true, b'y') => asked.rss = true,
                    (true, b'P') => {
                        asked.processor = true;
                        asked.modifier = true;
                    }
                    (true, b'x') if settings.personality.extend => asked.extend = true,
                    (true, b'x') => {
                        return Err(usage("must set personality to get -x option"));
                    }
                    // ps(1) obsolete: the leaders of sessions, which only SunOS leaves out.
                    (false, b'g') => opt.no_leaders = false,
                    (false, b'L') => {
                        if args.len() > 1 || flags.len() > 1 {
                            return Err(exclusive("L"));
                        }
                        opt.list_fields = true;
                    }
                    (_, b'V') => {
                        if args.len() > 1 || flags.len() > 1 {
                            return Err(exclusive(&name));
                        }
                        opt.text = Some(VERSION.clone());
                    }
                    (false, b'l' | b's' | b'v' | b'X' | b'u' | b'j') => {
                        asked.clash |= asked.bsd_format.replace(flag).is_some_and(|f| f != flag);
                    }
                    (false, b'm') if settings.personality.format("m").is_some() => {
                        asked.clash |= asked.bsd_format.replace(flag).is_some_and(|f| f != flag);
                    }
                    (true, b'D') => {
                        opt.date = Some(value()?.to_vec());
                        break;
                    }
                    (_, b'q') => {
                        opt.quick_list(&name, value()?)?;
                        break;
                    }
                    (_, b'O') => {
                        let fields = value()?;
                        if fields.is_empty() {
                            return Err(usage(&missing(&name)));
                        }
                        if !unix
                            && (fields.starts_with(b"-")
                                || fields.starts_with(b"+")
                                || Column::list(fields).is_err())
                        {
                            opt.old_order(fields)?;
                        } else if !asked.lists.is_empty() {
                            return Err(usage(if unix {
                                "option -O can not follow other format options"
                            } else {
                                "option O is neither first format nor sort order"
                            }));
                        } else {
                            asked.lists.push(fields);
                            asked.preload = Some(dash);
                        }
                        break;
                    }
                    (false, b't') if rest.is_empty() && bare => opt.terminal = true,
                    (_, b'o') => {
                        asked.lists.push(value()?);
                        break;
                    }
                    (_, b'p' | b't')
                    | (true, b'C' | b'G' | b'g' | b's' | b'u' | b'U')
                    | (false, b'U') => {
                        let list = value()?;
                        let kind = match (unix, flag) {
                            (false, b'U') => b'u',
                            (true, b'g')
                                if parts(list).all(|v| v.iter().all(u8::is_ascii_digit)) =>
                            {
                                b's'
                            }
                            (true, b'g') => b'e',
                            _ => flag,
                        };
                        opt.filter(kind, &name, list)?;
                        break;
                    }
                    (true, b'L' | b'T') => {
                        let other = if flag == b'T' { "lwp" } else { "spid" };
                        if asked.task_column == Some(other) {
                            return Err(usage("thread flags conflict; can't use both -L and -T"));
                        }
                        opt.threads = true;
                        asked.task_column = Some(if flag == b'T' { "spid" } else { "lwp" });
                    }
                    (_, b'm') | (false, b'H' | b'M') => {
                        let own = (unix, if flag == b'M' { b'm' } else { flag });
                        if tasks.is_some_and(|t| t != own) {
                            return Err(usage(if flag == b'H' || tasks == Some((false, b'H')) {
                                "thread flags conflict; can't use H with m or -m"
                            } else {
                                "thread flags conflict; can't use both m and -m"
                            }));
                        }
                        tasks = Some(own);
                        opt.threads = true;
                        opt.mixed = flag != b'H';
                    }
                    (_, b'Z') | (true, b'M') => {
                        asked.label = true;
                        asked.modifier |= flag == b'Z';
                    }
                    (false, b'e') => opt.environment = true,
                    (false, b'W') => {
                        return Err(usage(
                            "obsolete W option not supported (you have a /dev/drum?)",
                        ))
                    }
                    (true, _) => return Err(usage("unsupported SysV option")),
                    _ => return Err(usage("unsupported option (BSD syntax)")),
                }
            }
        }
        Ok((opt, asked))
    }

    /// The long options that take a value.
    fn long<'a>(
        &mut self,
        asked: &mut Asked<'a>,
        name: &str,
        take: &mut dyn FnMut() -> io::Result<&'a [u8]>,
    ) -> io::Result<()> {
        let kind = match name {
            "--pid" => b'p',
            "--ppid" => b'P',
            "--sid" => b's',
            "--tty" => b't',
            "--user" => b'u',
            "--User" => b'U',
            "--group" => b'E',
            "--Group" => b'G',
            "--quick-pid" => return self.quick_list(name, take()?),
            "--date-format" => {
                self.date = Some(take()?.to_vec());
                return Ok(());
            }
            "--format" => {
                asked.lists.push(take()?);
                return Ok(());
            }
            "--cols" | "--columns" | "--width" => {
                self.width = Some(dimension(take()?, COLUMNS)?);
                return Ok(());
            }
            "--lines" | "--rows" => {
                self.height = Some(dimension(take()?, ROWS)?);
                return Ok(());
            }
            "--delimiter" => {
                let [d] = take()? else {
                    return Err(Error::other("expected one delimiter"));
                };
                self.delimiter = Some(*d);
                return Ok(());
            }
            "--sort" => return self.order(name, take()?),
            _ => return Err(usage("unknown gnu long option")),
        };
        self.filter(kind, name, take()?)
    }

    /// Make columns of what was asked for.
    fn arrange(&mut self, asked: Asked, settings: &Settings) -> io::Result<()> {
        let opt = self;
        let personality = settings.personality;
        let Asked {
            context,
            full,
            extra,
            long,
            scheduler,
            rss,
            processor,
            jobs,
            ..
        } = asked;
        if asked.headings > 1 {
            return Err(usage("only one heading option may be specified"));
        }
        // These count wherever they stand among --columns and its like.
        if asked.wide {
            let wide = |width: usize| width.max(132);
            opt.width = opt.width.filter(|_| !asked.unlimited).map(wide);
        }
        let listed = !asked.lists.is_empty();
        // How many columns the first list has.
        let mut first = None;
        for &list in &asked.lists {
            if list.trim_ascii().is_empty() {
                return Err(usage(&missing("-o")));
            }
            opt.columns.extend(Column::list(list)?);
            first = first.or(Some(opt.columns.len()));
        }
        let bsd_format = asked.bsd_format;
        if !opt.quick.is_empty() {
            let with = |what: &str| plain(&format!("q/-q/--quick-pid cannot be {what}."));
            if opt.terminal || !opt.filters.is_empty() {
                return Err(with("combined with other selection options"));
            }
            if opt.invert {
                return Err(with("used together with negation switches"));
            }
            if opt.forest {
                return Err(with("used together with forest type listings"));
            }
            if !opt.sort.is_empty() {
                return Err(plain(
                    "q/-q,--quick-pid cannot be used together with sort options.",
                ));
            }
        }
        if opt.threads && opt.forest {
            return Err(usage("thread display conflicts with forest display"));
        }
        let unix_format = full || long;
        let conflict = bsd_format.is_some()
            || long
            || extra
            || jobs
            || full && opt.threads
            || !opt.columns.is_empty();
        let mut clash = asked.clash || bsd_format.is_some() && unix_format;
        clash |= listed && (bsd_format.is_some() || long || extra || full);
        // The letters of a format of System V that the personality has as one.
        let letters: String = [(full, 'f'), (long, 'l'), (jobs, 'j')]
            .into_iter()
            .filter(|(on, _)| *on)
            .map(|(_, letter)| letter)
            .collect();
        clash |= letters == "flj" && personality.format("-fj").is_some();
        if context && conflict || clash {
            return Err(usage("conflicting format options"));
        }
        if listed && (asked.modifier || rss || scheduler || asked.label) {
            return Err(usage(
                "can not use output modifiers with user-defined output",
            ));
        }
        if rss && !long && bsd_format.is_none() {
            return Err(usage("modifier -y without format -l makes no sense"));
        }
        let format = match bsd_format {
            _ if context => Some("pid,context,args"),
            None if letters.is_empty() => None,
            None => personality.format(&format!("-{letters}")),
            Some(flag) => {
                let letter = char::from(flag).to_string();
                Some(personality.format(&letter).unwrap_or(match flag {
                    b'l' => "f,uid,pid,ppid,priority,ni,vsz,rss,wchan,stat,tname,bsdtime,args",
                    b's' => "uid,pid,pending,blocked,ignored,caught,stat,tname,bsdtime,args",
                    b'v' => "pid,tname,stat,bsdtime,maj_flt,m_trs,drs,rss,pmem,args",
                    b'X' => "pid,stackp,esp,eip,tmout,alarm,stat,tname,bsdtime,args",
                    b'u' => "user,pid,%cpu,%mem,vsz,rss,tname,stat,start_time,bsdtime,args",
                    _ => "ppid,pid,pgid,sid,tname,tpgid,stat,uid,bsdtime,args",
                }))
            }
        };
        if let Some(dash) = asked.preload {
            let more = Column::list(if full || opt.bsd && (!dash || personality.dashes) {
                b"s,tname,time,ucomm"
            } else {
                b"s,tname,time,args"
            })?;
            let first = first.unwrap_or(0);
            opt.columns.splice(first..first, more);
            opt.columns.insert(0, Column::new(b"pid")?);
        }
        let own = !(listed || asked.modifier || asked.label || scheduler || context);
        if own && format.is_none() && !unix_format {
            if let Some(list) = settings.format.as_deref().filter(|v| !v.is_empty()) {
                match Column::list(list) {
                    Ok(columns) => opt.columns = columns,
                    Err(e) => opt.warning = Some(format!("$PS_FORMAT ignored. ({e})")),
                }
            }
        }
        if opt.columns.is_empty() {
            // A format of -j has its own columns for the groups and sessions.
            let jobs = jobs && (format.is_none() || bsd_format.is_some());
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
                let task = asked.task_column.filter(|&k| k == "lwp");
                let sid = fields
                    .iter()
                    .position(|&k| matches!(k, "sid" | "sess") && !jobs);
                match sid.zip(task) {
                    // The format j has them itself.
                    Some((sid, task)) => fields.insert(sid + 1, task),
                    None => own.extend(task),
                }
                if processor && format.is_none() {
                    own.push("psr");
                }
                let next = at + own.len();
                fields.splice(at..at, own);
                next
            };
            let mut fields = if let Some(f) = format {
                let mut fields: Vec<_> = f.split(',').collect();
                modifiers(&mut fields);
                if scheduler {
                    let pri = fields.iter().position(|k| matches!(*k, "priority" | "pri"));
                    let pri = pri.ok_or_else(|| usage("conflicting format options"))?;
                    fields.splice(pri..pri + 2, ["class", "pri"]);
                    fields.retain(|&k| k != "c");
                }
                if rss {
                    fields.retain(|&k| k != "f");
                    if let Some(address) = fields.iter_mut().find(|k| **k == "addr") {
                        *address = "rss";
                    }
                }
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
                    keys.push(personality.user)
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
                        keys.extend([personality.priority, "ni"])
                    }
                }
                if long {
                    if rss {
                        keys.extend(["rss", "sz"])
                    } else {
                        keys.push(personality.address)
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
                if opt.bsd && !long {
                    keys.push("stat");
                }
                keys.push(if opt.bsd || personality.bsd {
                    "bsdtime"
                } else {
                    "time"
                });
                let whole = full || asked.extend || personality.whole || opt.bsd;
                keys.push(if whole { "args=CMD" } else { "ucmd" });
                keys
            };
            let position = |name| fields.iter().position(|&k| k == name);
            if asked.task_column == Some("spid") {
                let at = position("pid").map_or(0, |i| i + 1);
                fields.insert(at, "spid");
            } else if asked.task_column.is_some() {
                // The task count stands after C, but before CLS and PRI.
                let count = match (full && format.is_none(), scheduler) {
                    (true, true) => position("class"),
                    (true, false) => position("c").map(|i| i + 1),
                    _ => position("%cpu").map(|i| i + 1),
                };
                if let Some(at) = count {
                    fields.insert(at, "nlwp");
                }
            }
            if asked.label {
                fields.insert(0, "label")
            }
            opt.columns = Column::list(fields.join(",").as_bytes())?;
            if personality.address.ends_with("sgi_rss") {
                // The two sizes of -l on IRIX have a colon between them.
                let sizes = opt.columns.iter_mut().filter(|c| c.key == "sz");
                sizes.for_each(|c| c.after = Some(":".into()));
            }
        }
        opt.fit();
        Ok(())
    }

    /// Settle the columns that go by the options and by the width of the screen.
    fn fit(&mut self) {
        let opt = self;
        if opt.numeric {
            for c in opt.columns.iter_mut().filter(|c| c.has_number()) {
                c.left = false;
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
    }
}
