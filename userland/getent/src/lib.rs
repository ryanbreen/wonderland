//! File and DNS lookups from getent(1). Keys and names are byte strings.
#![forbid(unsafe_code)]
#[cfg(target_os = "linux")]
mod accounts;
mod lists;
mod switch;
use bu_inet::{stub, Family, Machine, Resolver};
use bu_opt::{Arg::*, Spec};
use bu_sys::{
    accounts::{Group, User},
    helper::{ASKED, NOT_OURS},
};
use lists::Alias;
use switch::{Answer, Rule, Source};
use std::{
    cell::OnceCell,
    ffi::OsString,
    io::{self, Write},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    os::unix::ffi::OsStrExt,
    process::ExitCode,
};

const DATABASES: &[&str] = &[
    "passwd",
    "group",
    "shadow",
    "gshadow",
    "hosts",
    "services",
    "protocols",
    "networks",
    "ethers",
    "ahosts",
    "ahostsv4",
    "ahostsv6",
    "aliases",
    "initgroups",
    "netgroup",
    "rpc",
];
const HINT: &str = "Try \x60getent --help' or \x60getent --usage' for more information.";
fn number(s: &[u8]) -> Option<u32> {
    if !s.iter().all(u8::is_ascii_digit) {
        return None;
    }
    std::str::from_utf8(s).ok()?.parse().ok()
}
fn mac(s: &[u8]) -> Option<[u8; 6]> {
    let mut addr = [0; 6];
    let mut parts = s.split(|b| *b == b':');
    for byte in &mut addr {
        let part = parts.next()?;
        if part.len() > 2 || !part.iter().all(u8::is_ascii_hexdigit) {
            return None;
        }
        *byte = u8::from_str_radix(std::str::from_utf8(part).ok()?, 16).ok()?;
    }
    parts.next().is_none().then_some(addr)
}
/// The number of a network as its file has it: up to four bytes, and zeros for the rest. One
/// that makes no sense is all ones.
fn network(s: &[u8]) -> Ipv4Addr {
    let mut bytes = [0; 4];
    for (i, p) in s.split(|b| *b == b'.').enumerate() {
        // One part alone is a byte with all rules of inet_aton(3) for decimal, octal, and hex.
        let part = bu_inet::inet_aton(p).filter(|_| !p.contains(&b'.')).map(u32::from);
        match (bytes.get_mut(i), part.and_then(|part| u8::try_from(part).ok())) {
            (Some(byte), Some(part)) => *byte = part,
            _ => return Ipv4Addr::BROADCAST,
        }
    }
    bytes.into()
}

fn print_record(
    db: &str,
    line: &[u8],
    key: Option<&[u8]>,
    out: &mut impl Write,
) -> io::Result<bool> {
    if line.is_empty() || line.starts_with(b"#") {
        return Ok(false);
    }
    let count = match db {
        "passwd" => 7,
        "group" | "gshadow" => 4,
        "shadow" => 9,
        _ => 0,
    };
    if count > 0 {
        let mut parts: Vec<_> = line.split(|b| *b == b':').collect();
        let ids = matches!(db, "passwd" | "group");
        if ids && line.starts_with(b"+") || ids && line.starts_with(b"-") {
            // It is there for the source compat, and an entry without IDs for the others.
            if key.is_some() {
                return Ok(false);
            }
            parts.resize(count, b"");
            parts[2] = b"";
            if db == "passwd" {
                parts[3] = b"";
            }
            out.write_all(&parts.join(&b':'))?;
            return out.write_all(b"\n").map(|()| true);
        }
        if parts.len() != count || parts[0].is_empty() {
            return Ok(false);
        }
        if ids && (number(parts[2]).is_none() || db == "passwd" && number(parts[3]).is_none()) {
            return Ok(false);
        }
        if let Some(k) = key {
            let found = match (ids, number(k)) {
                (true, Some(n)) => number(parts[2]) == Some(n),
                _ => k == parts[0],
            };
            if !found {
                return Ok(false);
            }
        }
        out.write_all(line)?;
    } else {
        let fields: Vec<_> = bu_inet::fields(line).collect();
        let [a, b, aliases @ ..] = fields.as_slice() else {
            return Ok(false);
        };
        let (a, b) = (*a, *b);
        let mut first = a.to_vec();
        let mut second = b.to_vec();
        let matches_name = |k: &[u8]| a == k || aliases.contains(&k);
        let found = match db {
            "ethers" => {
                let Some(addr) = mac(a) else { return Ok(false) };
                first = addr.map(|v| format!("{v:x}")).join(":").into_bytes();
                key.is_some_and(|k| mac(k).map_or_else(|| k.eq_ignore_ascii_case(b), |v| v == addr))
            }
            "services" => {
                let mut parts = b.splitn(2, |b| *b == b'/');
                let Some(port) = parts.next().and_then(number).filter(|p| *p <= 65535) else {
                    return Ok(false);
                };
                let Some(proto) = parts.next() else {
                    return Ok(false);
                };
                key.is_none_or(|k| {
                    let mut parts = k.splitn(2, |b| *b == b'/');
                    let name = parts.next().unwrap();
                    parts.next().is_none_or(|p| p == proto)
                        && number(name).map_or_else(|| matches_name(name), |n| n == port)
                })
            }
            "protocols" | "rpc" => number(b).is_some_and(|n| {
                key.is_none_or(|k| number(k).map_or_else(|| matches_name(k), |v| v == n))
            }),
            "networks" => {
                let net = network(b);
                second = net.to_string().into_bytes();
                // A key is a whole address, so 127 is 0.0.0.127.
                let names = || [&[a], aliases].concat();
                let named = |k: &[u8]| names().iter().any(|name| name.eq_ignore_ascii_case(k));
                key.is_none_or(|k| bu_inet::inet_aton(k).map_or_else(|| named(k), |v| v == net))
            }
            _ => false,
        };
        if !found {
            return Ok(false);
        }
        let width: usize = match db {
            "ethers" => 0,
            "rpc" => 16,
            _ => 22,
        };
        out.write_all(&first)?;
        out.write_all(&[b' '; 22][..width.saturating_sub(first.len()).max(1)])?;
        out.write_all(&second)?;
        if db == "rpc" && !aliases.is_empty() {
            out.write_all(b" ")?;
        }
        for alias in aliases {
            out.write_all(b" ")?;
            out.write_all(alias)?;
        }
    }
    out.write_all(b"\n")?;
    Ok(true)
}
/// One line of the hosts file: an address, a name, and its aliases.
struct Host<'a> {
    ip: IpAddr,
    names: Vec<&'a [u8]>,
}
impl<'a> Host<'a> {
    fn read(line: &'a [u8]) -> Option<Self> {
        let mut fields = bu_inet::fields(line);
        let ip = bu_inet::parse_ip(fields.next()?)?;
        let names: Vec<_> = fields.collect();
        (!names.is_empty()).then_some(Self { ip, names })
    }
    /// The IPv4 address that the line gives. The original takes ::1 for
    /// 127.0.0.1 where only an IPv4 address will do.
    fn v4(&self) -> Option<Ipv4Addr> {
        match self.ip {
            IpAddr::V4(ip) => Some(ip),
            IpAddr::V6(Ipv6Addr::LOCALHOST) => Some(Ipv4Addr::LOCALHOST),
            IpAddr::V6(ip) => ip.to_ipv4_mapped(),
        }
    }
    fn is(&self, key: IpAddr) -> bool {
        match (key, self.ip) {
            (IpAddr::V4(key), _) => self.v4() == Some(key),
            (IpAddr::V6(key), IpAddr::V4(ip)) => key == ip.to_ipv6_mapped(),
            (key, ip) => key == ip,
        }
    }
}

fn print_host(ip: IpAddr, names: &[&[u8]], out: &mut impl Write) -> io::Result<()> {
    write!(out, "{:<15}", ip.to_string())?;
    for name in names {
        out.write_all(b" ")?;
        out.write_all(name)?;
    }
    out.write_all(b"\n")
}

/// Every host that has an IPv4 address. The original lists no other.
fn all_hosts(data: &[u8], out: &mut impl Write) -> io::Result<()> {
    for host in data.split(|b| *b == b'\n').filter_map(Host::read) {
        if let Some(ip) = host.v4() {
            print_host(ip.into(), &host.names, out)?;
        }
    }
    Ok(())
}

/// An IPv4 address with fewer than four parts, or with leading zeros, which is
/// a name for itself. A whole address has its name looked up.
fn numbers(key: &[u8]) -> Option<Ipv4Addr> {
    let written = key.iter().all(|b| b.is_ascii_digit() || *b == b'.');
    if !written || bu_inet::parse_ip(key).is_some() {
        return None;
    }
    bu_inet::inet_aton(key)
}

fn file_host(data: &[u8], key: &[u8], family: Family, out: &mut impl Write) -> io::Result<bool> {
    let mut hosts = data.split(|b| *b == b'\n').filter_map(Host::read);
    if let Some(ip) = bu_inet::parse_ip(key) {
        let Some(host) = hosts.find(|h| h.is(ip)) else {
            return Ok(false);
        };
        print_host(ip, &host.names, out)?;
        return Ok(true);
    }
    let found: Vec<_> = hosts
        .filter(|h| h.names.iter().any(|name| name.eq_ignore_ascii_case(key)))
        .filter(|h| h.ip.is_ipv6() == (family == Family::V6))
        .collect();
    let Some((first, rest)) = found.split_first() else {
        return Ok(false);
    };
    // Each address gets the names of all the lines: the first line's, and
    // then the aliases of each later one with its own name behind them.
    let mut names = first.names.clone();
    for host in rest {
        names.extend(&host.names[1..]);
        if host.names[0] != names[0] {
            names.push(host.names[0]);
        }
    }
    for host in &found {
        print_host(host.ip, &names, out)?;
    }
    Ok(true)
}

/// The answer to a question that a name server had.
fn told<T>(answer: io::Result<T>) -> Answer<T> {
    match answer {
        Ok(found) => Answer::Found(found),
        Err(e) if stub::silent(&e) => Answer::Away,
        Err(_) => Answer::Absent,
    }
}
/// What the name servers say about a host. A name is asked for with addresses of
/// one kind.
fn dns_host(
    key: &[u8],
    rules: &Resolver,
    family: Family,
    out: &mut impl Write,
) -> io::Result<Answer<()>> {
    let Some(ip) = bu_inet::parse_ip(key).map(|ip| ip.to_canonical()) else {
        return told(stub::find(key, rules, family)).map(|host| {
            let names = [&host.name].into_iter().chain(&host.aliases);
            let mut names: Vec<_> = names.map(|name| &name[..]).collect();
            names.dedup();
            for ip in host.addresses {
                print_host(ip, &names, out)?;
            }
            Ok(())
        });
    };
    // As in the original, an address without an answer has no name.
    Ok(match name_of(ip, rules) {
        Some(name) => Answer::Found(print_host(ip, &[&name], out)?),
        None => Answer::Absent,
    })
}
/// What the name servers say about the name of a network: RFC 1101 has its number as the name of a
/// PTR record. They are not asked about a number, as in the original.
fn dns_network(key: &[u8], rules: &Resolver, out: &mut impl Write) -> io::Result<Answer<()>> {
    if bu_inet::inet_aton(key).is_some() {
        return Ok(Answer::Away);
    }
    let is_plain = |name: &[u8]| !name.is_empty() && name.iter().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(b));
    if !is_plain(key) {
        return Ok(Answer::Absent);
    }
    let mut is_told = true;
    for (_, name) in stub::spellings(key, rules) {
        let Some(targets) = pointers(&name, rules) else {
            is_told = false;
            continue;
        };
        if let Some(network) = targets.iter().find_map(|name| network_of(name)) {
            let names: Vec<_> = targets.iter().filter(|name| is_plain(name)).map(|name| &name[..]).collect();
            let network = network.to_string();
            let line = [&[key, network.as_bytes()][..], &names].concat();
            return print_record("networks", &line.join(&b' '), None, out).map(|_| Answer::Found(()));
        }
        if !targets.is_empty() {
            break;
        }
    }
    Ok(if is_told { Answer::Absent } else { Answer::Away })
}
/// The network of a name such as 0.2.0.192.in-addr.arpa, with zeros for parts that are not there.
fn network_of(name: &[u8]) -> Option<Ipv4Addr> {
    let at = name.len().checked_sub(b".in-addr.arpa".len())?;
    let (own, end) = name.split_at(at);
    let mut bytes = [0; 4];
    let parts: Vec<_> = own.split(|b| *b == b'.').collect();
    if !end.eq_ignore_ascii_case(b".in-addr.arpa") || parts.len() > 4 {
        return None;
    }
    // One part alone is the last byte, as in the original.
    for (byte, part) in bytes.iter_mut().rev().zip(parts) {
        *byte = number(part).and_then(|part| u8::try_from(part).ok())?;
    }
    Some(bytes.into())
}
/// What this machine says about itself.
fn machine_host(key: &[u8], family: Family, out: &mut impl Write) -> io::Result<bool> {
    let machine = Machine::here();
    if let Some(ip) = bu_inet::parse_ip(key) {
        let Some((names, all)) = machine.at(ip) else { return Ok(false) };
        for ip in all {
            print_host(ip, &names, out)?;
        }
        return Ok(true);
    }
    let Some((name, mut found)) = machine.named(key, family) else { return Ok(false) };
    if name == b"_outbound" {
        // The other databases have them by the metric of their routes.
        found.sort_by_key(SocketAddr::ip);
    }
    for ip in found.iter().map(SocketAddr::ip) {
        // The address that stands for a machine without one is also that of localhost.
        let is_shared = ip == Ipv6Addr::LOCALHOST && name != b"localhost";
        let names = [&name[..], b"localhost"];
        print_host(ip, &names[..1 + usize::from(is_shared)], out)?;
    }
    Ok(true)
}
/// The first name that a name server has for an address. One that cannot tell
/// passes the question on.
fn name_of(ip: IpAddr, rules: &Resolver) -> Option<Vec<u8>> {
    pointers(&bu_dns::reverse(ip), rules)?.into_iter().next()
}
/// The names that the PTR records of a name have, or None if no server can tell.
fn pointers(question: &[u8], rules: &Resolver) -> Option<Vec<Vec<u8>>> {
    let timeout = std::time::Duration::from_secs(rules.timeout.unwrap_or(5).clamp(1, 30));
    let attempts = rules.attempts.unwrap_or(2).min(5);
    let reply = (0..attempts).flat_map(|_| &rules.servers).find_map(|server| {
        let client = bu_dns::Client { server: *server, timeout, tcp: false, edns: false, signed: false };
        // No error (0), or no such name (3).
        client.ask(question, 12, true).ok().filter(|reply| matches!(reply.flags & 15, 0 | 3))
    })?;
    let bare = |name: &[u8]| name.strip_suffix(b".").unwrap_or(name).to_vec();
    let mut owner = bare(question);
    let mut found = Vec::new();
    for record in reply.records.iter().filter(|r| r.section == 0) {
        if bare(&record.name).eq_ignore_ascii_case(&owner) {
            match record.ty {
                5 => owner = bare(&record.data),
                12 => found.push(bare(&record.data)),
                _ => {}
            }
        }
    }
    Some(found)
}

/// Which hosts to look for, and where.
struct Hosts<'a> {
    place: &'a Place,
    family: Family,
    /// Whether names in other letters are spelled as DNS has them.
    idn: bool,
}
impl Hosts<'_> {
    /// The canonical name of a host and its addresses, each with the interface it
    /// is for, as getaddrinfo(3) gives them.
    fn find(&self, key: &[u8]) -> Option<(Vec<u8>, Vec<(IpAddr, u32)>)> {
        let fits = |ip: IpAddr| match (ip, self.family) {
            (IpAddr::V4(ip), Family::V6) => Some(ip.to_ipv6_mapped().into()),
            (IpAddr::V6(ip), Family::V4) => ip.to_ipv4_mapped().map(IpAddr::V4),
            (ip, _) => Some(ip),
        };
        // As in the original, only a question for both kinds tells the interface.
        let zoned = |own: SocketAddr| match own {
            SocketAddr::V6(_) if self.family == Family::Any => Some(own),
            own => fits(own.ip()).map(|ip| (ip, 0).into()),
        };
        let own = match bu_inet::numeric(key, 0) {
            Some(std::net::SocketAddr::V6(own)) => Some(((*own.ip()).into(), own.scope_id())),
            Some(own) => Some((own.ip(), 0)),
            None => bu_inet::inet_aton(key).map(|ip| (ip.into(), 0)),
        };
        if let Some((ip, zone)) = own {
            return Some((key.to_vec(), vec![(fits(ip)?, zone)]));
        }
        let spelled = match self.idn && bu_dns::ask::wide() {
            true => bu_dns::ask::spelled(key),
            false => key.to_vec(),
        };
        let (name, found) = self.named(&spelled, self.family).or_else(|| match self.family {
            // IPv4 addresses stand in for IPv6 ones that a name does not have.
            Family::V6 => self.named(&spelled, Family::V4),
            _ => None,
        })?;
        let found = stub::order_zoned(found.into_iter().filter_map(zoned).collect());
        let name = if name == spelled { key.to_vec() } else { name };
        let zone = |own: &SocketAddr| if let SocketAddr::V6(own) = own { own.scope_id() } else { 0 };
        Some((name, found.iter().map(|own| (own.ip(), zone(own))).collect()))
    }
    fn named(&self, key: &[u8], family: Family) -> Option<stub::Named> {
        let bare = |found: Vec<IpAddr>| found.into_iter().map(|ip| (ip, 0).into()).collect();
        switch::ask(&self.place.rules, None, |source| match (source, &self.place.data) {
            (Source::Dns, _) => {
                let found = stub::find(key, self.place.servers(), family);
                told(found.map(|host| (host.name, bare(host.addresses))))
            }
            (Source::Machine, _) => Machine::here().named(key, family).map_or(Answer::Absent, Answer::Found),
            (_, None) => Answer::Away,
            (_, Some(data)) => match Self::listed(data, key, family) {
                Some((name, found)) => Answer::Found((name, bare(found))),
                None => Answer::Absent,
            },
        })
    }
    /// The same from the hosts file.
    fn listed(data: &[u8], key: &[u8], family: Family) -> Option<(Vec<u8>, Vec<IpAddr>)> {
        let mut name = None;
        let mut found = Vec::new();
        for host in data.split(|b| *b == b'\n').filter_map(Host::read) {
            let ip = match family {
                Family::V4 => host.v4().map(IpAddr::V4),
                Family::V6 => Some(host.ip).filter(IpAddr::is_ipv6),
                _ => Some(host.ip),
            };
            let Some(ip) = ip.filter(|_| host.names.iter().any(|n| n.eq_ignore_ascii_case(key)))
            else {
                continue;
            };
            name.get_or_insert(host.names[0].to_vec());
            found.push(ip);
        }
        name.map(|name| (name, found))
    }
    /// One line for each kind of socket, and the name in the first.
    fn print(&self, key: &[u8], out: &mut impl Write) -> io::Result<bool> {
        let Some((name, found)) = self.find(key) else {
            return Ok(false);
        };
        let mut name = &name[..];
        for (ip, zone) in &found {
            let zone = if *zone == 0 { String::new() } else { format!("%{zone}") };
            let ip = ip.to_string();
            let width = 15usize.saturating_sub(ip.len() + zone.len());
            // The original counts the interface twice.
            let place = match zone.is_empty() {
                true => format!("{ip:<15}"),
                false => format!("{ip}{zone:<width$}"),
            };
            write!(out, "{place} STREAM ")?;
            out.write_all(name)?;
            write!(out, "\n{place} DGRAM  \n{place} RAW    \n")?;
            name = b"";
        }
        Ok(!found.is_empty())
    }
}
/// The kind of addresses to look for: the one of the database, but for those
/// that this system has no address of itself (AI_ADDRCONFIG).
fn configured(family: Family, own: &[IpAddr]) -> Option<Family> {
    let (four, six) = (own.iter().any(IpAddr::is_ipv4), own.iter().any(IpAddr::is_ipv6));
    match family {
        Family::V4 => four.then_some(family),
        Family::V6 => six.then_some(family),
        _ if four == six => Some(family),
        _ => Some(if four { Family::V4 } else { Family::V6 }),
    }
}

/// The sources of a database.
struct Place {
    rules: Vec<Rule>,
    /// Its file, if there is one.
    data: Option<Vec<u8>>,
    servers: OnceCell<Resolver>,
}
impl Place {
    /// Whether the system's own getent has to answer: a source is none of ours, or lines of the
    /// source compat add the accounts of a directory.
    fn is_foreign(&self, _file: &str) -> bool {
        #[cfg(target_os = "linux")]
        if self.rules.iter().any(|rule| rule.source == Source::Compat) {
            let data = self.data.as_deref().unwrap_or_default();
            if bu_sys::accounts::sources::has_more(_file.as_bytes(), data) {
                return true;
            }
        }
        self.rules.iter().any(|rule| rule.is_foreign)
    }
    fn servers(&self) -> &Resolver {
        self.servers.get_or_init(stub::resolver)
    }
    fn lines(&self) -> impl Iterator<Item = &[u8]> + Clone {
        self.data.iter().flat_map(|data| data.split(|b| *b == b'\n'))
    }
}
/// Whether a line is there for the source compat.
fn special(line: &[u8]) -> bool {
    line.starts_with(b"+") || line.starts_with(b"-")
}

/// The answers of the system's own getent, one key after the other. It asks all the sources, in
/// their order, because it alone knows what each of them says. None if there is no such program.
fn others(options: &[&[u8]], db: &str, keys: &[&[u8]], out: &mut impl Write) -> Option<io::Result<u8>> {
    let mut status = 0;
    // The keys of a netgroup belong together, and no key asks for all entries.
    let whole = keys.is_empty() || db == "netgroup";
    for keys in keys.chunks(if whole { usize::MAX } else { 1 }).chain(keys.is_empty().then_some(keys)) {
        let question = [&[db.as_bytes()][..], keys].concat();
        match bu_sys::helper::getent(options, &question, 1 << 28) {
            Ok(Some(text)) => {
                if let Err(e) = out.write_all(&text) {
                    return Some(Err(e));
                }
            }
            Ok(None) => status = 2,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return None,
            Err(e) => {
                bu_sys::eprintln!("getent: The system's own getent gave no answer: {}", bu_diag::file_error(&e));
                return Some(Ok(1));
            }
        }
    }
    Some(Ok(status))
}

/// The groups of each account but its own one.
fn print_groups(place: &Place, keys: &[&[u8]], out: &mut impl Write) -> io::Result<()> {
    let directory = |source| (source == Source::Directory).then(|| directory("group", None));
    // All sources count, whatever the first one has.
    let sources: Vec<_> = switch::all(&place.rules)
        .map(|source| (source, directory(source)))
        .collect();
    for key in keys {
        column_of(key, out)?;
        let mut seen = Vec::new();
        for (source, own) in &sources {
            let data = match source {
                Source::Files | Source::Compat => place.data.as_ref(),
                #[cfg(target_os = "linux")]
                Source::Accounts(source) => {
                    for id in accounts::groups(source, key) {
                        if !seen.contains(&id) {
                            write!(out, " {id}")?;
                            seen.push(id);
                        }
                    }
                    continue;
                }
                _ => own.as_ref(),
            };
            for line in data.iter().flat_map(|data| data.split(|b| *b == b'\n')) {
                let fields: Vec<_> = line.split(|b| *b == b':').collect();
                let [_, _, id, members] = fields[..] else {
                    continue;
                };
                let id = number(id).filter(|id| !seen.contains(id));
                let listed = *source != Source::Compat || !special(line);
                if listed && members.split(|b| *b == b',').any(|own| own == *key) {
                    if let Some(id) = id {
                        write!(out, " {id}")?;
                        seen.push(id);
                    }
                }
            }
        }
        out.write_all(b"\n")?;
    }
    Ok(())
}
/// The hosts, users, and domains of a netgroup, or whether it has the one that three more
/// keys tell. Other keys give nothing.
fn print_netgroup(place: &Place, keys: &[&[u8]], out: &mut impl Write) -> io::Result<u8> {
    let (name, one) = match keys {
        [name] => (name, None),
        [name, host, user, domain] => (name, Some([*host, *user, *domain])),
        _ => return Ok(0),
    };
    let found = switch::ask(&place.rules, None, |_| {
        let Some(data) = &place.data else {
            return Answer::Away;
        };
        match lists::netgroup(data, name) {
            Some(found) if one.is_none_or(|one| found.iter().any(|own| lists::has(own, one))) => {
                Answer::Found(found)
            }
            _ => Answer::Absent,
        }
    });
    if one.is_none() && found.is_none() {
        return Ok(2);
    }
    column_of(name, out)?;
    let mut print = |[host, user, domain]: [&[u8]; 3]| {
        out.write_all(&[b" (", host, b",", user, b",", domain, b")"].concat())
    };
    match one {
        Some(one) => {
            print(one)?;
            write!(out, " = {}", u8::from(found.is_some()))?;
        }
        None => {
            for [host, user, domain] in found.iter().flatten() {
                // The original has a blank for every host.
                let host = if host.is_empty() { b" " } else { &host[..] };
                print([host, user, domain])?;
            }
        }
    }
    out.write_all(b"\n")?;
    Ok(0)
}
fn column_of(name: &[u8], out: &mut impl Write) -> io::Result<()> {
    out.write_all(name)?;
    out.write_all(&[b' '; 21][..21usize.saturating_sub(name.len())])
}

/// All entries of a database.
fn list(place: &Place, db: &str, out: &mut impl Write) -> io::Result<()> {
    for source in switch::listed(&place.rules) {
        match source {
            Source::Directory => {
                for line in directory(db, None).split(|b| *b == b'\n') {
                    print_record(db, line, None, out)?;
                }
            }
            #[cfg(target_os = "linux")]
            Source::Accounts(source) => {
                if let Answer::Found(lines) = accounts::lines(source, db, None) {
                    out.write_all(&lines)?;
                }
            }
            Source::Dns | Source::Machine | Source::Other => (),
            _ if db.contains("hosts") => {
                all_hosts(place.data.as_deref().unwrap_or_default(), out)?;
            }
            _ if db == "aliases" => {
                for alias in Alias::read(place.data.as_deref().unwrap_or_default()) {
                    alias.print(out)?;
                }
            }
            source => {
                for line in place.lines() {
                    if source != Source::Compat || !special(line) {
                        print_record(db, line, None, out)?;
                    }
                }
            }
        }
    }
    Ok(())
}
/// The entry that a source has for a key, as it is to be printed.
fn entry(place: &Place, db: &str, source: Source, key: &[u8], family: Family) -> io::Result<Answer<Vec<u8>>> {
    let mut text = Vec::new();
    let found = match (source, &place.data) {
        (Source::Dns, _) => {
            let answer = match db {
                "networks" => dns_network(key, place.servers(), &mut text)?,
                _ => dns_host(key, place.servers(), family, &mut text)?,
            };
            return answer.map(|()| Ok(text));
        }
        #[cfg(target_os = "linux")]
        (Source::Accounts(source), _) => return Ok(accounts::lines(source, db, Some(key))),
        (Source::Machine, _) => machine_host(key, family, &mut text)?,
        (Source::Directory, _) => {
            let found = directory(db, Some(key));
            print_record(db, found.strip_suffix(b"\n").unwrap_or(&found), None, &mut text)?
        }
        (_, None) => return Ok(Answer::Away),
        (_, Some(data)) if db == "hosts" => file_host(data, key, family, &mut text)?,
        (_, Some(data)) if db == "aliases" => {
            // The files that the other names include are not read.
            let mut found = false;
            for own in Alias::read(data).iter().filter(|own| own.name.eq_ignore_ascii_case(key)) {
                found = own.print(&mut text)?;
                if found {
                    break;
                }
            }
            found
        }
        _ => {
            let gone = |line: &[u8]| {
                let name = line.strip_prefix(b"-").and_then(|line| line.split(|b| *b == b':').next());
                source == Source::Compat && name == Some(key)
            };
            let mut found = false;
            for line in place.lines() {
                if gone(line) {
                    break;
                }
                found = print_record(db, line, Some(key), &mut text)?;
                if found {
                    break;
                }
            }
            found
        }
    };
    Ok(if found { Answer::Found(text) } else { Answer::Absent })
}
/// Add the members that a later source has for a group.
fn merge(group: &mut Vec<u8>, more: Vec<u8>) {
    let members = |line: &[u8]| line.iter().rposition(|b| *b == b':').map_or(line.len(), |at| at + 1);
    let (own, other) = (members(group), members(&more));
    if group[..own] == more[..other] && other + 1 < more.len() {
        group.pop();
        if own < group.len() {
            group.push(b',');
        }
        group.extend(&more[other..]);
    }
}
fn look_up(place: &Place, db: &str, keys: &[&[u8]], out: &mut impl Write) -> io::Result<u8> {
    let mut status = 0;
    for &key in keys {
        if let Some(ip) = numbers(key).filter(|_| db == "hosts") {
            print_host(ip.into(), &[key], out)?;
            continue;
        }
        // A name answers with its IPv6 addresses, or else with its IPv4 ones.
        let families = match db == "hosts" && bu_inet::parse_ip(key).is_none() {
            true => &[Family::V6, Family::V4][..],
            false => &[Family::Any],
        };
        let merge = (db == "group").then_some(merge as fn(&mut Vec<u8>, Vec<u8>));
        let mut failed = None;
        let found = families.iter().find_map(|&family| {
            switch::ask(&place.rules, merge, |source| {
                let answer = entry(place, db, source, key, family);
                answer.unwrap_or_else(|e| {
                    failed = Some(e);
                    Answer::Away
                })
            })
        });
        match (failed, found) {
            (Some(e), None) => return Err(e),
            (_, Some(found)) => out.write_all(&found)?,
            _ => status = 2,
        }
    }
    Ok(status)
}
fn user_line(user: &User, secret: &str) -> Vec<u8> {
    let ids = format!(":{secret}:{}:{}:", user.uid, user.gid);
    [&user.name, ids.as_bytes(), &user.gecos, b":", &user.home, b":", &user.shell, b"\n"].concat()
}
fn group_line(group: &Group, secret: &str) -> Vec<u8> {
    let id = format!(":{secret}:{}:", group.gid);
    [&group.name[..], id.as_bytes(), &group.members.join(&b','), b"\n"].concat()
}
/// The accounts or the groups of macOS, which keeps few of them in the file, as
/// the file would have them: the one that a key asks for, or all. An account can
/// have more names there than the one it is listed with.
fn directory(db: &str, key: Option<&[u8]>) -> Vec<u8> {
    use bu_sys::accounts;
    let user = |user: User| user_line(&user, "*");
    let group = |group: Group| group_line(&group, "*");
    let one = |key: &[u8]| match (db, number(key)) {
        ("passwd", None) => accounts::user(key).map(user),
        ("passwd", Some(id)) => accounts::user_by_id(id).map(user),
        (_, None) => accounts::group(key).map(group),
        (_, Some(id)) => accounts::group_by_id(id).map(group),
    };
    match (key, db) {
        (Some(key), _) => one(key).unwrap_or_default(),
        (None, "passwd") => accounts::users().into_iter().map(user).collect::<Vec<_>>().concat(),
        (None, _) => accounts::groups().into_iter().map(group).collect::<Vec<_>>().concat(),
    }
}
fn run(args: &[OsString], etc: &std::path::Path, out: &mut impl Write) -> io::Result<u8> {
    let opts = bu_opt::getopt_native(
        &[
            Spec::new("service", Some('s'), Required),
            Spec::new("no-addrconfig", Some('A'), Flag),
            Spec::new("no-idn", Some('i'), Flag),
            Spec::new("help", Some('?'), Flag),
            Spec::new("usage", None, Flag),
            Spec::new("version", Some('V'), Flag),
        ],
        args,
    );
    let opts = match opts {
        Ok(o) => o,
        Err(msg) => {
            bu_sys::messages().write_all(b"getent: ")?;
            bu_sys::messages().write_all(msg.as_bytes())?;
            bu_sys::eprintln!("\n{HINT}");
            return Ok(64);
        }
    };
    let (mut services, mut idn, mut all) = (Vec::new(), true, false);
    // The options for the system's own getent.
    let mut same: Vec<&[u8]> = Vec::new();
    // The file of a database, by which -s knows it too.
    let file = |db: &str| match db {
        "ahosts" | "ahostsv4" | "ahostsv6" => String::from("hosts"),
        "initgroups" => "group".into(),
        db => db.into(),
    };
    for o in opts.options {
        match o.name {
            "version" => {
                bu_sys::println!(
                    "{}",
                    bu_diag::version_line("getent", env!("CARGO_PKG_VERSION"))
                );
                return Ok(0);
            }
            "help" | "usage" => {
                bu_sys::println!("Usage: getent [-Ai] [-s [DATABASE:]SERVICE] DATABASE [KEY ...]\nPrint records in file or key order.\nDatabases: {}",DATABASES.join(" "));
                return Ok(0);
            }
            "service" => {
                let value = o.value.unwrap().as_bytes();
                same.extend([b"-s", value]);
                let mut p = value.splitn(2, |b| *b == b':');
                let name = p.next().unwrap();
                let db = opts.operands.first().and_then(|d| d.to_str()).map(file);
                match p.next() {
                    None => services.push(name),
                    Some(_) if !DATABASES.iter().any(|db| db.as_bytes() == name) => {
                        bu_sys::eprintln!("getent: Unknown database name");
                        return Ok(1);
                    }
                    Some(s) if db.is_some_and(|db| db.as_bytes() == name) => services.push(s),
                    _ => {}
                }
            }
            "no-idn" => {
                idn = false;
                same.push(b"-i");
            }
            "no-addrconfig" => {
                all = true;
                same.push(b"-A");
            }
            _ => {}
        }
    }
    let Some((db, keys)) = opts.operands.split_first() else {
        bu_sys::eprintln!("getent: wrong number of arguments\n{HINT}");
        return Ok(1);
    };
    let Some(db) = db.to_str().filter(|s| DATABASES.contains(s)) else {
        bu_sys::messages().write_all(b"Unknown database: ")?;
        bu_sys::messages().write_all(db.as_bytes())?;
        bu_sys::eprintln!();
        bu_sys::println!("{HINT}");
        return Ok(1);
    };
    if matches!(db, "ethers" | "initgroups" | "netgroup") && keys.is_empty() {
        bu_sys::eprintln!("Enumeration not supported on {db}");
        return Ok(3);
    }
    let keys: Vec<_> = keys.iter().map(|s| s.as_bytes()).collect();
    let file = &file(db)[..];
    // Groups of an account come from the same place whatever the service is.
    services.retain(|_| db != "initgroups");
    // The last list counts, but for those that make no sense. As in the original, one that
    // starts with an action is empty.
    let rules = services.iter().rev().find_map(|list| {
        let bare = list.trim_ascii_start().starts_with(b"[");
        bare.then(Vec::new).or_else(|| switch::rules(file, list))
    });
    let place = Place {
        rules: rules.unwrap_or_else(|| switch::of(etc, if db == "initgroups" { db } else { file })),
        data: std::fs::read(etc.join(file)).ok(),
        servers: OnceCell::new(),
    };
    // The system's own getent reads the configuration in /etc alone.
    if etc == std::path::Path::new("/etc") && place.is_foreign(file) {
        // Another program of ours took this one for the system's own.
        if std::env::var_os(ASKED).is_some() {
            return Ok(NOT_OURS);
        }
        if let Some(answer) = others(&same, db, &keys, out) {
            return answer;
        }
    }
    if keys.is_empty() {
        return list(&place, db, out).map(|()| 0);
    }
    let family = match db {
        "initgroups" => return print_groups(&place, &keys, out).map(|()| 0),
        "netgroup" => return print_netgroup(&place, &keys, out),
        "ahosts" => Family::Any,
        "ahostsv4" => Family::V4,
        "ahostsv6" => Family::V6,
        _ => return look_up(&place, db, &keys, out),
    };
    let own: Vec<_> = bu_sys::networks()?.into_iter().map(|(ip, _)| ip).collect();
    let family = if all { Some(family) } else { configured(family, &own) };
    let mut status = 0;
    for key in keys {
        let hosts = |family| Hosts { place: &place, family, idn };
        let found = family.map(|family| hosts(family).print(key, out));
        if !found.transpose()?.unwrap_or(false) {
            status = 2;
        }
    }
    Ok(status)
}
pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    ExitCode::from(
        run(
            &argv.skip(1).collect::<Vec<_>>(),
            std::path::Path::new("/etc"),
            &mut bu_sys::stdout(),
        )
        .unwrap_or(1),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    fn place(db: &str, data: &[u8], servers: Option<Resolver>) -> Place {
        let sources = if servers.is_some() { "files dns" } else { "files" };
        Place {
            rules: switch::rules(db, sources.as_bytes()).unwrap(),
            data: Some(data.to_vec()),
            servers: servers.map_or_else(OnceCell::new, OnceCell::from),
        }
    }
    fn lookup(
        db: &str,
        data: &[u8],
        keys: &[&[u8]],
        out: &mut Vec<u8>,
        servers: Option<Resolver>,
    ) -> io::Result<u8> {
        let place = place(db, data, servers);
        match keys {
            [] => list(&place, db, out).map(|()| 0),
            _ => look_up(&place, db, keys, out),
        }
    }
    /// The directory service of macOS knows root by a second name as well.
    #[cfg(target_os = "macos")]
    #[test]
    fn another_name_of_an_account() {
        let mut out = Vec::new();
        let mut place = place("passwd", b"", None);
        place.rules = switch::of(std::path::Path::new("/nonexistent"), "passwd");
        let keys = [&b"BUILTIN\\Local System"[..], b"no such user"];
        let status = look_up(&place, "passwd", &keys, &mut out);
        assert_eq!(status.unwrap(), 2);
        assert!(out.starts_with(b"root:*:0:0:") && out.ends_with(b"\n"), "{}", out.escape_ascii());
    }
    #[test]
    fn hosts_misses_use_address_and_pointer_queries() {
        use std::net::{Ipv4Addr, UdpSocket};
        let ip = Ipv4Addr::LOCALHOST;
        let socket = UdpSocket::bind((ip, 0)).unwrap();
        socket
            .set_read_timeout(Some(std::time::Duration::from_secs(2)))
            .unwrap();
        let server = socket.local_addr().unwrap();
        let peer = std::thread::spawn(move || {
            for ty in [28, 1, 12] {
                let mut packet = [0; 512];
                let (len, addr) = socket.recv_from(&mut packet).unwrap();
                assert_eq!(packet[len - 3], ty);
                let mut response = packet[..len].to_vec();
                (response[2], response[3]) = (0x81, 0x80);
                if ty != 28 {
                    response[7] = 1;
                    response.extend([192, 12, 0, ty, 0, 1, 0, 0, 0, 1, 0, 4]);
                    response.extend(if ty == 1 {
                        ip.octets()
                    } else {
                        [2, b'n', b's', 0]
                    });
                }
                socket.send_to(&response, addr).unwrap();
            }
        });
        let mut out = Vec::new();
        let addr = ip.to_string();
        let resolver = Resolver { servers: vec![server], ..Default::default() };
        assert_eq!(
            lookup("hosts", b"", &[b"ns", addr.as_bytes()], &mut out, Some(resolver)).unwrap(),
            0
        );
        peer.join().unwrap();
        assert_eq!(out, format!("{addr:<16}ns\n").repeat(2).as_bytes());
    }
    /// The answers of Debian 13's for these records, but for the name, which it does not have.
    #[test]
    fn networks_of_name_servers() {
        let socket = std::net::UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let server = socket.local_addr().unwrap();
        let zone: [(&str, &[&str]); 5] = [
            ("two.example", &["0.0.16.128.in-addr.arpa", "0.0.17.128.IN-ADDR.ARPA"]),
            ("mixed.example", &["nope.example", "0.0.9.10.in-addr.arpa"]),
            ("part.example", &["16.128.in-addr.arpa"]),
            ("long.example", &["1.0.0.0.12.in-addr.arpa", "0.0.9.10.in-addr.arpa.example"]),
            ("short.lab", &["0.0.0.12.in-addr.arpa"]),
        ];
        std::thread::spawn(move || loop {
            let mut packet = [0; 512];
            let (len, from) = socket.recv_from(&mut packet).unwrap();
            let mut reply = packet[..len].to_vec();
            let wire = |name: &str| bu_inet::message::name(name.as_bytes(), &[0]).unwrap().to_vec();
            let found = zone.iter().find(|(name, _)| packet[12..].starts_with(&wire(name)));
            assert_eq!(packet[len - 4..len], [0, 12, 0, 1]);
            (reply[2], reply[3]) = (0x81, if found.is_some() { 0x80 } else { 0x83 });
            for target in found.iter().flat_map(|(_, all)| *all) {
                reply[7] += 1;
                let target = wire(target);
                reply.extend([192, 12, 0, 12, 0, 1, 0, 0, 0, 1, 0, target.len() as u8]);
                reply.extend(target);
            }
            socket.send_to(&reply, from).unwrap();
        });
        let look = |key: &str| {
            let rules = Resolver { servers: vec![server], search: vec![b"lab".to_vec()], ..Default::default() };
            let mut out = Vec::new();
            let status = lookup("networks", b"infile 10.7.0.0\n", &[key.as_bytes()], &mut out, Some(rules)).unwrap();
            (status, String::from_utf8(out).unwrap())
        };
        for (key, expected) in [
            ("two.example", "128.16.0.0 0.0.16.128.in-addr.arpa 0.0.17.128.IN-ADDR.ARPA"),
            ("mixed.example", "10.9.0.0 nope.example 0.0.9.10.in-addr.arpa"),
            ("part.example", "0.0.128.16 16.128.in-addr.arpa"),
            ("short", "12.0.0.0 0.0.0.12.in-addr.arpa"),
            ("infile", "10.7.0.0"),
        ] {
            assert_eq!(look(key), (0, format!("{key:<21} {expected}\n")));
        }
        for key in ["long.example", "nosuch.example", "10.9.0.0", "a b"] {
            assert_eq!(look(key), (2, String::new()), "{key}");
        }
    }
    #[test]
    fn database_specific_keys_and_aliases() {
        for (db, row, key, expected) in [
            ("group", "staff:x:25:a,b", "25", "staff:x:25:a,b\n"),
            ("shadow", "u:!:1:0:3:2:::", "u", "u:!:1:0:3:2:::\n"),
            ("gshadow", "g:!:a:b", "g", "g:!:a:b\n"),
            (
                "services",
                "demo 5/udp alias # unused",
                "alias/udp",
                "demo                  5/udp alias\n",
            ),
            (
                "protocols",
                "tcp 6 TCP",
                "6",
                "tcp                   6 TCP\n",
            ),
            ("ethers", "00:01:02:03:04:05 n", "n", "0:1:2:3:4:5 n\n"),
            ("rpc", "nfs 100003 nfsprog x", "x", "nfs             100003  nfsprog x\n"),
            ("rpc", "ypbind 100007", "100007", "ypbind          100007\n"),
        ] {
            let mut out = Vec::new();
            assert_eq!(
                lookup(db, row.as_bytes(), &[key.as_bytes()], &mut out, None).unwrap(),
                0
            );
            assert_eq!(out, expected.as_bytes());
        }
        let address = std::net::Ipv4Addr::LOCALHOST;
        let mut out = Vec::new();
        let row = format!("{address} n alias");
        assert_eq!(
            lookup("hosts", row.as_bytes(), &[b"ALIAS"], &mut out, None).unwrap(),
            0
        );
        assert_eq!(out, format!("{address:<16}n alias\n").as_bytes());
        out.clear();
        let row = format!("net {address} alias");
        assert_eq!(
            lookup(
                "networks",
                row.as_bytes(),
                &[address.to_string().as_bytes()],
                &mut out, None)
            .unwrap(),
            0
        );
        assert_eq!(
            out,
            format!("net                   {address} alias\n").as_bytes()
        );
    }
    #[test]
    fn host_addresses_stop_at_the_first_line_and_names_collect_all() {
        let data = b"127.0.0.1 localhost\n127.0.0.2 a\n127.0.0.1 other\n127.0.0.3 a\n";
        let mut out = Vec::new();
        assert_eq!(lookup("hosts", data, &[b"127.0.0.1"], &mut out, None).unwrap(), 0);
        assert_eq!(out, b"127.0.0.1       localhost\n");
        out.clear();
        assert_eq!(lookup("hosts", data, &[b"a"], &mut out, None).unwrap(), 0);
        assert_eq!(out, b"127.0.0.2       a\n127.0.0.3       a\n");
    }
    #[test]
    fn short_addresses_are_their_own_names() {
        let data = b"127.0.0.1 localhost\n";
        for (key, status, expected) in [
            ("127.1", 0, "127.0.0.1       127.1\n"),
            ("0177.0.0.1", 0, "127.0.0.1       0177.0.0.1\n"),
            ("127.0.0.1", 0, "127.0.0.1       localhost\n"),
            ("127.1.", 2, ""),
            ("0x7f.1", 2, ""),
        ] {
            let mut out = Vec::new();
            let found = lookup("hosts", data, &[key.as_bytes()], &mut out, None).unwrap();
            assert_eq!((found, &out[..]), (status, expected.as_bytes()), "{key}");
        }
    }
    /// The original's answers for these files in the Debian 13 image.
    #[test]
    fn host_names_prefer_ipv6_and_join_the_names_of_their_lines() {
        for (data, key, expected) in [
            (
                "127.0.0.1 localhost\n::1 localhost ip6-localhost\n",
                "localhost",
                "::1             localhost ip6-localhost\n",
            ),
            (
                "127.0.0.1 a b\n::1 a c\n10.0.0.1 a d\nfe80::2 a e\n",
                "a",
                "::1             a c e\nfe80::2         a c e\n",
            ),
            (
                "10.0.0.1 A.b x X\n10.0.0.2 x A.b\n10.0.0.2 z x\n",
                "X",
                "10.0.0.1        A.b x X A.b x x z\n\
                 10.0.0.2        A.b x X A.b x x z\n\
                 10.0.0.2        A.b x X A.b x x z\n",
            ),
            (
                "10.0.0.1 a\n::1 c\n127.0.0.1 d\n",
                "127.0.0.1",
                "127.0.0.1       c\n",
            ),
            (
                "10.0.0.1 a\n::1 c\n127.0.0.1 d\n",
                "::ffff:127.0.0.1",
                "::ffff:127.0.0.1 d\n",
            ),
        ] {
            let mut out = Vec::new();
            let status = lookup("hosts", data.as_bytes(), &[key.as_bytes()], &mut out, None).unwrap();
            assert_eq!(
                (status, String::from_utf8(out).unwrap()),
                (0, expected.into())
            );
        }
        let mut out = Vec::new();
        let data = b"10.0.0.1 a\nfe80::2 b\n::1 c d\n::ffff:1.2.3.4 e\n";
        lookup("hosts", data, &[], &mut out, None).unwrap();
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "10.0.0.1        a\n127.0.0.1       c d\n1.2.3.4         e\n"
        );
    }
    /// The original's answers for these files in the Debian 13 image, with -A.
    #[test]
    fn addresses_to_connect_to() {
        let data = b"127.0.0.1 localhost\n::1 localhost l6\n10.1.2.3 m.x m n\n10.1.2.4 m\nfe80::1 m\n";
        let place = place("hosts", data, None);
        for (family, key, expected) in [
            (Family::Any, "localhost", "::1 127.0.0.1 localhost"),
            (Family::V4, "localhost", "127.0.0.1 127.0.0.1 localhost"),
            (Family::V4, "m", "10.1.2.3 10.1.2.4 m.x"),
            (Family::V6, "M", "fe80::1 m"),
            (Family::V6, "n", "::ffff:10.1.2.3 m.x"),
            (Family::V4, "::ffff:1.2.3.4", "1.2.3.4 ::ffff:1.2.3.4"),
            (Family::V6, "127.1", "::ffff:127.0.0.1 127.1"),
            (Family::V4, "::1", ""),
            (Family::Any, "", ""),
        ] {
            let hosts = Hosts { place: &place, family, idn: true };
            let found = hosts.find(key.as_bytes()).map(|(name, found)| {
                let found: Vec<_> = found.iter().map(|(ip, _)| ip.to_string()).collect();
                format!("{} {}", found.join(" "), String::from_utf8(name).unwrap())
            });
            assert_eq!(found.unwrap_or_default(), expected, "{key}");
        }
        let mut out = Vec::new();
        let hosts = Hosts { place: &place, family: Family::Any, idn: true };
        assert!(hosts.print(b"fe80::1%7", &mut out).unwrap());
        assert_eq!(out, b"fe80::1%7     STREAM fe80::1%7\nfe80::1%7     DGRAM  \nfe80::1%7     RAW    \n");
        let own = |text: &str| -> Vec<IpAddr> { text.split(' ').filter_map(|ip| ip.parse().ok()).collect() };
        for (all, own, expected) in [
            (Family::Any, own("10.0.0.1"), Some(Family::V4)),
            (Family::Any, own("10.0.0.1 2001:db8::1"), Some(Family::Any)),
            (Family::Any, own(""), Some(Family::Any)),
            (Family::V6, own("10.0.0.1"), None),
        ] {
            assert_eq!(configured(all, &own), expected);
        }
    }
    #[test]
    fn groups_of_an_account() {
        let mut out = Vec::new();
        let place = place("group", b"a:x:4001:t,u\nb:x:4002:u\nc:x:4003:t\n", None);
        print_groups(&place, &[b"t", b"none"], &mut out).unwrap();
        assert_eq!(out, b"t                     4001 4003\nnone                 \n");
    }
    /// The original's answers with this folder as /etc in the Debian 13 image.
    #[test]
    fn sources_of_the_configuration() {
        let etc = std::env::temp_dir().join(format!("getent-switch-{}", std::process::id()));
        std::fs::create_dir_all(&etc).unwrap();
        let write = |name: &str, text: &str| std::fs::write(etc.join(name), text).unwrap();
        write("passwd", "root:x:0:0::/:/\n-bob\nbob:x:7:7::/:/\n+dora:x:9:9::/h:/\n");
        write("group", "staff:x:50:ann,bob\n-wheel\nwheel:x:10:ann\n+ops:x:60:ann\n");
        write("networks", "lo 127.0.0.0 Alias\nshort 10\nbad x\n");
        let list = "root:x:0:0::/:/\n-bob::::::\nbob:x:7:7::/:/\n+dora:x::::/h:/\n";
        let compat = "root:x:0:0::/:/\nbob:x:7:7::/:/\n";
        let groups = |ids: &str| format!("{:<21}{ids}\n", "ann");
        for (config, words, status, expected) in [
            ("passwd: files", "passwd", 0, list),
            ("passwd: files", "passwd 9", 2, ""),
            ("passwd: compat", "passwd", 0, compat),
            ("passwd: compat", "passwd bob", 2, ""),
            ("passwd: compat", "passwd 7", 0, "bob:x:7:7::/:/\n"),
            ("passwd: nosuch", "passwd root", 2, ""),
            ("passwd: nosuch", "-s files passwd 0", 0, "root:x:0:0::/:/\n"),
            // The last choice that makes sense counts.
            ("passwd: nosuch", "-s files -s files[X passwd 0", 0, "root:x:0:0::/:/\n"),
            ("passwd: nosuch", "-s files -s nosuch passwd 0", 2, ""),
            ("passwd: files", "-s files -s [X passwd 0", 2, ""),
            ("passwd: files [SUCCESS=merge] files", "passwd root", 2, ""),
            // A line that makes no sense counts for all.
            ("passwd: files\nhosts: files [X", "passwd root", 2, ""),
            ("passwd: files\nmine: files [X", "passwd 0", 0, "root:x:0:0::/:/\n"),
            ("group: files", "initgroups ann", 0, &groups(" 50 10 60")),
            ("group: compat", "initgroups ann", 0, &groups(" 50 10")),
            ("group: nosuch", "initgroups ann", 0, &groups("")),
            ("group: files\ngroup: nosuch", "group staff", 2, ""),
            ("group: files [SUCCESS=merge] files", "group 50", 0, "staff:x:50:ann,bob,ann,bob\n"),
            ("", "networks 127", 2, ""),
            ("", "networks 127.0 ALIAS", 0, &"lo                    127.0.0.0 Alias\n".repeat(2)),
            ("", "networks short", 0, "short                 10.0.0.0\n"),
            ("", "networks bad", 0, "bad                   255.255.255.255\n"),
        ] {
            write("nsswitch.conf", config);
            let args: Vec<_> = words.split(' ').map(OsString::from).collect();
            let mut out = Vec::new();
            let found = run(&args, &etc, &mut out).unwrap();
            let found = (found, String::from_utf8(out).unwrap());
            assert_eq!(found, (status, expected.into()), "{config}: {words}");
        }
        std::fs::remove_dir_all(etc).unwrap();
    }
    #[test]
    fn keys_in_order_including_misses_and_raw_bytes() {
        let mut out = Vec::new();
        let data = b"n\xff:x:3:4::/:/\nother:x:2:4::/:/\n";
        assert_eq!(
            lookup("passwd", data, &[b"2", b"absent", b"n\xff"], &mut out, None).unwrap(),
            2
        );
        assert_eq!(out, b"other:x:2:4::/:/\nn\xff:x:3:4::/:/\n");
    }
}

#[cfg(test)]
#[path = "../suite/records.rs"]
mod records;
