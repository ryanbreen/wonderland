//! Where the servers of a realm (KDCs) are, and the way from the user's first ticket to
//! one for a server: RFC 4120 sections 3.3 and 7.2, and the referrals of RFC 6806.
use crate::{
    bits,
    cache::{self, Cache},
    conf::{Canon, Conf},
    crypt::Kind,
    failed,
    gss::Context,
    message::{code, Fault, Moment, Question, ANSWER, FAULT, FIRST_ANSWER},
    Error, Principal, Ticket, HOST,
};
use bu_dns::Resolver;
use std::{
    io::{self, Read, Write},
    net::{IpAddr, SocketAddr},
    time::{Duration, Instant, SystemTime},
};

/// The time of this machine.
pub(crate) fn now() -> Moment {
    let now = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
    let now = now.unwrap_or_default();
    (now.as_secs() as i64, now.subsec_micros())
}

/// Which servers get a ticket with which they can act for the user.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Give {
    #[default]
    Never,
    /// Those that the realm trusts with it.
    Policy,
    Always,
}
/// The server to sign in at.
#[derive(Clone, Copy, Debug)]
pub struct Ask<'a> {
    pub service: &'a str,
    pub host: &'a str,
    pub give: Give,
    /// What ties the token to the connection under it, if anything does.
    pub binding: &'a [u8],
    /// Whether the server has to prove itself before anything else.
    pub mutual: bool,
    /// When to give up.
    pub until: Option<Instant>,
}

/// A user with tickets. It keeps the new ones that it gets for as long as it lives.
#[derive(Clone)]
pub struct Client {
    pub(crate) conf: Conf,
    pub(crate) caches: Vec<Cache>,
}
impl Client {
    /// The tickets and the configuration that the environment names.
    pub fn new() -> Result<Self, Error> {
        let conf = Conf::load()?;
        let caches = cache::find(&conf.cache()?, &conf)?;
        Ok(Self { conf, caches })
    }
    /// The same for a user who has to read why there are none, and only the tickets of `who` if the
    /// user names someone.
    pub fn of_user(who: Option<&str>) -> Result<Self, Error> {
        let conf = Conf::load()?;
        let name = conf.cache()?;
        let mut caches = cache::find(&name, &conf).map_err(|error| match error {
            Error::Without => {
                let name = String::from_utf8_lossy(&name);
                Error::Failed(format!("No Kerberos credentials available (default cache: {name})"))
            }
            error => error,
        })?;
        if let Some(who) = who {
            let who = Principal::read(who, conf.home().unwrap_or_default());
            caches.retain(|cache| cache.owner == who);
            if caches.is_empty() {
                return failed(format!("Can't find client principal {who} in cache collection"));
            }
        }
        Ok(Self { conf, caches })
    }
    /// When the last of the first tickets ends, which moves when the user renews one.
    pub fn end(&self) -> i64 {
        let first = |cache: &Cache| cache.granting(cache.home(), i64::MIN).map(|ticket| ticket.end);
        self.caches.iter().filter_map(first).max().unwrap_or(0)
    }
    #[cfg(test)]
    pub(crate) fn of(conf: Conf, caches: Vec<Cache>) -> Self {
        Self { conf, caches }
    }
    /// Take the tickets that another copy of this one got since.
    pub fn learn(&mut self, other: Self) {
        for (own, other) in self.caches.iter_mut().zip(other.caches) {
            for ticket in other.tickets {
                if !own.tickets.iter().any(|old| old.bytes == ticket.bytes) {
                    own.tickets.push(ticket);
                }
            }
        }
    }
    /// Get a ticket for a server, and make the first token from it.
    pub fn begin(&mut self, ask: &Ask) -> Result<(Context, Vec<u8>), Error> {
        let until = ask.until.unwrap_or_else(later);
        let names = names(&self.conf, ask.host, until);
        let mut trouble = None;
        for name in names {
            // The cache of the server's own realm comes first.
            let realm = self.conf.realm_of(&name).map(str::to_owned);
            let own =
                |cache: &Cache| Some(&cache.owner.realm[..]) == realm.as_deref().map(str::as_bytes);
            let at = self.caches.iter().position(own).unwrap_or(0);
            match self.ticket(at, ask.service, &name, realm.as_deref(), until) {
                Ok(ticket) => {
                    let gift = match ask.give {
                        Give::Always => self.gift(at, until),
                        Give::Policy if ticket.flags & bits::TRUSTED != 0 => self.gift(at, until),
                        _ => None,
                    };
                    let time = self.time(at);
                    return Context::new(&ticket, gift.as_ref(), ask.binding, time, ask.mutual);
                }
                Err(error) => trouble = trouble.or(Some(error)),
            }
        }
        Err(trouble.unwrap_or(Error::Without))
    }
    /// The time of the realm.
    pub(crate) fn time(&self, at: usize) -> Moment {
        let (seconds, part) = now();
        (seconds + self.caches[at].ahead, part)
    }
    /// A ticket that a cache has, or a new one.
    pub(crate) fn ticket(
        &mut self,
        at: usize,
        service: &str,
        host: &str,
        realm: Option<&str>,
        until: Instant,
    ) -> Result<Ticket, Error> {
        let (time, _) = self.time(at);
        let cache = &self.caches[at];
        let realm = realm.map(str::as_bytes);
        let mut server = Principal::new(HOST, b"", &[service.as_bytes(), host.as_bytes()]);
        let good = |ticket: &&Ticket| ticket.end > time && ticket.session().is_ok();
        let held = cache.tickets.iter().filter(good).find(|ticket| {
            let place = realm.is_none_or(|realm| ticket.server.realm == realm);
            ticket.server.names == server.names && place && ticket.client == cache.owner
        });
        if let Some(ticket) = held {
            return Ok(ticket.clone());
        }
        let mut granting = cache.granting(realm.unwrap_or(b""), time);
        granting = granting.or_else(|| cache.granting(cache.home(), time));
        let Some(granting) = granting else {
            return match cache.granting(cache.home(), i64::MIN) {
                Some(ticket) if ticket.end > time => {
                    Err(ticket.session().err().unwrap_or(Error::Without))
                }
                Some(_) => failed("Ticket expired"),
                None => Err(Error::Without),
            };
        };
        let mut granting = granting.clone();
        // The realm to reach first, if the configuration tells it.
        let mut goal = realm.map(<[u8]>::to_vec);
        let mut seen: Vec<Vec<u8>> = Vec::new();
        const MOST: usize = 10;
        loop {
            let here = granting.server.grants().unwrap_or_default().to_vec();
            if seen.contains(&here) || seen.len() == MOST {
                return failed(
                    "KDC reply did not match expectations: the realms refer in a circle",
                );
            }
            if !seen.is_empty() {
                // One that closes a circle would later stand for the user's first ticket.
                self.caches[at].tickets.push(granting.clone());
            }
            seen.push(here.clone());
            goal = goal.filter(|goal| *goal != here);
            server.realm.clone_from(&here);
            let want = match &goal {
                Some(goal) => Principal::granting(goal, &here),
                None => server.clone(),
            };
            let mut found = self.ask(at, &granting, &want, 0, until);
            // A realm that knows no such server may still know the one that is named like
            // the domain.
            let domain = host
                .split_once('.')
                .map(|(_, domain)| domain.to_uppercase());
            let domain = domain.filter(|domain| seen.len() == 1 && !domain.as_bytes().eq(&here));
            if let (Err(_), None, None, Some(domain)) = (&found, realm, &goal, domain) {
                let other = Principal::granting(domain.as_bytes(), &here);
                found = self.ask(at, &granting, &other, 0, until).or(found);
            }
            let ticket = found?;
            if ticket.server.grants().is_none() {
                self.caches[at].tickets.push(ticket.clone());
                return Ok(ticket);
            }
            granting = ticket;
        }
    }
    /// A copy of the first ticket for a server to use.
    fn gift(&self, at: usize, until: Instant) -> Option<Ticket> {
        let cache = &self.caches[at];
        let ticket = cache.granting(cache.home(), self.time(at).0)?;
        let ticket = Some(ticket).filter(|ticket| ticket.flags & bits::FORWARDABLE != 0)?;
        let options = bits::FORWARDED | ticket.flags & bits::RENEWABLE;
        let gift = self.ask(at, ticket, &ticket.server, options, until);
        gift.ok().filter(|gift| gift.server == ticket.server)
    }
    /// Ask the realm that a ticket is for.
    fn ask(
        &self,
        at: usize,
        granting: &Ticket,
        server: &Principal,
        options: u32,
        until: Instant,
    ) -> Result<Ticket, Error> {
        let options = options | bits::CANONICALIZE | granting.flags & bits::FORWARDABLE;
        let kinds: Vec<Kind> = self.conf.kinds();
        let question = Question::new(granting, server, options, &kinds, self.time(at))?;
        let realm = String::from_utf8_lossy(&server.realm);
        let reply = self.exchange(&realm, &question.message, until)?;
        question.answer(&reply)
    }
    /// Send a message to a realm, and wait for its reply.
    pub(crate) fn exchange(
        &self,
        realm: &str,
        message: &[u8],
        until: Instant,
    ) -> Result<Vec<u8>, Error> {
        let limit = self.conf.text("udp_preference_limit");
        let limit = limit.and_then(|text| text.parse().ok()).unwrap_or(1465);
        let mut ways = Vec::new();
        for place in self.places(realm, until)? {
            for to in bu_inet::endpoints(place.host.as_bytes(), place.port).unwrap_or_default() {
                let tcp = [false, true].into_iter();
                let tcp = tcp.filter(|tcp| place.tcp.is_none_or(|only| only == *tcp));
                ways.extend(tcp.map(|tcp| (to, tcp)));
            }
        }
        ways.sort_by_key(|(_, tcp)| *tcp != (message.len() > limit));
        for wait in [1, 2, 4] {
            let mut next = 0;
            while let Some(&(to, tcp)) = ways.get(next) {
                let left = until.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    break;
                }
                let wait = left.min(Duration::from_secs(wait));
                match once(to, tcp, message, wait) {
                    Ok(reply) => {
                        let fault = Fault::read(&reply).map(|fault| fault.code);
                        if tcp || fault != Some(code::TOO_BIG) {
                            return Ok(reply);
                        }
                        ways.retain(|way| way.1 && way.0 != to);
                        ways.insert(0, (to, true));
                        next = 0;
                    }
                    Err(e)
                        if matches!(
                            e.kind(),
                            io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                        ) =>
                    {
                        next += 1;
                    }
                    Err(_) => {
                        ways.remove(next);
                    }
                }
            }
        }
        failed(format!("Cannot contact any KDC for realm '{realm}'"))
    }
    /// The servers of a realm: those of the configuration, or else those of DNS.
    fn places(&self, realm: &str, until: Instant) -> Result<Vec<Place>, Error> {
        let named = self.conf.servers(realm);
        let mut places: Vec<_> = named.iter().filter_map(|text| Place::read(text)).collect();
        if named.is_empty() && self.conf.on("dns_lookup_kdc", true) {
            if self.conf.on("dns_uri_lookup", true) {
                places = look(&format!("_kerberos.{realm}"), 256, until, |words| {
                    // "krb5srv:FLAGS:TRANSPORT:PLACE" in quotation marks.
                    let mut parts = words.first()?.trim_matches('"').splitn(4, ':');
                    let ours = parts.next()?.eq_ignore_ascii_case("krb5srv");
                    parts.next()?;
                    let way = parts.next().filter(|_| ours)?.to_ascii_lowercase();
                    Place::read(&format!("{way}/{}", parts.next()?))
                });
            }
            for (way, tcp) in [("udp", false), ("tcp", true)] {
                // What the first question found already is enough.
                if places
                    .iter()
                    .any(|place| place.tcp.is_none_or(|own| own == tcp))
                {
                    continue;
                }
                places.extend(look(
                    &format!("_kerberos._{way}.{realm}"),
                    33,
                    until,
                    |words| {
                        let [port, host] = words else { return None };
                        let host = host.trim_end_matches('.').to_owned();
                        let port = port.parse().ok()?;
                        let tcp = Some(tcp);
                        (!host.is_empty()).then_some(Place { host, port, tcp })
                    },
                ));
            }
        }
        match places.is_empty() {
            true => failed(format!("Cannot find KDC for realm \"{realm}\"")),
            false => Ok(places),
        }
    }
}
/// The names under which a realm may know a host, in the order to try them.
pub(crate) fn names(conf: &Conf, host: &str, until: Instant) -> Vec<String> {
    let plain = |name: &str| name.trim_end_matches('.').to_ascii_lowercase();
    let own = || {
        let name = plain(host);
        let more = match conf.text("qualify_shortname") {
            Some(domain) => domain.to_owned(),
            None => {
                let domain = Resolver::load(53).search.into_iter().next();
                domain.map_or(String::new(), |d| String::from_utf8_lossy(&d).into())
            }
        };
        match name.contains(['.', ':']) || more.is_empty() {
            true => name,
            false => format!("{name}.{}", plain(&more)),
        }
    };
    let known = || {
        let Ok((name, addresses)) = resolve(host, &own(), until) else {
            return own();
        };
        let back = addresses.first().filter(|_| conf.on("rdns", true));
        let back = back.and_then(|ip| bu_dns::name_of(*ip, patience(until)));
        plain(&String::from_utf8_lossy(&back.unwrap_or(name)))
    };
    match conf.canon() {
        Canon::Always => vec![known()],
        Canon::Never => vec![own()],
        Canon::Fallback => {
            let mut names = vec![own(), known()];
            names.dedup();
            names
        }
    }
}
/// How long the way to a ticket may take if the caller has no limit.
const PATIENCE: Duration = Duration::from_secs(30);
pub(crate) fn later() -> Instant {
    Instant::now() + PATIENCE
}
/// How long a name server has for its answer.
fn patience(until: Instant) -> Duration {
    let left = until.saturating_duration_since(Instant::now());
    left.min(Duration::from_secs(5))
}

impl Cache {
    fn home(&self) -> &[u8] {
        self.start.as_deref().unwrap_or(&self.owner.realm)
    }
    /// The newest ticket with which a realm gives out others.
    fn granting(&self, realm: &[u8], time: i64) -> Option<&Ticket> {
        let mut tickets = self.tickets.iter().rev();
        tickets.find(|ticket| {
            let own = ticket.server.grants() == Some(realm) && ticket.client == self.owner;
            own && (time == i64::MIN || ticket.end > time && ticket.session().is_ok())
        })
    }
}

/// A server of a realm.
#[derive(Debug, PartialEq, Eq)]
struct Place {
    host: String,
    port: u16,
    /// Whether only TCP reaches it, or only UDP.
    tcp: Option<bool>,
}
impl Place {
    /// `HOST`, `HOST:PORT`, or `[ADDRESS]:PORT`, perhaps with `udp/` or `tcp/` ahead of it.
    fn read(text: &str) -> Option<Self> {
        let (tcp, text) = match text.split_once('/') {
            Some(("udp", rest)) => (Some(false), rest),
            Some(("tcp", rest)) => (Some(true), rest),
            // A web server that passes messages on, or a socket of this machine.
            Some(_) => return None,
            None => (None, text),
        };
        let (host, port) = match text.strip_prefix('[') {
            Some(rest) => {
                let (host, port) = rest.split_once(']')?;
                (host, port.strip_prefix(':'))
            }
            None => match text.split_once(':') {
                Some((host, port)) if !port.contains(':') => (host, Some(port)),
                _ => (text, None),
            },
        };
        let port = port.map_or(Some(88), |port| port.parse().ok())?;
        let host = host.trim().to_owned();
        (!host.is_empty()).then_some(Self { host, port, tcp })
    }
}
/// The canonical name of a host, and its addresses.
#[cfg(any(target_os = "linux", target_os = "macos", target_os = "freebsd"))]
fn resolve(host: &str, _: &str, _: Instant) -> io::Result<(Vec<u8>, Vec<IpAddr>)> {
    bu_inet::host(host.as_bytes())
}
/// The same where the system tells only addresses. The name is then the first one of the line
/// in /etc/hosts that has the host, or the one at the end of the aliases that DNS gives for
/// `full`.
#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "freebsd")))]
fn resolve(host: &str, full: &str, until: Instant) -> io::Result<(Vec<u8>, Vec<IpAddr>)> {
    use std::net::ToSocketAddrs;
    let addresses: Vec<_> = (host, 0).to_socket_addrs()?.map(|to| to.ip()).collect();
    let hosts = bu_inet::config("/etc/hosts").unwrap_or_default();
    let listed = hosts.split(|b| *b == b'\n').find_map(|line| {
        let mut names = bu_inet::fields(line).skip(1).peekable();
        let first = names.peek()?.to_vec();
        let own = names.any(|name| name.eq_ignore_ascii_case(host.as_bytes()));
        own.then_some(first)
    });
    let asked = || {
        let kind = if addresses.first()?.is_ipv4() { 1 } else { 28 };
        let mut records = ask(full, kind, until)?.records.into_iter();
        let own = records.find(|record| (record.section, record.ty) == (0, kind))?;
        Some(own.name)
    };
    let name = match host.parse::<IpAddr>() {
        Ok(_) => None,
        Err(_) => listed.or_else(asked),
    };
    Ok((name.unwrap_or_else(|| host.into()), addresses))
}
/// The answer of the first name server that has one.
fn ask(name: &str, ty: u16, until: Instant) -> Option<bu_dns::Message> {
    Resolver::load(53).servers.into_iter().find_map(|server| {
        let client = bu_dns::Client {
            server,
            timeout: patience(until),
            tcp: false,
            edns: false,
            signed: false,
        };
        client.ask(name.as_bytes(), ty, true).ok()
    })
}
/// Ask DNS for the servers of a realm, the first one to use first.
fn look(
    name: &str,
    ty: u16,
    until: Instant,
    read: impl Fn(&[&str]) -> Option<Place>,
) -> Vec<Place> {
    let mut found = Vec::new();
    for record in ask(name, ty, until)
        .into_iter()
        .flat_map(|reply| reply.records)
    {
        let text = String::from_utf8_lossy(&record.data);
        let mut words = text.split_ascii_whitespace();
        let mut rank = || words.next()?.parse::<u16>().ok();
        let (Some(rank), Some(weight)) = (rank(), rank()) else {
            continue;
        };
        if (record.section, record.ty) == (0, ty) {
            let words: Vec<_> = words.collect();
            found.extend(read(&words).map(|place| (rank, u16::MAX - weight, place)));
        }
    }
    found.sort_by_key(|(rank, weight, _)| (*rank, *weight));
    found.into_iter().map(|(.., place)| place).collect()
}

/// One message to one address, and the reply.
fn once(to: SocketAddr, tcp: bool, message: &[u8], wait: Duration) -> io::Result<Vec<u8>> {
    let until = Instant::now() + wait;
    const OURS: [u8; 3] = [FIRST_ANSWER, ANSWER, FAULT];
    let ours = |reply: &[u8]| matches!(reply.first(), Some(tag) if OURS.contains(&(tag & 31)));
    let bad = || io::Error::from(io::ErrorKind::InvalidData);
    if tcp {
        let mut stream = bu_inet::connect(to, Some(wait))?;
        let size = message.len() as u32;
        stream.write_all(&[&size.to_be_bytes(), message].concat())?;
        // The time is for the whole reply, however small its parts are.
        let mut read = |mut room: &mut [u8]| {
            while !room.is_empty() {
                let left = until.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    return Err(io::ErrorKind::TimedOut.into());
                }
                stream.set_read_timeout(Some(left))?;
                let size = stream.read(room)?;
                if size == 0 {
                    return Err(io::Error::from(io::ErrorKind::UnexpectedEof));
                }
                room = &mut room[size..];
            }
            Ok(())
        };
        let mut size = [0; 4];
        read(&mut size)?;
        // No ticket is anywhere near this long.
        const MOST: u32 = 1 << 20;
        let size = u32::from_be_bytes(size);
        if size > MOST {
            return Err(bad());
        }
        let mut reply = vec![0; size as usize];
        read(&mut reply)?;
        return ours(&reply).then_some(reply).ok_or_else(bad);
    }
    let socket = bu_inet::udp(to, Some(wait))?;
    socket.connect(to)?;
    socket.send(message)?;
    let mut reply = vec![0; 1 << 16];
    loop {
        let size = socket.recv(&mut reply)?;
        if ours(&reply[..size]) {
            reply.truncate(size);
            return Ok(reply);
        }
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        socket.set_read_timeout(Some(left))?;
    }
}

#[test]
fn places() {
    let place = |host: &str, port, tcp| {
        Some(Place {
            host: host.into(),
            port,
            tcp,
        })
    };
    for (text, want) in [
        ("kdc.example", place("kdc.example", 88, None)),
        ("kdc.example:750", place("kdc.example", 750, None)),
        ("tcp/kdc.example", place("kdc.example", 88, Some(true))),
        (
            "udp/[2001:db8::1]:89",
            place("2001:db8::1", 89, Some(false)),
        ),
        ("2001:db8::1", place("2001:db8::1", 88, None)),
        ("[2001:db8::1]", place("2001:db8::1", 88, None)),
        ("https://kdc.example/KdcProxy", None),
        ("kdc.example:x", None),
        ("", None),
    ] {
        assert_eq!(Place::read(text), want, "{text}");
    }
}
