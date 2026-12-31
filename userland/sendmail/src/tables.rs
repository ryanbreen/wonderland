//! The tables of addresses in /etc/mail: mailertable says which way the mail of a domain takes,
//! virtusertable whom an address of this host stands for, and genericstable what the senders in a
//! header are called elsewhere.
use crate::{
    address::{names, unquoted, unread},
    message::addresses,
    relay::Reply,
    settings::{Settings, MAILERS},
    shown,
};
use std::{
    cell::{Cell, OnceCell},
    collections::BTreeMap,
    fs,
    io::{self, BufRead},
    path::{Path, PathBuf},
};

/// How many lines of virtusertable can lead from one to the next.
const STEPS: usize = 50;
/// How often a table is searched from its start before its lines are put in order. Most clients
/// send one message, and to put a large table in order takes longer than some searches.
const LOOKS: u32 = 24;

/// The names of a class: words of the configuration (C), and files (F), each with whether it may
/// be absent.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Class {
    pub names: Vec<Vec<u8>>,
    pub lists: Vec<(PathBuf, bool)>,
}
impl Class {
    /// The names, those of a usual file too, and why there can be more.
    pub fn read(&self, usual: Option<&Path>) -> (Vec<Vec<u8>>, Result<(), Reply>) {
        let (mut text, mut all) = usual.map_or((Vec::new(), Ok(())), names);
        for (path, optional) in &self.lists {
            match fs::read(path) {
                Ok(more) => text = [&text[..], b"\n", &more].concat(),
                Err(_) if *optional => {}
                Err(e) => all = all.and(Err(unread(path, &e))),
            }
        }
        let mut found: Vec<_> = text
            .split(|&b| b == b'\n')
            .map(|line| line.split(|&b| b == b'#').next().unwrap_or_default())
            .map(|line| line.trim_ascii().to_vec())
            .filter(|line| !line.is_empty())
            .collect();
        found.extend(self.names.iter().cloned());
        (found, all)
    }
}

/// The file of a table, if a line of the configuration names one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Source {
    File(PathBuf, bool),
    /// One that is no file.
    Other(String),
}

/// The lines of one file.
#[derive(Debug, Default)]
struct Table {
    text: Vec<u8>,
    looks: Cell<u32>,
    /// Each key in small letters, with its value.
    lines: OnceCell<BTreeMap<Vec<u8>, Vec<u8>>>,
}
impl Table {
    fn read(source: &Option<Source>, usual: &str) -> Result<Self, Reply> {
        let (path, optional) = match source {
            None => (Path::new(usual), true),
            Some(Source::File(path, optional)) => (path.as_path(), *optional),
            Some(Source::Other(kind)) => {
                return Err(Reply::ours(451, &format!("4.3.5 {usual}: no tables of the kind {kind} here")));
            }
        };
        match fs::read(path) {
            Ok(text) => Ok(Self::new(text)),
            Err(e) if optional && e.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(unread(path, &e)),
        }
    }
    fn new(text: Vec<u8>) -> Self {
        Self {
            text,
            ..Self::default()
        }
    }
    /// The lines that have a key.
    fn each(&self) -> impl Iterator<Item = &[u8]> {
        let mut rest = &self.text[..];
        let next = move || {
            let line = rest;
            let size = rest.skip_until(b'\n').ok().filter(|&size| size > 0)?;
            Some(line[..size].strip_suffix(b"\n").unwrap_or(&line[..size]))
        };
        let has_key = |line: &&[u8]| line.first().is_some_and(|b| *b != b'#' && !b.is_ascii_whitespace());
        std::iter::from_fn(next).filter(has_key)
    }
    /// The number and the value of the first of these keys that has a line. The first line with a
    /// key counts.
    fn first<K: AsRef<[u8]>>(&self, keys: &[K]) -> Option<(usize, &[u8])> {
        if self.looks.get() >= LOOKS {
            let lines = self.lines.get_or_init(|| {
                let mut lines = BTreeMap::new();
                for line in self.each() {
                    let end = line.iter().position(u8::is_ascii_whitespace).unwrap_or(line.len());
                    let value = || line[end..].trim_ascii().to_vec();
                    lines.entry(line[..end].to_ascii_lowercase()).or_insert_with(value);
                }
                lines
            });
            let find = |key: &K| lines.get(&key.as_ref().to_ascii_lowercase());
            return keys.iter().enumerate().find_map(|(at, key)| Some((at, &find(key)?[..])));
        }
        self.looks.set(self.looks.get() + 1);
        let mut found = None;
        let mut left = keys;
        for line in self.each() {
            let is = |key: &K| {
                let key = key.as_ref();
                line.get(key.len()).is_none_or(u8::is_ascii_whitespace)
                    && line.get(..key.len()).is_some_and(|start| start.eq_ignore_ascii_case(key))
                    && !key.iter().any(u8::is_ascii_whitespace)
            };
            if let Some(at) = left.iter().position(is) {
                found = Some((at, line[left[at].as_ref().len()..].trim_ascii()));
                // Only what counts more can take its place.
                left = &left[..at];
                if at == 0 {
                    break;
                }
            }
        }
        found
    }
    /// The value of the first of these keys that has one, with the parts of the key in the place
    /// of %1, %2, and so on.
    fn find<'a, K: AsRef<[u8]>>(&self, keys: &[K], parts: impl Fn(usize) -> Vec<&'a [u8]>) -> Option<Vec<u8>> {
        let (at, value) = self.first(keys)?;
        let (key, parts) = (keys[at].as_ref(), parts(at));
        let mut out = Vec::with_capacity(value.len());
        let mut bytes = value.iter();
        while let Some(&b) = bytes.next() {
            match (b, bytes.as_slice().first()) {
                (b'%', Some(b'%')) => out.push(b'%'),
                (b'%', Some(b'0')) => out.extend(key),
                (b'%', Some(n @ b'1'..=b'9')) => {
                    out.extend(*parts.get(usize::from(n - b'1')).unwrap_or(&&b""[..]));
                }
                _ => {
                    out.push(b);
                    continue;
                }
            }
            bytes.next();
        }
        Some(out)
    }
}

/// The way that mailertable gives a domain.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Way {
    /// To the account or the alias of this host with this name.
    Here(Vec<u8>),
    There(There),
}
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct There {
    /// The mailer, and its hosts as the table names them.
    pub mailer: Vec<u8>,
    pub place: Vec<u8>,
    /// Each of the hosts, and whether the name servers say who takes its mail.
    pub hosts: Vec<(Vec<u8>, bool)>,
    pub port: Option<Vec<u8>>,
}

/// All three, or why one of them cannot be read, which matters only for the mail that it is about.
pub struct Tables {
    ways: Result<Table, Reply>,
    people: Result<Table, Reply>,
    /// The domains of the class VirtHost.
    pub hosts: Vec<Vec<u8>>,
    senders: Result<Table, Reply>,
    /// The domains of the class G.
    domains: Vec<Vec<u8>>,
    ports: BTreeMap<Vec<u8>, Vec<u8>>,
}

impl Tables {
    pub fn read(set: &Settings) -> Self {
        let (hosts, all) = set.hosts.read(None);
        let people = Table::read(&set.tables[1], "/etc/mail/virtusertable");
        let (domains, whole) = set.domains.read(None);
        let senders = Table::read(&set.tables[2], "/etc/mail/genericstable");
        Self {
            ways: Table::read(&set.tables[0], "/etc/mail/mailertable"),
            people: people.and_then(|table| all.map(|()| table)),
            hosts,
            senders: senders.and_then(|table| whole.map(|()| table)),
            domains,
            ports: set.ports.clone(),
        }
    }

    /// Whom an address stands for, at the end of all the lines that lead from one to the next, if
    /// there is a line for it at all. `own` tells the names of this host.
    pub fn person(&self, address: &[u8], own: impl Fn(&[u8]) -> bool) -> Result<Option<Vec<u8>>, Reply> {
        let mut seen = Vec::new();
        let mut last = address.to_vec();
        while let Some(next) = self.step(&last, &own)? {
            seen.push(last.to_ascii_lowercase());
            if seen.len() > STEPS || seen.contains(&next.to_ascii_lowercase()) {
                let text = format!("5.3.5 virtusertable leads {} in a circle", shown(address));
                return Err(Reply::ours(554, &text));
            }
            last = next;
        }
        Ok((!seen.is_empty()).then_some(last))
    }

    fn step(&self, address: &[u8], own: &impl Fn(&[u8]) -> bool) -> Result<Option<Vec<u8>>, Reply> {
        let Some((name, domain)) = split(address) else {
            return Ok(None);
        };
        if !own(domain) && !has(&self.hosts, domain) {
            return Ok(None);
        }
        let table = self.people.as_ref().map_err(Clone::clone)?;
        let name = simple(name);
        let (user, detail) = detail(&name);
        let parts = [user, detail.unwrap_or_default(), &name[user.len()..]];
        let mut keys = variants(&name, domain);
        if let Some(detail) = detail {
            if !detail.is_empty() {
                keys.push([b"++@", domain].concat());
            }
            keys.push([b"+*@", domain].concat());
        }
        keys.push([b"@", domain].concat());
        let Some(value) = table.find(&keys, |_| parts.to_vec()) else {
            return Ok(None);
        };
        if let Some(text) = refusal(&value) {
            return Err(text);
        }
        one(&value, "virtusertable", address).map(Some)
    }

    /// The way of the mail for an address of another host, if the table has one.
    pub fn way(&self, address: &[u8]) -> Result<Option<Way>, Reply> {
        let Some((name, domain)) = split(address).filter(|(_, domain)| !domain.starts_with(b"[")) else {
            return Ok(None);
        };
        let table = self.ways.as_ref().map_err(Clone::clone)?;
        // The domain, what follows each of its dots, and all others.
        let dots = domain.iter().enumerate().filter(|&(at, &b)| b == b'.' && at > 0);
        let mut keys = vec![domain];
        keys.extend(dots.map(|(at, _)| &domain[at..]));
        keys.push(b".");
        let value = table.find(&keys, |at| match at {
            0 => Vec::new(),
            _ if at + 1 == keys.len() => vec![domain],
            _ => vec![&domain[..domain.len() - keys[at].len()]],
        });
        let Some(value) = value else {
            return Ok(None);
        };
        if let Some(text) = refusal(&value) {
            return Err(text);
        }
        let wrong = |what: &str| Reply::ours(451, &format!("4.3.5 mailertable: {what} for {}", shown(domain)));
        // A line without a mailer is none, as with the original.
        let Some(colon) = value.iter().position(|&b| b == b':') else {
            return Ok(None);
        };
        let (mailer, place) = (&value[..colon], value[colon + 1..].trim_ascii());
        if mailer == b"local" {
            return Ok(Some(Way::Here(if place.is_empty() { name } else { place }.to_vec())));
        }
        if !MAILERS.contains(&mailer) {
            return Err(wrong(&format!("the mailer {} is not here", shown(mailer))));
        }
        Ok(Some(Way::There(There {
            mailer: mailer.to_vec(),
            place: place.to_vec(),
            hosts: hops(place).ok_or_else(|| wrong("a wrong host"))?,
            port: self.ports.get(mailer).cloned(),
        })))
    }

    /// The address that a sender of a header has elsewhere, if it has another one there.
    pub fn sender(&self, address: &[u8], host: &[u8]) -> Result<Option<Vec<u8>>, Reply> {
        let (name, domain) = match split(address) {
            Some((name, domain)) if has(&self.domains, domain) => (name, Some(domain)),
            Some(_) => return Ok(None),
            None => (address, None),
        };
        let table = self.senders.as_ref().map_err(Clone::clone)?;
        let name = simple(name);
        let detail = detail(&name).1.unwrap_or_default();
        let mut keys = domain.map(|domain| variants(&name, domain)).unwrap_or_default();
        let all = domain.map(|domain| {
            keys.push([b"@", domain].concat());
            keys.len() - 1
        });
        keys.extend(variants(&name, b"").into_iter().map(|mut key| {
            key.pop();
            key
        }));
        let part = |at| vec![if Some(at) == all { &name[..] } else { detail }];
        let Some(value) = table.find(&keys, part) else {
            return Ok(None);
        };
        let found = one(&value, "genericstable", address)?;
        Ok(Some(match split(&found) {
            Some(_) => found,
            None => [&found, &b"@"[..], host].concat(),
        }))
    }
}

/// The name and the domain of an address that has one.
fn split(address: &[u8]) -> Option<(&[u8], &[u8])> {
    let at = address.iter().rposition(|&b| b == b'@')?;
    // One in quotes belongs to the name.
    let (name, domain) = (&address[..at], &address[at + 1..]);
    (!domain.contains(&b'"')).then_some((name, domain))
}
fn has(names: &[Vec<u8>], domain: &[u8]) -> bool {
    names.iter().any(|name| name.eq_ignore_ascii_case(domain))
}
/// A name without the quotes that it does not need.
fn simple(name: &[u8]) -> Vec<u8> {
    let inner = unquoted(name);
    let fine = |b: &u8| b.is_ascii_alphanumeric() || b"!#$%&'*+-/=?^_`{|}~.".contains(b) || *b >= 0x80;
    if inner.iter().all(fine) {
        inner
    } else {
        name.to_vec()
    }
}
/// The user of a name, and what follows the first plus sign, if there is one.
fn detail(name: &[u8]) -> (&[u8], Option<&[u8]>) {
    match name.iter().position(|&b| b == b'+').filter(|_| !name.starts_with(b"\"")) {
        Some(at) => (&name[..at], Some(&name[at + 1..])),
        None => (name, None),
    }
}
/// The keys that a name has at a domain, the closest one first. After a plus sign, another one
/// stands for some detail, and an asterisk for any, or none.
fn variants(name: &[u8], domain: &[u8]) -> Vec<Vec<u8>> {
    let key = |name: &[u8], more: &[u8]| [name, more, b"@", domain].concat();
    let mut keys = vec![key(name, b"")];
    if let (user @ [_, ..], Some(detail)) = detail(name) {
        if !detail.is_empty() {
            keys.push(key(user, b"++"));
        }
        keys.extend([key(user, b"+*"), key(user, b"")]);
    }
    keys
}

/// The one address that a line leads to.
fn one(value: &[u8], table: &str, address: &[u8]) -> Result<Vec<u8>, Reply> {
    let value = value.trim_ascii();
    if value.starts_with(b"|") || value.starts_with(b"\"|") {
        return Err(Reply::ours(550, "5.7.1 Cannot mail directly to programs"));
    }
    if value.starts_with(b"/") {
        return Err(Reply::ours(550, "5.7.1 Cannot mail directly to files"));
    }
    let mut found = Vec::new();
    let fine = addresses(value, &mut found).is_ok() && found.len() == 1;
    let odd = |b: &u8| *b < b' ' || *b == 127;
    found
        .pop()
        .filter(|one| fine && !one.starts_with(b"@") && !one.ends_with(b"@") && !one.iter().any(odd))
        .ok_or_else(|| Reply::ours(553, &format!("5.1.3 {table} has a wrong address for {}", shown(address))))
}

/// The hosts of a mailer, with colons between them. Those in brackets have no MX records.
fn hops(text: &[u8]) -> Option<Vec<(Vec<u8>, bool)>> {
    let mut out = Vec::new();
    let mut rest = text;
    loop {
        let (host, records, after) = if let Some(inner) = rest.strip_prefix(b"[") {
            let end = inner.iter().position(|&b| b == b']')?;
            let host = &inner[..end];
            (host.strip_prefix(b"IPv6:").unwrap_or(host), false, &inner[end + 1..])
        } else {
            let end = rest.iter().position(|&b| b == b':').unwrap_or(rest.len());
            (&rest[..end], true, &rest[end..])
        };
        let odd = |b: &u8| !b.is_ascii_graphic() || b"[]@%!$/,;".contains(b);
        if host.is_empty() || host.iter().any(odd) {
            return None;
        }
        out.push((host.to_vec(), records));
        match after {
            [] => return Some(out),
            [b':', more @ ..] => rest = more,
            _ => return None,
        }
    }
}

/// What a line with `error:` answers: a status and a colon, or a word for one, then a code, and
/// then the text.
fn refusal(value: &[u8]) -> Option<Reply> {
    let text = String::from_utf8_lossy(value);
    let rest = text.get(..6).filter(|tag| tag.eq_ignore_ascii_case("error:")).map(|_| text[6..].trim())?;
    let is_status = |word: &str| word.split('.').count() == 3 && word.bytes().all(|b| b.is_ascii_digit() || b == b'.');
    let (status, rest) = match rest.split_once(':') {
        Some((head, tail)) if is_status(head) => (Some(head), tail.trim()),
        _ => (None, rest),
    };
    let (word, tail) = rest.split_once(' ').unwrap_or((rest, ""));
    let code = |word: &str| word.parse::<u16>().ok().filter(|code| (400..=599).contains(code));
    let named = [
        ("nouser", 550),
        ("nohost", 550),
        ("usage", 553),
        ("unavailable", 553),
        ("protocol", 554),
        ("config", 554),
        ("tempfail", 451),
    ];
    let named = named.iter().find(|(name, _)| status.is_none() && name.eq_ignore_ascii_case(word));
    let (usual, rest) = match named {
        Some((_, code)) => (*code, tail.trim()),
        // Another word there says nothing here.
        None if status.is_none() && code(word).is_none() && !tail.is_empty() => (553, tail.trim()),
        None => (553, rest),
    };
    let (word, tail) = rest.split_once(' ').unwrap_or((rest, ""));
    let plain = if code(word).is_none() && usual == 553 { "3.0" } else { "0.0" };
    let (code, words) = code(word).map_or((usual, rest), |code| (code, tail));
    let words = words.trim().trim_matches('"');
    let class = code / 100;
    let has = words.split(' ').next().is_some_and(is_status);
    let status = status.filter(|status| status.starts_with(&class.to_string()));
    let words = if words.is_empty() { "refused" } else { words };
    Some(Reply::ours(code, &match status {
        _ if has => words.to_string(),
        Some(status) => format!("{status} {words}"),
        None => format!("{class}.{plain} {words}"),
    }))
}

#[cfg(test)]
#[path = "tables_tests.rs"]
mod tests;
