//! The settings of adduser.conf(5) and deluser.conf(5), the pools of IDs that they
//! name, and the messages of adduser(8), whose levels they choose.
use super::*;
use bu_pcre::Regex;
use std::collections::{BTreeMap, BTreeSet};
use std::ops::RangeInclusive;

/// The statuses of adduser(8) for a configuration that does not fit together, and
/// for one that cannot be read.
pub(super) const DISAGREE: u8 = 52;
const UNREADABLE: u8 = 72;
const POOL_UNREADABLE: u8 = 73;
const BAD_POOL: u8 = 74;
const NO_PROGRAM: u8 = 81;
const HOOK_FAILED: u8 = 82;
const HOOK_KILLED: u8 = 83;
/// Where a program is looked for, whatever the caller's PATH is.
const DIRECTORIES: [&str; 4] = ["/bin", "/usr/bin", "/sbin", "/usr/sbin"];

const SHELL: &str = if cfg!(target_os = "breenix") { "/bin/bsh" } else { "/bin/bash" };
/// Every setting, with its value where no file has it.
const SETTINGS: [(&str, &str); 39] = [
    ("ADD_EXTRA_GROUPS", "0"),
    ("BACKUP", "0"),
    ("BACKUP_SUFFIX", ".gz"),
    ("BACKUP_TO", "."),
    ("DHOME", "/home"),
    ("DIR_MODE", "0700"),
    ("DSHELL", SHELL),
    ("EXCLUDE_FSTYPES", "(proc|sysfs|usbfs|devtmpfs|devpts|afs)"),
    ("EXTRA_GROUPS", "users"),
    ("FIRST_GID", "1000"),
    ("FIRST_SYSTEM_GID", "100"),
    ("FIRST_SYSTEM_UID", "100"),
    ("FIRST_UID", "1000"),
    ("GID_POOL", ""),
    ("GROUPHOMES", "no"),
    ("LAST_GID", "59999"),
    ("LAST_SYSTEM_GID", "999"),
    ("LAST_SYSTEM_UID", "999"),
    ("LAST_UID", "59999"),
    ("LETTERHOMES", "no"),
    ("LOGMSGLEVEL", "info"),
    ("NAME_REGEX", r"^[a-zA-Z][a-zA-Z0-9_-]*\$?$"),
    (
        "NO_DEL_PATHS",
        "^/bin$ ^/boot$ ^/dev$ ^/etc$ ^/lib ^/media$ ^/mnt$ ^/opt$ ^/proc$ ^/root$ ^/run$ \
         ^/sbin$ ^/srv$ ^/sys$ ^/tmp$ ^/usr$ ^/var$",
    ),
    ("ONLY_IF_EMPTY", "0"),
    ("QUOTAUSER", ""),
    ("REMOVE_ALL_FILES", "0"),
    ("REMOVE_HOME", "0"),
    ("RESERVE_GID_POOL", "yes"),
    ("RESERVE_UID_POOL", "yes"),
    ("SETGID_HOME", "no"),
    ("SKEL", "/etc/skel"),
    ("SKEL_IGNORE_REGEX", r"(.(dpkg|ucf)-(old|new|dist)$)"),
    ("STDERRMSGLEVEL", "warn"),
    ("STDOUTMSGLEVEL", "warn"),
    ("SYS_DIR_MODE", "0755"),
    ("SYS_NAME_REGEX", r"^[a-zA-Z_][a-zA-Z0-9_-]*\$?$"),
    ("UID_POOL", ""),
    ("USERGROUPS", "yes"),
    ("USERS_GID", ""),
];
/// It has a value without a file too, but only if the files say nothing of USERS_GID.
const USERS_GROUP: &str = "USERS_GROUP";

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Level {
    Trace,
    Debug,
    Info,
    Warn,
    Err,
    Fatal,
}
impl Level {
    fn named(name: &[u8]) -> Option<Self> {
        Some(match name {
            b"trace" => Self::Trace,
            b"debug" => Self::Debug,
            b"info" => Self::Info,
            b"warn" => Self::Warn,
            b"err" | b"error" => Self::Err,
            b"fatal" => Self::Fatal,
            _ => return None,
        })
    }
}

pub(super) struct Policy {
    tool: String,
    set: BTreeMap<&'static str, Vec<u8>>,
    /// From which level on a message goes to standard output, standard error, and
    /// the log. An error always goes to standard error.
    levels: [Level; 3],
    /// Whether the accounts are those of the running system.
    pub(super) live: bool,
}
impl Policy {
    /// Read the file of --conf, or the usual ones as far as they are there.
    pub(super) fn load(tool: &str, a: &Args, root: &Path, live: bool) -> Result<Self> {
        let mut policy = Self {
            tool: tool.into(),
            set: BTreeMap::new(),
            levels: [Level::Warn, Level::Warn, Level::Info],
            live,
        };
        // As in the original, only the last --conf counts.
        if let Some(file) = a.get("conf") {
            let text = fs::read(path(file)).map_err(|e| unreadable(path(file), &e))?;
            policy.parse(path(file), &text)?;
        } else {
            // deluser(8) reads both, and its own one last.
            let own = ["deluser", "delgroup"].contains(&tool).then_some("deluser.conf");
            for name in ["adduser.conf"].into_iter().chain(own) {
                let file = Path::new("/etc").join(name);
                match fs::read(root.join("etc").join(name)) {
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                    text => policy.parse(&file, &text.map_err(|e| unreadable(&file, &e))?)?,
                }
            }
        }
        policy.choose_levels(a)?;
        Ok(policy)
    }
    fn parse(&mut self, file: &Path, text: &[u8]) -> Result<()> {
        let file = shown(file.as_os_str().as_bytes());
        for (at, line) in text.split(|b| *b == b'\n').enumerate() {
            if line.trim_ascii().is_empty() || line.starts_with(b"#") {
                continue;
            }
            let wrong = |what: String| {
                let text = format!("fatal: {what} `{file}', line {}.", at + 1);
                Err(Failure::whole(UNREADABLE, text))
            };
            let equals = line.iter().position(|b| *b == b'=');
            let Some((key, value)) = equals.map(|at| (line[..at].trim_ascii(), &line[at + 1..])) else {
                return wrong("Couldn't parse".into());
            };
            if key.is_empty() || !key.iter().all(|b| b.is_ascii_alphanumeric() || *b == b'_') {
                return wrong("Couldn't parse".into());
            }
            let known = SETTINGS.iter().map(|(name, _)| *name).chain([USERS_GROUP]);
            let mut known = known.filter(|name| name.as_bytes().eq_ignore_ascii_case(key));
            let Some(key) = known.next() else {
                return wrong(format!("Unknown variable `{}' at", shown(key)));
            };
            self.set.insert(key, unquoted(value));
        }
        Ok(())
    }
    fn choose_levels(&mut self, a: &Args) -> Result<()> {
        const NAMES: [(&str, &str); 3] = [
            ("STDOUTMSGLEVEL", "stdoutmsglevel"),
            ("STDERRMSGLEVEL", "stderrmsglevel"),
            ("LOGMSGLEVEL", "logmsglevel"),
        ];
        let named = |status: u8, value: &[u8]| {
            let text = format!("fatal: Unknown message level `{}'.", shown(value));
            Level::named(value).ok_or_else(|| Failure::whole(status, text))
        };
        for (at, (key, _)) in NAMES.iter().enumerate() {
            self.levels[at] = named(UNREADABLE, self.value(key))?;
        }
        for option in &a.0.options {
            match option.name {
                "quiet" => self.levels[0] = Level::Warn,
                "verbose" => self.levels[0] = Level::Info,
                "debug" => self.levels[0] = Level::Debug,
                name => {
                    if let Some(at) = NAMES.iter().position(|(_, known)| *known == name) {
                        self.levels[at] = named(51, option.value.map_or(b"", OsStr::as_bytes))?;
                    }
                }
            }
        }
        Ok(())
    }

    pub(super) fn value(&self, key: &str) -> &[u8] {
        let usual = || SETTINGS.iter().find(|(name, _)| *name == key).map_or("", |(_, value)| value);
        self.set.get(key).map_or_else(|| usual().as_bytes(), Vec::as_slice)
    }
    /// Whether a file has the setting at all.
    pub(super) fn sets(&self, key: &str) -> bool {
        self.set.contains_key(key)
    }
    /// Of a setting that is "yes" or "no".
    pub(super) fn yes(&self, key: &str) -> bool {
        self.value(key).eq_ignore_ascii_case(b"yes")
    }
    /// Of a setting that is a number, where also other words count as yes. What it turns
    /// on can remove files, so a stray quotation mark does not turn 0 into a yes.
    pub(super) fn on(&self, key: &str) -> bool {
        let value = String::from_utf8_lossy(self.value(key));
        let value = value.trim_matches(['"', '\'', ' ', '\t']);
        !matches!(value, "" | "0") && !value.eq_ignore_ascii_case("no")
    }
    /// The value of an option that turns on what a setting turns on too.
    pub(super) fn either(&self, a: &Args, option: &str, key: &str) -> bool {
        a.has(option) || self.on(key)
    }
    pub(super) fn wrong(&self, key: &str, why: impl std::fmt::Display) -> Failure {
        Failure::whole(UNREADABLE, format!("fatal: The setting {key} is not valid: {why}."))
    }
    pub(super) fn number(&self, key: &str) -> Result<u32> {
        parse::id(self.value(key)).ok_or_else(|| self.wrong(key, "it has to be a number"))
    }
    /// The mode of a home. As in the original, one that is no octal number is 0700.
    pub(super) fn mode(&self, key: &str) -> u32 {
        let text = std::str::from_utf8(self.value(key)).unwrap_or_default();
        let mode = u32::from_str_radix(text, 8).ok().filter(|mode| *mode <= 0o7777);
        mode.unwrap_or(0o700)
    }
    pub(super) fn pattern(&self, key: &str) -> Result<Regex> {
        Regex::new_bytes(self.value(key)).map_err(|why| self.wrong(key, why))
    }
    /// The patterns of NO_DEL_PATHS, between blanks. The file that Debian installs has
    /// ^/etc\$ and the like, in which the end is a dollar sign, so that it would protect
    /// nothing. Such a pattern also stands for the one that is meant.
    pub(super) fn protected(&self) -> Result<Vec<(String, Regex)>> {
        const KEY: &str = "NO_DEL_PATHS";
        let mut patterns = vec![];
        for word in self.value(KEY).split(u8::is_ascii_whitespace).filter(|word| !word.is_empty()) {
            let meant = word.strip_suffix(br"\$").map(|start| [start, b"$"].concat());
            for word in [word].into_iter().chain(meant.as_deref()) {
                let regex = Regex::new_bytes(word).map_err(|why| self.wrong(KEY, why))?;
                patterns.push((shown(word).to_string(), regex));
            }
        }
        Ok(patterns)
    }
    /// The IDs to choose from. `kind` is UID or GID.
    pub(super) fn range(&self, a: &Args, kind: &str, system: bool) -> Result<RangeInclusive<u32>> {
        let middle = if system { "SYSTEM_" } else { "" };
        let end = |end: &str| {
            let option = format!("{end}{kind}").to_ascii_lowercase();
            match a.get(&option).map(parse::id) {
                Some(Some(id)) => Ok(id),
                Some(None) => Err(Kind::Combination.with(format!("--{option} needs a number"))),
                None => self.number(&format!("{end}_{middle}{kind}")),
            }
        };
        Ok(end("FIRST")?..=end("LAST")?)
    }

    pub(super) fn info(&self, text: &str) {
        self.say(Level::Info, text);
    }
    pub(super) fn warn(&self, text: &str) {
        self.say(Level::Warn, text);
    }
    pub(super) fn say(&self, level: Level, text: &str) {
        let word = if level == Level::Info { "info" } else { "warn" };
        let [out, err, _] = self.levels;
        if level >= err {
            bu_sys::eprintln!("{word}: {text}");
        } else if level >= out {
            bu_sys::println!("{word}: {text}");
        }
        self.log(level, text);
    }
    fn log(&self, level: Level, text: &str) {
        if !self.live || level < self.levels[2] {
            return;
        }
        // The facility user, and the severities of syslog(3).
        let severity = match level {
            Level::Trace | Level::Debug => 7,
            Level::Info => 6,
            Level::Warn => 4,
            Level::Err => 3,
            Level::Fatal => 2,
        };
        let tag = format!("{}[{}]", self.tool, std::process::id());
        for line in text.lines().map(str::trim).filter(|line| !line.is_empty()) {
            // Without a system log, the record of the account files has the change.
            let _ = bu_syslog::local(8 + severity, tag.as_bytes(), line.as_bytes());
        }
    }
    /// A refusal goes to the log as well.
    pub(super) fn log_failure(&self, why: &Failure) {
        let text = why.to_string();
        match text.split_once("fatal: ") {
            Some((_, words)) => self.log(Level::Fatal, words),
            None => self.log(Level::Err, text.strip_prefix("err: ").unwrap_or(&text)),
        }
    }

    /// Run what an administrator put in /usr/local/sbin for each new or removed user.
    pub(super) fn hook(&self, name: &str, words: &[&[u8]]) -> Result<()> {
        use std::os::unix::fs::PermissionsExt;
        let file = Path::new("/usr/local/sbin").join(name);
        let usable = |m: fs::Metadata| m.is_file() && m.permissions().mode() & 0o111 != 0;
        if !self.live || !fs::metadata(&file).is_ok_and(usable) {
            return Ok(());
        }
        self.program(&file, words)
    }
    /// Run a program that is not one of ours, by its name.
    pub(super) fn helper(&self, name: &str, words: &[&[u8]]) -> Result<()> {
        self.program(&found(name)?, words)
    }
    fn program(&self, file: &Path, words: &[&[u8]]) -> Result<()> {
        use std::os::unix::process::ExitStatusExt;
        let mut command = std::process::Command::new(file);
        command.args(words.iter().map(|word| OsStr::from_bytes(word)));
        clean(&mut command);
        let line = [file.as_os_str().as_bytes()].into_iter().chain(words.iter().copied());
        let line = shown(&line.collect::<Vec<_>>().join(&b' ')).to_string();
        let status = command.status().map_err(|e| {
            Failure::whole(HOOK_FAILED, format!("fatal: Cannot run `{line}': {}.", bu_diag::file_error(&e)))
        })?;
        match (status.code(), status.signal()) {
            (Some(0), _) => Ok(()),
            (Some(code), _) => {
                let text = format!("fatal: `{line}' returned error code {code}. Exiting.");
                Err(Failure::whole(HOOK_FAILED, text))
            }
            (None, signal) => {
                let signal = signal.unwrap_or_default();
                let text = format!("fatal: `{line}' exited from signal {signal}. Exiting.");
                Err(Failure::whole(HOOK_KILLED, text))
            }
        }
    }
}
/// Where a program is. The caller's PATH does not count.
pub(super) fn found(name: &str) -> Result<PathBuf> {
    let places = DIRECTORIES.iter().map(|dir| Path::new(dir).join(name));
    places.into_iter().find(|file| file.is_file()).ok_or_else(|| {
        let text = format!("fatal: Could not find program named `{name}' in {}.", DIRECTORIES.join(":"));
        Failure::whole(NO_PROGRAM, text)
    })
}
/// Leave out what changes how a shell works.
pub(super) fn clean(command: &mut std::process::Command) {
    for name in ["BASH_ENV", "CDPATH", "ENV", "IFS"] {
        command.env_remove(name);
    }
    command.env("PATH", DIRECTORIES.join(":"));
}
fn unreadable(file: &Path, why: &io::Error) -> Failure {
    let (file, why) = (shown(file.as_os_str().as_bytes()), bu_diag::file_error(why));
    Failure::whole(UNREADABLE, format!("fatal: Cannot read `{file}': {why}."))
}
/// A value without its quotation marks and without the comment after them. Outside of
/// them, a blank and a # start a comment.
fn unquoted(value: &[u8]) -> Vec<u8> {
    let value = value.trim_ascii();
    if let Some((mark @ (b'"' | b'\''), rest)) = value.split_first() {
        let mut parts = rest.splitn(2, |b| b == mark);
        if let (Some(inner), Some(after)) = (parts.next(), parts.next()) {
            if matches!(after.trim_ascii_start().first(), None | Some(b'#')) {
                return inner.to_vec();
            }
        }
    }
    let comment = value.windows(2).position(|two| two[0].is_ascii_whitespace() && two[1] == b'#');
    value[..comment.unwrap_or(value.len())].trim_ascii_end().to_vec()
}

/// What UID_POOL or GID_POOL has for a name.
#[derive(Clone, Default)]
pub(super) struct Reserved {
    pub id: u32,
    /// The comment, the home, and the shell, as far as they are there.
    pub fields: [Option<Vec<u8>>; 3],
}
#[derive(Default)]
pub(super) struct Pool {
    names: BTreeMap<Vec<u8>, Reserved>,
    /// The IDs that are for these names alone.
    kept: BTreeSet<u32>,
}
impl Pool {
    /// `kind` is UID or GID. Another tree has its own pools.
    pub(super) fn load(policy: &Policy, root: &Path, kind: &str) -> Result<Self> {
        let mut pool = Self::default();
        let key = format!("{kind}_POOL");
        let place = policy.value(&key);
        if place.is_empty() {
            return Ok(pool);
        }
        let place = &match !policy.live && place.starts_with(b"/") {
            true => root.join(path(edit::relative(place))),
            false => path(place).to_owned(),
        };
        let read = |e: io::Error, file: &Path| {
            let (file, why) = (shown(file.as_os_str().as_bytes()), bu_diag::file_error(&e));
            Failure::whole(POOL_UNREADABLE, format!("fatal: Cannot read `{file}': {why}."))
        };
        let mut files = vec![place.to_owned()];
        match fs::metadata(place) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                policy.warn(&format!("`{}' does not exist.", shown(place.as_os_str().as_bytes())));
                return Ok(pool);
            }
            Ok(m) if m.is_dir() => {
                files.clear();
                for entry in fs::read_dir(place).map_err(|e| read(e, place))? {
                    let file = entry.map_err(|e| read(e, place))?.path();
                    if file.extension().is_some_and(|end| end == "conf") {
                        files.push(file);
                    }
                }
                files.sort();
            }
            _ => {}
        }
        for file in files {
            let text = fs::read(&file).map_err(|e| read(e, &file))?;
            pool.parse(policy, &file, &text)?;
        }
        if !policy.value(&format!("RESERVE_{kind}_POOL")).eq_ignore_ascii_case(b"no") {
            pool.kept = pool.names.values().map(|entry| entry.id).collect();
        }
        Ok(pool)
    }
    fn parse(&mut self, policy: &Policy, file: &Path, text: &[u8]) -> Result<()> {
        let file = shown(file.as_os_str().as_bytes());
        for (at, line) in text.split(|b| *b == b'\n').enumerate() {
            if line.trim_ascii().is_empty() || line.starts_with(b"#") {
                continue;
            }
            let mut fields = line.split(|b| *b == b':');
            let name = fields.next().unwrap_or_default();
            let id = fields.next().and_then(parse::id);
            let Some(id) = id.filter(|_| parse::known_name(name)) else {
                policy.warn(&format!("Couldn't parse `{file}', line {}.", at + 1));
                continue;
            };
            let mut field = || fields.next().filter(|v| !v.is_empty()).map(<[u8]>::to_vec);
            let entry = Reserved { id, fields: [field(), field(), field()] };
            if self.names.insert(name.to_vec(), entry).is_some() {
                let text = format!(
                    "fatal: Duplicate name `{}' at `{file}', line {}.",
                    shown(name),
                    at + 1
                );
                return Err(Failure::whole(BAD_POOL, text));
            }
        }
        Ok(())
    }
    pub(super) fn get(&self, name: &[u8]) -> Reserved {
        self.names.get(name).cloned().unwrap_or_default()
    }
    pub(super) fn id(&self, name: &[u8]) -> Option<u32> {
        self.names.get(name).map(|entry| entry.id)
    }
    pub(super) fn keeps(&self, id: u32) -> bool {
        self.kept.contains(&id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_can_have_marks_and_a_comment() {
        for (line, value) in [
            ("/srv", "/srv"),
            (" \"/srv x\" ", "/srv x"),
            ("'a b'", "a b"),
            ("/srv # the disk", "/srv"),
            ("a#b", "a#b"),
            ("\"/srv", "\"/srv"),
            ("\"0\" # keep homes", "0"),
            ("'0'#keep \"homes\"", "0"),
            ("\"a # b\" # \"c\"", "a # b"),
            ("\"a\" b", "\"a\" b"),
            ("", ""),
        ] {
            assert_eq!(unquoted(line.as_bytes()), value.as_bytes(), "{line}");
        }
    }
}
