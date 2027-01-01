//! The servers behind this one: their groups, whose turn it is, and the connections to them.
use crate::{
    conf::{Level, Protocol},
    grpc::Link,
    inner::Inner,
    listen::{Address, Stream},
    log::cause,
    outward::{Safe, Safety, Slot},
    proxy::Url,
    resolver::Lookup,
    value::Value,
};
use bu_sys::{
    events::{self, Event, Interest, Poller},
    socket::{self, Kind, Setting},
    terminal::poll_inputs,
    Common,
};
use bu_tls::Identity;
use std::{
    cell::{Cell, OnceCell, RefCell},
    collections::{HashMap, VecDeque},
    fs::File,
    hash::{BuildHasher, Hasher, RandomState},
    io,
    net::{IpAddr, SocketAddr, TcpStream, UdpSocket},
    os::fd::{AsFd, BorrowedFd},
    rc::{Rc, Weak},
    sync::{
        atomic::{AtomicU64, Ordering::SeqCst},
        Arc,
    },
    time::{Duration, Instant},
};

/// The bit of a token that is for a connection to a server.
pub const UPSTREAM: u64 = 1 << 62;
/// The bits of one that is for a lookup of a name. A lookup has four of them, one behind the
/// other.
pub const LOOKUP: u64 = 3 << 62;

/// What the poller watches, and what it said last of each connection to a server.
pub struct Net {
    pub poller: RefCell<Poller>,
    places: RefCell<Vec<Place>>,
    /// The places that nobody has.
    free: RefCell<Vec<usize>>,
    /// Buffers that requests are done with. Each new one would cost more than what goes in.
    spares: RefCell<Vec<Vec<u8>>>,
    lookups: RefCell<HashMap<u64, Weak<Lookup>>>,
    /// When a lookup goes on to another server, the first one in front.
    turns: RefCell<VecDeque<(Instant, u64)>>,
    /// The number of lookups so far.
    count: Cell<u64>,
    /// Goes up with each event, so that nobody has more than one turn at a time.
    pub turn: Cell<u64>,
    /// Where a file is read first.
    pub room: RefCell<Vec<u8>>,
    /// The requests that go on without a client from now on.
    pub alone: RefCell<Vec<Inner>>,
    /// What they have for the log.
    pub said: RefCell<Vec<String>>,
}
#[derive(Default)]
struct Place {
    /// Goes up with each connection that has the place.
    turn: u32,
    is_taken: bool,
    /// The token of the client whose request it has. Nothing means that it is kept for one.
    owner: Option<u64>,
    has_input: bool,
    has_room: bool,
}
/// Whom an event is for.
pub enum Whose {
    Nobody,
    /// A connection without a request, which can only be over.
    Kept,
    Client(u64),
}

impl Net {
    pub fn new(poller: Poller) -> Self {
        Self {
            poller: RefCell::new(poller),
            places: RefCell::default(),
            free: RefCell::default(),
            spares: RefCell::default(),
            lookups: RefCell::default(),
            turns: RefCell::default(),
            count: Cell::new(0),
            turn: Cell::new(0),
            room: RefCell::default(),
            alone: RefCell::default(),
            said: RefCell::default(),
        }
    }
    pub fn begin_turn(&self) {
        self.turn.set(self.turn.get() + 1);
    }
    pub fn next_lookup(&self) -> u64 {
        self.count.set(self.count.get() + 1);
        LOOKUP | self.count.get() << 2
    }
    /// Let events reach a lookup, and give it another server at a time that is behind all others.
    pub fn watch_lookup(&self, token: u64, lookup: &Rc<Lookup>, turn: Instant) {
        let mut lookups = self.lookups.borrow_mut();
        lookups.insert(token, Rc::downgrade(lookup));
        self.turns.borrow_mut().push_back((turn, token));
    }
    pub fn forget_lookup(&self, token: u64) {
        self.lookups.borrow_mut().remove(&token);
    }
    fn lookup(&self, token: u64) -> Option<Rc<Lookup>> {
        self.lookups.borrow().get(&(token & !3))?.upgrade()
    }
    /// Take note of an event of a lookup, and give the clients that can go on.
    pub fn hear(&self, event: &Event) -> Vec<u64> {
        let lookup = self.lookup(event.token);
        lookup.map_or_else(Vec::new, |lookup| lookup.hear(event))
    }
    /// When the next lookup goes on to another server.
    pub fn due(&self) -> Option<Instant> {
        self.turns.borrow().front().map(|turn| turn.0)
    }
    pub fn ring(&self, now: Instant) {
        while self.due().is_some_and(|due| due <= now) {
            let turn = self.turns.borrow_mut().pop_front();
            if let Some(lookup) = turn.and_then(|(_, token)| self.lookup(token)) {
                lookup.go_on(now);
            }
        }
    }
    pub fn buffer(&self) -> Vec<u8> {
        self.spares.borrow_mut().pop().unwrap_or_default()
    }
    pub fn give_back(&self, mut buffer: Vec<u8>) {
        let mut spares = self.spares.borrow_mut();
        if (1..=1 << 18).contains(&buffer.capacity()) && spares.len() < 64 {
            buffer.clear();
            spares.push(buffer);
        }
    }
    /// Take note of an event of a connection to a server.
    pub fn notice(&self, event: &Event) -> Whose {
        let mut places = self.places.borrow_mut();
        let turn = (event.token & !UPSTREAM) >> 32;
        let place = places.get_mut(event.token as u32 as usize);
        let Some(place) = place.filter(|own| own.is_taken && u64::from(own.turn) == turn) else {
            return Whose::Nobody;
        };
        place.has_input |= event.readable;
        place.has_room |= event.writable;
        place.owner.map_or(Whose::Kept, Whose::Client)
    }
}

/// How to reach a server.
#[derive(Clone, PartialEq)]
pub struct Ways {
    pub protocol: Protocol,
    /// The address that it comes from, and whether this machine may lack it.
    pub from: Option<(SocketAddr, bool)>,
    pub keeps_alive: bool,
    /// Whether what goes there are datagrams.
    pub is_datagram: bool,
    /// What TLS has to have, for a server that speaks it.
    pub safety: Option<Safety>,
}

/// A connection to a server.
pub struct Socket {
    raw: Rc<Raw>,
    token: u64,
    interest: Interest,
    ways: Ways,
    safe: Option<Box<Safe>>,
    /// What the frames of earlier requests left behind, while the connection is kept.
    pub link: Option<Box<Link>>,
}
/// The part of it that TLS uses too.
pub struct Raw {
    stream: Stream,
    net: Rc<Net>,
    place: usize,
    /// What the system had no room for yet, and how much of that is out.
    waiting: RefCell<Vec<u8>>,
    gone: Cell<usize>,
}
impl Raw {
    fn is_datagram(&self) -> bool {
        matches!(self.stream, Stream::Packet(_))
    }
    fn place<T>(&self, act: impl FnOnce(&mut Place) -> T) -> T {
        act(&mut self.net.places.borrow_mut()[self.place])
    }
    pub fn read(&self, out: &mut [u8]) -> io::Result<usize> {
        let most = out.len();
        self.read_by(most, || self.stream.read(out))
    }
    fn read_by(&self, most: usize, read: impl FnOnce() -> io::Result<usize>) -> io::Result<usize> {
        if !self.place(|place| place.has_input) {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        let result = read();
        let is_all = match &result {
            // Another datagram can wait behind one that is short.
            Ok(count) => *count < most && *count > 0 && !self.is_datagram(),
            Err(error) => error.kind() == io::ErrorKind::WouldBlock,
        };
        if is_all {
            self.place(|place| place.has_input = false);
        }
        result
    }
    fn write(&self, bytes: &[u8]) -> io::Result<usize> {
        self.write_by(bytes.len(), || self.stream.write(bytes))
    }
    /// Send something behind all that waits. As long as some of that is here, nothing else goes.
    fn write_by(
        &self,
        size: usize,
        write: impl FnOnce() -> io::Result<usize>,
    ) -> io::Result<usize> {
        match self.flush()? {
            true => self.write_now(size, write),
            false => Err(io::ErrorKind::WouldBlock.into()),
        }
    }
    fn write_now(
        &self,
        size: usize,
        write: impl FnOnce() -> io::Result<usize>,
    ) -> io::Result<usize> {
        if !self.place(|place| place.has_room) {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        let result = write();
        let is_full = match &result {
            Ok(count) => *count < size,
            Err(error) => crate::conn::is_early(error) || error.kind() == NOT_YET,
        };
        if is_full {
            self.place(|place| place.has_room = false);
        }
        match result {
            Err(error) if error.kind() == NOT_YET => Err(io::ErrorKind::WouldBlock.into()),
            result => result,
        }
    }
    /// How many bytes wait for `flush`.
    pub fn waiting(&self) -> usize {
        self.waiting.borrow().len()
    }
    /// Let these bytes wait for `flush`.
    pub fn put(&self, bytes: &[u8]) {
        self.waiting.borrow_mut().extend(bytes);
    }
    /// Send what waits. False means that some of it still does.
    pub fn flush(&self) -> io::Result<bool> {
        let mut waiting = self.waiting.borrow_mut();
        while self.gone.get() < waiting.len() {
            let rest = &waiting[self.gone.get()..];
            match self.write_now(rest.len(), || self.stream.write(rest)) {
                Ok(count) => self.gone.set(self.gone.get() + count),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => (),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(false),
                Err(error) => return Err(error),
            }
        }
        waiting.clear();
        self.gone.set(0);
        Ok(true)
    }
}
/// Why a socket does not get the address that it was to come from, as a log says it. That is no fault
/// of the server.
#[derive(Debug)]
pub struct Rootless(pub Level, pub String);
impl std::fmt::Display for Rootless {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.1)
    }
}
impl std::error::Error for Rootless {}
/// Give a socket the address that it comes from.
fn come_from(
    socket: BorrowedFd<'_>,
    (from, is_transparent): (SocketAddr, bool),
    to: SocketAddr,
) -> io::Result<()> {
    let failed = |level: Level, call: String, error: io::Error| {
        let text = format!("{call} failed ({})", cause(&error));
        io::Error::other(Rootless(level, text))
    };
    if is_transparent {
        // The option is that of the socket, which is of the family of the server.
        let done = match from.is_ipv4() == to.is_ipv4() {
            true => socket::take_any_address(socket, from),
            false => Err(io::ErrorKind::Unsupported.into()),
        };
        let option = match from {
            SocketAddr::V4(_) => "setsockopt(IP_TRANSPARENT)",
            SocketAddr::V6(_) => "setsockopt(IPV6_TRANSPARENT)",
        };
        done.map_err(|error| failed(Level::Alert, option.into(), error))?;
    }
    let done = socket::set_local(socket, from);
    let own = Address::Net(from).to_string();
    let own = own.strip_suffix(":0").unwrap_or(&own);
    done.map_err(|error| failed(Level::Crit, format!("bind({own})"), error))
}
/// Whether the system has sockets that come from any address, if one may.
pub fn has_transparent() -> bool {
    let from = SocketAddr::from(([127, 0, 0, 1], 0));
    let socket = socket::create(from, Kind::Stream);
    let done = socket.and_then(|own| socket::take_any_address(own.as_fd(), from));
    done.map_or_else(
        |error| error.kind() == io::ErrorKind::PermissionDenied,
        |()| true,
    )
}
/// What a new connection with TLS has of earlier ones, and of files.
#[derive(Default)]
pub struct Start {
    pub identity: Option<Rc<Identity>>,
    pub slot: Option<Arc<Slot>>,
}
impl Socket {
    /// Begin to connect, on behalf of a client.
    pub fn open(
        net: &Rc<Net>,
        to: &Address,
        ways: &Ways,
        start: Start,
        owner: u64,
    ) -> io::Result<Self> {
        let stream = match to {
            Address::Net(address) if ways.is_datagram => {
                let socket = UdpSocket::from(socket::create(*address, Kind::Datagram)?);
                socket.set_nonblocking(true)?;
                if let Some(from) = ways.from {
                    come_from(socket.as_fd(), from, *address)?;
                }
                socket.connect(address)?;
                Stream::Packet(socket)
            }
            Address::Net(address) => {
                let stream = TcpStream::from(socket::create(*address, Kind::Stream)?);
                stream.set_nonblocking(true)?;
                if let Some(from) = ways.from {
                    come_from(stream.as_fd(), from, *address)?;
                }
                if ways.keeps_alive {
                    socket::set(stream.as_fd(), Setting::KeepAlive, 1)?;
                }
                // The parts of a request that wait for each other would wait for the server too.
                let _ = stream.set_nodelay(true);
                socket::begin_remote(stream.as_fd(), *address)?;
                Stream::Net(stream)
            }
            Address::Local(path) => {
                let socket = socket::create_local()?;
                socket::connect_local(socket.as_fd(), path)?;
                Stream::Local(socket.into())
            }
        };
        let mut places = net.places.borrow_mut();
        let free = net.free.borrow_mut().pop();
        let number = free.unwrap_or(places.len());
        if free.is_none() {
            places.push(Place::default());
        }
        let place = &mut places[number];
        *place = Place {
            turn: (place.turn + 1) & 0x3fff_ffff,
            is_taken: true,
            owner: Some(owner),
            has_input: false,
            has_room: true,
        };
        let token = UPSTREAM | u64::from(place.turn) << 32 | number as u64;
        drop(places);
        let raw = Rc::new(Raw {
            stream,
            net: Rc::clone(net),
            place: number,
            waiting: RefCell::default(),
            gone: Cell::new(0),
        });
        let safe = |safety| Box::new(Safe::new(&raw, safety, start.identity, start.slot));
        Ok(Self {
            safe: ways.safety.as_ref().map(safe),
            raw,
            token,
            interest: Interest::Nothing,
            ways: ways.clone(),
            link: None,
        })
    }
    pub fn is_safe(&self) -> bool {
        self.safe.is_some()
    }
    /// Go on with the handshake of TLS, if there is to be one. False means that more has to come
    /// first. The error is a text for the log.
    pub fn greet(&mut self) -> Result<bool, String> {
        self.safe.as_mut().map_or(Ok(true), |safe| safe.greet())
    }
    /// Send what the system had no room for. False means that some of it still waits.
    pub fn flush(&self) -> io::Result<bool> {
        self.raw.flush()
    }
    /// Take no connection for granted before the system says that there is one.
    pub fn expect(&self) {
        self.raw.place(|place| place.has_room = false);
    }
    /// The error of an attempt to connect, or whether it is still going on.
    pub fn is_connected(&self) -> io::Result<bool> {
        let error = match &self.raw.stream {
            Stream::Net(stream) => stream.take_error()?,
            Stream::Local(stream) => stream.take_error()?,
            Stream::Packet(socket) => socket.take_error()?,
            // No other server gets its requests that way.
            Stream::Quic(_) | Stream::Datagram(..) => None,
        };
        error.map_or(Ok(()), Err)?;
        Ok(self.raw.place(|place| place.has_room))
    }
    /// Watch it for this. A connection that is over would say so without an end, so one that
    /// waits for nothing is not watched at all.
    pub fn watch(&mut self, interest: Interest) -> io::Result<()> {
        let before = std::mem::replace(&mut self.interest, interest);
        if before == interest {
            return Ok(());
        }
        let (mut poller, fd) = (self.raw.net.poller.borrow_mut(), self.raw.stream.fd());
        match (before, interest) {
            (Interest::Nothing, _) => poller.add(fd, self.token, interest),
            (_, Interest::Nothing) => poller.remove(fd),
            _ => poller.change(fd, self.token, interest),
        }
    }
    /// Put up to so many bytes behind those that are in `out`.
    pub fn read(&mut self, out: &mut Vec<u8>, most: usize) -> io::Result<usize> {
        match &mut self.safe {
            Some(safe) => safe.read(out, most),
            None => {
                let read = || self.raw.stream.read_more(out, most);
                self.raw.read_by(most, read)
            }
        }
    }
    /// Whether the end came without a word of a server that has to show who it is.
    pub fn is_cut(&self) -> bool {
        self.safe.as_ref().is_some_and(|safe| safe.is_cut)
    }
    pub fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        match &mut self.safe {
            Some(safe) => safe.write(bytes),
            None => self.raw.write(bytes),
        }
    }
    /// Send so much of a file, from an offset on, without a copy of it here. With TLS there is no
    /// such way.
    pub fn send_file(&self, file: &File, at: u64, size: usize) -> io::Result<usize> {
        let fd = self.raw.stream.fd();
        let send = || events::send_file(fd, file, &mut { at }, size);
        self.raw.write_by(size, send)
    }
    /// Whether there may be something to read, the end included.
    pub fn has_input(&self) -> bool {
        let is_held = self.safe.as_ref().is_some_and(|safe| safe.has_input());
        is_held || self.raw.place(|place| place.has_input)
    }
    /// The same as `is_quiet`, by what the socket has now. The events of this turn can be older than
    /// that, and what comes behind an answer would be the answer to the next request.
    fn is_free(&mut self) -> bool {
        let ready = poll_inputs(&[self.raw.stream.fd()], 0);
        let has_input = !ready.is_ok_and(|ready| ready == [false]);
        self.raw.place(|place| place.has_input = has_input);
        self.is_quiet()
    }
    /// Whether the server said nothing since its last answer. What TLS says for itself, such as a
    /// ticket, does not count.
    fn is_quiet(&mut self) -> bool {
        if !self.has_input() {
            return true;
        }
        match self.link.take() {
            Some(mut link) => {
                let is_free = self.hear(&mut link).unwrap_or(false);
                self.link = Some(link);
                is_free
            }
            None => self.safe.as_mut().is_some_and(|safe| safe.is_quiet()),
        }
    }
    /// Take what a server of HTTP/2 says between two requests, such as a ping. False means that
    /// the connection is of no more use, as with a server that has far too much to say.
    fn hear(&mut self, link: &mut Link) -> io::Result<bool> {
        let mut left: usize = 1 << 16;
        while left > 0 {
            match self.read(link.end(), left.min(1 << 14)) {
                Ok(0) => return Ok(false),
                Ok(count) => left -= count,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => (),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => return self.flush(),
                Err(error) => return Err(error),
            }
            let mut out = Vec::new();
            link.take(&mut Vec::new(), &mut out);
            if !link.is_free() || !out.is_empty() && self.write(&out)? < out.len() {
                return Ok(false);
            }
        }
        Ok(false)
    }
    /// The address of this side.
    pub fn local(&self) -> Option<Address> {
        let address = match &self.raw.stream {
            Stream::Net(stream) => stream.local_addr().ok()?,
            Stream::Packet(socket) => socket.local_addr().ok()?,
            _ => return None,
        };
        Some(Address::Net(address))
    }
    /// Send these bytes ahead of everything else, that of TLS included.
    pub fn put_ahead(&self, bytes: &[u8]) {
        self.raw.put(bytes);
    }
    /// Say that nothing more comes, and go on with what the server sends.
    pub fn end(&mut self) {
        if let Some(safe) = &mut self.safe {
            safe.end();
            let _ = self.raw.flush();
        }
        self.raw.stream.end();
    }
    /// Give it to a client, or keep it for none.
    pub fn give(&mut self, owner: Option<u64>) {
        self.raw
            .place(|place| (place.owner, place.has_room) = (owner, true));
    }
}
/// What a write says on some systems while the connection is not there yet.
const NOT_YET: io::ErrorKind = io::ErrorKind::NotConnected;
impl Drop for Socket {
    fn drop(&mut self) {
        let _ = self.watch(Interest::Nothing);
        // The end of TLS goes out, if there is room for it.
        if self.safe.take().is_some_and(|safe| safe.is_open()) {
            let _ = self.raw.flush();
        }
        self.raw.place(|place| place.is_taken = false);
        self.raw.net.free.borrow_mut().push(self.raw.place);
    }
}

/// One server of a group.
#[derive(Clone)]
pub struct Peer {
    pub address: Address,
    pub weight: i64,
    /// How many failures within a time make it unavailable for that time.
    pub fails: u32,
    pub time: Duration,
    /// The most connections, unless that is 0.
    pub most: usize,
    pub is_backup: bool,
    pub is_down: bool,
}
impl Peer {
    pub fn new(address: Address) -> Self {
        Self {
            address,
            weight: 1,
            fails: 1,
            time: Duration::from_secs(10),
            most: 0,
            is_backup: false,
            is_down: false,
        }
    }
    /// Whether these failures make it unavailable.
    fn has_failed(&self, word: u64) -> bool {
        self.fails != 0 && word & MOST_FAILS >= MOST_FAILS.min(self.fails.into())
    }
    /// Whether the last one of these failures is so long ago that it says nothing.
    fn is_over(&self, word: u64, now: u64) -> bool {
        let failed = word >> FAILS;
        let since = u128::from(now.saturating_sub(failed));
        failed == 0 || self.time.is_zero() || since > self.time.as_millis()
    }
}
/// How a group chooses.
#[derive(Clone, Default)]
pub enum Way {
    #[default]
    Turns,
    Least,
    /// By the address of the client.
    Address,
    /// By a key. Where few keys may change their server along with the group, that is so.
    Key(Value, bool),
    /// By chance, or the one with fewer connections of two that chance gives.
    Random(bool),
}
/// The connections that stay for other requests.
#[derive(Clone)]
pub struct Keep {
    pub most: usize,
    pub requests: usize,
    pub time: Duration,
    pub timeout: Duration,
}

/// Servers that do the same.
pub struct Group {
    pub name: Vec<u8>,
    /// The port of an address that stands for itself. An upstream block has none.
    pub port: Option<u16>,
    pub peers: Vec<Peer>,
    pub way: Way,
    pub keep: Option<Keep>,
    counts: Counts,
    /// When the times in the counts begin.
    start: Instant,
    /// The requests of this worker at each server, in memory that the master has too.
    own: OnceCell<Common>,
    state: RefCell<State>,
}
#[derive(Default)]
struct State {
    /// The one that was used last is at the end.
    kept: VecDeque<Kept>,
    /// The sessions of TLS that can go on, by the server, by what they were for, and by the
    /// certificate of this side, whose file can change.
    sessions: VecDeque<(usize, Safety, Vec<u8>, Arc<Slot>)>,
}
/// How many sessions a group keeps. A name that comes from requests can make any number.
const SESSIONS: usize = 64;
/// What is known of each server: in memory of this process, or with `zone` in memory that all
/// workers have. No worker waits for another, since each change is one atomic step.
enum Counts {
    Own(Box<[AtomicU64]>),
    Shared(Common),
}
/// The words of a server.
struct Status<'a> {
    /// How far its turn is, below zero as well.
    current: &'a AtomicU64,
    /// How many failures there are, and above them the time of the last one in milliseconds.
    /// They are in one word, since two workers can see at once that the time is over.
    failures: &'a AtomicU64,
    active: &'a AtomicU64,
}
const WORDS: usize = 3;
/// The bits for the number of failures, and the most that it can be.
const FAILS: u32 = 24;
const MOST_FAILS: u64 = (1 << FAILS) - 1;
impl Counts {
    fn of(&self, number: usize) -> Status<'_> {
        let all: &[AtomicU64] = match self {
            Self::Own(words) => words,
            Self::Shared(words) => words,
        };
        let own = &all[number * WORDS..][..WORDS];
        Status {
            current: &own[0],
            failures: &own[1],
            active: &own[2],
        }
    }
}
impl Status<'_> {
    /// Count so many requests less.
    fn take_out(&self, count: u64) {
        let less = |active: u64| Some(active.saturating_sub(count));
        let _ = self.active.fetch_update(SeqCst, SeqCst, less);
    }
    /// Count a failure. True means that there are as many as make the server unavailable.
    fn fail(&self, peer: &Peer, now: u64) -> bool {
        let count = |word| {
            let before = if peer.is_over(word, now) {
                0
            } else {
                word & MOST_FAILS
            };
            now << FAILS | (before + 1).min(MOST_FAILS)
        };
        let update = |word| Some(count(word));
        let (Ok(word) | Err(word)) = self.failures.fetch_update(SeqCst, SeqCst, update);
        peer.has_failed(count(word))
    }
    /// Take the server for a request. One that failed gets one at a time, until it answers, and
    /// false means that another request was faster.
    fn claim(&self, peer: &Peer, now: u64, is_alone: bool) -> bool {
        let update = |word| {
            let is_next = peer.has_failed(word) && (is_alone || peer.is_over(word, now));
            is_next.then_some(now << FAILS | word & MOST_FAILS)
        };
        let result = self.failures.fetch_update(SeqCst, SeqCst, update);
        match result {
            Ok(_) => true,
            Err(word) => !peer.has_failed(word),
        }
    }
}
struct Kept {
    peer: usize,
    socket: Socket,
    use_: Use,
    until: Instant,
}
/// What a connection had so far.
#[derive(Clone, Copy)]
pub struct Use {
    pub since: Instant,
    pub requests: usize,
}

/// The servers that a request had, and what chooses the next one.
#[derive(Default)]
pub struct Choice {
    pub tried: Vec<usize>,
    /// The address or the key of the request.
    pub key: Vec<u8>,
}

impl Group {
    pub fn new(name: &[u8], port: Option<u16>, peers: Vec<Peer>) -> Self {
        Self {
            name: name.into(),
            port,
            counts: Counts::Own(
                (0..peers.len() * WORDS)
                    .map(|_| AtomicU64::new(0))
                    .collect(),
            ),
            start: Instant::now(),
            own: OnceCell::new(),
            state: RefCell::default(),
            peers,
            way: Way::Turns,
            keep: None,
        }
    }
    /// Let the workers that come from this process share what is known of the servers.
    pub fn share(&mut self) -> io::Result<()> {
        self.counts = Counts::Shared(Common::new(self.peers.len() * WORDS)?);
        Ok(())
    }
    /// What a worker counts here for itself, if others see it. One that is killed gives nothing
    /// up, and `max_conns` would count its requests for good.
    pub fn journal(&self) -> io::Result<Option<Common>> {
        match self.counts {
            Counts::Own(_) => Ok(None),
            Counts::Shared(_) => Common::new(self.peers.len()).map(Some),
        }
    }
    /// Begin to write it, in the worker.
    pub fn begin(&self, journal: Common) {
        let _ = self.own.set(journal);
    }
    /// Give up what a worker that is gone did not.
    pub fn take_back(&self, journal: &Common) {
        for (number, word) in journal.iter().enumerate() {
            self.counts.of(number).take_out(word.load(SeqCst));
        }
    }
    /// The time in milliseconds, which is never zero.
    fn now(&self) -> u64 {
        1 + self.start.elapsed().as_millis() as u64
    }
    /// The group that an address alone makes, with a server for each address that its name has.
    pub fn of(url: &Url, peers: Vec<Peer>) -> Self {
        Self::new(&url.host, Some(url.port()), peers)
    }
    /// Whether an address with this host and port means it.
    pub fn is(&self, url: &Url) -> bool {
        let port = url.port();
        self.name.eq_ignore_ascii_case(&url.host) && self.port.unwrap_or(port) == port
    }
    /// Take a server that this request has not had. Nothing means that none is left.
    pub fn pick(&self, choice: &mut Choice) -> Option<usize> {
        let now = self.now();
        let is_alone = self.peers.len() == 1;
        let is_left = |number: &usize| {
            let (peer, status) = (&self.peers[*number], self.counts.of(*number));
            let failures = status.failures.load(SeqCst);
            let is_failed = !is_alone && peer.has_failed(failures) && !peer.is_over(failures, now);
            !peer.is_down
                && !is_failed
                && (peer.most == 0 || status.active.load(SeqCst) < peer.most as u64)
                && !choice.tried.contains(number)
        };
        let number = loop {
            let left = (0..self.peers.len()).filter(is_left);
            let (backups, left): (Vec<_>, Vec<_>) =
                left.partition(|number| self.peers[*number].is_backup);
            let choose = |left| self.choose(&choice.key, left);
            let number = choose(&left).or_else(|| choose(&backups))?;
            // Another worker can have been faster, and then the choice begins anew.
            let (peer, status) = (&self.peers[number], self.counts.of(number));
            let most = match peer.most {
                0 => u64::MAX,
                most => most as u64,
            };
            let more = |active: u64| (active < most).then_some(active + 1);
            // One that dies between these two steps gives up one that was not its own.
            self.note(number, true);
            if status.active.fetch_update(SeqCst, SeqCst, more).is_err() {
                self.note(number, false);
            } else if status.claim(peer, now, is_alone) {
                break number;
            } else {
                self.forget(number);
            }
        };
        choice.tried.push(number);
        Some(number)
    }
    /// Say that this worker has one more request at a server, or one less.
    fn note(&self, number: usize, is_more: bool) {
        if let Some(own) = self.own.get() {
            match is_more {
                true => own[number].fetch_add(1, SeqCst),
                false => own[number].fetch_sub(1, SeqCst),
            };
        }
    }
    fn choose(&self, key: &[u8], left: &[usize]) -> Option<usize> {
        // What stands on both sides is the number of connections, each for the weight of the other.
        let load = |one: usize, other: usize| {
            let active = self.counts.of(one).active.load(SeqCst);
            u128::from(active) * self.peers[other].weight as u128
        };
        match &self.way {
            Way::Address | Way::Key(..) => self.by_key(key, left),
            Way::Least => {
                // The fewest connections for its weight.
                let is_least = |one: &&usize| {
                    let mut others = left.iter();
                    others.all(|other| load(**one, *other) <= load(*other, **one))
                };
                let least: Vec<usize> = left.iter().filter(is_least).copied().collect();
                // The others may have changed that meanwhile.
                self.turn(if least.is_empty() { left } else { &least })
            }
            Way::Random(has_two) => {
                let first = self.by_chance(left)?;
                let others: Vec<usize> = left.iter().copied().filter(|n| *n != first).collect();
                let second = has_two.then(|| self.by_chance(&others)).flatten();
                let is_less = |second: &usize| load(*second, first) < load(first, *second);
                Some(second.filter(is_less).unwrap_or(first))
            }
            Way::Turns => self.turn(left),
        }
    }
    /// Whose turn it is among some of the servers, by their weights: each gets its weight, and
    /// the one with the most gives as much as all got.
    fn turn(&self, left: &[usize]) -> Option<usize> {
        let mut best: Option<(usize, i64)> = None;
        let mut total = 0;
        for &number in left {
            let weight = self.peers[number].weight;
            total += weight;
            let current = self.counts.of(number).current;
            let current = current.fetch_add(weight as u64, SeqCst) as i64 + weight;
            if best.is_none_or(|(_, most)| current > most) {
                best = Some((number, current));
            }
        }
        let (best, _) = best?;
        self.counts.of(best).current.fetch_sub(total as u64, SeqCst);
        Some(best)
    }
    /// One of them by chance, as often as its weight says.
    fn by_chance(&self, left: &[usize]) -> Option<usize> {
        let total: i64 = left.iter().map(|number| self.peers[*number].weight).sum();
        let mut chance = RandomState::new().build_hasher();
        // The workers have the same start.
        chance.write_u32(std::process::id());
        let mut place = (chance.finish() % total.max(1) as u64) as i64;
        left.iter().copied().find(|number| {
            place -= self.peers[*number].weight;
            place < 0
        })
    }
    /// The server of a key: the same one as long as the servers that are left are the same.
    fn by_key(&self, key: &[u8], left: &[usize]) -> Option<usize> {
        if let Way::Key(_, true) = self.way {
            // Each server draws a number for the key, and the highest one has it. Without one of
            // them, only its own keys go elsewhere.
            let draw = |number: &usize| {
                let peer = &self.peers[*number];
                let name = peer.address.to_string();
                let draw = |turn: i64| mixed(&[key, name.as_bytes(), &turn.to_be_bytes()]);
                (0..peer.weight.min(1000)).map(draw).max()
            };
            return left.iter().copied().max_by_key(draw);
        }
        // The place among all, so that one that fails has no part in where the others are.
        let total: i64 = self.peers.iter().map(|peer| peer.weight).sum();
        let mut turn = 0u32;
        while !left.is_empty() {
            let own = mixed(&[&turn.to_be_bytes()[..usize::from(turn > 0) * 4], key]);
            let mut place = (own % total.max(1) as u64) as i64;
            for (number, peer) in self.peers.iter().enumerate() {
                place -= peer.weight;
                if place < 0 && left.contains(&number) {
                    return Some(number);
                }
                if place < 0 {
                    break;
                }
            }
            turn += 1;
            if turn == 1000 {
                return left.first().copied();
            }
        }
        None
    }
    /// Give up a server that `pick` gave. True means that it is unavailable from now on.
    pub fn leave(&self, number: usize, has_failed: bool) -> bool {
        self.forget(number);
        let (peer, status) = (&self.peers[number], self.counts.of(number));
        if !has_failed {
            // Most have nothing to forget, and a write would take the memory from other workers.
            if status.failures.load(SeqCst) != 0 {
                status.failures.store(0, SeqCst);
            }
            return false;
        }
        status.fail(peer, self.now()) && self.peers.len() > 1
    }
    /// Give up a server of which nothing is known.
    pub fn forget(&self, number: usize) {
        self.counts.of(number).take_out(1);
        self.note(number, false);
    }

    /// Where the session with a server is that a new connection can go on with.
    pub fn slot(
        &self,
        number: usize,
        safety: &Safety,
        own: Option<&Identity>,
    ) -> Option<Arc<Slot>> {
        if !safety.outward.reuses {
            return None;
        }
        let sessions = &mut self.state.borrow_mut().sessions;
        let shown = own.map_or(&[][..], Identity::certificate);
        let is_it = |own: &(usize, Safety, Vec<u8>, _)| {
            (own.0, &own.2[..]) == (number, shown) && own.1 == *safety
        };
        let own = match sessions.iter().position(is_it) {
            Some(place) => sessions.remove(place),
            None => None,
        };
        let own = own.unwrap_or_else(|| (number, safety.clone(), shown.into(), Arc::default()));
        let slot = Arc::clone(&own.3);
        if sessions.len() >= SESSIONS {
            sessions.pop_front();
        }
        sessions.push_back(own);
        Some(slot)
    }
    /// A connection to a server that an earlier request left, and that began in the same way.
    pub fn kept(&self, number: usize, owner: u64, ways: &Ways) -> Option<(Socket, Use)> {
        let kept = &mut self.state.borrow_mut().kept;
        loop {
            let fits = |own: &Kept| own.peer == number && own.socket.ways == *ways;
            let place = kept.iter().rposition(fits)?;
            let mut own = kept.remove(place)?;
            // Something to read is the end, or an answer that nobody asked for.
            if own.socket.is_free() {
                own.socket.give(Some(owner));
                return Some((own.socket, own.use_));
            }
        }
    }
    /// Keep a connection for another request, if this one may be. The last read left nothing there, and
    /// what comes from now on is found before anybody gets the connection.
    pub fn keep(&self, number: usize, mut socket: Socket, use_: Use) {
        let Some(keep) = &self.keep else {
            return;
        };
        let is_old = use_.since.elapsed() >= keep.time || use_.requests >= keep.requests;
        if is_old || keep.timeout.is_zero() || !socket.is_quiet() {
            return;
        }
        socket.give(None);
        if socket.watch(Interest::Read).is_err() {
            return;
        }
        let kept = &mut self.state.borrow_mut().kept;
        if kept.len() >= keep.most {
            kept.pop_front();
        }
        kept.push_back(Kept {
            peer: number,
            socket,
            use_,
            until: Instant::now() + keep.timeout,
        });
    }
    /// Close the kept connections that are over, or that waited long enough.
    pub fn sweep(&self) {
        let now = Instant::now();
        let kept = &mut self.state.borrow_mut().kept;
        kept.retain_mut(|own| own.until > now && own.socket.is_quiet());
    }
    /// When the first one of them has waited long enough.
    pub fn due(&self) -> Option<Instant> {
        self.state.borrow().kept.front().map(|own| own.until)
    }
}

/// A number that is the same for the same bytes, and as good as any other for others.
pub fn mixed(parts: &[&[u8]]) -> u64 {
    // FNV-1a, whose lowest bits need the last step.
    let bytes = parts.iter().flat_map(|part| part.iter());
    let sum = bytes.fold(0xcbf2_9ce4_8422_2325, |sum: u64, byte| {
        (sum ^ u64::from(*byte)).wrapping_mul(0x100_0000_01b3)
    });
    let sum = (sum ^ sum >> 32).wrapping_mul(0x9e37_79b9_7f4a_7c15);
    sum ^ sum >> 29
}
/// What ip_hash goes by: the first three bytes of an address of IPv4, or all of IPv6.
pub fn neighborhood(address: Option<IpAddr>) -> Vec<u8> {
    match address.map(|address| address.to_canonical()) {
        Some(IpAddr::V4(address)) => address.octets()[..3].into(),
        Some(IpAddr::V6(address)) => address.octets().into(),
        None => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn group(weights: &[i64]) -> Group {
        let peers = weights.iter().zip(1u16..).map(|(weight, port)| Peer {
            weight: *weight,
            ..Peer::new(Address::Net(([127, 0, 0, 1], port).into()))
        });
        Group::new(b"g", None, peers.collect())
    }
    fn picks(group: &Group, count: usize, key: &[u8]) -> Vec<usize> {
        let pick = || {
            let mut choice = Choice {
                key: key.into(),
                ..Choice::default()
            };
            let number = group.pick(&mut choice).unwrap();
            group.leave(number, false);
            number
        };
        (0..count).map(|_| pick()).collect()
    }

    #[test]
    fn turns_by_weight() {
        assert_eq!(picks(&group(&[3, 1]), 8, b""), [0, 0, 1, 0, 0, 0, 1, 0]);
        assert_eq!(picks(&group(&[1, 1, 1]), 4, b""), [0, 1, 2, 0]);
    }
    #[test]
    fn a_server_that_fails() {
        let mut group = group(&[1, 1, 1]);
        group.peers[2].is_backup = true;
        group.peers[0].time = Duration::ZERO;
        let mut choice = Choice::default();
        let first = group.pick(&mut choice).unwrap();
        assert!(group.leave(first, true));
        assert_eq!(group.pick(&mut choice), Some(1));
        assert!(group.leave(1, true));
        assert_eq!(group.pick(&mut choice), Some(2));
        assert_eq!(group.pick(&mut choice), None);
        // The first one gets another request in time, and the second one does not.
        std::thread::sleep(Duration::from_millis(1));
        assert_eq!(picks(&group, 3, b""), [0, 0, 0]);
    }
    #[test]
    fn the_fewest_connections() {
        let mut group = group(&[1, 2]);
        group.way = Way::Least;
        let pick = || group.pick(&mut Choice::default()).unwrap();
        let all: Vec<usize> = (0..6).map(|_| pick()).collect();
        assert_eq!(all.iter().filter(|number| **number == 1).count(), 4);
        group.forget(0);
        assert_eq!(group.pick(&mut Choice::default()), Some(0));
    }
    /// Two workers see each other's requests, and those of one that is killed are given up.
    #[test]
    fn counts_in_shared_memory() {
        let mut group = group(&[2, 1]);
        group.share().unwrap();
        for (number, peer) in group.peers.iter_mut().enumerate() {
            peer.most = number + 1;
        }
        let journal = group.journal().unwrap().unwrap();
        group.begin(Common::new(2).unwrap());
        let pick = || group.pick(&mut Choice::default());
        let mut all = [pick(), pick(), pick()];
        all.sort();
        assert_eq!(all, [Some(0), Some(1), Some(1)]);
        assert_eq!(pick(), None);
        assert_eq!(group.own.get().unwrap()[1].load(SeqCst), 2);
        journal[1].store(1, SeqCst);
        group.take_back(&journal);
        assert_eq!((pick(), pick()), (Some(1), None));
    }
    /// Of two failures at once behind an old one none gets lost, and of two requests at once only
    /// one tries a server whose time is over.
    #[test]
    fn failures_at_the_same_time() {
        let peer = Peer {
            fails: 2,
            time: Duration::from_millis(5),
            ..Peer::new(Address::Net(([127, 0, 0, 1], 1).into()))
        };
        let words = [const { AtomicU64::new(0) }; WORDS];
        let status = Status {
            current: &words[0],
            failures: &words[1],
            active: &words[2],
        };
        let both = |act: &(dyn Fn() -> bool + Sync)| {
            let start = std::sync::Barrier::new(2);
            let one = || {
                start.wait();
                act()
            };
            std::thread::scope(|scope| {
                let other = scope.spawn(one);
                [one(), other.join().unwrap()]
            })
        };
        for _ in 0..500 {
            status.failures.store(1 << FAILS | 1, SeqCst);
            let mut all = both(&|| status.fail(&peer, 10));
            all.sort();
            assert_eq!(all, [false, true]);
            let mut all = both(&|| status.claim(&peer, 20, false));
            all.sort();
            assert_eq!(all, [false, true]);
        }
    }
    #[test]
    fn servers_by_chance() {
        let mut group = group(&[3, 1, 1]);
        group.peers[2].is_down = true;
        group.way = Way::Random(false);
        let all = picks(&group, 4000, b"");
        let count = all.iter().filter(|number| **number == 0).count();
        assert!(
            (2700..3300).contains(&count) && !all.contains(&2),
            "{count}"
        );
        // Of two that are there, it is always the one with fewer connections for its weight.
        group.way = Way::Random(true);
        let all: Vec<_> = (0..8).map(|_| group.pick(&mut Choice::default())).collect();
        assert_eq!(all.iter().filter(|one| **one == Some(0)).count(), 6);
    }
    /// A key keeps its server, and with `consistent` most of them do when one server goes.
    #[test]
    fn servers_of_keys() {
        for is_consistent in [false, true] {
            let make = |weights: &[i64]| {
                let mut group = group(weights);
                group.way = Way::Key(Value::default(), is_consistent);
                group
            };
            let (all, fewer) = (make(&[1, 1, 2]), make(&[1, 1]));
            let mut counts = [0; 3];
            let mut moved = 0;
            for key in 0..1000u32 {
                let key = key.to_string();
                let [one, same] = picks(&all, 2, key.as_bytes())[..] else {
                    unreachable!()
                };
                assert_eq!(one, same);
                counts[one] += 1;
                moved += usize::from(one != 2 && picks(&fewer, 1, key.as_bytes())[0] != one);
            }
            assert!(
                counts[2] > 400 && counts[0] > 180 && counts[1] > 180,
                "{counts:?}"
            );
            // The other way may move any key.
            assert!(moved == 0 || !is_consistent, "{moved}");
        }
    }
}
