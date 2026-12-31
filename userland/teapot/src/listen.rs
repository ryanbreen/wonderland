//! The addresses of listen, and the sockets that wait there.
use crate::{conf::World, log::cause, names::ServerNames, owned::Owned, quic::Port, tls, units};
use bu_sys::{
    shell,
    socket::{self, Kind, Setting},
    udp,
};
use std::{
    cell::{Cell, RefCell},
    ffi::OsStr,
    fmt, fs, io,
    net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket},
    os::{
        fd::{AsFd, BorrowedFd, OwnedFd},
        unix::{
            ffi::OsStrExt,
            fs::PermissionsExt,
            net::{UnixListener, UnixStream},
        },
    },
    path::PathBuf,
    rc::Rc,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Address {
    Net(SocketAddr),
    Local(PathBuf),
}
impl fmt::Display for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Net(address) => address.fmt(f),
            Self::Local(path) => write!(f, "unix:{}", path.display()),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Options {
    pub backlog: Option<i32>,
    pub receive: Option<i32>,
    pub send: Option<i32>,
    pub reuse_port: bool,
    pub only_six: Option<bool>,
    /// Off, or on with the idle time, the interval, and the count, zero for the system's own.
    pub keep_alive: Option<Option<[i32; 3]>>,
    pub deferred: bool,
    pub fast_open: Option<i32>,
    /// Whether the address gets a socket of its own beside the one for all addresses.
    pub own: bool,
}

/// One listen directive.
pub struct Listen {
    pub addresses: Vec<Address>,
    pub options: Options,
    pub is_default: bool,
    pub has_tls: bool,
    pub has_h2: bool,
    pub is_quic: bool,
    pub is_datagram: bool,
    pub is_proxied: bool,
}

/// The servers at one address, the first of which is the one for names that nobody has.
pub struct Site {
    /// The block that its servers are in.
    pub world: World,
    pub address: Address,
    pub options: Options,
    pub servers: Vec<usize>,
    pub default: Option<usize>,
    pub names: ServerNames<usize>,
    /// Whether its clients begin with TLS, and what they get then.
    pub has_tls: bool,
    pub tls: Option<tls::Table>,
    /// Whether all its servers speak HTTP/2, whatever they say themselves.
    pub has_h2: bool,
    /// Whether it is for QUIC, over UDP. Another site can have the same address over TCP.
    pub is_quic: bool,
    /// Whether it is for datagrams, each client of which has a session of its own.
    pub is_datagram: bool,
    /// Whether each connection begins with a header that says whose it is.
    pub is_proxied: bool,
}
impl Site {
    pub fn default_server(&self) -> usize {
        self.default.unwrap_or(self.servers[0])
    }
}

pub enum Socket {
    Net(TcpListener),
    /// One for datagrams, those of QUIC or others.
    Quic(Rc<UdpSocket>),
    Local(UnixListener, Rc<Owned>),
}
impl Socket {
    pub fn fd(&self) -> BorrowedFd<'_> {
        match self {
            Self::Net(socket) => socket.as_fd(),
            Self::Quic(socket) => socket.as_fd(),
            Self::Local(socket, _) => socket.as_fd(),
        }
    }
    fn copy(&self) -> io::Result<Self> {
        Ok(match self {
            Self::Net(socket) => Self::Net(socket.try_clone()?),
            Self::Quic(socket) => Self::Quic(Rc::clone(socket)),
            Self::Local(socket, name) => Self::Local(socket.try_clone()?, Rc::clone(name)),
        })
    }
}

/// Whose a datagram is: the port and the address that it came to, and who sent it.
pub type Pair = (u16, Option<IpAddr>, SocketAddr);

/// A connection, of any kind.
pub enum Stream {
    Net(TcpStream),
    Local(UnixStream),
    /// It has no socket of its own, and its bytes go another way than through here.
    Quic(Rc<Port>),
    /// Nor has a client that sends datagrams. Here is where they come to, and whose they are.
    Datagram(Rc<UdpSocket>, SocketAddr, Option<IpAddr>),
    /// The datagrams of a server that only this side talks to.
    Packet(UdpSocket),
}
impl Stream {
    pub fn fd(&self) -> BorrowedFd<'_> {
        match self {
            Self::Net(stream) => stream.as_fd(),
            Self::Local(stream) => stream.as_fd(),
            Self::Quic(port) => port.socket.as_fd(),
            Self::Datagram(socket, ..) => socket.as_fd(),
            Self::Packet(socket) => socket.as_fd(),
        }
    }
    pub fn read(&self, bytes: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Net(stream) => io::Read::read(&mut &*stream, bytes),
            Self::Local(stream) => io::Read::read(&mut &*stream, bytes),
            Self::Packet(socket) => socket.recv(bytes),
            Self::Quic(_) | Self::Datagram(..) => Err(io::ErrorKind::WouldBlock.into()),
        }
    }
    /// Put up to so many bytes behind those that are in `out`.
    pub fn read_more(&self, out: &mut Vec<u8>, most: usize) -> io::Result<usize> {
        shell::read_more(self.fd(), out, most)
    }
    pub fn write(&self, bytes: &[u8]) -> io::Result<usize> {
        match self {
            Self::Net(stream) => io::Write::write(&mut &*stream, bytes),
            Self::Local(stream) => io::Write::write(&mut &*stream, bytes),
            Self::Packet(socket) => socket.send(bytes),
            Self::Datagram(socket, peer, local) => {
                let sent = udp::send(socket, (*peer, *local), &[bytes.to_vec()], false)?;
                match sent {
                    0 => Err(io::ErrorKind::WouldBlock.into()),
                    _ => Ok(bytes.len()),
                }
            }
            Self::Quic(_) => Err(io::ErrorKind::WouldBlock.into()),
        }
    }
    /// Say that nothing more comes, while the other end may still send.
    pub fn end(&self) {
        let _ = match self {
            Self::Net(stream) => stream.shutdown(std::net::Shutdown::Write),
            Self::Local(stream) => stream.shutdown(std::net::Shutdown::Write),
            Self::Quic(_) | Self::Datagram(..) | Self::Packet(_) => Ok(()),
        };
    }
}

/// A socket, or one for each worker, and the sites that share it.
pub struct Listener {
    /// Nothing stands for the socket of a worker that is somebody else's, or that is gone.
    pub sockets: RefCell<Vec<Option<Socket>>>,
    /// How many of them, the first ones, are those of an earlier configuration too.
    inherited: Cell<usize>,
    /// The one that is bound comes first.
    pub sites: Vec<Site>,
}
impl Listener {
    pub fn address(&self) -> &Address {
        &self.sites[0].address
    }
    pub fn is_quic(&self) -> bool {
        self.sites[0].is_quic
    }
    pub fn is_datagram(&self) -> bool {
        self.sites[0].is_datagram
    }
    pub fn world(&self) -> World {
        self.sites[0].world
    }
    /// Whether datagrams come to it, and no connections.
    fn is_udp(&self) -> bool {
        self.is_quic() || self.is_datagram()
    }
    /// Whether this one of another configuration is for the same clients.
    pub fn is_same(&self, other: &Self) -> bool {
        self.address() == other.address()
            && self.is_quic() == other.is_quic()
            && self.is_datagram() == other.is_datagram()
    }
    /// Whether some clients could come to either of the two.
    pub fn is_in_way(&self, other: &Self) -> bool {
        self.is_udp() == other.is_udp()
            && match (self.address(), other.address()) {
                (Address::Net(own), Address::Net(other)) => {
                    let is_all = own.ip().is_unspecified() || other.ip().is_unspecified();
                    own.port() == other.port()
                        && own.is_ipv4() == other.is_ipv4()
                        && (is_all || own.ip() == other.ip())
                }
                (own, other) => own == other,
            }
    }
    /// The socket for the datagrams of a worker.
    pub fn datagrams(&self, worker: usize) -> io::Result<Rc<UdpSocket>> {
        self.with(worker, |socket| match socket {
            Socket::Quic(socket) => Ok(Rc::clone(socket)),
            _ => Err(io::ErrorKind::Unsupported.into()),
        })
    }
    /// The sockets for QUIC that a worker looks after. There can be more than workers, since each
    /// one of before may have clients.
    pub fn ports(&self, worker: usize, workers: usize) -> Vec<Rc<UdpSocket>> {
        let sockets = self.sockets.borrow();
        let own = sockets.iter().enumerate().filter(|_| self.is_quic());
        let own = own.filter(|(at, _)| self.is_shared() || at % workers.max(1) == worker);
        own.filter_map(|(_, socket)| match socket {
            Some(Socket::Quic(socket)) => Some(Rc::clone(socket)),
            _ => None,
        })
        .collect()
    }
    /// Do something with the socket of a worker.
    pub fn with<T>(
        &self,
        worker: usize,
        act: impl FnOnce(&Socket) -> io::Result<T>,
    ) -> io::Result<T> {
        let sockets = self.sockets.borrow();
        match sockets.get(worker % sockets.len().max(1)) {
            Some(Some(socket)) => act(socket),
            _ => Err(io::ErrorKind::NotConnected.into()),
        }
    }
    /// Whether the workers wait at one socket.
    pub fn is_shared(&self) -> bool {
        self.sockets.borrow().len() == 1
    }
    /// Keep only the socket of this worker, where each has its own.
    pub fn keep(&self, worker: usize, workers: usize) {
        let workers = if self.is_quic() {
            workers.max(1)
        } else {
            usize::MAX
        };
        if !self.is_shared() {
            for (number, socket) in self.sockets.borrow_mut().iter_mut().enumerate() {
                if number % workers != worker {
                    *socket = None;
                }
            }
        }
    }
    /// Close the socket of a worker that is gone for good, if it had its own. The system then
    /// gives its clients to the others.
    pub fn give_up(&self, worker: usize, workers: usize) {
        let workers = if self.is_quic() {
            workers.max(1)
        } else {
            usize::MAX
        };
        if !self.is_shared() {
            for (number, socket) in self.sockets.borrow_mut().iter_mut().enumerate() {
                if number % workers == worker {
                    *socket = None;
                }
            }
        }
    }
    fn new(site: Site) -> Self {
        Self {
            sockets: RefCell::default(),
            inherited: Cell::new(0),
            sites: vec![site],
        }
    }
    /// Let clients come to the sockets of this process that `When::Later` left alone. Those of an
    /// earlier configuration listen already, and are not to change before the reload is over.
    pub fn begin(&self) -> io::Result<()> {
        let sockets = self.sockets.borrow();
        let new = sockets.iter().skip(self.inherited.get()).flatten();
        new.into_iter().try_for_each(|socket| self.listen(socket))
    }
    /// Take the sockets of an earlier configuration over for good, with the backlog of this one.
    pub fn take_over(&self) {
        let sockets = self.sockets.borrow();
        for socket in sockets.iter().take(self.inherited.take()).flatten() {
            // They listen, so there is nothing to lose if the number does not change.
            let _ = self.listen(socket);
        }
    }
    fn listen(&self, socket: &Socket) -> io::Result<()> {
        // Whatever comes to a socket of UDP waits there from the beginning.
        if self.is_udp() {
            return Ok(());
        }
        socket::set_listening(socket.fd(), backlog(&self.sites[0].options))
    }
    pub fn is_closed(&self) -> bool {
        self.sockets.borrow().is_empty()
    }
    /// Stop waiting there, as far as this process is concerned. The name of a Unix socket goes
    /// too, once no other configuration has it.
    pub fn close(&self) {
        self.sockets.borrow_mut().clear();
    }
    /// Take a connection. It does not wait for anything.
    pub fn accept(&self, worker: usize) -> io::Result<(Stream, Option<SocketAddr>)> {
        self.with(worker, |socket| match socket {
            Socket::Net(socket) => {
                let (stream, peer) = socket.accept()?;
                stream.set_nonblocking(true)?;
                Ok((Stream::Net(stream), Some(peer)))
            }
            Socket::Local(socket, _) => {
                let (stream, _) = socket.accept()?;
                stream.set_nonblocking(true)?;
                Ok((Stream::Local(stream), None))
            }
            Socket::Quic(_) => Err(io::ErrorKind::WouldBlock.into()),
        })
    }
    /// The site of a connection to LOCAL.
    pub fn site(&self, local: impl FnOnce() -> Option<IpAddr>) -> usize {
        if self.sites.len() == 1 {
            return 0;
        }
        let local = local();
        let is_there = |site: &Site| match site.address {
            Address::Net(address) => Some(address.ip()) == local,
            Address::Local(_) => false,
        };
        self.sites.iter().position(is_there).unwrap_or(0)
    }
}

/// Read ADDRESS, ADDRESS:PORT, PORT, or unix:PATH.
fn addresses(word: &[u8], has_ranges: bool) -> Result<Vec<Address>, String> {
    let shown = String::from_utf8_lossy(word);
    let fail = |what: &str| Err(format!("{what} in \"{shown}\" of the \"listen\" directive"));
    // The last port of a range stands behind the first one.
    let cut = word.iter().rposition(|byte| *byte == b'-');
    let cut = cut.filter(|at| has_ranges && *at > 0 && !word.starts_with(b"unix:"));
    if let Some((first, last)) = cut.map(|at| (&word[..at], &word[at + 1..])) {
        if !last.is_empty()
            && last.iter().all(u8::is_ascii_digit)
            && first.last().is_some_and(u8::is_ascii_digit)
        {
            let last = units::number(last).and_then(|port| u16::try_from(port).ok());
            let Some(last) = last.filter(|last| *last > 0) else {
                return fail("invalid port");
            };
            let Ok(firsts) = addresses(first, false) else {
                return fail("invalid port");
            };
            let mut all = Vec::new();
            for address in firsts {
                if let Address::Net(address) = address {
                    if address.port() > last {
                        return fail("invalid port range");
                    }
                    let ports = address.port()..=last;
                    all.extend(ports.map(|port| Address::Net((address.ip(), port).into())));
                }
            }
            return Ok(all);
        }
    }
    if let Some(path) = word.strip_prefix(b"unix:") {
        if path.is_empty() {
            return fail("no path in the unix domain socket");
        }
        if path.len() > 107 {
            return fail("too long path in the unix domain socket");
        }
        return Ok(vec![Address::Local(PathBuf::from(OsStr::from_bytes(path)))]);
    }
    let Ok(text) = std::str::from_utf8(word) else {
        return fail("invalid host");
    };
    let port =
        |text: &str| units::number(text.as_bytes()).filter(|port| (1..=65535).contains(port));
    let (host, port) = if let Some(rest) = text.strip_prefix('[') {
        let Some((host, rest)) = rest.split_once(']') else {
            return fail("invalid host");
        };
        let Ok(host) = host.parse() else {
            return fail("invalid IPv6 address");
        };
        let number = match rest.strip_prefix(':') {
            None if rest.is_empty() => Some(80),
            None => None,
            Some(text) => port(text),
        };
        let Some(number) = number else {
            return fail("invalid port");
        };
        return Ok(vec![Address::Net((IpAddr::V6(host), number as u16).into())]);
    } else if let Some((host, number)) = text.split_once(':') {
        let Some(number) = port(number) else {
            return fail("invalid port");
        };
        (host, number)
    } else if text.bytes().all(|byte| byte.is_ascii_digit()) {
        let Some(number) = port(text) else {
            return fail("invalid port");
        };
        ("*", number)
    } else {
        (text, 80)
    };
    let port = port as u16;
    match host {
        "" => fail("no host"),
        "*" => Ok(vec![Address::Net((Ipv4Addr::UNSPECIFIED, port).into())]),
        host => match bu_inet::endpoints(host.as_bytes(), port) {
            Ok(found) => {
                let mut list: Vec<Address> = Vec::new();
                for address in found.into_iter().map(Address::Net) {
                    if !list.contains(&address) {
                        list.push(address);
                    }
                }
                Ok(list)
            }
            Err(_) => fail("host not found"),
        },
    }
}

/// The words of listen, without its name, in one of the three blocks.
pub fn parse(words: &[Vec<u8>], world: World) -> Result<Listen, String> {
    let is_http = world == World::Http;
    let mut listen = Listen {
        addresses: addresses(&words[0], !is_http)?,
        options: Options::default(),
        is_default: false,
        has_tls: false,
        has_h2: false,
        is_quic: false,
        is_datagram: false,
        is_proxied: false,
    };
    // What only a stream of bytes can have.
    let mut other = None;
    let options = &mut listen.options;
    for word in &words[1..] {
        let text = String::from_utf8_lossy(word);
        let (name, value) = match text.split_once('=') {
            Some((name, value)) => (name, Some(value)),
            None => (&*text, None),
        };
        let number = || {
            let number = value.and_then(|value| units::size(value.as_bytes()));
            number.and_then(|number| i32::try_from(number).ok())
        };
        match (name, value) {
            ("udp", None) if world == World::Stream => {
                listen.is_datagram = true;
                continue;
            }
            ("default", None) if !is_http => return Err(format!("invalid parameter \"{text}\"")),
            ("default_server" | "default", None) if world != World::Mail => {
                listen.is_default = true;
                continue;
            }
            ("ssl", None) => {
                listen.has_tls = true;
                other = Some("ssl");
                continue;
            }
            ("http2", None) if is_http => {
                listen.has_h2 = true;
                other = Some("http2");
                continue;
            }
            ("quic", None) if is_http => {
                listen.is_quic = true;
                continue;
            }
            ("proxy_protocol", None) => {
                listen.is_proxied = true;
                other = Some("proxy_protocol");
                continue;
            }
            ("bind", None) => (),
            // Only these have a call for either.
            ("deferred", None) | ("fastopen", Some(_))
                if world != World::Mail
                    && !cfg!(any(target_os = "linux", target_os = "breenix")) =>
            {
                return Err(format!(
                    "the \"{name}\" parameter of the \"listen\" directive is not supported on this platform"
                ));
            }
            ("deferred", None) if world != World::Mail => {
                (options.deferred, other) = (true, Some("deferred"))
            }
            ("reuseport", None) if world != World::Mail => options.reuse_port = true,
            ("backlog", Some(_)) => {
                let number = value.and_then(|value| value.parse().ok());
                let is_whole = |number: &i32| *number > 0 || *number == -1;
                let number = number.filter(is_whole);
                options.backlog = Some(number.ok_or(format!("invalid backlog \"{text}\""))?);
                other = Some("backlog");
            }
            ("rcvbuf", Some(_)) => {
                options.receive = Some(number().ok_or(format!("invalid rcvbuf \"{text}\""))?);
            }
            ("sndbuf", Some(_)) => {
                options.send = Some(number().ok_or(format!("invalid sndbuf \"{text}\""))?);
            }
            ("fastopen", Some(_)) if world != World::Mail => {
                options.fast_open = Some(number().ok_or(format!("invalid fastopen \"{text}\""))?);
                other = Some("fastopen");
            }
            ("ipv6only", Some(value)) => {
                options.only_six = Some(match value {
                    "on" => true,
                    "off" => false,
                    _ => return Err(format!("invalid parameter \"{text}\"")),
                });
            }
            ("so_keepalive", Some(value)) => {
                other = Some("so_keepalive");
                options.keep_alive = Some(match value {
                    "on" => Some([0; 3]),
                    "off" => None,
                    _ => Some(
                        keep_alive(value)
                            .ok_or(format!("invalid so_keepalive value: \"{value}\""))?,
                    ),
                });
            }
            ("accept_filter", Some(_)) if world == World::Stream => (),
            ("setfib" | "accept_filter" | "multipath", _) if is_http => {
                return Err(format!(
                    "the \"{name}\" parameter of the \"listen\" directive is not supported"
                ));
            }
            _ => return Err(format!("invalid parameter \"{text}\"")),
        }
        options.own = true;
    }
    if let Some(name) = other.filter(|_| listen.is_quic) {
        return Err(format!(
            "\"listen\" directive \"{name}\" parameter is incompatible with \"quic\""
        ));
    }
    if let Some(name) = other.filter(|_| listen.is_datagram) {
        return Err(format!(
            "\"listen\" directive \"{name}\" parameter is incompatible with \"udp\""
        ));
    }
    if (listen.is_quic || listen.is_datagram)
        && matches!(listen.addresses[..], [Address::Local(_), ..])
    {
        let name = if listen.is_quic { "quic" } else { "udp" };
        return Err(format!(
            "the \"{name}\" parameter of the \"listen\" directive is not supported for a \
             unix domain socket"
        ));
    }
    listen.has_tls |= listen.is_quic;
    Ok(listen)
}
/// IDLE:INTERVAL:COUNT, any of which can be missing.
fn keep_alive(value: &str) -> Option<[i32; 3]> {
    let mut parts = value.split(':');
    let mut result = [0; 3];
    for (place, slot) in result.iter_mut().enumerate() {
        match parts.next()? {
            "" => (),
            part if place == 2 => *slot = part.parse().ok().filter(|count| *count > 0)?,
            part => *slot = i32::try_from(units::seconds(part.as_bytes())?).ok()?,
        }
    }
    (parts.next().is_none() && result != [0; 3]).then_some(result)
}

/// Put the sites that one socket serves together, and check that the options agree.
pub fn gather(sites: Vec<Site>) -> Vec<Listener> {
    let mut listeners: Vec<Listener> = Vec::new();
    let (wide, narrow): (Vec<Site>, Vec<Site>) = sites.into_iter().partition(
        |site| matches!(site.address, Address::Net(address) if address.ip().is_unspecified()),
    );
    for site in wide {
        listeners.push(Listener::new(site));
    }
    for site in narrow {
        let shared =
            listeners
                .iter_mut()
                .find(|listener| match (listener.address(), &site.address) {
                    (Address::Net(wide), Address::Net(address)) => {
                        !site.options.own
                            && listener.sites[0].is_quic == site.is_quic
                            && listener.sites[0].is_datagram == site.is_datagram
                            && wide.ip().is_unspecified()
                            && wide.port() == address.port()
                            && wide.is_ipv4() == address.is_ipv4()
                    }
                    _ => false,
                });
        match shared {
            Some(listener) => listener.sites.push(site),
            None => listeners.push(Listener::new(site)),
        }
    }
    listeners
}

/// When clients can come to a new socket.
#[derive(Clone, Copy, PartialEq)]
pub enum When {
    Now,
    /// Once a worker looks after it, and calls `Listener::begin`.
    Later,
    /// Never: this is a test, and only shows that the socket can be had. A server that runs may
    /// share its address with others (reuseport), and would lose the clients that came here.
    Never,
}

/// Make the sockets that no listener of before has.
pub fn open(
    listeners: &[Listener],
    before: &[Listener],
    workers: usize,
    when: When,
    tell: &dyn Fn(crate::conf::Level, &str),
) -> Result<(), String> {
    use crate::conf::Level;
    let old = |listener: &Listener| before.iter().find(|old| old.is_same(listener));
    // Each worker has a socket, unless there is one already that shares its address with none.
    // One for QUIC stays while there are clients whose datagrams the system still puts there.
    let wanted = |listener: &Listener| {
        let is_split = |listener: &Listener| listener.sites[0].options.reuse_port;
        let is_net = matches!(listener.address(), Address::Net(_));
        let count = match is_split(listener) && is_net && old(listener).is_none_or(is_split) {
            true => workers.max(1),
            false => 1,
        };
        let known = old(listener).filter(|_| listener.is_quic());
        known.map_or(count, |old| count.max(old.sockets.borrow().len()))
    };
    for listener in listeners {
        let sockets = old(listener).map(|old| old.sockets.borrow());
        for socket in sockets
            .iter()
            .flat_map(|sockets| sockets.iter().flatten())
            .take(wanted(listener))
        {
            let copy = socket.copy().map_err(|error| error.to_string())?;
            listener.sockets.borrow_mut().push(Some(copy));
        }
        listener.inherited.set(listener.sockets.borrow().len());
    }
    for _ in 0..5 {
        let mut again = false;
        for listener in listeners {
            let mut sockets = listener.sockets.borrow_mut();
            while sockets.len() < wanted(listener) {
                let address = listener.address();
                match bind(
                    address,
                    (listener.is_udp(), listener.is_quic()),
                    &listener.sites[0].options,
                    when,
                ) {
                    Ok(socket) => sockets.push(Some(socket)),
                    Err((call, error)) => {
                        let is_taken = error.kind() == io::ErrorKind::AddrInUse;
                        if is_taken && when == When::Never {
                            break;
                        }
                        let text = format!("{call} {address} failed ({})", cause(&error));
                        if !is_taken {
                            return Err(text);
                        }
                        tell(Level::Emerg, &text);
                        again = true;
                        break;
                    }
                }
            }
        }
        if !again {
            return Ok(());
        }
        tell(Level::Notice, "try again to bind() after 500ms");
        std::thread::sleep(std::time::Duration::from_millis(500));
    }
    Err("still could not bind()".into())
}

fn backlog(options: &Options) -> i32 {
    options.backlog.unwrap_or(
        match cfg!(any(target_os = "linux", target_os = "breenix")) {
            true => 511,
            false => -1,
        },
    )
}
fn bind(
    address: &Address,
    (is_udp, is_quic): (bool, bool),
    options: &Options,
    when: When,
) -> Result<Socket, (&'static str, io::Error)> {
    match address {
        Address::Local(path) => {
            let socket = UnixListener::bind(path).map_err(|error| ("bind() to", error))?;
            let name = Owned::new(path).map_err(|error| ("bind() to", error))?;
            // Whoever can reach the folder may connect.
            let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o666));
            let ready = || {
                socket::set_listening(socket.as_fd(), backlog(options))?;
                socket.set_nonblocking(true)
            };
            ready().map_err(|error| ("listen() to", error))?;
            Ok(Socket::Local(socket, Rc::new(name)))
        }
        Address::Net(address) if is_udp => {
            let fd =
                socket::create(*address, Kind::Datagram).map_err(|error| ("socket()", error))?;
            prepare(&fd, *address, options).map_err(|error| ("setsockopt()", error))?;
            let socket = UdpSocket::from(fd);
            let six = address.is_ipv6();
            // QUIC wants to know what fits into one packet.
            let whole = if is_quic {
                udp::whole(&socket, six)
            } else {
                Ok(())
            };
            whole
                .and_then(|()| udp::tell_local(&socket, six))
                .map_err(|error| ("setsockopt()", error))?;
            socket::set_local(socket.as_fd(), *address).map_err(|error| ("bind() to", error))?;
            socket
                .set_nonblocking(true)
                .map_err(|error| ("ioctl()", error))?;
            Ok(Socket::Quic(Rc::new(socket)))
        }
        Address::Net(address) => {
            let fd = socket::create(*address, Kind::Stream).map_err(|error| ("socket()", error))?;
            prepare(&fd, *address, options).map_err(|error| ("setsockopt()", error))?;
            socket::set_local(fd.as_fd(), *address).map_err(|error| ("bind() to", error))?;
            if when == When::Now {
                socket::set_listening(fd.as_fd(), backlog(options))
                    .map_err(|error| ("listen() to", error))?;
            }
            let socket = TcpListener::from(fd);
            socket
                .set_nonblocking(true)
                .map_err(|error| ("ioctl()", error))?;
            Ok(Socket::Net(socket))
        }
    }
}
/// TCP_DEFER_ACCEPT of tcp(7).
const DEFER: (i32, i32) = (6, 9);
fn prepare(fd: &OwnedFd, address: SocketAddr, options: &Options) -> io::Result<()> {
    let set = |setting, value| socket::set(fd.as_fd(), setting, value);
    set(Setting::ReuseAddress, 1)?;
    if options.reuse_port {
        set(Setting::ReusePort, 1)?;
    }
    if address.is_ipv6() {
        set(Setting::OnlySix, i32::from(options.only_six != Some(false)))?;
    }
    if let Some(size) = options.receive {
        set(Setting::ReceiveBuffer, size)?;
    }
    if let Some(size) = options.send {
        set(Setting::SendBuffer, size)?;
    }
    if let Some(way) = options.keep_alive {
        set(Setting::KeepAlive, i32::from(way.is_some()))?;
        let [idle, interval, count] = way.unwrap_or_default();
        for (setting, value) in [
            (Setting::KeepIdle, idle),
            (Setting::KeepInterval, interval),
            (Setting::KeepCount, count),
        ] {
            if value != 0 {
                set(setting, value)?;
            }
        }
    }
    if options.deferred {
        socket::set_bytes(fd.as_fd(), DEFER.0, DEFER.1, &1i32.to_ne_bytes())?;
    }
    if let Some(length) = options.fast_open {
        // TCP_FASTOPEN of a socket that waits is another option than that of a client.
        socket::set_bytes(fd.as_fd(), 6, 23, &length.to_ne_bytes())?;
    }
    Ok(())
}
