//! Capability identifiers and order follow the terminfo(5) tables.
//! Values, aliases, search paths, and descriptions remain byte strings.
#![forbid(unsafe_code)]
use std::{
    collections::BTreeMap,
    env,
    ffi::{OsStr, OsString},
    fs,
    io::{self, Write},
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    process::ExitCode,
    sync::OnceLock,
};
mod binary;
mod expand;
mod explain;
mod infocmp;
mod query;
mod scan;
mod source;
mod sources;
mod termcap;
mod toe;
mod tools;
pub use expand::{expand, parameters, Parameter};
pub use query::Capability;
pub use source::unpadded;
pub use tools::command;

#[derive(Default, Clone, Debug, PartialEq)]
pub struct Entry {
    names: Vec<u8>,
    caps: BTreeMap<Vec<u8>, Value>,
    uses: Vec<Vec<u8>>,
    cancel: Vec<Vec<u8>>,
    /// The kind of a capability that no table names and that is canceled, or
    /// that a compiled entry names without a value.
    named: BTreeMap<Vec<u8>, usize>,
}
#[derive(Clone, Debug, PartialEq)]
enum Value {
    Flag,
    Number(i32),
    Text(Vec<u8>),
}
impl Value {
    fn kind(&self) -> usize {
        match self {
            Self::Flag => 0,
            Self::Number(_) => 1,
            Self::Text(_) => 2,
        }
    }
}
struct Name {
    kind: usize,
    index: usize,
    short: &'static [u8],
    cap: &'static [u8],
    long: &'static [u8],
    /// The older systems that had it: SVr1, Ultrix, HP, AIX, and BSD, each by
    /// its first letter. P marks a string that takes parameters.
    subsets: &'static [u8],
}
impl Name {
    /// Its name in a termcap description. Only a listing for an older system
    /// (-R HP and -R AIX) prints these under their terminfo names.
    fn termcap(&self) -> &'static [u8] {
        match self.short {
            b"meml" => b"ml",
            b"memu" => b"mu",
            b"box1" => b"bx",
            _ => self.cap,
        }
    }
}
fn catalog() -> &'static [Name] {
    static TABLE: OnceLock<Vec<Name>> = OnceLock::new();
    TABLE.get_or_init(|| {
        include_str!("names.tsv")
            .lines()
            .map(|row| {
                let f: Vec<_> = row.split('\t').collect();
                Name {
                    kind: match f[0] {
                        "flag" => 0,
                        "num" => 1,
                        _ => 2,
                    },
                    index: f[1].parse().unwrap(),
                    short: f[2].as_bytes(),
                    cap: f[3].as_bytes(),
                    long: f[4].as_bytes(),
                    subsets: f[5].as_bytes(),
                }
            })
            .collect()
    })
}
fn find(key: &[u8]) -> Option<&'static Name> {
    catalog().iter().find(|s| s.short == key)
}
fn bad() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid terminal description")
}
/// The places of a list, with colons between them. The colon of a compiled
/// entry (`hex:` or `b64:`) is its own.
fn places(list: &OsStr) -> Vec<PathBuf> {
    let mut places: Vec<Vec<u8>> = Vec::new();
    for part in list.as_bytes().split(|&c| c == b':') {
        match places.last_mut() {
            Some(last) if last == b"hex" || last == b"b64" => last.extend([b":", part].concat()),
            _ => places.push(part.to_vec()),
        }
    }
    let named = places.iter().filter(|p| !p.is_empty());
    named.map(|p| OsStr::from_bytes(p).into()).collect()
}
/// Where to look for a description: directories, and entries themselves.
fn roots() -> Vec<PathBuf> {
    env::var_os("TERMINFO")
        .map(PathBuf::from)
        .into_iter()
        .chain(env::var_os("HOME").map(|h| PathBuf::from(h).join(".terminfo")))
        .chain(
            env::var_os("TERMINFO_DIRS")
                .iter()
                .flat_map(|list| places(list)),
        )
        .chain(["/etc/terminfo", "/lib/terminfo", "/usr/share/terminfo"].map(PathBuf::from))
        .collect()
}
/// The places of roots() that are there, each one once.
fn databases() -> Vec<PathBuf> {
    let mut places: Vec<PathBuf> = Vec::new();
    for p in roots() {
        let held = entry_in(p.as_os_str().as_bytes()).is_some();
        if (held || p.exists()) && !places.contains(&p) {
            places.push(p);
        }
    }
    places
}
fn safe(n: &[u8]) -> io::Result<()> {
    if n.is_empty() || n[0] == b'.' || n.contains(&b'/') || n.contains(&0) {
        Err(bad())
    } else {
        Ok(())
    }
}
fn unknown() -> io::Error {
    io::Error::new(io::ErrorKind::NotFound, "unknown terminal type")
}
/// The compiled entry that TERMINFO, or a place in TERMINFO_DIRS, may hold
/// itself, as `tic -I -Q` prints it: in hexadecimal, or in base64 with either of
/// its alphabets and with its padding. White space may stand anywhere.
fn entry_in(value: &[u8]) -> Option<Entry> {
    let (form, text) = value.split_at_checked(4)?;
    if form != b"hex:" && form != b"b64:" {
        return None;
    }
    let text: Vec<u8> = text
        .iter()
        .copied()
        .filter(|c| !c.is_ascii_whitespace())
        .collect();
    let mut data = Vec::new();
    if form == b"hex:" {
        for pair in text.chunks(2) {
            let digit = |i: usize| char::from(*pair.get(i)?).to_digit(16);
            data.push((digit(0)? << 4 | digit(1)?) as u8);
        }
    } else {
        for group in text.chunks(4) {
            let padding = group.iter().rev().take_while(|&&c| c == b'=').count();
            if group.len() < 4 || padding > 2 {
                return None;
            }
            let mut n = 0u32;
            for &c in &group[..4 - padding] {
                let digit = match c {
                    b'A'..=b'Z' => c - b'A',
                    b'a'..=b'z' => c - b'a' + 26,
                    b'0'..=b'9' => c - b'0' + 52,
                    b'+' | b'-' => 62,
                    b'/' | b'_' => 63,
                    _ => return None,
                };
                n = n << 6 | u32::from(digit);
            }
            n <<= 6 * padding;
            data.extend(&n.to_be_bytes()[1..4 - padding]);
        }
    }
    Entry::decode(&data).ok()
}
/// A name that cannot be a database file (empty, hidden, or with a slash)
/// names no terminal, so it is reported as unknown like any other.
fn lookup(n: &[u8], root: Option<&Path>) -> io::Result<(Entry, PathBuf)> {
    safe(n).map_err(|_| unknown())?;
    for base in root.map_or_else(roots, |p| vec![p.to_owned()]) {
        let held = entry_in(base.as_os_str().as_bytes()).filter(|_| root.is_none());
        if let Some(e) = held {
            if e.names.split(|&c| c == b'|').any(|name| name == n) {
                return Ok((e, "$TERMINFO".into()));
            }
            continue;
        }
        for dir in [
            OsStr::from_bytes(&n[..1]).to_owned(),
            format!("{:02x}", n[0]).into(),
        ] {
            let p = base.join(dir).join(OsStr::from_bytes(n));
            match fs::read(&p) {
                Ok(b) => return Ok((Entry::decode(&b)?, p)),
                // A system database can be outside the process's readable
                // tree. Continue searching unless the caller selected this
                // directory explicitly with -A or -B.
                Err(e)
                    if e.kind() == io::ErrorKind::NotFound
                        || (root.is_none()
                            && matches!(
                                e.kind(),
                                io::ErrorKind::PermissionDenied | io::ErrorKind::InvalidFilename
                            )) =>
                {
                    continue;
                }
                Err(e) => return Err(e),
            }
        }
    }
    Err(unknown())
}
impl Entry {
    /// What kind a name is that has no value here.
    fn kind_of(&self, name: &[u8]) -> usize {
        let named = || self.named.get(name).copied().unwrap_or(2);
        find(name).map_or_else(named, |k| k.kind)
    }
    fn id(&self) -> &[u8] {
        self.names.split(|&c| c == b'|').next().unwrap()
    }
    fn aliases(&self) -> impl Iterator<Item = &[u8]> {
        let mut parts = self.names.split(|&c| c == b'|');
        if self.names.contains(&b'|') {
            parts.next_back();
        }
        parts
    }
    pub fn load(term: &OsStr) -> io::Result<Self> {
        match lookup(term.as_bytes(), None) {
            Ok((e, _)) => Ok(e),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                let Some(name) = term.to_str() else {
                    return Err(e);
                };
                let Some(builtin) = bu_screen::entry(name) else {
                    return Err(e);
                };
                let mut entry = Self {
                    names: [term.as_bytes(), builtin.name.as_bytes()].join(&b'|'),
                    ..Self::default()
                };
                entry.caps.insert(b"cols".to_vec(), Value::Number(80));
                if builtin.colors > 0 {
                    let colors = Value::Number(builtin.colors.into());
                    entry.caps.insert(b"colors".to_vec(), colors);
                }
                entry.caps.insert(b"am".to_vec(), Value::Flag);
                if name != "dumb" {
                    let rows = Value::Number(builtin.rows.into());
                    entry.caps.insert(b"lines".to_vec(), rows);
                    for k in catalog() {
                        let code = std::str::from_utf8(k.short).unwrap();
                        if let Some((_, _, v)) = bu_screen::capability(code, b"\x1b[H\x1b[2J") {
                            if let Some(t) = bu_screen::template(name, code, v) {
                                entry.caps.insert(k.short.to_vec(), Value::Text(t.to_vec()));
                            }
                        }
                    }
                }
                for (key, text) in builtin.extra {
                    let text = Value::Text(text.to_vec());
                    entry.caps.insert(key.as_bytes().to_vec(), text);
                }
                Ok(entry)
            }
            Err(e) => Err(e),
        }
    }
    pub fn text(&self, key: &str) -> Option<&[u8]> {
        match self.caps.get(key.as_bytes())? {
            Value::Text(s) => Some(s),
            _ => None,
        }
    }
    pub fn columns(&self) -> usize {
        match self.caps.get(b"cols".as_slice()) {
            Some(Value::Number(n)) if *n > 0 => *n as usize,
            _ => 80,
        }
    }
}
