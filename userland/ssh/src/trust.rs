//! Whether the key that a host has shown is the right one. The files of known hosts say so, and
//! for a new host the user does.
use crate::{
    ask::ask,
    config::absent,
    dns::{self, Said},
    helper, log,
    options::{Exit, Plan},
    reach::Peer,
};
use bu_ssh::{
    certificate::{self, Certificate},
    config::shown,
    key::{encode, title, Print},
    kind,
    known::{hashed, Line, Mark},
    own::{locked, replace},
    revoked, rsa_bits,
    tunnel::Layer,
    Kind,
};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

/// A line of a file of known hosts, and where it is.
struct Entry {
    line: Line,
    file: PathBuf,
    at: usize,
    /// The file is one of the user's.
    own: bool,
    /// The line is what KnownHostsCommand said about this name, and there is no file.
    told: Option<String>,
}
/// What a server has beside the keys in the user's files: keys that it says it has, and lines
/// about keys that it has no more.
pub struct News {
    pub keys: Vec<Vec<u8>>,
    gone: Vec<(PathBuf, usize)>,
}
impl News {
    pub fn is_empty(&self) -> bool {
        self.keys.is_empty() && self.gone.is_empty()
    }
}
/// All that the files say.
#[derive(Default)]
pub struct Book {
    entries: Vec<Entry>,
    /// The name of the host in the files, with its port unless that is the usual one, and the
    /// name alone.
    whole: String,
    bare: String,
    /// The address of the host, in the same form, when CheckHostIP has it looked up too.
    address: Option<String>,
    /// Where new keys go. "none" is no file.
    first: Option<PathBuf>,
}
/// What the files say about one key.
enum Found<'a> {
    Known(&'a Entry),
    /// The host has another key.
    Changed(&'a Entry),
    Unknown,
    Revoked,
}
/// The host is the right one, or the user wants to go on all the same.
#[derive(Default)]
pub struct Trusted {
    /// The host may ask for passwords. One that could be an impostor may not.
    pub sure: bool,
    /// Its key, or a ticket that stood for it, says that it is the right one, and not only the settings
    /// of the user or that it is new.
    pub proven: bool,
    /// The key is one that the user's file has for this very host, so that the host can say which
    /// other keys it has.
    pub updates: bool,
}
pub const SURE: Trusted = Trusted {
    sure: true,
    proven: true,
    updates: false,
};

fn failed() -> Exit {
    log::fatal("Host key verification failed.");
    Exit(255)
}
/// The hash of FingerprintHash.
fn hash(plan: &Plan) -> Print {
    let name = plan.settings.text("fingerprinthash");
    Print::named(name.as_bytes()).unwrap_or(Print::USUAL)
}
/// A fingerprint with that hash.
pub fn print(plan: &Plan, key: &[u8]) -> String {
    hash(plan).text(key)
}

impl Book {
    pub fn read(plan: &Plan) -> Self {
        let settings = &plan.settings;
        let name = match settings.some("hostkeyalias") {
            Some(alias) => alias,
            None => settings.word("hostname"),
        };
        let bare = String::from_utf8_lossy(name).to_ascii_lowercase();
        let port = settings.number("port");
        let whole = match port == 22 || settings.some("hostkeyalias").is_some() {
            true => bare.clone(),
            false => format!("[{bare}]:{port}"),
        };
        let usual = settings.word("globalknownhostsfile").to_vec();
        let global: Vec<Vec<u8>> = match settings.has("globalknownhostsfile") {
            true => settings.all("globalknownhostsfile").to_vec(),
            false => usual.split(|b| *b == b' ').map(<[u8]>::to_vec).collect(),
        };
        let paths = |list: &[Vec<u8>]| -> Vec<PathBuf> {
            let list = list.iter().filter(|name| *name != b"none");
            list.map(|name| PathBuf::from(bu_sys::os_str(name)))
                .collect()
        };
        let own = paths(settings.all("userknownhostsfile"));
        let mut entries = Vec::new();
        let global = paths(&global);
        let all = own.iter().map(|file| (file, true));
        for (file, own) in all.chain(global.iter().map(|file| (file, false))) {
            match fs::read(file) {
                Ok(text) => entries.extend(lines(file, own, &text)),
                Err(error) => {
                    let why = bu_diag::file_error(&error);
                    let line = format!("known hosts: {}: {why}", file.display());
                    match absent(&error) {
                        true => log::debug(&line),
                        false => log::error(&line),
                    }
                }
            }
        }
        Self {
            entries,
            whole,
            bare,
            address: None,
            first: own.into_iter().next(),
        }
    }
    /// Read the files again, for the same names.
    pub fn again(&mut self, plan: &Plan) {
        let address = self.address.take();
        *self = Self::read(plan);
        self.address = address;
    }
    /// Take the lines that KnownHostsCommand has about a name.
    fn hear(&mut self, plan: &Plan, why: &str, name: &str, key: Option<&[u8]>) -> Result<(), Exit> {
        if let Some((title, text)) = helper::ask(plan, why, name, key)? {
            let mut lines = lines(Path::new(&title), false, &text);
            lines
                .iter_mut()
                .for_each(|entry| entry.told = Some(name.into()));
            self.entries.extend(lines);
        }
        Ok(())
    }
    /// The entries about a name, without those that only take keys away.
    fn about(&self, name: &str) -> Vec<&Entry> {
        let all = self.entries.iter();
        all.filter(|entry| entry.line.mark != Mark::Revoked && self.names(entry, name))
            .collect()
    }
    /// Whether an entry is about a name. What the command says is about the one it was asked for.
    fn names(&self, entry: &Entry, name: &str) -> bool {
        entry.line.names(name) && entry.told.as_ref().is_none_or(|own| own == name)
    }
    /// The names of signatures in the order in which to ask for them: those first for which a key
    /// of the host is known, so that a host with several shows that one.
    pub fn order(
        &mut self,
        plan: &Plan,
        all: Vec<&'static str>,
    ) -> Result<Vec<&'static str>, Exit> {
        self.hear(plan, "ORDER", &self.whole.clone(), None)?;
        let all = self.ordered(all);
        self.entries.retain(|entry| entry.told.is_none());
        Ok(all)
    }
    fn ordered(&self, all: Vec<&'static str>) -> Vec<&'static str> {
        let mut about = self.about(&self.whole);
        if about.is_empty() {
            about = self.about(&self.bare);
        }
        let signs = about.iter().any(|entry| entry.line.mark == Mark::Authority);
        let plain = about
            .iter()
            .filter(|entry| entry.line.mark == Mark::None)
            .filter_map(|entry| kind(&entry.line.key));
        let kinds: Vec<Kind> = plain.collect();
        let known = |name: &&str| match name.ends_with(certificate::MARK) {
            true => signs,
            false => kinds.iter().any(|kind| kind.signatures().contains(name)),
        };
        let (mut first, rest): (Vec<_>, Vec<_>) = all.into_iter().partition(known);
        first.extend(rest);
        first
    }
    /// Look for a key with this mark under one name.
    fn look(&self, name: &str, key: &[u8], mark: Mark) -> Found<'_> {
        let gone = |entry: &&Entry| {
            entry.line.mark == Mark::Revoked && entry.line.key == key && self.names(entry, name)
        };
        if self.entries.iter().any(|entry| gone(&entry)) {
            return Found::Revoked;
        }
        let about = self.about(name);
        let about: Vec<_> = about
            .into_iter()
            .filter(|entry| entry.line.mark == mark)
            .collect();
        if let Some(own) = about.iter().find(|entry| entry.line.key == key) {
            return Found::Known(own);
        }
        // One of the same kind says more about what changed.
        let like = about.iter().find(|e| kind(&e.line.key) == kind(key));
        match like.or(about.first()) {
            Some(other) if mark == Mark::None => Found::Changed(other),
            _ => Found::Unknown,
        }
    }
    /// The same under the name with the port, and then under the one without. A host that only the
    /// second one says something about can be another one, so that no key of it is wrong there.
    fn search(&self, key: &[u8], mark: Mark) -> Found<'_> {
        match self.look(&self.whole, key, mark) {
            Found::Unknown if self.whole != self.bare => {
                log::debug("checking without port identifier");
                match self.look(&self.bare, key, mark) {
                    Found::Changed(_) => Found::Unknown,
                    found => found,
                }
            }
            found => found,
        }
    }
    /// The names under which the user's file has the keys of this host.
    fn own_names(&self) -> impl Iterator<Item = &str> + Clone {
        [Some(&self.whole), self.address.as_ref()]
            .into_iter()
            .flatten()
            .map(|name| &name[..])
    }
    /// The other places where the files have this key.
    fn others(&self, plan: &Plan, key: &[u8]) -> Vec<String> {
        let home = Path::new(bu_sys::os_str(&plan.facts.who.home));
        let same = |entry: &&Entry| entry.line.mark == Mark::None && entry.line.key == key;
        let all = self.entries.iter().filter(same).map(|entry| {
            let file = match entry.file.strip_prefix(home) {
                Ok(rest) => format!("~/{}", rest.display()),
                Err(_) => entry.file.display().to_string(),
            };
            let hosts = match entry.line.hosts.starts_with(b"|") {
                true => "[hashed name]".into(),
                false => shown(&entry.line.hosts),
            };
            format!("{file}:{}: {hosts}", entry.at)
        });
        all.collect()
    }

    /// Put keys behind the others in the user's first file, each for those of the names for which
    /// it is not there yet. One write at its end does it: other programs add their lines without
    /// our lock, and those stay.
    pub fn add(&self, plan: &Plan, keys: &[&[u8]], names: &[&str]) -> io::Result<()> {
        let Some(file) = &self.first else {
            return Err(io::ErrorKind::NotFound.into());
        };
        plan.facts.who.ready(file)?;
        let mut options = File::options();
        let options = options.read(true).append(true).create(true).mode(0o644);
        let mut open = locked(file, options)?;
        let mut before = Vec::new();
        open.read_to_end(&mut before)?;
        let mut text = Vec::new();
        if before.last().is_some_and(|b| *b != b'\n') {
            text.push(b'\n');
        }
        // Another ssh to this host can have been faster.
        let there = lines(file, true, &before);
        for key in keys {
            let has = |name: &&&str| {
                let mut own = there.iter().filter(|entry| entry.is_for(name));
                own.any(|entry| entry.line.mark == Mark::None && entry.line.key == *key)
            };
            let names: Vec<&str> = names.iter().filter(|name| !has(name)).copied().collect();
            text.extend(entry(plan, &names, key)?);
        }
        open.write_all(&text)
    }
    /// Compare the keys that a server says it has with those that the user's files have for it.
    pub fn news(&self, plan: &Plan, offered: &[&[u8]]) -> News {
        let least = plan.settings.number("requiredrsasize") as usize;
        let allowed = plan.settings.list("hostkeyalgorithms");
        let good = |key: &&[u8]| {
            let kind = kind(key);
            let known = kind.is_some_and(|kind| {
                let mut own = kind.signatures().iter();
                own.any(|name| allowed.contains(name))
            });
            let revoked = matches!(self.search(key, Mark::None), Found::Revoked);
            known && !revoked && rsa_bits(key).is_none_or(|bits| bits >= least)
        };
        let own = self.entries.iter();
        let own = own.filter(|entry| self.own_names().any(|name| entry.is_for(name)));
        // A mark of the user for this very host is about more than its keys of today.
        if own.clone().any(|entry| entry.line.mark != Mark::None) {
            return News {
                keys: Vec::new(),
                gone: Vec::new(),
            };
        }
        let has = |key: &[u8]| {
            let mut names = self.own_names();
            names.all(|name| {
                own.clone()
                    .any(|entry| entry.line.key == key && entry.is_for(name))
            })
        };
        let mut keys: Vec<Vec<u8>> = Vec::new();
        for key in offered.iter().filter(|key| good(key) && !has(key)) {
            if !keys.iter().any(|own| own == key) {
                keys.push(key.to_vec());
            }
        }
        // A line that other hosts have too stays.
        let alone = own.filter(|entry| {
            let mut names = entry.line.hosts.split(|b| *b == b',');
            entry.line.hosts.starts_with(b"|")
                || names.all(|name| self.own_names().any(|own| same(name, own)))
        });
        let gone = alone.filter(|entry| !offered.contains(&&entry.line.key[..]));
        News {
            keys,
            gone: gone.map(|entry| (entry.file.clone(), entry.at)).collect(),
        }
    }
    /// Take the old lines out of the user's files, and put the new keys in.
    pub fn learn(&self, plan: &Plan, news: &News) -> io::Result<()> {
        let mut files: Vec<&PathBuf> = news.gone.iter().map(|(file, _)| file).collect();
        files.dedup();
        for file in files {
            let whole = fs::canonicalize(file)?;
            // Another ssh can have changed the file in the meantime, so the lines are looked for.
            let old = |line: &[u8]| {
                Line::read(line).is_some_and(|line| {
                    self.entries.iter().any(|entry| {
                        news.gone
                            .iter()
                            .any(|(own, at)| *own == entry.file && *at == entry.at)
                            && entry.file == *file
                            && entry.line.hosts == line.hosts
                            && entry.line.key == line.key
                            && entry.line.mark == line.mark
                    })
                })
            };
            // What others add from here on waits until the new file is there.
            let mut open = locked(&whole, File::options().read(true))?;
            let mut text = Vec::new();
            open.read_to_end(&mut text)?;
            let kept = text.split_inclusive(|b| *b == b'\n');
            let kept: Vec<u8> = kept.filter(|line| !old(line)).collect::<Vec<_>>().concat();
            let mode = open.metadata()?.permissions().mode() & 0o7777;
            // The original adds lines without the lock. The old keys stay for now then.
            // One that comes between this look and the new name is lost, as ssh(1) says.
            replace(&whole, &kept, mode, || match fs::read(&whole)? == text {
                true => Ok(()),
                false => Err(io::ErrorKind::ResourceBusy.into()),
            })?;
        }
        if news.keys.is_empty() {
            return Ok(());
        }
        let keys: Vec<&[u8]> = news.keys.iter().map(|key| &key[..]).collect();
        self.add(plan, &keys, &self.own_names().collect::<Vec<_>>())
    }
}
impl Entry {
    /// Whether the user's file has this name in the line, and not only a pattern that others fit
    /// too.
    fn is_for(&self, name: &str) -> bool {
        let hosts = &self.line.hosts;
        self.own
            && self.line.names(name)
            && (hosts.starts_with(b"|") || hosts.split(|b| *b == b',').any(|own| same(own, name)))
    }
}
fn same(name: &[u8], own: &str) -> bool {
    name.eq_ignore_ascii_case(own.as_bytes())
}
/// The line for a key. A hash has room for one name, so that each has a line of its own then.
fn entry(plan: &Plan, names: &[&str], key: &[u8]) -> io::Result<Vec<u8>> {
    let mut lines = Vec::new();
    if !plan.settings.yes("hashknownhosts") {
        lines.extend(Some(names.join(",")).filter(|names| !names.is_empty()));
    } else {
        for name in names {
            lines.push(hashed(name, &bu_cipher::random::<20>()?));
        }
    }
    let kind = bu_ssh::wire::Fields(key).string().unwrap_or_default();
    let lines = lines
        .iter()
        .map(|name| [name.as_bytes(), b" ", kind, b" ", &encode(key), b"\n"].concat());
    Ok(lines.collect::<Vec<_>>().concat())
}
/// The address of the host as the files have it, if CheckHostIP asks for a look at it.
fn address(plan: &Plan, book: &Book, peer: &Peer) -> Option<String> {
    let settings = &plan.settings;
    let address = peer.address?.ip().to_canonical();
    // Every machine has the same address for itself.
    if !settings.yes("checkhostip") || address.is_loopback() {
        return None;
    }
    let name = match settings.number("port") {
        22 => address.to_string(),
        port => format!("[{address}]:{port}"),
    };
    (name != book.whole).then_some(name)
}

fn lines(file: &Path, own: bool, text: &[u8]) -> Vec<Entry> {
    let all = text.split(|b| *b == b'\n').enumerate();
    all.filter_map(|(at, text)| {
        Some(Entry {
            line: Line::read(text)?,
            file: file.to_path_buf(),
            at: at + 1,
            own,
            told: None,
        })
    })
    .collect()
}

/// Why a certificate is not good for this host.
fn flaw(plan: &Plan, book: &Book, certificate: &Certificate) -> Option<&'static str> {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let now = now.map_or(0, |now| now.as_secs());
    let allowed = plan.settings.list("casignaturealgorithms");
    let signed = certificate
        .algorithm()
        .map(|name| allowed.iter().any(|own| own.as_bytes() == name));
    // One without names is for every host.
    let listed = certificate.principals.is_empty() || certificate.names(book.bare.as_bytes());
    Some(match signed {
        None => "Certificate invalid: its signature is wrong",
        Some(false) => "Certificate signed with disallowed algorithm",
        _ if !certificate.host => "Certificate invalid: not a host certificate",
        _ if now < certificate.after => "Certificate invalid: not yet valid",
        _ if now >= certificate.before => "Certificate invalid: expired",
        _ if !certificate.limits.is_empty() => "Certificate contains unsupported critical options",
        _ if !listed => "Certificate invalid: name is not a listed principal",
        _ => return None,
    })
}

/// Look at the key that a host signed the exchange with.
pub fn check(plan: &Plan, book: &mut Book, peer: &Peer, key: &[u8]) -> Result<Trusted, Exit> {
    let settings = &plan.settings;
    let certificate = match Certificate::is(key) {
        true => Some(Certificate::read(key).map_err(|_| failed())?),
        false => None,
    };
    let plain = certificate.as_ref().map_or(key, |own| &own.key);
    log::debug(&format!(
        "Server host key: {} {}",
        title(key),
        print(plan, plain)
    ));
    if rsa_bits(plain).is_some_and(|bits| bits < settings.number("requiredrsasize") as usize) {
        log::error("Bad server host key: Invalid key length");
        return Err(Exit(255));
    }
    if let Some(name) = settings.some("revokedhostkeys") {
        let file = Path::new(bu_sys::os_str(name));
        let host = format!("host key {} {}", title(plain), print(plan, plain));
        let list = fs::read(file).map_err(|error| bu_diag::file_error(&error).to_string());
        let holds =
            |list: Vec<u8>| revoked::holds(&list, plain, certificate.as_ref()).map_err(Into::into);
        match list.and_then(holds) {
            Ok(false) => {}
            Ok(true) => {
                let host = host.replacen('h', "H", 1);
                log::error(&format!("{host} revoked by file {}", file.display()));
                return Err(failed());
            }
            Err(why) => {
                let file = file.display();
                log::error(&format!(
                    "Error checking {host} in revoked keys file {file}: {why}"
                ));
                return Err(failed());
            }
        }
    }
    let near = peer
        .address
        .is_some_and(|address| address.ip().to_canonical().is_loopback());
    if near && settings.yes("nohostauthenticationforlocalhost") {
        log::debug("Forcing accepting of host key for loopback/localhost.");
        return Ok(Trusted {
            proven: false,
            ..SURE
        });
    }
    let strict = settings.word("stricthostkeychecking");
    let loose = strict == b"false";
    let said = match settings.word("verifyhostkeydns") {
        b"no" | b"false" => None,
        _ => Some(dns::ask(plan, plain)),
    };
    book.hear(plan, "HOSTNAME", &book.whole.clone(), Some(key))?;
    let mut near = address(plan, book, peer);
    if let Some(near) = &near {
        book.hear(plan, "ADDRESS", near, Some(key))?;
    }
    book.address.clone_from(&near);
    let book = &*book;
    // Unlike the original, this one does not let DNS bring back a key that the user has revoked.
    let sure = said == Some(Said::Same { sure: true }) && settings.yes("verifyhostkeydns");
    if sure && !matches!(book.search(plain, Mark::None), Found::Revoked) {
        return Ok(SURE);
    }
    if said == Some(Said::Other) {
        changed(plan, book, plain, None);
    }

    let mut made = plain;
    if let Some(certificate) = &certificate {
        match book.search(certificate.authority, Mark::Authority) {
            Found::Revoked => made = key,
            Found::Known(entry) => match flaw(plan, book, certificate) {
                None if !matches!(book.search(plain, Mark::None), Found::Revoked) => {
                    log::debug(&format!(
                        "Host '{}' is known and matches the {} host certificate.",
                        book.whole,
                        title(key)
                    ));
                    log::debug(&format!(
                        "Found CA key in {}:{}",
                        entry.file.display(),
                        entry.at
                    ));
                    picture(plan, key);
                    return Ok(SURE);
                }
                None => {}
                Some(why) => {
                    log::error(why);
                    if !loose {
                        return Err(failed());
                    }
                }
            },
            _ => log::debug("No matching CA found. Retry with plain key"),
        }
    }
    let found = match made == plain {
        true => book.search(plain, Mark::None),
        false => Found::Revoked,
    };
    let name = &book.whole;
    let kind = title(made);
    // A host that is known by its bare name alone can be another one, whose address says nothing.
    near = near.filter(|_| !matches!(found, Found::Known(entry) if !book.names(entry, name)));
    let beside = near.as_deref().map(|near| match made == plain {
        true => (near, book.look(near, plain, Mark::None)),
        false => (near, Found::Revoked),
    });
    match found {
        Found::Known(_) | Found::Unknown if matches!(beside, Some((_, Found::Revoked))) => {
            gone(plan, loose, kind, near.as_deref().unwrap_or_default())
        }
        Found::Known(entry) => {
            log::debug(&format!(
                "Host '{name}' is known and matches the {kind} host key."
            ));
            log::debug(&format!(
                "Found key in {}:{}",
                entry.file.display(),
                entry.at
            ));
            let shows = match &beside {
                Some((near, Found::Unknown)) => {
                    add_address(plan, book, plain, near, entry.told.is_some());
                    false
                }
                Some((near, Found::Changed(other))) => {
                    differs(plan, book, plain, near, other, Some(entry))?;
                    true
                }
                _ => true,
            };
            if shows {
                picture(plan, plain);
            }
            Ok(Trusted {
                updates: entry.is_for(name),
                ..SURE
            })
        }
        Found::Unknown => new(plan, book, peer, plain, said, beside),
        Found::Changed(entry) => {
            if let Some((near, other)) = &beside {
                spoofed(book, kind, near, other, entry);
            }
            changed(plan, book, plain, Some(entry));
            untrusted(plan, loose, || {
                format!("Host key for {name} has changed and you have requested strict checking.")
            })
        }
        Found::Revoked => gone(plan, loose, kind, name),
    }
}
/// A key that somebody has marked as revoked for this name.
fn gone(plan: &Plan, loose: bool, kind: &str, name: &str) -> Result<Trusted, Exit> {
    for line in [
        BAR,
        "@       WARNING: REVOKED HOST KEY DETECTED!               @",
        BAR,
        &format!("The {kind} host key for {name} is marked as revoked."),
        "This could mean that a stolen key is being used to",
        "impersonate this host.",
    ] {
        log::error(line);
    }
    untrusted(plan, loose, || {
        format!("{kind} host key for {name} was revoked and you have requested strict checking.")
    })
}
/// The key of a host that is known, as a picture, for VisualHostKey.
fn picture(plan: &Plan, key: &[u8]) {
    if plan.settings.yes("visualhostkey") {
        let print = print(plan, &bu_ssh::key::bare(key));
        let art = hash(plan).art(key);
        log::info(&format!(
            "Host key fingerprint is {print}\n{}",
            art.trim_end()
        ));
    }
}
/// The host is known, and its address is new.
fn add_address(plan: &Plan, book: &Book, key: &[u8], near: &str, told: bool) {
    let what = format!("{} host key for IP address '{near}'", title(key));
    let file = book.first.as_ref().map(|file| file.display().to_string());
    // Whoever has a command for the keys has no use for them in a file.
    log::info(&if told {
        format!("{what} not in list of known hosts.")
    } else if book.add(plan, &[key], &[near]).is_ok() {
        format!("Warning: Permanently added the {what} to the list of known hosts.")
    } else {
        let file = file.unwrap_or_default();
        format!("Failed to add the {what} to the list of known hosts ({file}).")
    });
}
/// The address has another key than the host: it was the address of another one, or this is
/// another one.
fn differs(
    plan: &Plan,
    book: &Book,
    key: &[u8],
    near: &str,
    other: &Entry,
    own: Option<&Entry>,
) -> Result<(), Exit> {
    let mut text = format!(
        "Warning: the {} host key for '{}' differs from the key for the IP address '{near}'\n\
         Offending key for IP in {}:{}",
        title(key),
        book.whole,
        other.file.display(),
        other.at
    );
    if let Some(own) = own {
        let file = own.file.display();
        text += &format!("\nMatching host key in {file}:{}", own.at);
    }
    match plan.settings.word("stricthostkeychecking") {
        b"ask" if plan.settings.yes("batchmode") => Err(failed()),
        b"ask" => {
            let mut prompt = text + "\nAre you sure you want to continue connecting (yes/no)? ";
            while let Some(answer) = ask(&prompt, true) {
                match &answer.trim_ascii().to_ascii_lowercase()[..] {
                    b"yes" => return Ok(()),
                    b"no" | b"" => break,
                    _ => prompt = "Please type 'yes' or 'no': ".into(),
                }
            }
            Err(failed())
        }
        b"false" => {
            log::info(&text);
            Ok(())
        }
        _ => {
            log::info(&text);
            log::error("Exiting, you have requested strict checking.");
            Err(failed())
        }
    }
}
/// The key of the host has changed, and that of its address has not done the same.
fn spoofed(book: &Book, kind: &str, near: &str, other: &Found, entry: &Entry) {
    let state = match other {
        Found::Changed(other) if other.line.key == entry.line.key => return,
        Found::Changed(_) => "has a different value",
        Found::Known(_) => "is unchanged",
        _ => "is unknown",
    };
    for line in [
        BAR,
        "@       WARNING: POSSIBLE DNS SPOOFING DETECTED!          @",
        BAR,
        &format!("The {kind} host key for {} has changed,", book.whole),
        &format!("and the key for the corresponding IP address {near}"),
        &format!("{state}. This could either mean that"),
        "DNS SPOOFING is happening or the IP address for the host",
        "and its host key have changed at the same time.",
    ] {
        log::error(line);
    }
    if let Found::Changed(other) | Found::Known(other) = other {
        let file = other.file.display();
        log::error(&format!("Offending key for IP in {file}:{}", other.at));
        log::error("  remove with:");
        log::error(&format!("  ssh-keygen -f '{file}' -R '{near}'"));
    }
}
const BAR: &str = "@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@@";

/// Tell the user that the host has another key now than the file says, or than DNS does.
fn changed(plan: &Plan, book: &Book, key: &[u8], entry: Option<&Entry>) {
    for line in [
        BAR,
        "@    WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!     @",
        BAR,
        "IT IS POSSIBLE THAT SOMEONE IS DOING SOMETHING NASTY!",
        "Someone could be eavesdropping on you right now (man-in-the-middle attack)!",
        "It is also possible that a host key has just been changed.",
        &format!(
            "The fingerprint for the {} key sent by the remote host is\n{}.",
            title(key),
            print(plan, key)
        ),
        "Please contact your system administrator.",
    ] {
        log::error(line);
    }
    let Some(entry) = entry else {
        log::error("Update the SSHFP RR in DNS with the new host key to get rid of this message.");
        return;
    };
    let (file, kind) = (entry.file.display(), title(&entry.line.key));
    let first = book.first.as_ref().unwrap_or(&entry.file).display();
    for line in [
        &format!("Add correct host key in {first} to get rid of this message."),
        &format!("Offending {kind} key in {file}:{}", entry.at),
        "  remove with:",
        &format!("  ssh-keygen -f '{file}' -R '{}'", book.whole),
    ] {
        log::error(line);
    }
}
/// Go on with a host that is not to be trusted only if the user wants that, and then without
/// telling it any secret.
fn untrusted(plan: &Plan, loose: bool, why: impl Fn() -> String) -> Result<Trusted, Exit> {
    if !loose {
        log::error(&why());
        return Err(failed());
    }
    let settings = &plan.settings;
    for (name, what) in [
        ("passwordauthentication", "Password authentication"),
        (
            "kbdinteractiveauthentication",
            "Keyboard-interactive authentication",
        ),
    ] {
        if settings.yes(name) {
            log::error(&format!(
                "{what} is disabled to avoid man-in-the-middle attacks."
            ));
        }
    }
    if settings.yes("forwardagent") || settings.word("forwardagent").len() > 3 {
        log::error("Agent forwarding is disabled to avoid man-in-the-middle attacks.");
    }
    if settings.yes("forwardx11") {
        log::error("X11 forwarding is disabled to avoid man-in-the-middle attacks.");
    }
    if Layer::named(settings.word("tunnel")).is_some() {
        log::error("Tunnel forwarding is disabled to avoid man-in-the-middle attacks.");
    }
    if !settings.forwards.is_empty() {
        log::error("Port forwarding is disabled to avoid man-in-the-middle attacks.");
    }
    if settings.word("updatehostkeys") != b"false" {
        log::error("UpdateHostkeys is disabled because the host key is not trusted.");
    }
    Ok(Trusted::default())
}

/// A host that the files say nothing about. `beside` is what they say about its address.
fn new(
    plan: &Plan,
    book: &Book,
    peer: &Peer,
    key: &[u8],
    said: Option<Said>,
    beside: Option<(&str, Found)>,
) -> Result<Trusted, Exit> {
    let settings = &plan.settings;
    let (name, kind) = (&book.whole, title(key));
    let mut trusted = SURE;
    match settings.word("stricthostkeychecking") {
        b"true" => {
            log::error(&format!(
                "No {kind} host key is known for {name} and you have requested strict checking."
            ));
            return Err(failed());
        }
        b"ask" => {
            if settings.yes("batchmode") || !confirmed(plan, book, peer, key, said) {
                return Err(failed());
            }
            trusted.updates = true;
        }
        // Nobody has looked at the key.
        _ => trusted.proven = false,
    }
    let Some(file) = &book.first else {
        return Err(failed());
    };
    let mut names = vec![&name[..]];
    if let Some((near, Found::Unknown)) = &beside {
        names.push(near);
    }
    let differs = || match &beside {
        Some((near, Found::Changed(other))) => differs(plan, book, key, near, other, None),
        _ => Ok(()),
    };
    // Unlike the original, this one writes nothing about a host that it then turns away from.
    let loose = settings.word("stricthostkeychecking") == b"false";
    if !loose {
        differs()?;
    }
    match book.add(plan, &[key], &names) {
        Ok(()) => log::info(&format!(
            "Warning: Permanently added '{}' ({kind}) to the list of known hosts.",
            names.join(",")
        )),
        Err(_) => {
            trusted.updates = false;
            log::info(&format!(
                "Failed to add the host to the list of known hosts ({}).",
                file.display()
            ));
        }
    }
    if loose {
        differs()?;
    }
    Ok(trusted)
}
/// Ask the user whether this is the key of the host.
fn confirmed(plan: &Plan, book: &Book, peer: &Peer, key: &[u8], said: Option<Said>) -> bool {
    /// How many other names are shown.
    const SHOWN: usize = 8;
    if book.first.is_none() {
        return false;
    }
    let port = plan.settings.number("port");
    let address = match peer.address {
        Some(address) if port != 22 => format!("[{}]:{port}", address.ip()),
        Some(address) => address.ip().to_string(),
        None => "<no hostip for proxy command>".into(),
    };
    let print = print(plan, key);
    let others = book.others(plan, key);
    let known = match others.len() {
        0 => "This key is not known by any other names.\n".into(),
        count => {
            let mut text =
                String::from("This host key is known by the following other names/addresses:\n");
            for one in others.iter().take(SHOWN) {
                text += &format!("    {one}\n");
            }
            if count > SHOWN {
                text += &format!("    ({} additional names omitted)\n", count - SHOWN);
            }
            text
        }
    };
    let drawn = match plan.settings.yes("visualhostkey") {
        true => hash(plan).art(key),
        false => String::new(),
    };
    let zone = match said {
        None => "",
        Some(Said::Same { .. }) => "Matching host key fingerprint found in DNS.\n",
        Some(_) => "No matching host key fingerprint found in DNS.\n",
    };
    let mut prompt = format!(
        "The authenticity of host '{} ({address})' can't be established.\n\
         {} key fingerprint is {print}.\n{drawn}{zone}{known}\
         Are you sure you want to continue connecting (yes/no/[fingerprint])? ",
        book.whole,
        title(key)
    );
    while let Some(answer) = ask(&prompt, true) {
        let answer = answer.trim_ascii();
        if answer.eq_ignore_ascii_case(b"yes") || answer == print.as_bytes() {
            return true;
        }
        if answer.is_empty() || answer.eq_ignore_ascii_case(b"no") {
            return false;
        }
        prompt = "Please type 'yes', 'no' or the fingerprint: ".into();
    }
    false
}
