//! Queries and the replies to them, over UDP and TCP.
use crate::{
    options::{prefix_bytes, Lookup, Session, Stop},
    show::{self, Transfer},
    tsig::Check,
};
use bu_dns::{
    ask::Server,
    now,
    talk::{self, say, Asked, End, Stream},
    text,
    wire::{self, Message, IXFR},
};
use std::{
    hash::{BuildHasher, RandomState},
    io,
    net::{Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket},
    time::{Duration, Instant},
};

pub struct Query {
    pub bytes: Vec<u8>,
    pub cookie: Option<Vec<u8>>,
    mac: Vec<u8>,
}
fn random() -> u64 {
    RandomState::new().hash_one(now().as_nanos())
}
fn put(out: &mut Vec<u8>, code: u16, data: &[u8]) {
    out.extend(code.to_be_bytes());
    out.extend((data.len() as u16).to_be_bytes());
    out.extend(data);
}
impl Query {
    pub fn new(l: &Lookup, s: &Session, name: &[u8], cookie: Option<Vec<u8>>) -> Self {
        let id = l.id.unwrap_or(random() as u16);
        let flags = l.flags
            | l.opcode << 11
            | if l.recurse { 0x100 } else { 0 }
            | if l.ad { 0x20 } else { 0 };
        let asked = !l.header_only;
        let edns = l.has_edns();
        let changes = l.ty == IXFR && asked;
        let mut bytes = Vec::new();
        for word in [id, flags, asked.into(), 0, changes.into(), edns.into()] {
            bytes.extend(word.to_be_bytes());
        }
        if asked {
            bytes.extend(name);
            bytes.extend(l.ty.to_be_bytes());
            bytes.extend(l.class.to_be_bytes());
        }
        if changes {
            bytes.extend(bu_dns::held(l.class, l.serial));
        }
        let mut sent = None;
        if edns {
            let mut options = Vec::new();
            if l.nsid {
                put(&mut options, 3, &[]);
            }
            if let Some((address, prefix)) = l.subnet {
                let family = if address.is_ipv4() { 1 } else { 2 };
                let data = [&[0, family, prefix, 0], &prefix_bytes(address, prefix)[..]].concat();
                put(&mut options, 8, &data);
            }
            if let Some(chosen) = &l.cookie {
                let value = cookie.or_else(|| chosen.clone());
                let value = value.unwrap_or_else(|| random().to_be_bytes().into());
                put(&mut options, 10, &value);
                sent = Some(value);
            }
            if l.expire {
                put(&mut options, 9, &[]);
            }
            if l.keepalive {
                put(&mut options, 11, &[]);
            }
            for (code, data) in &l.options {
                put(&mut options, *code, data);
            }
            if l.padding > 0 {
                // The OPT record has 11 bytes, and the padding option 4.
                let block = usize::from(l.padding);
                let size = bytes.len() + 11 + options.len() + 4;
                put(
                    &mut options,
                    12,
                    &vec![0; size.next_multiple_of(block) - size],
                );
            }
            bytes.extend([0, 0, 41]);
            bytes.extend(l.size.unwrap_or(1232).to_be_bytes());
            bytes.extend([0, l.edns.unwrap_or(0)]);
            let secure = if l.dnssec { 0x8000 } else { 0 } | if l.compact { 0x4000 } else { 0 };
            bytes.extend((l.edns_flags | secure).to_be_bytes());
            bytes.extend((options.len() as u16).to_be_bytes());
            bytes.extend(options);
        }
        let mut mac = Vec::new();
        if let Some(Some(key)) = &s.key {
            mac = key.sign(&mut bytes, l.fuzz.unwrap_or_else(|| now().as_secs()));
        }
        Self {
            bytes,
            cookie: sent,
            mac,
        }
    }
    fn id(&self) -> u16 {
        u16::from_be_bytes([self.bytes[0], self.bytes[1]])
    }
}

/// A reply and how it came. A transfer's has the message that ended it, with
/// the records and bytes of all.
pub struct Reply {
    pub message: Message,
    pub server: Server,
    pub elapsed: Duration,
    pub tcp: bool,
    pub size: usize,
    pub cookie: Option<Vec<u8>>,
    pub verified: bool,
    pub transfer: Option<[usize; 2]>,
}
pub enum Outcome {
    Reply(Box<Reply>),
    /// A reply came, and everything about it is on the screen.
    Told,
    /// No server answered.
    Silent,
}
/// Where an attempt stopped: before anything was sent, or after.
enum Failure {
    Setup(io::Error),
    Talk(io::Error),
    /// The reply is about something else, and all is told.
    Other,
}
impl Session {
    fn datagrams(&self, to: SocketAddr) -> io::Result<UdpSocket> {
        let any = match to {
            SocketAddr::V4(_) => SocketAddr::new(Ipv4Addr::UNSPECIFIED.into(), 0),
            SocketAddr::V6(_) => SocketAddr::new(Ipv6Addr::UNSPECIFIED.into(), 0),
        };
        let socket = UdpSocket::bind(self.source.unwrap_or(any))?;
        socket.connect(to)?;
        Ok(socket)
    }
    fn stream(&self, to: SocketAddr) -> io::Result<Stream> {
        Ok(Stream(bu_inet::connect(to, Some(self.timeout))?))
    }
    fn exchange(
        &self,
        l: &Lookup,
        q: &Query,
        name: &[u8],
        to: SocketAddr,
        tcp: bool,
    ) -> Result<(Vec<u8>, Option<Stream>), Failure> {
        let asked = Asked((!l.header_only).then_some((name, l.ty, l.class)));
        // A reply that cannot be read is told about as it is.
        let fits = |m: &Message| {
            match m.broken {
                Some(fault) if !l.best_effort || !fault.mild => return true,
                Some(_) => say(";; Warning: Message parser reports malformed message packet.\n"),
                None => {}
            }
            asked.answered(m)
        };
        if !tcp {
            let socket = self.datagrams(to).map_err(Failure::Setup)?;
            self.sending(l, q);
            socket.send(&q.bytes).map_err(Failure::Talk)?;
            let bytes = talk::receive(&socket, q.id(), Some(self.timeout), fits);
            return Ok((bytes.map_err(Failure::Talk)?, None));
        }
        let mut s = self.stream(to).map_err(Failure::Setup)?;
        self.sending(l, q);
        s.send(&q.bytes).map_err(Failure::Talk)?;
        let bytes = s.message().map_err(Failure::Talk)?;
        match fits(&Message::read(&bytes)) {
            true => Ok((bytes, Some(s))),
            false => Err(Failure::Other),
        }
    }
    fn sending(&self, l: &Lookup, q: &Query) {
        if !l.query || self.short {
            return;
        }
        self.greet();
        let mut out = show::message(&Message::read(&q.bytes), l, self, true, None, None);
        if l.stats {
            out += &format!(";; QUERY SIZE: {}\n\n", q.bytes.len());
        }
        say(&out);
    }
    /// Ask the servers in turn, each as often as the options allow, and show
    /// what goes wrong on the way.
    pub fn ask(
        &self,
        lookup: &Lookup,
        name: &[u8],
        text: &str,
        servers: &[Server],
    ) -> Result<Outcome, Stop> {
        let mut l = lookup.clone();
        let mut cookie = None;
        let last = servers.len().saturating_sub(1);
        let mut tries = l.tries;
        let none = || {
            if !lookup.quiet {
                say(";; no servers could be reached\n");
            }
        };
        for (at, server) in servers.iter().enumerate() {
            let to = server.at(self.port);
            let mut tcp = l.tcp || l.ty == wire::AXFR;
            if tcp && self.source.is_some() {
                return Err(Stop::new(1, "-b is not supported over TCP"));
            }
            // The tries are for all the servers, and each gets at least one.
            let mut again = true;
            while again {
                tries = tries.saturating_sub(1);
                again = tries > 0;
                let q = Query::new(&l, self, name, cookie.clone());
                let start = Instant::now();
                let (bytes, stream) = match self.exchange(&l, &q, name, to, tcp) {
                    Ok(got) => got,
                    Err(Failure::Setup(e)) => {
                        say(&talk::unreachable(to, tcp, text, &e));
                        if again || at == last {
                            none();
                            if !again {
                                return Ok(Outcome::Silent);
                            }
                        }
                        continue;
                    }
                    Err(Failure::Talk(e)) => {
                        say(&talk::trouble(to, &e));
                        continue;
                    }
                    Err(Failure::Other) => return Ok(Outcome::Told),
                };
                let mut check = match &self.key {
                    Some(Some(key)) => Some(Check::new(key, q.mac.clone())),
                    _ => None,
                };
                let mut reply = Reply {
                    message: Message::read(&bytes),
                    server: server.clone(),
                    elapsed: start.elapsed(),
                    tcp,
                    size: bytes.len(),
                    cookie: q.cookie.clone(),
                    verified: true,
                    transfer: None,
                };
                if let Err(why) = check
                    .as_mut()
                    .map_or(Ok(()), |c| c.reply(&bytes, &reply.message))
                {
                    say(&format!(";; Couldn't verify signature: {why}\n"));
                    reply.verified = false;
                }
                if let Some(fault) = reply.message.broken {
                    if !l.best_effort || !fault.mild {
                        say(&text::packet(&bytes, fault.why));
                        return Ok(Outcome::Told);
                    }
                }
                let m = &reply.message;
                if m.flags & 0x200 != 0 && !l.ignore && !tcp {
                    if self.source.is_some() {
                        return Err(Stop::new(
                            1,
                            "the reply is truncated, and -b is not supported over TCP \
                             (+ignore shows the reply as it is)",
                        ));
                    }
                    if !self.short && l.comments {
                        say(";; Truncated, retrying in TCP mode.\n");
                    }
                    tcp = true;
                    (tries, again) = (tries + 1, true);
                    continue;
                }
                let code = m.rcode();
                // The server's record holds the version that it knows. Only a
                // lower one is worth another query, so this comes to an end.
                let version = m.opt.as_ref().map_or(0, |o| (o.ttl >> 16) as u8);
                if code == 16 && l.negotiate && l.edns.is_some_and(|v| v > version) {
                    if l.show_bad_version {
                        self.reply(&l, &reply);
                    }
                    if !self.short && l.comments {
                        say(&format!(
                            ";; BADVERS, retrying with EDNS version {version}.\n"
                        ));
                    }
                    l.edns = Some(version);
                    (tries, again) = (tries + 1, true);
                    continue;
                }
                let own = q.cookie.as_deref().and_then(|c| server_cookie(m, c));
                if code == 23 && l.bad_cookie && cookie.is_none() && own.is_some() {
                    if l.show_bad_cookie {
                        self.reply(&l, &reply);
                    }
                    if !self.short && l.comments {
                        say(";; BADCOOKIE, retrying.\n");
                    }
                    cookie = own;
                    (tries, again) = (tries + 1, true);
                    continue;
                }
                if code == 2 && !l.fail {
                    let ip = talk::address(to);
                    let next = if at < last {
                        ", trying next server"
                    } else {
                        ""
                    };
                    if !self.short && l.comments {
                        say(&format!(";; Got SERVFAIL reply from {ip}{next}\n"));
                    }
                    if at < last {
                        break;
                    }
                }
                // Over UDP, one message has the changes, or the SOA record that
                // tells the client to ask over TCP (RFC 1995 section 2).
                if let Some(s) = stream.filter(|_| l.transfer()) {
                    s.0.set_read_timeout(Some(self.timeout))
                        .map_err(|e| Stop::new(10, bu_diag::file_error(&e)))?;
                    return Ok(self.transfer(&l, reply, s, check));
                }
                return Ok(Outcome::Reply(reply.into()));
            }
        }
        self.greet();
        none();
        Ok(Outcome::Silent)
    }
    /// Show a zone as it comes, message by message, until its end.
    fn transfer(
        &self,
        l: &Lookup,
        mut reply: Reply,
        mut stream: Stream,
        mut check: Option<Check>,
    ) -> Outcome {
        let start = Instant::now() - reply.elapsed;
        let mut state = End::default();
        let since = (l.ty == IXFR).then_some(l.serial);
        let mut shown = Transfer { first: true };
        let mut totals = [0, 0];
        let mut count = 0;
        loop {
            let m = &reply.message;
            count += 1;
            totals[0] += m.sections[0].len();
            totals[1] += reply.size;
            let whole = state.message(since, &m.sections[0]);
            let fine = m.rcode() == 0 && state.serial.is_some();
            match self.short {
                true => say(&show::short(m, l, self, "", true)),
                false => {
                    self.greet();
                    say(&show::message(
                        m,
                        l,
                        self,
                        false,
                        reply.cookie.as_deref(),
                        Some(&mut shown),
                    ))
                }
            }
            if !fine {
                say("; Transfer failed.\n");
                return Outcome::Told;
            }
            if whole {
                reply.elapsed = start.elapsed();
                reply.size = totals[1];
                reply.transfer = Some([totals[0], count]);
                return Outcome::Reply(reply.into());
            }
            let bytes = match stream.message() {
                Ok(bytes) => bytes,
                Err(e) => {
                    say(&talk::trouble(reply.server.at(self.port), &e));
                    return Outcome::Told;
                }
            };
            reply.message = Message::read(&bytes);
            reply.size = bytes.len();
            if let Some(fault) = reply.message.broken {
                say(&text::packet(&bytes, fault.why));
                return Outcome::Told;
            }
            if let Err(why) = check
                .as_mut()
                .map_or(Ok(()), |c| c.reply(&bytes, &reply.message))
            {
                say(&format!(";; Couldn't verify signature: {why}\n"));
                reply.verified = false;
            }
        }
    }
}
/// The whole cookie from a reply, when it starts with the client's part.
fn server_cookie(m: &Message, sent: &[u8]) -> Option<Vec<u8>> {
    let mut rest = &m.opt.as_ref()?.data[..];
    while let [a, b, c, d, more @ ..] = rest {
        let (data, next) = more.split_at_checked(usize::from(*c) << 8 | usize::from(*d))?;
        if [*a, *b] == [0, 10] {
            return (data.len() >= 16 && sent.get(..8) == data.get(..8)).then(|| data.to_vec());
        }
        rest = next;
    }
    None
}
