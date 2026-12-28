//! Name servers and plain questions to them, for host and nslookup. dig has
//! questions of its own and shares the servers.
use crate::{
    talk::{self, place, say, Asked, Clock, Stream, Timed},
    text,
    wire::{self, Message, Record, NS},
};
use std::{
    hash::{BuildHasher, RandomState},
    io,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    time::{Duration, Instant},
};

#[derive(Clone)]
pub struct Server {
    pub address: SocketAddr,
    /// The name it was given by, or its address.
    pub name: String,
}
impl From<SocketAddr> for Server {
    fn from(address: SocketAddr) -> Self {
        let name = talk::address(address);
        Self { address, name }
    }
}
impl Server {
    /// The address with this port. All else of it stays, also the interface
    /// that a link-local one is behind.
    pub fn at(&self, port: u16) -> SocketAddr {
        let mut to = self.address;
        to.set_port(port);
        to
    }
}
/// Which kinds of addresses may be asked.
#[derive(Clone, Copy)]
pub struct Family {
    pub v4: bool,
    pub v6: bool,
}
impl Family {
    pub const ANY: Self = Self { v4: true, v6: true };
    pub fn allows(self, ip: IpAddr) -> bool {
        if ip.is_ipv4() {
            self.v4
        } else {
            self.v6
        }
    }
    /// A server's addresses, of the families that may be asked, or why there
    /// is none. An IPv4 one can stand alone, for `acceptable` to tell about.
    pub fn resolve(self, name: &[u8], port: u16) -> Result<Vec<Server>, Vec<u8>> {
        let text = String::from_utf8_lossy(name);
        let bad = |why| [b"couldn't get address for '", name, b"': ", why].concat();
        let fits = |b: &u8| b.is_ascii_alphanumeric() || b".-_:%".contains(b) || !b.is_ascii();
        if matches!(name, [] | [b'-', ..]) || !name.iter().all(fits) {
            return Err(bad(b"not found"));
        }
        // The root has no address, and no resolver needs to say so.
        if name == b"." {
            return Err(bad(b"failure"));
        }
        // This host has its name in the hosts file, with no final dot.
        let host = if name == b"localhost." {
            b"localhost"
        } else {
            name
        };
        // An address of the other family is for `acceptable` to tell about.
        let family = match (self.v4, self.v6) {
            _ if bu_inet::numeric(host, port).is_some() => bu_inet::Family::Any,
            (true, false) => bu_inet::Family::V4,
            (false, true) => bu_inet::Family::V6,
            _ => bu_inet::Family::Any,
        };
        let found = bu_inet::endpoints_of(host, port, family);
        let mut found = found.map_err(|e| {
            // No name server knows a name with other letters than those of ASCII.
            let known = bu_inet::lookup_reason(&e) == bu_inet::NO_ADDRESS || !host.is_ascii();
            bad(if known { b"not found" } else { b"failure" })
        })?;
        found.sort_by_key(|a| *a != SocketAddr::new(Ipv6Addr::LOCALHOST.into(), port));
        let mut servers: Vec<Server> = Vec::new();
        for address in found {
            let left_out = address.is_ipv6() && !self.v6;
            if !left_out && !servers.iter().any(|s| s.address == address) {
                servers.push(Server {
                    address,
                    name: text.clone().into_owned(),
                })
            }
        }
        if servers.is_empty() {
            return Err(bad(b"address family not supported"));
        }
        let six = servers.iter().any(|s| s.address.is_ipv6());
        if six && !self.v4 {
            servers.retain(|s| s.address.is_ipv6());
        }
        Ok(servers)
    }
    /// Leave out the servers of a family that is not to be asked, and say so
    /// when none is left.
    pub fn acceptable(self, servers: &mut Vec<Server>) {
        servers.retain(|s| {
            let ip = s.address.ip();
            let fits = self.allows(ip);
            if ip.is_ipv4() && !fits {
                say(&format!(";; Skipping mapped address '::ffff:{ip}'\n"));
            }
            fits
        });
        if servers.is_empty() {
            say(";; No acceptable nameservers\n");
        }
    }
    /// The addresses of the servers that NS records name, of the families that
    /// may be asked. The addresses that come with the records save a question.
    /// When none has one, the error says so.
    pub fn delegated<'a>(
        self,
        m: &Message,
        records: impl Iterator<Item = &'a Record>,
        port: u16,
    ) -> Result<Vec<Server>, String> {
        let mut servers = Vec::new();
        let mut last = None;
        for r in records.filter(|r| r.ty == NS).take(16) {
            let name = wire::name_text(&r.data);
            let shown = wire::undotted(&name);
            let glue = m.sections[2]
                .iter()
                .filter(|a| a.name.eq_ignore_ascii_case(&r.data));
            let glue = glue.filter_map(|a| {
                bu_inet::socket_from_octets(&a.data, [0; 2])
                    .filter(|s| matches!(a.ty, 1 | 28) && self.allows(s.ip()))
            });
            let before = servers.len();
            servers.extend(glue.take(16).map(|address| Server {
                address,
                name: shown.into(),
            }));
            if servers.len() > before {
                continue;
            }
            // Only an address loses the final dot: a name stays absolute.
            let literal = bu_inet::parse_ip(shown.as_bytes()).is_some();
            let ask = if literal { shown } else { &name };
            let found = self.resolve(ask.as_bytes(), port).unwrap_or_default();
            let found = found
                .into_iter()
                .filter(|s| literal || self.allows(s.address.ip()));
            servers.extend(found.take(16).map(|s| Server {
                name: shown.into(),
                ..s
            }));
            if servers.len() == before {
                say(&format!("couldn't get address for '{shown}': failure\n"));
                last.get_or_insert(shown.to_owned());
            }
        }
        match last.filter(|_| servers.is_empty()) {
            Some(name) => Err(format!("couldn't get address for '{name}': no more")),
            None => {
                if !servers.is_empty() {
                    self.acceptable(&mut servers);
                }
                Ok(servers)
            }
        }
    }
}

/// How long to wait for a reply.
#[derive(Clone, Copy)]
pub enum Wait {
    /// 5 seconds, or 10 over TCP.
    Usual,
    Seconds(u64),
    Forever,
}
/// How host and nslookup ask.
#[derive(Clone)]
pub struct Rules {
    /// The serial number after which IXFR asks for changes.
    pub serial: u32,
    pub port: u16,
    pub class: u16,
    pub tcp: bool,
    pub recurse: bool,
    pub tries: u32,
    pub wait: Wait,
    /// Whether a SERVFAIL reply counts, though another server could be asked.
    pub fail: bool,
    /// Whether the servers are those of the resolver. One of them that does not
    /// ask others for us is passed over while another is left.
    pub resolver: bool,
    /// Whether to tell about truncated replies, and servers that are passed over.
    pub comments: bool,
    /// Whether to name each question.
    pub trying: bool,
    /// Whether the caller tells that no server answered.
    pub quiet: bool,
    /// Whether the standard error hears about each step.
    pub steps: bool,
}
pub struct Reply {
    pub message: Message,
    pub server: Server,
    pub elapsed: Duration,
    pub size: usize,
    /// Whether it came over TCP, so that the next question goes there at once.
    pub tcp: bool,
    /// Where the rest of a transfer comes from, and how long to wait for each
    /// message of it.
    pub rest: Option<Rest>,
}
type Rest = (Stream<Timed>, Option<Duration>);
/// Where an attempt stopped: before anything was sent, or after.
enum Failure {
    Setup(io::Error),
    Talk(io::Error),
    /// The reply is about something else, and all is told.
    Other,
}
impl Rules {
    pub fn new(port: u16, tries: u32) -> Self {
        Self {
            serial: 0,
            port,
            class: 1,
            tcp: false,
            recurse: true,
            tries,
            wait: Wait::Usual,
            fail: false,
            resolver: false,
            comments: false,
            trying: false,
            quiet: false,
            steps: false,
        }
    }
    /// Tell about a step, for a person who wonders where the time goes.
    fn step(&self, text: impl FnOnce() -> String) {
        if self.steps {
            bu_sys::eprintln!("{}", text());
        }
    }
    fn limit(&self, tcp: bool) -> Option<Duration> {
        match self.wait {
            Wait::Usual => Some(Duration::from_secs(if tcp { 10 } else { 5 })),
            Wait::Seconds(n) => Some(Duration::from_secs(n.max(1))),
            Wait::Forever => None,
        }
    }
    fn query(&self, name: &[u8], ty: u16) -> Vec<u8> {
        let id = RandomState::new().hash_one((name, ty)) as u16;
        // A transfer comes from the server's own zone.
        let recurse = self.recurse && !matches!(ty, wire::AXFR | wire::IXFR);
        let mut q = crate::question(id, name, ty, self.class, recurse);
        if ty == wire::IXFR {
            q[9] = 1;
            q.extend(crate::held(self.class, self.serial));
        }
        q
    }
    fn exchange(
        &self,
        q: &[u8],
        asked: Asked,
        to: SocketAddr,
        tcp: bool,
    ) -> Result<(Vec<u8>, Option<Rest>), Failure> {
        let limit = self.limit(tcp);
        // A reply that cannot be read is told about as it is.
        let fits = |m: &Message| m.broken.is_some() || asked.answered(m);
        if !tcp {
            let socket = bu_inet::udp_to(to, limit).map_err(Failure::Setup)?;
            socket.send(q).map_err(Failure::Talk)?;
            let id = u16::from_be_bytes([q[0], q[1]]);
            let fits = |m: &Message| talk::same_opcode(m, 0) && fits(m);
            let bytes = talk::receive(&socket, id, limit, fits).map_err(Failure::Talk)?;
            return Ok((bytes, None));
        }
        let stream = bu_inet::connect(to, limit).map_err(Failure::Setup)?;
        let clock = Clock::default();
        clock.start(limit);
        let mut s = Stream(Timed(stream, clock));
        s.send(q).map_err(Failure::Talk)?;
        let mut bytes = s.message().map_err(Failure::Talk)?;
        let id = u16::from_be_bytes([q[0], q[1]]);
        while talk::replies(id, &bytes) && !talk::same_opcode(&Message::read(&bytes), 0) {
            bytes = s.message().map_err(Failure::Talk)?;
        }
        if Message::read(&bytes).id != id {
            return Err(Failure::Other);
        }
        match fits(&Message::read(&bytes)) {
            true => Ok((bytes, Some((s, limit)))),
            false => Err(Failure::Other),
        }
    }
    /// Ask the servers in turn, and show what goes wrong on the way. `text`
    /// is the name as the user gave it. Without a reply, all is told.
    pub fn ask(&self, servers: &[Server], name: &[u8], text: &str, ty: u16) -> Option<Reply> {
        let trying = || {
            if self.trying {
                let name = wire::name_text(name);
                say(&format!("Trying \"{}\"\n", wire::undotted(&name)));
            }
        };
        let none = || {
            if !self.quiet {
                say(";; no servers could be reached\n");
            }
        };
        let asked = Asked(Some((name, ty, self.class)));
        trying();
        let last = servers.len().saturating_sub(1);
        let mut tries = self.tries;
        // After a reply that was cut short, the next servers hear over TCP too.
        let mut tcp = self.tcp || ty == wire::AXFR;
        for (at, server) in servers.iter().enumerate() {
            let to = server.at(self.port);
            // The tries are for all the servers, and each gets at least one.
            let mut again = true;
            while again {
                tries = tries.saturating_sub(1);
                again = tries > 0;
                let q = self.query(name, ty);
                self.step(|| {
                    let by = if tcp { "TCP" } else { "UDP" };
                    let limit = self.limit(tcp).map(|limit| limit.as_secs());
                    let limit = limit.map_or("no limit".into(), |s| format!("{s} s"));
                    format!(
                        "asking {} for {} {} {} over {by}: {} bytes, {limit}, {tries} tries left",
                        place(to),
                        wire::name_text(name),
                        wire::class_name(self.class),
                        wire::type_name(ty),
                        q.len()
                    )
                });
                let start = Instant::now();
                let result = self.exchange(&q, asked, to, tcp);
                self.step(|| {
                    let time = start.elapsed().as_millis();
                    let what = match &result {
                        Ok((bytes, _)) => format!("a reply of {} bytes", bytes.len()),
                        Err(Failure::Setup(_)) => "no connection".into(),
                        Err(Failure::Talk(_)) => "no reply".into(),
                        Err(Failure::Other) => "a reply to another question".into(),
                    };
                    format!("{what} from {} after {time} ms", place(to))
                });
                let (bytes, rest) = match result {
                    Ok(got) => got,
                    Err(Failure::Setup(e)) => {
                        say(&talk::unreachable(to, tcp, text, &e));
                        if again || at == last {
                            none();
                            if !again {
                                return None;
                            }
                        }
                        continue;
                    }
                    Err(Failure::Talk(e)) => {
                        say(&talk::trouble(to, &e));
                        continue;
                    }
                    Err(Failure::Other) => return None,
                };
                let message = Message::read(&bytes);
                // A reply that stops inside a record is bad even when it says that
                // it is cut short: unlike dig, the originals do not ask over TCP then.
                if let Some(fault) = message.broken {
                    say(&text::packet(&bytes, fault.why));
                    return None;
                }
                if message.flags & 0x200 != 0 && !tcp {
                    if self.comments {
                        say(";; Truncated, retrying in TCP mode.\n");
                    }
                    trying();
                    tcp = true;
                    (tries, again) = (tries + 1, true);
                    continue;
                }
                let transfer = matches!(ty, wire::AXFR | wire::IXFR);
                let alone = self.resolver && self.recurse && !transfer;
                let why = if message.rcode() == 2 && !self.fail {
                    Some("SERVFAIL reply")
                } else if message.flags & 0x80 == 0 && alone {
                    Some("recursion not available")
                } else {
                    None
                };
                if let Some(why) = why {
                    let next = at < last;
                    if self.comments {
                        let ip = talk::address(to);
                        let next = if next { ", trying next server" } else { "" };
                        say(&format!(";; Got {why} from {ip}{next}\n"));
                    }
                    if next {
                        break;
                    }
                }
                return Some(Reply {
                    message,
                    server: Server {
                        address: to,
                        name: server.name.clone(),
                    },
                    elapsed: start.elapsed(),
                    size: bytes.len(),
                    tcp,
                    // Another reply ends its connection: a server may serve one at a time.
                    rest: rest.filter(|_| transfer),
                });
            }
        }
        none();
        None
    }
    /// Ask for one name after another until one exists, and give the last
    /// question's place with its reply. A name that does not exist is passed
    /// over, and `passed` hears about it.
    pub fn search(
        &self,
        servers: &[Server],
        names: &[Name],
        ty: u16,
        mut passed: impl FnMut(&Reply, &Name),
    ) -> Option<(Reply, usize)> {
        let given = &names.last()?.text;
        let mut rules = self.clone();
        for (at, name) in names.iter().enumerate() {
            if names.len() > 1 {
                self.step(|| format!("name {} of {}: {}", at + 1, names.len(), name.text));
            }
            let reply = rules.ask(servers, &name.wire, given, ty)?;
            if reply.message.rcode() != 3 || at + 1 == names.len() {
                return Some((reply, at));
            }
            rules.tcp |= reply.tcp;
            passed(&reply, name);
        }
        None
    }
}
/// A name to ask for: its labels, and what to call it.
pub struct Name {
    pub wire: wire::Name,
    pub text: String,
}
impl Name {
    /// The text of the labels, without the final dot.
    pub fn own(&self) -> String {
        wire::undotted(&wire::name_text(&self.wire)).to_owned()
    }
}
/// Whether a name has so few dots that the search list is for it.
pub fn few_dots(name: &[u8], ndots: usize) -> bool {
    name.iter().filter(|b| **b == b'.').count() < ndots
}
/// Whether a name is whole, with a dot at its end, so that nothing in the
/// search list makes another one of it.
pub fn absolute(name: &[u8]) -> bool {
    let after = |origin| wire::name(name, origin).ok();
    after(&[0]) == after(b"\x01x\0")
}
/// Whether names can stand in other letters than those of ASCII: in a locale
/// that has them, and with no IDN_DISABLE in the environment, whatever it says.
pub fn letters() -> bool {
    std::env::var_os("IDN_DISABLE").is_none() && wide()
}
/// Whether the locale has other letters than those of ASCII.
pub fn wide() -> bool {
    bu_bytes::Charset::of_locale() == bu_bytes::Charset::Utf8
}
/// A name as DNS spells it. One that cannot be spelled so is asked for as it is.
pub fn spelled(name: &[u8]) -> Vec<u8> {
    bu_idn::question(name).unwrap_or_else(|| name.to_vec())
}
/// The names that one stands for. One with enough dots stands alone, and
/// another goes through the search list first.
pub fn names(name: &[u8], ndots: usize, search: &[Vec<u8>]) -> Result<Vec<Name>, Vec<u8>> {
    let text = String::from_utf8_lossy(name).into_owned();
    let legal = |why: &str| format!("'{text}' is not a legal name ({why})").into_bytes();
    let letters = letters();
    let own = |name: &[u8]| match letters {
        true => spelled(name),
        false => name.to_vec(),
    };
    let name = &own(name)[..];
    let whole = wire::name(name, &[0]).map_err(legal)?;
    let mut names = Vec::new();
    if few_dots(name, ndots) && !absolute(name) {
        // BIND takes 8 of them.
        for origin in search.iter().take(8) {
            let origin = wire::name(&own(origin), &[0]).map_err(legal)?;
            let wire = wire::name(name, &origin).map_err(legal)?;
            let text = wire::undotted(&wire::name_text(&wire)).to_owned();
            names.push(Name { wire, text });
        }
    }
    names.push(Name { wire: whole, text });
    Ok(names)
}
/// The name that the answer ends at when `name` is an alias.
pub fn follow(m: &Message, name: &[u8]) -> Option<wire::Name> {
    let mut at = name;
    for r in &m.sections[0] {
        if r.ty == wire::CNAME && r.name.eq_ignore_ascii_case(at) {
            at = &r.data;
        }
    }
    (at != name).then(|| at.to_vec())
}
/// The messages of a transfer as they come. `each` shows one, and the result
/// tells whether the zone was whole, with the last one's size and the time that
/// all took. `since` is the serial number after which changes were asked for.
pub fn transfer(
    mut reply: Reply,
    since: Option<u32>,
    mut each: impl FnMut(&Reply),
) -> (bool, Reply) {
    let start = Instant::now() - reply.elapsed;
    let mut end = talk::End::default();
    let whole = loop {
        let m = &reply.message;
        let over = end.message(since, &m.sections[0]);
        let fine = m.rcode() == 0 && end.serial.is_some();
        each(&reply);
        if !fine {
            say("; Transfer failed.\n");
            break false;
        }
        if over {
            break true;
        }
        let next = match &mut reply.rest {
            Some((s, limit)) => {
                // What was shown meanwhile may have waited for its reader.
                s.0 .1.start(*limit);
                s.message()
            }
            None => Err(io::ErrorKind::UnexpectedEof.into()),
        };
        match next {
            Ok(bytes) => {
                reply.size = bytes.len();
                reply.message = Message::read(&bytes);
                if let Some(fault) = reply.message.broken {
                    say(&text::packet(&bytes, fault.why));
                    break false;
                }
            }
            Err(e) => {
                say(&talk::trouble(reply.server.address, &e));
                break false;
            }
        }
    };
    reply.elapsed = start.elapsed();
    (whole, reply)
}
/// What resolv.conf(5) says, or that it is broken.
pub fn configured(port: u16) -> Result<crate::Resolver, &'static str> {
    let mut config = crate::Resolver::load(port);
    if config.broken {
        return Err("parse of /etc/resolv.conf failed");
    }
    // Nothing waits for no time or asks no times.
    config.timeout = config.timeout.filter(|n| *n > 0);
    config.attempts = config.attempts.filter(|n| *n > 0);
    Ok(config)
}
/// The resolver's servers, or this host when it has none.
pub fn resolver(config: &crate::Resolver, port: u16, family: Family) -> Vec<Server> {
    let local: [IpAddr; 2] = [Ipv6Addr::LOCALHOST.into(), Ipv4Addr::LOCALHOST.into()];
    match &config.servers[..] {
        [] => {
            let asked = local.into_iter().filter(|ip| family.allows(*ip));
            asked.map(|ip| SocketAddr::new(ip, port).into()).collect()
        }
        found => found.iter().map(|&address| address.into()).collect(),
    }
}
/// Where a reply came from and how long it took, as host -v says it.
pub fn received(reply: &Reply) -> String {
    format!(
        "Received {} bytes from {} in {} ms\n",
        reply.size,
        place(reply.server.address),
        reply.elapsed.as_millis()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::SOA;

    #[test]
    fn the_search_list_is_for_names_without_a_dot_at_their_end() {
        let search = [b"one.test".to_vec(), b"two.test".to_vec()];
        let asked = |name: &[u8], ndots| {
            let names = names(name, ndots, &search).unwrap();
            let names = names.iter().map(|n| wire::name_text(&n.wire));
            names.collect::<Vec<_>>()
        };
        let all = ["a.b.one.test.", "a.b.two.test.", "a.b."];
        assert_eq!(asked(b"a.b", 5), all);
        assert_eq!(asked(b"a.b", 1), ["a.b."]);
        assert_eq!(asked(b"a.b.", 5), ["a.b."]);
        assert_eq!(asked(b".", 5), ["."]);
        // This dot belongs to the label.
        assert_eq!(asked(b"a\\.", 5).len(), 3);
    }
    #[test]
    fn another_port_keeps_the_interface() {
        let server = Server::from(bu_inet::numeric(b"fe80::1%3", 53).unwrap());
        assert_eq!(server.name, "fe80::1%3");
        assert_eq!(place(server.at(5353)), "fe80::1%3#5353");
        assert_eq!(server.at(53), server.address);
    }

    #[test]
    fn a_reply_says_that_it_came_over_tcp_after_one_that_was_cut_short() {
        let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let address = socket.local_addr().unwrap();
        let listener = std::net::TcpListener::bind(address).unwrap();
        let worker = std::thread::spawn(move || {
            let mut bytes = [0; 512];
            let (size, from) = socket.recv_from(&mut bytes).unwrap();
            // A reply that is cut short.
            bytes[2] = 0x82;
            socket.send_to(&bytes[..size], from).unwrap();
            let mut stream = Stream(listener.accept().unwrap().0);
            let mut bytes = stream.message().unwrap();
            bytes[2] = 0x80;
            stream.send(&bytes).unwrap();
        });
        let rules = Rules::new(address.port(), 1);
        let name = wire::name(b"a.test", &[0]).unwrap();
        let reply = rules.ask(&[address.into()], &name, "a.test", 1).unwrap();
        assert!(reply.tcp && reply.rest.is_none());
        worker.join().unwrap();
    }

    #[test]
    fn the_next_name_of_a_search_goes_where_the_last_one_had_to() {
        let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let address = socket.local_addr().unwrap();
        let listener = std::net::TcpListener::bind(address).unwrap();
        std::thread::spawn(move || {
            let mut bytes = [0; 512];
            let (size, from) = socket.recv_from(&mut bytes).unwrap();
            bytes[2] = 0x82;
            socket.send_to(&bytes[..size], from).unwrap();
            // Over TCP, the first name does not exist, and the second does.
            for code in [3, 0] {
                let mut stream = Stream(listener.accept().unwrap().0);
                let mut bytes = stream.message().unwrap();
                (bytes[2], bytes[3]) = (0x80, code);
                stream.send(&bytes).unwrap();
            }
        });
        let mut rules = Rules::new(address.port(), 1);
        rules.wait = Wait::Seconds(2);
        let names = names(b"a", 1, &[b"one.test".to_vec()]).unwrap();
        let (reply, at) = rules
            .search(&[address.into()], &names, 1, |_, _| {})
            .unwrap();
        assert!(reply.tcp && at == 1);
    }

    /// A message of a transfer, with these records of the root.
    fn message(types: &[u16]) -> Vec<u8> {
        let mut b = vec![0, 0, 0x84, 0, 0, 0, 0, types.len() as u8, 0, 0, 0, 0];
        for ty in types {
            let data: &[u8] = if *ty == SOA {
                &[0; 22]
            } else {
                &[192, 0, 2, 1]
            };
            b.extend([0, 0, *ty as u8, 0, 1, 0, 0, 0, 60, 0, data.len() as u8]);
            b.extend(data)
        }
        b
    }
    #[test]
    fn each_message_of_a_transfer_has_the_whole_limit() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let stream = std::net::TcpStream::connect(address).unwrap();
        let (server, _) = listener.accept().unwrap();
        let worker = std::thread::spawn(move || {
            let mut server = Stream(server);
            for types in [&[1][..], &[1], &[1], &[SOA]] {
                std::thread::sleep(Duration::from_millis(400));
                server.send(&message(types)).unwrap();
            }
        });
        let limit = Some(Duration::from_secs(1));
        let clock = Clock::default();
        clock.start(limit);
        let reply = Reply {
            message: Message::read(&message(&[SOA])),
            server: address.into(),
            elapsed: Duration::ZERO,
            size: 0,
            tcp: true,
            rest: Some((Stream(Timed(stream, clock)), limit)),
        };
        assert!(transfer(reply, None, |_| {}).0);
        worker.join().unwrap();
    }

    #[test]
    fn a_zone_that_stops_early_is_not_whole() {
        let record = |ty, data: &[u8]| Record {
            name: b"\x04zone\0".to_vec(),
            ty,
            class: 1,
            ttl: 60,
            data: data.into(),
        };
        let soa = || record(SOA, &[&[0, 0][..], &[1; 20]].concat());
        // The serial number of each is 0x01010101. After a later one there is
        // no change, and after an earlier one the zone is to follow.
        let since = 0x0101_0101;
        for (records, since, whole) in [
            (vec![soa(), record(1, &[192, 0, 2, 1]), soa()], None, true),
            (vec![soa(), record(1, &[192, 0, 2, 1])], None, false),
            (vec![record(1, &[192, 0, 2, 1])], None, false),
            (vec![soa()], None, false),
            (vec![soa()], Some(since), true),
            (vec![soa()], Some(since + 5), true),
            (vec![soa()], Some(since - 1), false),
            (
                vec![soa(), record(1, &[192, 0, 2, 1])],
                Some(since + 5),
                false,
            ),
        ] {
            let reply = Reply {
                message: Message {
                    sections: [records, Vec::new(), Vec::new()],
                    ..Message::default()
                },
                server: SocketAddr::new(Ipv4Addr::LOCALHOST.into(), 53).into(),
                elapsed: Duration::ZERO,
                size: 0,
                tcp: true,
                rest: None,
            };
            assert_eq!(transfer(reply, since, |_| {}).0, whole);
        }
    }
}
