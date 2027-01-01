//! QUIC below HTTP/3: its sockets, its connections, and how a datagram gets to the worker that
//! has its connection.
//!
//! Each connection ID that a client has from here holds the number of a worker (bu_quic::server
//! says how), and each worker has a box, which is one end of a pair of Unix sockets. A worker
//! that gets a datagram for another one puts it into the box of that one. So it does not matter
//! to which worker the system gives a datagram: not after a client moved to another address, not
//! after a reload, while the workers of before finish what they have, and not on a system that
//! knows no better than to give all datagrams to one socket.
use crate::{
    conf::{Config, Extent, Settings},
    listen::{Address, Listener},
    log::failure,
    serve::as_path,
    tls::Choice,
};
use bu_cipher::{hash, hmac, random};
use bu_http3::server::{Event, Failure, Limits, Server, PLAIN};
use bu_quic::{
    server::{First, Host, Names, Secrets},
    Fault, Way,
};
use bu_sys::{udp, Common};
use std::{
    cell::{Cell, RefCell},
    fs, io,
    io::Read,
    net::{Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV6, UdpSocket},
    os::unix::net::UnixDatagram,
    rc::Rc,
    sync::atomic::Ordering::SeqCst,
    time::{Duration, Instant},
};

/// The largest datagram that a client may send. One fits into a box of any system along with
/// where it came from.
pub const LARGEST: usize = 1500;
/// How many datagrams go to the system at once.
const BATCH: usize = 64;

/// What the secrets of a server come from.
#[derive(PartialEq)]
pub struct Seed(Vec<u8>);
impl Seed {
    pub fn new() -> io::Result<Self> {
        random::<32>().map(|seed| Self(seed.into()))
    }
    /// That of quic_host_key, which can be any file.
    pub fn read(path: &[u8]) -> Result<Self, String> {
        let mut file = Vec::new();
        let result = fs::File::open(as_path(path)).and_then(|own| {
            // A device has no end.
            own.take(1 << 16).read_to_end(&mut file)
        });
        result.map_err(|error| failure("open()", path, &error))?;
        let seed = hash(256, &file);
        bu_sys::wipe(&mut file);
        match file.is_empty() {
            true => Err(format!("\"{}\" zero key size", crate::log::shown(path))),
            false => Ok(Self(seed)),
        }
    }
    fn part(&self, name: &[u8]) -> Vec<u8> {
        hmac(256, &self.0, name)
    }
}
impl Drop for Seed {
    fn drop(&mut self) {
        bu_sys::wipe(&mut self.0);
    }
}

/// The boxes of the workers of one configuration.
pub struct Boxes {
    /// The number of the first of these workers among all since the server started.
    base: u16,
    /// Where each worker reads, and where the others write.
    pairs: RefCell<Vec<(Option<UnixDatagram>, UnixDatagram)>>,
    /// For each listener of the configuration, whether the workers of another one look after its
    /// sockets now.
    passed: Common,
}
/// What became of a datagram for another worker.
#[derive(PartialEq)]
enum Handed {
    Gone,
    /// Its worker is, or comes later than this one.
    Lost,
    /// There is no such worker any more.
    Dead,
}
impl Boxes {
    pub fn new(base: u16, workers: usize, listeners: usize) -> io::Result<Self> {
        /// How many bytes may wait for a worker that is busy.
        const ROOM: i32 = 1 << 20;
        let pair = |_| {
            let (inner, outer) = UnixDatagram::pair()?;
            inner.set_nonblocking(true)?;
            outer.set_nonblocking(true)?;
            use bu_sys::socket::{set, Setting};
            use std::os::fd::AsFd;
            // Less room only loses datagrams sooner.
            let _ = set(inner.as_fd(), Setting::ReceiveBuffer, ROOM);
            let _ = set(outer.as_fd(), Setting::SendBuffer, ROOM);
            Ok((Some(inner), outer))
        };
        Ok(Self {
            base,
            pairs: RefCell::new((0..workers).map(pair).collect::<io::Result<_>>()?),
            passed: Common::new(listeners.max(1))?,
        })
    }
    /// The number of the first worker behind these.
    pub fn next(&self) -> u16 {
        self.base.wrapping_add(self.pairs.borrow().len() as u16)
    }
    /// Say that the workers of another configuration look after the sockets of a listener.
    pub fn pass(&self, listener: usize) {
        self.passed[listener].store(1, SeqCst);
    }
    fn is_passed(&self, listener: usize) -> bool {
        self.passed[listener].load(SeqCst) != 0
    }
    fn post(&self, number: u16, letter: &[u8]) -> Option<Handed> {
        let pairs = self.pairs.borrow();
        let (_, outer) = pairs.get(usize::from(number.wrapping_sub(self.base)))?;
        Some(match outer.send(letter) {
            Ok(_) => Handed::Gone,
            // It is not lost for good: its sender takes care of that.
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => Handed::Lost,
            Err(error) if error.raw_os_error() == Some(NO_ROOM) => Handed::Lost,
            Err(_) => Handed::Dead,
        })
    }
}
/// ENOBUFS.
const NO_ROOM: i32 = if cfg!(any(target_os = "linux", target_os = "breenix")) {
    105
} else {
    55
};

/// What one worker has to do with boxes. One without a master has none.
pub struct Mail {
    own: Rc<Boxes>,
    worker: usize,
    /// Those of the workers of before.
    before: Vec<Rc<Boxes>>,
    letter: Vec<u8>,
}
impl Mail {
    /// The box of this worker stays open for it alone.
    pub fn new(own: Rc<Boxes>, worker: usize, before: Vec<Rc<Boxes>>) -> Self {
        for (number, pair) in own.pairs.borrow_mut().iter_mut().enumerate() {
            if number != worker {
                pair.0 = None;
            }
        }
        for boxes in &before {
            boxes
                .pairs
                .borrow_mut()
                .iter_mut()
                .for_each(|pair| pair.0 = None);
        }
        Self {
            own,
            worker,
            before,
            letter: Vec::new(),
        }
    }
    /// The number that the connection IDs of this worker have.
    pub fn number(&self) -> u16 {
        self.own.base.wrapping_add(self.worker as u16)
    }
    pub fn is_passed(&self, listener: usize) -> bool {
        self.own.is_passed(listener)
    }
    /// Do something with the end where this worker reads.
    pub fn with<T>(&self, act: impl FnOnce(&UnixDatagram) -> T) -> Option<T> {
        let pairs = self.own.pairs.borrow();
        pairs[self.worker].0.as_ref().map(act)
    }
    /// The worker for a client that nobody knows yet, by the ID that it made up. All that it
    /// sends to begin with goes there.
    fn choose(&self, id: &[u8]) -> u16 {
        let sum = id.iter().fold(0u32, |sum, byte| {
            sum.wrapping_mul(31).wrapping_add((*byte).into())
        });
        let count = self.own.pairs.borrow().len().max(1) as u32;
        self.own.base.wrapping_add((sum % count) as u16)
    }
    /// Give a datagram that came to a listener to the worker with this number.
    fn hand_on(&mut self, number: u16, address: SocketAddr, way: Way, datagram: &[u8]) -> Handed {
        self.letter.clear();
        write_address(&mut self.letter, address);
        write_address(&mut self.letter, way.peer);
        let local = way.local.map(|local| SocketAddr::new(local, 1));
        write_address(
            &mut self.letter,
            local.unwrap_or((Ipv4Addr::UNSPECIFIED, 0).into()),
        );
        self.letter.extend(datagram);
        let mut all = std::iter::once(&self.own).chain(&self.before);
        let handed = all.find_map(|boxes| boxes.post(number, &self.letter));
        let is_later = number.wrapping_sub(self.own.base) < 1 << 15;
        handed.unwrap_or(match is_later {
            true => Handed::Lost,
            false => Handed::Dead,
        })
    }
}
/// The bytes of an address in a letter.
const PLACE: usize = 22;
fn write_address(out: &mut Vec<u8>, address: SocketAddr) {
    let (ip, scope) = match address {
        SocketAddr::V4(own) => (own.ip().to_ipv6_mapped(), u32::MAX),
        SocketAddr::V6(own) => (*own.ip(), own.scope_id()),
    };
    out.extend(ip.octets());
    out.extend(address.port().to_be_bytes());
    out.extend(scope.to_be_bytes());
}
fn read_address(bytes: &[u8; PLACE]) -> SocketAddr {
    let number = |at: usize| u16::from_be_bytes([bytes[at], bytes[at + 1]]);
    let ip = Ipv6Addr::from(std::array::from_fn::<u8, 16, _>(|at| bytes[at]));
    let scope = u32::from(number(18)) << 16 | u32::from(number(20));
    match ip.to_ipv4_mapped().filter(|_| scope == u32::MAX) {
        Some(ip) => (ip, number(16)).into(),
        None => SocketAddrV6::new(ip, number(16), 0, scope).into(),
    }
}
/// Take a letter apart: the listener, the way of the datagram, and the datagram.
pub fn open_letter(letter: &mut [u8]) -> Option<(SocketAddr, Way, &mut [u8])> {
    let (head, datagram) = letter.split_at_mut_checked(3 * PLACE)?;
    let [listener, peer, local] =
        std::array::from_fn(|at| head[at * PLACE..].first_chunk().map(read_address));
    let local = local?;
    let way = Way {
        peer: peer?,
        local: (local.port() != 0).then(|| local.ip()),
    };
    Some((listener?, way, datagram))
}

/// A socket where datagrams come and go, and the server there.
pub struct Port {
    pub socket: Rc<UdpSocket>,
    pub config: Rc<Config>,
    /// Its listener in that configuration.
    pub number: usize,
    pub address: SocketAddr,
    host: Host,
    /// Whether the system may cut what goes out into datagrams (quic_gso).
    cuts: bool,
    /// Whether the system gives all datagrams of one client to one worker.
    is_steady: bool,
    /// Whether it takes no more clients.
    pub is_ending: Cell<bool>,
    /// Buffers that no datagram is in.
    spare: RefCell<Vec<Vec<u8>>>,
}
/// Where a datagram without a connection goes.
pub enum Next {
    /// Somebody else has it, or it is not worth an answer.
    Nothing,
    /// The client is here now.
    Accept(Box<Line>),
}
impl Port {
    pub fn new(
        config: &Rc<Config>,
        number: usize,
        socket: Rc<UdpSocket>,
        mail: Option<&Mail>,
    ) -> Option<Self> {
        let listener = &config.listeners[number];
        let site = &listener.sites[0];
        let settings = config.settings(site.default_server());
        let Address::Net(address) = site.address else {
            return None;
        };
        let own = &config.memory.quic;
        let seed = settings.quic_host_key.as_ref().unwrap_or(own);
        let mut key = [0; 16];
        // The number of a worker counts for all addresses, and so does this.
        key.copy_from_slice(&own.part(b"names")[..16]);
        let has_flows = cfg!(any(target_os = "linux", target_os = "breenix"));
        Some(Self {
            socket,
            config: Rc::clone(config),
            number,
            address,
            host: Host {
                names: Names::new(&key),
                secrets: Secrets::new(&seed.part(b"secrets")),
                worker: mail.map_or(0, Mail::number),
                retries: settings.quic_retry,
                limits: limits(&settings),
                version: 1,
            },
            cuts: settings.quic_gso,
            is_steady: !listener.is_shared() && has_flows,
            is_ending: Cell::new(false),
            spare: RefCell::default(),
        })
    }
    /// Give a datagram without a connection here to the worker that it is for, if that is
    /// another one. False means that it is for this one, or that nobody has any use for it.
    pub fn pass_on(&self, mail: &mut Option<Mail>, way: Way, datagram: &[u8]) -> bool {
        let (Some(mail), Some(id)) = (mail, bu_quic::server::target(datagram)) else {
            return false;
        };
        let number = match self.host.names.worker(id) {
            Some(number) => number,
            None if self.is_steady || !bu_quic::server::begins(datagram) => return false,
            None => mail.choose(id),
        };
        number != mail.number() && mail.hand_on(number, self.address, way, datagram) != Handed::Dead
    }
    /// Take a datagram that no connection has.
    pub fn meet(self: &Rc<Self>, way: Way, datagram: &mut [u8]) -> io::Result<Next> {
        let first = bu_quic::server::target(datagram).map(<[u8]>::to_vec);
        let met = match self.is_ending.get() {
            true => self.host.turn_away(datagram),
            false => self.host.meet(Instant::now(), datagram, way)?,
        };
        Ok(match met {
            First::Reply(datagram) => {
                let _ = udp::send(&self.socket, (way.peer, way.local), &[datagram], false);
                Next::Nothing
            }
            First::Nothing => Next::Nothing,
            First::Accept(connection) => {
                let mut names: Vec<_> = connection.names().map(<[u8]>::to_vec).collect();
                // Until the client knows another one, it uses the one that it made up.
                names.extend(first.filter(|first| !names.contains(first)));
                let settings = self.settings();
                let (count, size) = settings.large_client_header_buffers;
                let least = |size: usize| u32::try_from(size).unwrap_or(u32::MAX);
                let limits = Limits {
                    streams: least(settings.http3_max_concurrent_streams),
                    window: least(settings.http3_stream_buffer_size),
                    field: size,
                    fields: size.saturating_mul(count),
                };
                let (own, terms) = (connection.parameters(), connection.terms());
                let tls = bu_tls::server::Server::over_quic(own, terms);
                let mut server = Server::new(*connection, limits);
                if !matches!(settings.lingering_close, Extent::Off) {
                    server.lingers = settings.lingering_time;
                }
                Next::Accept(Box::new(Line {
                    tls,
                    server,
                    port: Rc::clone(self),
                    ready: Vec::new(),
                    way,
                    later: None,
                    is_over: false,
                    has_begun: false,
                    made: names.clone(),
                    gone: Vec::new(),
                    names,
                }))
            }
        })
    }
    fn settings(&self) -> Rc<Settings> {
        let site = &self.config.listeners[self.number].sites[0];
        self.config.settings(site.default_server())
    }
}
fn limits(settings: &Settings) -> bu_quic::Limits {
    /// How long a client stays that no other time counts for.
    const IDLE: Duration = Duration::from_secs(60);
    let idle = settings.keepalive_timeout.0;
    bu_quic::Limits {
        idle: if idle.is_zero() { IDLE } else { idle },
        streams: settings.http3_max_concurrent_streams as u64,
        window: settings.http3_stream_buffer_size as u64,
        ids: settings.quic_active_connection_id_limit.max(2) as u64,
        largest: LARGEST as u64,
    }
}
/// The ports of a worker under a configuration.
pub fn ports(config: &Rc<Config>, worker: usize, mail: Option<&Mail>) -> Vec<Rc<Port>> {
    let workers = config.main.workers();
    let own = |(number, listener): (usize, &Listener)| {
        let sockets = listener.ports(worker, workers).into_iter();
        let ports = sockets.filter_map(|socket| Port::new(config, number, socket, mail));
        ports.map(Rc::new).collect::<Vec<_>>()
    };
    config.listeners.iter().enumerate().flat_map(own).collect()
}

/// How far the handshake is.
#[derive(Clone, Copy)]
pub enum Greeting {
    Wait,
    Over,
    Failed(&'static str),
}
/// A connection over QUIC.
pub struct Line {
    pub server: Server,
    tls: bu_tls::server::Server,
    port: Rc<Port>,
    /// The datagrams that go out next, and where to.
    ready: Vec<Vec<u8>>,
    way: Way,
    /// When the system may have room for them, if it had none.
    later: Option<Instant>,
    is_over: bool,
    has_begun: bool,
    /// Its connection IDs, those of them that the worker does not know yet, and those that count
    /// no longer.
    names: Vec<Vec<u8>>,
    pub made: Vec<Vec<u8>>,
    pub gone: Vec<Vec<u8>>,
}
impl Line {
    pub fn agreed(&self) -> &bu_tls::server::Agreed {
        &self.tls.agreed
    }
    pub fn receive(&mut self, way: Way, datagram: &mut [u8]) {
        let (connection, now) = (&mut self.server.connection, Instant::now());
        connection.receive_by(now, datagram, Some(way));
        // Many can come at once, and the answers to them go out together.
        if self.has_begun && connection.owes() && self.ready.len() < BATCH {
            self.write(now);
        }
    }
    /// All connection IDs by which the worker finds it.
    pub fn names(&self) -> &[Vec<u8>] {
        &self.names
    }
    /// Where the client has shown to be.
    pub fn peer(&self) -> SocketAddr {
        self.server
            .connection
            .way()
            .map_or(self.way.peer, |way| way.peer)
    }
    pub fn fault(&self) -> Option<Fault> {
        self.server.connection.fault()
    }
    pub fn has_begun(&self) -> bool {
        self.has_begun
    }
    /// Whether the last `greet` or one before it said that the handshake is over.
    pub fn is_over(&self) -> bool {
        self.is_over
    }
    /// Whether the client sent data ahead of the handshake, which is not over.
    pub fn is_early(&self) -> bool {
        self.server.connection.is_early()
    }
    /// Go on with the handshake. With early data it counts as over before that, and still goes on.
    pub fn greet(&mut self, choice: &Choice<'_>) -> Greeting {
        let connection = &mut self.server.connection;
        connection.tick(Instant::now());
        if connection.complete() {
            return Greeting::Over;
        }
        while let Some((level, data)) = connection.crypto() {
            match self.tls.read(level, &data, choice) {
                Ok(events) => {
                    let now = Instant::now();
                    events
                        .into_iter()
                        .for_each(|event| connection.apply(now, event));
                }
                Err(failure) => {
                    /// What an alert of TLS becomes (RFC 9001 section 4.8).
                    const ALERT: u64 = 0x100;
                    connection.refuse(ALERT + u64::from(failure.0));
                    return Greeting::Failed(failure.1);
                }
            }
        }
        self.is_over |= connection.complete() || connection.is_early();
        match self.is_over {
            true => Greeting::Over,
            false => Greeting::Wait,
        }
    }
    /// Whether the client speaks HTTP/0.9, as only tests do.
    pub fn is_plain(&self) -> bool {
        self.agreed().protocol.as_deref() == Some(PLAIN)
    }
    /// The handshake is over, and requests come.
    pub fn begin(&mut self) -> Result<(), Failure> {
        self.has_begun = true;
        let is_plain = self.is_plain();
        self.server.begin(is_plain)
    }
    pub fn take(&mut self, events: &mut Vec<Event>) -> Result<(), Failure> {
        match self.has_begun {
            true => self.server.take(events),
            false => Ok(()),
        }
    }
    /// When to go on even if the client says nothing.
    pub fn wake(&self) -> Option<Instant> {
        // While the system has no room, nothing that is due can go out.
        self.later.or_else(|| self.server.connection.wake())
    }
    /// Whether the client has all that it is to get.
    pub fn is_settled(&self) -> bool {
        self.server.is_settled()
    }

    /// Send what may go now. False means that something waits, for the client or for the system.
    pub fn flush(&mut self) -> bool {
        self.tend();
        self.later = None;
        loop {
            let now = Instant::now();
            while self.ready.len() < BATCH && self.write(now) {}
            let is_full = self.ready.len() >= BATCH;
            if !self.post() {
                return false;
            }
            if !is_full {
                return self.server.connection.waiting(u8::MAX) == 0;
            }
        }
    }
    /// Make the next datagram, if one may go now.
    fn write(&mut self, now: Instant) -> bool {
        let connection = &mut self.server.connection;
        let mut datagram = self.port.spare.borrow_mut().pop().unwrap_or_default();
        if !connection.send(now, &mut datagram) {
            self.port.spare.borrow_mut().push(datagram);
            return false;
        }
        let way = connection.to().unwrap_or(self.way);
        if way != self.way && !self.post() {
            // One that may get lost at any time does so now.
            self.ready.clear();
        }
        self.way = way;
        self.ready.push(datagram);
        true
    }
    /// Give the system what is ready. False means that it has no room for all of it.
    fn post(&mut self) -> bool {
        /// How long it can take until there is some.
        const PAUSE: Duration = Duration::from_millis(1);
        let (way, port) = ((self.way.peer, self.way.local), &self.port);
        let sent = udp::send(&port.socket, way, &self.ready, port.cuts);
        let count = sent.unwrap_or(self.ready.len());
        port.spare.borrow_mut().extend(self.ready.drain(..count));
        if self.ready.is_empty() {
            return true;
        }
        self.later = Some(Instant::now() + PAUSE);
        false
    }
    /// Look after the connection IDs.
    fn tend(&mut self) {
        let connection = &mut self.server.connection;
        // Without a new one the client goes on with those that it has.
        let made = self.port.host.tend(connection).unwrap_or_default();
        self.names.extend(made.iter().cloned());
        self.made.extend(made);
        while let Some(name) = connection.gone() {
            self.names.retain(|own| *own != name);
            self.gone.push(name);
        }
    }
}
/// A client that is told so does not have to wait until it gives up.
impl Drop for Line {
    fn drop(&mut self) {
        /// H3_NO_ERROR of RFC 9114 section 8.1.
        const NO_ERROR: u64 = 0x100;
        self.server.connection.close(NO_ERROR, true);
        self.ready.clear();
        self.flush();
    }
}

#[test]
fn letters() {
    let address = |text: &str| -> SocketAddr { text.parse().unwrap() };
    let scoped = SocketAddr::from(SocketAddrV6::new("fe80::1".parse().unwrap(), 5, 0, 7));
    for (listener, peer, local) in [
        (address("0.0.0.0:443"), address("192.0.2.1:5"), None),
        (address("[::]:443"), scoped, Some("fe80::2")),
        (
            address("[::]:443"),
            address("[::ffff:1.2.3.4]:9"),
            Some("::ffff:4.3.2.1"),
        ),
        (
            address("127.0.0.1:1"),
            address("127.0.0.1:2"),
            Some("127.0.0.3"),
        ),
    ] {
        let local: Option<std::net::IpAddr> = local.map(|text| text.parse().unwrap());
        let way = Way { peer, local };
        let boxes = Rc::new(Boxes::new(65535, 2, 1).unwrap());
        assert_eq!(boxes.next(), 1);
        let mut first = Mail::new(Rc::clone(&boxes), 0, Vec::new());
        assert_eq!(first.number(), 65535);
        // The one that would read there is not this one.
        assert!(first.hand_on(0, listener, way, b"some") == Handed::Dead);
        assert!(first.hand_on(65535, listener, way, b"some") == Handed::Gone);
        assert!(first.hand_on(1, listener, way, b"some") == Handed::Lost);
        assert!(first.hand_on(60000, listener, way, b"some") == Handed::Dead);
        let mut room = [0; LARGEST + 100];
        let size = first.with(|own| own.recv(&mut room)).unwrap().unwrap();
        let (to, came, datagram) = open_letter(&mut room[..size]).unwrap();
        assert_eq!((to, came, &datagram[..]), (listener, way, &b"some"[..]));
    }
    assert!(open_letter(&mut [0; 65]).is_none());
}
