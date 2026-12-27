//! The servers behind this one: their groups, whose turn it is, and the connections to them.
use crate::{
    listen::{Address, Stream},
    outward::{Safe, Safety, Slot},
    proxy::Url,
    value::Value,
};
use bu_sys::{
    events::{Event, Interest, Poller},
    socket::{self, Kind, Setting},
};
use bu_tls::Identity;
use std::{
    cell::{Cell, RefCell},
    collections::VecDeque,
    io,
    net::{IpAddr, SocketAddr, TcpStream},
    os::fd::AsFd,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

/// The bit of a token that is for a connection to a server.
pub const UPSTREAM: u64 = 1 << 62;

/// What the poller watches, and what it said last of each connection to a server.
pub struct Net {
    pub poller: RefCell<Poller>,
    places: RefCell<Vec<Place>>,
    /// The places that nobody has.
    free: RefCell<Vec<usize>>,
    /// Buffers that requests are done with. Each new one would cost more than what goes in.
    spares: RefCell<Vec<Vec<u8>>>,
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
#[derive(Clone, Default, PartialEq)]
pub struct Ways {
    pub from: Option<SocketAddr>,
    pub keeps_alive: bool,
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
            Ok(count) => *count < most && *count > 0,
            Err(error) => error.kind() == io::ErrorKind::WouldBlock,
        };
        if is_all {
            self.place(|place| place.has_input = false);
        }
        result
    }
    fn write(&self, bytes: &[u8]) -> io::Result<usize> {
        if !self.place(|place| place.has_room) {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        let result = self.stream.write(bytes);
        let is_full = match &result {
            Ok(count) => *count < bytes.len(),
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
            match self.write(&waiting[self.gone.get()..]) {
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
            Address::Net(address) => {
                let stream = TcpStream::from(socket::create(*address, Kind::Stream)?);
                stream.set_nonblocking(true)?;
                if let Some(from) = ways.from {
                    socket::set_local(stream.as_fd(), from)?;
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
    /// The error of an attempt to connect, or whether it is still going on.
    pub fn is_connected(&self) -> io::Result<bool> {
        let error = match &self.raw.stream {
            Stream::Net(stream) => stream.take_error()?,
            Stream::Local(stream) => stream.take_error()?,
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
    pub fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        match &mut self.safe {
            Some(safe) => safe.write(bytes),
            None => self.raw.write(bytes),
        }
    }
    /// Whether there may be something to read, the end included.
    pub fn has_input(&self) -> bool {
        let is_held = self.safe.as_ref().is_some_and(|safe| safe.has_input());
        is_held || self.raw.place(|place| place.has_input)
    }
    /// Whether the server said nothing since its last answer. What TLS says for itself, such as a
    /// ticket, does not count.
    fn is_quiet(&mut self) -> bool {
        if !self.has_input() {
            return true;
        }
        self.safe.as_mut().is_some_and(|safe| safe.is_quiet())
    }
    /// Give it to a client, or keep it for none.
    fn give(&mut self, owner: Option<u64>) {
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
    state: RefCell<State>,
}
#[derive(Default)]
struct State {
    peers: Vec<Status>,
    /// The one that was used last is at the end.
    kept: VecDeque<Kept>,
    /// The sessions of TLS that can go on, by the server, by what they were for, and by the
    /// certificate of this side, whose file can change.
    sessions: VecDeque<(usize, Safety, Vec<u8>, Arc<Slot>)>,
}
/// How many sessions a group keeps. A name that comes from requests can make any number.
const SESSIONS: usize = 64;
#[derive(Clone, Default)]
struct Status {
    current: i64,
    fails: u32,
    failed: Option<Instant>,
    active: usize,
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
            state: RefCell::new(State {
                peers: vec![Status::default(); peers.len()],
                kept: VecDeque::new(),
                sessions: VecDeque::new(),
            }),
            peers,
            way: Way::Turns,
            keep: None,
        }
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
        let now = Instant::now();
        let mut state = self.state.borrow_mut();
        let is_alone = self.peers.len() == 1;
        let mut found = None;
        for is_backup in [false, true] {
            let is_left = |number: &usize| {
                let (peer, status) = (&self.peers[*number], &state.peers[*number]);
                let is_failed = !is_alone
                    && peer.fails != 0
                    && status.fails >= peer.fails
                    && status.failed.is_some_and(|when| now - when <= peer.time);
                peer.is_backup == is_backup
                    && !peer.is_down
                    && !is_failed
                    && (peer.most == 0 || status.active < peer.most)
                    && !choice.tried.contains(number)
            };
            let left: Vec<usize> = (0..self.peers.len()).filter(is_left).collect();
            found = match &self.way {
                Way::Address | Way::Key(..) => self.by_key(&choice.key, &left),
                Way::Least => {
                    let load = |number: &usize| state.peers[*number].active as i64;
                    // The fewest connections for its weight.
                    let is_least = |one: &&usize| {
                        left.iter().all(|other| {
                            load(one) * self.peers[*other].weight
                                <= load(other) * self.peers[**one].weight
                        })
                    };
                    let least: Vec<usize> = left.iter().filter(is_least).copied().collect();
                    turn(&self.peers, &mut state.peers, &least)
                }
                Way::Turns => turn(&self.peers, &mut state.peers, &left),
            };
            if found.is_some() {
                break;
            }
        }
        let number = found?;
        let status = &mut state.peers[number];
        status.active += 1;
        // One that failed gets one request at a time, until it answers.
        if status.fails != 0 && self.peers[number].fails <= status.fails {
            status.failed = Some(now);
        }
        choice.tried.push(number);
        Some(number)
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
        let mut state = self.state.borrow_mut();
        let (peer, status) = (&self.peers[number], &mut state.peers[number]);
        status.active = status.active.saturating_sub(1);
        if !has_failed {
            (status.fails, status.failed) = (0, None);
            return false;
        }
        let now = Instant::now();
        if status.failed.is_some_and(|when| now - when > peer.time) {
            status.fails = 0;
        }
        (status.fails, status.failed) = (status.fails.saturating_add(1), Some(now));
        self.peers.len() > 1 && peer.fails != 0 && status.fails >= peer.fails
    }
    /// Give up a server of which nothing is known.
    pub fn forget(&self, number: usize) {
        let status = &mut self.state.borrow_mut().peers[number];
        status.active = status.active.saturating_sub(1);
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
            if own.socket.is_quiet() {
                own.socket.give(Some(owner));
                return Some((own.socket, own.use_));
            }
        }
    }
    /// Keep a connection for another request, if this one may be.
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

/// Whose turn it is among some of the servers, by their weights: each gets its weight, and the
/// one with the most gives as much as all got.
fn turn(peers: &[Peer], all: &mut [Status], left: &[usize]) -> Option<usize> {
    let mut best: Option<usize> = None;
    let mut total = 0;
    for &number in left {
        total += peers[number].weight;
        all[number].current += peers[number].weight;
        if best.is_none_or(|best| all[number].current > all[best].current) {
            best = Some(number);
        }
    }
    all[best?].current -= total;
    best
}
/// A number that is the same for the same bytes, and as good as any other for others.
fn mixed(parts: &[&[u8]]) -> u64 {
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
