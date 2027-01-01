//! The limits that /etc/security/limits.conf and the .conf files of
//! /etc/security/limits.d give a session, for each program that starts one.
//! limits.conf(5) and pam_limits(8) of Linux-PAM 1.7.0 describe them. What the two
//! leave open, such as which of two entries wins, was found by running Debian 13's
//! su, runuser, login, sudo, and sshd over files that differ in one point each.
use crate::modules::{drop_ins, Member, Wanted};
use bu_accounts::Account;
use bu_sys::{
    accounts::{
        class::{self, Depth},
        database::{find_user, User},
    },
    process,
    shell::{self, Limit},
};
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
    ffi::{CString, OsStr},
    fs,
    io::{self, Read, Write},
    os::{fd::AsFd, unix::ffi::OsStrExt},
    path::{Path, PathBuf},
};

const FILE: &str = "/etc/security/limits.conf";
const DIRECTORY: &str = "/etc/security/limits.d";
/// The most files that a process may have open, whatever its limit.
const MOST_FILES: &str = "/proc/sys/fs/nr_open";
const UNLIMITED: u64 = u64::MAX;
/// LOG_AUTHPRIV | LOG_ERR and LOG_WARNING of syslog(3).
const WRONG: u8 = 10 * 8 + 3;
const REFUSED: u8 = 10 * 8 + 4;

/// How closely an entry names the user. The closest one counts, and of two that are
/// as close, the later one.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
enum Rank {
    #[default]
    Unset,
    /// `*`
    Everybody,
    /// `%`
    Total,
    /// `%group`
    Together,
    Group,
    User,
}

/// Whose sessions a limit for logins counts.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Count {
    /// The user's.
    Own,
    /// Those of all members of the group, and of who may be one.
    Members(Wanted),
    /// Those of all users.
    Users,
    /// Everything that logind(8) calls a session, for maxsyslogins.
    All,
}

struct Resource {
    item: &'static str,
    limit: Limit,
    /// The soft and the hard limit.
    ranks: [Rank; 2],
    values: [Option<u64>; 2],
}

/// The user of the session.
struct Who<'a> {
    account: &'a Account,
    /// Whether the user is in a group. The second argument is the answer if that is not known.
    is_in: &'a dyn Fn(&Wanted, bool) -> bool,
}

/// What the files say about one user.
#[derive(Default)]
pub struct Rules {
    program: String,
    user: String,
    resources: Vec<Resource>,
    logins: Option<(Rank, Count, i64)>,
    priority: Option<i32>,
    sealed: bool,
    root: Option<PathBuf>,
    /// What to take of the login class of FreeBSD.
    class: Option<Depth>,
}

/// Do something in a process of its own, which ends then, and say what came of it.
fn apart(what: impl FnOnce() -> Result<(), String>) -> io::Result<Result<(), String>> {
    let (mut answer, mut end) = io::pipe()?;
    let child = match shell::fork()? {
        shell::Fork::Child => {
            drop(answer);
            let why = what().err();
            let told = why.as_ref().map_or(Ok(()), |why| end.write_all(why.as_bytes()));
            std::process::exit(i32::from(why.is_some() || told.is_err()))
        }
        shell::Fork::Parent(child) => child,
    };
    drop(end);
    let mut why = String::new();
    answer.read_to_string(&mut why)?;
    loop {
        match shell::wait(child, true, false) {
            Ok(Some((_, status))) if status.success() => return Ok(Ok(())),
            Ok(_) => return Ok(Err(why)),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
}

/// Whether there is a process with this number.
fn lives(pid: i32) -> bool {
    let gone = |e: io::Error| e.raw_os_error() == Some(bu_sys::errno::ESRCH);
    !bu_sys::signal::kill(pid, 0).is_err_and(gone)
}

/// The bytes up to the next blank, and what is behind the blanks.
fn word(text: &[u8]) -> (&[u8], &[u8]) {
    let end = text.iter().position(blank).unwrap_or(text.len());
    let (word, rest) = text.split_at(end);
    (word, unblank(rest))
}
fn blank(byte: &u8) -> bool {
    matches!(byte, b' ' | b'\t')
}
fn unblank(text: &[u8]) -> &[u8] {
    &text[text.iter().take_while(|b| blank(b)).count()..]
}

/// The sign and the digits that a number starts with. What follows them does not
/// count, and a number that is too large is the largest one.
fn number(text: &[u8]) -> Option<(bool, u64)> {
    let (negative, digits) = match text.split_first()? {
        (b'-', rest) => (true, rest),
        (b'+', rest) => (false, rest),
        _ => (false, text),
    };
    let end = digits.iter().position(|b| !b.is_ascii_digit()).unwrap_or(digits.len());
    let digits = &digits[..end];
    let add = |sum: u64, digit: &u8| sum.saturating_mul(10).saturating_add(u64::from(digit - b'0'));
    (!digits.is_empty()).then(|| (negative, digits.iter().fold(0, add)))
}
fn unlimited(text: &[u8]) -> bool {
    text.eq_ignore_ascii_case(b"unlimited") || text.eq_ignore_ascii_case(b"infinity")
}
fn amount(text: &[u8]) -> Option<u64> {
    match number(text) {
        Some((true, n)) if n < UNLIMITED => Some(n.wrapping_neg()),
        Some((_, n)) => Some(n),
        None => unlimited(text).then_some(UNLIMITED),
    }
}
fn integer(text: &[u8]) -> Option<i64> {
    let (negative, n) = number(text)?;
    let n = i64::try_from(n).unwrap_or(i64::MAX);
    Some(if negative { -n } else { n })
}

/// The name of each resource, what it is here, and how many of its units one of the
/// file's is.
fn resources() -> impl Iterator<Item = (&'static str, Limit, u64)> {
    let known = [
        ("core", Limit::Core, 1024),
        ("data", Limit::Data, 1024),
        ("fsize", Limit::FileSize, 1024),
        ("nofile", Limit::Files, 1),
        ("stack", Limit::Stack, 1024),
        ("cpu", Limit::Cpu, 60),
        ("nproc", Limit::Processes, 1),
        ("as", Limit::AddressSpace, 1024),
    ];
    #[cfg(not(any(target_os = "linux", target_os = "breenix")))]
    let more = [];
    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    let more = [
        ("memlock", Limit::LockedMemory, 1024),
        ("rss", Limit::Resident, 1024),
        ("locks", Limit::Locks, 1),
        ("sigpending", Limit::Signals, 1),
        ("msgqueue", Limit::Queues, 1),
        ("nice", Limit::Nice, 1),
        ("rtprio", Limit::Realtime, 1),
    ];
    known.into_iter().chain(more)
}
fn resource(item: &[u8]) -> Option<(&'static str, Limit, u64)> {
    resources().find(|(name, ..)| item.eq_ignore_ascii_case(name.as_bytes()))
}
pub fn name(limit: Limit) -> &'static str {
    resources().find(|(_, own, _)| *own == limit).map_or("", |(name, ..)| name)
}

impl Who<'_> {
    /// How a domain names the user, if it does. `unsure` says whether it does where that is not
    /// known.
    fn matches(&self, domain: &[u8], unsure: bool) -> Result<Option<(Rank, Count)>, &'static str> {
        const INVALID: &str = "invalid range of IDs";
        let (kind, name) = match domain.split_first() {
            Some((sign @ (b'@' | b'%'), name)) => (*sign, name),
            _ => (0, domain),
        };
        if let Some(colon) = name.iter().position(|&b| b == b':') {
            let id = |text: &[u8]| {
                let digits = text.strip_prefix(b"-").or(text.strip_prefix(b"+")).unwrap_or(text);
                let good = digits.iter().all(u8::is_ascii_digit);
                // An ID has 32 bits, of a larger number too.
                let id = amount(text).filter(|_| good).map(|id| id as u32);
                if text.is_empty() { Ok(None) } else { id.map(Some).ok_or(INVALID) }
            };
            let (least, most) = (id(&name[..colon])?, id(&name[colon + 1..])?);
            let own = if kind == 0 { self.account.uid } else { self.account.gid };
            let named = match (least, most) {
                (None, None) => return Err(INVALID),
                (Some(_), _) if kind == b'%' => return Err("% takes no range of groups"),
                (None, Some(id)) if kind == 0 => own == id,
                (None, Some(id)) => (self.is_in)(&Wanted::Number(id), unsure),
                (Some(least), most) => own >= least && most.is_none_or(|most| own <= most),
            };
            let found = match kind {
                b'%' => (Rank::Together, Count::Members(Wanted::Number(most.unwrap_or_default()))),
                b'@' => (Rank::Group, Count::Own),
                _ => (Rank::User, Count::Own),
            };
            return Ok(named.then_some(found));
        }
        let wanted = Wanted::Name(name.to_vec());
        Ok(match (kind, name) {
            (0, b"*") => Some((Rank::Everybody, Count::Own)),
            (b'%', b"") => Some((Rank::Total, Count::Users)),
            (b'%', _) => (self.is_in)(&wanted, unsure).then_some((Rank::Together, Count::Members(wanted))),
            (b'@', _) => (self.is_in)(&wanted, unsure).then_some((Rank::Group, Count::Own)),
            _ => (name == self.account.name.as_bytes()).then_some((Rank::User, Count::Own)),
        })
    }
}

impl Rules {
    /// What the files of this system say about an account, before a program changes
    /// the account's groups. Mistakes go to the system's log.
    pub fn read(program: &str, account: &Account) -> Self {
        Self::gather(program, account, None).0
    }
    /// Give this process, which starts a job of an account, what the files say about it. That is
    /// for a system without the rules of pam.d(5), whose pam_limits(8) does it elsewhere.
    pub fn take_for_job(program: &str, name: &[u8], uid: u32, gid: u32) -> Result<(), String> {
        let (name, none) = (String::from_utf8_lossy(name).into_owned(), String::new);
        let account = Account { name, uid, gid, gecos: none(), home: none(), shell: none(), groups: Vec::new() };
        Self::read(program, &account).apply()
    }
    /// The same for who refuses the session if a file cannot be read. With `conf`, that is
    /// the only file, and it has to be there.
    pub fn strict(program: &str, account: &Account, conf: Option<&Path>) -> Result<Self, String> {
        match Self::gather(program, account, conf) {
            (rules, None) => Ok(rules),
            (_, Some(wrong)) => Err(wrong),
        }
    }
    fn gather(program: &str, account: &Account, conf: Option<&Path>) -> (Self, Option<String>) {
        let mut rules = Self {
            program: program.into(),
            user: account.name.clone(),
            ..Self::default()
        };
        // login.conf(5) sets the limits there, and nobody counts logins.
        if cfg!(target_os = "freebsd") {
            let whole = matches!(program, "login" | "sshd");
            rules.class = Some(if whole { Depth::Session } else { Depth::Limits });
        }
        if !cfg!(any(target_os = "linux", target_os = "breenix")) {
            return (rules, None);
        }
        let user = User {
            name: account.name.clone().into(),
            uid: account.uid,
            gid: account.gid,
            gecos: Vec::new(),
            home: Vec::new(),
            shell: Vec::new(),
        };
        let member = Member::new(&user);
        let unknown = RefCell::new(BTreeSet::new());
        let is_in = |group: &Wanted, unsure: bool| {
            member.is_in(group).unwrap_or_else(|why| {
                unknown.borrow_mut().insert(bu_diag::file_error(&why).to_string());
                unsure
            })
        };
        let who = Who { account, is_in: &is_in };
        let mut unread = None;
        let more = match conf {
            Some(conf) => vec![conf.into()],
            None => {
                let mut more = drop_ins(DIRECTORY).unwrap_or_else(|error| {
                    let why = format!("{DIRECTORY}: {}", bu_diag::file_error(&error));
                    rules.log(WRONG, &why);
                    unread = Some(why);
                    Vec::new()
                });
                more.retain(|path| !path.file_name().unwrap_or_default().as_bytes().starts_with(b"."));
                more.insert(0, FILE.into());
                more
            }
        };
        for path in more {
            let text = match fs::read(&path) {
                Ok(text) => text,
                Err(error) => {
                    if error.kind() != io::ErrorKind::NotFound || conf.is_some() {
                        let why = format!("{}: {}", path.display(), bu_diag::file_error(&error));
                        rules.log(WRONG, &why);
                        unread.get_or_insert(why);
                    }
                    continue;
                }
            };
            let mut wrong = Vec::new();
            let goes_on = rules.add(&text, &who, &mut |line, why| wrong.push((line, why)));
            for (line, why) in wrong {
                rules.log(WRONG, &format!("{}: line {line}: {why}", path.display()));
            }
            if !goes_on {
                break;
            }
        }
        for why in unknown.take() {
            rules.log(WRONG, &format!("cannot look up the groups of {}: {why}", account.name));
        }
        if account.uid == 0 {
            rules.logins = None;
        }
        (rules, unread)
    }

    /// Take in the lines of a file. The answer is whether anything after them can still
    /// count, which a line of a domain and a dash alone ends.
    fn add(&mut self, text: &[u8], who: &Who, wrong: &mut dyn FnMut(usize, String)) -> bool {
        for (at, line) in text.split(|&b| b == b'\n').enumerate() {
            let line = unblank(line.split(|&b| b == b'#').next().unwrap_or_default());
            if line.is_empty() {
                continue;
            }
            let (domain, rest) = word(line);
            let (kind, rest) = word(rest);
            let (item, value) = word(rest);
            let end = value.iter().rposition(|b| !blank(b)).map_or(0, |last| last + 1);
            let value = &value[..end];
            let alone = kind == b"-" && item.is_empty();
            if value.is_empty() && !alone {
                wrong(at + 1, "expected a domain, a type, an item, and a value".into());
                continue;
            }
            // A limit holds for who may be in the group too, and a line that lifts them all does not.
            let (rank, count) = match who.matches(domain, !alone) {
                Ok(Some(found)) => found,
                Ok(None) => continue,
                Err(why) => {
                    wrong(at + 1, format!("{why}: {}", domain.escape_ascii()));
                    continue;
                }
            };
            if alone {
                if rank >= Rank::Group {
                    let (program, user) = (std::mem::take(&mut self.program), std::mem::take(&mut self.user));
                    *self = Self { program, user, ..Self::default() };
                    return false;
                }
                continue;
            }
            // Only its name, or a range of IDs, means root.
            if who.account.uid == 0 && rank != Rank::User && !domain.contains(&b':') {
                continue;
            }
            if let Err(why) = self.entry((rank, count), kind, item, value) {
                wrong(at + 1, why);
            }
        }
        true
    }

    fn entry(
        &mut self,
        (rank, count): (Rank, Count),
        kind: &[u8],
        item: &[u8],
        value: &[u8],
    ) -> Result<(), String> {
        let sides: &[usize] = match kind {
            b"-" => &[0, 1],
            _ if kind.eq_ignore_ascii_case(b"soft") => &[0],
            _ if kind.eq_ignore_ascii_case(b"hard") => &[1],
            _ => return Err(format!("unknown type {}", kind.escape_ascii())),
        };
        let bad = || format!("wrong value for {}: {}", item.escape_ascii(), value.escape_ascii());
        let shared = matches!(rank, Rank::Total | Rank::Together);
        let is = |name: &str| item.eq_ignore_ascii_case(name.as_bytes());
        if is("maxlogins") || is("maxsyslogins") {
            let most = if unlimited(value) { -1 } else { integer(value).ok_or_else(bad)? };
            let count = if is("maxlogins") { count } else { Count::All };
            let stronger = self.logins.as_ref().is_some_and(|(old, ..)| *old > rank);
            if !stronger && !(shared && count == Count::All) {
                self.logins = Some((rank, count, most));
            }
            return Ok(());
        }
        // The last entry for each of these three counts, however close it is.
        if is("priority") {
            let nice = integer(value).ok_or_else(bad)?.clamp(-20, 19) as i32;
            if !shared {
                self.priority = Some(nice);
            }
            return Ok(());
        }
        if is("nonewprivs") {
            let on = integer(value).filter(|n| (0..=1).contains(n)).ok_or_else(bad)? == 1;
            if !shared {
                self.sealed = on;
            }
            return Ok(());
        }
        if is("chroot") {
            if !shared {
                self.root = Some(OsStr::from_bytes(value).into());
            }
            return Ok(());
        }
        let (name, limit, unit) =
            resource(item).ok_or_else(|| format!("unknown item {}", item.escape_ascii()))?;
        let value = if name == "nice" {
            // getrlimit(2): the limit is 20 less the nice value.
            (20 - integer(value).ok_or_else(bad)?.clamp(-20, 19)) as u64
        } else {
            match amount(value).ok_or_else(bad)? {
                large if large >= UNLIMITED / unit => UNLIMITED,
                small => small * unit,
            }
        };
        if shared {
            return Ok(());
        }
        let at = self.resources.iter().position(|known| known.item == name);
        let at = at.unwrap_or_else(|| {
            let (ranks, values) = Default::default();
            self.resources.push(Resource { item: name, limit, ranks, values });
            self.resources.len() - 1
        });
        let own = &mut self.resources[at];
        for &side in sides {
            // As in the original, an entry for both loses both when it loses the soft one.
            if own.ranks[side] > rank {
                break;
            }
            (own.ranks[side], own.values[side]) = (rank, Some(value));
        }
        Ok(())
    }

    fn log(&self, priority: u8, text: &str) {
        // As with syslog(3), nobody hears of a syslogd that is not there.
        let _ = bu_syslog::local(priority, self.program.as_bytes(), text.as_bytes());
    }

    /// Whether the user may have one more session. The answer has the line for a user
    /// who may not, which the system's log has too.
    pub fn admit(&self) -> Result<(), String> {
        let Some((_, count, most)) = self.logins.as_ref().filter(|(.., most)| *most >= 0) else {
            return Ok(());
        };
        // Records that nobody can read must not lock everyone out.
        let there = bu_utmp::logins().map_err(|error| {
            let why = bu_diag::file_error(&error);
            self.log(WRONG, &format!("cannot count the logins of {}: {why}", self.user));
        });
        // One user can have many sessions, and is looked up once.
        let members = RefCell::new(BTreeMap::new());
        let member = |name: &[u8], group: &Wanted| {
            let is_in = || find_user(name).and_then(|user| user.map_or(Ok(false), |user| Member::new(&user).is_in(group)));
            *members.borrow_mut().entry(name.to_vec()).or_insert_with(|| is_in().unwrap_or(true))
        };
        let counted = |record: &bu_utmp::Record, registered: bool| {
            (registered || lives(record.pid))
                && match count {
                    Count::Own => record.user == self.user.as_bytes(),
                    Count::Members(group) => member(&record.user, group),
                    Count::Users | Count::All => true,
                }
        };
        let found = there.map_or(0, |there| {
            // Our login and sshd register nothing with logind, and are in utmp(5) alone.
            let written = Some(OsStr::new(bu_utmp::LIVE)).filter(|_| there.registered);
            let written = written.and_then(|file| bu_utmp::listing(Some(file)).ok()).unwrap_or_default();
            let known = |own: &bu_utmp::Record| {
                there.records.iter().any(|r| r.user == own.user && (r.pid == own.pid || !r.line.is_empty() && r.line == own.line))
            };
            let others = written.iter().filter(|own| own.active() && !known(own) && counted(own, false));
            let others = others.count();
            others + match count {
                // logind's, with those of login screens and service managers.
                Count::All if there.registered || there.sessions > there.records.len() => there.sessions,
                _ => there.records.iter().filter(|record| counted(record, there.registered)).count(),
            }
        });
        let found = i64::try_from(found).unwrap_or(i64::MAX);
        // limits.conf(5): maxsyslogins is the first number that is still good.
        let full = if *count == Count::All { found > *most } else { found >= *most };
        if *most > 0 && !full {
            return Ok(());
        }
        self.log(REFUSED, &format!("too many logins (at most {most}) for {}", self.user));
        Err(format!("There were too many logins for '{}'.", self.user))
    }

    /// Another root directory for the session.
    pub fn root(&self) -> Option<&Path> {
        self.root.as_deref()
    }

    /// Set the limits for this process and what it starts, and enter the root directory.
    /// That takes root's rights. A limit that the system does not take goes to its log, and
    /// the session starts without it, as in the original. The rest is an error.
    pub fn apply(&self) -> Result<(), String> {
        self.set_limits(|_| true);
        self.begin()
    }

    /// Set those of the limits that `wanted` picks.
    pub fn set_limits(&self, wanted: impl Fn(Limit) -> bool) {
        for Resource { item, limit, values, .. } in self.resources.iter().filter(|own| wanted(own.limit)) {
            let [soft, hard] = values.map(|value| {
                // No process can have more files than the system lets one have.
                let most = || fs::read_to_string(MOST_FILES).ok()?.trim().parse().ok();
                let files = *item == "nofile" && value == Some(UNLIMITED);
                files.then(most).flatten().or(value)
            });
            let set = shell::limit(*limit).and_then(|now| {
                let [now_soft, now_hard] = now.map(|value| value.unwrap_or(UNLIMITED));
                let hard = hard.unwrap_or(now_hard);
                let soft = soft.unwrap_or(now_soft).min(hard);
                shell::set_limit(*limit, [soft, hard].map(|value| (value != UNLIMITED).then_some(value)))
            });
            if let Err(error) = set {
                let why = bu_diag::file_error(&error);
                self.log(WRONG, &format!("{FILE}: cannot set {item} for {}: {why}", self.user));
            }
        }
    }

    /// Find out whether the session can start, before the records say that it did. `further`
    /// enters one more root directory from there. This process then leaves both again.
    pub fn rehearse(&self, further: Option<&dyn Fn() -> Result<(), String>>) -> Result<(), String> {
        if self.root.is_none() && further.is_none() {
            return self.start();
        }
        let said = |error: io::Error| format!("/: {}", bu_diag::file_error(&error));
        if cfg!(target_os = "freebsd") {
            // chroot(2) there lets nobody out again, so another process goes in.
            self.start()?;
            return apart(|| further.map_or(Ok(()), |enter| enter())).unwrap_or_else(|error| Err(said(error)));
        }
        let outside = fs::File::open("/").map_err(said)?;
        let begun = self.start().and_then(|()| further.map_or(Ok(()), |enter| enter()));
        let back = bu_sys::change_directory(outside.as_fd()).and_then(|()| process::chroot(c"."));
        // Whoever has no right to go back had none to leave.
        begun.and(back.map_err(said))
    }

    /// Set what a session cannot start without: its login class, its priority, nonewprivs,
    /// and its root directory.
    pub fn begin(&self) -> Result<(), String> {
        if let Some(depth) = self.class {
            // The name of the user is that of a whole session, so only its leader sets it.
            let leads = shell::session_of(0).is_ok_and(|id| id as u32 == std::process::id());
            let depth = if leads { depth } else { Depth::Limits };
            class::enter(&self.user, depth).map_err(|error| {
                let why = bu_diag::file_error(&error);
                let why = format!("/etc/login.conf: cannot set the class of {}: {why}", self.user);
                self.log(WRONG, &why);
                why
            })?;
        }
        self.start()
    }
    fn start(&self) -> Result<(), String> {
        let failed = |what: &str, error: &io::Error| {
            let why = format!("{FILE}: cannot {what} for {}: {}", self.user, bu_diag::file_error(error));
            self.log(WRONG, &why);
            why
        };
        if let Some(nice) = self.priority {
            process::setpriority(process::Scope::Process, 0, nice).map_err(|e| failed("set priority", &e))?;
        }
        if self.sealed {
            bu_sys::privilege::set_no_new_privs().map_err(|e| failed("set nonewprivs", &e))?;
        }
        if let Some(root) = &self.root {
            let enter = || {
                // The caller's directory must not choose it.
                if !root.is_absolute() {
                    return Err(io::ErrorKind::InvalidInput.into());
                }
                process::chroot(&CString::new(root.as_os_str().as_bytes())?)?;
                std::env::set_current_dir("/")
            };
            enter().map_err(|e| failed("chroot", &e))?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What the lines, with `;` between them, say about a user in the groups dev and ops, or
    /// about root.
    fn rules(uid: u32, text: &str) -> (Rules, usize) {
        let (name, gid) = if uid == 0 { ("root", 0) } else { ("alice", uid) };
        let account = Account {
            name: name.into(),
            uid,
            gid,
            gecos: String::new(),
            home: "/".into(),
            shell: "/bin/sh".into(),
            groups: vec![gid, 2001, 2002],
        };
        let is_in = |group: &Wanted, unsure: bool| match group {
            Wanted::Name(name) if name == b"away" => unsure,
            Wanted::Name(name) => [&b"dev"[..], b"ops"].contains(&&name[..]),
            Wanted::Number(gid) => account.groups.contains(gid),
            Wanted::Found(_) => false,
        };
        let mut rules = Rules::default();
        let mut wrong = 0;
        let who = Who { account: &account, is_in: &is_in };
        rules.add(text.replace(';', "\n").as_bytes(), &who, &mut |_, _| wrong += 1);
        (rules, wrong)
    }

    /// Each expected value is what Debian 13's su sets for the same lines.
    #[test]
    fn the_closest_entry_counts_and_then_the_last() {
        let two = |soft, hard| [Some(soft), Some(hard)];
        for (lines, expected) in [
            ("alice - nofile 1;* - nofile 2;@dev - nofile 3", two(1, 1)),
            ("@dev - nofile 1;@ops - nofile 2;@other - nofile 3;* - nofile 4", two(2, 2)),
            ("alice - nofile 1;1001: - nofile 2;:1002 - nofile 3", two(2, 2)),
            ("@:2002 - nofile 1;@2000:2003 - nofile 2;@1001: - nofile 3", two(3, 3)),
            // The two sides are apart, but an entry for both that loses the soft one is lost.
            ("alice soft nofile 1;* - nofile 2", [Some(1), None]),
            ("alice hard nofile 1;* - nofile 2", two(2, 1)),
            ("ALICE - nofile 1;* SOFT NoFile 0x10 # - 7", [Some(0), None]),
            ("alice - nofile 5;@dev -;", [None; 2]),
            // A group of a source that is down: its limit holds, and its line without one lifts none.
            ("* - nofile 1;@away - nofile 2;@away -", two(2, 2)),
            ("* - nofile 1;* -;% -", two(1, 1)),
            ("* - nofile -1", two(UNLIMITED, UNLIMITED)),
        ] {
            let (rules, wrong) = rules(1001, lines);
            let own = rules.resources.iter().find(|own| own.item == "nofile");
            assert_eq!((own.map_or([None; 2], |own| own.values), wrong), (expected, 0), "{lines}");
        }
        for wrong in ["alice nofile 1", "alice - nofile", "alice both nofile 1", "alice - no 1",
            "alice - nofile x1", "1001:x - nofile 1", ": - nofile 1", "%1: - nofile 1",
            "alice - nofile unlimited x", "alice - priority unlimited", "alice - nonewprivs 2"]
        {
            let (rules, count) = rules(1001, wrong);
            assert!(rules.resources.is_empty() && count == 1, "{wrong}");
        }
    }

    #[test]
    fn units_of_the_items_and_the_entries_for_root() {
        let lines = "* - data 3;@dev - cpu 2;% - nproc 4;root - nofile 5;0:1001 - nproc 6;* - priority 30";
        let shown = |uid| {
            let own = rules(uid, lines).0;
            let mut all: Vec<_> = own.resources.iter().map(|r| (r.item, r.values[0])).collect();
            all.sort_unstable();
            (all, own.priority)
        };
        let alice = vec![("cpu", Some(120)), ("data", Some(3072)), ("nproc", Some(6))];
        assert_eq!(shown(1001), (alice, Some(19)));
        assert_eq!(shown(0), (vec![("nofile", Some(5)), ("nproc", Some(6))], None));
    }

    #[test]
    fn a_closer_limit_for_logins_counts() {
        for (lines, expected) in [
            ("* - maxlogins 1;% - maxlogins 2", Some((Count::Users, 2))),
            ("@dev - maxlogins 1;%ops - maxlogins 2", Some((Count::Own, 1))),
            ("%ops - maxlogins 1;% - maxlogins 2", Some((Count::Members(Wanted::Name(b"ops".to_vec())), 1))),
            ("* - maxlogins 1;* - maxsyslogins 2", Some((Count::All, 2))),
            ("* - maxlogins 1;% - maxsyslogins 2", Some((Count::Own, 1))),
        ] {
            let logins = rules(1001, lines).0.logins.map(|(_, count, most)| (count, most));
            assert_eq!(logins, expected, "{lines}");
        }
        assert!(rules(1001, "alice - maxlogins 0").0.admit().is_err());
        assert!(rules(1001, "alice - maxlogins -1").0.admit().is_ok());
    }
}
