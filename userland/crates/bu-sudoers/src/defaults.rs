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
    pub umask_override: bool,
    pub listpw: Listing,
    pub verifypw: Listing,
    pub passprompt: Option<Vec<u8>>,
    pub badpass_message: Vec<u8>,
    pub setenv: bool,
    /// Run commands on a pseudoterminal of their own.
    pub use_pty: bool,
    pub secure_path: Option<Vec<u8>>,
    /// The absolute paths that visudo may run.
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
    /// Accepted for the sudoers files distributions ship. This sudo sends no
    /// mail; a wrong password goes to the auth log either way.
    pub mail_badpass: bool,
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
            umask_override: false,
            listpw: Listing::Any,
            verifypw: Listing::All,
            passprompt: None,
            badpass_message: b"Sorry, try again.".to_vec(),
            setenv: false,
            // Not tried on Breenix yet.
            use_pty: !cfg!(target_os = "breenix"),
            secure_path: None,
            editor: b"/bin/vi".to_vec(),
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
            mail_badpass: false,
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
            "mail_badpass" => Some(&mut self.mail_badpass),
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
                | "passprompt"
                | "badpass_message"
        ) {
            return Err(format!("unknown defaults entry \"{name}\""));
        }
        let value = match (on, value) {
            (true, Some((Operator::Set, value))) => value,
            (true, Some(_)) => return Err(format!("\"{name}\" is not a list")),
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
                // There is no lecture.
                "lecture" => return Ok(()),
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
            "loglinelen" => {
                let digits = text.bytes().all(|b| b.is_ascii_digit());
                self.loglinelen = text
                    .parse()
                    .ok()
                    .filter(|_| digits)
                    .ok_or("\"loglinelen\" needs a number")?;
            }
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
                self.umask = Some(octal.ok_or("\"umask\" needs an octal number up to 0777")?);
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
            "lecture" if text == "never" => {}
            "lecture" => return Err("a lecture is not supported".into()),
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
