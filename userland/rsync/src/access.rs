//! Who may use a module of the daemon: its hosts, its users with their passwords, and how many at a time. Nothing of a
//! module is told before all of that is settled.
use crate::{
    conf::{list, Values},
    daemon::digest,
    rules::matches,
    say::Shown,
    trust,
};
use bu_inet::{endpoints_of, parse_ip, Family};
use bu_sys::accounts::{database, session::Secret, try_lock_byte};
use std::{
    fs::File,
    io::{self, Read},
    net::IpAddr,
    os::{fd::AsFd, unix::fs::{MetadataExt, OpenOptionsExt}},
    time::Duration,
};

/// The sums of a password, the best one first.
pub const SUMS: &str = "sha512 sha256 sha1 md5 md4";
/// The most bytes of a file with secrets.
const MOST: u64 = 1 << 20;
/// How long a name server has for its answer.
const PATIENCE: Duration = Duration::from_secs(5);

pub fn facility(name: &[u8]) -> Option<u8> {
    bu_syslog::priority(&[name, b".info"].concat())
}

/// The other end of a connection.
#[derive(Clone)]
pub struct Peer {
    pub ip: Option<IpAddr>,
    /// The number of the link of an address that has a meaning only there.
    scope: u32,
    pub address: String,
    pub name: String,
}
const UNKNOWN: &str = "UNKNOWN";
/// The name of a client before somebody looks for it.
pub const UNSOUGHT: &str = "UNDETERMINED";
impl Peer {
    /// Somebody of whom no address is known.
    pub fn nobody() -> Self {
        Self { ip: None, scope: 0, address: "0.0.0.0".into(), name: UNSOUGHT.into() }
    }
    pub fn new(address: std::net::SocketAddr) -> Self {
        let scope = if let std::net::SocketAddr::V6(six) = address { six.scope_id() } else { 0 };
        let ip = address.ip().to_canonical();
        let shown = if scope == 0 { ip.to_string() } else { format!("{ip}%{scope}") };
        Self { ip: Some(ip), scope, address: shown, name: UNSOUGHT.into() }
    }
    /// Look for its name. That counts only if the name leads back to the address. Gives what is wrong with it.
    pub fn look_up(&mut self) -> Option<String> {
        self.name = UNKNOWN.into();
        let ip = self.ip?;
        let Some(name) = bu_dns::name_of(ip, PATIENCE) else {
            return Some(format!("name lookup failed for {}", self.address));
        };
        let plain = |b: &u8| b.is_ascii_alphanumeric() || b".-_".contains(b);
        let back = name.iter().all(plain) && !named(&name).unwrap_or_default().iter().all(|one| *one != ip);
        if !back {
            return Some(format!("reverse name lookup mismatch for {}: {} is another host", self.address, Shown(&name)));
        }
        self.name = String::from_utf8_lossy(&name).into_owned();
        None
    }
}
fn named(name: &[u8]) -> io::Result<Vec<IpAddr>> {
    Ok(endpoints_of(name, 0, Family::Any)?.into_iter().map(|address| address.ip().to_canonical()).collect())
}

/// A pattern of `hosts allow` and `hosts deny`.
pub enum Host {
    All,
    /// The bits of the mask have to be the same.
    Net { ip: IpAddr, scope: u32, mask: u128 },
    Name(Vec<u8>),
}
/// The bits of an address, those of IPv4 at the lower end.
fn bits(ip: IpAddr) -> u128 {
    match ip {
        IpAddr::V4(ip) => ip.to_bits().into(),
        IpAddr::V6(ip) => ip.to_bits(),
    }
}
/// Read the patterns. What is none is an error, for nobody would be kept out by it.
pub fn hosts(text: &[u8]) -> Result<Vec<Host>, String> {
    list(text).into_iter().map(host).collect()
}
fn host(word: &[u8]) -> Result<Host, String> {
    let wrong = || format!("{} is no pattern for hosts", Shown(word));
    if word.eq_ignore_ascii_case(b"all") {
        return Ok(Host::All);
    }
    if word.starts_with(b"@") {
        return Err(format!("{}: this rsync has no groups of hosts", Shown(word)));
    }
    let (address, mask) = match word.iter().position(|b| *b == b'/') {
        Some(at) => (&word[..at], Some(&word[at + 1..])),
        None => (word, None),
    };
    let (bare, link) = match address.iter().position(|b| *b == b'%') {
        Some(at) => (&address[..at], Some(&address[at + 1..])),
        None => (address, None),
    };
    let Some(ip) = parse_ip(bare) else {
        // A part of an address would be taken for a name, which no host has.
        let digits = word.iter().all(|b| b.is_ascii_digit() || b".:*?[]".contains(b)) && word != b"*";
        return if mask.is_some() || digits || link.is_some() { Err(wrong()) } else { Ok(Host::Name(word.to_ascii_lowercase())) };
    };
    let scope = match link {
        None => 0,
        Some(_) => match endpoints_of(address, 0, Family::V6).ok().and_then(|all| all.into_iter().next()) {
            Some(std::net::SocketAddr::V6(six)) => six.scope_id(),
            _ => return Err(wrong()),
        },
    };
    let width: u32 = if ip.is_ipv4() { 32 } else { 128 };
    let mask = match mask {
        None => u128::MAX,
        Some(mask) => match (std::str::from_utf8(mask).ok().and_then(|n| n.parse::<u32>().ok()), parse_ip(mask)) {
            (Some(n), _) if n <= width && mask.iter().all(u8::is_ascii_digit) => u128::MAX.checked_shl(width - n).unwrap_or(0),
            (None, Some(mask)) if mask.is_ipv4() == ip.is_ipv4() => bits(mask),
            _ => return Err(wrong()),
        },
    };
    let ip = ip.to_canonical();
    let mask = if ip.is_ipv4() { mask & u128::from(u32::MAX) } else { mask };
    Ok(Host::Net { ip, scope, mask })
}
impl Host {
    /// Whether it is this PEER. DENIES says that it is better to take one for it who cannot be known.
    fn is(&self, peer: &Peer, forward: bool, denies: bool) -> bool {
        match self {
            Self::All => true,
            Self::Net { ip, scope, mask } => {
                let its = peer.ip.unwrap_or(IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED));
                its.is_ipv4() == ip.is_ipv4() && (*scope == 0 || *scope == peer.scope) && (bits(its) ^ bits(*ip)) & mask == 0
            }
            Self::Name(pattern) => {
                let wild = pattern.iter().any(|b| b"*?[".contains(b));
                let own = peer.name.to_ascii_lowercase();
                // Nobody gets in by the word that stands for a missing name.
                let any = denies || pattern.iter().all(|b| b"*?".contains(b));
                if (any || own != "unknown" && own != "undetermined") && matches(pattern, own.as_bytes()) {
                    return true;
                }
                let Some(ip) = peer.ip.filter(|_| forward && !wild) else { return false };
                match named(pattern) {
                    Ok(all) => all.contains(&ip),
                    Err(e) => denies && e.kind() != io::ErrorKind::NotFound,
                }
            }
        }
    }
}
/// Whether `hosts allow` and `hosts deny` let PEER in.
pub fn admits(values: &Values, peer: &Peer) -> Result<bool, String> {
    let (allow, deny) = (values.some("hosts allow"), values.some("hosts deny"));
    let forward = values.yes("forward lookup");
    let any = |text: &Option<Vec<u8>>, denies: bool| -> Result<bool, String> {
        Ok(hosts(text.as_deref().unwrap_or_default())?.iter().any(|host| host.is(peer, forward, denies)))
    };
    // Both are read first, so that a mistake in one lets nobody in.
    let (allowed, denied) = (any(&allow, false)?, any(&deny, true)?);
    Ok(allowed || !denied && (deny.is_some() || allow.is_none()))
}
/// Whether PEER is one of the proxies that say for whom they come.
pub fn is_proxy(values: &Values, peer: &Peer) -> Result<bool, String> {
    Ok(hosts(&values.text("proxy protocol hosts"))?.iter().any(|host| host.is(peer, true, false)))
}

/// What a user may do in a module.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Rights {
    /// What the module says.
    Usual,
    ReadOnly,
    ReadWrite,
}
/// Whether a word behind a user lets the user in, and with which rights.
fn word(text: &[u8]) -> Option<(bool, Rights)> {
    Some(match text {
        b"deny" => (false, Rights::Usual),
        b"ro" => (true, Rights::ReadOnly),
        b"rw" => (true, Rights::ReadWrite),
        _ => return None,
    })
}
/// Whether TEXT can be the rules of `auth users`.
pub fn users(text: &[u8]) -> Result<(), String> {
    // No user has a colon in the name.
    let wrong = list(text).into_iter().find(|rule| rule.iter().position(|b| *b == b':').is_some_and(|at| word(&rule[at + 1..]).is_none()));
    wrong.map_or(Ok(()), |rule| Err(format!("{}: only deny, ro, and rw can stand behind a user", Shown(rule))))
}
/// The sum that both sides use: the best one that is among a client's NAMES. A client below protocol 30 has none, and
/// one without names has MD5. Nothing fits if all are weaker than the module wants.
pub fn sum(names: Option<&[u8]>, version: i32, least: &[u8]) -> Option<&'static str> {
    let place = |name: &[u8]| SUMS.split(' ').position(|sum| name.eq_ignore_ascii_case(sum.as_bytes()));
    let found = match names {
        None if version < 30 => return (place(least).is_none() || least == b"md4").then_some(""),
        None => &b"md5"[..],
        Some(names) => names,
    };
    let at = found.split(|b| *b == b' ').filter_map(place).min()?;
    if place(least).is_some_and(|least| at > least) { None } else { SUMS.split(' ').nth(at) }
}

/// The passwords of a user that count: the user's own one, and that of the group by which the user is let in.
#[derive(Default)]
struct Found {
    own: Option<Secret>,
    group: Option<Secret>,
}
/// Look for `USER:PASSWORD` and `@GROUP:PASSWORD`. All of the file is read whether they are in it or not.
fn secrets(text: &[u8], user: &[u8], group: Option<&[u8]>) -> Found {
    let mut found = Found::default();
    for line in text.split(|b| *b == b'\n') {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        let Some(at) = line.iter().position(|b| *b == b':').filter(|_| !line.starts_with(b"#")) else { continue };
        let (name, password) = (&line[..at], &line[at + 1..]);
        let place = match (name.strip_prefix(b"@"), group) {
            (None, _) if name == user => &mut found.own,
            (Some(name), Some(group)) if name == group => &mut found.group,
            _ => continue,
        };
        place.get_or_insert_with(|| Secret(password.to_vec()));
    }
    found
}
/// Read the file with the secrets of a module, if it is safe to do so.
fn secrets_file(values: &Values) -> Result<Secret, String> {
    let name = values.some("secrets file").ok_or("no secrets file")?;
    let cannot = |e: io::Error| format!("the secrets file cannot be read: {}", bu_sys::errno::reason(&e));
    let file = trust::open(&name, trust::Want::File).map_err(cannot)?;
    let status = file.metadata().map_err(cannot)?;
    if values.yes("strict modes") {
        if status.mode() & 0o6 != 0 {
            return Err("ignoring the secrets file, which must not be other-accessible (see strict modes)".into());
        }
        if bu_sys::user_ids().1 == 0 && status.uid() != 0 {
            return Err("ignoring the secrets file, which must be owned by root when running as root (see strict modes)".into());
        }
    }
    let mut text = Secret(Vec::with_capacity(usize::try_from(status.len().min(MOST)).unwrap_or(0) + 1));
    file.take(MOST).read_to_end(&mut text.0).map_err(cannot)?;
    Ok(text)
}
/// The same time for each pair of the same length, whatever is different.
fn same(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && std::hint::black_box(std::iter::zip(a, b).fold(0, |all, (a, b)| all | (a ^ b))) == 0
}
/// The rule of `auth users` that is for USER: whether it lets the user in, the rights, and the group that it names.
fn rule<'a>(rules: &[&'a [u8]], user: &[u8], groups: &dyn Fn() -> Vec<Vec<u8>>) -> Option<(bool, Rights, Option<&'a [u8]>)> {
    let own = std::cell::OnceCell::new();
    if rules.iter().any(|rule| rule.starts_with(b"@")) {
        // It takes the same time for everybody.
        own.get_or_init(groups);
    }
    rules.iter().find_map(|rule| {
        let at = rule.iter().rposition(|b| *b == b':').filter(|at| word(&rule[at + 1..]).is_some());
        let (name, rights) = at.map_or((*rule, None), |at| (&rule[..at], word(&rule[at + 1..])));
        let (yes, rights) = rights.unwrap_or((true, Rights::Usual));
        match name.strip_prefix(b"@") {
            Some(name) => own.get_or_init(groups).iter().find(|group| matches(name, group)).map(|_| (yes, rights, Some(name))),
            None => matches(name, user).then_some((yes, rights, None)),
        }
    })
}
/// Whether the ANSWER of USER to a CHALLENGE is right. The reason of an error is for the log alone: whatever it is, the
/// same was done, and the client hears the same.
pub fn password(values: &Values, user: &[u8], sum: &str, challenge: &[u8], answer: &[u8]) -> Result<Rights, String> {
    let rules = values.text("auth users");
    let rules = list(&rules);
    let good = !user.is_empty() && !matches!(user, b"." | b"..") && !user.iter().any(|b| *b == b'/' || b.is_ascii_control());
    let groups = || -> Vec<Vec<u8>> {
        let own = database::user(user).map(|user| user.gid);
        let all = database::groups().into_iter();
        all.filter(|group| Some(group.gid) == own || group.members.iter().any(|name| name == user)).map(|group| group.name).collect()
    };
    let rule = rule(&rules, user, &groups);
    let group = rule.and_then(|(_, _, group)| group);
    let text = secrets_file(values);
    let found = secrets(text.as_ref().map_or(b"", |text| &text.0), user, group);
    let is = |password: &Option<Secret>| {
        let right = same(digest(sum, password.as_ref().map_or(b"", |password| &password.0), challenge).as_bytes(), answer);
        right & password.is_some()
    };
    let (own, by_group) = (is(&found.own), is(&found.group));
    match rule {
        _ if !good => Err("no name of a user".into()),
        None => Err("no matching rule".into()),
        Some((false, ..)) => Err("denied by rule".into()),
        Some(_) if text.is_err() => Err(text.err().unwrap_or_default()),
        Some(_) if found.own.is_none() && found.group.is_none() => Err("secret not found".into()),
        Some((_, rights, _)) if own | by_group => Ok(rights),
        Some(_) => Err("password mismatch".into()),
    }
}

/// A place among those that a module has for connections. It is free again when this process ends.
pub struct Slot(#[allow(dead_code)] File);
/// Take one of COUNT places, or none if all are taken.
pub fn slot(file: &[u8], count: i64) -> io::Result<Option<Slot>> {
    let file = File::options().read(true).write(true).create(true).truncate(false).mode(0o600).open(bu_sys::os_str(file))?;
    for at in 0..count {
        if try_lock_byte(file.as_fd(), at)? {
            return Ok(Some(Slot(file)));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn peer(address: &str, name: &str) -> Peer {
        Peer { name: name.into(), ..Peer::new(address.parse().unwrap()) }
    }
    #[test]
    fn hosts_are_known_by_address_and_name() {
        let four = peer("10.1.2.3:99", "Box.Example.org");
        let mapped = peer("[::ffff:10.1.2.3]:99", "UNKNOWN");
        let six = peer("[fe80::1%3]:99", "UNDETERMINED");
        for (pattern, wanted) in [
            ("10.1.2.3", [true, true, false]), ("10.1.2.0/24", [true, true, false]), ("10.0.0.0/255.0.0.0", [true, true, false]),
            ("10.1.2.4", [false; 3]), ("0.0.0.0/0", [true, true, false]), ("::/0", [false, false, true]), ("fe80::1", [false, false, true]),
            ("fe80::/ffff::", [false, false, true]), ("*.example.org", [true, false, false]), ("box.example.org", [true, false, false]),
            ("*", [true; 3]), ("All", [true; 3]), ("u*", [false; 3]),
        ] {
            let pattern = &hosts(pattern.as_bytes()).unwrap()[0];
            assert_eq!([&four, &mapped, &six].map(|peer| pattern.is(peer, false, false)), wanted);
        }
        assert!(hosts(b"u*").unwrap()[0].is(&six, false, true));
        for wrong in ["10.1.2", "10.1.*", "10.0.0.0/33", "10.0.0.0/x", "10.0.0.0/ff::", "@group", "box/24"] {
            assert!(hosts(wrong.as_bytes()).is_err(), "{wrong}");
        }
    }
    #[test]
    fn the_first_rule_for_a_user_counts() {
        let rules: Vec<&[u8]> = vec![b"joe:deny", b"@guest:deny", b"admin:rw", b"@staff:ro", b"su*"];
        let find = |user: &[u8], groups: &[&str]| rule(&rules, user, &|| groups.iter().map(|name| name.as_bytes().to_vec()).collect());
        assert_eq!(find(b"joe", &["staff"]), Some((false, Rights::Usual, None)));
        assert_eq!(find(b"admin", &[]), Some((true, Rights::ReadWrite, None)));
        assert_eq!(find(b"susan", &["staff"]), Some((true, Rights::ReadOnly, Some(&b"staff"[..]))));
        assert_eq!(find(b"susan", &[]), Some((true, Rights::Usual, None)));
        assert!(users(b"joe:deny @a:rw,b").is_ok() && users(b"joe:RW").is_err());
        assert_eq!(find(b"Joe", &[]), None);
    }
    #[test]
    fn secrets_and_sums() {
        let text = b"# joe:no\njoe:a:b \n@staff:s\r\njoe:second\nJOE:x";
        let found = secrets(text, b"joe", Some(b"staff"));
        assert_eq!((found.own.unwrap().0.clone(), found.group.unwrap().0.clone()), (b"a:b ".to_vec(), b"s".to_vec()));
        assert!(secrets(text, b"staff", None).group.is_none() && secrets(text, b"# joe", None).own.is_none());
        for (names, version, least, wanted) in [
            (Some("md4 sha512"), 32, "", Some("sha512")), (Some("new sha256 md5"), 32, "", Some("sha256")), (Some("new"), 32, "", None),
            (None, 31, "", Some("md5")), (None, 29, "", Some("")), (None, 29, "md5", None), (None, 29, "md4", Some("")),
            (Some("md5 md4"), 32, "sha1", None), (Some("sha1"), 32, "sha1", Some("sha1")),
        ] {
            assert_eq!(sum(names.map(str::as_bytes), version, least.as_bytes()), wanted, "{names:?} {version} {least}");
        }
        assert!(same(b"ab", b"ab") && !same(b"ab", b"ac") && !same(b"ab", b"abc"));
    }
}
