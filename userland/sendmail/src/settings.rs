//! The relay, the certificates, and the logins that the administrator names: a few lines of
//! /etc/mail/sendmail.cf, and /etc/mail/authinfo.
use crate::{
    address::NAMES,
    filter::Filter,
    options::Options,
    policy::RELAYS,
    relay::Reply,
    rules::Rules,
    said, shown,
    tables::{Class, Source},
};
use bu_tls::{Authorities, Identity};
use std::{
    collections::BTreeMap,
    ffi::OsStr,
    fs,
    io::{self, Read},
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::{Path, PathBuf},
};

const FILE: &str = "/etc/mail/sendmail.cf";
const LOGINS: &str = "/etc/mail/authinfo";
/// The mailers of the original that speak SMTP.
pub const MAILERS: [&[u8]; 5] = [b"smtp", b"esmtp", b"smtp8", b"dsmtp", b"relay"];

/// How to sign in.
#[derive(Debug, PartialEq, Eq)]
pub struct Login {
    /// The user to act as, if it is not the one that signs in.
    pub user: Vec<u8>,
    pub name: Vec<u8>,
    pub password: Vec<u8>,
    /// The mechanisms to use, or none for any.
    pub ways: Vec<Vec<u8>>,
}

/// What the lines of the configuration say.
#[derive(Clone, Default)]
pub struct Settings {
    /// The host and the port of the relay.
    pub relay: Option<Vec<u8>>,
    pub port: Option<Vec<u8>>,
    authorities: Option<PathBuf>,
    folder: Option<PathBuf>,
    certificate: Option<PathBuf>,
    key: Option<PathBuf>,
    logins: Option<PathBuf>,
    /// The file with those who may log in at the mail server.
    pub people: Option<PathBuf>,
    pub rules: Rules,
    /// The classes w, R, VirtHost, and G: more names of this host, more domains to relay for, and
    /// the domains of virtusertable and of genericstable.
    pub names: Class,
    pub relays: Class,
    pub hosts: Class,
    pub domains: Class,
    /// The files of mailertable, virtusertable, and genericstable.
    pub tables: [Option<Source>; 3],
    /// The ports of the mailers that have their own.
    pub ports: BTreeMap<Vec<u8>, Vec<u8>>,
    /// What is wrong with the options of the mail server, which hinders nobody else.
    pub wrong: Option<String>,
}

/// The kinds of tables whose text makemap(8) reads.
const KINDS: [&[u8]; 7] = [b"hash", b"btree", b"dbm", b"cdb", b"lmdb", b"text", b"implicit"];

fn path(text: &[u8]) -> Option<PathBuf> {
    (!text.is_empty()).then(|| PathBuf::from(OsStr::from_bytes(text)))
}
fn trouble(path: &Path, e: &io::Error) -> Reply {
    Reply::trouble(&format!("{}: {}", path.display(), bu_diag::file_error(e)))
}

impl Settings {
    /// Read this file, or that of the system if it exists.
    pub fn read(file: Option<&Path>) -> io::Result<Self> {
        let path = file.unwrap_or(Path::new(FILE));
        match fs::read(path) {
            Ok(text) => Self::parse(&text).map_err(|text| said(text, 78)),
            Err(e) if file.is_none() && e.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => {
                let why = bu_diag::file_error(&e);
                Err(said(format!("cannot open {}: {why}", path.display()), 72))
            }
        }
    }

    fn parse(text: &[u8]) -> Result<Self, String> {
        // A line that starts with a blank continues the one before.
        let mut lines: Vec<Vec<u8>> = Vec::new();
        for line in text.split(|&b| b == b'\n') {
            match lines.last_mut() {
                Some(last) if matches!(line.first(), Some(b' ' | b'\t')) => last.extend(line),
                _ => lines.push(line.to_vec()),
            }
        }
        let mut set = Self::default();
        let mut smart = &b""[..];
        for line in &lines {
            let rest = line.get(1..).unwrap_or_default().trim_ascii();
            match line.first() {
                Some(b'D') if rest.starts_with(b"S") => smart = rest[1..].trim_ascii(),
                Some(b'O') if line.get(1) == Some(&b' ') => {
                    let end = rest.iter().position(|&b| b == b'=').unwrap_or(rest.len());
                    let value = rest.get(end + 1..).unwrap_or_default().trim_ascii();
                    let name = rest[..end].trim_ascii();
                    match name.to_ascii_lowercase().as_slice() {
                        b"cacertfile" => set.authorities = path(value),
                        b"cacertpath" => set.folder = path(value),
                        b"clientcertfile" => set.certificate = path(value),
                        b"clientkeyfile" => set.key = path(value),
                        _ => {
                            if let Err(why) = set.rules.set(name, value) {
                                set.wrong.get_or_insert(why);
                            }
                        }
                    }
                }
                Some(b'X') => match Filter::parse(rest) {
                    Ok(filter) => set.rules.filters.push(filter),
                    Err(why) => {
                        set.wrong.get_or_insert(why);
                    }
                },
                Some(kind @ (b'C' | b'F')) => {
                    let Some((class, list)) = set.class(rest) else {
                        continue;
                    };
                    let mut words = list.split(u8::is_ascii_whitespace).filter(|w| !w.is_empty());
                    if *kind == b'C' {
                        // A macro or another class has no value here.
                        class.names.extend(words.filter(|w| !w.contains(&b'$')).map(<[u8]>::to_vec));
                    } else {
                        let mut file = words.next().unwrap_or_default();
                        let optional = file == b"-o";
                        if optional {
                            file = words.next().unwrap_or_default();
                        }
                        // The usual file counts in any case.
                        if file.starts_with(b"/") && ![NAMES.as_bytes(), RELAYS.as_bytes()].contains(&file) {
                            class.lists.extend(path(file).map(|file| (file, optional)));
                        }
                    }
                }
                Some(b'K') => {
                    let mut words = rest
                        .split(u8::is_ascii_whitespace)
                        .filter(|w| !w.is_empty());
                    let name = words.next();
                    let kind = words.next().unwrap_or_default();
                    // The flags come before the file.
                    let mut optional = false;
                    let file = words.find(|w| {
                        optional |= *w == b"-o";
                        w[0] != b'-'
                    });
                    let known = KINDS.contains(&kind) && file.is_some_and(|file| file[0] == b'/');
                    let file = file.and_then(path);
                    // The text is beside the form that makemap(8) makes of it.
                    let table = |file: &Option<PathBuf>| match file {
                        Some(file) if known && file.extension() == Some(OsStr::new("db")) => {
                            Some(Source::File(file.with_extension(""), optional))
                        }
                        Some(file) if known => Some(Source::File(file.clone(), optional)),
                        _ => Some(Source::Other(shown(kind))),
                    };
                    match name {
                        Some(b"mailertable") => set.tables[0] = table(&file),
                        Some(b"virtuser") => set.tables[1] = table(&file),
                        Some(b"generics") => set.tables[2] = table(&file),
                        Some(b"authinfo") => set.logins = file,
                        Some(b"logins") => set.people = file,
                        _ => {}
                    }
                }
                Some(b'M') => {
                    let mut fields = rest.split(|&b| b == b',');
                    let name = fields.next().unwrap_or_default().trim_ascii();
                    // The third word of its A field is the port.
                    let port = fields.find_map(|field| {
                        let field = field.trim_ascii().strip_prefix(b"A=")?;
                        field.split(u8::is_ascii_whitespace).filter(|w| !w.is_empty()).nth(2)
                    });
                    if let Some(port) = port {
                        set.ports.entry(name.to_vec()).or_insert(port.to_vec());
                    }
                }
                _ => {}
            }
        }
        if smart.is_empty() {
            return Ok(set);
        }
        let wrong = || format!("DS{}: no host that SMTP reaches", shown(smart));
        let colon = smart.iter().position(|&b| b == b':');
        let (mailer, host) = match colon.filter(|_| smart[0] != b'[') {
            Some(at) => (&smart[..at], &smart[at + 1..]),
            None => (&b"relay"[..], smart),
        };
        let bare = host
            .strip_prefix(b"[")
            .and_then(|host| host.strip_suffix(b"]"));
        let host = bare.unwrap_or(host);
        let host = host.strip_prefix(b"IPv6:").unwrap_or(host);
        let odd = |b: &u8| !b.is_ascii_graphic() || b"[]@%!$/,;".contains(b);
        if !MAILERS.contains(&mailer) || host.is_empty() || host.iter().any(odd) {
            return Err(wrong());
        }
        set.relay = Some(host.to_vec());
        set.port = set.ports.get(mailer).cloned();
        Ok(set)
    }

    /// The class that a line is about, and what the line says of it.
    fn class<'a>(&mut self, text: &'a [u8]) -> Option<(&mut Class, &'a [u8])> {
        let (name, rest) = match text {
            [b'{', rest @ ..] => {
                let end = rest.iter().position(|&b| b == b'}')?;
                (&rest[..end], &rest[end + 1..])
            }
            _ => text.split_at_checked(1)?,
        };
        let class = match name {
            b"w" => &mut self.names,
            b"R" => &mut self.relays,
            b"VirtHost" => &mut self.hosts,
            b"G" => &mut self.domains,
            _ => return None,
        };
        Some((class, rest))
    }

    /// The options of the mail server, with those of the command line.
    pub fn rules_with(&self, set: &Options) -> io::Result<Rules> {
        let mut rules = self.rules.clone();
        for (name, value) in &set.rules {
            rules.set(name, value).map_err(|why| said(why, 78))?;
        }
        Ok(rules)
    }

    /// Whom to trust, or None for the authorities of the system.
    pub fn authorities(&self) -> Result<Option<Authorities>, Reply> {
        let mut all = None;
        if let Some(path) = &self.authorities {
            let text = fs::read(path).map_err(|e| trouble(path, &e))?;
            let none = || Reply::trouble(&format!("{}: no certificate", path.display()));
            all = Some(Authorities::read(&text).ok_or_else(none)?);
        }
        if let Some(path) = &self.folder {
            // One that cannot be read would leave nobody to trust, and not say why.
            fs::read_dir(path).map_err(|e| trouble(path, &e))?;
            let folder = Authorities::hashed(path);
            match &mut all {
                Some(all) => all.join(folder),
                None => all = Some(folder),
            }
        }
        Ok(all)
    }

    /// The certificate to show a relay that asks for one.
    pub fn identity(&self) -> Result<Option<Identity>, Reply> {
        let (certificate, key) = match (&self.certificate, &self.key) {
            (None, None) => return Ok(None),
            (Some(certificate), Some(key)) => (certificate, key),
            _ => {
                let text = "ClientCertFile and ClientKeyFile need each other";
                return Err(Reply::trouble(text));
            }
        };
        let chain = fs::read(certificate).map_err(|e| trouble(certificate, &e))?;
        let secret = fs::read(key).map_err(|e| trouble(key, &e))?;
        Identity::read(&chain, &secret)
            .map(Some)
            .map_err(|e| Reply::trouble(&format!("{}: {e}", key.display())))
    }

    /// How to sign in to one of these, the first one first, or to any host. With `near` this
    /// host itself is the relay, which seldom wants to know, so that a user who may not read
    /// the file does without.
    pub fn login(&self, hosts: [&[u8]; 2], near: bool) -> Result<Option<Login>, Reply> {
        let path = self.logins.as_deref().unwrap_or(Path::new(LOGINS));
        let mut file = match fs::File::open(path) {
            Ok(file) => file,
            Err(e) if self.logins.is_none() && e.kind() == io::ErrorKind::NotFound => {
                return Ok(None);
            }
            Err(e) if near && e.kind() == io::ErrorKind::PermissionDenied => return Ok(None),
            Err(e) => return Err(trouble(path, &e)),
        };
        let mode = file.metadata().map_err(|e| trouble(path, &e))?.mode();
        if mode & 0o004 != 0 {
            let text = format!("{}: everybody can read the passwords", path.display());
            return Err(Reply::trouble(&text));
        }
        let mut text = Vec::new();
        file.read_to_end(&mut text).map_err(|e| trouble(path, &e))?;
        find(&text, &[hosts[0], hosts[1], b""])
            .map_err(|line| Reply::trouble(&format!("{}: line {line} is wrong", path.display())))
    }
}

/// The login of the first of the hosts that has one, or the number of a wrong line.
fn find(text: &[u8], hosts: &[&[u8]]) -> Result<Option<Login>, usize> {
    let mut best: Option<(usize, Login)> = None;
    for (i, line) in text.split(|&b| b == b'\n').enumerate() {
        let line = line.trim_ascii();
        if line.is_empty() || line[0] == b'#' {
            continue;
        }
        let end = line.iter().position(u8::is_ascii_whitespace);
        let (key, value) = line.split_at(end.unwrap_or(line.len()));
        let tag = b"AuthInfo:";
        let host = key.get(..tag.len()).filter(|t| t.eq_ignore_ascii_case(tag));
        let host = host.map(|_| &key[tag.len()..]).ok_or(i + 1)?;
        let host = host
            .strip_prefix(b"[")
            .and_then(|host| host.strip_suffix(b"]"))
            .unwrap_or(host);
        let login = login(value).ok_or(i + 1)?;
        let place = hosts.iter().position(|h| h.eq_ignore_ascii_case(host));
        if let Some(place) = place.filter(|at| best.as_ref().is_none_or(|(b, _)| at < b)) {
            best = Some((place, login));
        }
    }
    Ok(best.map(|(_, login)| login))
}

/// The items of one line, most of them in quotes: a letter, a colon, and a text, or an equals
/// sign and a text in Base64.
fn login(mut text: &[u8]) -> Option<Login> {
    let (mut user, mut name, mut password, mut ways) = (None, None, None, Vec::new());
    loop {
        text = text.trim_ascii_start();
        if text.is_empty() {
            break;
        }
        let (item, rest) = if text[0] == b'"' {
            let end = text[1..].iter().position(|&b| b == b'"')? + 1;
            (&text[1..end], &text[end + 1..])
        } else {
            let end = text.iter().position(u8::is_ascii_whitespace);
            text.split_at(end.unwrap_or(text.len()))
        };
        text = rest;
        let value = match item.get(1)? {
            b':' => item[2..].to_vec(),
            b'=' => bu_dns::text::unbase64(std::str::from_utf8(&item[2..]).ok()?)?,
            _ => return None,
        };
        // It would end the item in what goes to the relay.
        if value.contains(&0) {
            return None;
        }
        match item[0].to_ascii_uppercase() {
            b'U' => user = Some(value),
            b'I' => name = Some(value),
            b'P' => password = Some(value),
            // Only DIGEST-MD5 has a realm, which is not here.
            b'R' => {}
            b'M' => ways.extend(
                value
                    .split(u8::is_ascii_whitespace)
                    .filter(|w| !w.is_empty())
                    .map(<[u8]>::to_ascii_uppercase),
            ),
            _ => return None,
        }
    }
    let name = name.or_else(|| user.clone())?;
    let user = user.filter(|user| *user != name).unwrap_or_default();
    Some(Login {
        user,
        name,
        password: password?,
        ways,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_relay_of_the_configuration() {
        let read = |text: &str| {
            let set = Settings::parse(text.as_bytes()).ok()?;
            let text = |part: Option<Vec<u8>>| String::from_utf8(part.unwrap_or_default()).unwrap();
            Some((text(set.relay), text(set.port)))
        };
        let pair = |host: &str, port: &str| Some((host.to_string(), port.to_string()));
        assert_eq!(read("# DSx\nDS\n"), pair("", ""));
        assert_eq!(read("DSmail.example.org\n"), pair("mail.example.org", ""));
        let mailers = "Mrelay,\tP=[IPC], F=m,\n\t\tE=\\r\\n,\n\t\tA=TCP $h 587\n\
            Mesmtp, P=[IPC], A=TCP $h\n";
        let with = |smart: &str| read(&format!("{smart}\n{mailers}"));
        assert_eq!(
            with("DS[mail.example.org]"),
            pair("mail.example.org", "587")
        );
        assert_eq!(with("DSesmtp:[192.0.2.1]"), pair("192.0.2.1", ""));
        assert_eq!(
            with("DSrelay:[IPv6:2001:db8::1]"),
            pair("2001:db8::1", "587")
        );
        assert_eq!(with("DSlocal:ann"), None);
        assert_eq!(with("DSann@example.org"), None);
    }

    #[test]
    fn the_names_of_the_host() {
        let text = b"Cwone.example two.example\nC{w}three.example $j\nCWfour.example\nCw $=X\n\
            Fw/a/list\nFw-o /b/list %[^#]\nF{w} /c/list\nFw|/bin/names\nFw/etc/mail/local-host-names\n";
        let set = Settings::parse(text).unwrap();
        assert_eq!(set.names.names, [&b"one.example"[..], b"two.example", b"three.example"]);
        let lists = [("/a/list", false), ("/b/list", true), ("/c/list", false)];
        assert_eq!(set.names.lists, lists.map(|(file, optional)| (file.into(), optional)));
    }

    #[test]
    fn the_tables_of_addresses() {
        let text = b"C{VirtHost}a.example\nF{VirtHost}/a/hosts\nCGg.example\nCRr.example $=w\nFR-o /etc/mail/relay-domains %[^#]\n\
            C{Other}x.example\nC{G\nC\nKmailertable hash -o /a/ways\nKvirtuser hash /a/people.db\nKgenerics ldap -k (x)\n\
            Kaccess hash /a/access\nMesmtp,\tP=[IPC],\n\tA=TCP $h 2525\nMlocal, P=/bin/x, A=mail -d $u\n";
        let set = Settings::parse(text).unwrap();
        assert_eq!(set.hosts, Class { names: vec![b"a.example".to_vec()], lists: vec![("/a/hosts".into(), false)] });
        assert_eq!((&set.domains.names[..], &set.relays.names[..]), (&[b"g.example".to_vec()][..], &[b"r.example".to_vec()][..]));
        assert!(set.names == Class::default() && set.relays.lists.is_empty());
        let file = |path: &str, optional| Some(Source::File(path.into(), optional));
        assert_eq!(set.tables, [file("/a/ways", true), file("/a/people", false), Some(Source::Other("ldap".into()))]);
        assert_eq!(set.ports[&b"esmtp"[..]], b"2525");
    }

    /// What only the server cannot do leaves the others their mail.
    #[test]
    fn a_wrong_option_of_the_server_is_kept() {
        let set = Settings::parse(b"O MaxMessageSize=9\nO DaemonPortOptions=M=b\nO X=1\n").unwrap();
        assert_eq!(set.rules.largest, 9);
        assert!(set.wrong.unwrap().contains("DaemonPortOptions"));
    }

    #[test]
    fn the_login_of_a_host() {
        let text = b"# ours\nAuthInfo: \"U:any\" \"P:one\"\n\
            authinfo:mail.example.org \"U:root\" \"I:ann\" \"P=dHdvIHdvcmRz\" \"M:PLAIN login\"\n\
            AuthInfo:[192.0.2.1] I:bo P:three\n";
        let find = |host: &[u8], ip: &[u8]| find(text, &[host, ip, b""]).unwrap().unwrap();
        let ann = find(b"Mail.example.org", b"192.0.2.1");
        assert_eq!((&ann.user[..], &ann.name[..]), (&b"root"[..], &b"ann"[..]));
        assert_eq!(ann.password, b"two words");
        assert_eq!(ann.ways, [&b"PLAIN"[..], b"LOGIN"]);
        assert_eq!(find(b"other.example", b"192.0.2.1").password, b"three");
        let any = find(b"other.example", b"192.0.2.2");
        assert_eq!((&any.user[..], &any.name[..]), (&b""[..], &b"any"[..]));
        for wrong in [
            "Auth:x \"U:a\" \"P:b\"",
            "AuthInfo:x \"U:a\"",
            "AuthInfo:x \"P:b\"",
            "AuthInfo:x \"U:a\" \"P:b",
            "AuthInfo:x \"U:a\" \"P=b\"",
            "AuthInfo:x \"U:a\" \"P=AA==\"",
            "AuthInfo:x \"U:a\" \"P:b\" \"Z:c\"",
        ] {
            assert_eq!(super::find(wrong.as_bytes(), &[b"y"]), Err(1), "{wrong}");
        }
    }
}
