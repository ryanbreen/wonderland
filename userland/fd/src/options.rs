//! The command line.
use super::{
    filter::{Kinds, Owner, Size},
    moment,
};
use std::{
    ffi::OsString,
    os::unix::ffi::{OsStrExt, OsStringExt},
    time::Duration,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum When {
    Auto,
    Always,
    Never,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Syntax {
    Regex,
    Glob,
    Fixed,
}

pub enum Special {
    Help,
    Version,
}

#[derive(Debug, Default)]
pub struct Options {
    pub words: Vec<OsString>,
    pub and: Vec<OsString>,
    pub hidden: bool,
    pub no_ignore: bool,
    pub no_vcs: bool,
    pub no_parent: bool,
    pub no_global: bool,
    pub no_require_git: bool,
    pub icase: Option<bool>,
    pub fixed: bool,
    pub glob: bool,
    pub absolute: bool,
    pub list: bool,
    pub follow: bool,
    pub full: bool,
    pub null: bool,
    pub depth: Option<usize>,
    pub min_depth: Option<usize>,
    pub prune: bool,
    pub kinds: Kinds,
    pub extensions: Vec<Vec<u8>>,
    pub sizes: Vec<Size>,
    /// Seconds and nanoseconds since 1970 that a time has to be after, and before.
    pub after: Option<(i64, u32)>,
    pub before: Option<(i64, u32)>,
    pub owner: Owner,
    pub excludes: Vec<String>,
    pub ignore_files: Vec<OsString>,
    pub color: Option<When>,
    pub threads: Option<usize>,
    pub wait: Option<Duration>,
    pub most: Option<usize>,
    pub quiet: bool,
    pub errors: bool,
    pub base: Option<OsString>,
    pub separator: Option<Vec<u8>>,
    pub roots: Vec<OsString>,
    pub strip: Option<When>,
    pub one_system: bool,
    pub format: Option<OsString>,
    pub each: Vec<Vec<OsString>>,
    pub batch: Vec<Vec<OsString>>,
    pub batch_size: usize,
}

impl Options {
    pub fn syntax(&self) -> Syntax {
        match (self.fixed, self.glob) {
            (true, _) => Syntax::Fixed,
            (_, true) => Syntax::Glob,
            _ => Syntax::Regex,
        }
    }
}

/// What follows an option.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Value {
    None,
    /// A word that starts with a minus is none, unless the second field of the entry says so.
    One(bool),
    /// Only behind an equals sign.
    Maybe,
    /// All words up to a semicolon.
    Command,
}
use Value::{Command, Maybe, None as No, One};

/// The letter, the name, the name of the option that it is another name for, and its value.
const FLAGS: &[(char, &str, &str, Value)] = &[
    ('H', "hidden", "", No),
    ('\0', "no-hidden", "", No),
    ('I', "no-ignore", "", No),
    ('\0', "ignore", "", No),
    ('\0', "no-ignore-vcs", "", No),
    ('\0', "ignore-vcs", "", No),
    ('\0', "no-ignore-parent", "", No),
    ('\0', "no-global-ignore-file", "", No),
    ('\0', "no-require-git", "", No),
    ('\0', "require-git", "", No),
    ('u', "unrestricted", "", No),
    ('s', "case-sensitive", "", No),
    ('i', "ignore-case", "", No),
    ('g', "glob", "", No),
    ('\0', "regex", "", No),
    ('F', "fixed-strings", "", No),
    ('\0', "literal", "fixed-strings", No),
    ('\0', "and", "", One(true)),
    ('a', "absolute-path", "", No),
    ('\0', "relative-path", "", No),
    ('l', "list-details", "", No),
    ('L', "follow", "", No),
    ('\0', "dereference", "follow", No),
    ('\0', "no-follow", "", No),
    ('p', "full-path", "", No),
    ('0', "print0", "", No),
    ('d', "max-depth", "", One(false)),
    ('\0', "maxdepth", "max-depth", One(false)),
    ('\0', "min-depth", "", One(false)),
    ('\0', "exact-depth", "", One(false)),
    ('\0', "prune", "", No),
    ('t', "type", "", One(false)),
    ('e', "extension", "", One(false)),
    ('S', "size", "", One(true)),
    ('\0', "changed-within", "", One(false)),
    ('\0', "change-newer-than", "changed-within", One(false)),
    ('\0', "newer", "changed-within", One(false)),
    ('\0', "changed-after", "changed-within", One(false)),
    ('\0', "changed-before", "", One(false)),
    ('\0', "change-older-than", "changed-before", One(false)),
    ('\0', "older", "changed-before", One(false)),
    ('o', "owner", "", One(false)),
    ('x', "exec", "", Command),
    ('X', "exec-batch", "", Command),
    ('\0', "batch-size", "", One(false)),
    ('\0', "format", "", One(false)),
    ('E', "exclude", "", One(false)),
    ('\0', "ignore-file", "", One(false)),
    ('c', "color", "", One(false)),
    ('j', "threads", "", One(false)),
    ('\0', "max-buffer-time", "", One(false)),
    ('\0', "max-results", "", One(false)),
    ('1', "max-one-result", "", No),
    ('q', "quiet", "", No),
    ('\0', "has-results", "quiet", No),
    ('\0', "show-errors", "", No),
    ('\0', "base-directory", "", One(false)),
    ('\0', "path-separator", "", One(false)),
    ('\0', "search-path", "", One(false)),
    ('\0', "strip-cwd-prefix", "", Maybe),
    ('\0', "one-file-system", "", No),
    ('\0', "mount", "one-file-system", No),
    ('\0', "xdev", "one-file-system", No),
    ('h', "help", "", No),
    ('V', "version", "", No),
];

/// Options of the original that this program has not.
const REFUSED: &[&str] = &["gen-completions", "hyperlink"];

/// Options that do not go together, by the first of them.
const APART: &[(&str, &[&str])] = &[
    ("glob", &["fixed-strings"]),
    ("list-details", &["absolute-path", "exec", "exec-batch", "format", "print0"]),
    ("exec", &["exec-batch"]),
    ("max-results", &["exec", "exec-batch", "list-details", "quiet"]),
    ("max-one-result", &["exec", "exec-batch", "list-details"]),
    ("quiet", &["exec", "exec-batch", "list-details"]),
    ("exact-depth", &["max-depth", "min-depth", "prune"]),
    ("size", &["prune"]),
    ("search-path", &["strip-cwd-prefix"]),
];

fn number(name: &str, text: &str) -> Result<usize, String> {
    text.parse().map_err(|error| wrong(name, text, &format!("{error}")))
}

fn wrong(name: &str, text: &str, why: &str) -> String {
    format!("invalid value '{text}' for '--{name}': {why}")
}

fn when(name: &str, text: &str) -> Result<When, String> {
    match text {
        "auto" => Ok(When::Auto),
        "always" => Ok(When::Always),
        "never" => Ok(When::Never),
        _ => Err(wrong(name, text, "it can be auto, always, or never")),
    }
}

fn text(name: &str, value: &OsString) -> Result<String, String> {
    let text = value.to_str().map(str::to_string);
    text.ok_or_else(|| wrong(name, &value.to_string_lossy(), "it is not UTF-8"))
}

/// Two kinds of error end the program with different statuses.
pub enum Trouble {
    Usage(String),
    Other(String),
}
impl From<String> for Trouble {
    fn from(text: String) -> Self {
        Self::Usage(text)
    }
}

impl Options {
    pub fn read(args: Vec<OsString>) -> Result<(Self, Option<Special>), Trouble> {
        let mut o = Self::default();
        let mut given: Vec<&'static str> = Vec::new();
        let mut args = args.into_iter().peekable();
        while let Some(arg) = args.next() {
            let bytes = arg.as_bytes();
            if bytes == b"--" {
                o.words.extend(args.by_ref());
                break;
            }
            if bytes.len() < 2 || bytes[0] != b'-' {
                o.words.push(arg);
                continue;
            }
            let long = bytes.starts_with(b"--");
            let mut at = 1;
            while at < bytes.len() {
                let (flag, shown, mut value);
                if long {
                    let end = bytes.iter().position(|&b| b == b'=');
                    let name = String::from_utf8_lossy(&bytes[2..end.unwrap_or(bytes.len())]);
                    value = end.map(|end| bytes[end + 1..].to_vec());
                    at = bytes.len();
                    if REFUSED.contains(&&name[..]) {
                        return Err(format!("the option --{name} is not supported").into());
                    }
                    flag = FLAGS.iter().find(|flag| flag.1 == name);
                    shown = format!("--{name}");
                } else {
                    let letter = char::from(bytes[at]);
                    at += 1;
                    flag = FLAGS.iter().find(|flag| flag.0 == letter && letter != '\0');
                    shown = match String::from_utf8_lossy(&bytes[at - 1..]).chars().next() {
                        Some(c) => format!("-{c}"),
                        None => "-".into(),
                    };
                    value = None;
                    if flag.is_some_and(|flag| !matches!(flag.3, No | Maybe)) && at < bytes.len() {
                        let rest = &bytes[at..];
                        value = Some(rest.strip_prefix(b"=").unwrap_or(rest).to_vec());
                        at = bytes.len();
                    }
                }
                let Some(&(_, own, other, kind)) = flag else {
                    return Err(format!("unexpected argument '{shown}' found").into());
                };
                let name = if other.is_empty() { own } else { other };
                let mut words: Vec<OsString> = value.map(OsString::from_vec).into_iter().collect();
                match kind {
                    No if !words.is_empty() => {
                        return Err(format!("'{shown}' takes no value").into());
                    }
                    One(any) if words.is_empty() => {
                        let is_value = |word: &OsString| {
                            let word = word.as_bytes();
                            any && word != b"--" || word.len() < 2 || word[0] != b'-'
                        };
                        words.extend(args.next_if(is_value));
                    }
                    Command if words.is_empty() => {
                        for word in args.by_ref() {
                            if word == ";" {
                                break;
                            }
                            words.push(word);
                        }
                    }
                    _ => {}
                }
                if matches!(kind, One(_) | Command) && words.is_empty() {
                    return Err(format!("'{shown}' needs a value").into());
                }
                match name {
                    "help" => return Ok((o, Some(Special::Help))),
                    "version" => return Ok((o, Some(Special::Version))),
                    _ => o.apply(name, words)?,
                }
                given.push(name);
            }
        }
        o.check(&given)?;
        Ok((o, None))
    }

    fn check(&self, given: &[&str]) -> Result<(), String> {
        let has = |name: &str| given.contains(&name);
        for (one, others) in APART.iter().filter(|(one, _)| has(one)) {
            if let Some(other) = others.iter().find(|other| has(other)) {
                return Err(format!("'--{one}' cannot be used with '--{other}'"));
            }
        }
        if self.words.len() > 1 {
            for name in ["search-path", "strip-cwd-prefix"] {
                if has(name) {
                    return Err(format!("'--{name}' cannot be used with a PATH"));
                }
            }
        }
        if has("batch-size") && !(has("exec-batch") || has("exec") || has("list-details")) {
            return Err("'--batch-size' needs '--exec-batch'".into());
        }
        if self.words.iter().skip(1).chain(&self.roots).any(|path| path.is_empty()) {
            return Err("a PATH is empty".into());
        }
        Ok(())
    }

    fn apply(&mut self, name: &str, mut words: Vec<OsString>) -> Result<(), Trouble> {
        let value = match name {
            "exec" | "exec-batch" => OsString::new(),
            _ => words.pop().unwrap_or_default(),
        };
        let text = || text(name, &value);
        match name {
            "hidden" => self.hidden = true,
            "no-hidden" => self.hidden = false,
            "no-ignore" => self.no_ignore = true,
            "ignore" => self.no_ignore = false,
            "no-ignore-vcs" => self.no_vcs = true,
            "ignore-vcs" => self.no_vcs = false,
            "no-ignore-parent" => self.no_parent = true,
            "no-global-ignore-file" => self.no_global = true,
            "no-require-git" => self.no_require_git = true,
            "require-git" => self.no_require_git = false,
            "unrestricted" => (self.hidden, self.no_ignore) = (true, true),
            "case-sensitive" => self.icase = Some(false),
            "ignore-case" => self.icase = Some(true),
            "glob" => self.glob = true,
            "regex" => self.glob = false,
            "fixed-strings" => self.fixed = true,
            "and" => self.and.push(value),
            "absolute-path" => self.absolute = true,
            "relative-path" => self.absolute = false,
            "list-details" => self.list = true,
            "follow" => self.follow = true,
            "no-follow" => self.follow = false,
            "full-path" => self.full = true,
            "print0" => self.null = true,
            "max-depth" => self.depth = Some(number(name, &text()?)?),
            "min-depth" => self.min_depth = Some(number(name, &text()?)?),
            "exact-depth" => {
                self.depth = Some(number(name, &text()?)?);
                self.min_depth = self.depth;
            }
            "prune" => self.prune = true,
            "type" => {
                let text = text()?;
                if !self.kinds.add(&text) {
                    let why = "it can be file, directory, symlink, socket, pipe, block-device, \
                               char-device, executable, empty, or the first letter of one";
                    return Err(wrong(name, &text, why).into());
                }
            }
            "extension" => {
                let value = value.as_bytes();
                let value = value.strip_prefix(b".").unwrap_or(value);
                self.extensions.push(value.to_ascii_lowercase());
            }
            "size" => {
                let text = text()?;
                let why = "it is no size, such as +10k, -2Mi, or 5b";
                self.sizes.push(Size::read(&text).ok_or_else(|| wrong(name, &text, why))?);
            }
            "changed-within" | "changed-before" => {
                let text = value.to_string_lossy();
                let time = moment::read(&text).ok_or_else(|| {
                    Trouble::Other(format!("'{text}' is no date and no length of time"))
                })?;
                match name {
                    "changed-within" => self.after = Some(time),
                    _ => self.before = Some(time),
                }
            }
            "owner" => {
                let text = text()?;
                self.owner = Owner::read(&text).map_err(|why| wrong(name, &text, &why))?;
            }
            "exec" => self.each.push(words),
            "exec-batch" => self.batch.push(words),
            "batch-size" => self.batch_size = number(name, &text()?)?,
            "format" => self.format = Some(value),
            "exclude" => self.excludes.push(text()?),
            "ignore-file" => self.ignore_files.push(value),
            "color" => self.color = Some(when(name, &text()?)?),
            "threads" => {
                let text = text()?;
                self.threads = match number(name, &text)? {
                    0 => return Err(wrong(name, &text, "at least one is needed").into()),
                    threads => Some(threads),
                };
            }
            "max-buffer-time" => {
                self.wait = Some(Duration::from_millis(number(name, &text()?)? as u64));
            }
            "max-results" => self.most = Some(number(name, &text()?)?).filter(|&most| most > 0),
            "max-one-result" => self.most = self.most.or(Some(1)),
            "quiet" => self.quiet = true,
            "show-errors" => self.errors = true,
            "base-directory" => self.base = Some(value),
            "path-separator" => self.separator = Some(value.into_vec()),
            "search-path" => self.roots.push(value),
            "strip-cwd-prefix" => {
                self.strip = Some(match value.is_empty() {
                    true => When::Always,
                    false => when(name, &text()?)?,
                });
            }
            "one-file-system" => self.one_system = true,
            _ => return Err(format!("the option --{name} is not supported").into()),
        }
        Ok(())
    }
}
