//! The addresses of names that only a request says, from the servers of `resolver`. No question
//! holds up a client that waits for something else.
use crate::{log::cause, upstream::Net};
use bu_cipher::random;
use bu_dns::{
    ask::follow,
    wire::{self, Message, Name, AAAA, PTR},
};
use bu_sys::{
    events::{Event, Interest},
    socket::{self, Kind},
};
use std::{
    cell::{Cell, OnceCell, RefCell},
    collections::HashMap,
    io::{self, Read, Write},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream, UdpSocket},
    os::fd::AsFd,
    rc::{Rc, Weak},
    time::{Duration, Instant},
};

/// The type of a record with an address of IPv4: RFC 1035 section 3.2.2.
const A: u16 = 1;
/// How long a server has for an answer before the next one gets the question.
const TURN: Duration = Duration::from_secs(5);
/// How many names one after another can stand for each other.
const HOPS: usize = 8;
/// How many names stay known. Clients can ask for any number of them.
const NAMES: usize = 4096;
/// How many addresses of a name count. Whoever owns the name says how many it has, and a request
/// can try them all.
const ADDRESSES: usize = 128;
/// The code of an answer that says that there is no such name: RFC 1035 section 4.1.1.
pub const NO_NAME: u16 = 3;

/// What a directive says, and what came of the questions so far.
pub struct Resolver {
    pub servers: Vec<SocketAddr>,
    /// How long an address stays known, if not as long as its server says.
    pub valid: Option<Duration>,
    /// The types of the records to ask for.
    pub kinds: Vec<u16>,
    known: RefCell<HashMap<Name, (Instant, Rc<Addresses>)>>,
    /// The lookups that are under way, which end when nobody waits for them.
    lookups: RefCell<HashMap<Name, Weak<Lookup>>>,
    /// The server that gets the next question.
    next: Cell<usize>,
}
/// The addresses of a name, which take turns in who comes first, or the name of an address.
struct Addresses(Vec<IpAddr>, Cell<usize>, Option<Vec<u8>>);
impl Addresses {
    fn answer(&self) -> Answer {
        if let Some(name) = &self.2 {
            return Answer::Name(name.clone());
        }
        let turn = self.1.get() % self.0.len().max(1);
        self.1.set(turn + 1);
        Answer::Addresses([&self.0[turn..], &self.0[..turn]].concat())
    }
}
/// What a request gets of its question.
pub enum Answer {
    Addresses(Vec<IpAddr>),
    /// The name of an address, without its last dot.
    Name(Vec<u8>),
    Later(Waiter),
    /// The code of the answer of a server.
    Nothing(u16),
}
/// What the log says of a code.
pub fn reason(code: u16) -> String {
    let text = match code {
        1 => "Format error",
        2 => "Server failure",
        NO_NAME => "Host not found",
        4 => "Unimplemented",
        5 => "Operation refused",
        _ => "Unknown error",
    };
    format!("{code}: {text}")
}

impl Resolver {
    pub fn new(
        servers: Vec<SocketAddr>,
        valid: Option<Duration>,
        has_v4: bool,
        has_v6: bool,
    ) -> Self {
        let kinds = [(A, has_v4), (AAAA, has_v6)];
        Self {
            servers,
            valid,
            kinds: kinds.iter().filter(|own| own.1).map(|own| own.0).collect(),
            known: RefCell::default(),
            lookups: RefCell::default(),
            next: Cell::new(0),
        }
    }
    /// Look a name up for the client of this token.
    pub fn ask(self: &Rc<Self>, net: &Rc<Net>, name: &[u8], owner: u64) -> Answer {
        let name = name.to_ascii_lowercase();
        // The text of a name can have escapes, and the host of a URL has none.
        let wire = match name.contains(&b'\\') || name == b"." {
            true => return Answer::Nothing(NO_NAME),
            false => wire::name(&name, &[0]),
        };
        match wire {
            Ok(name) => self.look_up(net, name, &self.kinds, owner),
            Err(_) => Answer::Nothing(NO_NAME),
        }
    }
    /// Look for the name of an address.
    pub fn ask_name(self: &Rc<Self>, net: &Rc<Net>, address: IpAddr, owner: u64) -> Answer {
        // In capital letters, it is not what the same name has among the ones with addresses.
        let name = bu_dns::reverse(address).to_ascii_uppercase();
        match wire::name(&name, &[0]) {
            Ok(name) => self.look_up(net, name, &[PTR], owner),
            Err(_) => Answer::Nothing(NO_NAME),
        }
    }
    fn look_up(self: &Rc<Self>, net: &Rc<Net>, name: Name, kinds: &[u16], owner: u64) -> Answer {
        let now = Instant::now();
        if let Some((_, own)) = self.known.borrow().get(&name).filter(|own| own.0 > now) {
            return own.answer();
        }
        let present = self.lookups.borrow().get(&name).and_then(Weak::upgrade);
        if let Some(lookup) = present {
            return Answer::Later(Waiter::new(lookup, owner));
        }
        let question = |kind: &u16| Question {
            name: name.clone(),
            kind: *kind,
            id: None,
            found: None,
            host: None,
            alias: None,
            talk: None,
        };
        let server = self.next.get() % self.servers.len();
        self.next.set(server + 1);
        let lookup = Rc::new(Lookup {
            resolver: Rc::clone(self),
            net: Rc::clone(net),
            token: net.next_lookup(),
            work: RefCell::new(Work {
                questions: kinds.iter().map(question).collect(),
                server,
                refused: 0,
                hops: 0,
                socket: None,
                time: self.valid.unwrap_or(Duration::MAX),
            }),
            waiting: RefCell::default(),
            found: OnceCell::new(),
            name: name.clone(),
        });
        self.lookups
            .borrow_mut()
            .insert(name, Rc::downgrade(&lookup));
        net.watch_lookup(lookup.token, &lookup, Instant::now() + TURN);
        lookup.ask(&mut lookup.work.borrow_mut());
        Answer::Later(Waiter::new(lookup, owner))
    }
    fn learn(&self, name: &Name, addresses: &Rc<Addresses>, time: Duration) {
        let now = Instant::now();
        let mut known = self.known.borrow_mut();
        if known.len() >= NAMES {
            known.retain(|_, own| own.0 > now);
        }
        if known.len() >= NAMES {
            known.clear();
        }
        if let Some(until) = now.checked_add(time).filter(|until| *until > now) {
            known.insert(name.clone(), (until, Rc::clone(addresses)));
        }
    }
}

/// The questions about one name, for all the clients that wait for it.
pub struct Lookup {
    resolver: Rc<Resolver>,
    net: Rc<Net>,
    /// What the events of its sockets have, with the number of the socket below.
    token: u64,
    name: Name,
    /// The clients, and how many requests of each one wait.
    waiting: RefCell<HashMap<u64, usize>>,
    work: RefCell<Work>,
    found: OnceCell<Result<Rc<Addresses>, u16>>,
}
/// A request that waits for a lookup, until it is dropped.
pub struct Waiter {
    pub lookup: Rc<Lookup>,
    owner: u64,
}
impl Waiter {
    fn new(lookup: Rc<Lookup>, owner: u64) -> Self {
        *lookup.waiting.borrow_mut().entry(owner).or_default() += 1;
        Self { lookup, owner }
    }
}
impl Drop for Waiter {
    fn drop(&mut self) {
        let mut waiting = self.lookup.waiting.borrow_mut();
        // Once the lookup is over, nobody is there.
        if let Some(count) = waiting.get_mut(&self.owner) {
            *count -= 1;
            if *count == 0 {
                waiting.remove(&self.owner);
            }
        }
    }
}
#[derive(Default)]
struct Work {
    questions: Vec<Question>,
    /// Which server has them, and how many failed since the last turn.
    server: usize,
    refused: usize,
    /// How many names stood for others so far.
    hops: usize,
    socket: Option<UdpSocket>,
    /// How long what is known stays so.
    time: Duration,
}
/// A question about the addresses of one kind, or about the name of one.
struct Question {
    /// The name, or what it stands for.
    name: Name,
    kind: u16,
    /// The number of the message, once there is one.
    id: Option<u16>,
    found: Option<Vec<IpAddr>>,
    host: Option<Vec<u8>>,
    /// Another name that it stands for, whose addresses the server did not say.
    alias: Option<Name>,
    /// The connection for an answer that was too long for one datagram.
    talk: Option<Talk>,
}
struct Talk {
    stream: TcpStream,
    /// What has to go out yet, and what came.
    out: Vec<u8>,
    input: Vec<u8>,
}

impl Lookup {
    /// What it found, once it is over.
    pub fn answer(&self) -> Option<Answer> {
        Some(match self.found.get()? {
            Ok(addresses) => addresses.answer(),
            Err(code) => Answer::Nothing(*code),
        })
    }
    fn server(&self, work: &Work) -> SocketAddr {
        self.resolver.servers[work.server]
    }
    /// Send the questions that have no answer.
    fn ask(&self, work: &mut Work) {
        let result = match &work.socket {
            Some(_) => Ok(()),
            None => self.open(self.server(work)).map(|socket| {
                work.socket = Some(socket);
            }),
        };
        if let Err(error) = result {
            return self.fail(work, "connect", &error);
        }
        if let Err(error) = self.send(work) {
            self.fail(work, "send", &error);
        }
    }
    fn open(&self, server: SocketAddr) -> io::Result<UdpSocket> {
        let any = match server {
            SocketAddr::V4(_) => IpAddr::V4(Ipv4Addr::UNSPECIFIED),
            SocketAddr::V6(_) => IpAddr::V6(Ipv6Addr::UNSPECIFIED),
        };
        let socket = UdpSocket::bind((any, 0))?;
        socket.set_nonblocking(true)?;
        socket.connect(server)?;
        let mut poller = self.net.poller.borrow_mut();
        poller.add(socket.as_fd(), self.token, Interest::Read)?;
        Ok(socket)
    }
    fn send(&self, work: &mut Work) -> io::Result<()> {
        let open = work.questions.iter_mut().filter(|own| own.found.is_none());
        for question in open {
            question.end(&self.net);
            if let Some(socket) = &work.socket {
                socket.send(&question.message()?)?;
            }
        }
        Ok(())
    }
    /// Say what is wrong with the server, and ask the next one. Each other one gets a try at
    /// once, and after that time has to pass.
    fn fail(&self, work: &mut Work, call: &str, error: &io::Error) {
        let (server, cause) = (self.server(work), cause(error));
        let text = format!("{call}() failed ({cause}) while resolving, resolver: {server}");
        self.net.said.borrow_mut().push(text);
        self.pass_on(work);
    }
    fn pass_on(&self, work: &mut Work) {
        work.refused += 1;
        if work.refused < self.resolver.servers.len() {
            work.server = (work.server + 1) % self.resolver.servers.len();
            self.close(work);
            self.ask(work);
        }
    }
    /// The server did not answer in time, or not at all: the next one gets the questions.
    pub fn go_on(self: &Rc<Self>, now: Instant) {
        if self.found.get().is_some() {
            return;
        }
        self.net.watch_lookup(self.token, self, now + TURN);
        let work = &mut self.work.borrow_mut();
        work.refused = 0;
        let next = (work.server + 1) % self.resolver.servers.len();
        // An answer of the same server is as good later.
        if next != work.server {
            work.server = next;
            self.close(work);
        }
        self.ask(work);
    }
    fn close(&self, work: &mut Work) {
        if let Some(socket) = work.socket.take() {
            let _ = self.net.poller.borrow_mut().remove(socket.as_fd());
        }
    }
    /// Take what an event says, and give the clients that can go on.
    pub fn hear(&self, event: &Event) -> Vec<u64> {
        let work = &mut *self.work.borrow_mut();
        if self.found.get().is_some() {
            return Vec::new();
        }
        let place = (event.token - self.token) as usize;
        let result = match place {
            0 => self.receive(work),
            place => self.converse(work, place - 1),
        };
        let code = result.err();
        if code.is_none() && work.questions.iter().any(|own| own.found.is_none()) {
            return Vec::new();
        }
        let found = work.questions.iter().filter_map(|own| own.found.as_ref());
        let mut all: Vec<IpAddr> = Vec::new();
        for address in found.flatten() {
            if all.len() < ADDRESSES && !all.contains(address) {
                all.push(*address);
            }
        }
        let host = work.questions.iter_mut().find_map(|own| own.host.take());
        let is_empty = all.is_empty() && host.is_none();
        if code.is_none() && is_empty && work.hops < HOPS {
            let mut is_open = false;
            for question in &mut work.questions {
                if let Some(name) = question.alias.take() {
                    (question.name, question.id, question.found) = (name, None, None);
                    is_open = true;
                }
            }
            if is_open {
                work.hops += 1;
                self.ask(work);
                return Vec::new();
            }
        }
        let found = match code {
            Some(code) => Err(code),
            None if is_empty => Err(NO_NAME),
            None => {
                let addresses = Rc::new(Addresses(all, Cell::new(0), host));
                self.resolver.learn(&self.name, &addresses, work.time);
                Ok(addresses)
            }
        };
        let _ = self.found.set(found);
        self.end(work);
        self.resolver.lookups.borrow_mut().remove(&self.name);
        self.waiting.take().into_keys().collect()
    }
    fn end(&self, work: &mut Work) {
        self.close(work);
        for question in &mut work.questions {
            question.end(&self.net);
        }
    }
    /// Read the datagrams that are there. The error is the code of a server that has no answer.
    fn receive(&self, work: &mut Work) -> Result<(), u16> {
        // Without EDNS none has more than 512 bytes: RFC 1035 section 4.2.1.
        let mut room = [0; 4096];
        while let Some(socket) = &work.socket {
            let size = match socket.recv(&mut room) {
                Ok(size) => size,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(()),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => {
                    self.fail(work, "recv", &error);
                    return Ok(());
                }
            };
            self.take(work, &room[..size], false)?;
        }
        Ok(())
    }
    /// Take a message, unless it is no answer to a question that is open.
    fn take(&self, work: &mut Work, bytes: &[u8], is_whole: bool) -> Result<(), u16> {
        let message = Message::read(bytes);
        let is_it = |own: &Question| {
            let is_asked = |asked: &wire::Question| {
                (asked.ty, asked.class) == (own.kind, 1)
                    && asked.name.eq_ignore_ascii_case(&own.name)
            };
            own.found.is_none()
                && own.id == Some(message.id)
                && message.questions.iter().any(is_asked)
        };
        let place = work.questions.iter().position(is_it);
        let place = place.filter(|_| message.flags & 0xf800 == 0x8000 && bytes.len() >= 12);
        let Some(place) = place else {
            let name = wire::name_text(&self.name);
            let text = "a DNS message that answers no question about";
            let text = format!("{text} {}", wire::undotted(&name));
            self.net.said.borrow_mut().push(text);
            return Ok(());
        };
        let server = self.server(work);
        let question = &mut work.questions[place];
        const TRUNCATED: u16 = 0x200;
        if message.flags & TRUNCATED != 0 && !is_whole {
            if question.talk.is_none() {
                if let Err(error) = self.connect(question, place, server) {
                    self.fail(work, "connect", &error);
                }
            }
            return Ok(());
        }
        if message.flags & 15 != 0 {
            return Err(message.flags & 15);
        }
        if message.broken.is_some() {
            let name = wire::name_text(&self.name);
            let text = format!("a DNS answer that is broken for {}", wire::undotted(&name));
            self.net.said.borrow_mut().push(text);
            self.pass_on(work);
            return Ok(());
        }
        let end = follow(&message, &question.name);
        let name = end.as_ref().unwrap_or(&question.name);
        let is_own = |own: &&wire::Record| {
            own.class == 1 && own.ty == question.kind && own.name.eq_ignore_ascii_case(name)
        };
        let answers = &message.sections[0];
        let own: Vec<_> = answers.iter().filter(is_own).collect();
        let found: Vec<IpAddr> = own.iter().filter_map(|own| address(&own.data)).collect();
        if self.resolver.valid.is_none() {
            let aliases = answers.iter().filter(|own| own.ty == wire::CNAME);
            let times = own.iter().copied().chain(aliases).map(|own| own.ttl);
            let time = times.min().map(|time| Duration::from_secs(time.into()));
            work.time = work.time.min(time.unwrap_or(Duration::MAX));
        }
        question.end(&self.net);
        let host = own.first().filter(|own| own.ty == PTR);
        question.host = host.map(|own| {
            let name = wire::name_text(&own.data);
            wire::undotted(&name).into()
        });
        question.alias = end.filter(|_| found.is_empty() && question.host.is_none());
        question.found = Some(found);
        Ok(())
    }
    /// Ask again by TCP.
    fn connect(&self, question: &mut Question, place: usize, server: SocketAddr) -> io::Result<()> {
        let message = question.message()?;
        let stream = TcpStream::from(socket::create(server, Kind::Stream)?);
        stream.set_nonblocking(true)?;
        socket::begin_remote(stream.as_fd(), server)?;
        let token = self.token + place as u64 + 1;
        let mut poller = self.net.poller.borrow_mut();
        poller.add(stream.as_fd(), token, Interest::Both)?;
        question.talk = Some(Talk {
            stream,
            out: [&(message.len() as u16).to_be_bytes()[..], &message].concat(),
            input: Vec::new(),
        });
        Ok(())
    }
    fn converse(&self, work: &mut Work, place: usize) -> Result<(), u16> {
        let Some(question) = work.questions.get_mut(place) else {
            return Ok(());
        };
        let Some(talk) = &mut question.talk else {
            return Ok(());
        };
        match talk.go(&self.net, self.token + place as u64 + 1) {
            Ok(None) => Ok(()),
            Ok(Some(message)) => {
                question.end(&self.net);
                self.take(work, &message, true)
            }
            Err(error) => {
                question.end(&self.net);
                self.fail(work, "recv", &error);
                Ok(())
            }
        }
    }
}
/// The address that a record has.
fn address(data: &[u8]) -> Option<IpAddr> {
    let v4 = <[u8; 4]>::try_from(data).ok().map(IpAddr::from);
    v4.or_else(|| <[u8; 16]>::try_from(data).ok().map(IpAddr::from))
}
impl Drop for Lookup {
    fn drop(&mut self) {
        self.net.forget_lookup(self.token);
        let work = &mut self.work.take();
        self.end(work);
        let mut lookups = self.resolver.lookups.borrow_mut();
        // The name can have a new one, if this one was over.
        if lookups
            .get(&self.name)
            .is_some_and(|own| own.strong_count() == 0)
        {
            lookups.remove(&self.name);
        }
    }
}
impl Question {
    fn message(&mut self) -> io::Result<Vec<u8>> {
        let id = match self.id {
            Some(id) => id,
            None => u16::from_be_bytes(random()?),
        };
        self.id = Some(id);
        let name = wire::name_text(&self.name);
        bu_dns::query(id, name.as_bytes(), self.kind, true, false)
    }
    /// Give up its connection.
    fn end(&mut self, net: &Net) {
        if let Some(talk) = self.talk.take() {
            let _ = net.poller.borrow_mut().remove(talk.stream.as_fd());
        }
    }
}
impl Talk {
    /// Go on. The answer is the message, once all of it is here.
    fn go(&mut self, net: &Net, token: u64) -> io::Result<Option<Vec<u8>>> {
        let is_early = |error: &io::Error| {
            use io::ErrorKind::{Interrupted, NotConnected, WouldBlock};
            matches!(error.kind(), WouldBlock | Interrupted | NotConnected)
        };
        if let Some(error) = self.stream.take_error()? {
            return Err(error);
        }
        if !self.out.is_empty() {
            match self.stream.write(&self.out) {
                Ok(count) => drop(self.out.drain(..count)),
                Err(error) if is_early(&error) => (),
                Err(error) => return Err(error),
            }
            if !self.out.is_empty() {
                return Ok(None);
            }
            let mut poller = net.poller.borrow_mut();
            poller.change(self.stream.as_fd(), token, Interest::Read)?;
        }
        let mut room = [0; 4096];
        loop {
            match self.stream.read(&mut room) {
                Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
                Ok(count) => self.input.extend(&room[..count]),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) if is_early(&error) => return Ok(None),
                Err(error) => return Err(error),
            }
            if let [high, low, rest @ ..] = &self.input[..] {
                let size = usize::from(u16::from_be_bytes([*high, *low]));
                if let Some(message) = rest.get(..size) {
                    return Ok(Some(message.into()));
                }
            }
        }
    }
}

/// While a name server is silent, each request that gives up makes room for others.
#[test]
fn requests_that_gave_up_do_not_wait() {
    let silent = UdpSocket::bind("127.0.0.1:0").unwrap();
    let servers = vec![silent.local_addr().unwrap()];
    let resolver = Rc::new(Resolver::new(servers, None, true, false));
    let net = Rc::new(Net::new(bu_sys::events::Poller::new().unwrap()));
    let ask = |owner| match resolver.ask(&net, b"a.test", owner) {
        Answer::Later(waiter) => waiter,
        _ => panic!("an answer"),
    };
    let first = ask(1);
    for owner in 2..9 {
        drop(ask(owner));
    }
    // One client can have many requests.
    drop(ask(1));
    assert_eq!(*first.lookup.waiting.borrow(), HashMap::from([(1, 1)]));
}
