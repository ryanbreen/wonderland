//! The hosts that asked for TLS in every request (RFC 6797), and the file that
//! remembers them, `~/.wget-hsts`.
use super::*;
use std::{cell::RefCell, os::unix::fs::PermissionsExt};

const HEAD: &str = "# HSTS 1.0 Known Hosts database for GNU Wget.\n\
                    # Edit at your own risk.\n\
                    # <hostname>\t<port>\t<incl. subdomains>\t<created>\t<max-age>\n";

/// The hosts, in the order in which the original writes them to the file. Many
/// files with hosts in many orders show it as that of a hash table with linear
/// probing.
struct Hosts {
    slots: Vec<Option<(Vec<u8>, Host)>>,
    count: usize,
}
impl Default for Hosts {
    fn default() -> Self {
        Self::sized(13)
    }
}
impl Hosts {
    fn sized(size: usize) -> Self {
        Self {
            slots: (0..size).map(|_| None).collect(),
            count: 0,
        }
    }
    /// Where a host is, or where there is room for it.
    fn slot(&self, name: &[u8]) -> usize {
        let hash = |sum: u32, b: &u8| sum.wrapping_mul(31).wrapping_add((*b).into());
        let mut at = name.iter().fold(0, hash) as usize % self.slots.len();
        while matches!(&self.slots[at], Some((own, _)) if own != name) {
            at = (at + 1) % self.slots.len();
        }
        at
    }
    fn get(&self, name: &[u8]) -> Option<&Host> {
        self.slots[self.slot(name)].as_ref().map(|(_, host)| host)
    }
    fn insert(&mut self, name: Vec<u8>, host: Host) {
        let mut at = self.slot(&name);
        if self.slots[at].is_none() {
            let size = self.slots.len();
            if (self.count + 1) * 4 > size * 3 {
                let size = match size {
                    13 => 29,
                    29 => 59,
                    59 => 149,
                    149 => 347,
                    347 => 787,
                    787 => 1777,
                    size => size * 2 + 1,
                };
                self.rebuild(size, |_, _| true);
                at = self.slot(&name);
            }
            self.count += 1;
        }
        self.slots[at] = Some((name, host));
    }
    /// Keep the hosts that `keep` wants, in a table of this size.
    fn rebuild(&mut self, size: usize, keep: impl Fn(&[u8], &Host) -> bool) {
        for (name, host) in std::mem::replace(self, Self::sized(size))
            .slots
            .into_iter()
            .flatten()
        {
            if keep(&name, &host) {
                self.insert(name, host);
            }
        }
    }
}

#[derive(Clone)]
struct Host {
    /// Zero stands for the port of the scheme.
    port: u16,
    below: bool,
    created: i64,
    age: i64,
}
#[derive(Default)]
struct Known {
    hosts: Hosts,
    changed: bool,
    /// No store, for --no-hsts or a file that cannot be used.
    off: bool,
    name: Option<std::path::PathBuf>,
}
#[derive(Default)]
pub(super) struct Store(RefCell<Known>);

fn numeric(host: &[u8]) -> bool {
    host.contains(&b':') || bu_inet::parse_ip(host).is_some()
}
fn read(text: &[u8]) -> Hosts {
    let mut hosts = Hosts::default();
    for line in text.split(|b| *b == b'\n') {
        let Ok(line) = std::str::from_utf8(line) else {
            continue;
        };
        let words: Vec<&str> = line.split_ascii_whitespace().collect();
        let [host, port, below, created, age] = words[..] else {
            continue;
        };
        if host.starts_with('#') {
            continue;
        }
        let (Ok(port), Ok(created), Ok(age)) = (port.parse(), created.parse(), age.parse()) else {
            continue;
        };
        let below = below == "1";
        let host = host.to_ascii_lowercase().into_bytes();
        hosts.insert(
            host,
            Host {
                port,
                below,
                created,
                age,
            },
        );
    }
    hosts
}
fn current(host: &Host, now: i64) -> bool {
    host.created <= now && host.created.saturating_add(host.age) >= now
}

impl Options {
    /// Read the file, for a run that can need it.
    pub fn open_hsts(&self) {
        let mut known = self.hsts.0.borrow_mut();
        let name = match &self.hsts_file {
            _ if self.no_hsts => None,
            Some(name) => Some(name.into()),
            None => options::home(".wget-hsts"),
        };
        known.off = name.is_none();
        let Some(name) = name else {
            return;
        };
        if let Ok(about) = std::fs::metadata(&name) {
            // Anyone who can write to it could turn TLS off or on.
            let text = std::fs::read(&name)
                .ok()
                .filter(|_| about.is_file() && about.permissions().mode() & 0o2 == 0);
            match text {
                Some(text) => known.hosts = read(&text),
                None => {
                    known.off = true;
                    let name = name.display();
                    self.note(format_args!(
                        "Will not apply HSTS. The HSTS database must be a regular and \
                         non-world-writable file.\n\
                         ERROR: could not open HSTS store at '{name}'. HSTS will be disabled.\n"
                    ));
                }
            }
        }
        known.name = Some(name);
    }
    /// Turn a URL into one with TLS, if its host asked for that.
    pub fn secured(&self, url: &mut Url) -> bool {
        let known = self.hsts.0.borrow();
        if known.off || url.scheme != Scheme::Http || numeric(&url.host) {
            return false;
        }
        let now = now();
        let port = if url.port == 80 { 0 } else { url.port };
        let mut name = &url.host[..];
        let mut own = true;
        loop {
            let found = known.hosts.get(name);
            let found = found.filter(|h| h.port == port && current(h, now) && (own || h.below));
            if found.is_some() {
                break;
            }
            match name.iter().position(|b| *b == b'.') {
                Some(at) => name = &name[at + 1..],
                None => return false,
            }
            own = false;
        }
        url.scheme = Scheme::Https;
        if url.port == 80 {
            url.port = 443;
        }
        true
    }
    /// Take the field of a reply that came over TLS.
    pub fn learn(&self, url: &Url, reply: &bu_http::Response) {
        let mut known = self.hsts.0.borrow_mut();
        if known.off || url.scheme != Scheme::Https || numeric(&url.host) {
            return;
        }
        let Some(field) = reply.header(b"Strict-Transport-Security") else {
            return;
        };
        let (mut age, mut below) = (None, false);
        for part in field.split(|b| *b == b';') {
            let (key, value) = split(part.trim_ascii(), b'=');
            let key = key.trim_ascii();
            if key.eq_ignore_ascii_case(b"max-age") {
                let digits = value.trim_ascii();
                let digits = digits.strip_prefix(b"\"").unwrap_or(digits);
                let digits = digits.strip_suffix(b"\"").unwrap_or(digits);
                age = std::str::from_utf8(digits)
                    .ok()
                    .and_then(|s| s.parse::<i64>().ok());
            }
            below |= key.eq_ignore_ascii_case(b"includeSubDomains");
        }
        let Some(age) = age.filter(|age| *age >= 0) else {
            return;
        };
        known.changed = true;
        if age == 0 {
            let size = known.hosts.slots.len();
            known.hosts.rebuild(size, |name, _| name != url.host);
            return;
        }
        let port = if url.port == 443 { 0 } else { url.port };
        let created = now();
        known.hosts.insert(
            url.host.clone(),
            Host {
                port,
                below,
                created,
                age,
            },
        );
    }
    /// Write the file, if this run learned anything.
    pub fn save_hsts(&self) {
        let known = self.hsts.0.borrow();
        let Some(name) = known.name.as_ref().filter(|_| known.changed && !known.off) else {
            return;
        };
        // Another run can have learned of other hosts since.
        let mut hosts = std::fs::read(name)
            .map(|text| read(&text))
            .unwrap_or_default();
        let now = now();
        for (host, about) in known.hosts.slots.iter().flatten() {
            hosts.insert(host.clone(), about.clone());
        }
        let mut text = HEAD.as_bytes().to_vec();
        for (host, about) in hosts.slots.iter().flatten() {
            if current(about, now) {
                text.extend(host);
                let Host {
                    port,
                    below,
                    created,
                    age,
                } = about;
                let below = u8::from(*below);
                text.extend(format!("\t{port}\t{below}\t{created}\t{age}\n").bytes());
            }
        }
        let _ = std::fs::write(name, text);
    }
}

#[test]
fn order_of_the_file() {
    let order = |names: &str| {
        let mut hosts = Hosts::default();
        for name in names.split(' ') {
            let host = Host {
                port: 0,
                below: false,
                created: 0,
                age: 1,
            };
            hosts.insert(name.into(), host);
        }
        let names = hosts.slots.into_iter().flatten().map(|(name, _)| name);
        String::from_utf8(names.collect::<Vec<_>>().join(&b' ')).unwrap()
    };
    // The orders that the original gives.
    for (given, want) in [
        (
            "raw.githubusercontent.com cdnjs.cloudflare.com hsts.test",
            "hsts.test raw.githubusercontent.com cdnjs.cloudflare.com",
        ),
        (
            "ba ca da ea fa ga ha hsts.test",
            "hsts.test ga ba ea ha ca fa da",
        ),
        (
            "a b c d e f g h i j k l m n o p q r s t u v w x y z hsts.test",
            "v w x y z hsts.test a b c d e f g h i j k l m n o p q r s t u",
        ),
    ] {
        assert_eq!(order(given), want);
    }
}
