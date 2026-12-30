//! Failed attempts, which lock an account for a while: pam_faillock(8). The command
//! faillock(8) shows them and takes them away.
//!
//! A user's file has a record of 64 bytes for each attempt, as Debian 13's module writes it:
//! 52 bytes for where it came from, two that are zero, two with the kind, and the time in
//! eight. The numbers have the byte order of the machine.
use super::{account as account_of, *};
use crate::engine::{INFO, NOTICE};
use bu_sys::process::flock;
use std::{
    ffi::OsStr,
    fs::{self, File},
    io::{Read, Seek, SeekFrom, Write},
    os::{
        fd::AsFd,
        unix::{ffi::OsStrExt, fs::DirBuilderExt},
    },
    path::PathBuf,
    time::Duration,
};

const RECORD: usize = 64;
const SOURCE: usize = 52;
/// The kinds: the record counts, and the source is a host or a terminal, and not a service.
const VALID: u16 = 1;
const HOST: u16 = 2;
const TERMINAL: u16 = 4;
/// The most records that a file of the size limit has.
const MOST: u64 = 16_384;

/// `key = value` lines and words alone. Nothing if the file is not there.
pub(super) fn settings(path: &str) -> io::Result<Option<Vec<(String, String)>>> {
    let Some(text) = text(path)? else {
        return Ok(None);
    };
    let text = String::from_utf8_lossy(&text).into_owned();
    let lines = text.lines().map(|line| line.split('#').next().unwrap_or_default().trim());
    Ok(Some(lines.filter(|line| !line.is_empty()).map(|line| match line.split_once('=') {
        Some((key, value)) => (key.trim().to_owned(), value.trim().to_owned()),
        None => (line.to_owned(), String::new()),
    }).collect()))
}

/// How many failures lock an account, and for how long. faillock.conf(5) has the words.
#[derive(Clone, Debug)]
pub struct Settings {
    pub folder: PathBuf,
    /// 0 locks nobody.
    deny: u64,
    interval: u64,
    /// Nothing for a lock that only root takes away.
    unlock: Option<u64>,
    root_unlock: Option<Option<u64>>,
    even_root: bool,
    admins: Option<String>,
    silent: bool,
    delay: bool,
    logs: bool,
    audit: bool,
    local_only: bool,
}
impl Default for Settings {
    fn default() -> Self {
        Self {
            folder: "/var/run/faillock".into(),
            deny: 3,
            interval: 900,
            unlock: Some(600),
            root_unlock: None,
            even_root: false,
            admins: None,
            silent: false,
            delay: true,
            logs: true,
            audit: false,
            local_only: false,
        }
    }
}
impl Settings {
    /// Where the settings are, unless somebody names another file.
    pub const FILE: &str = "/etc/security/faillock.conf";
    /// Those of a file. The usual one can be missing.
    pub fn read(path: Option<&str>, wrong: &mut dyn FnMut(String)) -> io::Result<Self> {
        let mut own = Self::default();
        let found = match settings(path.unwrap_or(Self::FILE))? {
            None if path.is_some() => return Err(io::ErrorKind::NotFound.into()),
            found => found.unwrap_or_default(),
        };
        for (key, value) in found {
            if !own.set(&key, &value) {
                wrong(format!("{}: {} is wrong", path.unwrap_or(Self::FILE), key.escape_debug()));
            }
        }
        Ok(own)
    }
    /// Take in a word. The answer is whether it is one.
    fn set(&mut self, key: &str, value: &str) -> bool {
        // A longer time than an unsigned number of 32 bits has is a mistake of an entry.
        let number = || value.parse::<u32>().ok().map(u64::from);
        let time = || match value {
            "never" | "0" => Some(None),
            _ => number().map(Some),
        };
        match key {
            "dir" if value.starts_with('/') => self.folder = value.into(),
            "deny" => match number() {
                Some(deny) => self.deny = deny,
                None => return false,
            },
            "fail_interval" => match number() {
                Some(time) => self.interval = time,
                None => return false,
            },
            "unlock_time" => match time() {
                Some(time) => self.unlock = time,
                None => return false,
            },
            // faillock.conf(5): it implies even_deny_root.
            "root_unlock_time" => match time() {
                Some(time) => (self.root_unlock, self.even_root) = (Some(time), true),
                None => return false,
            },
            "admin_group" if !value.is_empty() => self.admins = Some(value.into()),
            "even_deny_root" => self.even_root = true,
            "silent" => self.silent = true,
            "nodelay" => self.delay = false,
            "no_log_info" => self.logs = false,
            "audit" => self.audit = true,
            "local_users_only" => self.local_only = true,
            _ => return false,
        }
        true
    }
    /// Whether the account counts as root. That keeps it open, so it has to be known.
    fn is_admin(&self, call: &Call, user: &User) -> bool {
        let named = |group: &String| member(call, user, &Wanted::Name(group.as_bytes().to_vec())) == Some(true);
        user.uid == 0 || self.admins.as_ref().is_some_and(named)
    }
    fn is_local(&self, user: &User) -> bool {
        let own = |line: &[u8]| line.strip_prefix(&user.name[..]).is_some_and(|rest| rest.first() == Some(&b':'));
        !self.local_only || text("/etc/passwd").ok().flatten().is_some_and(|text| text.split(|&b| b == b'\n').any(own))
    }
}

/// A failed attempt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Attempt {
    pub source: Vec<u8>,
    pub kind: u16,
    pub time: u64,
}
impl Attempt {
    pub fn is_valid(&self) -> bool {
        self.kind & VALID != 0
    }
    /// The short name of the kind of source.
    pub fn origin(&self) -> &'static str {
        match self.kind {
            kind if kind & HOST != 0 => "RHOST",
            kind if kind & TERMINAL != 0 => "TTY",
            _ => "SVC",
        }
    }
    fn decode(bytes: &[u8]) -> Self {
        let source = &bytes[..SOURCE];
        let end = source.iter().position(|&b| b == 0).unwrap_or(SOURCE);
        let mut time = [0; 8];
        time.copy_from_slice(&bytes[SOURCE + 4..RECORD]);
        Self {
            source: source[..end].to_vec(),
            kind: u16::from_ne_bytes([bytes[SOURCE + 2], bytes[SOURCE + 3]]),
            time: u64::from_ne_bytes(time),
        }
    }
    fn encode(&self) -> [u8; RECORD] {
        let mut bytes = [0; RECORD];
        let length = self.source.len().min(SOURCE);
        bytes[..length].copy_from_slice(&self.source[..length]);
        bytes[SOURCE + 2..SOURCE + 4].copy_from_slice(&self.kind.to_ne_bytes());
        bytes[SOURCE + 4..].copy_from_slice(&self.time.to_ne_bytes());
        bytes
    }
}

/// The file with the failures of a user, locked as long as this is here.
pub struct Tally {
    file: File,
    pub attempts: Vec<Attempt>,
}
impl Tally {
    /// The file of a user, or nothing if there is none. Whoever writes makes one.
    pub fn open(folder: &Path, user: &User, write: bool) -> io::Result<Option<Self>> {
        if user.name.is_empty() || user.name.starts_with(b".") || user.name.contains(&b'/') {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let path = folder.join(OsStr::from_bytes(&user.name));
        let mut options = fs::OpenOptions::new();
        options.read(true).write(write).mode(0o660).custom_flags(rules::NONBLOCK | rules::NOFOLLOW);
        let file = match options.open(&path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound && !write => return Ok(None),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                let file = options.create_new(true).open(&path)?;
                file.set_permissions(std::os::unix::fs::PermissionsExt::from_mode(0o660))?;
                std::os::unix::fs::fchown(&file, Some(user.uid), None)?;
                file
            }
            file => file?,
        };
        let about = file.metadata()?;
        if !about.is_file() || about.nlink() != 1 {
            return Err(io::Error::other("not a regular file of its own"));
        }
        // LOCK_EX, and LOCK_SH for who only looks.
        flock(file.as_fd(), if write { 2 } else { 1 })?;
        let mut bytes = Vec::new();
        (&file).take(MOST * RECORD as u64).read_to_end(&mut bytes)?;
        let attempts = bytes.chunks_exact(RECORD).map(Attempt::decode).collect();
        Ok(Some(Self { file, attempts }))
    }
    pub fn clear(&mut self) -> io::Result<()> {
        self.file.set_len(0)?;
        self.attempts.clear();
        Ok(())
    }
    fn add(&mut self, attempt: Attempt) -> io::Result<()> {
        // A record that was cut short gives way to the new one.
        self.file.seek(SeekFrom::Start((self.attempts.len() * RECORD) as u64))?;
        self.file.write_all(&attempt.encode())?;
        self.attempts.push(attempt);
        Ok(())
    }
}

/// Where an account stands.
struct Standing {
    failures: u64,
    /// Seconds until the end of the lock, or nothing if it has none.
    locked: Option<Option<u64>>,
    /// The lock is over, and with it what led to it.
    is_over: bool,
}
fn standing(own: &Settings, is_admin: bool, attempts: &[Attempt], now: u64) -> Standing {
    let valid = || attempts.iter().filter(|one| one.is_valid());
    let last = valid().map(|one| one.time).max().unwrap_or(0);
    let failures = valid().filter(|one| last - one.time < own.interval).count() as u64;
    let mut found = Standing { failures, locked: None, is_over: false };
    if own.deny == 0 || failures < own.deny || is_admin && !own.even_root {
        return found;
    }
    let time = if is_admin { own.root_unlock.unwrap_or(own.unlock) } else { own.unlock };
    match time {
        None => found.locked = Some(None),
        // A clock that went back must not lock for longer than the time.
        Some(time) => match last.saturating_add(time).checked_sub(now).filter(|left| *left > 0) {
            Some(left) => found.locked = Some(Some(left.min(time))),
            None => found.is_over = true,
        },
    }
    found
}

fn configured(call: &Call) -> Result<Settings, Code> {
    let conf = call.value("conf=").map(|file| String::from_utf8_lossy(file).into_owned());
    let read = Settings::read(conf.as_deref(), &mut |wrong| call.log(ERROR, &wrong));
    let mut own = read.map_err(|error| {
        call.log(ERROR, &why(conf.as_deref().unwrap_or(Settings::FILE), &error));
        Code::ServiceErr
    })?;
    for arg in call.args {
        let arg = String::from_utf8_lossy(arg);
        let (key, value) = arg.split_once('=').unwrap_or((&arg, ""));
        if !matches!(key, "preauth" | "authfail" | "authsucc" | "conf" | "debug") && !own.set(key, value) {
            call.log(ERROR, &format!("Unknown option: {}", arg.escape_debug()));
        }
    }
    Ok(own)
}

pub fn authenticate(call: &mut Call) -> Code {
    let own = match configured(call) {
        Ok(own) => own,
        Err(code) => return code,
    };
    if own.delay {
        call.pam.delay(Duration::from_secs(2));
    }
    let name = match call.user() {
        Ok(name) => name,
        Err(code) => return code,
    };
    let Some(user) = account_of(call, &name) else {
        if own.audit {
            call.log(NOTICE, &format!("User unknown: {}", name.escape_ascii()));
        }
        return Code::Ignore;
    };
    if !own.is_local(&user) {
        return Code::Success;
    }
    let place = call.args.iter().rev().find(|arg| matches!(&arg[..], b"preauth" | b"authfail" | b"authsucc"));
    let place = place.map_or(&b"preauth"[..], |place| place);
    let failed = |call: &Call, error: &io::Error| {
        call.log(ERROR, &format!("Error opening the tally file for {}: {}", name.escape_ascii(), bu_diag::file_error(error)));
        // Without the record of the failures nobody knows whether the account is locked.
        Code::AuthErr
    };
    if place == b"authfail" && !own.folder.exists() {
        let made = fs::DirBuilder::new().mode(0o755).create(&own.folder);
        if let Err(error) = made.or_else(|error| if own.folder.is_dir() { Ok(()) } else { Err(error) }) {
            return failed(call, &error);
        }
    }
    let mut tally = match Tally::open(&own.folder, &user, place == b"authfail") {
        Ok(tally) => tally,
        Err(error) => return failed(call, &error),
    };
    if tally.is_some() && place == b"authsucc" && has_shown(&*call.pam, &name) {
        // What cannot be written cannot be cleared at the end. The first lock has to go.
        drop(tally.take());
        match Tally::open(&own.folder, &user, true) {
            Ok(found) => tally = found,
            Err(error) => return failed(call, &error),
        }
    }
    let now = bu_utmp::now() as u64;
    let none = Vec::new();
    let is_admin = own.is_admin(call, &user);
    let found = standing(&own, is_admin, tally.as_ref().map_or(&none, |tally| &tally.attempts), now);
    if place == b"authfail" {
        if let (Some(tally), None) = (&mut tally, found.locked) {
            let (source, kind) = match (call.item(Item::RemoteHost), call.item(Item::Terminal)) {
                (Some(host), _) if !host.is_empty() => (host.to_vec(), HOST),
                (_, Some(_)) if !terminal(call).is_empty() => (terminal(call).to_vec(), TERMINAL),
                _ => (call.pam.service().into(), 0),
            };
            let cleared = if found.is_over { tally.clear() } else { Ok(()) };
            let added = cleared.and_then(|()| tally.add(Attempt { source, kind: kind | VALID, time: now }));
            if let Err(error) = added {
                return failed(call, &error);
            }
            let after = standing(&own, is_admin, &tally.attempts, now);
            if after.locked.is_some() && own.logs {
                call.log(INFO, &format!("Consecutive login failures for user {} account temporarily locked", name.escape_ascii()));
            }
        }
        return Code::AuthErr;
    }
    if let Some(left) = found.locked {
        if place == b"preauth" && !own.silent {
            call.say(format!("The account is locked due to {} failed logins.", found.failures).as_bytes());
            if let Some(left) = left {
                let minutes = left.div_ceil(60);
                let word = if minutes == 1 { "minute" } else { "minutes" };
                call.say(format!("({minutes} {word} left to unlock)").as_bytes());
            }
        }
        return Code::AuthErr;
    }
    if place == b"authsucc" {
        // The rules after this one can still say no.
        let mut asked = call.pam.take_kept::<Asked>(ASKED).unwrap_or_default();
        asked.0.push((own.folder, user));
        call.pam.keep(ASKED, asked);
    }
    Code::Success
}

/// The failures that authsucc asks to have forgotten.
#[derive(Default)]
struct Asked(Vec<(PathBuf, User)>);
const ASKED: &str = "failures to forget";
/// The end of an authentication. Failures are forgotten only here, and as a rule of the type
/// account after it: only if the whole of it ended in success, and the password of the same user was
/// found right in it. Else a module that says yes to everybody would take away what a wrong password
/// has just left.
pub(crate) fn settle(pam: &mut Handle, is_success: bool) {
    let asked = pam.take_kept::<Asked>(ASKED).unwrap_or_default();
    if !is_success {
        pam.drop_kept(SHOWN);
    }
    for (folder, user) in asked.0 {
        if let Err(error) = forget(pam, &folder, &user) {
            // They stay, and count.
            pam.log(ERROR, &format!("pam_faillock: {}", why(&folder.to_string_lossy(), &error)));
        }
    }
}
/// Forget the failures of a user whose password was right. Only what is there is worth the right
/// to write.
fn forget(pam: &Handle, folder: &Path, user: &User) -> io::Result<()> {
    if !has_shown(pam, &user.name) || Tally::open(folder, user, false)?.is_none_or(|tally| tally.attempts.is_empty()) {
        return Ok(());
    }
    Tally::open(folder, user, true)?.map_or(Ok(()), |mut tally| tally.clear())
}

/// Earlier failures do not count any more for who has just shown their secret. The account rules
/// are asked for others too: for a command of sudo without a password, for a su by root, and
/// for a job of cron. If those took the failures away, nobody who guesses would ever be locked
/// out between them.
pub fn account(call: &mut Call) -> Code {
    let own = match configured(call) {
        Ok(own) => own,
        Err(code) => return code,
    };
    let user = match user(call) {
        Ok(user) => user,
        Err(Code::UserUnknown) => return Code::Ignore,
        Err(code) => return code,
    };
    if !own.is_local(&user) {
        return Code::Success;
    }
    match forget(&*call.pam, &own.folder, &user) {
        Ok(()) => Code::Success,
        Err(error) => {
            call.log(ERROR, &why(&own.folder.to_string_lossy(), &error));
            Code::AuthErr
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(times: &[u64]) -> Vec<Attempt> {
        times.iter().map(|&time| Attempt { source: b"far".to_vec(), kind: VALID | HOST, time }).collect()
    }

    #[test]
    fn a_record_is_64_bytes() {
        let one = Attempt { source: vec![b'h'; 60], kind: VALID | HOST, time: 7 };
        let bytes = one.encode();
        assert_eq!((bytes[51], bytes[52..56].to_vec()), (b'h', [0, 0].into_iter().chain(3u16.to_ne_bytes()).collect()));
        assert_eq!(Attempt::decode(&bytes), Attempt { source: vec![b'h'; 52], ..one });
    }

    #[test]
    fn a_lock_comes_and_goes() {
        let own = Settings::default();
        let is_locked = |own: &Settings, uid, times: &[u64], now| standing(own, uid == 0, &at(times), now).locked;
        assert_eq!(is_locked(&own, 1000, &[100, 200], 200), None);
        assert_eq!(is_locked(&own, 1000, &[100, 200, 300], 310), Some(Some(590)));
        assert_eq!(is_locked(&own, 1000, &[100, 200, 300], 900), None);
        assert_eq!(is_locked(&own, 1000, &[100, 1100, 1200], 1200), None, "the first is too old");
        assert_eq!(is_locked(&own, 0, &[100, 200, 300], 310), None, "root");
        assert_eq!(is_locked(&own, 1000, &[100, 200, 300], 0), Some(Some(600)), "the clock went back");
        let mut root = own.clone();
        assert!(root.set("root_unlock_time", "50"));
        assert_eq!(is_locked(&root, 0, &[100, 200, 300], 310), Some(Some(40)));
        let mut never = own;
        assert!(never.set("unlock_time", "0") && never.set("even_deny_root", "") && !never.set("deny", "x"));
        assert_eq!(is_locked(&never, 0, &[1, 2, 3], u64::MAX), Some(None));
    }
}
