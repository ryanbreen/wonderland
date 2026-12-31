//! The names of units, by "DESCRIPTION" and "STRING ESCAPING FOR INCLUSION IN UNIT NAMES" of
//! systemd.unit(5).
use std::fmt;

pub const TYPES: [&str; 11] = [
    "service",
    "mount",
    "swap",
    "socket",
    "target",
    "device",
    "automount",
    "timer",
    "path",
    "slice",
    "scope",
];
const LONGEST: usize = 255;

/// A valid name, as `cron.service`, `getty@.service`, or `getty@tty1.service`.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Name {
    full: String,
    at: Option<usize>,
    dot: usize,
}

fn plain(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b":-_.\\".contains(&b)
}

impl Name {
    pub fn new(text: &str) -> Option<Self> {
        let dot = text.rfind('.')?;
        let at = text[..dot].find('@');
        let fine = text.len() <= LONGEST
            && TYPES.contains(&&text[dot + 1..])
            && text[..dot].bytes().all(|b| plain(b) || b == b'@')
            && dot > 0
            && at != Some(0);
        fine.then(|| Self {
            full: text.into(),
            at,
            dot,
        })
    }
    pub fn as_str(&self) -> &str {
        &self.full
    }
    /// The type, without the dot.
    pub fn kind(&self) -> &str {
        &self.full[self.dot + 1..]
    }
    /// The name without the type.
    pub fn stem(&self) -> &str {
        &self.full[..self.dot]
    }
    pub fn prefix(&self) -> &str {
        &self.full[..self.at.unwrap_or(self.dot)]
    }
    pub fn instance(&self) -> Option<&str> {
        self.at
            .map(|at| &self.full[at + 1..self.dot])
            .filter(|text| !text.is_empty())
    }
    pub fn is_template(&self) -> bool {
        self.at.is_some_and(|at| at + 1 == self.dot)
    }
    /// The same name with another instance, or a template of an empty one.
    pub fn with(&self, instance: &str) -> Option<Self> {
        Self::new(&format!("{}@{instance}.{}", self.prefix(), self.kind()))
    }
    /// The template of an instance.
    pub fn template(&self) -> Option<Self> {
        self.instance().and_then(|_| self.with(""))
    }
    /// What `%j` stands for: the prefix from its last dash on.
    pub fn last(&self) -> &str {
        let prefix = self.prefix();
        prefix.rsplit_once('-').map_or(prefix, |(_, last)| last)
    }
}

impl fmt::Display for Name {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.full)
    }
}

/// Any bytes as a part of a name.
pub fn escape(bytes: &[u8]) -> String {
    let mut out = String::new();
    for (n, &b) in bytes.iter().enumerate() {
        match b {
            b'/' => out.push('-'),
            b'.' if n > 0 => out.push('.'),
            b':' | b'_' => out.push(char::from(b)),
            _ if b.is_ascii_alphanumeric() => out.push(char::from(b)),
            _ => out += &format!("\\x{b:02x}"),
        }
    }
    out
}

/// A path as a part of a name. The slashes at its ends and those that repeat go.
pub fn escape_path(path: &[u8]) -> String {
    let parts: Vec<_> = path
        .split(|&b| b == b'/')
        .filter(|part| !part.is_empty() && *part != b".")
        .collect();
    if parts.is_empty() {
        return "-".into();
    }
    escape(&parts.join(&b'/'))
}

/// The bytes that `escape` made a name of. None if an escape is damaged.
pub fn unescape(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut rest = text.as_bytes();
    while let Some((&b, tail)) = rest.split_first() {
        rest = tail;
        out.push(match b {
            b'-' => b'/',
            b'\\' => {
                let hex = tail.strip_prefix(b"x")?.get(..2)?;
                rest = &tail[3..];
                let hex = std::str::from_utf8(hex).ok()?;
                hex.bytes().all(|b| b.is_ascii_hexdigit()).then_some(())?;
                u8::from_str_radix(hex, 16).ok()?
            }
            _ => b,
        });
    }
    Some(out)
}

/// What a person means by a word: the name of a unit, a path, or a name without its type.
#[derive(Debug, PartialEq, Eq)]
pub struct Meant {
    pub name: String,
    /// The word as it had to be escaped, still without a type.
    pub escaped: Option<String>,
}

/// The name of the unit that a word means, with `kind` where it names no type.
pub fn meant(word: &str, kind: &str) -> Meant {
    let fine = |name: String| Meant {
        name,
        escaped: None,
    };
    let typed = |text: &str| {
        text.rsplit_once('.')
            .is_some_and(|(_, kind)| TYPES.contains(&kind))
    };
    if word.starts_with('/') {
        let device = word.starts_with("/dev/");
        let kind = if device { "device" } else { "mount" };
        return fine(escape_path(word.as_bytes()) + "." + kind);
    }
    let mut name = String::new();
    let mut escaped = false;
    for &b in word.as_bytes() {
        match b {
            b'/' => name.push('-'),
            _ if plain(b) || b == b'@' => {
                name.push(char::from(b));
                continue;
            }
            _ => name += &format!("\\x{b:02x}"),
        }
        escaped = true;
    }
    let escaped = escaped.then(|| name.clone());
    if !typed(&name) {
        name = name + "." + kind;
    }
    Meant { name, escaped }
}
