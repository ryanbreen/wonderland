//! The hosts that asked for TLS in every request (RFC 6797), and the file that
//! remembers them, `~/.wget-hsts`.
use super::{table::Table, *};
use std::{
    cell::RefCell,
    os::{fd::AsRawFd, unix::fs::PermissionsExt},
};

const HEAD: &str = "# HSTS 1.0 Known Hosts database for Wget (Wonderland).\n\
                    # Edit at your own risk.\n\
                    # <hostname>\t<port>\t<incl. subdomains>\t<created>\t<max-age>\n";

#[derive(Clone)]
struct Host {
    below: bool,
    created: i64,
    age: i64,
}
#[derive(Default)]
struct Known {
    hosts: Table<Host>,
    /// What this run learned, in order. None is a host that wants no TLS any more.
    learned: Vec<(Vec<u8>, Option<Host>)>,
    /// No store, for --no-hsts or a file that cannot be used.
    off: bool,
    name: Option<std::path::PathBuf>,
}
#[derive(Default)]
pub(super) struct Store(RefCell<Known>);

/// The name of a host in the table, which has one entry for each port. Zero
/// stands for the port of the scheme.
fn key(host: &[u8], port: u16) -> Vec<u8> {
    [host, &[0], &port.to_be_bytes()].concat()
}
fn numeric(host: &[u8]) -> bool {
    host.contains(&b':') || bu_inet::parse_ip(host).is_some()
}
fn read(text: &[u8]) -> Table<Host> {
    let mut hosts = Table::default();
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
        let host = key(host.to_ascii_lowercase().as_bytes(), port);
        hosts.insert(
            host,
            Host {
                below,
                created,
                age,
            },
        );
    }
    hosts
}
fn enter(hosts: &mut Table<Host>, name: &[u8], about: Option<Host>) {
    match about {
        Some(about) => hosts.insert(name.to_vec(), about),
        None => hosts.rebuild(hosts.size(), |other, _| other != name),
    }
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
        let shown = name.display();
        self.trace(format_args!("Reading HSTS entries from {shown}\n"));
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
            let found = known.hosts.get(&key(name, port));
            let found = found.filter(|h| current(h, now) && (own || h.below));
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
        let port = if url.port == 443 { 0 } else { url.port };
        let name = key(&url.host, port);
        // RFC 6797 section 6.1.1: an age of zero withdraws the rest.
        let about = (age > 0).then(|| Host {
            below,
            created: now(),
            age,
        });
        enter(&mut known.hosts, &name, about.clone());
        known.learned.push((name, about));
    }
    /// Write the file, if this run learned anything.
    pub fn save_hsts(&self) {
        let known = self.hsts.0.borrow();
        let Some(name) = &known.name else {
            return;
        };
        if known.learned.is_empty() {
            return;
        }
        match update(name, &known.learned) {
            // The original has no word for a directory that is missing either.
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => {
                let (name, reason) = (bu_quote::locale(name), bu_inet::reason(&e));
                self.note(format_args!("Cannot write to {name} ({reason}).\n"));
            }
            Ok(()) => {}
        }
    }
}
/// LOCK_EX of flock(2), which waits for its turn.
const EXCLUSIVE: i32 = 2;
/// Open the file, and keep other runs from it until it is closed.
fn hold(place: &Path) -> Result<File> {
    loop {
        let mut options = OpenOptions::new();
        let options = options.read(true).write(true).create(true).truncate(false);
        let file = options.open(place)?;
        // Not every file system has locks. The file is better without one than
        // without what this run learned.
        let lock = || bu_sys::launch::lock_number(file.as_raw_fd(), EXCLUSIVE);
        while lock().is_err_and(|e| e.kind() == io::ErrorKind::Interrupted) {}
        // The run that had the lock can have put another file in its place.
        let (own, now) = (file.metadata()?, std::fs::metadata(place));
        if now.is_ok_and(|now| (now.dev(), now.ino()) == (own.dev(), own.ino())) {
            return Ok(file);
        }
    }
}
/// Put what a run learned into the file as it is now, since another run can have
/// written it. A new file takes the place of the old one, which stays whole if
/// something fails.
fn update(name: &Path, learned: &[(Vec<u8>, Option<Host>)]) -> Result<()> {
    // A link to the file stays.
    let place = std::fs::canonicalize(name).unwrap_or(name.to_path_buf());
    let mut held = hold(&place)?;
    let mut text = Vec::new();
    held.read_to_end(&mut text)?;
    let mut hosts = read(&text);
    let mode = held.metadata()?.permissions();
    for (name, about) in learned {
        enter(&mut hosts, name, about.clone());
    }
    let now = now();
    let mut text = HEAD.as_bytes().to_vec();
    for (name, about) in hosts.iter().filter(|(_, about)| current(about, now)) {
        let (host, port) = name.split_at(name.len() - 3);
        let port = u16::from_be_bytes([port[1], port[2]]);
        let (below, created, age) = (u8::from(about.below), about.created, about.age);
        text.extend(host);
        text.extend(format!("\t{port}\t{below}\t{created}\t{age}\n").bytes());
    }
    let mut index = 0;
    let (own, mut file) = loop {
        let mut own = place.clone().into_os_string();
        own.push(format!(".{}-{index}", std::process::id()));
        match OpenOptions::new().write(true).create_new(true).open(&own) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => index += 1,
            file => break (own, file?),
        }
    };
    let written = file
        .write_all(&text)
        .and_then(|()| file.set_permissions(mode))
        .and_then(|()| std::fs::rename(&own, &place));
    if written.is_err() {
        let _ = std::fs::remove_file(&own);
    }
    written
}

#[test]
fn order_of_the_file() {
    let order = |names: &str| {
        let mut hosts = Table::default();
        for name in names.split(' ') {
            let host = Host {
                below: false,
                created: 0,
                age: 1,
            };
            hosts.insert(name.into(), host);
        }
        let names = hosts.iter().map(|(name, _)| name.to_vec());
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
