//! The accounts that a Linux system has beside /etc/passwd and /etc/group, for a program
//! that cannot load the modules of the system's C library.
//!
//! nsswitch.conf(5) names the sources. Three things answer for them over a socket or in
//! files that have a description:
//!
//! - nscd(8) knows what every source of the system says. The C library of these programs
//!   has asked it by the time a question comes here.
//! - `extrausers` is two more files, as the README of libnss-extrausers says.
//! - `systemd` is the services that have a socket in /run/systemd/userdb, and the files of
//!   nss-systemd(8). The interface is https://systemd.io/USER_GROUP_API, the messages are
//!   those of https://varlink.org, and https://systemd.io/USER_RECORD describes a record.
//!   systemd-userdbd.service(8) answers there for every other source too.
//!
//! When a source is named and nothing answers for it, nobody can say that an account is
//! not there. So that is an error, and not an answer.
use super::database::{services, Group, Table, User};
use bu_json::Json;
use std::{
    collections::BTreeMap,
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
type Fields = BTreeMap<String, Json>;

/// An account or a group.
pub trait Entry: Sized {
    const TABLE: Table;
    /// Its file, its name in nsswitch.conf(5), and the file of `extrausers`.
    const FILE: &'static str;
    const DATABASE: &'static [u8];
    const EXTRA: &'static str;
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
        Json::Number(digits) => digits.parse().ok(),
        _ => None,
    }
}
/// A field that can also stand in the part that a home folder has for this machine.
fn bound<T>(record: &Fields, get: impl Fn(&Fields) -> Option<T>) -> Option<T> {
    get(record).or_else(|| match record.get("binding")? {
        Json::Object(machines) => machines.values().find_map(|machine| match machine {
            Json::Object(fields) => get(fields),
            _ => None,
        }),
        _ => None,
    })
}

impl Entry for User {
    const TABLE: Table = Table::Users;
    const FILE: &'static str = "/etc/passwd";
    const DATABASE: &'static [u8] = b"passwd";
    const EXTRA: &'static str = "/var/lib/extrausers/passwd";
    fn from_line(line: &[u8]) -> Option<Self> {
        Self::parse(line)
    }
    /// What a record lacks is as nss-systemd(8) of systemd 257 has it.
    fn from_record(record: &Fields) -> Option<Self> {
        let name = text(record, "userName")?;
        let uid = bound(record, |fields| number(fields, "uid"))?;
        let regular = text(record, "disposition").is_none_or(|kind| kind == b"regular");
        let home = || if regular { [b"/home/", &name[..]].concat() } else { b"/".to_vec() };
        let shell = if regular { &b"/bin/bash"[..] } else { b"/usr/sbin/nologin" };
        Some(Self {
            uid,
            gid: bound(record, |fields| number(fields, "gid")).unwrap_or(uid),
            gecos: text(record, "realName").unwrap_or_else(|| name.clone()),
            home: bound(record, |fields| text(fields, "homeDirectory")).unwrap_or_else(home),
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
    fn from_line(line: &[u8]) -> Option<Self> {
        Self::parse(line)
    }
    fn from_record(record: &Fields) -> Option<Self> {
        let members = match record.get("members") {
            Some(Json::Array(names)) => &names[..],
            _ => &[],
        };
        let members = members.iter().filter_map(|name| match name {
            Json::String(name) => Some(name.clone().into_bytes()),
            _ => None,
        });
        Some(Self { name: text(record, "groupName")?, gid: number(record, "gid")?, members: members.collect() })
    }
    fn is(&self, key: Key) -> bool {
        key.is(&self.name, self.gid)
    }
    fn is_extra(&self) -> bool {
        true
    }
}

/// The entry of a key: what the C library says, or else what the sources that it does not
/// ask say. An error says that one of them could not be asked, and that no other has it.
pub fn complete<T: Entry>(library: io::Result<Option<T>>, key: Key) -> io::Result<Option<T>> {
    if let Err(why) = library {
        // It reads the file first. An nscd that does not serve this table makes it fail,
        // and that says nothing about the file.
        let Ok(lines) = fs::read(T::FILE) else { return Err(why) };
        let mut entries = lines.split(|&b| b == b'\n').filter_map(T::from_line);
        if let Some(found) = entries.find(|entry| entry.is(key)) {
            return Ok(Some(found));
        }
    } else if matches!(library, Ok(Some(_))) {
        return library;
    }
    let others = named::<T>()?;
    if others.is_empty() || cache_lacks(T::TABLE, key) {
        return Ok(None);
    }
    let (found, unasked) = gather(&others, key);
    match (found.into_iter().next(), unasked) {
        (None, Some(why)) => Err(why),
        (found, _) => Ok(found),
    }
}
/// Everything that the sources beside the two files list, and why one could not be asked.
pub fn list<T: Entry>() -> (Vec<T>, Option<io::Error>) {
    named::<T>().map_or_else(|why| (Vec::new(), Some(why)), |others| gather(&others, Key::Any))
}
fn gather<T: Entry>(others: &[String], key: Key) -> (Vec<T>, Option<io::Error>) {
    let (mut all, mut unasked) = (Vec::new(), None);
    for source in others {
        let answer = match &source[..] {
            "extrausers" => extra(key),
            "systemd" => systemd(key),
            // systemd-userdbd asks any other one through the system's C library.
            _ => ask("io.systemd.NameServiceSwitch", key),
        };
        match answer {
            Ok(found) => all.extend(found),
            Err(why) => {
                let text = if is_gone(&why) {
                    format!("nothing answers for the source '{source}' of /etc/nsswitch.conf")
                } else {
                    format!("the source '{source}' of /etc/nsswitch.conf: {}", crate::errno::reason(&why))
                };
                unasked.get_or_insert_with(|| io::Error::other(text));
            }
        }
    }
    (all, unasked)
}

/// The sources beside the two files.
fn named<T: Entry>() -> io::Result<Vec<String>> {
    let config = match fs::read("/etc/nsswitch.conf") {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        config => config?,
    };
    let mut others = services(&config, T::DATABASE, &["files"]);
    // Lines with a plus put accounts of NIS among those of the file.
    for source in &mut others {
        if source == "compat" {
            let lines = fs::read(T::FILE).unwrap_or_default();
            let mut lines = lines.split(|&b| b == b'\n');
            *source = if lines.any(|line| line.starts_with(b"+")) { "nis" } else { "files" }.into();
        }
    }
    // Without a domain, NIS has nothing.
    let domain = crate::system_fields().ok().map(|own| own[5].as_bytes().to_vec());
    let no_domain = domain.is_none_or(|name| name.is_empty() || name == b"(none)");
    // Red Hat's systems name SSSD where only the module of the C library is installed. The
    // package of the service brings the folder of its data.
    let no_sssd = !Path::new("/var/lib/sss").exists();
    others.retain(|source| match &source[..] {
        "files" => false,
        "nis" => !no_domain,
        "sss" => !no_sssd,
        _ => true,
    });
    Ok(others)
}

/// How long a service can take to answer.
const PATIENCE: Duration = Duration::from_secs(20);

fn connect(socket: &Path) -> io::Result<UnixStream> {
    let stream = UnixStream::connect(socket)?;
    stream.set_read_timeout(Some(PATIENCE))?;
    stream.set_write_timeout(Some(PATIENCE))?;
    Ok(stream)
}

/// Whether nscd(8) asked every source, and none has the key. The C library says only that
/// it found nothing, also when nscd does not run or does not serve this table.
///
/// The request and the first two words of the answer were seen with strace(1) between Debian
/// 13's nscd 2.41, unscd 0.54, and nsncd 1.5.1 and the C library of these programs: three
/// words (2, the kind of the question, and the length of the key with its NUL), and the
/// key. The answer's second word is 1 for an entry, 0 for none, and -1 for a table that is not
/// served.
fn cache_lacks(table: Table, key: Key) -> bool {
    let kind: i32 = match (table, key) {
        (Table::Users, Key::Name(_)) => 0,
        (Table::Users, Key::Id(_)) => 1,
        (Table::Groups, Key::Name(_)) => 2,
        (Table::Groups, Key::Id(_)) => 3,
        (_, Key::Any) => return false,
    };
    let ask = || -> io::Result<bool> {
        let mut key = key.text();
        key.push(0);
        let mut request = Vec::new();
        for word in [2, kind, key.len() as i32] {
            request.extend(word.to_ne_bytes());
        }
        request.extend(key);
        let mut stream = connect(Path::new("/var/run/nscd/socket"))?;
        stream.write_all(&request)?;
        let mut answer = [0; 8];
        stream.read_exact(&mut answer)?;
        Ok(answer[4..] == [0; 4])
    };
    ask().unwrap_or(false)
}

/// The two files of `extrausers`.
fn extra<T: Entry>(key: Key) -> Answer<T> {
    let lines = match fs::read(T::EXTRA) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        lines => lines?,
    };
    let entries = lines.split(|&b| b == b'\n').filter_map(T::from_line);
    Ok(entries.filter(|entry| entry.is(key) && entry.is_extra()).collect())
}

/// Where the services have their sockets. A test has its own.
fn sockets() -> PathBuf {
    if cfg!(test) {
        std::env::temp_dir().join(format!("bu-userdb-{}", std::process::id()))
    } else {
        "/run/systemd/userdb".into()
    }
}
const EVERYTHING: &str = "io.systemd.Multiplexer";

/// The source `systemd`. nss-systemd(8) has root and nobody even when the files do not.
/// Debian 13's calls the group of nobody nogroup.
fn systemd<T: Entry>(key: Key) -> Answer<T> {
    let (ending, always): (_, [&[u8]; 2]) = match T::TABLE {
        Table::Users => (
            "user",
            [b"root:x:0:0:Super User:/root:/bin/sh", b"nobody:x:65534:65534:Kernel Overflow User:/:/usr/sbin/nologin"],
        ),
        Table::Groups => ("group", [b"root:x:0:", b"nogroup:x:65534:"]),
    };
    let always = always.into_iter().filter_map(T::from_line).filter(|entry| entry.is(key));
    let (mut found, mut unasked) = (Vec::new(), None);
    match ask(EVERYTHING, key) {
        Err(e) if is_gone(&e) => {
            for service in running()? {
                match ask(&service, key) {
                    Ok(more) => found.extend(more),
                    Err(e) => unasked = Some(e),
                }
            }
            for folder in ["/etc/userdb", "/run/userdb", "/run/host/userdb", "/usr/lib/userdb"] {
                let records = records(Path::new(folder), ending, key).unwrap_or_default().into_iter();
                found.extend(records.filter_map(|record| entry(&record)).filter(|entry: &T| entry.is(key)));
            }
        }
        answer => found = answer?,
    }
    found.extend(always);
    match unasked {
        Some(why) if found.is_empty() || matches!(key, Key::Any) => Err(why),
        _ => Ok(found),
    }
}
/// The records in a folder, whose files have the name and the ID of what they are about.
fn records(folder: &Path, ending: &str, key: Key) -> io::Result<Vec<Json>> {
    let mut files = Vec::new();
    for file in fs::read_dir(folder)? {
        let name = file?.file_name();
        let Some(stem) = name.as_bytes().strip_suffix(ending.as_bytes()).and_then(|name| name.strip_suffix(b".")) else {
            continue;
        };
        if matches!(key, Key::Any) || stem == key.text() {
            files.push(folder.join(&name));
        }
    }
    let texts = files.iter().filter_map(|file| fs::read_to_string(file).ok());
    Ok(texts.filter_map(|text| Json::parse(&text).ok()).collect())
}
/// The services that have a socket.
fn running() -> io::Result<Vec<String>> {
    let entries = match fs::read_dir(sockets()) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        entries => entries?,
    };
    let names = entries.map(|entry| Ok(entry?.file_name().into_string().unwrap_or_default()));
    names.filter(|name| !matches!(name, Ok(name) if name == EVERYTHING || name.is_empty())).collect()
}
fn is_gone(e: &io::Error) -> bool {
    matches!(e.kind(), io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused)
}
fn entry<T: Entry>(record: &Json) -> Option<T> {
    match record {
        Json::Object(record) => T::from_record(record),
        _ => None,
    }
}

/// Ask a service for the entry of a key.
fn ask<T: Entry>(service: &str, key: Key) -> Answer<T> {
    let (method, name, id) = match T::TABLE {
        Table::Users => ("GetUserRecord", "userName", "uid"),
        Table::Groups => ("GetGroupRecord", "groupName", "gid"),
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
        found.extend(reply.get("record").and_then(entry).filter(|entry: &T| entry.is(key)));
        if found.is_empty() {
            return Err(io::Error::other(format!("{service} sent a record that makes no sense")));
        }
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
    let mut ids = Vec::new();
    for source in named::<Group>().unwrap_or_default() {
        if source == "extrausers" {
            let lines = fs::read(Group::EXTRA).unwrap_or_default();
            let groups = lines.split(|&b| b == b'\n').filter_map(Group::parse);
            let groups = groups.filter(|group| group.members.iter().any(|member| member == name));
            ids.extend(groups.map(|group| group.gid));
            continue;
        }
        let Ok(name) = std::str::from_utf8(name) else { continue };
        let _ = call(EVERYTHING, "GetMemberships", Some(("userName", name.into())), |reply| {
            if let Some(group) = text(reply, "groupName") {
                ids.extend(super::group(&group).map(|group| group.gid));
            }
            Ok(())
        });
    }
    ids
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;

    fn record<T: Entry>(text: &str) -> Option<T> {
        entry(&Json::parse(text).unwrap())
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
        // A home of its own has the numbers for each machine.
        let user: User =
            record(r#"{"userName":"h","binding":{"m":{"uid":60001,"gid":60001,"homeDirectory":"/home/x"}}}"#).unwrap();
        assert_eq!((user.uid, &user.home[..]), (60001, &b"/home/x"[..]));
        for text in [r#"{"userName":"a"}"#, r#"{"uid":1}"#, r#"{"userName":"a","uid":-1}"#, "[]"] {
            assert_eq!(record::<User>(text), None, "{text}");
        }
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

    /// Only a source that answered can say that an account is not there.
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
        assert_eq!((all.len(), unasked.is_none()), (2, true));
        fs::remove_dir_all(folder).unwrap();
    }
}
