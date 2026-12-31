//! The server that gets a client, and what goes to and fro.
use super::{silent, wrong, Pipe, Session, Stage, Turn, DAY, LATE};
use crate::{
    conf::*,
    conn::{allowance, done, is_early, Shared},
    door::Closed,
    listen::Address,
    log::cause,
    outward::trouble,
    proxy::{Target, Url},
    relay::{self, not_connected, Attempt, HANDSHAKE},
    resolver::{Resolver, Waiter},
    serve::Exchange,
    units,
    upstream::{Choice, Group, Net, Peer, Socket, Start},
};
use bu_sys::events::Interest;
use std::{
    net::SocketAddr,
    rc::Rc,
    time::{Duration, Instant},
};

const CONNECTS: &str = " while connecting to upstream";
const PROXIES: &str = " while proxying connection";
/// How much goes through before other clients have their turn, and how much of it at once.
const TURN: usize = 2 << 20;
const PART: usize = 1 << 16;
/// How many datagrams do.
const PACKETS: usize = 256;

pub struct Toward {
    target: Target,
    lookup: Option<Waiter>,
    /// When the lookup, or the connection, has to be there.
    until: Option<Instant>,
    choice: Choice,
    number: Option<usize>,
    socket: Option<Socket>,
    tries: usize,
    /// When the first attempt began, when this one did, and when it had a connection.
    first: Instant,
    began: Instant,
    since: Instant,
    /// The most bytes for each second to the client, and from it. Zero is any number.
    rates: [u64; 2],
    /// Whether each side heard that nothing more comes from the other one.
    has_told: [bool; 2],
    /// Whether the client ended first.
    is_client: Option<bool>,
    has_failed: bool,
    /// Whether it takes nothing more, while the client can still get what it said.
    is_deaf: bool,
    /// Whether nobody would see the client leave.
    is_blind: bool,
}
/// The group that addresses alone make.
pub fn group(url: &Url, all: Vec<Address>) -> Rc<Group> {
    Rc::new(Group::of(url, all.into_iter().map(Peer::new).collect()))
}

impl Toward {
    pub(super) fn new(
        group: Rc<Group>,
        host: Vec<u8>,
        is_safe: bool,
        unknown: Option<(Rc<Resolver>, Url)>,
        now: Instant,
    ) -> Self {
        Self {
            target: Target {
                group,
                uri: Vec::new(),
                host,
                is_safe,
                protocol: Protocol::Http,
                unknown,
            },
            lookup: None,
            until: None,
            choice: Choice::default(),
            number: None,
            socket: None,
            tries: 0,
            first: now,
            began: now,
            since: now,
            rates: [0; 2],
            has_told: [false; 2],
            is_client: None,
            has_failed: false,
            is_deaf: false,
            is_blind: false,
        }
    }
    /// Give the server up.
    pub(super) fn leave(&mut self, x: &mut Exchange) {
        self.socket = None;
        self.end_attempt(x, PROXIES);
    }
    fn end_attempt(&mut self, x: &mut Exchange, doing: &str) {
        if let Some(number) = self.number.take() {
            if self.target.group.leave(number, self.has_failed) {
                let text = "upstream server temporarily disabled".to_owned() + doing;
                x.log(Level::Warn, &text);
            }
            let time = self.began.elapsed();
            note(x, |own| own.ended = Some(time));
        }
        self.has_failed = false;
    }
}
fn note(x: &mut Exchange, act: impl FnOnce(&mut Attempt)) {
    if let Some(own) = x.attempts.last_mut() {
        act(own);
    }
}
/// Why an attempt fails.
type Failure = (Level, String);

/// The header of the PROXY protocol for a client, in its first version.
pub(super) fn origin(x: &Exchange) -> Vec<u8> {
    let peer = match x.real {
        Some((address, port)) => Some(SocketAddr::new(address, port.unwrap_or(0))),
        None => x.link.peer.get(),
    };
    let own = match x.link.address {
        Address::Net(address) => Some(x.link.local.unwrap_or(address)),
        Address::Local(_) => None,
    };
    let Some((peer, own)) = peer.zip(own) else {
        return b"PROXY UNKNOWN\r\n".into();
    };
    let [from, to] = [peer, own].map(|address| address.ip().to_canonical());
    let kind = match (from.is_ipv4(), to.is_ipv4()) {
        (true, true) => "TCP4",
        (false, false) => "TCP6",
        _ => return b"PROXY UNKNOWN\r\n".into(),
    };
    format!(
        "PROXY {kind} {from} {to} {} {}\r\n",
        peer.port(),
        own.port()
    )
    .into()
}

impl Session {
    pub(super) fn resolve(
        &mut self,
        is_readable: &mut bool,
        shared: &mut Shared,
    ) -> Result<Turn, Closed> {
        let owner = self.door.link.token.get();
        let Some(to) = &mut self.to else {
            return Ok(Turn::Over);
        };
        let ways = (
            &mut to.lookup,
            &mut to.until,
            self.settings.resolver_timeout,
        );
        let is_known = relay::resolve(&mut to.target, ways, &shared.net, owner);
        if !is_known.map_err(|text| wrong(500, text))? {
            let attended = self.attend(true, is_readable, shared);
            let (interest, is_blind) = attended.inspect_err(|_| self.say_end(true))?;
            if let Some(to) = &mut self.to {
                let now = Instant::now();
                if is_blind && !std::mem::replace(&mut to.is_blind, true) {
                    to.until = Some(to.until.map_or(now + LATE, |until| until.min(now + LATE)));
                }
                if self.is_gone {
                    to.is_client = Some(true);
                }
                // Without a limit, only the name server says when it is over.
                self.deadline = to.until.unwrap_or(now + DAY);
            }
            return Ok(Turn::Wait(interest));
        }
        let now = Instant::now();
        (to.first, to.began) = (now, now);
        to.choice.key = self.x.choice_key(&to.target.group.way);
        to.number = to.target.group.pick(&mut to.choice);
        if to.number.is_none() {
            let name = to.target.group.name.clone();
            self.x.attempts.push(Attempt {
                address: String::from_utf8_lossy(&name).into(),
                is_first: true,
                ended: Some(Duration::ZERO),
                ..Attempt::default()
            });
            self.x.toward = name;
            return Err(wrong(502, "no live upstreams".to_owned() + CONNECTS));
        }
        self.connect(shared)?;
        Ok(Turn::On)
    }
    /// Begin a connection to the server that was chosen, or to the next one that takes one.
    fn connect(&mut self, shared: &mut Shared) -> Result<(), Closed> {
        while let Err(failure) = self.try_server(&shared.net)? {
            self.turn_to_next(&failure, CONNECTS)?;
        }
        Ok(())
    }
    fn try_server(&mut self, net: &Rc<Net>) -> Result<Result<(), Failure>, Closed> {
        let is_datagram = self.is_datagram();
        let owner = self.door.link.token.get();
        let Some((to, number)) = self.to.as_mut().and_then(|to| {
            let number = to.number?;
            Some((to, number))
        }) else {
            return Err(silent(502));
        };
        let group = Rc::clone(&to.target.group);
        let address = &group.peers[number].address;
        if to.tries > 0 {
            to.began = Instant::now();
        }
        to.tries += 1;
        let shown = address.to_string();
        self.x.toward = shown.clone().into_bytes();
        self.x.attempts.push(Attempt {
            address: shown,
            is_first: to.tries == 1,
            ..Attempt::default()
        });
        self.stage = Stage::Connect;
        let onward = &self.settings.proxy;
        let until = to.began + onward.connect_timeout;
        (to.until, self.deadline) = (Some(until), until);
        let ways = self.x.ways(onward, &to.target);
        let mut ways = ways.map_err(|text| wrong(500, text + CONNECTS))?;
        ways.is_datagram = is_datagram;
        let mut start = Start::default();
        if let Some(safety) = &ways.safety {
            // No other server gets the client without the certificate.
            let own = safety.identity();
            start.identity = own.map_err(|text| wrong(500, text + CONNECTS))?;
            start.slot = group.slot(number, safety, start.identity.as_deref());
        }
        Ok(match Socket::open(net, address, &ways, start, owner) {
            Ok(mut socket) => {
                if !is_datagram {
                    socket.expect();
                    let _ = socket.watch(Interest::Write);
                }
                to.socket = Some(socket);
                Ok(())
            }
            Err(error) => Err(not_connected(address, &error)),
        })
    }
    /// Say why a server does not have the client, and choose the next one.
    fn turn_to_next(&mut self, failure: &Failure, doing: &str) -> Result<(), Closed> {
        self.x.log(failure.0, &failure.1);
        let onward = &self.settings.proxy;
        let Some(to) = &mut self.to else {
            return Err(silent(502));
        };
        let may_go_on = self.settings.stream.next_upstream
            && (onward.next_upstream_tries == 0 || to.tries < onward.next_upstream_tries)
            && (onward.next_upstream_timeout.is_zero()
                || to.first.elapsed() < onward.next_upstream_timeout);
        (to.socket, to.has_failed) = (None, true);
        to.end_attempt(&mut self.x, doing);
        if may_go_on {
            to.number = to.target.group.pick(&mut to.choice);
        }
        to.number.map(|_| ()).ok_or(silent(502))
    }
    /// Go on once the connection is there.
    pub(super) fn connected(&mut self, shared: &mut Shared) -> Result<Turn, Closed> {
        let Some((to, socket)) = self.to.as_mut().and_then(|to| {
            let socket = to.socket.take()?;
            Some((to, socket))
        }) else {
            return Ok(Turn::Over);
        };
        let state = socket.is_connected();
        let is_safe = socket.is_safe();
        if matches!(state, Ok(true)) && self.settings.stream.says_who {
            let header = origin(&self.x);
            match self.queue.front_mut() {
                Some(first) => drop(first.splice(..0, header)),
                None => {
                    socket.put_ahead(&header);
                    note(&mut self.x, |own| own.sent += header.len() as u64);
                }
            }
        }
        to.socket = Some(socket);
        match state {
            Ok(false) => return Ok(Turn::Wait(Interest::Nothing)),
            Ok(true) if is_safe => {
                self.deadline = Instant::now() + self.settings.proxy.connect_timeout;
                to.until = Some(self.deadline);
                self.stage = Stage::Greet;
            }
            Ok(true) => self.begin_relay(),
            Err(error) => {
                let number = to.number.unwrap_or(0);
                let address = to.target.group.peers[number].address.clone();
                self.turn_to_next(&not_connected(&address, &error), CONNECTS)?;
                self.connect(shared)?;
            }
        }
        Ok(Turn::On)
    }
    pub(super) fn greet_server(&mut self, shared: &mut Shared) -> Result<Turn, Closed> {
        let Some(socket) = self.to.as_mut().and_then(|to| to.socket.as_mut()) else {
            return Ok(Turn::Over);
        };
        match socket.greet() {
            Ok(true) => self.begin_relay(),
            Ok(false) => {
                let is_flushed = socket.flush().unwrap_or(true);
                let _ = socket.watch(match is_flushed {
                    true => Interest::Read,
                    false => Interest::Both,
                });
                return Ok(Turn::Wait(Interest::Nothing));
            }
            Err(text) => {
                let failure = (Level::Error, text + HANDSHAKE);
                self.turn_to_next(&failure, HANDSHAKE)?;
                self.connect(shared)?;
            }
        }
        Ok(Turn::On)
    }
    /// The time for a connection to a server can be over.
    pub(super) fn is_late(&mut self, shared: &mut Shared) -> Result<(), Closed> {
        let until = self.to.as_ref().and_then(|to| to.until);
        if until.is_some_and(|until| until <= Instant::now()) {
            let doing = match self.stage {
                Stage::Greet => HANDSHAKE,
                _ => CONNECTS,
            };
            let failure = (Level::Error, relay::timed_out() + doing);
            self.turn_to_next(&failure, doing)?;
            self.connect(shared)?;
        }
        Ok(())
    }

    fn begin_relay(&mut self) {
        let own = &self.settings.stream;
        let rates = [&own.download_rate, &own.upload_rate];
        let rates = rates.map(|value| units::size(&self.x.expand(value)).unwrap_or(0));
        let now = Instant::now();
        self.door.hurry();
        self.patience = self.settings.stream.timeout;
        self.stuck = now + self.patience;
        (self.deadline, self.stage) = (self.stuck, Stage::Relay);
        let Some(to) = &mut self.to else {
            return;
        };
        (to.rates, to.since) = (rates, now);
        let time = to.began.elapsed();
        note(&mut self.x, |own| own.connected = Some(time));
        if let Some(socket) = &to.socket {
            let kind = if self.queue.is_empty() { "" } else { "udp " };
            let own = socket.local().map(|own| own.to_string());
            let own = own.unwrap_or_else(|| "unix:".into());
            let toward = String::from_utf8_lossy(&self.x.toward).into_owned();
            self.say(&format!("{kind}proxy {own} connected to {toward}"));
        }
    }
    /// Pass on what a client of a mail server and the server that has it say from now on.
    pub(super) fn relay_mail(&mut self, socket: Socket) {
        let now = Instant::now();
        let group = Rc::new(Group::new(b"", None, Vec::new()));
        let mut to = Toward::new(group, Vec::new(), false, None, now);
        to.socket = Some(socket);
        self.to = Some(Box::new(to));
        self.x.attempts.push(Attempt {
            address: String::from_utf8_lossy(&self.x.toward).into(),
            is_first: true,
            ..Attempt::default()
        });
        self.patience = self.settings.mail.proxy_timeout;
        self.stuck = now + self.patience;
        (self.deadline, self.stage) = (self.stuck, Stage::Relay);
    }
    pub(super) fn say_end(&self, is_client: bool) {
        if self.is_mail() {
            return self.x.log(Level::Info, "proxied session done");
        }
        let who = if is_client { "client" } else { "upstream" };
        self.say(&format!("{who} disconnected{}", self.x.moved()));
    }
    /// Why it ends when nothing moved for too long.
    pub(super) fn stand_still(&mut self) -> Closed {
        let time = relay::timed_out();
        let time = time.trim_start_matches("upstream ");
        if self.is_mail() {
            return Closed {
                text: format!("client {time} while proxying"),
                ..silent(200)
            };
        }
        if !self.is_datagram() {
            return Closed {
                text: format!("connection {time}{PROXIES}"),
                ..silent(200)
            };
        }
        if self.settings.stream.responses.is_some() {
            if let Some(to) = &mut self.to {
                to.has_failed = true;
            }
            return wrong(502, format!("upstream {time}{PROXIES}"));
        }
        self.say(&format!("udp timed out{}", self.counts()));
        silent(200)
    }
    fn counts(&self) -> String {
        let [from, to] = self.packets;
        format!(", packets from/to client:{from}/{to}{}", self.x.moved())
    }

    /// Pass on what the two say. They end together, unless each may go on without the other.
    pub(super) fn relay(&mut self, is_readable: bool, shared: &mut Shared) -> Result<Turn, Closed> {
        let Some(mut to) = self.to.take() else {
            return Ok(Turn::Over);
        };
        let Some(mut socket) = to.socket.take() else {
            return Ok(Turn::Over);
        };
        let result = self.pass_on(&mut to, &mut socket, is_readable, shared);
        to.socket = Some(socket);
        self.to = Some(to);
        let is_client = match result {
            Ok(Ok(interest)) => return Ok(Turn::Wait(interest)),
            Ok(Err(is_client)) => is_client,
            Err((is_client, text)) => {
                let level = if is_client { Level::Info } else { Level::Error };
                self.x.log(level, &text);
                is_client
            }
        };
        self.say_end(is_client);
        self.is_gone |= is_client;
        Ok(self.part(200))
    }
    /// One turn of it. The answer is what the client is watched for, or which side ended it. The
    /// error says that too, with a text for the log.
    fn pass_on(
        &mut self,
        to: &mut Toward,
        socket: &mut Socket,
        mut is_readable: bool,
        shared: &mut Shared,
    ) -> Result<Result<Interest, bool>, (bool, String)> {
        let why = |is_client: bool, is_read: bool, error: &std::io::Error| {
            let (call, doing) = match is_read {
                true => ("recv()", "reading from"),
                false => ("send()", "sending to"),
            };
            let who = if is_client { "client" } else { "upstream" };
            let error = trouble(error);
            format!("{call} failed ({error}) while proxying and {doing} {who}")
        };
        let fail = |is_read: bool, error: &std::io::Error| Err((true, why(true, is_read, error)));
        let stream = &mut self.door.stream;
        let has_tls = stream.has_tls();
        let [down, up] = to.rates;
        // How much may come from a side now, or when more may.
        let room = |rate: u64, moved: u64, pause: &mut Option<Duration>| {
            if rate == 0 {
                return PART;
            }
            allowance(rate, 0, moved, to.since.elapsed()).unwrap_or_else(|time| {
                *pause = Some(pause.map_or(time, |own| own.min(time)));
                0
            })
        };
        let mut has_moved = false;
        let (mut pause, mut reads_client, mut reads_server);
        let mut is_flushed;
        let mut left = TURN;
        if self.back.bytes.capacity() == 0 && socket.has_input() {
            self.back.bytes = shared.net.buffer();
        }
        loop {
            let mut moved = 0;
            (pause, reads_client, reads_server) = (None, true, true);
            // The answers first, whose client may wait for them.
            if !self.back.is_empty() {
                match done(stream.write(self.back.rest())) {
                    Ok(count) => {
                        self.back.skip(count);
                        self.x.sent += count as u64;
                        moved += count;
                    }
                    Err(error) => return fail(false, &error),
                }
            }
            let received = self.x.attempts.last().map_or(0, |own| own.received);
            if self.back.is_empty() && !self.has_ended && socket.has_input() {
                let most = room(down, received, &mut pause).min(PART);
                reads_server = most > 0;
                let result = match most {
                    0 => Err(std::io::ErrorKind::WouldBlock.into()),
                    most => socket.read(&mut self.back.bytes, most),
                };
                match result {
                    Ok(0) => {
                        self.has_ended = true;
                        to.is_client.get_or_insert(false);
                    }
                    Ok(count) => {
                        let time = to.began.elapsed();
                        note(&mut self.x, |own| {
                            own.received += count as u64;
                            own.answered.get_or_insert(time);
                        });
                        moved += count;
                    }
                    Err(error) if is_early(&error) => (),
                    // What it said before that is still on its way to the client.
                    Err(error) => {
                        if !to.is_deaf {
                            self.x.log(Level::Error, &why(false, true, &error));
                        }
                        (self.has_ended, to.is_deaf) = (true, true);
                        to.is_client.get_or_insert(false);
                    }
                }
            }
            let mut broken = None;
            let input = &mut self.door.input;
            if to.is_deaf {
                input.clear();
            }
            if !input.is_empty() {
                match done(socket.write(input)) {
                    Ok(count) => {
                        input.drain(..count);
                        note(&mut self.x, |own| own.sent += count as u64);
                        moved += count;
                    }
                    // It said all, and takes nothing more. The client still gets the rest.
                    Err(_) if self.has_ended => input.clear(),
                    Err(error) => broken = Some(error),
                }
            }
            let may_read = !self.is_gone && !to.is_deaf && broken.is_none();
            if input.is_empty() && may_read && (is_readable || stream.has_news()) {
                // All that TLS has in a part of the room has to fit there.
                let most = match (room(up, self.x.length, &mut pause), has_tls) {
                    (1.., true) => shared.room.len(),
                    (most, _) => most.min(shared.room.len()),
                };
                reads_client = most > 0;
                let result = match most {
                    0 => Err(std::io::ErrorKind::WouldBlock.into()),
                    most => stream.read(&mut shared.room[..most]),
                };
                match result {
                    Ok(0) => {
                        self.is_gone = true;
                        to.is_client.get_or_insert(true);
                    }
                    Ok(count) => {
                        self.x.length += count as u64;
                        moved += count;
                        // Only what the server has no room for waits here.
                        let sent = match done(socket.write(&shared.room[..count])) {
                            Ok(sent) => sent,
                            Err(_) if self.has_ended => count,
                            Err(error) => {
                                broken = Some(error);
                                count
                            }
                        };
                        note(&mut self.x, |own| own.sent += sent as u64);
                        input.extend(&shared.room[sent..count]);
                    }
                    Err(error) if is_early(&error) => is_readable = false,
                    Err(error) => return fail(true, &error),
                }
            }
            is_flushed = match socket.flush() {
                Ok(is_flushed) => is_flushed,
                Err(_) if self.has_ended || to.is_deaf => true,
                Err(error) => {
                    broken.get_or_insert(error);
                    true
                }
            };
            if let Some(error) = broken.filter(|_| !to.is_deaf) {
                // It takes nothing more, but may have said something before that.
                self.x.log(Level::Error, &why(false, false, &error));
                self.door.input.clear();
                to.is_deaf = true;
                to.is_client.get_or_insert(false);
                // The system can have that already.
                moved += 1;
            }
            has_moved |= moved > 0;
            left = left.saturating_sub(moved);
            if moved == 0 || left == 0 {
                break;
            }
        }
        let is_out = stream.flush().unwrap_or(true) && self.back.is_empty();
        let may_part = self.settings.stream.half_close;
        if self.has_ended && !may_part {
            // Nobody waits for what the client says now, and the client still gets the rest.
            self.door.input = Vec::new();
            is_flushed = true;
        }
        let is_in = self.door.input.is_empty() && is_flushed;
        let [client_heard, server_heard] = [self.has_ended && is_out, self.is_gone && is_in];
        if to.is_deaf && client_heard {
            return Ok(Err(false));
        }
        if may_part {
            if client_heard && !to.has_told[0] {
                to.has_told[0] = true;
                to.is_client = Some(false);
                stream.end_answer();
            }
            if server_heard && !to.has_told[1] {
                to.has_told[1] = true;
                to.is_client = Some(true);
                socket.end();
            }
            if to.has_told == [true; 2] {
                return Ok(Err(to.is_client == Some(true)));
            }
        } else if (client_heard || server_heard)
            && (client_heard || !self.has_ended)
            && (server_heard || !self.is_gone)
        {
            return Ok(Err(to.is_client == Some(true)));
        }
        let now = Instant::now();
        if has_moved {
            self.stuck = now + self.patience;
        }
        self.deadline = pause.map_or(self.stuck, |pause| self.stuck.min(now + pause));
        if self.back.is_empty() && self.back.bytes.capacity() > 0 {
            shared.net.give_back(std::mem::take(&mut self.back.bytes));
        }
        // What TLS has here of the server, when the turn ends, is no news later.
        let is_unread = left == 0 && reads_server && socket.has_input();
        let _ = socket.watch(interest(
            !self.has_ended && self.back.is_empty() && reads_server,
            !is_in,
        ));
        Ok(Ok(interest(
            !self.is_gone && !to.is_deaf && self.door.input.is_empty() && reads_client,
            !is_out || is_unread,
        )))
    }

    /// Pass on datagrams, each as it came.
    pub(super) fn relay_datagrams(&mut self, shared: &mut Shared) -> Result<Turn, Closed> {
        let Some(mut to) = self.to.take() else {
            return Ok(Turn::Over);
        };
        let Some(mut socket) = to.socket.take() else {
            return Ok(Turn::Over);
        };
        let mut pause = None;
        let mut has_moved = false;
        for _ in 0..PACKETS {
            let mut is_idle = true;
            if let Some(first) = self.queue.front() {
                let result = socket.write(first);
                if !matches!(&result, Err(error) if is_early(error)) {
                    self.waiting = self.waiting.saturating_sub(first.len());
                    self.queue.pop_front();
                    is_idle = false;
                }
                match result {
                    Ok(count) => note(&mut self.x, |own| own.sent += count as u64),
                    Err(error) if is_early(&error) => (),
                    Err(error) => self.lose(&mut to, "send()", "sending to", &error),
                }
            }
            let received = self.x.attempts.last().map_or(0, |own| own.received);
            let rate = to.rates[0];
            let is_early_now = match rate {
                0 => Ok(1),
                rate => allowance(rate, 0, received, to.since.elapsed()),
            };
            if let Err(time) = is_early_now {
                pause = Some(time);
            } else if socket.has_input() {
                let mut answer = std::mem::take(&mut self.back).bytes;
                answer.clear();
                match socket.read(&mut answer, PART) {
                    Ok(count) => {
                        let time = to.began.elapsed();
                        note(&mut self.x, |own| {
                            own.received += count as u64;
                            own.answered.get_or_insert(time);
                        });
                        self.packets[1] += 1;
                        // One that finds no room is lost.
                        if self.door.stream.write(&answer).is_ok() {
                            self.x.sent += count as u64;
                        }
                        is_idle = false;
                    }
                    Err(error) if is_early(&error) => (),
                    Err(error) => {
                        self.lose(&mut to, "recv()", "reading from", &error);
                        is_idle = false;
                    }
                }
                self.back = Pipe {
                    bytes: answer,
                    gone: 0,
                };
            }
            self.back.skip(self.back.bytes.len());
            has_moved |= !is_idle;
            if is_idle {
                break;
            }
        }
        shared.net.give_back(std::mem::take(&mut self.back.bytes));
        let now = Instant::now();
        if has_moved {
            self.stuck = now + self.patience;
        }
        self.deadline = pause.map_or(self.stuck, |pause| self.stuck.min(now + pause));
        let _ = socket.watch(interest(pause.is_none(), !self.queue.is_empty()));
        to.socket = Some(socket);
        self.to = Some(to);
        let wanted = self.settings.stream.responses;
        let wanted = wanted.map(|each| each as u64 * self.packets[0]);
        if self.queue.is_empty() && wanted.is_some_and(|all| self.packets[1] >= all) {
            self.say(&format!("udp done{}", self.counts()));
            self.finish(200);
            return Ok(Turn::Over);
        }
        Ok(Turn::Wait(Interest::Nothing))
    }
    fn lose(&mut self, to: &mut Toward, call: &str, doing: &str, error: &std::io::Error) {
        let error = cause(error);
        let text = format!("{call} failed ({error}) while proxying and {doing} upstream");
        self.x.log(Level::Error, &text);
        to.has_failed = true;
    }
}

fn interest(reads: bool, writes: bool) -> Interest {
    match (reads, writes) {
        (true, true) => Interest::Both,
        (true, false) => Interest::Read,
        (false, true) => Interest::Write,
        (false, false) => Interest::Nothing,
    }
}
