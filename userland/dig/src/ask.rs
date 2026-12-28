//! Queries and the replies to them, over UDP and TCP.
use crate::{
    options::{prefix_bytes, Lookup, Session, Stop},
    show::{self, Transfer},
    tsig::Check,
    way::{self, Closed, Line, Papers, Way},
    yaml::{self, Trip},
};
use bu_dns::{
    ask::Server,
    now,
    talk::{self, note, say, Asked, End, Stream},
    text,
    wire::{Message, IXFR},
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
            // Who has a zone needs no other server for it.
            | if l.recurse && !l.transfer() { 0x100 } else { 0 }
            | if l.ad && l.ty != IXFR { 0x20 } else { 0 };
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
    pub address: SocketAddr,
    /// When the query left, since 1970.
    pub asked: Duration,
    pub elapsed: Duration,
    pub way: Way,
    pub size: usize,
    pub cookie: Option<Vec<u8>>,
    pub verified: bool,
    pub transfer: Option<[usize; 2]>,
    /// A part of the zone was shown before, by a try that broke off.
    pub torn: bool,
}
impl Reply {
    /// How a query went to the server, or a reply came.
    pub fn trip(&self) -> Trip {
        Trip {
            way: self.way,
            server: self.address,
            asked: self.asked,
            answered: Some(self.asked + self.elapsed),
            size: self.size,
        }
    }
}
pub enum Outcome {
    Reply(Box<Reply>),
    /// A reply came, and everything about it is on the screen.
    Told,
    /// A part of a zone came, and the rest did not. That is on the screen too.
    Torn,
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
        bu_sys::udp::hear(&socket);
        socket.connect(to)?;
        Ok(socket)
    }
    /// A remark on the way to a server that did not end well.
    fn trouble(&self, text: &str) {
        match self.yaml {
            true => note(text),
            false => say(text),
        }
    }
    fn exchange(
        &self,
        l: &Lookup,
        q: &Query,
        name: &[u8],
        (server, to, way): (&Server, SocketAddr, Way),
        papers: &Papers,
    ) -> Result<(Vec<u8>, Option<Line>), Failure> {
        let asked = Asked((!l.header_only).then_some((name, l.ty, l.class)));
        // A reply that cannot be read is told about as it is.
        let fits = |m: &Message| {
            match m.broken {
                Some(fault) if !l.best_effort || !fault.mild => return true,
                Some(_) => note(";; Warning: Message parser reports malformed message packet.\n"),
                None => {}
            }
            asked.answered(m)
        };
        if way == Way::Udp {
            let socket = self.datagrams(to).map_err(Failure::Setup)?;
            self.sending(l, q, to, way);
            let mut packet = Vec::new();
            if let Some(proxy) = &l.travel.proxy {
                packet = proxy.header(way);
            }
            packet.extend(&q.bytes);
            socket.send(&packet).map_err(Failure::Talk)?;
            let fits = |m: &Message| talk::same_opcode(m, l.opcode) && fits(m);
            let bytes = talk::receive(&socket, q.id(), Some(self.timeout), fits);
            return Ok((bytes.map_err(Failure::Talk)?, None));
        }
        let line = self.open(&l.travel, papers, way, server, to);
        let mut s = line.map_err(|why| match why {
            Closed::Error(e) => Failure::Setup(e),
            Closed::Untrusted(why) => {
                self.refuse(&format!(
                    "TLS peer certificate verification for {} failed: {why}",
                    talk::place(to)
                ));
                Failure::Other
            }
        })?;
        self.sending(l, q, to, way);
        self.clock.start(Some(self.timeout));
        let bytes = match way {
            Way::Http | Way::Https => {
                let bytes = way::exchange(s, &l.travel, way, server, to.port(), &q.bytes);
                // One request has one message, with nothing after it.
                s = Stream(Box::new(io::empty()));
                bytes
            }
            _ => s.send(&q.bytes).and_then(|()| s.message()),
        };
        let mut bytes = bytes.map_err(Failure::Talk)?;
        while talk::replies(q.id(), &bytes) && !talk::same_opcode(&Message::read(&bytes), l.opcode)
        {
            bytes = s.message().map_err(Failure::Talk)?;
        }
        if Message::read(&bytes).id != q.id() {
            return Err(Failure::Other);
        }
        match fits(&Message::read(&bytes)) {
            true => Ok((bytes, Some(s))),
            false => Err(Failure::Other),
        }
    }
    /// Say why dig asks no one.
    fn refuse(&self, why: &str) {
        match self.yaml {
            true => say(&yaml::error(why)),
            false => say(&format!(";; {why}\n")),
        }
    }
    /// Tell that a reply cannot be read.
    fn unread(&self, bytes: &[u8], why: &str) {
        match self.yaml {
            true => self.refuse(&format!("Got bad packet: {why}")),
            false => say(&text::packet(bytes, why)),
        }
    }
    fn sending(&self, l: &Lookup, q: &Query, to: SocketAddr, way: Way) {
        if !l.query || self.short {
            return;
        }
        if self.yaml {
            let trip = Trip {
                way,
                server: to,
                asked: now(),
                answered: None,
                size: q.bytes.len(),
            };
            let m = Message::read(&q.bytes);
            return say(&yaml::message(&m, l, self, &trip, None, None, l.brief));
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
        let mut torn = false;
        Ok(match self.attempt(lookup, name, text, servers, &mut torn)? {
            // However the last try ended, the part of an earlier one is no zone.
            Outcome::Told if torn => Outcome::Torn,
            outcome => outcome,
        })
    }
    /// `ask`. `torn` says whether a part of a zone was shown, by a try that broke off.
    fn attempt(
        &self,
        lookup: &Lookup,
        name: &[u8],
        text: &str,
        servers: &[Server],
        torn: &mut bool,
    ) -> Result<Outcome, Stop> {
        let mut l = lookup.clone();
        let mut cookie = None;
        let last = servers.len().saturating_sub(1);
        let mut tries = l.tries;
        let none = || {
            if !lookup.quiet {
                self.refuse("no servers could be reached");
            }
        };
        // Files matter only to those who ask over TLS.
        let papers = match l.way().secure() {
            true => l.travel.papers(),
            false => Ok(Papers::default()),
        };
        let papers = match papers {
            Ok(papers) => papers,
            Err((what, why)) => {
                self.refuse(what);
                if !why.is_empty() {
                    bu_sys::eprintln!("dig: {why}");
                }
                return Ok(Outcome::Told);
            }
        };
        // After a reply that was cut short, the next servers hear over TCP too.
        let mut way = l.way();
        for (at, server) in servers.iter().enumerate() {
            let to = server.at(self.port.unwrap_or(way.port()));
            // The tries are for all the servers, and each gets at least one.
            let mut again = true;
            while again {
                tries = tries.saturating_sub(1);
                again = tries > 0;
                let q = Query::new(&l, self, name, cookie.clone());
                let start = Instant::now();
                let asked = now();
                let (bytes, stream) = match self.exchange(&l, &q, name, (server, to, way), &papers)
                {
                    Ok(got) => got,
                    Err(Failure::Setup(e)) => {
                        let tcp = way != Way::Udp;
                        self.trouble(&talk::unreachable(to, tcp, text, &e));
                        if again || at == last {
                            none();
                            if !again {
                                return Ok(Outcome::Silent);
                            }
                        }
                        continue;
                    }
                    Err(Failure::Talk(e)) => {
                        self.trouble(&talk::trouble(to, &e));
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
                    address: to,
                    asked,
                    elapsed: start.elapsed(),
                    way,
                    size: bytes.len(),
                    cookie: q.cookie.clone(),
                    verified: true,
                    transfer: None,
                    torn: false,
                };
                let signed = check
                    .as_mut()
                    .map_or(Ok(()), |c| c.reply(&bytes, &reply.message));
                reply.verified = signed.is_ok();
                // It matters for a reply that dig shows or ends with, and not
                // for one that only sends it on to the next question.
                let judge = || {
                    if let Err(why) = &signed {
                        self.refuse(&format!("Couldn't verify signature: {why}"));
                    }
                };
                if let Some(fault) = reply.message.broken {
                    if !l.best_effort || !fault.mild {
                        judge();
                        self.unread(&bytes, fault.why);
                        return Ok(Outcome::Told);
                    }
                }
                let m = &reply.message;
                if m.flags & 0x200 != 0 && !l.ignore && way == Way::Udp {
                    if !self.short && l.comments {
                        note(";; Truncated, retrying in TCP mode.\n");
                    }
                    way = Way::Tcp;
                    (tries, again) = (tries + 1, true);
                    continue;
                }
                let code = m.rcode();
                // The server's record holds the version that it knows. Only a
                // lower one is worth another query, so this comes to an end.
                let version = m.opt.as_ref().map_or(0, |o| (o.ttl >> 16) as u8);
                if code == 16 && l.negotiate && l.edns.is_some_and(|v| v > version) {
                    if l.show_bad_version {
                        judge();
                        self.reply(&l, &reply);
                    }
                    if !self.short && l.comments {
                        note(&format!(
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
                        judge();
                        self.reply(&l, &reply);
                    }
                    if !self.short && l.comments {
                        note(";; BADCOOKIE, retrying.\n");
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
                        note(&format!(";; Got SERVFAIL reply from {ip}{next}\n"));
                    }
                    if at < last {
                        break;
                    }
                }
                judge();
                // Over UDP, one message has the changes, or the SOA record that
                // tells the client to ask over TCP (RFC 1995 section 2).
                if let Some(s) = stream.filter(|_| l.transfer()) {
                    match self.transfer(&l, reply, s, check, *torn) {
                        Some(outcome) => return Ok(outcome),
                        None => *torn = true,
                    }
                    continue;
                }
                return Ok(Outcome::Reply(reply.into()));
            }
        }
        self.introduce();
        none();
        Ok(Outcome::Silent)
    }
    /// Show a zone as it comes, message by message, until its end. There is no outcome if the
    /// connection ends before that, which is told. `torn` says that this happened to an
    /// earlier try.
    fn transfer(
        &self,
        l: &Lookup,
        mut reply: Reply,
        mut stream: Line,
        mut check: Option<Check>,
        torn: bool,
    ) -> Option<Outcome> {
        let start = Instant::now() - reply.elapsed;
        let brief = l.brief || self.short;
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
            if self.yaml {
                let (trip, sent) = (reply.trip(), reply.cookie.as_deref());
                say(&yaml::message(
                    m,
                    l,
                    self,
                    &trip,
                    sent,
                    Some(&mut shown),
                    brief,
                ));
            }
            match self.short {
                true => say(&show::short(m, l, self, "", true)),
                false if self.yaml => {}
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
                return Some(if count > 1 { Outcome::Torn } else { Outcome::Told });
            }
            if whole {
                reply.elapsed = start.elapsed();
                reply.size = totals[1];
                reply.transfer = Some([totals[0], count]);
                reply.torn = torn;
                return Some(Outcome::Reply(reply.into()));
            }
            self.clock.start(Some(self.timeout));
            let bytes = match stream.message() {
                Ok(bytes) => bytes,
                Err(e) => {
                    self.trouble(&talk::trouble(reply.address, &e));
                    return None;
                }
            };
            reply.message = Message::read(&bytes);
            reply.elapsed = start.elapsed();
            reply.size = bytes.len();
            if let Some(fault) = reply.message.broken {
                self.unread(&bytes, fault.why);
                return Some(Outcome::Torn);
            }
            if let Err(why) = check
                .as_mut()
                .map_or(Ok(()), |c| c.reply(&bytes, &reply.message))
            {
                self.refuse(&format!("Couldn't verify signature: {why}"));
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
