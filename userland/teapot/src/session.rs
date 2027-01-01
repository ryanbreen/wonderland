//! One client of a stream block or of a mail block: who may come in, what it is told or which
//! server gets it, and what the two say to each other.
mod mail;
mod toward;

use crate::{
    access::verdict,
    callers::Refusal,
    channel::Channel,
    conf::*,
    conn::{done, is_early, timed_out, write_logs, Shared},
    door::{Client, Closed, Door, GREETS},
    hello::{self, Hello},
    listen::Address,
    log::{cause, report, shown, Clock},
    proxy::{To, Url},
    request::Request,
    serve::{Exchange, Link},
    tally::Doing,
    tls::Choice,
    value::Hint,
};
use bu_sys::events::Interest;
use mail::Mail;
use std::{
    collections::VecDeque,
    rc::Rc,
    time::{Duration, Instant},
};
use toward::Toward;

/// What the log says of a client that is on its way in.
pub const BEGINS: &str = " while initializing session";
/// How long a client has to take the end of an answer that it did not wait for.
const LINGER: Duration = Duration::from_secs(5);
/// How often one turn reads what nobody wants.
const READS: usize = 32;
/// The end of a wait that has none.
const DAY: Duration = Duration::from_secs(24 * 3600);
/// How much a client can say while a name has no address yet, and how long one waits for the
/// address that nobody could see leave, or whose words still have to go to the server.
const AHEAD: usize = 1 << 16;
const LATE: Duration = Duration::from_secs(30);
/// How much of what datagrams bring may wait for a server.
const WAITING: usize = 1 << 20;

/// What the variables and the log have of a client besides what a request has.
#[derive(Default)]
pub struct Talk {
    pub is_datagram: bool,
    /// Whether a server is to get what the client says.
    pub is_proxying: bool,
    pub hello: Hello,
    pub is_mail: bool,
    /// Whether a client of a mail server began TLS itself.
    pub is_upgraded: bool,
    /// Who it says that it is.
    pub login: Option<Vec<u8>>,
}
impl Talk {
    pub fn kind(&self) -> &'static str {
        match self.is_datagram {
            true => "udp ",
            false => "",
        }
    }
}
impl Hello {
    /// A message without a name or protocols has empty ones.
    pub fn value(&self, hint: Hint) -> Option<Vec<u8>> {
        let version = self.version?;
        Some(match hint {
            Hint::Version => version.into(),
            Hint::Name => self.name.clone().unwrap_or_default(),
            Hint::Protocols => self.protocols.clone().unwrap_or_default(),
        })
    }
}
#[test]
fn a_first_message_without_a_name() {
    let mut hello = Hello::default();
    assert_eq!(hello.value(Hint::Name), None);
    hello.version = Some("TLSv1.3");
    assert_eq!(hello.value(Hint::Name), Some(Vec::new()));
}
impl Exchange {
    /// How much went each way, for the log.
    pub fn moved(&self) -> String {
        let own = self.attempts.last();
        let (received, sent) = own.map_or((0, 0), |own| (own.received, own.sent));
        format!(
            ", bytes from/to client:{}/{}, bytes from/to upstream:{received}/{sent}",
            self.length, self.sent
        )
    }
    /// What the log says of a client of a mail server.
    pub fn mail_tail(&self, talk: &Talk) -> String {
        let way = if talk.is_upgraded {
            " using starttls"
        } else {
            ""
        };
        let (client, server) = (self.client(), &self.link.address);
        let mut line = format!(", client: {client}{way}, server: {server}");
        if let Some(login) = &talk.login {
            line += &format!(", login: \"{}\"", shown(login));
        }
        if !self.toward.is_empty() {
            line += &format!(", upstream: {}", shown(&self.toward));
        }
        line
    }
}

/// Bytes on their way out, and how many of them are gone.
#[derive(Default)]
struct Pipe {
    bytes: Vec<u8>,
    gone: usize,
}
impl Pipe {
    fn rest(&self) -> &[u8] {
        &self.bytes[self.gone..]
    }
    fn is_empty(&self) -> bool {
        self.gone == self.bytes.len()
    }
    fn skip(&mut self, count: usize) {
        self.gone += count;
        if self.is_empty() {
            self.bytes.clear();
            self.gone = 0;
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Stage {
    /// Ahead of the end of the header that says whose connection it is.
    Origin,
    /// In the handshake of TLS.
    Greeting,
    /// Ahead of the end of the first message of TLS that somebody else gets.
    Preread,
    /// A client of a mail server that nobody has yet.
    Mail,
    /// Ahead of what the server does with it.
    Content,
    /// The name of the server that gets it has to have an address.
    Resolve,
    Connect,
    /// The connection is there, and TLS begins.
    Greet,
    Relay,
    /// The client gets a text.
    Answer,
    /// All is said, and the client may still be sending.
    Linger,
    Over,
}
/// How far one step came.
enum Turn {
    On,
    Wait(Interest),
    Over,
}

pub struct Session {
    door: Door,
    x: Box<Exchange>,
    settings: Rc<Settings>,
    stage: Stage,
    deadline: Instant,
    /// How long nothing may move between the two, and when something has to have moved.
    patience: Duration,
    stuck: Instant,
    /// Whether the logs have it.
    is_done: bool,
    /// Whether nothing more comes from the client, or from the server.
    is_gone: bool,
    has_ended: bool,
    /// What goes to the client.
    back: Pipe,
    /// The datagrams of the client, their size, how many there were, and how many came back.
    queue: VecDeque<Vec<u8>>,
    waiting: usize,
    packets: [u64; 2],
    to: Option<Box<Toward>>,
    mail: Option<Box<Mail>>,
    heir: Option<usize>,
}

fn silent(status: u16) -> Closed {
    Closed {
        status,
        level: Level::Info,
        text: String::new(),
    }
}
fn wrong(status: u16, text: impl Into<String>) -> Closed {
    Closed {
        status,
        level: Level::Error,
        text: text.into(),
    }
}

impl Session {
    pub fn new(door: Door, is_datagram: bool, clock: &Rc<Clock>) -> Self {
        let config = Rc::clone(&door.config);
        let server = door.site().default_server();
        let link = Rc::clone(&door.link);
        let request = Rc::new(Request::default());
        let is_mail = door.site().world == World::Mail;
        let mut x = Box::new(Exchange::new(
            Rc::clone(&config),
            Rc::clone(clock),
            link,
            request,
            server,
        ));
        x.talk = Some(Box::new(Talk {
            is_datagram,
            is_mail,
            ..Talk::default()
        }));
        let settings = x.settings();
        let now = Instant::now();
        let time = match is_mail {
            true => settings.mail.timeout,
            false => settings.stream.proxy_protocol_timeout,
        };
        let this = Self {
            deadline: now + time,
            stage: match door.site().is_proxied {
                true => Stage::Origin,
                false => Stage::Content,
            },
            door,
            x,
            patience: settings.stream.timeout,
            settings,
            stuck: now,
            is_done: false,
            is_gone: false,
            has_ended: false,
            back: Pipe::default(),
            queue: VecDeque::new(),
            waiting: 0,
            packets: [0; 2],
            to: None,
            mail: None,
            heir: None,
        };
        let peer = this.door.link.peer.get();
        let peer = peer.map_or_else(|| "unix:".into(), |peer| peer.to_string());
        let to = &this.door.link.address;
        let kind = if is_datagram { "udp " } else { "" };
        this.say(&format!("{kind}client {peer} connected to {to}"));
        this
    }
    fn is_datagram(&self) -> bool {
        self.x.talk.as_ref().is_some_and(|talk| talk.is_datagram)
    }
    fn is_mail(&self) -> bool {
        self.door.site().world == World::Mail
    }
    /// Write a message that says itself whom it is about.
    fn say(&self, text: &str) {
        let logs = &self.x.link.logs(&self.settings.error_log);
        let number = Some(self.x.link.number);
        let (files, clock) = (&self.x.config.logs, &self.x.clock);
        report(files, clock, logs, Level::Info, number, text);
    }
    /// Write the logs, and give up what others could have.
    fn finish(&mut self, status: u16) {
        if std::mem::replace(&mut self.is_done, true) {
            return;
        }
        self.x.status = status;
        if let Some(mut to) = self.to.take() {
            to.leave(&mut self.x);
        }
        write_logs(&mut self.x);
        self.x.holds.clear();
    }
    fn refuse(&mut self, closed: &Closed) {
        if !closed.text.is_empty() {
            self.x.log(closed.level, &closed.text);
        }
        self.finish(closed.status);
        self.stage = Stage::Over;
    }

    /// Whether the client may come in, as far as that is known without a word of it.
    fn enter(&mut self) -> Result<(), Closed> {
        // Another listener can have seen to TLS.
        let is_open = self.x.link.elsewhere.is_some();
        let is_next = self.door.site().has_tls && !is_open && !self.is_datagram();
        self.x.find_client();
        if self.is_mail() {
            self.door.hurry();
            if is_next {
                self.deadline = Instant::now() + self.settings.mail.timeout;
                self.stage = Stage::Greeting;
            } else {
                self.enter_mail();
            }
            return Ok(());
        }
        self.x.set_all();
        self.admit(true)?;
        let now = Instant::now();
        if is_next {
            self.door.hurry();
            self.deadline = now + self.settings.stream.ssl_handshake_timeout;
            self.stage = Stage::Greeting;
        } else {
            self.read_ahead();
        }
        Ok(())
    }
    /// Ask all rules of the server that the client is at: whom it trusts to say where the client
    /// is, its limits, who may come in, and with which certificate. This is the only place that
    /// does so, however a client comes: by itself, behind a header of the PROXY protocol, by `pass`,
    /// with a handshake here or at another listener, or with a name. Ahead of a handshake here, the
    /// certificate is asked for behind it. A server that is the same as before has only that left.
    fn admit(&mut self, is_new: bool) -> Result<(), Closed> {
        if is_new {
            self.x.real = None;
            self.x.find_client();
            self.x.limit_again().map_err(silent)?;
            if verdict(&self.settings.access, self.x.address()) == Some(false) {
                let text = "access forbidden by rule".to_owned() + BEGINS;
                return Err(wrong(403, text));
            }
        }
        let admitted = self.door.admit(self.x.server, &self.x.clock);
        admitted.map_err(|Refusal(_, text)| Closed {
            text: text + GREETS,
            ..silent(500)
        })
    }
    fn read_ahead(&mut self) {
        self.deadline = Instant::now() + self.settings.stream.preread_timeout;
        self.stage = match self.settings.stream.ssl_preread {
            true => Stage::Preread,
            false => Stage::Content,
        };
    }
    /// Go on with the server of a name. If it is another one, the client has to pass its rules too.
    /// Until then only those of the server for all other names were asked.
    fn serve_as(&mut self, name: Option<&[u8]>) -> Result<(), Closed> {
        let before = self.x.server;
        let choice = Choice {
            site: self.door.site(),
            config: &self.door.config,
            clock: &self.x.clock,
            link: &self.door.link,
        };
        let found = choice.find(name.unwrap_or_default());
        let server = found.as_ref().map(|found| *found.value);
        let groups = found.and_then(|found| {
            let (pattern, groups) = found.by?;
            Some((Rc::clone(pattern), groups))
        });
        self.x.server = server.unwrap_or(self.door.site().default_server());
        self.x.node = self.x.config.servers[self.x.server].node;
        if let Some((pattern, groups)) = groups {
            let name = name.unwrap_or_default().to_ascii_lowercase();
            self.x.matched(&pattern, name, groups);
        }
        self.settings = self.x.settings();
        self.admit(self.x.server != before)
    }
    fn greet(&mut self, is_readable: bool, shared: &mut Shared) -> Result<Turn, Closed> {
        if let Err(interest) = self.door.greet(is_readable, shared)? {
            return Ok(Turn::Wait(interest));
        }
        if self.is_mail() {
            self.enter_mail();
            return Ok(Turn::On);
        }
        let name = self.x.link.agreed.get().and_then(|own| own.name.clone());
        self.serve_as(name.as_deref())?;
        self.read_ahead();
        Ok(Turn::On)
    }
    /// Look at the first message of TLS, all of which a server gets later.
    fn preread(&mut self, is_readable: &mut bool, shared: &mut Shared) -> Result<Turn, Closed> {
        let first = self.queue.front().filter(|_| self.is_datagram());
        let size = self.settings.stream.preread_buffer_size;
        let ahead = &self.door.input[..self.door.input.len().min(size)];
        let hello = match hello::read(first.map_or(ahead, |own| own)) {
            hello::Read::Whole(hello) => Some(hello),
            hello::Read::Part if !self.is_datagram() => None,
            _ => Some(Hello::default()),
        };
        if let Some(hello) = hello {
            let name = hello.name.clone();
            if let Some(talk) = &mut self.x.talk {
                talk.hello = hello;
            }
            if name.is_some() {
                self.serve_as(name.as_deref())?;
            }
            self.stage = Stage::Content;
            return Ok(Turn::On);
        }
        if self.door.input.len() >= size {
            let text = "preread buffer full while prereading client data";
            return Err(wrong(400, text));
        }
        if !std::mem::take(is_readable) && !self.door.stream.has_news() {
            return Ok(Turn::Wait(Interest::Read));
        }
        // All that TLS has in a part of the room has to fit there.
        let most = match self.door.stream.has_tls() {
            true => shared.room.len(),
            false => shared.room.len().min(size - self.door.input.len()),
        };
        match self.door.stream.read(&mut shared.room[..most]) {
            Ok(0) => Err(silent(200)),
            Ok(count) => {
                self.door.input.extend(&shared.room[..count]);
                Ok(Turn::On)
            }
            Err(error) if is_early(&error) => Ok(Turn::Wait(Interest::Read)),
            Err(error) => Err(Closed {
                text: format!(
                    "recv() failed ({}) while prereading client data",
                    cause(&error)
                ),
                ..silent(200)
            }),
        }
    }

    /// Take what a client says while a name has no address yet, to know when it leaves. Nobody has
    /// to have what it said if IS_OWED is false. The answer is what to wait for, and whether the end
    /// of the client can no longer be seen, or is here.
    fn attend(
        &mut self,
        is_owed: bool,
        is_readable: &mut bool,
        shared: &mut Shared,
    ) -> Result<(Interest, bool), Closed> {
        if self.is_datagram() {
            return Ok((Interest::Nothing, false));
        }
        while !self.is_gone && self.door.input.len() < AHEAD {
            if !std::mem::take(is_readable) && !self.door.stream.has_news() {
                return Ok((Interest::Read, false));
            }
            match self.door.stream.read(&mut shared.room) {
                Ok(0) => {
                    self.is_gone = true;
                    // Only the first message of TLS leads to nothing without the client.
                    let hello = self.x.talk.as_ref().and_then(|talk| talk.hello.version);
                    let has_words = !self.door.input.is_empty() && hello.is_none();
                    if !is_owed || !has_words && !self.settings.stream.half_close {
                        return Err(silent(200));
                    }
                }
                Ok(count) => {
                    self.x.length += count as u64;
                    self.door.input.extend(&shared.room[..count]);
                }
                Err(error) if is_early(&error) => return Ok((Interest::Read, false)),
                Err(error) => {
                    self.is_gone = true;
                    let text = format!("recv() failed ({}) while resolving", cause(&error));
                    return Err(Closed {
                        text,
                        ..silent(200)
                    });
                }
            }
        }
        Ok((Interest::Nothing, true))
    }

    /// Do what the server has for the client.
    fn begin_content(&mut self) -> Result<Turn, Closed> {
        let config = Rc::clone(&self.x.config);
        match &config.nodes[self.x.node].content {
            Some(Content::Return(value)) => {
                self.back.bytes = self.x.expand(value);
                self.stage = Stage::Answer;
                self.deadline = Instant::now() + self.settings.stream.timeout;
            }
            Some(Content::Pass(value)) => {
                self.heir = Some(self.next_listener(value)?);
                // The next one writes the logs.
                self.is_done = true;
                // It is still here, and the next one gets the client that a trusted server named.
                let link = &self.door.link;
                link.held.borrow_mut().append(&mut self.x.holds);
                if let Some((address, port)) = self.x.real {
                    link.peer.set(Some((address, port.unwrap_or(0)).into()));
                }
                return Ok(Turn::Over);
            }
            Some(Content::Proxy(to)) => {
                if let Some(talk) = &mut self.x.talk {
                    talk.is_proxying = true;
                }
                self.x.length += self.door.input.len() as u64;
                self.to = Some(Box::new(self.toward(to)?));
                self.stage = Stage::Resolve;
            }
            None => return Err(silent(500)),
        }
        Ok(Turn::On)
    }
    /// The number of the listener that a directive passes the client to.
    fn next_listener(&mut self, value: &crate::value::Value) -> Result<usize, Closed> {
        let word = self.x.expand(value);
        let url = Url::of_program(&word).ok();
        let addresses = url.and_then(|url| url.addresses(false));
        let is_it = |listener: &crate::listen::Listener, all: bool| {
            let Some(wanted) = addresses.as_ref().and_then(|own| own.first()) else {
                return false;
            };
            let fits = match (listener.address(), wanted) {
                (Address::Net(own), Address::Net(wanted)) if all => {
                    own.ip().is_unspecified()
                        && own.port() == wanted.port()
                        && own.is_ipv4() == wanted.is_ipv4()
                }
                (own, wanted) => own == wanted,
            };
            fits && !listener.is_quic() && !listener.is_datagram()
        };
        let listeners = &self.x.config.listeners;
        let find = |all| listeners.iter().position(|own| is_it(own, all));
        let found = find(false).or_else(|| find(true));
        found.filter(|_| !self.is_datagram()).ok_or_else(|| {
            let word = shown(&word);
            let text = format!("port not found for \"{word}\" while passing connection to port");
            wrong(200, text)
        })
    }
    /// Where the client goes, as far as that is known.
    fn toward(&mut self, to: &To) -> Result<Toward, Closed> {
        let config = Rc::clone(&self.x.config);
        let now = Instant::now();
        let (group, host, unknown) = match to {
            To::Group(number, host, _) => (Rc::clone(&config.groups[*number]), host.clone(), None),
            To::Open(value) => {
                let text = self.x.expand(value);
                let url = Url::of_program(&text).map_err(|text| wrong(500, text))?;
                let known = config.groups.iter().find(|group| group.is(&url));
                if known.is_none() && url.port.is_none() && !url.is_local() {
                    let text = format!("no port in upstream \"{}\"", shown(&text));
                    return Err(wrong(500, text));
                }
                let host = url.names().0;
                match (known, url.addresses(false), &self.settings.resolver) {
                    (Some(group), ..) => (Rc::clone(group), host, None),
                    (None, Some(all), _) => (toward::group(&url, all), host, None),
                    (None, None, Some(resolver)) => {
                        let group = toward::group(&url, Vec::new());
                        (group, host, Some((Rc::clone(resolver), url)))
                    }
                    (None, None, None) => {
                        let host = shown(&url.host);
                        let text = format!("no resolver defined to resolve {host}");
                        return Err(wrong(500, text));
                    }
                }
            }
        };
        let is_safe = self.settings.stream.has_tls && !self.is_datagram();
        Ok(Toward::new(group, host, is_safe, unknown, now))
    }

    /// Send the text of `return`.
    fn answer(&mut self) -> Turn {
        while !self.back.is_empty() || self.is_datagram() {
            match done(self.door.stream.write(self.back.rest())) {
                Ok(0) if !self.is_datagram() => return Turn::Wait(Interest::Write),
                Ok(count) => {
                    self.back.skip(count);
                    self.x.sent += count as u64;
                }
                Err(_) => self.back = Pipe::default(),
            }
            if self.is_datagram() {
                break;
            }
        }
        match self.door.stream.flush() {
            Ok(false) => Turn::Wait(Interest::Write),
            _ => self.part(200),
        }
    }
    /// End with a client that has all that there is for it. If it has said something that nobody
    /// took, the end of the connection would take the last words with it.
    fn part(&mut self, status: u16) -> Turn {
        self.finish(status);
        if self.is_datagram() || self.is_gone {
            return Turn::Over;
        }
        self.door.stream.end();
        self.deadline = Instant::now() + LINGER;
        self.stage = Stage::Linger;
        Turn::On
    }
    fn linger(&mut self, shared: &mut Shared) -> Turn {
        // Nothing is there as a rule, and then there is nothing to wait for.
        let mut has_more = self.is_gone;
        for _ in 0..READS {
            match self.door.stream.read(&mut shared.room) {
                Ok(1..) => has_more = true,
                Err(error) if is_early(&error) && has_more => {
                    // From here on only the end counts.
                    self.is_gone = true;
                    return Turn::Wait(Interest::Read);
                }
                _ => return Turn::Over,
            }
        }
        // The others have their turn, and what is there is news again after them.
        self.is_gone = true;
        Turn::Wait(Interest::Read)
    }

    fn step(&mut self, is_readable: &mut bool, shared: &mut Shared) -> Result<Turn, Closed> {
        match self.stage {
            Stage::Origin => {
                if !std::mem::take(is_readable) && !self.door.stream.has_news() {
                    return Ok(Turn::Wait(Interest::Read));
                }
                if !self.door.read_origin(shared)? {
                    return Ok(Turn::On);
                }
                self.enter()?;
                // More can be here already.
                *is_readable = !self.door.input.is_empty();
                Ok(Turn::On)
            }
            Stage::Greeting => self.greet(std::mem::take(is_readable), shared),
            Stage::Preread => self.preread(is_readable, shared),
            Stage::Mail => self.mail(is_readable, shared),
            Stage::Content => self.begin_content(),
            Stage::Resolve => self.resolve(is_readable, shared),
            Stage::Connect => self.connected(shared),
            Stage::Greet => self.greet_server(shared),
            Stage::Relay if self.is_datagram() => self.relay_datagrams(shared),
            Stage::Relay => self.relay(std::mem::take(is_readable), shared),
            Stage::Answer => Ok(self.answer()),
            Stage::Linger => Ok(self.linger(shared)),
            Stage::Over => Ok(Turn::Over),
        }
    }
}

impl Client for Session {
    fn stream(&mut self) -> &mut Channel {
        &mut self.door.stream
    }
    fn link(&self) -> &Link {
        &self.door.link
    }
    fn doing(&self) -> Doing {
        Doing::Waits
    }
    fn is_gone(&self) -> bool {
        self.is_gone
    }
    fn deadline(&self) -> Instant {
        self.deadline
    }
    fn go(&mut self, mut is_readable: bool, shared: &mut Shared) -> Option<Interest> {
        loop {
            match self.step(&mut is_readable, shared) {
                Ok(Turn::On) => (),
                Ok(Turn::Wait(interest)) => return Some(interest),
                Ok(Turn::Over) => return None,
                Err(closed) => {
                    self.refuse(&closed);
                    return None;
                }
            }
        }
    }
    fn begin(&mut self, shared: &mut Shared) -> Option<Interest> {
        if self.stage != Stage::Origin {
            if let Err(closed) = self.enter() {
                self.refuse(&closed);
                return None;
            }
        }
        self.go(true, shared)
    }
    fn expire(&mut self, shared: &mut Shared) -> Option<Interest> {
        let closed = match self.stage {
            Stage::Origin => Door::late_origin(),
            Stage::Greeting => silent(500),
            Stage::Preread => silent(200),
            Stage::Resolve => return self.go(false, shared),
            Stage::Mail => match self.mail_is_late(shared) {
                Ok(()) => return self.go(false, shared),
                Err(closed) => closed,
            },
            Stage::Connect | Stage::Greet => match self.is_late(shared) {
                Ok(()) => return self.go(false, shared),
                Err(closed) => closed,
            },
            Stage::Relay if Instant::now() < self.stuck => return self.go(false, shared),
            Stage::Relay => self.stand_still(),
            Stage::Answer => Closed {
                text: timed_out() + " while sending to client",
                ..silent(200)
            },
            Stage::Content | Stage::Linger | Stage::Over => return None,
        };
        self.refuse(&closed);
        None
    }
    fn close_exchange(&mut self) {
        if self.stage == Stage::Relay && !self.is_done {
            self.say_end(true);
        }
        self.finish(200);
    }
    fn receive(&mut self, datagram: &[u8]) -> bool {
        let most = self.settings.stream.requests as u64;
        if !self.is_datagram() || self.is_done || most != 0 && self.packets[0] >= most {
            return false;
        }
        self.packets[0] += 1;
        self.x.length += datagram.len() as u64;
        // What finds no room is lost, as with any other stop on its way.
        if self.waiting + datagram.len() <= WAITING {
            self.waiting += datagram.len();
            self.queue.push_back(datagram.into());
        }
        true
    }
    fn heir(&self) -> Option<usize> {
        self.heir
    }
    fn into_door(self: Box<Self>) -> Option<Door> {
        Some(self.door)
    }
}
