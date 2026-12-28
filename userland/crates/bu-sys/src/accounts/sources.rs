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
use super::database::{services, Group, Table, User};
use crate::helper::getent;
use bu_json::Json;
use std::{
    collections::{BTreeMap, HashSet},
    ffi::OsStr,
    fs,
    io::{self, BufRead, BufReader, Read, Write},
    os::unix::{ffi::OsStrExt, net::UnixStream},
    path::{Path, PathBuf},
    time::Duration,
};

/// What a question is about.
#[derive(Clone, Copy)]
pub enum Key<'a> {
    Name(&'a [u8]),
    Id(u32),
    /// Everything that a source lists.
    Any,
}
impl Key<'_> {
    fn is(self, name: &[u8], id: u32) -> bool {
        match self {
            Self::Name(wanted) => wanted == name,
            Self::Id(wanted) => wanted == id,
            Self::Any => true,
        }
    }
    /// As a file name and as the key of the C library's service have it.
    fn text(self) -> Vec<u8> {
        match self {
            Self::Name(name) => name.to_vec(),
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
            let name = others.into_iter().find(|name| !is_sure(name))?;
            Some(io::Error::other(format!("nobody can tell whether {} has it", of(&name))))
        }
        Err(why) => Some(why),
    }
}
fn of(source: &str) -> String {
    format!("the source '{source}' of /etc/nsswitch.conf")
}
fn gather<T: Entry>(others: &[String], key: Key) -> Partial<T> {
    let (mut all, mut unasked) = (Vec::new(), None);
    for name in others {
        let mut doubt = None;
        let answer = match &name[..] {
            "extrausers" => extra(key),
            "systemd" => systemd(key),
            _ => {
                if matches!(key, Key::Any) {
                    // A directory can keep its list to itself, and few have it asked for.
                    doubt = Some(format!("nobody can tell whether {} has more accounts", of(name)));
                }
                foreign(name, key).map(|found| (found, None))
            }
        };
        let (found, why) = answer.unwrap_or_else(|why| (Vec::new(), Some(why)));
        let why = match why {
            Some(why) if is_gone(&why) => Some(format!("nothing answers for {}", of(name))),
            Some(why) => Some(format!("{}: {}", of(name), crate::errno::reason(&why))),
            None => doubt,
        };
        if let Some(why) = why {
            unasked.get_or_insert_with(|| io::Error::other(why));
        }
        all.extend(found);
    }
    (all, unasked)
}

/// The entries that a source has which is none of ours.
fn foreign<T: Entry>(source: &str, key: Key) -> Answer<T> {
    let word = key.text();
    // getent takes digits for an ID.
    if matches!(key, Key::Name(name) if name.iter().all(u8::is_ascii_digit)) {
        return Ok(Vec::new());
    }
    let question: &[&[u8]] = if matches!(key, Key::Any) { &[T::DATABASE] } else { &[T::DATABASE, &word] };
    let found: Vec<T> = match getent(&[b"-s", source.as_bytes()], question, 1 << 28) {
        Ok(text) => {
            let text = text.unwrap_or_default();
            text.split(|&b| b == b'\n').filter_map(T::from_line).filter(|entry| entry.is(key)).collect()
        }
        Err(why) if is_gone(&why) => ask("io.systemd.NameServiceSwitch", key)?,
        Err(why) => return Err(why),
    };
    // The sockets of sssd(8) and nslcd(8). That of sssd stays when it stops.
    let socket = match source {
        "sss" => "/var/lib/sss/pipes/nss",
        "ldap" => "/var/run/nslcd/socket",
        _ => return Ok(found),
    };
    if found.is_empty() && !cfg!(test) {
        UnixStream::connect(socket)?;
    }
    Ok(found)
}

/// The sources beside the two files.
fn named<T: Entry>() -> io::Result<Vec<String>> {
    let config = lines("/etc/nsswitch.conf")?;
    used(services(&config, T::DATABASE, &["files"]), &config, T::DATABASE, T::FILE)
}
/// A file, or nothing if it is not there.
fn lines(file: &str) -> io::Result<Vec<u8>> {
    match fs::read(file) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        text => text,
    }
}
fn used(sources: Vec<String>, config: &[u8], database: &[u8], file: &str) -> io::Result<Vec<String>> {
    // Most systems have files alone, and no more is asked of the system then.
    let mut others: Vec<_> = sources.into_iter().filter(|name| name != "files").collect();
    if others.is_empty() {
        return Ok(others);
    }
    let domain = crate::system_fields().ok().map(|own| own[5].as_bytes().to_vec());
    let is_used = |name: &str| !is_unused(name, Path::new("/"), domain.as_deref());
    if others.iter().any(|name| name == "compat") {
        let behind = compat(config, database, &lines(file)?);
        others.retain(|name| name != "compat" || behind.as_deref().is_some_and(is_used));
    }
    others.retain(|name| is_used(name));
    Ok(others)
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
            let is_part = |name: &[u8]| name.ends_with(b".conf") && !name.starts_with(b".");
            let parts = fs::read_dir(root.join("etc/sssd/conf.d")).map(|mut entries| {
                !entries.any(|entry| entry.map_or(true, |entry| is_part(entry.file_name().as_bytes())))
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
    services(config, &[database, b"_compat"].concat(), &["nis"]).into_iter().next()
}

/// How long a service can take to answer.
const PATIENCE: Duration = Duration::from_secs(20);

fn connect(socket: &Path) -> io::Result<UnixStream> {
    let stream = UnixStream::connect(socket)?;
    stream.set_read_timeout(Some(PATIENCE))?;
    stream.set_write_timeout(Some(PATIENCE))?;
    Ok(stream)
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
        Err(why) => _ = unasked.get_or_insert(why),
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
    let name = |why| io::Error::other(format!("{}: {}", file.display(), crate::errno::reason(&why)));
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
        None if text(&record, name).is_some() && !record.contains_key(id) && !matches!(key, Key::Name(_)) => Ok(None),
        None => Err(io::Error::other(format!("a record without a usable {name} and {id} for this machine"))),
    }
}

/// Ask a service for the entry of a key.
fn ask<T: Entry>(service: &str, key: Key) -> Answer<T> {
    let [name, id] = T::NAMES;
    let method = match T::TABLE {
        Table::Users => "GetUserRecord",
        Table::Groups => "GetGroupRecord",
    };
    let field = match key {
        // A record has no name that is not UTF-8.
        Key::Name(wanted) => match std::str::from_utf8(wanted) {
            Ok(wanted) => Some((name, Json::from(wanted))),
            Err(_) => return Ok(Vec::new()),
        },
        Key::Id(wanted) => Some((id, Json::number(wanted))),
        Key::Any => None,
    };
    let mut found = Vec::new();
    call(service, method, field, |reply| {
        let sent = |why| io::Error::other(format!("{service} sent {}", crate::errno::reason(&why)));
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
                // The second one is of a service that lists nothing, as others do not either.
                Some("NoRecordFound" | "EnumerationNotSupported") => Ok(()),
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

/// The groups that these sources put an account in. One that cannot be asked gives none.
pub fn memberships(name: &[u8]) -> Vec<u32> {
    let Ok(config) = lines("/etc/nsswitch.conf") else { return Vec::new() };
    // The line `initgroups` counts here if there is one, and else that of the groups.
    let own = services(&config, b"initgroups", &[""]);
    let own = if own == [""] { services(&config, Group::DATABASE, &["files"]) } else { own };
    let mut ids = Vec::new();
    for source in used(own, &config, Group::DATABASE, Group::FILE).unwrap_or_default() {
        match &source[..] {
            "extrausers" => {
                let groups = lines(Group::EXTRA).unwrap_or_default();
                ids.extend(super::database::listing(&groups, name));
            }
            "systemd" => {
                for service in running().unwrap_or_default() {
                    ids.extend(member(&service, name));
                }
                ids.extend(linked(name));
            }
            _ => match getent(&[b"-s", source.as_bytes()], &[b"initgroups", name], 1 << 24) {
                // The name, and then the numbers.
                Ok(text) => {
                    let text = text.unwrap_or_default();
                    let words = text.strip_prefix(name).unwrap_or_default().split(u8::is_ascii_whitespace);
                    ids.extend(words.filter_map(crate::identity::parse::id));
                }
                Err(_) => ids.extend(member("io.systemd.NameServiceSwitch", name)),
            },
        }
    }
    ids
}
/// The groups that a service puts an account in.
fn member(service: &str, name: &[u8]) -> Vec<u32> {
    let mut groups = Vec::new();
    if let Ok(name) = std::str::from_utf8(name) {
        let _ = call(service, "GetMemberships", Some(("userName", name.into())), |reply| {
            groups.extend(text(reply, "groupName"));
            Ok(())
        });
    }
    groups.iter().filter_map(|group| super::group(group)).map(|group| group.gid).collect()
}
/// The groups of the files USER:GROUP.membership of nss-systemd(8). Their names say it all.
fn linked(name: &[u8]) -> Vec<u32> {
    let mut ids = Vec::new();
    let mut seen = HashSet::new();
    let all = FOLDERS.iter().filter_map(|folder| files(Path::new(folder), "membership", Key::Any).ok());
    for file in all.flatten() {
        let both = file.file_stem().unwrap_or_default().to_owned();
        let group = both.as_bytes().strip_prefix(name).and_then(|group| group.strip_prefix(b":"));
        let counts = seen.insert(both.clone()) && fs::metadata(&file).is_ok_and(|own| own.len() > 0);
        if let Some(group) = group.filter(|_| counts) {
            ids.extend(super::group(group).map(|group| group.gid));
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
            } else {
                b"{\"continues\":true,\"parameters\":{\"record\":{\"userName\":\"a\",\"uid\":1}}}\0{\"parameters\":{\"record\":{\"userName\":\"b\",\"uid\":2}}}\0"
            };
            stream.write_all(answer).unwrap();
        }
    }

    /// What systemd-userdbd says of other sources, and services that answer for themselves.
    #[test]
    fn absence() {
        let folder = sockets();
        fs::create_dir_all(&folder).unwrap();
        let ask = |id| {
            let (found, unasked) = gather::<User>(&["sss".into()], Key::Id(id));
            (found.into_iter().map(|user| user.name).collect::<Vec<_>>(), unasked.map(|why| why.to_string()))
        };
        let none = "nothing answers for the source 'sss' of /etc/nsswitch.conf";
        assert_eq!(ask(4243), (vec![], Some(none.into())));
        let socket = folder.join("io.systemd.NameServiceSwitch");
        let listener = UnixListener::bind(&socket).unwrap();
        std::thread::spawn(|| serve(listener));
        assert_eq!(ask(4242), (vec![b"away".to_vec()], None));
        assert_eq!(ask(4243), (vec![], None));
        for (id, text) in [(4244, "answered io.systemd.UserDatabase.ServiceNotAvailable"), (4245, "sent no whole answer")] {
            let text = format!("the source 'sss' of /etc/nsswitch.conf: io.systemd.NameServiceSwitch {text}");
            assert_eq!(ask(id), (vec![], Some(text)));
        }
        let (all, unasked) = gather::<User>(&["sss".into()], Key::Any);
        assert_eq!((all.len(), unasked.is_some()), (2, true));
        // A service of the source systemd answers for itself.
        fs::rename(&socket, folder.join("io.systemd.Home")).unwrap();
        for (id, found, is_sure) in [(4242, 1, true), (4243, 0, true), (4244, 0, false)] {
            let (all, unasked) = systemd::<User>(Key::Id(id)).unwrap();
            assert_eq!((all.len(), unasked.is_none()), (found, is_sure), "{id}");
        }
        fs::remove_dir_all(folder).unwrap();
    }
}
