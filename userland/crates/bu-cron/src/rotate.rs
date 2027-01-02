//! Log rotation as logrotate(8) does it: numbered or dated archives, scripts, and the
//! version 2 state file.
use super::{Timestamp, Zone};
use bu_acl::Acl;
use bu_sys::accounts::Table;
use std::{
    collections::BTreeMap,
    ffi::{OsStr, OsString},
    fmt::Write as _,
    fs::{self, File, FileTimes, OpenOptions},
    io::{self, BufReader, Read, Write},
    os::{
        fd::{AsFd, AsRawFd},
        unix::{
            ffi::{OsStrExt, OsStringExt},
            fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
        },
    },
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};
mod config;
use config::{command_name, parent, Interval, Reader, Rule, Set};

pub struct Options<'a> {
    pub state: &'a Path,
    pub force: bool,
    pub debug: bool,
    pub verbose: bool,
    pub skip: bool,
    pub wait: bool,
    pub log: Option<&'a OsStr>,
    /// The command that sends mail.
    pub mail: &'a OsStr,
}
/// Something that was reported already. The run goes on with the next log.
struct Failed;
type Step<T = ()> = Result<T, Failed>;

fn why(e: &io::Error) -> String {
    bu_diag::file_error(e)
}
fn invalid() -> io::Error {
    io::ErrorKind::InvalidData.into()
}
/// Where the messages go: standard error, the file of --log, or syslog.
pub struct Reporter {
    verbose: bool,
    log: Option<File>,
    syslog: bool,
}
impl Reporter {
    fn keep(&mut self, message: &str) {
        if let Some(f) = self.log.as_mut() {
            let _ = writeln!(f, "{message}");
        }
        if self.syslog && !message.trim().is_empty() {
            // LOG_USER | LOG_INFO
            let _ = bu_syslog::local(14, b"logrotate", message.as_bytes());
        }
    }
    /// A message for -v.
    fn tell(&mut self, message: &str) {
        if self.verbose {
            let _ = writeln!(io::stderr(), "{message}");
        }
        self.keep(message);
    }
    fn always(&mut self, message: &str) {
        let _ = writeln!(io::stderr(), "{message}");
        self.keep(message);
    }
    fn warn(&mut self, message: &str) {
        self.always(&format!("warning: {message}"));
    }
    fn error(&mut self, message: &str) {
        self.always(&format!("error: {message}"));
    }
    fn fail<T>(&mut self, message: &str) -> Step<T> {
        self.error(message);
        Err(Failed)
    }
}
/// The ID of an account or a group, by its name or by a number that one has. The error is what a
/// message has after the name.
fn account(table: Table, name: &[u8]) -> std::result::Result<u32, String> {
    let number = || std::str::from_utf8(name).ok()?.parse::<u32>().ok();
    table
        .named_id(name)
        .map_err(|why| format!(": {why}"))?
        .or_else(|| number().filter(|id| table.name_of(*id).is_some()))
        .ok_or_else(String::new)
}
fn safe() -> OpenOptions {
    let mut o = OpenOptions::new();
    o.custom_flags((bu_sys::OpenFlags::NOFOLLOW | bu_sys::OpenFlags::NONBLOCK) as i32);
    o
}
fn regular(file: &File) -> io::Result<()> {
    let m = file.metadata()?;
    if !m.is_file() || m.nlink() != 1 {
        return Err(io::Error::other("expected a regular file with one link"));
    }
    Ok(())
}
fn exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}
fn joined(path: &Path, tail: &[u8]) -> PathBuf {
    let mut s = path.as_os_str().to_owned();
    s.push(OsStr::from_bytes(tail));
    s.into()
}
/// Whether the file system, or the host, keeps no access control lists.
fn listless(e: &io::Error) -> bool {
    // Std has no kind for ENOTSUP of macOS, which differs from EOPNOTSUPP.
    #[cfg(target_os = "macos")]
    if e.raw_os_error() == Some(bu_sys::errno::ENOTSUP) {
        return true;
    }
    e.kind() == io::ErrorKind::Unsupported
}
/// The access control list (acl(5)) of a file, or `None` where the mode says it all.
fn list(value: io::Result<Option<Vec<u8>>>) -> io::Result<Option<Acl>> {
    match value {
        Ok(Some(value)) => Acl::decode(&value).ok_or_else(invalid).map(Some),
        Ok(None) => Ok(None),
        Err(e) if listless(&e) => Ok(None),
        Err(e) => Err(e),
    }
}
/// What a new file allows.
enum Access<'a> {
    /// The mode of the configuration. A default list of the folder stays with it.
    Mode(u32),
    /// The mode and the list of another file.
    Like(u32, Option<&'a Acl>),
}
/// Give an open file the mode and the list of another one. A file system without lists
/// keeps the mode alone, and then the group gets only what the list gave it: the mode
/// of a file with a list shows the mask in the place of the group.
fn allow(file: &File, access: &Access<'_>) -> io::Result<()> {
    let set = |mode| file.set_permissions(fs::Permissions::from_mode(mode));
    let known = |done: io::Result<()>| match done {
        Err(e) if listless(&e) => Ok(false),
        done => done.map(|()| true),
    };
    match access {
        Access::Mode(mode) => set(*mode),
        Access::Like(mode, None) => {
            known(bu_sys::acl::remove_open(file, false))?;
            set(*mode)
        }
        Access::Like(mode, Some(acl)) => {
            let group = acl.get(bu_acl::GROUP_OBJ, bu_acl::UNDEFINED);
            let group = group.map_or(0, |e| e.perm) & acl.mask().unwrap_or(7);
            set(mode & !0o070)?;
            if known(bu_sys::acl::set_open(file, false, &acl.encode()))? {
                return Ok(());
            }
            set(mode & !0o070 | u32::from(group & 7) << 3)
        }
    }
}
/// A new file that nobody else can open before it has its owner and its mode.
fn create_as(path: &Path, uid: u32, gid: u32, access: &Access<'_>) -> io::Result<File> {
    let file = safe().create_new(true).write(true).mode(0o600).open(path)?;
    let set = || {
        let made = file.metadata()?;
        if (made.uid(), made.gid()) != (uid, gid) {
            std::os::unix::fs::fchown(&file, Some(uid), Some(gid))?;
        }
        allow(&file, access)
    };
    if let Err(e) = set() {
        fs::remove_file(path)?;
        return Err(e);
    }
    Ok(file)
}
fn create_like(path: &Path, from: &File) -> io::Result<File> {
    let m = from.metadata()?;
    let acl = list(bu_sys::acl::get_open(from, false))?;
    let access = Access::Like(m.mode() & 0o7777, acl.as_ref());
    create_as(path, m.uid(), m.gid(), &access)
}

const HEADER: &[u8] = b"logrotate state -- version 2";
const HEADER_1: &[u8] = b"logrotate state -- version 1";
/// A local time: the year, month, day, hour, minute, and second.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
struct Stamp([u32; 6]);
impl Stamp {
    fn parse(s: &[u8]) -> io::Result<Self> {
        let s = std::str::from_utf8(s).map_err(|_| invalid())?;
        let mut out = [0; 6];
        let mut n = 0;
        for field in s.split(['-', ':']) {
            *out.get_mut(n).ok_or_else(invalid)? = field.parse().map_err(|_| invalid())?;
            n += 1;
        }
        let [y, m, d, h, min, sec] = out;
        let sane = (1900..10000).contains(&y)
            && (1..13).contains(&m)
            && (1..32).contains(&d)
            && h < 24
            && min < 60
            && sec < 62;
        if n < 3 || !sane {
            return Err(invalid());
        }
        Ok(Self(out))
    }
    /// Days since 1970, for the difference and for the day of the week.
    fn day(self) -> i64 {
        let [y, m, d, ..] = self.0.map(i64::from);
        // The year starts in March, so that a leap day is its last day.
        let (y, m) = if m > 2 { (y, m - 3) } else { (y - 1, m + 9) };
        let years = y * 365 + y.div_euclid(4) - y.div_euclid(100) + y.div_euclid(400);
        years + (153 * m + 2) / 5 + d - 1 - 719468
    }
    fn weekday(self) -> i64 {
        (self.day() + 4).rem_euclid(7)
    }
    fn hour(self) -> i64 {
        self.day() * 24 + i64::from(self.0[3])
    }
    fn hour_start(self) -> Self {
        let [y, m, d, h, ..] = self.0;
        Self([y, m, d, h, 0, 0])
    }
    fn shown(self) -> String {
        let [y, m, d, h, min, _] = self.0;
        format!("{y:04}-{m:02}-{d:02} {h:02}:{min:02}")
    }
}
impl std::fmt::Display for Stamp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let [y, m, d, h, min, s] = self.0;
        write!(f, "{y}-{m}-{d}-{h}:{min}:{s}")
    }
}
type State = BTreeMap<OsString, Stamp>;
/// The entries, and the numbers of the lines that are not one.
fn read_state(data: &[u8]) -> io::Result<(State, Vec<usize>)> {
    let mut state = State::new();
    let mut bad = Vec::new();
    if data.is_empty() {
        return Ok((state, bad));
    }
    let mut lines = data.split(|b| *b == b'\n');
    if !lines.next().is_some_and(|l| l == HEADER || l == HEADER_1) {
        return Err(invalid());
    }
    for (n, line) in lines.enumerate() {
        if line.is_empty() {
            continue;
        }
        let entry = line.iter().rposition(|b| *b == b' ').and_then(|i| {
            let name = match line[..i].trim_ascii() {
                [b'"', inner @ .., b'"'] => {
                    let mut out = Vec::new();
                    let mut bytes = inner.iter();
                    while let Some(&b) = bytes.next() {
                        out.push(if b == b'\\' { *bytes.next()? } else { b });
                    }
                    out
                }
                s if !s.is_empty() && !s.contains(&b'"') => s.to_vec(),
                _ => return None,
            };
            Some((name, Stamp::parse(&line[i + 1..]).ok()?))
        });
        match entry {
            Some((name, stamp)) => {
                state.insert(OsString::from_vec(name), stamp);
            }
            None => bad.push(n + 2),
        }
    }
    Ok((state, bad))
}
fn state_bytes(state: &State) -> Vec<u8> {
    let mut out = [HEADER, b"\n"].concat();
    for (name, stamp) in state {
        out.push(b'"');
        for &b in name.as_bytes() {
            if matches!(b, b'"' | b'\\') {
                out.push(b'\\');
            }
            out.push(b);
        }
        out.extend(format!("\" {stamp}\n").bytes());
    }
    out
}
/// Why a log stays, or `None` when it is due. `len` is its size and `age` its age in
/// seconds.
fn stays(rule: &Rule, len: u64, age: u64, last: Stamp, now: Stamp) -> Option<String> {
    let gap = now.day() - last.day();
    let ago = |what: &str| {
        format!(
            "log has been rotated at {}, which is less than a {what} ago",
            last.shown()
        )
    };
    let same = |n: usize| last.0[..n] == now.0[..n];
    let reason = match rule.interval {
        Interval::Size(n) => (len < n).then(|| "log size is below the 'size' threshold".into()),
        _ if same(4) => Some("log has already been rotated".into()),
        Interval::Hourly => None,
        Interval::Daily => same(3).then(|| ago("day")),
        Interval::Weekly(d) => {
            let today = gap != 0 && d < 7 && now.weekday() == i64::from(d);
            (!today && (0..7).contains(&gap)).then(|| ago("week"))
        }
        Interval::Monthly => same(2).then(|| ago("month")),
        Interval::Yearly => same(1).then(|| ago("year")),
    };
    if rule.max.is_some_and(|n| len > n) {
        return None;
    }
    if reason.is_some() {
        return reason;
    }
    if len < rule.min {
        return Some(
            "'minsize' directive is used and the log size is smaller than the minsize value".into(),
        );
    }
    if age / 86400 < rule.min_age {
        return Some(
            "'minage' directive is used and the log age is smaller than the minage days".into(),
        );
    }
    None
}
/// The words of compressoptions, split as a shell splits quoted words.
fn words(s: &[u8]) -> Vec<OsString> {
    let mut out: Vec<Vec<u8>> = Vec::new();
    let mut quote = None;
    let mut open = false;
    for &b in s {
        match quote {
            Some(q) if q == b => quote = None,
            None if matches!(b, b'"' | b'\'') => {
                quote = Some(b);
                if !open {
                    out.push(Vec::new());
                }
                open = true;
            }
            None if b.is_ascii_whitespace() => open = false,
            _ => {
                if !open {
                    out.push(Vec::new());
                }
                open = true;
                if let Some(w) = out.last_mut() {
                    w.push(b);
                }
            }
        }
    }
    out.into_iter().map(OsString::from_vec).collect()
}
/// The date for dateext, and a pattern for the archives with another date.
fn dated(rule: &Rule, now: i64, zone: &Zone) -> io::Result<(Vec<u8>, Vec<u8>)> {
    let format = rule.date_format.as_deref().unwrap_or(match rule.interval {
        Interval::Hourly => b"-%Y%m%d%H",
        _ => b"-%Y%m%d",
    });
    let back = match (rule.yesterday, rule.hour_ago) {
        (true, _) => 86400,
        (_, true) => 3600,
        _ => 0,
    };
    let time = Timestamp::new(now - back, 0).map_err(|_| invalid())?;
    let (mut date, mut glob) = (Vec::new(), Vec::new());
    let mut rest = format;
    while let Some((&b, tail)) = rest.split_first() {
        let digits = match tail.first() {
            Some(b'Y') if b == b'%' => 4,
            Some(b'm' | b'd' | b'H' | b'M' | b'S' | b'V') if b == b'%' => 2,
            Some(b's') if b == b'%' => 10,
            Some(b'z') if b == b'%' => 0,
            _ => {
                // Any other conversion stands for itself.
                date.push(b);
                if b"*?[\\".contains(&b) {
                    glob.push(b'\\');
                }
                glob.push(b);
                rest = tail;
                continue;
            }
        };
        let conversion = format!("%{}", char::from(tail[0]));
        let text = zone.format(time, &conversion).map_err(|_| invalid())?;
        date.extend(text.bytes());
        if digits == 0 {
            glob.extend(b"[-+]");
        }
        for _ in 0..if digits == 0 { 4 } else { digits } {
            glob.extend(b"[0-9]");
        }
        rest = &tail[1..];
    }
    Ok((date, glob))
}

/// One log that is due, and what the steps before the last one decided for it.
struct Log {
    path: PathBuf,
    meta: fs::Metadata,
    /// The name of the newest archive, before it is compressed.
    archive: PathBuf,
    dispose: Vec<PathBuf>,
    /// Whether the log was put aside, so that the steps after that are due.
    moved: bool,
}
/// Work with the rights of the account that `su` names. This gives the groups
/// that `leave` needs, or nothing where the account is in effect already.
fn enter(report: &mut Reporter, user: Option<(u32, u32)>) -> Result<Option<Vec<u32>>, String> {
    use bu_sys::process::{setgroups, setresgid, setresuid};
    let Some((uid, gid)) = user else {
        return Ok(None);
    };
    let euid = bu_sys::user_ids().1;
    if euid != 0 {
        if euid == uid {
            return Ok(None);
        }
        return Err(format!(
            "error switching euid from {euid} to {uid}: Operation not permitted"
        ));
    }
    report.tell(&format!(
        "switching euid from 0 to {uid} and egid from {} to {gid} (pid {})",
        bu_sys::effective_gid(),
        std::process::id()
    ));
    let change = || {
        let before = bu_sys::privilege::groups()?;
        setgroups(&[gid])?;
        setresgid(bu_sys::real_gid(), gid, bu_sys::real_gid())?;
        setresuid(0, uid, 0)?;
        Ok::<_, io::Error>(before)
    };
    change().map(Some).map_err(|e| {
        let _ = setresgid(bu_sys::real_gid(), bu_sys::real_gid(), bu_sys::real_gid());
        format!("error switching to user {uid}: {}", why(&e))
    })
}
/// Take root back. Nothing can go on without it.
fn leave(before: Option<Vec<u32>>) -> io::Result<()> {
    use bu_sys::process::{setgroups, setresgid, setresuid};
    if let Some(before) = before {
        let gid = bu_sys::real_gid();
        setresuid(0, 0, 0)?;
        setresgid(gid, gid, gid)?;
        setgroups(&before)?;
    }
    Ok(())
}
struct Runner<'a> {
    opts: &'a Options<'a>,
    report: Reporter,
    zone: Zone,
    seconds: i64,
    now: Stamp,
    /// The groups to take back after `su`, while its account is in effect.
    groups: Option<Vec<u32>>,
}
impl Runner<'_> {
    fn enter(&mut self, user: Option<(u32, u32)>) -> Step {
        match enter(&mut self.report, user) {
            Ok(before) => {
                self.groups = before.or(self.groups.take());
                Ok(())
            }
            Err(message) => self.report.fail(&message),
        }
    }
    fn leave(&mut self) -> io::Result<()> {
        leave(self.groups.take())
    }
    /// Start a command: as the caller, or as the account of `su` for good.
    fn run<T>(
        &mut self,
        cmd: &mut Command,
        rule: &Rule,
        as_user: bool,
        act: impl FnOnce(&mut Command) -> io::Result<T>,
    ) -> io::Result<T> {
        let switched = self.groups.is_some();
        self.leave()?;
        if let Some((uid, gid)) = rule.user.filter(|_| switched && as_user) {
            bu_sys::process::run_as(cmd, uid, gid);
        }
        let result = act(cmd);
        if switched && self.enter(rule.user).is_err() {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        result
    }
    fn script(&mut self, rule: &Rule, text: &[u8], args: &[&[u8]]) -> bool {
        if self.opts.debug {
            let show = |i: usize| String::from_utf8_lossy(args.get(i).copied().unwrap_or(b""));
            self.report.tell(&format!(
                "running script with args {} {}: \"{}\"",
                show(0),
                show(1),
                String::from_utf8_lossy(text)
            ));
            return true;
        }
        let mut cmd = Command::new("/bin/sh");
        cmd.arg("-c")
            .arg(OsStr::from_bytes(text))
            .arg("logrotate_script")
            .args(args.iter().map(|a| OsStr::from_bytes(a)));
        match self.run(&mut cmd, rule, false, Command::status) {
            Ok(s) => s.success(),
            Err(e) => {
                self.report
                    .error(&format!("cannot run /bin/sh: {}", why(&e)));
                false
            }
        }
    }
    fn describe(&mut self, set: &Set) {
        let rule = &set.rule;
        let mut s = format!(
            "\nrotating pattern: {} ",
            String::from_utf8_lossy(&set.pattern)
        );
        if self.opts.force {
            s.push_str("forced from command line ");
        } else {
            match rule.interval {
                Interval::Hourly => s.push_str("hourly "),
                Interval::Daily => s.push_str("after 1 days "),
                Interval::Weekly(_) => s.push_str("weekly "),
                Interval::Monthly => s.push_str("monthly "),
                Interval::Yearly => s.push_str("yearly "),
                Interval::Size(n) => _ = write!(s, "{n} bytes "),
            }
        }
        if let Some(d) = &rule.old_dir {
            _ = write!(s, "olddir is {}, ", String::from_utf8_lossy(d));
        }
        s.push_str(if rule.empty {
            "empty log files are rotated, "
        } else {
            "empty log files are not rotated, "
        });
        if rule.min > 0 {
            _ = write!(s, "only log files >= {} bytes are rotated, ", rule.min);
        }
        if let Some(n) = rule.max {
            _ = write!(s, "log files >= {n} are rotated earlier, ");
        }
        if rule.min_age > 0 {
            _ = write!(
                s,
                "only log files older than {} days are rotated, ",
                rule.min_age
            );
        }
        if let Some(m) = &rule.mail {
            _ = write!(s, "old logs mailed to {}, ", String::from_utf8_lossy(m));
        }
        let age = rule.max_age;
        match rule.keep {
            Some(0) => s.push_str("no old logs will be kept"),
            None if age.is_none() => s.push_str("old logs are kept forever"),
            keep => {
                match keep {
                    Some(n) => _ = write!(s, "({n} rotations), "),
                    None => s.push_str("(unlimited rotations), "),
                }
                s.push_str("old logs are removed");
                if let Some(d) = age {
                    _ = write!(s, " after {d} days");
                }
            }
        }
        self.report.tell(&s);
    }
    /// The log, if it is due.
    fn check(&mut self, path: &Path, rule: &Rule, state: &mut State) -> Step<Option<Log>> {
        let name = path.display();
        self.report.tell(&format!("considering log {name}"));
        if path.as_os_str().as_bytes().contains(&b'\n') {
            return self
                .report
                .fail(&format!("log name {name} holds a newline -- skipping"));
        }
        // The state keeps the day of a log from its first look, there or not.
        let meta = match fs::symlink_metadata(path) {
            Ok(m) => Ok(Some(m)),
            Err(e) if rule.missing && e.kind() == io::ErrorKind::NotFound => {
                self.report
                    .tell(&format!("  log {name} does not exist -- skipping"));
                Ok(None)
            }
            Err(e) => self
                .report
                .fail(&format!("stat of {name} failed: {}", why(&e))),
        };
        let last = match state.get(path.as_os_str()) {
            Some(s) => *s,
            None => {
                self.report.tell("Creating new state");
                let s = self.now.hour_start();
                state.insert(path.as_os_str().to_owned(), s);
                s
            }
        };
        let Some(meta) = meta? else { return Ok(None) };
        // Whoever can write to the folder can replace the log while root works on it.
        if rule.user.is_none() && bu_sys::user_ids().1 == 0 {
            let open = fs::metadata(parent(path)).map_or(true, |m| {
                m.mode() & 0o002 != 0 || m.mode() & 0o020 != 0 && m.gid() != 0
            });
            if open {
                return self.report.fail(&format!("skipping \"{name}\" because parent directory has insecure permissions (It's world writable or writable by group which is not \"root\") Set \"su\" directive in config file to tell logrotate which user/group should be used for rotation."));
            }
        }
        if meta.is_symlink() {
            self.report.tell(&format!("  log {name} is symbolic link. Rotation of symbolic links is not allowed to avoid security issues -- skipping."));
            return Ok(None);
        }
        if !meta.is_file() {
            return self
                .report
                .fail(&format!("log {name} is not a regular file -- skipping"));
        }
        if meta.nlink() != 1 && !rule.links {
            self.report.tell(&format!("  log {name} has multiple ({}) hard links. Rotation of files with multiple hard links is not allowed -- skipping.", meta.nlink()));
            return Ok(None);
        }
        self.report.tell(&format!("  Now: {}", self.now.shown()));
        self.report
            .tell(&format!("  Last rotated at {}", last.shown()));
        let age = self.seconds.saturating_sub(meta.mtime()).max(0) as u64;
        let mut reason = if self.opts.force {
            None
        } else if last.hour() - self.now.hour() > 25
            && !matches!(rule.interval, Interval::Size(_))
            && rule.max.is_none_or(|n| meta.len() <= n)
        {
            self.report.error(&format!(
                "log {name} last rotated in the future -- rotation forced"
            ));
            None
        } else {
            stays(rule, meta.len(), age, last, self.now)
        };
        if reason.is_none() && !rule.empty && meta.len() == 0 {
            reason = Some("log is empty".into());
        }
        if let Some(r) = reason {
            self.report
                .tell(&format!("  log does not need rotating ({r})"));
            return Ok(None);
        }
        self.report.tell("  log needs rotating");
        Ok(Some(Log {
            path: path.to_owned(),
            meta,
            archive: PathBuf::new(),
            dispose: Vec::new(),
            moved: false,
        }))
    }
    fn expired(&self, rule: &Rule, path: &Path) -> bool {
        rule.max_age.is_some_and(|days| {
            fs::symlink_metadata(path).is_ok_and(|m| {
                self.seconds.saturating_sub(m.mtime()) > (days as i64).saturating_mul(86400)
            })
        })
    }
    /// Choose the name of the archive, and move the older ones out of its way.
    fn prepare(&mut self, log: &mut Log, set: &Set) -> Step {
        let rule = &set.rule;
        let shown = log.path.display().to_string();
        self.report.tell(&format!(
            "rotating log {shown}, log->rotateCount is {}",
            rule.keep.map_or("-1".to_owned(), |n| n.to_string())
        ));
        let dir = rule.folder(parent(&log.path));
        let file = log.path.file_name().unwrap_or_default().to_owned();
        let mut base = file.as_bytes();
        let mut tail: &[u8] = b"";
        if let Some(e) = &rule.add_extension {
            base = base.strip_suffix(e.as_slice()).unwrap_or(base);
            tail = e;
        }
        if let Some(e) = &rule.extension {
            if let Some(b) = base.strip_suffix(e.as_slice()) {
                base = b;
                tail = e;
            }
        }
        let packed: &[u8] = if rule.compress {
            &rule.compress_suffix
        } else {
            b""
        };
        let (date, glob) = match dated(rule, self.seconds, &self.zone) {
            Ok(x) => x,
            Err(e) => return self.report.fail(&format!("bad date format: {}", why(&e))),
        };
        self.report.tell(&format!(
            "dateext suffix '{}'\nglob pattern '{}'",
            String::from_utf8_lossy(&date),
            String::from_utf8_lossy(&glob)
        ));
        let named = |middle: &[u8]| dir.join(OsStr::from_bytes(&[base, middle, tail].concat()));
        if !rule.dated {
            let slot = |i: u32| named(format!(".{i}").as_bytes());
            log.archive = named(format!(".{}", rule.start).as_bytes());
            if rule.compress && rule.delay {
                if exists(&log.archive) {
                    self.compress(&log.archive, rule, None)?;
                } else {
                    self.report.tell(&format!(
                        "previous log {} does not exist",
                        log.archive.display()
                    ));
                }
            }
            return self.shift(log, set, packed, &slot);
        }
        let matching = |end: &[u8]| -> io::Result<Vec<PathBuf>> {
            let mut out = Vec::new();
            for entry in fs::read_dir(&dir)? {
                let name = entry?.file_name();
                let middle = name
                    .as_bytes()
                    .strip_prefix(base)
                    .and_then(|n| n.strip_suffix(end))
                    .and_then(|n| n.strip_suffix(tail));
                if middle.is_some_and(|m| bu_walk::matches_bytes(&glob, m, false)) {
                    out.push(dir.join(name));
                }
            }
            out.sort();
            Ok(out)
        };
        let mut list = |end: &[u8]| {
            matching(end).or_else(|e| {
                self.report
                    .fail(&format!("cannot read {}: {}", dir.display(), why(&e)))
            })
        };
        if rule.compress && rule.delay {
            for p in list(b"")? {
                self.compress(&p, rule, None)?;
            }
        }
        let old = matching(packed).or_else(|e| {
            self.report
                .fail(&format!("cannot read {}: {}", dir.display(), why(&e)))
        })?;
        if old.is_empty() {
            self.report.tell("glob finding old rotated logs failed");
        }
        log.archive = named(&date);
        for taken in [log.archive.clone(), joined(&log.archive, packed)] {
            if exists(&taken) {
                return self.report.fail(&format!(
                    "destination {} already exists, skipping rotation",
                    taken.display()
                ));
            }
        }
        let extra = rule
            .keep
            .map_or(0, |k| (old.len() + 1).saturating_sub(k as usize));
        for (i, p) in old.into_iter().enumerate() {
            if i < extra || self.expired(rule, &p) {
                log.dispose.push(p);
            }
        }
        if rule.keep == Some(0) {
            log.dispose.push(log.archive.clone());
        }
        Ok(())
    }
    /// Move each archive to the next place. The one past the last place is
    /// disposed of after the rotation. If that fails, it stays there until the
    /// next rotation moves another over it, as in the reference.
    fn shift(
        &mut self,
        log: &mut Log,
        set: &Set,
        packed: &[u8],
        slot: &dyn Fn(u32) -> PathBuf,
    ) -> Step {
        let rule = &set.rule;
        let ends: Vec<&[u8]> = if packed.is_empty() {
            vec![b""]
        } else {
            // An archive from before `compress` keeps its place. The reference
            // writes the next one over it.
            vec![packed, b""]
        };
        let taken = |i: u32| ends.iter().any(|e| exists(&joined(&slot(i), e)));
        let count = match rule.keep {
            Some(n) => n.max(1),
            None => (0..).take_while(|n| taken(rule.start + n)).count() as u32,
        };
        let last = rule.start + count;
        for i in (rule.start..last).rev() {
            for (n, end) in ends.iter().enumerate() {
                let from = joined(&slot(i), end);
                let to = joined(&slot(i + 1), end);
                let there = exists(&from);
                if n > 0 && !there {
                    continue;
                }
                if there && self.expired(rule, &from) {
                    self.dispose(&from, set)?;
                    continue;
                }
                self.report.tell(&format!(
                    "renaming {} to {} (rotatecount {count}, logstart {}, i {i}), ",
                    from.display(),
                    to.display(),
                    rule.start
                ));
                if self.opts.debug {
                    continue;
                }
                if !there {
                    self.report
                        .tell(&format!("old log {} does not exist", from.display()));
                } else if let Err(e) = fs::rename(&from, &to) {
                    return self.report.fail(&format!(
                        "error renaming {} to {}: {}",
                        from.display(),
                        to.display(),
                        why(&e)
                    ));
                }
            }
        }
        match rule.keep {
            None => (),
            // An archive from before `rotate 0` is left alone.
            Some(0) => log.dispose.push(log.archive.clone()),
            Some(_) => {
                let old = ends.iter().map(|end| joined(&slot(last), end));
                log.dispose.extend(old.filter(|p| exists(p)));
                if log.dispose.is_empty() {
                    self.report.tell(&format!(
                        "log {} doesn't exist -- won't try to dispose of it",
                        joined(&slot(last), ends[0]).display()
                    ));
                }
            }
        }
        Ok(())
    }
    /// Copy a log into a new file with the same owner and mode, then empty it if asked.
    fn copy(&mut self, from: &Path, to: &Path, rule: &Rule) -> Step {
        self.report
            .tell(&format!("copying {} to {}", from.display(), to.display()));
        if !self.opts.debug {
            let work = || {
                let mut src = safe().read(true).write(rule.truncate).open(from)?;
                if !rule.links {
                    regular(&src)?;
                }
                let mut out = create_like(to, &src)?;
                if let Err(e) = io::copy(&mut src, &mut out).and_then(|_| out.sync_all()) {
                    fs::remove_file(to)?;
                    return Err(e);
                }
                if rule.truncate {
                    src.set_len(0)?;
                }
                Ok(())
            };
            if let Err(e) = work() {
                return self.report.fail(&format!(
                    "error copying {} to {}: {}",
                    from.display(),
                    to.display(),
                    why(&e)
                ));
            }
        }
        self.report.tell(&format!(
            "{} {}",
            if rule.truncate {
                "truncating"
            } else {
                "Not truncating"
            },
            from.display()
        ));
        Ok(())
    }
    fn holding(log: &Log) -> PathBuf {
        joined(&log.path, b".tmp")
    }
    /// Rename what is in the way of a new file, such as the output of a run that
    /// was interrupted. The name is the reference's.
    fn clear(&mut self, path: &Path) -> Step {
        if !exists(path) {
            return Ok(());
        }
        let tail = Timestamp::new(self.seconds, 0)
            .and_then(|now| self.zone.format(now, "-%Y%m%d%H.backup"))
            .unwrap_or_else(|_| "-.backup".into());
        let mut to = joined(path, tail.as_bytes());
        // A second one in the same hour does not replace the first.
        for n in 1.. {
            if !exists(&to) {
                break;
            }
            to = joined(path, format!("{tail}.{n}").as_bytes());
        }
        self.report.error(&format!(
            "destination {} already exists, renaming to {}",
            path.display(),
            to.display()
        ));
        fs::rename(path, &to).or_else(|e| {
            self.report.fail(&format!(
                "error renaming {} to {}: {}",
                path.display(),
                to.display(),
                why(&e)
            ))
        })
    }
    /// Put the log aside, and make the new one.
    fn rotate(&mut self, log: &mut Log, rule: &Rule) -> Step {
        if rule.copy {
            self.copy(&log.path, &log.archive, rule)?;
            log.moved = true;
            return Ok(());
        }
        // The new log is as open as the old one, unless the configuration says how.
        let keeps = rule.create.as_ref().is_some_and(|o| o.mode.is_none());
        let acl = if keeps && !self.opts.debug {
            match list(bu_sys::acl::get(&log.path, false, false)) {
                Ok(acl) => acl,
                Err(e) => {
                    return self.report.fail(&format!(
                        "cannot read the access control list of {}: {}",
                        log.path.display(),
                        why(&e)
                    ))
                }
            }
        } else {
            None
        };
        let to = if rule.rename_copy {
            Self::holding(log)
        } else {
            log.archive.clone()
        };
        self.report.tell(&format!(
            "renaming {} to {}",
            log.path.display(),
            to.display()
        ));
        if !self.opts.debug {
            if rule.rename_copy {
                self.clear(&to)?;
            }
            let moved = if exists(&to) {
                Err(io::ErrorKind::AlreadyExists.into())
            } else {
                fs::rename(&log.path, &to)
            };
            if let Err(e) = moved {
                return self.report.fail(&format!(
                    "failed to rename {} to {}: {}",
                    log.path.display(),
                    to.display(),
                    why(&e)
                ));
            }
        }
        log.moved = true;
        let Some(o) = rule.create else {
            return Ok(());
        };
        let mode = o.mode.unwrap_or(log.meta.mode() & 0o7777);
        let (uid, gid) = (
            o.uid.unwrap_or(log.meta.uid()),
            o.gid.unwrap_or(log.meta.gid()),
        );
        self.report.tell(&format!(
            "creating new {} mode = 0{mode:o} uid = {uid} gid = {gid}",
            log.path.display()
        ));
        if !self.opts.debug {
            let access = match o.mode {
                Some(mode) => Access::Mode(mode),
                None => Access::Like(mode, acl.as_ref()),
            };
            match create_as(&log.path, uid, gid, &access) {
                // The program that writes the log has made its own.
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => (),
                Err(e) => {
                    return self.report.fail(&format!(
                        "error creating output file {}: {}",
                        log.path.display(),
                        why(&e)
                    ))
                }
                Ok(_) => (),
            }
        }
        Ok(())
    }
    /// What follows the postrotate script: compress, mail, and remove.
    fn finish(&mut self, log: &Log, set: &Set) -> Step {
        let rule = &set.rule;
        if rule.rename_copy {
            let from = Self::holding(log);
            self.copy(&from, &log.archive, rule)?;
            self.report
                .tell(&format!("removing tmp log {}", from.display()));
            if !self.opts.debug {
                self.delete(&from, rule)?;
            }
        }
        let mut newest = log.archive.clone();
        if rule.compress && !rule.delay && rule.keep != Some(0) {
            self.compress(&newest, rule, Some(&log.meta))?;
            newest = joined(&newest, &rule.compress_suffix);
        }
        if rule.mail_first && rule.mail.is_some() {
            // A compressed archive goes by the name of the log, as in the reference.
            let packed = newest != log.archive;
            self.mail(&newest, if packed { &log.path } else { &newest }, rule)?;
        }
        let mut result = Ok(());
        for old in &log.dispose {
            if rule.keep == Some(0) {
                self.report
                    .tell(&format!("disposeName will be {}", old.display()));
            }
            if self.dispose(old, set).is_err() {
                result = Err(Failed);
            }
        }
        result
    }
    /// The level, when the options leave the work to our own gzip.
    fn level(rule: &Rule) -> Option<u8> {
        if command_name(&rule.compress_with) != b"gzip" {
            return None;
        }
        let mut level = 6;
        for w in words(rule.compress_options.as_deref().unwrap_or(b"")) {
            match w.as_bytes() {
                [b'-', d @ b'1'..=b'9'] => level = d - b'0',
                b"--best" => level = 9,
                b"--fast" => level = 1,
                b"-n" | b"--no-name" => (),
                _ => return None,
            }
        }
        Some(level)
    }
    /// Compress an archive. A copy of a log gets the time that the log had.
    fn compress(&mut self, path: &Path, rule: &Rule, like: Option<&fs::Metadata>) -> Step {
        let shown = path.display();
        let with = OsStr::from_bytes(&rule.compress_with);
        self.report
            .tell(&format!("compressing log with: {}", with.display()));
        if self.opts.debug {
            return Ok(());
        }
        let opened = safe().read(true).open(path).and_then(|f| {
            if !rule.links {
                regular(&f)?;
            }
            Ok((f.metadata()?, f))
        });
        let (meta, mut input) = match opened {
            Ok(x) => x,
            Err(e) => {
                return self.report.fail(&format!(
                    "unable to open {shown} (read-only) for compression: {}",
                    why(&e)
                ))
            }
        };
        let name = joined(path, &rule.compress_suffix);
        self.clear(&name)?;
        let mut out = match create_like(&name, &input) {
            Ok(f) => f,
            Err(e) => {
                return self.report.fail(&format!(
                    "unable to open {} for compressed output: {}",
                    name.display(),
                    why(&e)
                ))
            }
        };
        let mut said = Vec::new();
        let packed = if let Some(level) = Self::level(rule) {
            let time = u32::try_from(self.seconds).unwrap_or(0);
            bu_flate::encode(
                &mut input,
                &mut out,
                bu_flate::Format::Gzip,
                level,
                None,
                time,
            )
            .map(|_| true)
        } else {
            (|| {
                let mut cmd = Command::new(with);
                cmd.args(words(rule.compress_options.as_deref().unwrap_or(b"")))
                    .stdin(input.try_clone()?)
                    .stdout(out.try_clone()?);
                let done = self.run(&mut cmd, rule, true, Command::output);
                Ok(match done {
                    Ok(o) => {
                        said = o.stderr;
                        o.status.success()
                    }
                    Err(e) => {
                        said = format!(
                            "error: cannot execute compress command '{}': {}\n",
                            with.display(),
                            why(&e)
                        )
                        .into_bytes();
                        false
                    }
                })
            })()
        };
        if !said.is_empty() {
            self.report.error(&format!(
                "Compressing program wrote following message to stderr when compressing log {shown}:\n{}",
                String::from_utf8_lossy(&said).trim_end()
            ));
        }
        let times = || {
            let meta = like.unwrap_or(&meta);
            out.sync_all()?;
            out.set_times(
                FileTimes::new()
                    .set_accessed(meta.accessed()?)
                    .set_modified(meta.modified()?),
            )
        };
        let result = match packed {
            Ok(true) => times().map_err(|e| format!(": {}", why(&e))),
            Ok(false) => Err(String::new()),
            Err(e) => Err(format!(": {}", why(&e))),
        };
        if let Err(tail) = result {
            let _ = fs::remove_file(&name);
            return self
                .report
                .fail(&format!("failed to compress log {shown}{tail}"));
        }
        self.delete(path, rule)
    }
    fn mail(&mut self, path: &Path, subject: &Path, rule: &Rule) -> Step {
        let Some(to) = rule.mail.as_deref() else {
            return Ok(());
        };
        let shown = path.display();
        self.report.tell(&format!(
            "mailing {shown} to {}",
            String::from_utf8_lossy(to)
        ));
        if self.opts.debug {
            return Ok(());
        }
        let packed = rule.compress && path.as_os_str().as_bytes().ends_with(&rule.compress_suffix);
        let mut text = Vec::new();
        let ready = (|| {
            let mut f = safe().read(true).open(path)?;
            if !rule.links {
                regular(&f)?;
            }
            if !packed {
                f.read_to_end(&mut text)?;
            } else if matches!(command_name(&rule.uncompress_with), b"gunzip") {
                let mut work = bu_flate::Work::default();
                bu_flate::decode(
                    &mut BufReader::new(f),
                    &mut text,
                    bu_flate::Format::Gzip,
                    &mut work,
                )?;
            } else {
                let mut cmd = Command::new(OsStr::from_bytes(&rule.uncompress_with));
                cmd.stdin(f).stderr(Stdio::inherit());
                let o = self.run(&mut cmd, rule, true, Command::output)?;
                if !o.status.success() {
                    return Err(io::Error::other("the command failed"));
                }
                text = o.stdout;
            }
            Ok(())
        })();
        if let Err(e) = ready {
            return self.report.fail(&format!(
                "uncompress command failed mailing {shown}: {}",
                why(&e)
            ));
        }
        let mut cmd = Command::new(self.opts.mail);
        cmd.arg("-s")
            .arg(subject)
            .arg(OsStr::from_bytes(to))
            .stdin(Stdio::piped())
            .stdout(Stdio::null());
        let sent = self.run(&mut cmd, rule, true, |cmd| {
            let mut child = cmd.spawn()?;
            // A command that stops reading decides by its status.
            if let Some(mut pipe) = child.stdin.take() {
                let _ = bu_sys::unbroken(|| pipe.write_all(&text))?;
            }
            child.wait()
        });
        match sent {
            Ok(s) if s.success() => Ok(()),
            Ok(_) => self
                .report
                .fail(&format!("mail command failed for {shown}")),
            Err(e) => {
                self.report
                    .error(&format!("cannot execute mail command: {}", why(&e)));
                self.report
                    .fail(&format!("mail command failed for {shown}"))
            }
        }
    }
    /// Remove an archive for good. One that could not be mailed stays.
    fn dispose(&mut self, path: &Path, set: &Set) -> Step {
        let rule = &set.rule;
        let shown = path.display();
        if rule.mail.is_some() && !rule.mail_first {
            self.mail(path, path, rule)?;
        }
        self.report.tell(&format!("removing old log {shown}"));
        if let Some(text) = &rule.scripts.remove {
            self.report.tell("running preremove script");
            if !self.script(rule, text, &[path.as_os_str().as_bytes()]) {
                return self.report.fail(&format!(
                    "error running preremove script for {shown} of '{}', not removing it",
                    String::from_utf8_lossy(&set.pattern)
                ));
            }
        }
        if self.opts.debug {
            return Ok(());
        }
        self.delete(path, rule)
    }
    fn delete(&mut self, path: &Path, rule: &Rule) -> Step {
        let shown = path.display();
        if rule.shred {
            self.report
                .tell(&format!("Using shred to remove the file {shown}"));
            let mut cmd = Command::new("shred");
            if let Some(n) = rule.shred_cycles {
                cmd.arg("-n").arg(n.to_string());
            }
            // The open file is the one that is checked, whatever its name becomes.
            let done = safe().read(true).write(true).open(path).and_then(|f| {
                if !rule.links {
                    regular(&f)?;
                }
                cmd.arg("-").stdout(f);
                self.run(&mut cmd, rule, true, Command::status)
            });
            if !done.is_ok_and(|s| s.success()) {
                self.report
                    .error(&format!("Failed to shred {shown}, trying unlink"));
            }
        }
        let removed = match fs::symlink_metadata(path) {
            Ok(m) if m.is_dir() => Err(io::ErrorKind::IsADirectory.into()),
            _ => fs::remove_file(path),
        };
        match removed {
            Err(e) if e.kind() != io::ErrorKind::NotFound => self
                .report
                .fail(&format!("Failed to remove old log {shown}: {}", why(&e))),
            _ => Ok(()),
        }
    }
    /// The steps of the logs that share their scripts, or of one log with its own.
    fn batch(&mut self, set: &Set, logs: &mut [Log], state: &mut State) -> Step {
        let rule = &set.rule;
        let pattern = String::from_utf8_lossy(&set.pattern).into_owned();
        let of = |kind: &str, logs: &[Log]| {
            if rule.shared {
                format!("error running shared {kind} script for '{pattern}'")
            } else {
                format!(
                    "error running non-shared {kind} script for {} of '{pattern}'",
                    logs[0].path.display()
                )
            }
        };
        if let Some(text) = &rule.scripts.before {
            self.report.tell("running prerotate script");
            let first = if rule.shared {
                &set.pattern[..]
            } else {
                logs[0].path.as_os_str().as_bytes()
            };
            if !self.script(rule, text, &[first]) {
                let message = of("prerotate", logs);
                return self.report.fail(&message);
            }
        }
        // Every log is looked at, but one that fails stops the rest of the block.
        let mut result = Ok(());
        for log in logs.iter_mut() {
            if self.prepare(log, set).is_err() {
                result = Err(Failed);
            }
        }
        if result.is_err() {
            return result;
        }
        for log in logs.iter_mut() {
            if self.rotate(log, rule).is_err() {
                result = Err(Failed);
            }
            if log.moved && !self.opts.debug {
                state.insert(log.path.as_os_str().to_owned(), self.now);
            }
        }
        // One that failed must not strand the others: their programs still write
        // to the old files until the script runs, and those are not done yet.
        if !logs.iter().any(|log| log.moved) {
            return result;
        }
        if let Some(text) = &rule.scripts.after {
            self.report.tell("running postrotate script");
            let (path, archive) = (&logs[0].path, &logs[0].archive);
            let args: &[&[u8]] = if rule.shared {
                &[&set.pattern]
            } else {
                &[path.as_os_str().as_bytes(), archive.as_os_str().as_bytes()]
            };
            if !self.script(rule, text, args) {
                let message = of("postrotate", logs);
                return self.report.fail(&message);
            }
        }
        for log in logs.iter().filter(|log| log.moved) {
            if self.finish(log, set).is_err() {
                result = Err(Failed);
            }
        }
        result
    }
    fn set(&mut self, set: &Set, state: &mut State) -> Step {
        let rule = &set.rule;
        let pattern = String::from_utf8_lossy(&set.pattern).into_owned();
        self.describe(set);
        if set.paths.is_empty() {
            self.report.tell("No logs found. Rotation not needed.");
            return Ok(());
        }
        self.enter(rule.user)?;
        let mut result = Ok(());
        let mut due = Vec::new();
        for path in &set.paths {
            match self.check(path, rule, state) {
                Ok(log) => due.extend(log),
                Err(Failed) => result = Err(Failed),
            }
        }
        if rule.shared && result.is_err() {
            return result;
        }
        if due.is_empty() {
            if rule.scripts.last.is_some() {
                self.report
                    .tell("not running last action script, since no logs will be rotated");
            }
            return result;
        }
        if let Some(text) = &rule.scripts.first {
            self.report.tell("running first action script");
            if !self.script(rule, text, &[&set.pattern]) {
                return self
                    .report
                    .fail(&format!("error running first action script for {pattern}"));
            }
        }
        let size = if rule.shared { due.len() } else { 1 };
        for logs in due.chunks_mut(size) {
            if self.batch(set, logs, state).is_err() {
                result = Err(Failed);
            }
        }
        // Also when no log moved: it may start again what the first one stopped.
        if let Some(text) = &rule.scripts.last {
            self.report.tell("running last action script");
            if !self.script(rule, text, &[&set.pattern]) {
                return self
                    .report
                    .fail(&format!("error running last action script for {pattern}"));
            }
        }
        result
    }
    /// Open the state file, and take its lock.
    fn open_state(&mut self) -> Result<Option<File>, u8> {
        let path = self.opts.state;
        let shown = path.display();
        if path == Path::new("/dev/null") {
            return Ok(None);
        }
        if !exists(path) {
            if self.opts.debug {
                self.report
                    .tell(&format!("state file {shown} does not exist"));
                return Ok(None);
            }
            self.report
                .tell(&format!("Creating stub state file: {shown}"));
            let made = safe()
                .create_new(true)
                .write(true)
                .mode(0o640)
                .open(path)
                .and_then(|mut f| f.write_all(&state_bytes(&State::new())));
            match made {
                Err(e) if e.kind() != io::ErrorKind::AlreadyExists => {
                    self.report.error(&format!(
                        "error creating stub state file {shown}: {}",
                        why(&e)
                    ));
                    return Err(3);
                }
                _ => (),
            }
        }
        loop {
            let opened = safe().read(true).open(path).and_then(|f| {
                regular(&f)?;
                Ok((f.metadata()?, f))
            });
            let (meta, file) = match opened {
                Ok(x) => x,
                Err(e) => {
                    self.report
                        .error(&format!("error opening state file {shown}: {}", why(&e)));
                    return Err(3);
                }
            };
            if self.opts.skip || self.opts.debug {
                return Ok(Some(file));
            }
            if meta.mode() & 0o004 != 0 {
                self.report.warn(&format!("state file {shown} is world-readable and thus can be locked from other unprivileged users. Skipping lock acquisition..."));
                return Ok(Some(file));
            }
            let locked = if self.opts.wait {
                bu_sys::launch::lock_number(file.as_raw_fd(), 2)
            } else {
                bu_sys::lock_exclusive(file.as_fd())
            };
            match locked {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    self.report.error(&format!("state file {shown} is already locked\nlogrotate does not support parallel execution on the same set of logfiles."));
                    return Err(3);
                }
                Err(e) => {
                    self.report.error(&format!(
                        "error acquiring lock on state file {shown}: {}",
                        why(&e)
                    ));
                    return Err(3);
                }
                Ok(()) => (),
            }
            // The run that had the lock has put a new file in its place.
            if fs::symlink_metadata(path)
                .is_ok_and(|m| (m.dev(), m.ino()) == (meta.dev(), meta.ino()))
            {
                self.report
                    .tell(&format!("acquired lock on state file {shown}"));
                return Ok(Some(file));
            }
        }
    }
    /// Write a new state file beside the old one, then put it in its place. An old
    /// one that is not a state file may be anything, so it stays under another name.
    fn save_state(&mut self, state: &State, old: &File, unknown: bool) -> Step {
        let path = self.opts.state;
        let temporary = joined(path, b".tmp");
        let write = || {
            let meta = old.metadata()?;
            match fs::symlink_metadata(&temporary) {
                Ok(m) if m.is_file() => fs::remove_file(&temporary)?,
                _ => (),
            }
            let mut f = create_as(
                &temporary,
                meta.uid(),
                meta.gid(),
                &Access::Mode(meta.mode() & 0o7770),
            )?;
            f.write_all(&state_bytes(state))?;
            f.sync_all()?;
            if unknown {
                // An earlier one that was kept stays too.
                let mut kept = joined(path, b".damaged");
                let mut count = 0;
                while exists(&kept) {
                    count += 1;
                    kept = joined(path, format!(".damaged.{count}").as_bytes());
                }
                fs::rename(path, kept)?;
            }
            fs::rename(&temporary, path)
        };
        write().or_else(|e| {
            self.report.fail(&format!(
                "error writing state file {}: {}",
                path.display(),
                why(&e)
            ))
        })
    }
}
/// The file of --log, which scripts get as descriptor 3 unless the caller has
/// something of its own open there. It can be /dev/stdout or another link, as after `>` in
/// a shell. But where another account can change what the name stands for, it has to be a
/// plain file with one name, or that account could have any file of root emptied.
fn log_file(path: &OsStr) -> io::Result<File> {
    let mut path = PathBuf::from(path);
    let mut links = 0;
    let file = loop {
        let mut options = OpenOptions::new();
        options.write(true).create(true).mode(0o644);
        let folder = path.parent().filter(|p| !p.as_os_str().is_empty());
        let folder = folder.unwrap_or(Path::new(".")).canonicalize()?;
        if !own_folder(&folder)? {
            if fs::symlink_metadata(&path).is_ok_and(|m| m.is_symlink()) {
                let text = "a link in a folder that another account can change";
                return Err(io::Error::other(text));
            }
            let flags = bu_sys::OpenFlags::NOFOLLOW | bu_sys::OpenFlags::NONBLOCK;
            let file = options
                .truncate(false)
                .custom_flags(flags as i32)
                .open(&path)?;
            regular(&file)?;
            file.set_len(0)?;
            break file;
        }
        match fs::read_link(&path) {
            // A link of proc(5) is an open file, and its text need not be a path.
            Ok(target) if !folder.starts_with("/proc") => path = folder.join(target),
            _ => break options.truncate(true).open(&path)?,
        }
        links += 1;
        if links > 40 {
            return Err(io::Error::other("too many levels of symbolic links"));
        }
    };
    if file.as_raw_fd() == 3 {
        bu_sys::launch::inherit(3, false)?;
    }
    Ok(file)
}
/// Whether only root and the caller can change the names in a folder, whose path has no
/// links, and lead that path elsewhere.
fn own_folder(folder: &Path) -> io::Result<bool> {
    let caller = bu_sys::user_ids().1;
    for (at, folder) in folder.ancestors().enumerate() {
        let m = fs::metadata(folder)?;
        let others = m.mode() & 0o002 != 0 || m.mode() & 0o020 != 0 && m.gid() != 0;
        // In a sticky folder nobody moves the names of others, but anybody can add some.
        let kept = !others || at > 0 && m.mode() & 0o1000 != 0;
        if !kept || ![0, caller].contains(&m.uid()) {
            return Ok(false);
        }
    }
    Ok(true)
}
impl Options<'_> {
    /// Rotate what is due. The result is the exit status.
    pub fn execute(&self, files: &[&OsStr]) -> u8 {
        let syslog = !self.debug && self.log == Some(OsStr::new("syslog"));
        let mut report = Reporter {
            verbose: self.verbose,
            log: None,
            syslog,
        };
        if let Some(path) = self.log.filter(|_| !self.debug && !syslog) {
            match log_file(path) {
                Ok(f) => report.log = Some(f),
                Err(e) => {
                    report.error(&format!(
                        "error opening log file {}: {}",
                        path.display(),
                        why(&e)
                    ));
                    return 1;
                }
            }
        }
        if self.debug {
            report.warn("logrotate in debug mode does nothing except printing debug messages!  Consider using verbose mode (-v) instead if this is not what you want.\n");
        }
        let clock = || -> io::Result<(Zone, i64, Stamp)> {
            let seconds = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map_err(io::Error::other)?
                .as_secs() as i64;
            let zone = Zone::load(std::env::var("TZ").ok().as_deref()).map_err(|_| invalid())?;
            let now = Timestamp::new(seconds, 0)
                .and_then(|t| zone.format(t, "%Y-%m-%d-%H:%M:%S"))
                .map_err(|_| invalid())?;
            let stamp = Stamp::parse(now.as_bytes())?;
            Ok((zone, seconds, stamp))
        };
        let (zone, seconds, now) = match clock() {
            Ok(x) => x,
            Err(e) => {
                report.error(&format!("cannot tell the time: {}", why(&e)));
                return 1;
            }
        };
        let mut reader = Reader::new(&mut report, self.debug);
        let mut good = true;
        for file in files {
            good &= reader.read(Path::new(file), 0);
        }
        let sets = reader.sets;
        let mut run = Runner {
            opts: self,
            report,
            zone,
            seconds,
            now,
            groups: None,
        };
        let mut file = match run.open_state() {
            Ok(f) => f,
            Err(status) => return status,
        };
        let mut state = State::new();
        let mut unknown = false;
        if let Some(f) = file.as_mut() {
            let shown = self.state.display();
            run.report
                .tell(&format!("Reading state from file: {shown}"));
            let mut data = Vec::new();
            match f.read_to_end(&mut data).and_then(|_| read_state(&data)) {
                Ok((s, bad)) => {
                    state = s;
                    for n in bad {
                        run.report
                            .error(&format!("bad line {n} in state file {shown}"));
                        good = false;
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::InvalidData => {
                    run.report
                        .error(&format!("bad top line in state file {shown}"));
                    good = false;
                    unknown = true;
                }
                Err(e) => {
                    run.report
                        .error(&format!("error reading state file {shown}: {}", why(&e)));
                    return 1;
                }
            }
        }
        run.report.tell(&format!("\nHandling {} logs", sets.len()));
        for set in &sets {
            good &= run.set(set, &mut state).is_ok();
            if let Err(e) = run.leave() {
                run.report.error(&format!(
                    "error switching back to the first user: {}",
                    why(&e)
                ));
                return 1;
            }
        }
        // A log that no block names any longer is forgotten after a year.
        let named = |name: &OsStr| sets.iter().flat_map(|s| &s.paths).any(|p| p == name);
        state.retain(|name, last| now.day() - last.day() <= 366 || named(name));
        if let Some(f) = file.filter(|_| !self.debug) {
            good &= run.save_state(&state, &f, unknown).is_ok();
        }
        u8::from(!good)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folder(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("{name}-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        root
    }
    fn options(state: &Path) -> Options<'_> {
        Options {
            state,
            force: false,
            debug: false,
            verbose: false,
            wait: false,
            skip: false,
            log: None,
            mail: OsStr::new("/usr/bin/false"),
        }
    }
    fn stamp(s: &str) -> Stamp {
        Stamp::parse(s.as_bytes()).unwrap()
    }

    #[test]
    fn every_damaged_state_file_is_kept() {
        let root = folder("damaged");
        let (config, state) = (root.join("config"), root.join("state"));
        fs::write(&config, "").unwrap();
        for text in ["one", "two", "three"] {
            fs::write(&state, text).unwrap();
            assert_eq!(options(&state).execute(&[config.as_os_str()]), 1);
        }
        let kept = ["", ".1", ".2"]
            .map(|tail| fs::read_to_string(root.join(format!("state.damaged{tail}"))).unwrap());
        fs::remove_dir_all(root).unwrap();
        assert_eq!(kept, ["one", "two", "three"]);
    }

    #[test]
    fn a_log_that_cannot_be_read_is_noted() {
        let root = folder("noted");
        let (config, state) = (root.join("config"), root.join("state"));
        let log = root.join("nosuch");
        fs::write(&config, format!("\"{}\" {{\n}}\n", log.display())).unwrap();
        assert_eq!(options(&state).execute(&[config.as_os_str()]), 1);
        let text = fs::read_to_string(&state).unwrap();
        fs::remove_dir_all(root).unwrap();
        assert!(text.contains(&format!("\"{}\" ", log.display())), "{text}");
    }

    #[test]
    fn a_compressed_copy_has_the_time_of_the_log() {
        let root = folder("copied");
        let (config, state) = (root.join("config"), root.join("state"));
        let log = root.join("a");
        fs::write(&log, "a\n").unwrap();
        let then = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_000_000_000);
        let f = fs::File::options().write(true).open(&log).unwrap();
        f.set_modified(then).unwrap();
        let block = "copytruncate\ncompress\nrotate 1\nsize 1";
        fs::write(&config, format!("\"{}\" {{\n{block}\n}}\n", log.display())).unwrap();
        assert_eq!(options(&state).execute(&[config.as_os_str()]), 0);
        let time = fs::metadata(root.join("a.1.gz")).unwrap().modified().unwrap();
        fs::remove_dir_all(root).unwrap();
        assert_eq!(time, then);
    }

    #[test]
    fn missing_log_preserves_weekly_rotation_on_both_sides() {
        let root = folder("weekly");
        let config = root.join("config");
        let state = root.join("state");
        let mut rules = String::new();
        let mut dates = String::from("logrotate state -- version 2\n");
        for name in ["a", "b", "c"] {
            let path = root.join(name);
            rules.push_str(&format!(
                "\"{}\" {{\nweekly\nrotate 4\ncreate\n}}\n",
                path.display()
            ));
            if name != "b" {
                fs::write(&path, b"x").unwrap();
                dates.push_str(&format!("\"{}\" 2000-1-1-0:0:0\n", path.display()));
            }
        }
        fs::write(&config, rules).unwrap();
        fs::write(&state, dates).unwrap();
        for _ in 0..2 {
            assert_eq!(options(&state).execute(&[config.as_os_str()]), 1);
        }
        for name in ["a", "c"] {
            assert_eq!(fs::read(root.join(format!("{name}.1"))).unwrap(), b"x");
            assert!(!root.join(format!("{name}.2")).exists());
        }
        fs::remove_dir_all(root).unwrap();
    }

    // The file system of macOS refuses a name that is not UTF-8.
    #[cfg(not(target_os = "macos"))]
    #[test]
    fn copied_log_and_state_keep_non_text_names() {
        let root = folder("rotate");
        let path = root.join(OsStr::from_bytes(b"x\xff"));
        let config = root.join("config");
        let state = root.join("state");
        fs::write(&path, b"raw\xfe").unwrap();
        fs::write(
            &config,
            [
                b"\"".as_slice(),
                path.as_os_str().as_bytes(),
                b"\" {\nrotate 2\ncopytruncate\nsize 8\n}\n",
            ]
            .concat(),
        )
        .unwrap();
        let mut opts = options(&state);
        opts.force = true;
        assert_eq!(opts.execute(&[config.as_os_str()]), 0);
        assert!(fs::read(&path).unwrap().is_empty());
        assert_eq!(fs::read(joined(&path, b".1")).unwrap(), b"raw\xfe");
        assert!(read_state(&fs::read(&state).unwrap())
            .unwrap()
            .0
            .contains_key(path.as_os_str()));
        opts.force = false;
        fs::write(&path, b"keep").unwrap();
        assert_eq!(opts.execute(&[config.as_os_str()]), 0);
        assert_eq!(fs::read(&path).unwrap(), b"keep");
        fs::remove_dir_all(root).unwrap();
    }

    /// An archive that cannot be mailed stays until the next rotation, one from
    /// before `compress` moves up, and what an interrupted run left is renamed.
    #[test]
    fn archives_in_the_way() {
        let root = folder("archives");
        let log = root.join("log");
        let config = root.join("config");
        let state = root.join("state");
        let put = |tail: &str, text: &str| fs::write(root.join(tail), text).unwrap();
        let get = |tail: &str| fs::read_to_string(root.join(tail)).unwrap();
        let mut opts = options(&state);
        opts.force = true;

        put("log", "new");
        put("log.1", "old");
        let block = |lines: &str| {
            fs::write(&config, format!("\"{}\" {{\n{lines}\n}}\n", log.display())).unwrap()
        };
        block("rotate 1\nmail someone");
        assert_eq!(opts.execute(&[config.as_os_str()]), 1);
        assert_eq!((get("log.1"), get("log.2")), ("new".into(), "old".into()));
        put("log", "third");
        assert_eq!(opts.execute(&[config.as_os_str()]), 1);
        assert_eq!((get("log.1"), get("log.2")), ("third".into(), "new".into()));
        assert!(!root.join("log.3").exists());

        put("log.1", "new");
        put("log.2", "old");
        put("log", "newer");
        block("rotate 5\ncompress");
        assert_eq!(opts.execute(&[config.as_os_str()]), 0);
        assert_eq!((get("log.2"), get("log.3")), ("new".into(), "old".into()));
        assert!(root.join("log.1.gz").exists() && !root.join("log.1").exists());

        let saved = || {
            let names = fs::read_dir(&root).unwrap().map(|e| e.unwrap().path());
            let mut found: Vec<_> = names
                .filter(|p| p.to_string_lossy().contains(".backup"))
                .collect();
            found.sort();
            // The hour of the run, and a number for the second one of an hour.
            assert!(found.iter().all(|p| {
                let name = p.file_name().unwrap().to_str().unwrap();
                let tail = name.split_once('-').unwrap().1;
                tail[..10].bytes().all(|b| b.is_ascii_digit()) && tail[10..].starts_with(".backup")
            }));
            let text = found.iter().map(|p| fs::read_to_string(p).unwrap());
            let text = text.collect::<Vec<_>>();
            found.iter().for_each(|p| fs::remove_file(p).unwrap());
            text
        };
        for (lines, tail) in [
            ("rotate 9\ncompress\ndelaycompress", "log.1.gz"),
            ("rotate 9\nrenamecopy", "log.tmp"),
        ] {
            block(lines);
            put("log.1", "plain");
            for text in ["first", "second"] {
                put("log", text);
                put(tail, text);
                assert_eq!(opts.execute(&[config.as_os_str()]), 0);
                assert_eq!(get("log.1"), text);
            }
            // The hour can change between the two, but the order stays.
            assert_eq!(saved(), ["first", "second"]);
        }
        fs::remove_dir_all(root).unwrap();
    }

    /// `ln -s SUBJECT ADDRESS` keeps what the command of --mail got.
    #[test]
    fn a_compressed_archive_is_mailed_under_the_name_of_the_log() {
        let root = folder("subject");
        let (log, config, state) = (root.join("log"), root.join("config"), root.join("state"));
        let sent = root.join("sent");
        let mut opts = options(&state);
        (opts.force, opts.mail) = (true, OsStr::new("ln"));
        for (more, name) in [("compress", "log"), ("", "log.1")] {
            fs::write(&log, "new").unwrap();
            let (log, sent) = (log.display(), sent.display());
            let text = format!("\"{log}\" {{\nrotate 1\nmail {sent}\nmailfirst\n{more}\n}}\n");
            fs::write(&config, text).unwrap();
            assert_eq!(opts.execute(&[config.as_os_str()]), 0);
            let sent = root.join("sent");
            assert_eq!(fs::read_link(&sent).unwrap(), root.join(name));
            fs::remove_file(sent).unwrap();
        }
        fs::remove_dir_all(root).unwrap();
    }

    /// Everybody may read the file of --log, less the umask, and a link leads to one.
    #[test]
    fn the_file_of_log_is_for_all_to_read() {
        let root = folder("logged");
        let (file, link) = (root.join("file"), root.join("link"));
        std::os::unix::fs::symlink("file", &link).unwrap();
        fs::write(root.join("other"), "").unwrap();
        let mode = |name: &str| fs::metadata(root.join(name)).unwrap().mode() & 0o777;
        log_file(link.as_os_str())
            .unwrap()
            .write_all(b"old")
            .unwrap();
        assert_eq!(mode("file"), mode("other") & 0o644);
        log_file(file.as_os_str()).unwrap();
        assert_eq!(fs::read(&link).unwrap(), b"");
        fs::remove_dir_all(root).unwrap();
    }

    /// Another account can put a link into this folder, and the file it leads to stays.
    #[test]
    fn the_file_of_log_is_no_link_of_another_account() {
        let root = folder("foreign");
        let shared = root.join("shared");
        fs::create_dir(&shared).unwrap();
        let (kept, log) = (root.join("kept"), shared.join("log"));
        fs::write(&kept, "text").unwrap();
        for mode in [0o777, 0o1777] {
            fs::set_permissions(&shared, fs::Permissions::from_mode(mode)).unwrap();
            std::os::unix::fs::symlink(&kept, &log).unwrap();
            // A link of ours that leads to theirs is no better.
            let ours = root.join("ours");
            std::os::unix::fs::symlink("shared/log", &ours).unwrap();
            assert!(log_file(log.as_os_str()).is_err());
            assert!(log_file(ours.as_os_str()).is_err());
            fs::remove_file(&log).unwrap();
            fs::hard_link(&kept, &log).unwrap();
            assert!(log_file(log.as_os_str()).is_err());
            assert_eq!(fs::read(&kept).unwrap(), b"text");
            fs::remove_file(&log).unwrap();
            log_file(ours.as_os_str()).unwrap();
            assert!(log.is_file());
            fs::remove_file(&log).unwrap();
            fs::remove_file(ours).unwrap();
        }
        fs::remove_dir_all(root).unwrap();
    }

    /// The new log, the copy, and the compressed archive have the list of the log, as with
    /// logrotate 3.22.0. A mode in the configuration has none of it.
    #[cfg(target_os = "linux")]
    #[test]
    fn access_lists_follow_the_log() {
        use bu_acl::{Entry, GROUP_OBJ, MASK, OTHER, UNDEFINED, USER, USER_OBJ};
        let root = folder("lists");
        let (log, config) = (root.join("log"), root.join("config"));
        let state = root.join("state");
        let of = |path: &Path| list(bu_sys::acl::get(path, false, false)).unwrap();
        let mode = |path: &Path| fs::metadata(path).unwrap().mode() & 0o777;
        let entry = |tag, perm| Entry::new(tag, if tag == USER { 1 } else { UNDEFINED }, perm);
        let acl = [
            (USER_OBJ, 6),
            (USER, 6),
            (GROUP_OBJ, 4),
            (MASK, 6),
            (OTHER, 0),
        ];
        let acl = Acl(acl.map(|(tag, perm)| entry(tag, perm)).to_vec());
        let mut opts = options(&state);
        opts.force = true;
        for (lines, archive, kept) in [
            ("create\ncompress", "log.1.gz", true),
            ("copytruncate", "log.1", true),
            ("renamecopy\ncreate", "log.1", true),
            ("create 0600", "log.1", false),
        ] {
            fs::write(&log, "text").unwrap();
            if let Err(e) = bu_sys::acl::set(&log, false, false, &acl.encode()) {
                // A folder in memory may keep no lists.
                assert!(listless(&e), "{e}");
                break;
            }
            let text = format!("\"{}\" {{\nrotate 1\n{lines}\n}}\n", log.display());
            fs::write(&config, text).unwrap();
            assert_eq!(opts.execute(&[config.as_os_str()]), 0);
            let archive = root.join(archive);
            assert_eq!(of(&archive).as_ref(), Some(&acl), "{lines}");
            assert_eq!(of(&log).as_ref(), kept.then_some(&acl), "{lines}");
            assert_eq!(mode(&log), if kept { 0o660 } else { 0o600 }, "{lines}");
            fs::remove_file(log.as_path()).unwrap();
            fs::remove_file(archive).unwrap();
        }
        fs::remove_dir_all(root).unwrap();
    }

    /// A log that cannot be moved does not strand the others of its block.
    #[test]
    fn a_failure_in_a_shared_block() {
        let root = folder("shared");
        let config = root.join("config");
        let state = root.join("state");
        let put = |name: &str, text: &str| fs::write(root.join(name), text).unwrap();
        let get = |name: &str| fs::read_to_string(root.join(name)).unwrap();
        let mut opts = options(&state);
        opts.force = true;
        let fill = || {
            for name in ["a.log", "b.log", "c.log"] {
                put(name, name)
            }
        };
        let block = |before: &str| {
            let at = root.display();
            let text = format!(
                "{at}/*.log {{\nrenamecopy\nsharedscripts\nrotate 3\nprerotate\n{before}\nendscript\npostrotate\necho >> {at}/ran\nendscript\n}}\n"
            );
            fs::write(&config, text).unwrap()
        };
        fill();
        block(&format!("rm {}/b.log", root.display()));
        assert_eq!(opts.execute(&[config.as_os_str()]), 1);
        assert_eq!(
            (get("a.log.1"), get("c.log.1")),
            ("a.log".into(), "c.log".into())
        );
        assert_eq!(get("ran"), "\n");
        assert!(!root.join("a.log.tmp").exists() && !root.join("c.log.tmp").exists());
        fs::remove_dir_all(root).unwrap();
    }

    /// The answers of logrotate 3.22.0 for the same dates.
    #[test]
    fn intervals() {
        let mut rule = Rule::default();
        let now = stamp("2026-3-15-10:20:30"); // a Sunday
        let sunday = Interval::Weekly(0);
        for (interval, last, now, due) in [
            (Interval::Daily, "2026-3-14-23:0:0", now, true),
            (Interval::Daily, "2026-3-15-1:0:0", now, false),
            (Interval::Hourly, "2026-3-15-9:59:0", now, true),
            (Interval::Hourly, "2026-3-15-10:1:0", now, false),
            (sunday, "2026-3-14-1:0:0", now, true),
            (sunday, "2026-3-15-1:0:0", now, false),
            (sunday, "2026-3-13-1:0:0", stamp("2026-3-16"), false),
            (sunday, "2026-3-8-1:0:0", stamp("2026-3-16"), true),
            (Interval::Weekly(7), "2026-3-9-1:0:0", now, false),
            (Interval::Weekly(7), "2026-3-8-1:0:0", now, true),
            (Interval::Weekly(2), "2026-3-9-1:0:0", now, false),
            (Interval::Monthly, "2026-3-1-0:0:0", now, false),
            (Interval::Monthly, "2026-2-28-0:0:0", now, true),
            (Interval::Yearly, "2026-1-1-0:0:0", now, false),
            (Interval::Yearly, "2025-12-31", now, true),
        ] {
            rule.interval = interval;
            assert_eq!(
                stays(&rule, 2, 0, stamp(last), now).is_none(),
                due,
                "{last} {now}"
            );
        }
        rule.interval = Interval::Daily;
        rule.min = 3;
        assert!(stays(&rule, 2, 0, stamp("2026-1-1"), now).is_some());
        rule.max = Some(1);
        assert!(stays(&rule, 2, 0, stamp("2026-3-15"), now).is_none());
    }

    #[test]
    fn state_names_and_bad_lines() {
        let data = b"logrotate state -- version 2\n\"/a\\\"b c\" 2026-1-2-3:4:5\n\"/x\" junk\n/old 2026-1-2\n";
        let (state, bad) = read_state(data).unwrap();
        assert_eq!(bad, [3]);
        assert_eq!(state[OsStr::new("/a\"b c")], stamp("2026-1-2-3:4:5"));
        let again = read_state(&state_bytes(&state)).unwrap();
        assert_eq!(again, (state, Vec::new()));
        assert!(read_state(b"root:x:0:0\n").is_err());
        assert_eq!(stamp("1970-1-1").day(), 0);
        assert_eq!(stamp("2000-3-1").day(), 11017);
    }
}
