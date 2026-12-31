//! The addresses of a name, asked for by the rules of resolv.conf(5), for every
//! program on Linux and on Breenix. Where
//! nsswitch.conf(5) names other sources of hosts than the file and name servers,
//! the system's own getent(1) asks all of them, and has the last word.
//!
//! The messages are RFC 1035's, TCP is RFC 7766's, and the order of the
//! addresses is RFC 6724's, with the tables of gai.conf(5). What the files leave open goes as Debian 13's
//! getaddrinfo(3) does it, watched from a name server, and the differences are
//! in `CASES`, among the tests. In short:
//!
//! - Both kinds of addresses are asked for at once. A turn of one server ends
//!   when it has said something about each, or after `timeout`. A reply that is
//!   cut short is asked for again over TCP at once, and that has `timeout` too.
//! - Addresses, none, and an alias of a name without any settle a question, and
//!   no such name settles both. A server that fails, refuses, points elsewhere, or
//!   does not make sense passes on it. One that says nothing, over TCP either, has
//!   lost it.
//! - While nothing is settled, the next server has its turn with both questions,
//!   for `attempts` rounds. Once a server settles one, it has the last word about
//!   the other one, and can pass on it too. When it lost that, it is asked for it
//!   again in the rest of its turns, and then the others are in theirs, unless
//!   there is an IPv4 address by then. Where nobody says more and no address is
//!   there, the failure is a temporary one.
//! - The search list ends at a domain about which no server says anything. The
//!   name as it is has its place before or after the list in any case.
use crate::{
    endpoint::NO_ADDRESS,
    message::{self, Name, Reader},
    Family, Resolver,
};
#[cfg(any(test, target_os = "breenix", target_os = "linux"))]
use bu_sys::accounts::switch::{self, Service, Status};
use std::{
    cmp::Reverse,
    collections::VecDeque,
    hash::{BuildHasher, RandomState},
    io::{self, Read, Write},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket},
    sync::{
        atomic::{AtomicUsize, Ordering},
        OnceLock,
    },
    thread,
    time::{Duration, Instant},
};

const A: u16 = 1;
const CNAME: u16 = 5;
const AAAA: u16 = 28;
/// What name servers say about a host.
#[derive(Clone, Debug, PartialEq)]
pub struct Host {
    /// The canonical name.
    pub name: Vec<u8>,
    /// The names on the way there, the one that was asked for first.
    pub aliases: Vec<Vec<u8>>,
    pub addresses: Vec<IpAddr>,
}

/// The words that the standard library has before the reason of getaddrinfo(3).
fn failure(why: &str) -> io::Error {
    io::Error::other(format!("failed to lookup address information: {why}"))
}
fn unknown() -> io::Error {
    failure("Name or service not known")
}
const AGAIN: &str = "Temporary failure in name resolution";
fn again() -> io::Error {
    failure(AGAIN)
}
/// Whether an error says that no server could tell, and not that there is no such name.
pub fn silent(error: &io::Error) -> bool {
    error.to_string().ends_with(AGAIN)
}

/// A host by its name or by its address, from the hosts file or a name server.
#[cfg(any(test, target_os = "breenix", target_os = "linux"))]
pub fn host(name: &[u8]) -> io::Result<(Vec<u8>, Vec<IpAddr>)> {
    if let Some(address) = crate::numeric(name, 0) {
        return Ok((name.to_vec(), vec![address.ip()]));
    }
    let hosts = crate::config("/etc/hosts").unwrap_or_default();
    let (mut first, mut found) = (None, Vec::new());
    for line in hosts.split(|b| *b == b'\n') {
        let mut words = crate::fields(line);
        let Some(ip) = words.next().and_then(crate::parse_ip) else {
            continue;
        };
        let names: Vec<_> = words.collect();
        if names.iter().any(|own| own.eq_ignore_ascii_case(name)) {
            first.get_or_insert(names[0].to_vec());
            found.push(ip);
        }
    }
    match first {
        Some(first) => Ok((first, order(found))),
        None => {
            let (own, found) = lookup(name, Family::Any)?;
            Ok((own, found.iter().map(SocketAddr::ip).collect()))
        }
    }
}

/// A host that the hosts file does not list. The ports are zeros.
#[cfg(any(test, target_os = "breenix", target_os = "linux"))]
pub fn lookup(name: &[u8], family: Family) -> io::Result<Named> {
    let plain = |found: Vec<IpAddr>| found.into_iter().map(|ip| (ip, 0).into()).collect();
    if let Some(ip) = crate::inet_aton(name) {
        if family == Family::V6 {
            return Err(failure(crate::endpoint::OTHER_FAMILY));
        }
        return Ok((name.to_vec(), plain(vec![ip.into()])));
    }
    let sources = Sources::here();
    // Its library asks the local network for its own names, and knows the
    // servers of the networks that name none.
    #[cfg(target_os = "breenix")]
    if let (Ok(text), Who::Servers) =
        (std::str::from_utf8(name), sources.who(false, sources.machine(name, family).is_some()))
    {
        use libbreenix::dns;
        if dns::is_local(text) || Resolver::load(53).servers.is_empty() {
            let answer = dns::resolve_auto(text).map_err(|_| unknown())?;
            return match family {
                Family::V6 => Err(failure(NO_ADDRESS)),
                _ => Ok((name.to_vec(), plain(vec![IpAddr::from(answer.addr)]))),
            };
        }
    }
    let getent = |options: &[&[u8]], question: &[&[u8]]| bu_sys::helper::getent(options, question, 1 << 20);
    sources.ask(name, family, resolver, getent)
}
/// The canonical name of a host, and its addresses.
pub type Named = (Vec<u8>, Vec<SocketAddr>);

/// The source of nss-myhostname(8).
#[cfg(any(test, target_os = "breenix", target_os = "linux"))]
const MACHINE: &str = "myhostname";

/// The sources of hosts, in the words of nsswitch.conf(5).
#[cfg(any(test, target_os = "breenix", target_os = "linux"))]
struct Sources(Vec<Service>);
/// Who answers for a name that the hosts file lacks.
#[cfg(any(test, target_os = "breenix", target_os = "linux"))]
#[derive(Debug, PartialEq)]
enum Who {
    /// Name servers, asked from here.
    Servers,
    /// This machine, whose own name it is.
    Machine,
    /// Name servers, and then this machine.
    ServersFirst,
    /// The system's own getent(1), for the whole line, because one of its sources is not ours.
    System,
    Nobody,
}
#[cfg(any(test, target_os = "breenix", target_os = "linux"))]
impl Sources {
    fn here() -> Self {
        let config = crate::config("/etc/nsswitch.conf").unwrap_or_default();
        Self(switch::services(&config, b"hosts", &["files", "dns"]))
    }
    /// What this machine says about a name, if it is one of the sources.
    fn machine(&self, name: &[u8], family: Family) -> Option<Named> {
        let is_there = self.0.iter().any(|source| source.name == MACHINE);
        is_there.then(|| crate::Machine::here().named(name, family)).flatten()
    }
    /// `has_getent` is whether the system's own getent(1) is there. Without it, a source that is
    /// not ours is unavailable, and this machine answers here for a name that `is_own`.
    fn who(&self, has_getent: bool, is_own: bool) -> Who {
        let mut who = Who::Nobody;
        for source in &self.0 {
            let status = match &source.name[..] {
                "dns" => {
                    who = Who::Servers;
                    continue;
                }
                "files" if std::path::Path::new("/etc/hosts").exists() => Status::NotFound,
                "files" => Status::Unavailable,
                // This machine knows all its own names.
                _ if has_getent && source.name != MACHINE => return Who::System,
                MACHINE if is_own && source.ends(Status::Success) => {
                    return if who == Who::Servers { Who::ServersFirst } else { Who::Machine };
                }
                MACHINE => Status::NotFound,
                _ => Status::Unavailable,
            };
            if source.ends(status) {
                break;
            }
        }
        who
    }
    /// `getent` takes options and a question.
    fn ask(
        &self,
        name: &[u8],
        family: Family,
        rules: impl Fn() -> Resolver,
        getent: impl Fn(&[&[u8]], &[&[u8]]) -> io::Result<Option<Vec<u8>>>,
    ) -> io::Result<Named> {
        let start = Instant::now();
        let own = self.machine(name, family);
        // Breenix has no getent but ours.
        let mut who = self.who(!cfg!(target_os = "breenix"), own.is_some());
        if who == Who::System {
            let has_dns = self.0.iter().any(|source| source.name == "dns");
            match system(name, family, getent) {
                Ok(Some(found)) => return Ok(found),
                // It does not say whether nobody could tell. It took its time then, or no name server is up.
                Ok(None) if start.elapsed() > Duration::from_secs(2) || has_dns && !is_up(&rules()) => return Err(again()),
                Ok(None) => return Err(unknown()),
                Err(why) if why.kind() == io::ErrorKind::NotFound => who = self.who(false, own.is_some()),
                // A zero is in no host's name, and in no argument of a program.
                Err(why) if why.kind() == io::ErrorKind::InvalidInput => return Err(unknown()),
                Err(_) => return Err(again()),
            }
        }
        let servers = || {
            let host = find(name, &rules(), family)?;
            Ok((host.name, order(host.addresses).into_iter().map(|ip| (ip, 0).into()).collect()))
        };
        let own = own.map(|(own, found)| (own, order_zoned(found)));
        match who {
            Who::Servers => servers(),
            Who::ServersFirst => servers().or_else(|why| {
                let status = if silent(&why) { Status::Unavailable } else { Status::NotFound };
                let is_last = self.0.iter().any(|source| source.name == "dns" && source.ends(status));
                own.filter(|_| !is_last).ok_or(why)
            }),
            Who::Machine => own.ok_or_else(unknown),
            _ => Err(unknown()),
        }
    }
}
/// Whether a name server answers at all. The question is about the root, so no name goes there.
#[cfg(any(test, target_os = "breenix", target_os = "linux"))]
fn is_up(rules: &Resolver) -> bool {
    !matches!(ask(b".", &vec![0], rules, Family::V4), Answer::Failed | Answer::Silent | Answer::Nowhere)
}
/// What the system's own getent(1) says about a host, in its own order. It is an error if there
/// is none. The question goes to all sources at once, because it does not tell a source that has
/// nothing to do with a name from one that says there is none, and nsswitch.conf(5) can.
#[cfg(any(test, target_os = "breenix", target_os = "linux"))]
fn system(
    name: &[u8],
    family: Family,
    getent: impl Fn(&[&[u8]], &[&[u8]]) -> io::Result<Option<Vec<u8>>>,
) -> io::Result<Option<Named>> {
    let table: &[u8] = match family {
        Family::V4 => b"ahostsv4",
        Family::V6 => b"ahostsv6",
        _ => b"ahosts",
    };
    let ask = |options: &[&[u8]]| getent(options, &[table, name]);
    // Addresses of both kinds, whatever this system has itself. An older one has no such option.
    let text = ask(&[b"-A"]).or_else(|why| match why.kind() {
        io::ErrorKind::NotFound | io::ErrorKind::TimedOut => Err(why),
        _ => ask(&[]),
    })?;
    Ok(named(&text.unwrap_or_default(), name, family))
}
/// Its lines have an address each, and the first one the canonical name too.
#[cfg(any(test, target_os = "breenix", target_os = "linux"))]
fn named(text: &[u8], name: &[u8], family: Family) -> Option<Named> {
    let (mut own, mut found) = (None, Vec::new());
    for line in text.split(|&b| b == b'\n') {
        let mut words = line.split(u8::is_ascii_whitespace).filter(|word| !word.is_empty());
        let Some(address) = words.next().and_then(|word| crate::numeric(word, 0)) else { continue };
        own.get_or_insert(words.nth(1).unwrap_or(name).to_vec());
        // Without an IPv6 address there is an IPv4 one in its form.
        let foreign = matches!(address.ip(), IpAddr::V6(ip) if ip.to_ipv4_mapped().is_some());
        if family.has(&address) && !foreign && !found.contains(&address) {
            found.push(address);
        }
    }
    own.filter(|_| !found.is_empty()).map(|own| (own, found))
}
/// Where and how names are asked for here: resolv.conf(5), its two words in the
/// environment, and what holds without a word.
pub fn resolver() -> Resolver {
    let mut rules = Resolver::load(53);
    let own = |name| std::env::var_os(name).map(|text| text.into_encoded_bytes());
    if let Some(list) = own("LOCALDOMAIN") {
        rules.search = crate::fields(&list).map(Vec::from).collect();
    } else if rules.search.is_empty() {
        let node = bu_sys::system_fields().map(|fields| fields[1].as_encoded_bytes().to_vec());
        let node = node.unwrap_or_default();
        let dot = node.iter().position(|b| *b == b'.');
        rules.search.extend(dot.map(|dot| node[dot + 1..].to_vec()));
    }
    rules.options(crate::fields(&own("RES_OPTIONS").unwrap_or_default()));
    if rules.servers.is_empty() {
        rules.servers = vec![(Ipv4Addr::LOCALHOST, 53).into()];
    }
    rules
}
/// The addresses in the order that RFC 6724 has them tried.
pub fn order(found: Vec<IpAddr>) -> Vec<IpAddr> {
    sorted(found, |to| source((to, 9).into()), Policy::here())
}
/// The same for addresses of which some count on one interface alone.
pub fn order_zoned(found: Vec<SocketAddr>) -> Vec<SocketAddr> {
    let whole = |ip: IpAddr| found.iter().copied().find(|own| own.ip() == ip);
    let from = |ip| {
        let mut to = whole(ip)?;
        to.set_port(9);
        source(to)
    };
    let ips = found.iter().map(SocketAddr::ip).collect();
    sorted(ips, from, Policy::here()).into_iter().filter_map(whole).collect()
}

/// Whether a name can be a host's: labels of letters, digits, `-`, and `_`, and
/// no `-` at the start.
fn fits(name: &[u8]) -> bool {
    let fine = |b: &u8| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.');
    !name.starts_with(b"-") && name.iter().all(fine)
}

/// What the servers say about one name.
enum Answer {
    Found(Host),
    /// The name is there, and no address.
    Bare,
    Unknown,
    /// The servers cannot tell.
    Failed,
    /// No server says anything.
    Silent,
    /// Nothing can reach a server, or none is there.
    Nowhere,
}

/// What a name can stand for by the rules of resolv.conf(5), in the order to ask for it, each with
/// whether the search list has a part in it.
pub fn spellings(name: &[u8], rules: &Resolver) -> Vec<(bool, Vec<u8>)> {
    let (own, whole) = match name.strip_suffix(b".") {
        Some(own) => (own, true),
        None => (name, false),
    };
    let dots = own.iter().filter(|b| **b == b'.').count();
    let mut names = Vec::new();
    if !whole {
        names.extend(rules.search.iter().map(|end| match &end[..] {
            // The root in the list has the name as it is tried at that place.
            b"" | b"." => (false, own.to_vec()),
            end => {
                let end = end.strip_suffix(b".").unwrap_or(end);
                (true, [own, b".", end].concat())
            }
        }));
    }
    let first = whole || dots >= rules.ndots.unwrap_or(1).min(15);
    if first || names.is_empty() || dots > 0 || !rules.has("no-tld-query") {
        names.insert(if first { 0 } else { names.len() }, (false, own.to_vec()));
    }
    // Once is enough for the name as it is.
    let mut tried = false;
    names.retain(|(searched, _)| *searched || !std::mem::replace(&mut tried, true));
    names
}
/// Ask for a name, and for what the search list makes of it. The addresses come
/// in the order of the name server, the ones of IPv4 first.
pub fn find(name: &[u8], rules: &Resolver, family: Family) -> io::Result<Host> {
    let own = name.strip_suffix(b".").unwrap_or(name);
    if own.is_empty() || !fits(own) {
        return Err(unknown());
    }
    let (mut bare, mut failed, mut silent) = (false, false, false);
    let mut own = None;
    for (at, (searched, name)) in spellings(name, rules).into_iter().enumerate() {
        // A name too long for DNS is no host's.
        let Ok(wire) = message::name(&name, &[0]) else {
            continue;
        };
        if searched && silent {
            continue;
        }
        let error = match ask(&name, &wire, rules, family) {
            Answer::Found(host) => return Ok(host),
            Answer::Nowhere => return Err(again()),
            Answer::Bare => {
                bare = true;
                failure(NO_ADDRESS)
            }
            Answer::Unknown => unknown(),
            answer => {
                failed = true;
                silent |= searched && matches!(answer, Answer::Silent);
                again()
            }
        };
        if at == 0 && !searched {
            own = Some(error);
        }
    }
    // The name as it is counts for more than what the list makes of it, when it
    // comes first.
    Err(own.unwrap_or_else(|| match (bare, failed) {
        (true, _) => failure(NO_ADDRESS),
        (_, true) => again(),
        _ => unknown(),
    }))
}

/// One reply, as far as it matters here. The first four settle a question.
enum Reply {
    Found(Host),
    Bare,
    /// There are records, such as an alias of a name without an address of this
    /// kind. It says nothing about the other kind.
    Astray,
    /// There is no such name, for either kind.
    Unknown,
    /// The server cannot tell.
    Failed,
    /// The server cannot read the question, or its reply cannot be read.
    Unread,
}
struct Question<'a> {
    kind: u16,
    text: &'a [u8],
    name: &'a Name,
    bytes: Vec<u8>,
}
impl<'a> Question<'a> {
    fn new(kind: u16, text: &'a [u8], name: &'a Name, rules: &Resolver) -> Self {
        // The keys come from the system's random numbers.
        let id = RandomState::new().hash_one((name, kind)) as u16;
        let mut bytes = id.to_be_bytes().to_vec();
        // Recursion is wanted, and with trust-ad to hear whether the answer is
        // authentic (RFC 6840).
        let wanted = if rules.has("trust-ad") { 0x20 } else { 0 };
        let more = rules.has("edns0");
        bytes.extend([1, wanted, 0, 1, 0, 0, 0, 0, 0, more.into()]);
        bytes.extend(name);
        bytes.extend(kind.to_be_bytes());
        bytes.extend([0, 1]);
        if more {
            // RFC 6891: an OPT record that takes replies of 1232 bytes.
            bytes.extend([0, 0, 41, 4, 208, 0, 0, 0, 0, 0, 0]);
        }
        Self {
            kind,
            text,
            name,
            bytes,
        }
    }
    /// The reply in these bytes, and whether it is cut short, or None when they
    /// answer something else.
    fn read(&self, bytes: &[u8]) -> Option<(Reply, bool)> {
        let mut r = Reader { bytes, at: 0 };
        let (id, flags) = (r.take(2).ok()?, r.word().ok()?);
        if id != &self.bytes[..2] || flags & 0xf800 != 0x8000 || r.word() != Ok(1) {
            return None;
        }
        let count = r.word().ok()?;
        r.take(4).ok()?;
        let own = r.name().ok()?.eq_ignore_ascii_case(self.name);
        if !own || (r.word(), r.word()) != (Ok(self.kind), Ok(1)) {
            return None;
        }
        let reply = match flags & 15 {
            // A server that neither has the name's zone nor looks further only
            // points to others.
            0 if count == 0 && flags & 0x480 == 0 => Reply::Failed,
            0 => self.records(&mut r, count).unwrap_or(Reply::Unread),
            1 => Reply::Unread,
            3 => Reply::Unknown,
            _ => Reply::Failed,
        };
        Some((reply, flags & 0x200 != 0))
    }
    fn records(&self, r: &mut Reader, count: u16) -> Result<Reply, &'static str> {
        let (mut aliases, mut addresses) = (Vec::new(), Vec::new());
        for _ in 0..count {
            let owner = r.name()?;
            let (kind, class) = (r.word()?, r.word()?);
            r.long()?;
            let len = usize::from(r.word()?);
            let start = r.at;
            let data = r.take(len)?;
            if class != 1 {
                continue;
            }
            if kind == CNAME {
                let end = r.at;
                r.at = start;
                aliases.push((owner, r.name()?));
                r.at = end;
            } else if kind == self.kind {
                let address = crate::socket_from_octets(data, [0; 2]).map(|a| a.ip());
                let fits = |ip: &IpAddr| ip.is_ipv4() == (kind == A);
                addresses.push((owner, address.filter(fits).ok_or("bad address")?));
            }
        }
        // An alias can stand for another (RFC 1034), but in no circle.
        let mut own = self.name;
        let mut names = Vec::new();
        for _ in 0..aliases.len() {
            match aliases
                .iter()
                .find(|(owner, _)| owner.eq_ignore_ascii_case(own))
            {
                Some((_, target)) => {
                    names.push(self.canonical(own));
                    own = target;
                }
                None => break,
            }
        }
        addresses.retain(|(owner, _)| owner.eq_ignore_ascii_case(own));
        if addresses.is_empty() {
            return Ok(if count == 0 {
                Reply::Bare
            } else {
                Reply::Astray
            });
        }
        let found = addresses.into_iter().map(|(_, ip)| ip).collect();
        Ok(Reply::Found(Host {
            name: self.canonical(own),
            aliases: names,
            addresses: found,
        }))
    }
    /// The text of a name from an answer, or the name that was asked for when
    /// that one cannot be a host's.
    fn canonical(&self, name: &Name) -> Vec<u8> {
        let mut text = Vec::new();
        let mut rest = &name[..];
        while let [len, more @ ..] = rest {
            if *len == 0 {
                break;
            }
            let (label, after) = more.split_at(usize::from(*len));
            // A dot inside a label is not one between two.
            if label.contains(&b'.') {
                return self.text.to_vec();
            }
            text.extend(label);
            text.push(b'.');
            rest = after;
        }
        text.pop();
        match name != self.name && !text.is_empty() && fits(&text) {
            true => text,
            false => self.text.to_vec(),
        }
    }
}

/// Ask the servers in turn for the addresses of the kinds that are wanted.
fn ask(text: &[u8], name: &Name, rules: &Resolver, family: Family) -> Answer {
    let wanted = |kind| match kind {
        A => family != Family::V6,
        _ => family != Family::V4 && !rules.has("no-aaaa"),
    };
    let questions = [A, AAAA].map(|kind| Question::new(kind, text, name, rules));
    let mut open: Vec<_> = questions.iter().filter(|own| wanted(own.kind)).collect();
    if open.is_empty() {
        return Answer::Bare;
    }
    // Some servers cannot take a second question before the reply to the first,
    // and others not from the same port.
    let reopen = rules.has("single-request-reopen");
    let alone = reopen || rules.has("single-request");
    let limit = Duration::from_secs(rules.timeout.unwrap_or(5).clamp(1, 30));
    let attempts = rules.attempts.unwrap_or(2).min(5) as usize;
    let count = rules.servers.len();
    let start = if rules.has("rotate") { turn() } else { 0 };
    // A server that is slow can still answer the first time it was asked.
    let mut sockets: Vec<_> = rules.servers.iter().map(|_| None).collect();
    let mut host = None::<Host>;
    let (mut astray, mut unknown, mut failed, mut unread) = (false, false, false, false);
    let mut nowhere = true;
    // The server that settled the first question.
    let mut settler = None;
    // The pinned compiler gets a remainder of the loop's own count wrong here: in
    // release builds of ping it was read before it was set.
    let turns = (0..count).cycle().skip(start % count);
    let mut turns: VecDeque<_> = turns.take(attempts * count).collect();
    while let Some(at) = turns.pop_front() {
        let (server, socket) = (rules.servers[at], &mut sockets[at]);
        let mut passed = Vec::new();
        let mut settled = false;
        for part in open.clone().chunks(if alone { 1 } else { 2 }) {
            let (replies, dead) = exchange(server, part, limit, rules.has("use-vc"), socket);
            nowhere &= dead && replies.is_empty();
            if reopen || !replies.is_empty() && replies.len() < part.len() {
                *socket = None;
            }
            for (kind, reply) in replies {
                match reply {
                    Reply::Failed | Reply::Unread => {
                        failed |= matches!(reply, Reply::Failed);
                        unread |= matches!(reply, Reply::Unread);
                        passed.push(kind);
                        continue;
                    }
                    Reply::Found(found) => match &mut host {
                        Some(host) if kind == A => {
                            host.addresses.splice(..0, found.addresses);
                        }
                        Some(host) => host.addresses.extend(found.addresses),
                        None => host = Some(found),
                    },
                    Reply::Bare => {}
                    Reply::Astray => astray = true,
                    Reply::Unknown => unknown = true,
                }
                settled = true;
                open.retain(|own| own.kind != kind);
            }
        }
        if settled && settler.is_none() {
            settler = Some(at);
            turns.make_contiguous().sort_by_key(|own| *own != at);
        }
        if settler == Some(at) {
            open.retain(|own| !passed.contains(&own.kind));
            if host.is_some() && open.iter().all(|own| own.kind == AAAA) {
                turns.retain(|own| *own == at);
            }
        }
        if open.is_empty() || unknown {
            break;
        }
    }
    match host {
        Some(host) => Answer::Found(host),
        None if unknown => Answer::Unknown,
        None if settler.is_some() && !open.is_empty() => Answer::Failed,
        None if astray => Answer::Unknown,
        None if settler.is_some() => Answer::Bare,
        // As on Debian, a name that no server can read a question about is no host's.
        None if unread => Answer::Unknown,
        None if failed => Answer::Failed,
        None if nowhere => Answer::Nowhere,
        None => Answer::Silent,
    }
}
/// The server that is next: the first lookup starts at any of them, and each
/// later one goes a server on.
fn turn() -> usize {
    static LOOKUPS: AtomicUsize = AtomicUsize::new(0);
    static FIRST: OnceLock<usize> = OnceLock::new();
    let first = FIRST.get_or_init(|| RandomState::new().hash_one(0) as usize >> 8);
    first + LOOKUPS.fetch_add(1, Ordering::Relaxed)
}

/// The replies of one server that came in time, each with the kind of address
/// it is about, and whether nothing got through to a server there.
type Replies = (Vec<(u16, Reply)>, bool);

/// Whether a server only took too long.
fn late(error: &io::Error) -> bool {
    use io::ErrorKind::{TimedOut, WouldBlock};
    matches!(error.kind(), TimedOut | WouldBlock)
}
/// Put questions to one server, over TCP alone when `whole` says so. The socket
/// stays for the next time.
fn exchange<'a>(
    to: SocketAddr,
    questions: &[&'a Question<'a>],
    limit: Duration,
    whole: bool,
    socket: &mut Option<UdpSocket>,
) -> Replies {
    let mut replies = Vec::new();
    let mut dead = false;
    thread::scope(|scope| {
        // TCP has the whole of a reply that was cut short. It can take its time, so
        // the other reply is waited for meanwhile.
        let stream = |question: &'a Question<'a>| {
            let ask = move || ask_stream(to, question, limit);
            (question, thread::Builder::new().spawn_scoped(scope, ask))
        };
        let mut streams = Vec::new();
        if whole {
            streams.extend(questions.iter().copied().map(stream));
        } else {
            let end = Instant::now() + limit;
            let mut talk = || -> io::Result<()> {
                let own = match socket.take() {
                    Some(own) => own,
                    None => crate::udp_to(to, None)?,
                };
                let own = socket.insert(own);
                for question in questions {
                    own.send(&question.bytes)?;
                }
                let mut bytes = [0; 4096];
                while replies.len() + streams.len() < questions.len() {
                    own.set_read_timeout(Some(left(end)?))?;
                    let len = own.recv(&mut bytes)?;
                    let mut read = questions.iter().map(|q| (q, q.read(&bytes[..len])));
                    // What answers something else, or one of them again, does not count.
                    let Some((question, Some((reply, short)))) =
                        read.find(|(_, read)| read.is_some())
                    else {
                        continue;
                    };
                    let kinds = replies.iter().map(|(kind, _)| *kind);
                    if kinds
                        .chain(streams.iter().map(|(own, _)| own.kind))
                        .any(|kind| kind == question.kind)
                    {
                        continue;
                    }
                    match short {
                        true => streams.push(stream(question)),
                        false => replies.push((question.kind, reply)),
                    }
                }
                Ok(())
            };
            dead = talk().is_err_and(|e| !late(&e));
            if dead {
                *socket = None;
            }
        }
        for (question, stream) in streams {
            let reply = match stream {
                Ok(stream) => stream.join().expect("no panic over TCP"),
                // The system has no thread for it, so it has its turn now.
                Err(_) => ask_stream(to, question, limit),
            };
            match reply {
                Ok(reply) => replies.push((question.kind, reply)),
                // A server that cut a reply short is there.
                Err(e) => dead |= whole && !late(&e),
            }
        }
    });
    (replies, dead)
}
/// The time that is left.
fn left(end: Instant) -> io::Result<Duration> {
    match end.saturating_duration_since(Instant::now()) {
        Duration::ZERO => Err(io::ErrorKind::TimedOut.into()),
        left => Ok(left),
    }
}
/// One question over TCP, where each message follows its length.
fn ask_stream(to: SocketAddr, question: &Question, limit: Duration) -> io::Result<Reply> {
    let end = Instant::now() + limit;
    let mut stream = crate::connect(to, Some(limit))?;
    let len = (question.bytes.len() as u16).to_be_bytes();
    stream.write_all(&[&len[..], &question.bytes].concat())?;
    let mut fill = |bytes: &mut [u8]| -> io::Result<()> {
        let mut at = 0;
        while at < bytes.len() {
            stream.set_read_timeout(Some(left(end)?))?;
            match stream.read(&mut bytes[at..])? {
                0 => return Err(io::ErrorKind::UnexpectedEof.into()),
                len => at += len,
            }
        }
        Ok(())
    };
    let mut len = [0; 2];
    fill(&mut len)?;
    let mut bytes = vec![0; u16::from_be_bytes(len).into()];
    fill(&mut bytes)?;
    let read = question.read(&bytes);
    Ok(read.map_or(Reply::Unread, |(reply, _)| reply))
}

/// The address that a connection to `to` would come from. Callers give port 9, which is for what
/// is thrown away, and this sends nothing.
fn source(to: SocketAddr) -> Option<IpAddr> {
    let any: IpAddr = match to {
        SocketAddr::V4(_) => Ipv4Addr::UNSPECIFIED.into(),
        SocketAddr::V6(_) => Ipv6Addr::UNSPECIFIED.into(),
    };
    let socket = UdpSocket::bind((any, 0)).ok()?;
    socket.connect(to).ok()?;
    Some(socket.local_addr().ok()?.ip())
}
/// The tables of section 2.1 and those of gai.conf(5), which can put others in their place. A
/// row is a prefix, its length, and a value. The longest one that fits counts.
#[derive(Default)]
struct Policy {
    labels: Vec<(u128, u32, u32)>,
    precedences: Vec<(u128, u32, u32)>,
    /// Scopes of IPv4 addresses.
    scopes: Vec<(u128, u32, u32)>,
}
/// What holds without a line of the same kind, as gai.conf(5) of Debian 13 has it.
const USUAL: &str = "
label ::1/128 0
label ::/0 1
label 2002::/16 2
label ::/96 3
label ::ffff:0:0/96 4
label fec0::/10 5
label fc00::/7 6
label 2001:0::/32 7
precedence ::1/128 50
precedence ::/0 40
precedence 2002::/16 30
precedence ::/96 20
precedence ::ffff:0:0/96 10
scopev4 ::ffff:169.254.0.0/112 2
scopev4 ::ffff:127.0.0.0/104 2
scopev4 ::ffff:0.0.0.0/96 14
";
impl Policy {
    fn here() -> &'static Self {
        static OWN: OnceLock<Policy> = OnceLock::new();
        OWN.get_or_init(|| {
            let file = if cfg!(target_os = "linux") { crate::config("/etc/gai.conf") } else { Ok(Vec::new()) };
            Self::read(&file.unwrap_or_default())
        })
    }
    fn read(file: &[u8]) -> Self {
        let mut own = Self::rows(file);
        let usual = Self::rows(USUAL.as_bytes());
        for (own, usual) in [
            (&mut own.labels, usual.labels),
            (&mut own.precedences, usual.precedences),
            (&mut own.scopes, usual.scopes),
        ] {
            if own.is_empty() {
                *own = usual;
            }
            own.sort_by_key(|(_, bits, _)| Reverse(*bits));
        }
        own
    }
    fn rows(file: &[u8]) -> Self {
        let mut own = Self::default();
        for line in file.split(|b| *b == b'\n') {
            let text = String::from_utf8_lossy(line.split(|b| *b == b'#').next().unwrap_or_default()).into_owned();
            let words: Vec<_> = text.split_ascii_whitespace().collect();
            let [kind, prefix, value, ..] = words[..] else { continue };
            let (start, bits) = prefix.split_once('/').unwrap_or((prefix, "128"));
            let (Ok(start), Ok(bits), Ok(value)) = (start.parse::<IpAddr>(), bits.parse::<u32>(), value.parse()) else {
                continue;
            };
            let (start, bits) = match start {
                IpAddr::V4(ip) => (ip.to_ipv6_mapped().to_bits(), bits.min(32) + 96),
                IpAddr::V6(ip) => (ip.to_bits(), bits),
            };
            match kind {
                _ if bits > 128 => {}
                "label" => own.labels.push((start, bits, value)),
                "precedence" => own.precedences.push((start, bits, value)),
                "scopev4" => own.scopes.push((start, bits, value)),
                _ => {}
            }
        }
        own
    }
    fn value(table: &[(u128, u32, u32)], ip: Ipv6Addr) -> Option<u32> {
        let fits = |(start, bits, _): &&(u128, u32, u32)| (ip.to_bits() ^ start).leading_zeros() >= *bits;
        table.iter().find(fits).map(|row| row.2)
    }
    /// The precedence and the label of an address.
    fn of(&self, ip: Ipv6Addr) -> (u32, u32) {
        (Self::value(&self.precedences, ip).unwrap_or(40), Self::value(&self.labels, ip).unwrap_or(1))
    }
}
/// The scope of an address, by the numbers of multicast ones (section 3.1).
fn scope(ip: IpAddr, policy: &Policy) -> u32 {
    match ip {
        IpAddr::V4(ip) => Policy::value(&policy.scopes, ip.to_ipv6_mapped()).unwrap_or(14),
        IpAddr::V6(ip) if ip.is_multicast() => (ip.octets()[1] & 15).into(),
        IpAddr::V6(ip) if ip.is_loopback() || ip.is_unicast_link_local() => 2,
        IpAddr::V6(ip) if ip.segments()[0] & 0xffc0 == 0xfec0 => 5,
        IpAddr::V6(_) => 14,
    }
}
/// The addresses in the order that section 6 has them tried. Rules 3, 4, and 7
/// are about what only the system knows of its interfaces. Rule 9 stays with
/// IPv6: for IPv4 it would undo the order in which a server spreads its load.
fn sorted(found: Vec<IpAddr>, source: impl Fn(IpAddr) -> Option<IpAddr>, policy: &Policy) -> Vec<IpAddr> {
    let wide = |ip: IpAddr| match ip {
        IpAddr::V4(ip) => ip.to_ipv6_mapped(),
        IpAddr::V6(ip) => ip,
    };
    let mut found: Vec<_> = found
        .into_iter()
        .map(|to| {
            let from = source(to);
            let (precedence, label) = policy.of(wide(to));
            let shared = |from: IpAddr| match (from, to) {
                (IpAddr::V6(a), IpAddr::V6(b)) => {
                    (a.to_bits() ^ b.to_bits()).leading_zeros().min(64)
                }
                _ => 0,
            };
            let key = (
                from.is_none(),
                from.is_some_and(|from| scope(from, policy) != scope(to, policy)),
                from.is_some_and(|from| policy.of(wide(from)).1 != label),
                Reverse(precedence),
                scope(to, policy),
                Reverse(from.map_or(0, shared)),
            );
            (key, to)
        })
        .collect();
    found.sort_by_key(|(key, _)| *key);
    found.into_iter().map(|(_, to)| to).collect()
}

#[cfg(test)]
mod tests;
