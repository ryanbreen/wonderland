//! The Defaults settings. sudoers(5) has many more, and each of those is an
//! error here.
use super::rules::{Host, Item, What, Who};

/// The variables that a reset environment keeps without an `env_keep`.
const KEEP: &[&str] = &[
    "COLORTERM",
    "DISPLAY",
    "LANG",
    "LANGUAGE",
    "LC_*",
    "LS_COLORS",
    "PATH",
    "TERM",
    "TZ",
];

/// Variables that change what a program loads or runs. They come from the
/// caller only where the rule lets the caller name them.
const DELETE: &[&str] = &[
    "LD_*",
    "DYLD_*",
    "LDR_*",
    "_RLD*",
    "LIBPATH",
    "SHLIB_PATH",
    "IFS",
    "CDPATH",
    "ENV",
    "BASH_ENV",
    "BASHOPTS",
    "SHELLOPTS",
    "PS4",
    "GLOBIGNORE",
    "LOCALDOMAIN",
    "RES_OPTIONS",
    "HOSTALIASES",
    "NLSPATH",
    "PATH_LOCALE",
    "TERMCAP",
    "TERMINFO",
    "TERMINFO_DIRS",
    "TERMPATH",
    "PERL*",
    "PYTHON*",
    "RUBY*",
    "ZDOTDIR",
    "*=()*",
];
/// Variables that programs use in formats and file names.
const CHECK: &[&str] = &[
    "COLORTERM",
    "LANG",
    "LANGUAGE",
    "LC_*",
    "LINGUAS",
    "TERM",
];

/// One parameter of a Defaults entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Setting {
    pub name: String,
    /// False after an odd number of `!`.
    pub on: bool,
    pub value: Option<(Operator, Vec<u8>)>,
}

/// Whom or what a Defaults entry is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Scope {
    All,
    Host(Vec<Item<Host>>),
    User(Vec<Item<Who>>),
    Runas(Vec<Item<Who>>),
    Command(Vec<Item<What>>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub scope: Scope,
    pub settings: Vec<Setting>,
}

/// When -l or -v asks for a password.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Listing {
    /// Unless none of the caller's commands needs one.
    All,
    /// Unless one of them needs none.
    Any,
    Always,
    Never,
}

/// Which later calls of sudo a password is remembered for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Remember {
    /// Those in the same terminal session, or without a terminal, of the same
    /// parent process.
    Terminal,
    /// Those of the same parent process.
    Parent,
    /// All of the user.
    Global,
}

/// When the lecture comes before the question for a password.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lecture {
    Never,
    /// Until the caller has given the right password after it.
    Once,
    Always,
}

/// The facilities of syslog(3) that sudoers(5) lists, and their numbers.
const FACILITIES: &[(&str, u8)] = &[
    ("user", 1),
    ("daemon", 3),
    ("auth", 4),
    ("authpriv", 10),
    ("local0", 16),
    ("local1", 17),
    ("local2", 18),
    ("local3", 19),
    ("local4", 20),
    ("local5", 21),
    ("local6", 22),
    ("local7", 23),
];
/// The priorities, whose numbers are their places.
const PRIORITIES: [&str; 8] = [
    "emerg", "alert", "crit", "err", "warning", "notice", "info", "debug",
];

#[derive(Debug, Clone, PartialEq)]
pub struct Defaults {
    pub env_reset: bool,
    pub env_keep: Vec<Vec<u8>>,
    /// What goes when its value has a `%` or a `/`.
    pub env_check: Vec<Vec<u8>>,
    /// What goes from an environment that is not reset.
    pub env_delete: Vec<Vec<u8>>,
    pub env_editor: bool,
    /// Whether a rule without a PASSWD or NOPASSWD tag needs a password.
    pub authenticate: bool,
    pub requiretty: bool,
    pub root_sudo: bool,
    pub preserve_groups: bool,
    /// Set HOME as -H does: each time, or for -s only.
    pub always_set_home: bool,
    pub set_home: bool,
    /// Bits to add to the caller's umask, or with the override its value.
    pub umask: Option<u32>,
    /// Whether a setting gave `umask`, so that the session's does not replace it.
    pub umask_set: bool,
    pub umask_override: bool,
    pub listpw: Listing,
    pub verifypw: Listing,
    pub passprompt: Option<Vec<u8>>,
    pub badpass_message: Vec<u8>,
    pub setenv: bool,
    /// Run commands on a pseudoterminal of their own.
    pub use_pty: bool,
    /// Keep a command from running other commands, without a tag that says so.
    pub noexec: bool,
    /// Whether sudoedit refuses files in directories that the caller can write.
    pub sudoedit_checkdir: bool,
    /// Whether sudoedit opens files through symbolic links.
    pub sudoedit_follow: bool,
    pub secure_path: Option<Vec<u8>>,
    /// The absolute paths of the editors for visudo and sudoedit. The first
    /// that exists is for callers who name none.
    pub editor: Vec<u8>,
    /// Minutes. At 0 sudo asks each time, and a negative number has no end.
    pub timestamp_timeout: f64,
    pub timestamp_type: Remember,
    pub passwd_tries: u32,
    /// Minutes that one question waits. 0 has no end.
    pub passwd_timeout: f64,
    /// Whose password sudo asks for: root's, that of `runas_default`, or the
    /// target's. The first that is on counts.
    pub rootpw: bool,
    pub runaspw: bool,
    pub targetpw: bool,
    /// The target without -u.
    pub runas_default: Vec<u8>,
    /// A group whose members sudo asks for no password.
    pub exempt_group: Option<Vec<u8>>,
    pub logfile: Option<Vec<u8>>,
    pub log_host: bool,
    pub log_year: bool,
    /// The width of the log file's lines. 0 has no end.
    pub loglinelen: usize,
    /// Whether the records also say how a command ended.
    pub log_exit_status: bool,
    /// The facility for messages to syslogd, if it gets any.
    pub syslog: Option<u8>,
    /// The priorities of what is allowed and of what is refused. Without one,
    /// there is no message.
    pub syslog_goodpri: Option<u8>,
    pub syslog_badpri: Option<u8>,
    /// The length at which a message is split. 0 has no end.
    pub syslog_maxlen: usize,
    pub syslog_pid: bool,
    /// The lowest descriptor that a command does not get.
    pub closefrom: u32,
    /// Whether callers may choose that with -C.
    pub closefrom_override: bool,
    pub lecture: Lecture,
    /// The text, in place of the usual one.
    pub lecture_file: Option<Vec<u8>>,
    /// Where it is noted who has had the lecture.
    pub lecture_status_dir: Vec<u8>,
    /// What is mailed: every call, every command, or calls by those without a
    /// rule at all, without one for this host, and without one for this
    /// command, and calls without the right password.
    pub mail_always: bool,
    pub mail_all_cmnds: bool,
    pub mail_no_user: bool,
    pub mail_no_host: bool,
    pub mail_no_perms: bool,
    pub mail_badpass: bool,
    /// The program that takes the mail, and its arguments.
    pub mailerpath: Option<Vec<u8>>,
    pub mailerflags: Vec<u8>,
    pub mailto: Option<Vec<u8>>,
    /// The caller, unless this names another sender.
    pub mailfrom: Option<Vec<u8>>,
    pub mailsub: Vec<u8>,
}

fn names(list: &[&str]) -> Vec<Vec<u8>> {
    list.iter().map(|name| name.as_bytes().to_vec()).collect()
}

impl Default for Defaults {
    fn default() -> Self {
        Self {
            env_reset: true,
            env_keep: names(KEEP),
            env_check: names(CHECK),
            env_delete: names(DELETE),
            env_editor: true,
            authenticate: true,
            requiretty: false,
            root_sudo: true,
            preserve_groups: false,
            always_set_home: false,
            set_home: false,
            umask: Some(0o022),
            umask_set: false,
            umask_override: false,
            listpw: Listing::Any,
            verifypw: Listing::All,
            passprompt: None,
            badpass_message: b"Sorry, try again.".to_vec(),
            setenv: false,
            // A terminal of Breenix has no request that pushes input (TIOCSTI).
            use_pty: !cfg!(target_os = "breenix"),
            noexec: false,
            sudoedit_checkdir: true,
            sudoedit_follow: false,
            secure_path: None,
            editor: b"/usr/bin/editor:/bin/vi".to_vec(),
            timestamp_timeout: 5.0,
            timestamp_type: Remember::Terminal,
            passwd_tries: 3,
            passwd_timeout: 5.0,
            rootpw: false,
            runaspw: false,
            targetpw: false,
            runas_default: b"root".to_vec(),
            exempt_group: None,
            logfile: None,
            log_host: false,
            log_year: false,
            loglinelen: 80,
            log_exit_status: false,
            // authpriv, notice, and alert.
            syslog: Some(10),
            syslog_goodpri: Some(5),
            syslog_badpri: Some(1),
            syslog_maxlen: 960,
            syslog_pid: false,
            closefrom: 3,
            closefrom_override: false,
            lecture: Lecture::Never,
            lecture_file: None,
            lecture_status_dir: b"/var/lib/sudo/lectured".to_vec(),
            mail_always: false,
            mail_all_cmnds: false,
            mail_no_user: true,
            mail_no_host: false,
            mail_no_perms: false,
            mail_badpass: false,
            mailerpath: Some(b"/usr/sbin/sendmail".to_vec()),
            mailerflags: b"-t".to_vec(),
            mailto: Some(b"root".to_vec()),
            mailfrom: None,
            mailsub: b"*** SECURITY information for %h ***".to_vec(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operator {
    Set,
    Add,
    Remove,
}

impl Setting {
    /// The parameter as a listing shows it.
    pub fn shown(&self) -> Vec<u8> {
    let mut shown = if self.on { Vec::new() } else { b"!".to_vec() };
    shown.extend(self.name.bytes());
    if let Some((operator, value)) = &self.value {
        shown.extend(match operator {
            Operator::Set => &b"="[..],
            Operator::Add => b"+=",
            Operator::Remove => b"-=",
        });
        // Quotes are needed where the parser would end or misread the value.
        let plain = |b: &u8| !b.is_ascii_whitespace() && !b",:=#\"\\".contains(b);
        if !value.is_empty() && value.iter().all(|b| plain(b) || *b == b':') {
            shown.extend(value);
        } else {
            shown.push(b'"');
            for &byte in value {
                if b"\"\\".contains(&byte) {
                    shown.push(b'\\');
                }
                shown.push(byte);
            }
            shown.push(b'"');
        }
    }
    shown
}
}

impl Defaults {
    /// Apply entries that the parser has checked.
    pub(super) fn take<'a>(&mut self, entries: impl Iterator<Item = &'a Entry>) {
        for setting in entries.flat_map(|entry| &entry.settings) {
            let _ = self.apply(setting);
        }
    }

    pub fn apply(&mut self, setting: &Setting) -> Result<(), String> {
        let (name, on, value) = (&setting.name[..], setting.on, setting.value.clone());
        let flag = match name {
            "authenticate" => Some(&mut self.authenticate),
            "requiretty" => Some(&mut self.requiretty),
            "root_sudo" => Some(&mut self.root_sudo),
            "preserve_groups" => Some(&mut self.preserve_groups),
            "always_set_home" => Some(&mut self.always_set_home),
            "set_home" => Some(&mut self.set_home),
            "umask_override" => Some(&mut self.umask_override),
            "env_reset" => Some(&mut self.env_reset),
            "env_editor" => Some(&mut self.env_editor),
            "setenv" => Some(&mut self.setenv),
            "use_pty" => Some(&mut self.use_pty),
            "noexec" => Some(&mut self.noexec),
            "sudoedit_checkdir" => Some(&mut self.sudoedit_checkdir),
            "sudoedit_follow" => Some(&mut self.sudoedit_follow),
            "closefrom_override" => Some(&mut self.closefrom_override),
            "mail_always" => Some(&mut self.mail_always),
            "mail_all_cmnds" => Some(&mut self.mail_all_cmnds),
            "mail_no_user" => Some(&mut self.mail_no_user),
            "mail_no_host" => Some(&mut self.mail_no_host),
            "mail_no_perms" => Some(&mut self.mail_no_perms),
            "mail_badpass" => Some(&mut self.mail_badpass),
            "syslog_pid" => Some(&mut self.syslog_pid),
            "log_exit_status" => Some(&mut self.log_exit_status),
            "rootpw" => Some(&mut self.rootpw),
            "runaspw" => Some(&mut self.runaspw),
            "targetpw" => Some(&mut self.targetpw),
            "log_host" => Some(&mut self.log_host),
            "log_year" => Some(&mut self.log_year),
            _ => None,
        };
        if name == "tty_tickets" && value.is_none() {
            // The older name for two of the types.
            self.timestamp_type = if on {
                Remember::Terminal
            } else {
                Remember::Global
            };
            return Ok(());
        }
        if let Some(flag) = flag {
            if value.is_some() {
                return Err(format!("\"{name}\" takes no value"));
            }
            *flag = on;
            return Ok(());
        }
        let list = match name {
            "env_keep" => &mut self.env_keep,
            "env_check" => &mut self.env_check,
            "env_delete" => &mut self.env_delete,
            _ => return self.scalar(name, on, value),
        };
        let Some((operator, value)) = value else {
            if on {
                return Err(format!("\"{name}\" needs a value"));
            }
            list.clear();
            return Ok(());
        };
        if !on {
            return Err(format!("\"{name}\" with ! takes no value"));
        }
        let names = value
            .split(|b| b.is_ascii_whitespace())
            .filter(|name| !name.is_empty())
            .map(<[u8]>::to_vec);
        match operator {
            Operator::Set => *list = names.collect(),
            Operator::Add => list.extend(names),
            Operator::Remove => {
                let gone: Vec<_> = names.collect();
                list.retain(|name| !gone.contains(name));
            }
        }
        Ok(())
    }

    fn scalar(
        &mut self,
        name: &str,
        on: bool,
        value: Option<(Operator, Vec<u8>)>,
    ) -> Result<(), String> {
        if !matches!(
            name,
            "secure_path"
                | "editor"
                | "timestamp_timeout"
                | "timestamp_type"
                | "passwd_tries"
                | "passwd_timeout"
                | "runas_default"
                | "exempt_group"
                | "logfile"
                | "loglinelen"
                | "umask"
                | "listpw"
                | "verifypw"
                | "lecture"
                | "lecture_file"
                | "lecture_status_dir"
                | "closefrom"
                | "syslog"
                | "syslog_goodpri"
                | "syslog_badpri"
                | "syslog_maxlen"
                | "mailerpath"
                | "mailerflags"
                | "mailto"
                | "mailfrom"
                | "mailsub"
                | "passprompt"
                | "badpass_message"
        ) {
            return Err(format!("unknown defaults entry \"{name}\""));
        }
        let value = match (on, value) {
            (true, Some((Operator::Set, value))) => value,
            (true, Some(_)) => return Err(format!("\"{name}\" is not a list")),
            // These two have a value of their own to go back to.
            (true, None) if name == "lecture" => b"once".to_vec(),
            (true, None) if name == "syslog" => b"authpriv".to_vec(),
            (true, None) => return Err(format!("\"{name}\" needs a value")),
            (false, Some(_)) => return Err(format!("\"{name}\" with ! takes no value")),
            (false, None) => match name {
                "secure_path" => {
                    self.secure_path = None;
                    return Ok(());
                }
                "timestamp_timeout" => {
                    self.timestamp_timeout = 0.0;
                    return Ok(());
                }
                "umask" => {
                    self.umask = None;
                    self.umask_set = false;
                    return Ok(());
                }
                "passwd_timeout" => {
                    self.passwd_timeout = 0.0;
                    return Ok(());
                }
                "exempt_group" => {
                    self.exempt_group = None;
                    return Ok(());
                }
                "logfile" => {
                    self.logfile = None;
                    return Ok(());
                }
                "loglinelen" => {
                    self.loglinelen = 0;
                    return Ok(());
                }
                "listpw" => {
                    self.listpw = Listing::Never;
                    return Ok(());
                }
                "verifypw" => {
                    self.verifypw = Listing::Never;
                    return Ok(());
                }
                "lecture" => {
                    self.lecture = Lecture::Never;
                    return Ok(());
                }
                "lecture_file" => {
                    self.lecture_file = None;
                    return Ok(());
                }
                "syslog" => {
                    self.syslog = None;
                    return Ok(());
                }
                "syslog_goodpri" => {
                    self.syslog_goodpri = None;
                    return Ok(());
                }
                "syslog_badpri" => {
                    self.syslog_badpri = None;
                    return Ok(());
                }
                "mailerpath" => {
                    self.mailerpath = None;
                    return Ok(());
                }
                "mailerflags" => {
                    self.mailerflags.clear();
                    return Ok(());
                }
                "mailto" => {
                    self.mailto = None;
                    return Ok(());
                }
                "mailfrom" => {
                    self.mailfrom = None;
                    return Ok(());
                }
                _ => return Err(format!("\"{name}\" cannot be turned off")),
            },
        };
        let absolute = |value: &[u8]| value.split(|&b| b == b':').all(|d| d.starts_with(b"/"));
        let text = std::str::from_utf8(&value).unwrap_or("");
        let minutes = || {
            let number = text.strip_prefix('-').unwrap_or(text);
            let decimal = number.bytes().all(|b| b.is_ascii_digit() || b == b'.');
            text.parse::<f64>().ok().filter(|_| decimal)
        };
        match name {
            "timestamp_type" => {
                self.timestamp_type = match text {
                    "tty" => Remember::Terminal,
                    "ppid" => Remember::Parent,
                    "global" => Remember::Global,
                    _ => return Err("\"timestamp_type\" is tty, ppid, or global".into()),
                }
            }
            "passwd_timeout" => {
                // A day is as good as no end, and more could not be added to a time.
                self.passwd_timeout = minutes()
                    .filter(|n| (0.0..=1440.0).contains(n))
                    .ok_or("\"passwd_timeout\" needs a number of minutes from 0 to 1440")?;
            }
            "runas_default" | "exempt_group" if value.is_empty() => {
                return Err(format!("\"{name}\" needs a value"));
            }
            "runas_default" => self.runas_default = value,
            "exempt_group" => self.exempt_group = Some(value),
            "logfile" if !value.starts_with(b"/") => {
                return Err("\"logfile\" needs an absolute path".into());
            }
            "logfile" => self.logfile = Some(value),
            "loglinelen" | "syslog_maxlen" => {
                let digits = text.bytes().all(|b| b.is_ascii_digit());
                let number = text.parse().ok().filter(|_| digits);
                let number = number.ok_or_else(|| format!("\"{name}\" needs a number"))?;
                if name == "loglinelen" {
                    self.loglinelen = number
                } else {
                    self.syslog_maxlen = number
                }
            }
            "closefrom" => {
                self.closefrom =
                    descriptor(text).ok_or("\"closefrom\" needs a number of at least 3")?;
            }
            "syslog" => {
                let known = FACILITIES.iter().find(|(own, _)| *own == text);
                let known = known.ok_or("\"syslog\" needs a facility that sudoers(5) lists")?;
                self.syslog = Some(known.1);
            }
            "syslog_goodpri" | "syslog_badpri" => {
                let place = PRIORITIES.iter().position(|own| *own == text);
                if place.is_none() && text != "none" {
                    return Err(format!("\"{name}\" needs a priority of syslog(3), or none"));
                }
                let place = place.map(|place| place as u8);
                if name == "syslog_goodpri" {
                    self.syslog_goodpri = place
                } else {
                    self.syslog_badpri = place
                }
            }
            "lecture_file" | "lecture_status_dir" | "mailerpath" if !value.starts_with(b"/") => {
                return Err(format!("\"{name}\" needs an absolute path"));
            }
            "lecture_file" => self.lecture_file = Some(value),
            "lecture_status_dir" => self.lecture_status_dir = value,
            "mailerpath" => self.mailerpath = Some(value),
            "mailerflags" => self.mailerflags = value,
            // Nothing in a header may start another one.
            "mailto" | "mailfrom" | "mailsub" if value.iter().any(u8::is_ascii_control) => {
                return Err(format!("\"{name}\" takes no control characters"));
            }
            "mailto" => self.mailto = Some(value),
            "mailfrom" => self.mailfrom = Some(value),
            "mailsub" => self.mailsub = value,
            "secure_path" | "editor" if !absolute(&value) => {
                return Err(format!("\"{name}\" needs absolute paths"));
            }
            "secure_path" => self.secure_path = Some(value),
            "editor" => self.editor = value,
            "passwd_tries" => {
                self.passwd_tries = text
                    .parse()
                    .ok()
                    .filter(|n| (1..=100).contains(n))
                    .ok_or("\"passwd_tries\" needs a number from 1 to 100")?;
            }
            "umask" => {
                let octal = u32::from_str_radix(text, 8).ok();
                let octal = octal.filter(|n| *n <= 0o777 && !text.starts_with('+'));
                let octal = octal.ok_or("\"umask\" needs an octal number up to 0777")?;
                // As in the original, 0777 says the same as !umask.
                self.umask = Some(octal).filter(|mask| *mask != 0o777);
                self.umask_set = self.umask.is_some();
            }
            "listpw" | "verifypw" => {
                let when = match text {
                    "all" => Listing::All,
                    "any" => Listing::Any,
                    "always" => Listing::Always,
                    "never" => Listing::Never,
                    _ => return Err(format!("\"{name}\" is all, any, always, or never")),
                };
                if name == "listpw" {
                    self.listpw = when
                } else {
                    self.verifypw = when
                }
            }
            "lecture" => {
                self.lecture = match text {
                    "never" => Lecture::Never,
                    "once" => Lecture::Once,
                    "always" => Lecture::Always,
                    _ => return Err("\"lecture\" is never, once, or always".into()),
                }
            }
            "passprompt" => self.passprompt = Some(value),
            "badpass_message" => self.badpass_message = value,
            _ => {
                self.timestamp_timeout =
                    minutes().ok_or("\"timestamp_timeout\" needs a number of minutes")?;
            }
        }
        Ok(())
    }

    /// Whether `env_keep` selects this variable. A pattern with `=` also
    /// covers the value.
    pub fn keeps(&self, name: &[u8], value: &[u8]) -> bool {
        listed(self.env_keep.iter().map(Vec::as_slice), name, value)
    }
}

/// A number for `closefrom` or -C. A command always gets the standard streams.
pub fn descriptor(text: &str) -> Option<u32> {
    let digits = !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    let number = text.parse().ok().filter(|_| digits);
    number.filter(|number| (3..=i32::MAX as u32).contains(number))
}

/// Whether one of the patterns, whose only wildcard is `*`, matches the
/// variable's name, or `NAME=VALUE` for a pattern that has an `=`.
pub fn listed<'a>(patterns: impl IntoIterator<Item = &'a [u8]>, name: &[u8], value: &[u8]) -> bool {
    let whole = [name, b"=", value].concat();
    patterns.into_iter().any(|pattern| {
        if pattern.contains(&b'=') {
            stars(pattern, &whole)
        } else {
            // A function that a shell would import needs its value named too.
            !value.starts_with(b"()") && stars(pattern, name)
        }
    })
}

fn stars(pattern: &[u8], text: &[u8]) -> bool {
    let mut parts = pattern.split(|&b| b == b'*');
    let first = parts.next().unwrap_or_default();
    let Some(mut rest) = text.strip_prefix(first) else {
        return false;
    };
    let mut parts = parts.peekable();
    if parts.peek().is_none() {
        return rest.is_empty();
    }
    while let Some(part) = parts.next() {
        if parts.peek().is_none() {
            return rest.ends_with(part);
        }
        if part.is_empty() {
            continue;
        }
        let Some(at) = rest.windows(part.len()).position(|w| w == part) else {
            return false;
        };
        rest = &rest[at + part.len()..];
    }
    true
}
