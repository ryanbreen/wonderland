//! The accounts that a Linux system has beside /etc/passwd and /etc/group. No library of a
//! source comes into the process, and none has to be there when a program is built.
//!
//! nsswitch.conf(5) names the sources:
//!
//! - `extrausers` is two more files, as the README of libnss-extrausers says.
//! - `systemd` is the services that have a socket in /run/systemd/userdb, and the files of
//!   nss-systemd(8). The interface is https://systemd.io/USER_GROUP_API, the messages are
//!   those of https://varlink.org, and https://systemd.io/USER_RECORD describes a record.
//! - The system's own getent(1) asks every other one, such as ldap or sss. Without it, or when it
//!   is one of these programs, systemd-userdbd.service(8) answers for them.
//!
//! getent says the same of an account that is not there and of a directory that is down, as the
//! system's C library does for every program. So an account that it does not find is not there,
//! as for the original commands, unless the service of the source is known not to answer. Who has to
//! be sure, because a file or an account goes, asks `doubt` too.
use super::{
    database::{is_untold, Group, Table, Untold, User},
    switch::{services, Service, Status},
};
use crate::helper::{getent, PATIENCE};
use bu_json::Json;
use std::{
    collections::{BTreeMap, HashSet},
    ffi::OsStr,
    fs,
    io::{self, BufRead, BufReader, Read, Write},
    os::{
        fd::AsFd,
        unix::{ffi::OsStrExt, net::UnixStream},
    },
    path::{Path, PathBuf},
};

/// What a question is about.
#[derive(Clone, Copy)]
pub enum Key<'a> {
    Name(&'a [u8]),
    /// A name that the source can write in another way, such as with other capitals. What it says
    /// is the entry.
    Near(&'a [u8]),
    Id(u32),
    /// Everything that a source lists.
    Any,
}
impl Key<'_> {
    fn is(self, name: &[u8], id: u32) -> bool {
        match self {
            Self::Name(wanted) => wanted == name,
            Self::Id(wanted) => wanted == id,
            Self::Near(_) | Self::Any => true,
        }
    }
    /// As a file name and as the key of the C library's service have it.
    fn text(self) -> Vec<u8> {
        match self {
            Self::Name(name) | Self::Near(name) => name.to_vec(),
            Self::Id(id) => id.to_string().into_bytes(),
            Self::Any => Vec::new(),
        }
    }
}

type Answer<T> = io::Result<Vec<T>>;
/// What was found, and why there can be more.
type Partial<T> = (Vec<T>, Option<io::Error>);
type Fields = BTreeMap<String, Json>;

/// An account or a group.
pub trait Entry: Sized {
    const TABLE: Table;
    /// Its file, its name in nsswitch.conf(5), and the file of `extrausers`.
    const FILE: &'static str;
    const DATABASE: &'static [u8];
    const EXTRA: &'static str;
    /// The fields of a record with its name and its number.
    const NAMES: [&'static str; 2];
    /// The line of one of the two files.
    fn from_line(line: &[u8]) -> Option<Self>;
    fn from_record(record: &Fields) -> Option<Self>;
    fn is(&self, key: Key) -> bool;
    fn id(&self) -> u32;
    /// Whether libnss-extrausers 0.6 takes it from its files. It leaves out the accounts of
    /// the system.
    fn is_extra(&self) -> bool;
}

fn text(record: &Fields, field: &str) -> Option<Vec<u8>> {
    match record.get(field)? {
        Json::String(text) => Some(text.clone().into_bytes()),
        _ => None,
    }
}
fn number(record: &Fields, field: &str) -> Option<u32> {
    match record.get(field)? {
        Json::Number(digits) => digits.parse().ok().filter(|id| *id != u32::MAX),
        _ => None,
    }
}
/// The texts of a field that has one or a list.
fn texts<'a>(record: &'a Fields, field: &str) -> impl Iterator<Item = &'a String> {
    let list = match record.get(field) {
        Some(Json::Array(list)) => &list[..],
        Some(one) => std::slice::from_ref(one),
        None => &[],
    };
    list.iter().filter_map(|text| match text {
        Json::String(text) => Some(text),
        _ => None,
    })
}

/// This machine's ID, as machine-id(5) has it.
fn machine() -> io::Result<String> {
    Ok(fs::read_to_string("/etc/machine-id")?.trim().to_string())
}
/// A record as this machine has it. Parts of it can be for one machine: first come those of
/// `perMachine`, and then the one of `binding`, which counts more. Which of their fields
/// count was seen with Debian 13's getent(1).
fn here(record: &Fields, machine: impl Fn() -> io::Result<String>) -> io::Result<Fields> {
    let mut own = record.clone();
    let mut put = |part: &Fields, fields: &[&str]| {
        for &field in fields {
            match (own.get_mut(field), part.get(field)) {
                (Some(Json::Array(all)), Some(Json::Array(more))) => all.extend(more.iter().cloned()),
                (_, Some(value)) => _ = own.insert(field.into(), value.clone()),
                _ => {}
            }
        }
    };
    if let Some(Json::Array(parts)) = record.get("perMachine") {
        for part in parts {
            let Json::Object(part) = part else { continue };
            let host = crate::system_fields()?[1].clone();
            let mut matches = texts(part, "matchHostname").any(|name| host == name[..]);
            if !matches && part.contains_key("matchMachineId") {
                let own = machine()?;
                matches = texts(part, "matchMachineId").any(|id| id.replace('-', "").eq_ignore_ascii_case(&own));
            }
            if matches {
                put(part, &["uid", "gid", "shell", "members"]);
            }
        }
    }
    if let Some(Json::Object(parts)) = record.get("binding") {
        if let Some(Json::Object(part)) = parts.get(&machine()?) {
            put(part, &["uid", "gid", "homeDirectory"]);
        }
    }
    Ok(own)
}

impl Entry for User {
    const TABLE: Table = Table::Users;
    const FILE: &'static str = "/etc/passwd";
    const DATABASE: &'static [u8] = b"passwd";
    const EXTRA: &'static str = "/var/lib/extrausers/passwd";
    const NAMES: [&'static str; 2] = ["userName", "uid"];
    fn from_line(line: &[u8]) -> Option<Self> {
        Self::parse(line)
    }
    /// What a record lacks is as nss-systemd(8) of systemd 257 has it.
    fn from_record(record: &Fields) -> Option<Self> {
        let name = text(record, "userName")?;
        let uid = number(record, "uid")?;
        let regular = text(record, "disposition").is_none_or(|kind| kind == b"regular");
        let home = || if regular { [b"/home/", &name[..]].concat() } else { b"/".to_vec() };
        let shell = if regular { &b"/bin/bash"[..] } else { b"/usr/sbin/nologin" };
        Some(Self {
            uid,
            gid: number(record, "gid").unwrap_or(uid),
            gecos: text(record, "realName").unwrap_or_else(|| name.clone()),
            home: text(record, "homeDirectory").unwrap_or_else(home),
            shell: text(record, "shell").unwrap_or_else(|| shell.to_vec()),
            name,
        })
    }
    fn is(&self, key: Key) -> bool {
        key.is(&self.name, self.uid)
    }
    fn id(&self) -> u32 {
        self.uid
    }
    fn is_extra(&self) -> bool {
        self.uid >= 500
    }
}
impl Entry for Group {
    const TABLE: Table = Table::Groups;
    const FILE: &'static str = "/etc/group";
    const DATABASE: &'static [u8] = b"group";
    const EXTRA: &'static str = "/var/lib/extrausers/group";
    const NAMES: [&'static str; 2] = ["groupName", "gid"];
    fn from_line(line: &[u8]) -> Option<Self> {
        Self::parse(line)
    }
    fn from_record(record: &Fields) -> Option<Self> {
        let members = texts(record, "members").map(|name| name.clone().into_bytes());
        Some(Self { name: text(record, "groupName")?, gid: number(record, "gid")?, members: members.collect() })
    }
    fn is(&self, key: Key) -> bool {
        key.is(&self.name, self.gid)
    }
    fn id(&self) -> u32 {
        self.gid
    }
    fn is_extra(&self) -> bool {
        true
    }
}

/// The entry of a key that is not in the two files. An error says that a source could not be
/// asked, and that no other has it.
pub fn seek<T: Entry>(key: Key) -> io::Result<Option<T>> {
    let (found, unasked) = gather(&named::<T>()?, key);
    match (found.into_iter().next(), unasked) {
        (None, Some(why)) => Err(why),
        (found, _) => Ok(found),
    }
}
/// Everything that the sources beside the two files list, and why one could not be asked.
pub fn list<T: Entry>() -> Partial<T> {
    named::<T>().map_or_else(|why| (Vec::new(), Some(why)), |others| gather(&others, Key::Any))
}
/// Why nobody can be sure that these sources lack an account.
pub fn doubt<T: Entry>() -> Option<io::Error> {
    let is_sure = |name: &String| matches!(&name[..], "extrausers" | "systemd");
    match named::<T>() {
        Ok(others) => {
            let other = others.into_iter().find(|other| !is_sure(&other.name))?;
            Some(io::Error::other(format!("nobody can tell whether {} has it", of(&other.name))))
        }
        Err(why) => Some(why),
    }
}
fn of(source: &str) -> String {
    format!("the source '{source}' of /etc/nsswitch.conf")
}
fn gather<T: Entry>(others: &[Service], key: Key) -> Partial<T> {
    let (mut all, mut unasked) = (Vec::new(), None);
    for service in others {
        let (name, mut doubt) = (&service.name, None);
        if !matches!(&name[..], "extrausers" | "systemd") && matches!(key, Key::Any) {
            // A directory can keep its list to itself, and few have it asked for.
            doubt = Some(format!("nobody can tell whether {} has more accounts", of(name)));
        }
        let (found, why) = entries(name, key);
        let status = match &why {
            // Every source lists what it has.
            _ if matches!(key, Key::Any) => Status::NotFound,
            Some(why) if is_untold(why) => Status::Success,
            _ if !found.is_empty() => Status::Success,
            Some(_) => Status::Unavailable,
            None => Status::NotFound,
        };
        let why = why.map(|why| blamed(name, &why)).or(doubt.map(io::Error::other));
        if let Some(why) = why {
            note(&mut unasked, why);
        }
        all.extend(found);
        if service.ends(status) {
            break;
        }
    }
    (all, unasked)
}
/// What one source has for a key, and why it could not be asked.
pub fn entries<T: Entry>(source: &str, key: Key) -> Partial<T> {
    let answer = match source {
        "extrausers" => extra(key),
        "systemd" => systemd(key),
        _ => foreign(source, key).map(|found| (found, None)),
    };
    answer.unwrap_or_else(|why| (Vec::new(), Some(why)))
}
/// Why a source could not be asked, with the name of the source.
fn blamed(source: &str, why: &io::Error) -> io::Error {
    if is_gone(why) {
        return io::Error::other(format!("nothing answers for {}", of(source)));
    }
    retold(why, format!("{}: {}", of(source), crate::errno::reason(why)))
}
/// What an answer has, or nothing and a note of why.
fn kept<T: Default>(answer: io::Result<T>, unasked: &mut Option<io::Error>) -> T {
    answer.unwrap_or_else(|why| {
        note(unasked, why);
        T::default()
    })
}
/// Keep the reason that counts for more: what is known, which is that a source has the name, and
/// else the first doubt.
fn note(unasked: &mut Option<io::Error>, why: io::Error) {
    if unasked.as_ref().is_none_or(|old| is_untold(&why) && !is_untold(old)) {
        *unasked = Some(why);
    }
}
/// The same reason in other words.
fn retold(why: &io::Error, text: String) -> io::Error {
    if is_untold(why) { io::Error::other(Untold(text)) } else { io::Error::other(text) }
}
/// Why a name of digits cannot be used: somebody has it, and nobody says which ID that is.
fn untold<T: Entry>(name: &[u8]) -> io::Error {
    let (name, kind) = (String::from_utf8_lossy(name), if T::TABLE == Table::Users { "an account" } else { "a group" });
    io::Error::other(Untold(format!("{kind} has the name {name}, and its ID is not known. +{name} means the number")))
}

/// The entries that a source has which is none of ours.
fn foreign<T: Entry>(source: &str, key: Key) -> Answer<T> {
    let key = match key {
        Key::Name(name) if !is_number(name) => Key::Near(name),
        // No name starts with a blank or a sign.
        Key::Name(name) if !is_digits(name) => return Ok(Vec::new()),
        key => key,
    };
    let told = match key {
        Key::Name(name) => numbered(source, name),
        key => said(source, &key.text(), key),
    };
    let found: Vec<T> = match told {
        Err(why) if is_gone(&why) => ask("io.systemd.NameServiceSwitch", key)?,
        told => told?,
    };
    if found.is_empty() {
        reach(source)?;
    }
    Ok(found)
}
/// Whether the service of a source takes a question, because getent(1) says nothing of one that
/// does not. The sockets are those of sssd(8) and nslcd(8). That of sssd stays when it stops.
fn reach(source: &str) -> io::Result<()> {
    let socket = match source {
        "sss" => "var/lib/sss/pipes/nss",
        "ldap" => "var/run/nslcd/socket",
        _ => return Ok(()),
    };
    connect(&root().join(socket)).map(drop)
}
/// Where the files and the sockets of the sources are. A test has its own.
fn root() -> PathBuf {
    #[cfg(test)]
    return crate::helper::own::root();
    #[cfg(not(test))]
    "/".into()
}

/// What getent says about a word, or everything that the source lists if there is none.
fn said<T: Entry>(source: &str, word: &[u8], key: Key) -> Answer<T> {
    let question = [T::DATABASE, word];
    let question = if word.is_empty() { &question[..1] } else { &question };
    let text = getent(&[b"-s", source.as_bytes()], question, 1 << 28)?.unwrap_or_default();
    Ok(text.split(|&b| b == b'\n').filter_map(T::from_line).filter(|entry| entry.is(key)).collect())
}
/// Whether getent(1) takes a word for an ID: blanks, a sign, and digits, as strtoul(3) has them.
fn is_number(word: &[u8]) -> bool {
    let blanks = word.iter().take_while(|b| matches!(b, b' ' | 9..=13)).count();
    let word = &word[blanks..];
    let digits = word.strip_prefix(b"+").or(word.strip_prefix(b"-")).unwrap_or(word);
    !digits.is_empty() && digits.iter().all(u8::is_ascii_digit)
}
fn is_digits(name: &[u8]) -> bool {
    !name.is_empty() && name.iter().all(u8::is_ascii_digit)
}
/// The entry of a name of digits, which getent takes for an ID. sssd knows the name with its domain
/// after it, and the others list their entries. If several have it, the first domain in sssd's own
/// order counts, and without that order they have to have the same ID. The groups of an account
/// come by its name in any case, so with some there is an account.
fn numbered<T: Entry>(source: &str, name: &[u8]) -> Answer<T> {
    let key = Key::Name(name);
    let (mut found, mut doubt) = (Vec::new(), None);
    let mut take = |answer: Answer<T>, rank: Option<usize>| match answer {
        Ok(more) => found.extend(more.into_iter().map(|entry| (rank, entry))),
        Err(why) => note(&mut doubt, why),
    };
    if source == "sss" {
        let (domains, order) = domains(&root());
        for domain in domains {
            let rank = order.iter().position(|own| *own == domain);
            take(said(source, &[name, b"@", &domain[..]].concat(), key), rank);
        }
    }
    if found.is_empty() {
        said(source, b"", key).map_or_else(|why| note(&mut doubt, why), |more| found.extend(more.into_iter().map(|entry| (None, entry))));
    }
    if found.is_empty() && T::TABLE == Table::Users {
        match groups_of(source, name) {
            Ok(groups) if !groups.is_empty() => return Err(untold::<T>(name)),
            Ok(_) => {}
            Err(why) => note(&mut doubt, why),
        }
    }
    let is_settled = found.iter().all(|(rank, _)| rank.is_some()) || found.iter().all(|(_, entry)| entry.id() == found[0].1.id());
    match found.into_iter().min_by_key(|(rank, _)| *rank) {
        Some(_) if !is_settled => Err(untold::<T>(name)),
        Some((_, entry)) => Ok(vec![entry]),
        None => doubt.map_or(Ok(Vec::new()), Err),
    }
}
/// The domains of sssd.conf(5) and the files beside it, and the order in which sssd asks them, as far
/// as these files give it: that of `domain_resolution_order`, and then that of `domains`. A
/// later file counts for more. There is no order if one of them cannot be read. Only root can read
/// them, and only root needs them, to give a file to somebody.
fn domains(root: &Path) -> (Vec<Vec<u8>>, Vec<Vec<u8>>) {
    let mut files = vec![root.join("etc/sssd/sssd.conf")];
    let folder = root.join("etc/sssd/conf.d");
    let mut is_whole = true;
    let mut parts = match fs::read_dir(&folder).and_then(|entries| entries.collect::<io::Result<Vec<_>>>()) {
        Ok(entries) => entries.into_iter().map(|entry| entry.file_name()).filter(|name| is_part(name)).collect(),
        Err(why) => {
            is_whole = why.kind() == io::ErrorKind::NotFound;
            Vec::new()
        }
    };
    parts.sort();
    files.extend(parts.into_iter().map(|name| folder.join(name)));
    let (mut own, mut first, mut usual) = (Vec::new(), Vec::new(), Vec::new());
    for file in files {
        let text = lines(file).unwrap_or_else(|_| {
            is_whole = false;
            Vec::new()
        });
        let mut part = Vec::new();
        for line in text.split(|&b| b == b'\n') {
            let line = line.trim_ascii();
            if line.starts_with(b"[") {
                // A domain that another one trusts comes after that and a slash.
                let names = line.strip_prefix(b"[domain/").and_then(|line| line.strip_suffix(b"]"));
                own.extend(names.into_iter().flat_map(|names| names.split(|&b| b == b'/')).map(<[u8]>::to_vec));
                part = line.to_vec();
            } else if let Some(at) = line.iter().position(|&b| b == b'=').filter(|_| part == b"[sssd]") {
                let names = line[at + 1..].split(|&b| b == b',').map(|name| name.trim_ascii().to_vec());
                match &line[..at].trim_ascii_end().to_ascii_lowercase()[..] {
                    b"domain_resolution_order" => first = names.collect(),
                    b"domains" => usual = names.collect(),
                    _ => {}
                }
            }
        }
    }
    let named = |names: Vec<Vec<u8>>| super::database::once(names.into_iter().filter(|name| !name.is_empty()), Vec::clone);
    let order = named([first, usual].concat());
    (named([&order[..], &own].concat()), if is_whole { order } else { Vec::new() })
}
/// Whether sssd reads a file of its folder conf.d.
fn is_part(name: &OsStr) -> bool {
    name.as_bytes().ends_with(b".conf") && !name.as_bytes().starts_with(b".")
}
/// The groups that a source puts an account in, by the system's getent(1).
fn groups_of(source: &str, name: &[u8]) -> io::Result<Vec<u32>> {
    let text = getent(&[b"-s", source.as_bytes()], &[b"initgroups", name], 1 << 24)?.unwrap_or_default();
    // The name, and then the numbers.
    let words = text.strip_prefix(name).unwrap_or_default().split(u8::is_ascii_whitespace);
    Ok(words.filter_map(crate::identity::parse::id).collect())
}

/// The sources beside the two files that are asked about an entry which these lack.
fn named<T: Entry>() -> io::Result<Vec<Service>> {
    let config = lines("/etc/nsswitch.conf")?;
    used(services(&config, T::DATABASE, &["files"]), &config, T::DATABASE, T::FILE)
}
/// A file, or nothing if it is not there.
fn lines(file: impl AsRef<Path>) -> io::Result<Vec<u8>> {
    match fs::read(file) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        text => text,
    }
}
fn used(sources: Vec<Service>, config: &[u8], database: &[u8], file: &str) -> io::Result<Vec<Service>> {
    // Most systems have files alone, and no more is asked of the system then.
    if sources.iter().all(|service| service.name == "files") {
        return Ok(Vec::new());
    }
    let mut others = Vec::new();
    for service in sources {
        match known(&service.name, config, database, file)? {
            None => others.push(service),
            Some(status) if service.ends(status) => break,
            _ => {}
        }
    }
    Ok(others)
}
/// What a source says about an entry that the two files lack, or None if it has to be asked.
fn known(source: &str, config: &[u8], database: &[u8], file: &str) -> io::Result<Option<Status>> {
    Ok(match source {
        "files" => Some(Status::NotFound),
        "compat" => {
            let behind = compat(config, database, &lines(file)?);
            (!behind.is_some_and(|name| is_set_up(&name))).then_some(Status::NotFound)
        }
        _ => (!is_set_up(source)).then_some(Status::Unavailable),
    })
}

/// Whether a source was never set up on this system. It has no accounts then: the stock
/// nsswitch.conf of Red Hat's systems names sss, and nothing there starts it. What cannot be
/// told counts as set up. The files are those of sssd.conf(5), nslcd.conf(5),
/// libnss-ldap.conf(5), and nss_ldap(5). NIS has a `domain`, as in domainname(1).
///
/// sssd(8) can have its configuration elsewhere, and slapo-nssov(5) answers in the place of
/// nslcd. So the socket that the module asks counts too. That of sssd stays when it stops.
fn is_unused(source: &str, root: &Path, domain: Option<&[u8]>) -> bool {
    let is_absent = |e: io::Error| e.kind() == io::ErrorKind::NotFound;
    let lacks = |file: &str| fs::symlink_metadata(root.join(file)).is_err_and(is_absent);
    match source {
        "sss" => {
            let parts = fs::read_dir(root.join("etc/sssd/conf.d")).map(|mut entries| {
                !entries.any(|entry| entry.map_or(true, |entry| is_part(&entry.file_name())))
            });
            lacks("etc/sssd/sssd.conf") && parts.unwrap_or_else(is_absent) && lacks("var/lib/sss/pipes/nss")
        }
        "ldap" => {
            let signs = ["etc/nslcd.conf", "etc/libnss-ldap.conf", "etc/ldap.conf", "var/run/nslcd/socket"];
            signs.into_iter().all(lacks)
        }
        "nis" => domain.is_some_and(|name| name.is_empty() || name == b"(none)"),
        _ => false,
    }
}
/// Whether a source can have anything on this system.
pub fn is_set_up(source: &str) -> bool {
    let domain = crate::system_fields().ok().map(|own| own[5].as_bytes().to_vec());
    !is_unused(source, Path::new("/"), domain.as_deref())
}
/// Whether lines with a plus put accounts of another source among those of a file.
pub fn has_more(database: &[u8], file: &[u8]) -> bool {
    let config = lines("/etc/nsswitch.conf").unwrap_or_default();
    compat(&config, database, file).is_some_and(|name| is_set_up(&name))
}
/// The source whose accounts lines with a plus put among those of a file. It is NIS, or the
/// first one of a line passwd_compat or group_compat: the C library asks no second one.
fn compat(config: &[u8], database: &[u8], file: &[u8]) -> Option<String> {
    let mut lines = file.split(|&b| b == b'\n').map(<[u8]>::trim_ascii_start);
    lines.any(|line| line.starts_with(b"+")).then_some(())?;
    services(config, &[database, b"_compat"].concat(), &["nis"]).into_iter().next().map(|service| service.name)
}

/// Connect to a service. The limit for what is written holds for the wait for a place in its queue
/// too (socket(7)).
fn connect(socket: &Path) -> io::Result<UnixStream> {
    let stream = UnixStream::from(crate::socket::create_local()?);
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(PATIENCE))?;
    stream.set_write_timeout(Some(PATIENCE))?;
    loop {
        match crate::socket::connect_local(stream.as_fd(), socket) {
            Err(why) if why.kind() == io::ErrorKind::Interrupted => {}
            done => return done.map(|()| stream),
        }
    }
}

/// The two files of `extrausers`.
fn extra<T: Entry>(key: Key) -> io::Result<Partial<T>> {
    let lines = match fs::read(T::EXTRA) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok((Vec::new(), None)),
        lines => lines?,
    };
    let entries = lines.split(|&b| b == b'\n').filter_map(T::from_line);
    Ok((entries.filter(|entry| entry.is(key) && entry.is_extra()).collect(), None))
}

/// Where the services have their sockets. A test has its own.
fn sockets() -> PathBuf {
    if cfg!(test) {
        std::env::temp_dir().join(format!("bu-userdb-{}", std::process::id()))
    } else {
        "/run/systemd/userdb".into()
    }
}
/// The folders of nss-systemd(8). A file of one hides those of the same name in the later ones.
const FOLDERS: [&str; 5] =
    ["/etc/userdb", "/run/userdb", "/run/host/userdb", "/usr/local/lib/userdb", "/usr/lib/userdb"];

/// The source `systemd`. nss-systemd(8) has root and nobody even when the files do not.
/// Debian 13's calls the group of nobody nogroup. The multiplexer of systemd-userdbd is not
/// asked, because it says that there is no such account when a record is damaged.
fn systemd<T: Entry>(key: Key) -> io::Result<Partial<T>> {
    let (ending, always): (_, [&[u8]; 2]) = match T::TABLE {
        Table::Users => (
            "user",
            [b"root:x:0:0:Super User:/root:/bin/sh", b"nobody:x:65534:65534:Kernel Overflow User:/:/usr/sbin/nologin"],
        ),
        Table::Groups => ("group", [b"root:x:0:", b"nogroup:x:65534:"]),
    };
    let (mut found, mut unasked) = (Vec::new(), None);
    let mut take = |answer: Answer<T>| match answer {
        Ok(more) => found.extend(more),
        Err(why) => note(&mut unasked, why),
    };
    for service in running()? {
        take(ask(&service, key));
    }
    let mut seen = HashSet::new();
    for folder in FOLDERS {
        match files(Path::new(folder), ending, key) {
            Ok(files) => {
                let files = files.iter().filter(|file| seen.insert(file.file_name().map(OsStr::to_owned)));
                files.for_each(|file| take(dropped(file, key)))
            }
            Err(why) => take(Err(why)),
        }
    }
    found.extend(always.into_iter().filter_map(T::from_line).filter(|entry| entry.is(key)));
    if !found.is_empty() && !matches!(key, Key::Any) {
        unasked = None;
    }
    Ok((found, unasked))
}
/// Whether the source `systemd` puts somebody else into the group that is an account's own: an
/// account with that primary group, a member, or a record of the group, which can have more. Its
/// other accounts do not count. An error says that nobody can tell.
pub fn systemd_joins(group: &Group, owner: &User) -> io::Result<bool> {
    fn all<T: Entry>(services: &[String], ending: &str) -> Answer<T> {
        let mut found = Vec::new();
        for service in services {
            found.extend(asked::<T>(service, Key::Any)?);
        }
        for folder in FOLDERS {
            for file in files(Path::new(folder), ending, Key::Any)? {
                found.extend(dropped::<T>(&file, Key::Any)?);
            }
        }
        Ok(found)
    }
    let services = running()?;
    // Another account of the same name is in each group that names it.
    let by_account = all::<User>(&services, "user")?.into_iter().any(|user| {
        (user.gid == group.gid || user.name == owner.name)
            && (&user.name, user.uid, user.gid) != (&owner.name, owner.uid, owner.gid)
    });
    let by_record =
        all::<Group>(&services, "group")?.into_iter().any(|own| own.gid == group.gid || own.name == group.name);
    let joins = |user: &[u8], name: &[u8]| name == group.name && user != owner.name;
    let mut by_membership = false;
    for service in &services {
        call(service, "GetMemberships", None, |reply| {
            let [user, name] = ["userName", "groupName"].map(|field| text(reply, field).unwrap_or_default());
            by_membership |= joins(&user, &name);
            Ok(())
        })?;
    }
    for folder in FOLDERS {
        // Their names are USER:GROUP.
        by_membership |= files(Path::new(folder), "membership", Key::Any)?.iter().any(|file| {
            let both = file.file_stem().unwrap_or_default().as_bytes();
            both.iter().position(|&b| b == b':').is_some_and(|at| joins(&both[..at], &both[at + 1..]))
        });
    }
    Ok(by_account || by_record || by_membership)
}
/// The files of the records in a folder. Their names are the name and the ID of what they
/// are about.
fn files(folder: &Path, ending: &str, key: Key) -> io::Result<Vec<PathBuf>> {
    let entries = match fs::read_dir(folder) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        entries => entries?,
    };
    let mut files = Vec::new();
    for file in entries {
        let name = file?.file_name();
        let stem = name.as_bytes().strip_suffix(ending.as_bytes()).and_then(|name| name.strip_suffix(b"."));
        if stem.is_some_and(|stem| matches!(key, Key::Any) || stem == key.text()) {
            files.push(folder.join(&name));
        }
    }
    Ok(files)
}
/// The entry of a file. As for the original, a link that leads nowhere is none, and neither is
/// an empty file, which is there to hide another one.
fn dropped<T: Entry>(file: &Path, key: Key) -> Answer<T> {
    let text = match fs::read_to_string(file) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Ok(text) if text.is_empty() => return Ok(Vec::new()),
        text => text,
    };
    let found = text.and_then(|text| entry(&Json::parse(&text).map_err(io::Error::other)?, key));
    let name = |why| retold(&why, format!("{}: {}", file.display(), crate::errno::reason(&why)));
    Ok(found.map_err(name)?.into_iter().collect())
}
/// The services that have a socket, without those of systemd-userdbd.
fn running() -> io::Result<Vec<String>> {
    let entries = match fs::read_dir(sockets()) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        entries => entries?,
    };
    let names = entries.map(|entry| Ok(entry?.file_name().into_string().unwrap_or_default()));
    let own = ["", "io.systemd.Multiplexer", "io.systemd.NameServiceSwitch", "io.systemd.DropIn"];
    names.filter(|name| !matches!(name, Ok(name) if own.contains(&&name[..]))).collect()
}
fn is_gone(e: &io::Error) -> bool {
    matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused)
}
/// The entry of a record, if it is the one of the key. An account whose record gives it a number
/// only on other machines has none here. Its name is taken all the same.
fn entry<T: Entry>(record: &Json, key: Key) -> io::Result<Option<T>> {
    let [name, id] = T::NAMES;
    let Json::Object(record) = record else { return Err(io::Error::other("a record that makes no sense")) };
    let record = here(record, machine)?;
    match T::from_record(&record) {
        Some(entry) => Ok(Some(entry).filter(|entry| entry.is(key))),
        None if text(&record, name).is_some() && !record.contains_key(id) && !matches!(key, Key::Name(_) | Key::Near(_)) => Ok(None),
        None => match key {
            Key::Name(wanted) if is_digits(wanted) && text(&record, name).as_deref() == Some(wanted) => {
                Err(untold::<T>(wanted))
            }
            _ => Err(io::Error::other(format!("a record without a usable {name} and {id} for this machine"))),
        },
    }
}

/// Ask a service for the entry of a key. One that lists nothing has nothing to list, as with the
/// other sources.
fn ask<T: Entry>(service: &str, key: Key) -> Answer<T> {
    match asked(service, key) {
        Err(why) if why.kind() == io::ErrorKind::Unsupported => Ok(Vec::new()),
        told => told,
    }
}
/// `ask`, with an error of the kind `Unsupported` from a service that does not say what it has.
fn asked<T: Entry>(service: &str, key: Key) -> Answer<T> {
    let [name, id] = T::NAMES;
    let method = match T::TABLE {
        Table::Users => "GetUserRecord",
        Table::Groups => "GetGroupRecord",
    };
    let field = match key {
        // A record has no name that is not UTF-8.
        Key::Name(wanted) | Key::Near(wanted) => match std::str::from_utf8(wanted) {
            Ok(wanted) => Some((name, Json::from(wanted))),
            Err(_) => return Ok(Vec::new()),
        },
        Key::Id(wanted) => Some((id, Json::number(wanted))),
        Key::Any => None,
    };
    let mut found = Vec::new();
    call(service, method, field, |reply| {
        let sent = |why| match is_untold(&why) {
            true => why,
            false => io::Error::other(format!("{service} sent {}", crate::errno::reason(&why))),
        };
        found.extend(entry(reply.get("record").unwrap_or(&Json::Null), key).map_err(sent)?);
        Ok(())
    })?;
    Ok(found)
}

/// Call a method, and take each reply. The service names no entry with an error of its own.
fn call(
    service: &str,
    method: &str,
    field: Option<(&str, Json)>,
    mut take: impl FnMut(&Fields) -> io::Result<()>,
) -> io::Result<()> {
    const PREFIX: &str = "io.systemd.UserDatabase.";
    let is_many = method == "GetMemberships" || field.is_none();
    let parameters = field.into_iter().chain([("service", service.into())]);
    let request = Json::object([
        ("method", format!("{PREFIX}{method}").into()),
        ("more", Json::Bool(is_many)),
        ("parameters", Json::Object(parameters.map(|(name, value)| (name.into(), value)).collect())),
    ]);
    let mut stream = connect(&sockets().join(service))?;
    stream.write_all(format!("{request}\0").as_bytes())?;
    let mut stream = BufReader::new(stream.take(1 << 28));
    loop {
        let mut reply = Vec::new();
        stream.read_until(0, &mut reply)?;
        let reply = reply.strip_suffix(b"\0").and_then(|reply| std::str::from_utf8(reply).ok());
        let Some(Json::Object(reply)) = reply.and_then(|reply| Json::parse(reply).ok()) else {
            return Err(io::Error::other(format!("{service} sent no whole answer")));
        };
        if let Some(Json::String(error)) = reply.get("error") {
            return match error.strip_prefix(PREFIX) {
                Some("NoRecordFound") => Ok(()),
                Some("EnumerationNotSupported") => Err(io::ErrorKind::Unsupported.into()),
                _ => Err(io::Error::other(format!("{service} answered {error}"))),
            };
        }
        if let Some(Json::Object(parameters)) = reply.get("parameters") {
            take(parameters)?;
        }
        if !matches!(reply.get("continues"), Some(Json::Bool(true))) {
            return Ok(());
        }
    }
}

/// The groups that the files and the other sources put an account in, and why there can be more,
/// if one of them could not be asked. One that was never set up has none.
///
/// As in Debian 13, a source of the line `group` that has groups for the account never ends the
/// search, whatever its brackets say of SUCCESS. One that has none or is not there ends it if they
/// say so. If there is a line `initgroups`, it counts in the place of that one, and the first
/// source that has groups is the last one, unless its brackets say otherwise.
pub fn memberships(name: &[u8]) -> Partial<u32> {
    let (mut ids, mut unasked) = (Vec::new(), None);
    let config = kept(lines("/etc/nsswitch.conf"), &mut unasked);
    let own = services(&config, b"initgroups", &[""]);
    let is_own = own.iter().all(|service| !service.name.is_empty());
    let own = if is_own { own } else { services(&config, Group::DATABASE, &["files"]) };
    for service in own {
        let known = known(&service.name, &config, Group::DATABASE, Group::FILE).unwrap_or(Some(Status::Unavailable));
        let mut more = match &service.name[..] {
            "files" | "compat" => super::database::listing(&kept(lines(Group::FILE), &mut unasked), name),
            _ => Vec::new(),
        };
        if known.is_none() {
            let (found, why) = groups(&service.name, name);
            more.extend(found);
            if let Some(why) = why {
                note(&mut unasked, blamed(&service.name, &why));
            }
        }
        let status = if more.is_empty() { known.unwrap_or(Status::NotFound) } else { Status::Success };
        ids.extend(more);
        if service.ends(status) && (is_own || status != Status::Success) {
            break;
        }
    }
    (ids, unasked)
}
/// The groups that a source beside the file puts an account in, and why there can be more.
pub fn groups(source: &str, name: &[u8]) -> Partial<u32> {
    let mut unasked = None;
    let ids = match source {
        "extrausers" => super::database::listing(&kept(lines(Group::EXTRA), &mut unasked), name),
        "systemd" => {
            let services = kept(running(), &mut unasked);
            let mut ids: Vec<_> = services.iter().flat_map(|service| member(service, name, &mut unasked)).collect();
            ids.extend(linked(name, &mut unasked));
            ids
        }
        _ => {
            let ids = groups_of(source, name);
            let ids = ids.unwrap_or_else(|_| member("io.systemd.NameServiceSwitch", name, &mut unasked));
            if ids.is_empty() && unasked.is_none() {
                kept(reach(source), &mut unasked);
            }
            ids
        }
    };
    (ids, unasked)
}
/// The groups that a service puts an account in.
fn member(service: &str, name: &[u8], unasked: &mut Option<io::Error>) -> Vec<u32> {
    let mut groups = Vec::new();
    if let Ok(name) = std::str::from_utf8(name) {
        let told = call(service, "GetMemberships", Some(("userName", name.into())), |reply| {
            groups.extend(text(reply, "groupName"));
            Ok(())
        });
        // One that lists nothing has nothing to list.
        kept(told.or_else(|why| if why.kind() == io::ErrorKind::Unsupported { Ok(()) } else { Err(why) }), unasked);
    }
    groups.iter().filter_map(|group| kept(super::find_group(group), unasked)).map(|group| group.gid).collect()
}
/// The groups of the files USER:GROUP.membership of nss-systemd(8). Their names say it all.
fn linked(name: &[u8], unasked: &mut Option<io::Error>) -> Vec<u32> {
    let mut ids = Vec::new();
    let mut seen = HashSet::new();
    let all: Vec<_> = FOLDERS.iter().flat_map(|folder| kept(files(Path::new(folder), "membership", Key::Any), unasked)).collect();
    for file in all {
        let both = file.file_stem().unwrap_or_default().to_owned();
        let group = both.as_bytes().strip_prefix(name).and_then(|group| group.strip_prefix(b":"));
        let counts = seen.insert(both.clone()) && fs::metadata(&file).is_ok_and(|own| own.len() > 0);
        if let Some(group) = group.filter(|_| counts) {
            ids.extend(kept(super::find_group(group), unasked).map(|group| group.gid));
        }
    }
    ids
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;

    fn record<T: Entry>(text: &str) -> Option<T> {
        entry(&Json::parse(text).unwrap(), Key::Any).ok().flatten()
    }

    /// The answers of Debian 13's getent(1) for these records.
    #[test]
    fn records() {
        let user: User = record(r#"{"userName":"dropped","uid":7001,"gid":7002,"disposition":"regular"}"#).unwrap();
        assert_eq!(user, User::parse(b"dropped:x:7001:7002:dropped:/home/dropped:/bin/bash").unwrap());
        let user: User =
            record(r#"{"userName":"service","uid":701,"disposition":"system","realName":"A service"}"#).unwrap();
        assert_eq!(user, User::parse(b"service:x:701:701:A service:/:/usr/sbin/nologin").unwrap());
        let group: Group = record(r#"{"groupName":"dgroup","gid":7001,"members":["ldapuser"]}"#).unwrap();
        assert_eq!(group, Group::parse(b"dgroup:x:7001:ldapuser").unwrap());
        for text in [r#"{"userName":"a"}"#, r#"{"uid":1}"#, r#"{"userName":"a","uid":-1}"#, "[]"] {
            assert_eq!(record::<User>(text), None, "{text}");
        }
    }

    /// The answers of Debian 13's getent(1), on the machine m, for records with parts for some
    /// machines.
    #[test]
    fn records_of_machines() {
        for (text, wanted) in [
            (r#""binding":{"a":{"uid":1,"homeDirectory":"/a"},"m":{"uid":2,"gid":3,"homeDirectory":"/m"}}"#, "2:3::/m:"),
            (r#""uid":1,"gid":1,"binding":{"m":{"uid":2,"shell":"/b"}}"#, "2:1::/home/u:/bin/bash"),
            (r#""uid":1,"perMachine":[{"matchMachineId":"M","uid":2,"homeDirectory":"/p","shell":"/s"}]"#, "2:2::/home/u:/s"),
            (r#""uid":1,"perMachine":[{"matchMachineId":["a","m"],"uid":2},{"matchMachineId":"a","uid":3}]"#, "2:2::/home/u:/bin/bash"),
            (r#""perMachine":[{"matchMachineId":"m","uid":2}],"binding":{"m":{"uid":3}}"#, "3:3::/home/u:/bin/bash"),
        ] {
            let Ok(Json::Object(record)) = Json::parse(&format!(r#"{{"userName":"u",{text}}}"#)) else { panic!("{text}") };
            let user = User::from_record(&here(&record, || Ok("m".into())).unwrap()).unwrap();
            let shell = if wanted.ends_with(':') { "/bin/bash" } else { "" };
            let wanted = User::parse(format!("u:x:{}{shell}", wanted.replacen("::", ":u:", 1)).as_bytes());
            assert_eq!(Some(user), wanted, "{text}");
        }
        // Without this machine's ID nobody knows which part counts.
        let Ok(Json::Object(record)) = Json::parse(r#"{"userName":"u","uid":1,"binding":{}}"#) else { panic!() };
        assert!(here(&record, || Err(io::ErrorKind::NotFound.into())).is_err());
        // An account that has a number only on another machine is none of the ID, and its name is taken.
        let away = Json::parse(r#"{"userName":"u"}"#).unwrap();
        assert_eq!(entry::<User>(&away, Key::Id(1)).unwrap(), None);
        assert!(entry::<User>(&away, Key::Name(b"u")).is_err());
    }

    /// A record that cannot be read says nothing about its account.
    #[test]
    fn dropped_records() {
        let folder = std::env::temp_dir().join(format!("bu-dropped-{}", std::process::id()));
        fs::create_dir_all(&folder).unwrap();
        for (name, text) in [("1.user", r#"{"userName":"a","uid":1}"#), ("2.user", r#"{"userName":"b","ui"#), ("3.user", ""), ("4.user", "[]")] {
            fs::write(folder.join(name), text).unwrap();
        }
        std::os::unix::fs::symlink("nowhere", folder.join("5.user")).unwrap();
        fs::create_dir(folder.join("6.user")).unwrap();
        let ask = |id| -> Answer<User> {
            let files = files(&folder, "user", Key::Id(id))?;
            Ok(files.iter().map(|file| dropped(file, Key::Id(id))).collect::<io::Result<Vec<_>>>()?.concat())
        };
        assert_eq!(ask(1).unwrap().len(), 1);
        for id in [2, 4, 6] {
            assert!(ask(id).is_err(), "{id}");
        }
        for id in [3, 5, 7] {
            assert_eq!(ask(id).unwrap(), [], "{id}");
        }
        assert_eq!(files(&folder, "user", Key::Any).unwrap().len(), 6);
        assert!(files(&folder.join("1.user"), "user", Key::Any).is_err());
        fs::remove_dir_all(folder).unwrap();
    }

    /// What Debian 13's getent(1) finds with such lines.
    #[test]
    fn lines_with_a_plus() {
        let config = b"passwd: compat\npasswd_compat: ldap extrausers\n";
        for (file, wanted) in [
            ("a:x:1:1:::\n", None),
            ("-a\n", None),
            ("a:x:1:1:::\n+\n", Some("ldap")),
            (" +::::::\n", Some("ldap")),
            ("+@staff\n", Some("ldap")),
        ] {
            assert_eq!(compat(config, b"passwd", file.as_bytes()).as_deref(), wanted, "{file}");
        }
        assert_eq!(compat(b"passwd: compat\n", b"passwd", b"+\n").unwrap(), "nis");
    }

    /// What Debian 13's getent(1) takes for an ID.
    #[test]
    fn numbers() {
        for (word, wanted) in [("10234", true), ("+1", true), (" 1", true), ("-1", true), ("1 ", false), ("0x10", false), ("+", false), ("1a", false)] {
            assert_eq!(is_number(word.as_bytes()), wanted, "{word}");
        }
    }
    /// The parts of sssd.conf(5), where a trusted domain comes after the one that trusts it, and the
    /// order that its two words give.
    #[test]
    fn domains_of_sssd() {
        let root = std::env::temp_dir().join(format!("bu-domains-{}", std::process::id()));
        fs::create_dir_all(root.join("etc/sssd/conf.d")).unwrap();
        let text = || {
            let (all, order) = domains(&root);
            [all, order].map(|names| String::from_utf8(names.join(&b' ')).unwrap())
        };
        assert_eq!(text(), ["", ""]);
        fs::write(root.join("etc/sssd/sssd.conf"), "[nss]\ndomains = x\n[sssd]\nDomains = e.test , A.test\n [domain/A.test] \ndomains = y\n[domain/A.test/b.test]\n#[domain/c]\n").unwrap();
        assert_eq!(text(), ["e.test A.test b.test", "e.test A.test"]);
        fs::write(root.join("etc/sssd/conf.d/2.conf"), "[sssd]\ndomain_resolution_order=b.test\n[domain/d]\n").unwrap();
        fs::write(root.join("etc/sssd/conf.d/1.conf"), "[sssd]\ndomain_resolution_order=d\n").unwrap();
        fs::write(root.join("etc/sssd/conf.d/3.off"), "[sssd]\ndomains=z\n").unwrap();
        assert_eq!(text(), ["b.test e.test A.test d", "b.test e.test A.test"]);
        // A part that cannot be read could change the order.
        fs::create_dir(root.join("etc/sssd/conf.d/4.conf")).unwrap();
        assert_eq!(text(), ["b.test e.test A.test d", ""]);
        fs::remove_dir_all(root).unwrap();
    }

    /// A folder with a getent that says what a case of sh(1) has for its source and its question,
    /// such as `sss passwd 7@a`, and with the socket of sssd.
    struct Lab(PathBuf, UnixListener);
    impl Lab {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir().join(format!("bu-{name}-{}", std::process::id()));
            for folder in ["etc/sssd/conf.d", "var/lib/sss/pipes"] {
                fs::create_dir_all(root.join(folder)).unwrap();
            }
            let listener = UnixListener::bind(root.join("var/lib/sss/pipes/nss")).unwrap();
            crate::helper::own::set_root(root.clone());
            Self(root, listener)
        }
        fn answers(&self, cases: &str) {
            use std::os::unix::fs::PermissionsExt;
            let text = format!("#!/bin/sh\nq=\"$2 $4 $5\"\ncase $q in {cases} esac\nexit 2\n");
            fs::write(self.0.join("getent.new"), text).unwrap();
            fs::set_permissions(self.0.join("getent.new"), fs::Permissions::from_mode(0o755)).unwrap();
            fs::rename(self.0.join("getent.new"), self.0.join("getent")).unwrap();
        }
        fn config(&self, text: &str) {
            fs::write(self.0.join("etc/sssd/sssd.conf"), text).unwrap();
        }
        /// The ID that sources have for the name 7, or `known`, or `doubt`.
        fn seven<T: Entry>(&self, sources: &[&str]) -> String {
            let (found, unasked) = gather::<T>(&services(b"", b"", sources), Key::Name(b"7"));
            match (found.first(), unasked) {
                (Some(found), _) => found.id().to_string(),
                (None, Some(why)) if is_untold(&why) => {
                    assert!(why.to_string().ends_with("+7 means the number"), "{why}");
                    "known".into()
                }
                (None, Some(_)) => "doubt".into(),
                (None, None) => "none".into(),
            }
        }
    }
    impl Drop for Lab {
        fn drop(&mut self) {
            crate::helper::own::set_root(PathBuf::new());
            fs::remove_dir_all(&self.0).unwrap();
        }
    }

    /// A name of digits: the first domain of sssd's order, and an error without that.
    #[test]
    fn a_name_of_digits_in_domains() {
        let lab = Lab::new("digits");
        const A: &str = "'sss passwd 7@a') echo 7:x:71:1:::; exit;; 'sss group 7@a') echo 7:x:71:; exit;;";
        const B: &str = "'sss passwd 7@b') echo 7:x:72:1:::; exit;; 'sss group 7@b') echo 7:x:72:; exit;;";
        const PARTS: &str = "[domain/a]\n[domain/b]\n";
        for (cases, config, wanted) in [
            (vec![A, B], format!("[sssd]\ndomains = b, a\n{PARTS}"), "72"),
            (vec![A, B], format!("[sssd]\ndomains = b, a\ndomain_resolution_order = a\n{PARTS}"), "71"),
            (vec![A, B], PARTS.into(), "known"),
            (vec![B], PARTS.into(), "72"),
            // A domain that cannot be asked is only a doubt.
            (vec!["'sss passwd 7@a'|'sss group 7@a') exit 1;;", B], format!("[sssd]\ndomains = a, b\n{PARTS}"), "72"),
            (vec!["'sss passwd 7@a'|'sss group 7@a') exit 1;;"], format!("[sssd]\ndomains = a, b\n{PARTS}"), "doubt"),
            // The number itself says nothing about the name.
            (vec!["*' 7') echo 9:x:7:1:::; exit;;"], PARTS.into(), "none"),
        ] {
            lab.answers(&cases.concat());
            lab.config(&config);
            assert_eq!([lab.seven::<User>(&["sss"]), lab.seven::<Group>(&["sss"])], [wanted; 2], "{cases:?} {config}");
        }
        // Two of a list, without a word about their domains.
        lab.config("");
        lab.answers("'sss passwd ') echo 7:x:71:1:::; echo 7:x:72:1:::; exit;; 'sss group ') echo 7:x:71:; echo 7:x:71:a; exit;;");
        assert_eq!([lab.seven::<User>(&["sss"]), lab.seven::<Group>(&["sss"])], ["known", "71"]);
    }

    /// That a source has the name counts for more than that another cannot be asked, in any order.
    #[test]
    fn what_is_known_outranks_a_doubt() {
        let lab = Lab::new("known");
        let lists = "'sss initgroups 7') echo 7 5;  exit;;";
        lab.answers(&format!("ldap*) exit 1;; {lists}"));
        assert_eq!(lab.seven::<User>(&["ldap", "sss"]), "known");
        assert_eq!(lab.seven::<User>(&["sss", "ldap"]), "known");
        assert_eq!(lab.seven::<User>(&["ldap"]), "doubt");
        // Nobody can tell this of a group.
        assert_eq!(lab.seven::<Group>(&["sss"]), "none");
        // A record of a service that lacks the ID, after a file that cannot be read.
        let record = Json::parse(r#"{"userName":"7"}"#).unwrap();
        let why = entry::<User>(&record, Key::Name(b"7")).unwrap_err();
        let mut unasked = Some(io::Error::other("a doubt"));
        note(&mut unasked, why);
        note(&mut unasked, io::Error::other("a doubt"));
        assert!(is_untold(&unasked.unwrap()));
        assert!(!is_untold(&entry::<User>(&Json::parse(r#"{"userName":"a"}"#).unwrap(), Key::Name(b"a")).unwrap_err()));
    }

    /// The groups of a source, and whether there can be more.
    #[test]
    fn groups_of_a_source_that_is_down() {
        let lab = Lab::new("groups");
        let asked = |source: &str, name: &[u8]| {
            let (ids, unasked) = groups(source, name);
            (ids, unasked.is_some())
        };
        lab.answers("'sss initgroups b') echo b 5 6; exit;; 'sss initgroups c') echo c; exit;;");
        assert_eq!(asked("sss", b"b"), (vec![5, 6], false));
        assert_eq!(asked("sss", b"c"), (vec![], false));
        fs::remove_file(lab.0.join("var/lib/sss/pipes/nss")).unwrap();
        assert_eq!(asked("sss", b"b"), (vec![5, 6], false));
        assert_eq!(asked("sss", b"c"), (vec![], true));
    }

    /// A directory that hangs, and a service that takes nobody more, are doubts after the limit.
    #[test]
    fn a_source_that_hangs() {
        let lab = Lab::new("hangs");
        lab.answers("*) exec sleep 60;;");
        let start = std::time::Instant::now();
        let (found, why) = gather::<User>(&services(b"", b"", &["sss"]), Key::Id(5));
        assert_eq!((found, why.unwrap().to_string().contains("said nothing for 3 seconds")), (vec![], true));
        assert!(start.elapsed() < PATIENCE * 3);
        lab.answers("");
        assert!(gather::<User>(&services(b"", b"", &["sss"]), Key::Id(5)).1.is_none());
        crate::numbers::listen(std::os::fd::AsRawFd::as_raw_fd(&lab.1), 0);
        let start = std::time::Instant::now();
        let mut waiting = Vec::new();
        while let Ok(stream) = connect(&lab.0.join("var/lib/sss/pipes/nss")) {
            waiting.push(stream);
            assert!(waiting.len() < 9);
        }
        assert!(start.elapsed() >= PATIENCE && start.elapsed() < PATIENCE * 3);
        assert!(gather::<User>(&services(b"", b"", &["sss"]), Key::Id(5)).1.is_some());
    }
    /// The sources that are asked about an entry which the files lack.
    #[test]
    fn sources_until_one_ends_the_search() {
        for (line, wanted) in [
            ("files extrausers systemd", &["extrausers", "systemd"][..]),
            ("files [NOTFOUND=return] extrausers", &[]),
            ("files [UNAVAIL=return SUCCESS=merge] extrausers", &["extrausers"]),
            ("extrausers [NOTFOUND=return] files systemd", &["extrausers", "systemd"]),
            ("systemd files [!SUCCESS=return] extrausers", &["systemd"]),
        ] {
            let config = format!("passwd: {line}\n");
            let found = used(services(config.as_bytes(), b"passwd", &[]), config.as_bytes(), b"passwd", "/dev/null").unwrap();
            let found: Vec<_> = found.iter().map(|service| &service.name[..]).collect();
            assert_eq!(found, wanted, "{line}");
        }
    }

    /// Red Hat's stock systems name sss, and have its folders without a configuration.
    #[test]
    fn sources_never_set_up() {
        let root = std::env::temp_dir().join(format!("bu-unused-{}", std::process::id()));
        fs::create_dir_all(root.join("etc")).unwrap();
        for name in ["sss", "ldap"] {
            assert!(is_unused(name, &root, None), "{name}");
        }
        for folder in ["etc/sssd/conf.d", "var/lib/sss/pipes/private", "var/run/nslcd"] {
            fs::create_dir_all(root.join(folder)).unwrap();
        }
        fs::write(root.join("etc/sssd/conf.d/README"), "").unwrap();
        fs::write(root.join("etc/sssd/conf.d/.a.conf"), "").unwrap();
        assert!(is_unused("sss", &root, None));
        for (name, file) in [
            ("sss", "etc/sssd/sssd.conf"),
            ("sss", "etc/sssd/conf.d/a.conf"),
            // All that Debian 13's sssd --config FILE leaves where everybody can see it.
            ("sss", "var/lib/sss/pipes/nss"),
            ("ldap", "etc/nslcd.conf"),
            ("ldap", "etc/libnss-ldap.conf"),
            ("ldap", "etc/ldap.conf"),
            ("ldap", "var/run/nslcd/socket"),
        ] {
            let file = root.join(file);
            fs::write(&file, "").unwrap();
            assert!(!is_unused(name, &root, None), "{file:?}");
            fs::remove_file(file).unwrap();
            assert!(is_unused(name, &root, None), "{name}");
        }
        // A folder that cannot be read may have one.
        fs::remove_dir_all(root.join("etc/sssd/conf.d")).unwrap();
        fs::write(root.join("etc/sssd/conf.d"), "").unwrap();
        assert!(!is_unused("sss", &root, None));
        for (domain, wanted) in [(None, false), (Some(&b""[..]), true), (Some(b"(none)"), true), (Some(b"home"), false)] {
            assert_eq!(is_unused("nis", &root, domain), wanted, "{domain:?}");
        }
        assert!(!is_unused("winbind", &root, None));
        fs::remove_dir_all(root).unwrap();
    }

    /// A service that answers each question about 4242 with a record, and about 4244 with an
    /// error of its own.
    fn serve(listener: UnixListener) {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut request = Vec::new();
            BufReader::new(&stream).read_until(0, &mut request).unwrap();
            let request = String::from_utf8(request).unwrap();
            let answer: &[u8] = if request.contains("4242") {
                b"{\"parameters\":{\"record\":{\"userName\":\"away\",\"uid\":4242}}}\0"
            } else if request.contains("4244") {
                b"{\"error\":\"io.systemd.UserDatabase.ServiceNotAvailable\"}\0"
            } else if request.contains("4245") {
                b"{\"parameters\":{\"rec"
            } else if request.contains("uid") {
                b"{\"error\":\"io.systemd.UserDatabase.NoRecordFound\"}\0"
            } else if request.contains("GetGroupRecord") {
                b"{\"parameters\":{\"record\":{\"groupName\":\"a\",\"gid\":1,\"members\":[\"b\"]}}}\0"
            } else if request.contains("GetMemberships") {
                b"{\"parameters\":{\"userName\":\"b\",\"groupName\":\"c\"}}\0"
            } else {
                b"{\"continues\":true,\"parameters\":{\"record\":{\"userName\":\"a\",\"uid\":1}}}\0{\"parameters\":{\"record\":{\"userName\":\"b\",\"uid\":2}}}\0"
            };
            stream.write_all(answer).unwrap();
        }
    }

    /// What systemd-userdbd says of other sources, and services that answer for themselves.
    #[test]
    fn absence() {
        let lab = Lab::new("absence");
        let folder = sockets();
        fs::create_dir_all(&folder).unwrap();
        let ask = |id| {
            let (found, unasked) = gather::<User>(&services(b"", b"", &["sss"]), Key::Id(id));
            (found.into_iter().map(|user| user.name).collect::<Vec<_>>(), unasked.map(|why| why.to_string()))
        };
        let none = "nothing answers for the source 'sss' of /etc/nsswitch.conf";
        assert_eq!(ask(4243), (vec![], Some(none.into())));
        assert!(groups("sss", b"b").1.is_some());
        let socket = folder.join("io.systemd.NameServiceSwitch");
        let listener = UnixListener::bind(&socket).unwrap();
        std::thread::spawn(|| serve(listener));
        assert_eq!(ask(4242), (vec![b"away".to_vec()], None));
        assert_eq!(ask(4243), (vec![], None));
        for (id, text) in [(4244, "answered io.systemd.UserDatabase.ServiceNotAvailable"), (4245, "sent no whole answer")] {
            let text = format!("the source 'sss' of /etc/nsswitch.conf: io.systemd.NameServiceSwitch {text}");
            assert_eq!(ask(id), (vec![], Some(text)));
        }
        let (all, unasked) = gather::<User>(&services(b"", b"", &["sss"]), Key::Any);
        assert_eq!((all.len(), unasked.is_some()), (2, true));
        // A service of the source systemd answers for itself.
        fs::rename(&socket, folder.join("io.systemd.Home")).unwrap();
        for (id, found, is_sure) in [(4242, 1, true), (4243, 0, true), (4244, 0, false)] {
            let (all, unasked) = systemd::<User>(Key::Id(id)).unwrap();
            assert_eq!((all.len(), unasked.is_none()), (found, is_sure), "{id}");
        }
        // Whether it puts somebody else into the group of an account. It has the accounts a and b
        // with groups of the same number, the group a, and b as a member of c.
        let joins = |group: &str, owner: &str| {
            systemd_joins(&Group::from_line(group.as_bytes()).unwrap(), &User::from_line(owner.as_bytes()).unwrap())
        };
        for (group, owner, wanted) in [
            // Accounts of systemd with nothing in this group.
            ("una:x:1000:", "una:x:1000:1000", false),
            ("una:x:1000:una", "una:x:1000:1000", false),
            // The same account in both.
            ("own:x:2:", "b:x:2:2", false),
            ("c:x:3:", "b:x:2:2", false),
            // A primary group, a member, the group itself, and another account of the same name.
            ("una:x:2:", "una:x:2:2", true),
            ("c:x:3:", "c:x:3:3", true),
            ("una:x:1:", "a:x:1:1", true),
            ("a:x:1000:", "una:x:1000:1000", true),
            ("una:x:1000:b", "b:x:1000:1000", true),
        ] {
            assert_eq!(joins(group, owner).unwrap(), wanted, "{group} {owner}");
        }
        let listener = UnixListener::bind(folder.join("io.systemd.Machine")).unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let mut stream = stream.unwrap();
                BufReader::new(&stream).read_until(0, &mut Vec::new()).unwrap();
                stream.write_all(b"{\"error\":\"io.systemd.UserDatabase.EnumerationNotSupported\"}\0").unwrap();
            }
        });
        assert_eq!(joins("una:x:1000:", "una:x:1000:1000").unwrap_err().kind(), io::ErrorKind::Unsupported);
        assert!(super::ask::<User>("io.systemd.Machine", Key::Any).unwrap().is_empty());
        drop(lab);
        fs::remove_dir_all(folder).unwrap();
    }
}
