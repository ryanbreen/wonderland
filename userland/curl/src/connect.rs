//! The connection of a transfer: to the server or through proxies, over
//! TCP or a Unix socket, and with TLS or without.
use super::*;
use crate::request::{agent, field};
use crate::route::{Path, Proxy, Way};
use crate::transfer::{duration, sending, transport, Shared, TIME};
use crate::{meter, quic, report::Report, trace};
use bu_http::auth::Gate;
use bu_http::url::{Scheme, Url};
use bu_http::{h2, Pace, Paced, Response};
use bu_inet::{socks, Family};
use bu_sys::accounts::session::{wait_ready, Ready};
use bu_tls::{Authorities, Client, Fault, Identity, IdentityError, Trust, Version};
use std::{
    cell::{Cell, RefCell},
    ffi::OsStr,
    io::{BufRead, BufReader, ErrorKind::WouldBlock, Read, Write},
    net::{SocketAddr, TcpStream, UdpSocket},
    os::{
        fd::AsFd,
        unix::{ffi::OsStrExt, net::UnixStream},
    },
    rc::Rc,
    sync::{
        atomic::{AtomicBool, Ordering::Relaxed},
        Arc,
    },
    time::{Duration, Instant},
};

pub(crate) enum Socket {
    Tcp(TcpStream),
    Unix(UnixStream),
    /// For QUIC, which takes whole datagrams.
    Udp(UdpSocket),
}
/// What -Y and -y ask for: at least this many bytes a second, or the transfer
/// ends after this much time.
#[derive(Clone, Copy)]
struct Floor {
    least: u64,
    time: Duration,
    since: Instant,
    bytes: u64,
}
impl Floor {
    fn read(opts: &Options) -> Option<Self> {
        let (least, time) = (opts.number("speed-limit"), opts.number("speed-time"));
        if least.is_none() && time.is_none() {
            return None;
        }
        let floor = Self {
            least: least.unwrap_or(1),
            time: Duration::from_secs(time.unwrap_or(30)),
            since: Instant::now(),
            bytes: 0,
        };
        (floor.least > 0 && !floor.time.is_zero()).then_some(floor)
    }
    /// How long to wait before the next look.
    fn rest(&self) -> Duration {
        let rest = self.time.saturating_sub(self.since.elapsed());
        rest.max(Duration::from_millis(1))
    }
    /// Count some bytes, and end a transfer that was too slow for too long.
    fn count(&mut self, bytes: usize) -> io::Result<()> {
        self.bytes += bytes as u64;
        if self.since.elapsed() < self.time {
            return Ok(());
        }
        if self.bytes / self.time.as_secs() < self.least {
            return Err(io::Error::other(Slow(self.least, self.time.as_secs())));
        }
        (self.since, self.bytes) = (Instant::now(), 0);
        Ok(())
    }
}
/// The error of a transfer below that speed.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Slow(u64, u64);
impl std::fmt::Display for Slow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self(least, time) = self;
        write!(
            f,
            "Operation too slow. Less than {least} bytes/sec transferred the last {time} seconds"
        )
    }
}
impl std::error::Error for Slow {}

/// An address, or the name of a Unix socket, and its port.
type End = (Vec<u8>, u16);
fn end(address: io::Result<SocketAddr>) -> End {
    address.map_or((Vec::new(), 0), |a| (a.ip().to_string().into(), a.port()))
}

impl Socket {
    fn set_nonblocking(&self, on: bool) -> io::Result<()> {
        match self {
            Self::Tcp(tcp) => tcp.set_nonblocking(on),
            Self::Unix(unix) => unix.set_nonblocking(on),
            Self::Udp(udp) => udp.set_nonblocking(on),
        }
    }
    fn read(&self, b: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Tcp(tcp) => (&*tcp).read(b),
            Self::Unix(unix) => (&*unix).read(b),
            Self::Udp(udp) => udp.recv(b),
        }
    }
    fn write(&self, b: &[u8]) -> io::Result<usize> {
        match self {
            Self::Tcp(tcp) => (&*tcp).write(b),
            Self::Unix(unix) => (&*unix).write(b),
            Self::Udp(udp) => udp.send(b),
        }
    }
    /// Wait until there is something to read, or room to write too.
    fn wait(&self, write: bool, time: Option<Duration>) -> io::Result<()> {
        let fd = match self {
            Self::Tcp(tcp) => tcp.as_fd(),
            Self::Unix(unix) => unix.as_fd(),
            Self::Udp(udp) => udp.as_fd(),
        };
        match wait_ready(&mut [Ready::new(fd, true, write)], time) {
            Err(e) if e.kind() != io::ErrorKind::Interrupted => Err(e),
            _ => Ok(()),
        }
    }
}
/// What HTTP/2 needs to read and write at once, as `h2::Exchange` says.
#[derive(Default)]
struct Duplex {
    until: Rc<Cell<h2::Wait>>,
    /// What the socket has not taken yet. HTTP/2 adds a part of a body only
    /// when this is empty, so that and the answers to the server are all.
    queue: Vec<u8>,
}
impl Duplex {
    /// Write what the socket takes now. A failure is for the next read to
    /// report, since the server can have replied before it went away.
    fn drain(&mut self, socket: &Socket) {
        while !self.queue.is_empty() {
            match socket.write(&self.queue) {
                Ok(n) if n > 0 => drop(self.queue.drain(..n)),
                Err(e) if e.kind() == WouldBlock => return,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                _ => self.queue.clear(),
            }
        }
    }
}
#[derive(Clone)]
pub(crate) struct Connection {
    socket: Rc<Socket>,
    deadline: Rc<Cell<Option<Instant>>>,
    /// Set for HTTP/2, whose socket never blocks.
    duplex: Rc<RefCell<Option<Duplex>>>,
    floor: Rc<Cell<Option<Floor>>>,
    /// Set once another connection was faster than this new one.
    rival: Rc<RefCell<Option<Arc<AtomicBool>>>>,
    /// What %{remote_ip} and %{local_ip} print.
    pub(crate) remote: End,
    pub(crate) local: End,
}
impl Connection {
    fn new(socket: Socket, end: Option<Instant>, (remote, local): (End, End)) -> Self {
        Self {
            socket: Rc::new(socket),
            deadline: Rc::new(Cell::new(end)),
            floor: Rc::new(Cell::new(None)),
            duplex: Rc::default(),
            rival: Rc::default(),
            remote,
            local,
        }
    }
    fn tcp(stream: TcpStream, limit: Option<Instant>) -> Self {
        let ends = (end(stream.peer_addr()), end(stream.local_addr()));
        Self::new(Socket::Tcp(stream), limit, ends)
    }
    pub(crate) fn udp(socket: UdpSocket, limit: Option<Instant>) -> Self {
        let ends = (end(socket.peer_addr()), end(socket.local_addr()));
        Self::new(Socket::Udp(socket), limit, ends)
    }
    /// Take a datagram, waiting for up to this long.
    pub(crate) fn fetch(&self, b: &mut [u8], wait: Duration) -> io::Result<Option<usize>> {
        let left = self.remaining()?;
        let Socket::Udp(udp) = &*self.socket else {
            return Err(io::ErrorKind::Unsupported.into());
        };
        let floor = self.floor.get();
        let limits = left.into_iter().chain(floor.map(|floor| floor.rest()));
        let got = quic::receive(udp, b, limits.fold(wait, Duration::min))?;
        self.tally(got.unwrap_or(0))?;
        Ok(got)
    }
    pub(crate) fn post(&self, datagram: &[u8]) -> io::Result<()> {
        self.remaining()?;
        let Socket::Udp(udp) = &*self.socket else {
            return Err(io::ErrorKind::Unsupported.into());
        };
        quic::send(udp, datagram)?;
        self.tally(datagram.len())
    }
    /// Count bytes for the least speed.
    fn tally(&self, bytes: usize) -> io::Result<()> {
        if let Some(mut floor) = self.floor.get() {
            floor.count(bytes)?;
            self.floor.set(Some(floor));
        }
        Ok(())
    }
    fn remaining(&self) -> io::Result<Option<Duration>> {
        let rival = self.rival.borrow();
        if rival.as_ref().is_some_and(|rival| rival.load(Relaxed)) {
            return Err(io::Error::other(quic::Overtaken));
        }
        self.deadline
            .get()
            .map(|end| {
                end.checked_duration_since(Instant::now())
                    .filter(|v| !v.is_zero())
                    .ok_or_else(|| io::ErrorKind::TimedOut.into())
            })
            .transpose()
    }
    /// The address of the server, which a Unix socket does not have.
    pub(crate) fn peer(&self) -> io::Result<SocketAddr> {
        match &*self.socket {
            Socket::Tcp(tcp) => tcp.peer_addr(),
            Socket::Udp(udp) => udp.peer_addr(),
            Socket::Unix(_) => Err(io::ErrorKind::Unsupported.into()),
        }
    }
    /// The address of this side.
    pub(crate) fn own(&self) -> io::Result<SocketAddr> {
        match &*self.socket {
            Socket::Tcp(tcp) => tcp.local_addr(),
            Socket::Udp(udp) => udp.local_addr(),
            Socket::Unix(_) => Err(io::ErrorKind::Unsupported.into()),
        }
    }
    pub(crate) fn ends(&self) -> (End, End) {
        (self.remote.clone(), self.local.clone())
    }
    /// Take the connection that the other side opens, by the same deadline.
    pub(crate) fn accept(&self, listener: &std::net::TcpListener) -> Result<Self> {
        const WAIT: Duration = Duration::from_millis(5);
        let start = Instant::now();
        listener.set_nonblocking(true).map_err(transport)?;
        loop {
            match listener.accept() {
                Ok((stream, _)) => {
                    stream.set_nonblocking(false).map_err(transport)?;
                    let mut new = Self::tcp(stream, None);
                    new.deadline = self.deadline.clone();
                    new.floor = self.floor.clone();
                    return Ok(new);
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                Err(e) => return Err(transport(e)),
            }
            // The reference waits a minute.
            if start.elapsed() > Duration::from_secs(60) || self.remaining().is_err() {
                return Err((12, "FTP response timeout"));
            }
            std::thread::sleep(WAIT);
        }
    }
    /// Replace the time limit, which TLS and HTTP/2 can own by now.
    pub(crate) fn settle(&self, opts: &Options, deadline: Option<Instant>) {
        self.deadline.set(deadline);
        self.floor.set(Floor::read(opts));
        *self.rival.borrow_mut() = None;
    }
    /// Read and write at once from now on, for HTTP/2.
    fn duplex(&self) -> io::Result<Rc<Cell<h2::Wait>>> {
        self.socket.set_nonblocking(true)?;
        let duplex = Duplex::default();
        let until = duplex.until.clone();
        *self.duplex.borrow_mut() = Some(duplex);
        Ok(until)
    }
    /// Whether the server closed a connection that HTTP/2 uses. Anything else
    /// that waits is for HTTP/2 to read.
    fn closed(&self) -> bool {
        match &*self.socket {
            Socket::Tcp(tcp) => match tcp.peek(&mut [0]) {
                Ok(n) => n == 0,
                Err(e) => e.kind() != WouldBlock,
            },
            // Without peek, a request finds out. QUIC looks for itself.
            Socket::Unix(_) | Socket::Udp(_) => false,
        }
    }
    /// Another connection for the same transfer, as FTP needs for its data.
    pub(crate) fn beside(&self, peer: SocketAddr, timeout: Option<Duration>) -> Result<Self> {
        let left = self.remaining().map_err(transport)?;
        trace::info(&format!("  Trying {peer}..."));
        let time = left.into_iter().chain(timeout).min();
        let tcp = bu_inet::connect(peer, time).map_err(|e| match transport(e) {
            TIME => TIME,
            _ => (7, "Failed to connect"),
        })?;
        let mut new = Self::tcp(tcp, None);
        new.deadline = self.deadline.clone();
        new.floor = self.floor.clone();
        Ok(new)
    }
}
/// macOS takes no time limit for a socket whose peer is gone. Nothing waits on
/// such a socket, and what the peer sent before is still there to read.
fn limited(set: io::Result<()>) -> io::Result<()> {
    match set {
        Err(e) if e.kind() == io::ErrorKind::InvalidInput => Ok(()),
        set => set,
    }
}
impl Read for Connection {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        loop {
            let left = self.remaining()?;
            let floor = self.floor.get();
            let next = floor.map(|floor| floor.rest());
            const LOOK: Duration = Duration::from_millis(5);
            let look = self.rival.borrow().as_ref().map(|_| LOOK);
            let time = left.into_iter().chain(next).chain(look).min();
            let read = match &mut *self.duplex.borrow_mut() {
                Some(duplex) => {
                    duplex.drain(&self.socket);
                    let idle = duplex.queue.is_empty();
                    let until = duplex.until.get();
                    if idle && until == h2::Wait::Written {
                        return Err(WouldBlock.into());
                    }
                    match self.socket.read(b) {
                        Err(e) if e.kind() == WouldBlock && !(idle && until == h2::Wait::Idle) => {
                            self.socket.wait(!idle, time)?;
                            None
                        }
                        Err(e) if e.kind() == WouldBlock => return Err(e),
                        read => Some(read),
                    }
                }
                None => Some(match &*self.socket {
                    Socket::Tcp(tcp) => {
                        limited(tcp.set_read_timeout(time)).and_then(|()| (&*tcp).read(b))
                    }
                    Socket::Unix(unix) => {
                        limited(unix.set_read_timeout(time)).and_then(|()| (&*unix).read(b))
                    }
                    socket @ Socket::Udp(_) => socket.read(b),
                }),
            };
            let read = match read {
                Some(Err(e)) if look.is_some() && waits(&e) => None,
                read => read,
            };
            let Some(mut floor) = floor else {
                match read {
                    Some(read) => return read,
                    None => continue,
                }
            };
            let got = match read {
                Some(Ok(n)) => Some(n),
                Some(Err(e)) if !waits(&e) => return Err(e),
                _ => None,
            };
            floor.count(got.unwrap_or(0))?;
            self.floor.set(Some(floor));
            if let Some(n) = got {
                return Ok(n);
            }
        }
    }
}
impl Write for Connection {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        let left = self.remaining()?;
        if let Some(duplex) = &mut *self.duplex.borrow_mut() {
            const MOST: usize = 1 << 20;
            if duplex.queue.len() + b.len() > MOST {
                return Err(io::Error::other("the server reads nothing"));
            }
            duplex.queue.extend(b);
            duplex.drain(&self.socket);
            return Ok(b.len());
        }
        // The system's limit can start over each time the peer takes a little,
        // so write no more than a small piece between looks at the clock.
        let most = left.map_or(usize::MAX, |_| 16 * 1024);
        let b = &b[..b.len().min(most)];
        match &*self.socket {
            Socket::Tcp(tcp) => {
                limited(tcp.set_write_timeout(left)).and_then(|()| (&*tcp).write(b))
            }
            Socket::Unix(unix) => {
                limited(unix.set_write_timeout(left)).and_then(|()| (&*unix).write(b))
            }
            socket @ Socket::Udp(_) => socket.write(b),
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// The error of a name without an address.
pub(crate) fn unknown(name: &[u8]) -> Error {
    let name = String::from_utf8_lossy(name);
    message(6, format!("Could not resolve host: {name}"))
}

/// Which addresses -4 and -6 leave. The last of the two counts.
fn family(opts: &Options) -> Family {
    match opts.last(&["ipv4", "ipv6"]) {
        Some("ipv4") => Family::V4,
        Some(_) => Family::V6,
        None => Family::Any,
    }
}
/// Tell which entries of --resolve count.
pub(crate) fn announce(opts: &Options) {
    for entry in opts.all("resolve").filter(|entry| !entry.starts_with(b"-")) {
        let bare = entry.strip_prefix(b"+");
        let end = if bare.is_some() {
            " (non-permanent)"
        } else {
            ""
        };
        let entry = String::from_utf8_lossy(bare.unwrap_or(entry));
        trace::info(&format!("Added {entry} to DNS cache{end}"));
        if let Some(rest) = entry.strip_prefix("*:") {
            let port = rest.split(':').next().unwrap_or_default();
            trace::info(&format!("RESOLVE *:{port} using wildcard"));
        }
    }
}
/// The line of --haproxy-protocol, which tells the server who asks. It is
/// version 1 of the PROXY protocol.
fn introduce(opts: &Options, connection: &mut Connection) -> Result<()> {
    let client = opts.get("haproxy-clientip");
    if client.is_none() && !opts.has("haproxy-protocol") {
        return Ok(());
    }
    let ((to, port), (from, own)) = connection.ends();
    let line = if own == 0 {
        b"PROXY UNKNOWN\r\n".to_vec()
    } else {
        let kind: &[u8] = if to.contains(&b':') { b"TCP6" } else { b"TCP4" };
        let from = client.unwrap_or(&from);
        let ports = format!("{own} {port}\r\n");
        [b"PROXY", kind, from, &to, ports.as_bytes()].join(&b' ')
    };
    connection.write_all(&line).map_err(sending)
}
/// The addresses that --resolve gives a name. The last entry for a name or for
/// the wildcard counts, and one for the name goes before the wildcard.
fn given(opts: &Options, name: &[u8], port: u16) -> Result<Vec<SocketAddr>> {
    let (mut own, mut any) = (Vec::new(), Vec::new());
    for whole in opts.all("resolve") {
        let wrong = || {
            let entry = String::from_utf8_lossy(whole);
            message(
                49,
                format!("Couldn't parse CURLOPT_RESOLVE entry '{entry}'"),
            )
        };
        let entry = whole.strip_prefix(b"+").unwrap_or(whole);
        let removes = entry.starts_with(b"-");
        let (host, rest) = match entry.strip_prefix(b"[") {
            Some(inner) => {
                let (host, rest) = split(inner, b']');
                (host, rest.strip_prefix(b":").unwrap_or(rest))
            }
            None => split(entry.strip_prefix(b"-").unwrap_or(entry), b':'),
        };
        let (number, list) = split(rest, b':');
        let known = std::str::from_utf8(number).ok().map(str::parse::<u16>);
        if !matches!(known, Some(Ok(_))) || !removes && list.is_empty() {
            return Err(wrong());
        }
        let found = if host.eq_ignore_ascii_case(name) {
            &mut own
        } else if host == b"*" {
            &mut any
        } else {
            continue;
        };
        if number != port.to_string().as_bytes() {
            continue;
        }
        found.clear();
        if removes {
            continue;
        }
        for text in list.split(|b| *b == b',') {
            let bare = text.strip_prefix(b"[").and_then(|t| t.strip_suffix(b"]"));
            let ip = bu_inet::parse_ip(bare.unwrap_or(text)).ok_or_else(wrong)?;
            found.push(SocketAddr::new(ip, port));
        }
    }
    Ok(if own.is_empty() { any } else { own })
}
/// The addresses of a name in the order to try.
pub(crate) fn resolve(
    opts: &Options,
    shared: &Shared,
    (name, port): (&[u8], u16),
    dns: Error,
) -> Result<Vec<SocketAddr>> {
    let place = (name.to_vec(), port);
    let mut addresses = given(opts, name, port)?;
    let known = shared.names().get(&place).cloned();
    let literal = name.contains(&b':') || bu_inet::parse_ip(name).is_some();
    if known.is_some() || !addresses.is_empty() {
        let name = String::from_utf8_lossy(name);
        trace::info(&format!("Hostname {name} was found in DNS cache"));
    }
    if addresses.is_empty() {
        addresses = match known {
            Some(known) => known,
            None => {
                let found = bu_inet::endpoints(name, port).map_err(|_| dns)?;
                if !literal && trace::on() {
                    found_names(name, port, &found);
                }
                shared.names().insert(place, found.clone());
                found
            }
        };
    }
    let ordered = match family(opts) {
        Family::Any if name.eq_ignore_ascii_case(b"localhost") => Family::First6,
        family => family,
    };
    let ordered = ordered.order(&addresses);
    if ordered.is_empty() {
        // An address of the other kind is known, but no way leads there.
        return Err(if literal {
            (7, "Failed to connect")
        } else {
            dns
        });
    }
    Ok(ordered)
}
/// Tell which addresses a name has.
fn found_names(name: &[u8], port: u16, found: &[SocketAddr]) {
    let name = String::from_utf8_lossy(name);
    trace::info(&format!("Host {name}:{port} was resolved."));
    for (kind, four) in [("IPv6", false), ("IPv4", true)] {
        let own = found.iter().filter(|a| a.is_ipv4() == four);
        let own: Vec<_> = own.map(|a| a.ip().to_string()).collect();
        let own = if own.is_empty() {
            "(none)".into()
        } else {
            own.join(", ")
        };
        trace::info(&format!("{kind}: {own}"));
    }
}

/// Connect to a server or a proxy by the end of the time for connecting.
fn open(
    opts: &Options,
    shared: &Shared,
    (name, port): (&[u8], u16),
    dns: Error,
    end: Instant,
    info: &mut Report,
) -> Result<Connection> {
    let addresses = resolve(opts, shared, (name, port), dns)?;
    info.lookup += info.hop.elapsed();
    info.reached = true;
    dial(opts, (name, port), &addresses, end, info)
}
/// Connect to the first of these addresses that answers.
fn dial(
    opts: &Options,
    (name, port): (&[u8], u16),
    addresses: &[SocketAddr],
    end: Instant,
    info: &mut Report,
) -> Result<Connection> {
    let trying = |address: &SocketAddr| trace::info(&format!("  Trying {address}..."));
    trying(&addresses[0]);
    // A head start for the first address, as RFC 8305 has it. The reference's
    // is 200 ms.
    let pause = opts.number("happy-eyeballs-timeout-ms").unwrap_or(200);
    let left = end.saturating_duration_since(Instant::now());
    let ports = opts.get("local-port").and_then(crate::options::ports);
    let pause = Duration::from_millis(pause);
    let tcp = quic::against(info.rival.as_ref(), addresses, move |addresses| match ports {
        None => bu_inet::race(addresses, pause, Some(left)),
        Some((first, last)) => bound(addresses, first..=last, left),
    });
    let reached = tcp.as_ref().ok().and_then(|tcp| tcp.peer_addr().ok());
    let refused = match &tcp {
        Err(e) => super::reason(e),
        Ok(_) => "Connection refused".into(),
    };
    let late = matches!(&tcp, Err(e) if e.kind() == io::ErrorKind::TimedOut);
    // The addresses before the one that answered did not.
    for (at, address) in addresses.iter().enumerate() {
        if at > 0 {
            trying(address);
        }
        if reached == Some(*address) || late {
            break;
        }
        let (ip, port) = (address.ip(), address.port());
        let at_once = tcp.as_ref().is_err_and(|e| {
            use io::ErrorKind::{HostUnreachable, NetworkUnreachable};
            matches!(e.kind(), NetworkUnreachable | HostUnreachable)
        });
        trace::info(&if at_once {
            format!("Immediate connect fail for {ip}: Network is unreachable")
        } else {
            format!("connect to {ip} port {port} failed: {refused}")
        });
    }
    let tcp = tcp.map_err(|e| {
        info.refused = e.kind() == io::ErrorKind::ConnectionRefused;
        let (name, spent) = (String::from_utf8_lossy(name), info.spent());
        if e.kind() == io::ErrorKind::AddrInUse {
            return message(45, format!("bind failed: {}", super::reason(&e)));
        }
        if late || transport(e) == TIME {
            return TIME;
        }
        let text = "Could not connect to server";
        message(
            7,
            format!("Failed to connect to {name} port {port} after {spent} ms: {text}"),
        )
    })?;
    if opts.lacks("tcp-nodelay") {
        let _ = tcp.set_nodelay(false);
    }
    info.connect += info.hop.elapsed();
    let connection = Connection::tcp(tcp, Some(end));
    *connection.rival.borrow_mut() = info.rival.clone();
    Ok(connection)
}
/// Connect from the first of these ports that is free.
fn bound(
    addresses: &[SocketAddr],
    ports: std::ops::RangeInclusive<u16>,
    left: Duration,
) -> io::Result<TcpStream> {
    let mut last = io::Error::from(io::ErrorKind::AddrInUse);
    for address in addresses {
        for port in ports.clone() {
            match bu_sys::connect_bound(*address, port, Some(left)) {
                Err(e) if e.kind() == io::ErrorKind::AddrInUse => last = e,
                Err(e) => {
                    last = e;
                    break;
                }
                done => return done,
            }
        }
    }
    Err(last)
}

/// A Unix socket stands for whatever server the URL names.
fn local(opts: &Options, end: Instant, info: &Report) -> Option<Result<Connection>> {
    let kind = opts.last(&["unix-socket", "abstract-unix-socket"])?;
    let name = opts.get(kind)?;
    let stream = if kind == "unix-socket" {
        if name.len() > 107 {
            let text = String::from_utf8_lossy(name);
            return Some(Err(message(
                6,
                format!("Unix socket path too long: '{text}'"),
            )));
        }
        UnixStream::connect(OsStr::from_bytes(name))
    } else {
        abstracted(name)
    };
    let shown = String::from_utf8_lossy(name);
    trace::info(&format!("  Trying {shown}:0..."));
    Some(match stream {
        Ok(stream) => Ok(Connection::new(
            Socket::Unix(stream),
            Some(end),
            ((name.to_vec(), 0), (Vec::new(), 0)),
        )),
        Err(error) => {
            let why = super::reason(&error);
            trace::info(&format!("Immediate connect fail for {shown}: {why}"));
            let (host, port) = match &info.url {
                Some(url) => (String::from_utf8_lossy(&url.host), url.port),
                None => ("".into(), 0),
            };
            let spent = info.spent();
            let text = "Could not connect to server";
            Err(message(
                7,
                format!("Failed to connect to {host} port {port} after {spent} ms: {text}"),
            ))
        }
    })
}
#[cfg(target_os = "linux")]
fn abstracted(name: &[u8]) -> io::Result<UnixStream> {
    use std::os::{linux::net::SocketAddrExt, unix::net::SocketAddr};
    UnixStream::connect_addr(&SocketAddr::from_abstract_name(name)?)
}
#[cfg(not(target_os = "linux"))]
fn abstracted(_: &[u8]) -> io::Result<UnixStream> {
    Err(io::ErrorKind::Unsupported.into())
}

/// Ask a SOCKS proxy for a connection to a place.
fn ask(
    opts: &Options,
    shared: &Shared,
    proxy: &Proxy,
    (name, port): (&[u8], u16),
    stream: &mut Connection,
) -> Result<()> {
    let login = proxy.login.as_deref().map(|login| split(login, b':'));
    let literal = bu_inet::parse_ip(name).map(|ip| SocketAddr::new(ip, port));
    let named = socks::Place::Name(name, port);
    let to = match (proxy.way, literal) {
        (Way::Socks4 { names: true }, _) => named,
        (_, Some(address)) => socks::Place::Address(address),
        (Way::Socks5 { names: true }, None) => named,
        (way, None) => {
            let dns = unknown(name);
            let found = resolve(opts, shared, (name, port), dns)?;
            let four = matches!(way, Way::Socks4 { .. });
            let fits = |a: &&SocketAddr| a.is_ipv4() || !four;
            socks::Place::Address(*found.iter().find(fits).ok_or(dns)?)
        }
    };
    let old = matches!(proxy.way, Way::Socks4 { .. });
    let version = if old { 4 } else { 5 };
    let place = match to {
        socks::Place::Address(_) => "locally",
        socks::Place::Name(..) => "remotely",
    };
    let shown = String::from_utf8_lossy(name);
    trace::info(&format!(
        "SOCKS{version} connect to {shown}:{port} ({place} resolved)"
    ));
    let result = if old {
        let user = login.map(|(user, _)| user).unwrap_or_default();
        socks::four(stream, to, user)
    } else {
        // --socks5-basic asks for a login where there is one to give.
        let insist = opts.has("socks5-basic") && login.is_some();
        socks::five(stream, to, login, insist)
    };
    result.map_err(|e| match e.kind() {
        io::ErrorKind::UnexpectedEof => (97, "connection to proxy closed"),
        io::ErrorKind::Other => message(97, e.to_string()),
        _ if transport(e) == TIME => TIME,
        _ => (97, "the SOCKS proxy failed"),
    })?;
    trace::info(&format!("SOCKS{version} request granted."));
    Ok(())
}

/// Ask an HTTP proxy for a connection to the server, and return its reply's
/// header, or None if the proxy wants the login that waits in `gate` first.
fn tunnel(
    opts: &Options,
    (name, port): (&[u8], u16),
    proxy: &Proxy,
    gate: Option<&mut Gate>,
    stream: &mut Connection,
    info: &mut Report,
) -> Result<Option<Vec<u8>>> {
    let place = if name.contains(&b':') {
        let bare = split(name, b'%').0;
        [b"[", bare, format!("]:{port}").as_bytes()].concat()
    } else {
        [name, format!(":{port}").as_bytes()].concat()
    };
    let version: &[u8] = if proxy.old { b"1.0" } else { b"1.1" };
    let mut ask = [b"CONNECT ", &place[..], b" HTTP/", version, b"\r\n"].concat();
    let own = |ask: &mut Vec<u8>, name: &[u8], value: &[u8]| {
        let replaced = opts.proxy_headers.iter().any(|row| {
            let key = split(split(row, b':').0, b';').0;
            key.eq_ignore_ascii_case(name)
        });
        if replaced {
            return Ok(());
        }
        field(ask, name, value)
    };
    own(&mut ask, b"Host", &place)?;
    let mut gate = gate;
    let asked = gate.as_mut().and_then(|g| g.field(b"CONNECT", &place, b""));
    let known = asked.is_some();
    if let Some(login) = proxy.field().or(asked) {
        own(&mut ask, b"Proxy-Authorization", &login)?;
    }
    if !agent(opts).is_empty() {
        own(&mut ask, b"User-Agent", agent(opts))?;
    }
    own(&mut ask, b"Proxy-Connection", b"Keep-Alive")?;
    for row in &opts.proxy_headers {
        let (key, value) = split(row, b':');
        if !value.trim_ascii().is_empty() {
            field(&mut ask, key, value.trim_ascii())?;
        }
    }
    ask.extend(b"\r\n");
    let shown = String::from_utf8_lossy(&place);
    trace::info(&format!("Establish HTTP proxy tunnel to {shown}"));
    stream.write_all(&ask).map_err(sending)?;
    trace::asked(&ask);
    info.asked += ask.len() as u64;
    // Read no further than the header, as the server's own bytes follow it.
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let mut byte = [0];
        if head.len() == 65536 || stream.read(&mut byte).map_err(transport)? == 0 {
            return Err((56, "Proxy CONNECT aborted"));
        }
        head.push(byte[0]);
    }
    for line in head.split_inclusive(|b| *b == b'\n') {
        trace::answered(line);
    }
    info.answered += head.len() as u64;
    let reply = Response::read_raw(&mut &head[..], true, &mut Vec::new()).map_err(transport)?;
    info.tunnel = reply.status;
    trace::info("CONNECT phase completed");
    if (200..300).contains(&reply.status) {
        let status = reply.status;
        trace::info(&format!("CONNECT tunnel established, response {status}"));
        return Ok(Some(head));
    }
    let any = opts.has("proxy-anyauth");
    let gate = gate.filter(|_| reply.status == 407 && !known);
    if gate.is_some_and(|gate| gate.challenge(&reply, any).is_ok()) {
        return Ok(None);
    }
    let text = format!("CONNECT tunnel failed, response {}", reply.status);
    Err(message(56, text))
}

/// Connect to a server, and give its name too. The headers of a proxy that
/// opens a tunnel go to `headers`. The report counts a connection that opened,
/// even if what comes next fails. The time limit for connecting stays until
/// `settle`.
pub(crate) fn reach(
    opts: &Options,
    shared: &Shared,
    url: &Url,
    path: &Path,
    deadline: Option<Instant>,
    headers: &mut Vec<u8>,
    info: &mut Report,
) -> Result<(Connection, Vec<u8>)> {
    let end = limit(opts, deadline)?;
    if let Some(connection) = local(opts, end, info) {
        info.reached = true;
        info.connects += usize::from(connection.is_ok());
        return connection.map(|connection| (connection, url.host.clone()));
    }
    let (host, port) = target(opts, url, info)?;
    let server = (&host[..], port);
    let Some(first) = path.proxies.first() else {
        let stream = open(opts, shared, server, unknown(&host), end, info)?;
        info.connects += 1;
        return Ok((stream, host));
    };
    let name = String::from_utf8_lossy(&first.host);
    let dns = message(5, format!("Could not resolve proxy: {name}"));
    let mut gate = path.proxies.last().and_then(Proxy::gate);
    'fresh: loop {
        let mut stream = open(opts, shared, (&first.host, first.port), dns, end, info)?;
        info.connects += 1;
        for (at, proxy) in path.proxies.iter().enumerate() {
            let next = path.proxies.get(at + 1);
            let next = next.map_or(server, |next| (&next.host[..], next.port));
            if proxy.way != Way::Http {
                ask(opts, shared, proxy, next, &mut stream)?;
            } else if path.tunneled {
                match tunnel(opts, next, proxy, gate.as_mut(), &mut stream, info)? {
                    Some(reply) => *headers = reply,
                    // The answer goes over a connection of its own.
                    None => continue 'fresh,
                }
            }
        }
        return Ok((stream, first.host.clone()));
    }
}
/// When the time to connect is up.
fn limit(opts: &Options, deadline: Option<Instant>) -> Result<Instant> {
    let timeout = duration(opts.get("connect-timeout"))?.unwrap_or(Duration::from_secs(300));
    let end = Instant::now().checked_add(timeout).ok_or(BAD)?;
    Ok(deadline.map_or(end, |total| total.min(end)))
}
/// The name and the port to connect to for a URL.
fn target(opts: &Options, url: &Url, info: &Report) -> Result<(Vec<u8>, u16)> {
    let (host, port) = route::direct(opts, url)?;
    if (&host, port) != (&url.host, url.port) {
        let name = String::from_utf8_lossy(&host);
        if host != url.host {
            trace::info(&format!("Connecting to hostname: {name}"));
        }
        if port != url.port {
            trace::info(&format!("Connecting to port: {port}"));
        }
    }
    // The name as the user wrote it, for messages.
    let typed = crate::address::Parts::read(Some(opts), &info.effective).host;
    let same = typed.eq_ignore_ascii_case(&host);
    Ok((if same { typed } else { host }, port))
}

/// Which HTTP a request speaks. The last option that names one counts.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Speech {
    /// HTTP/2 where TLS agrees on it.
    Auto,
    One,
    /// HTTP/2 without TLS too, if the server takes an Upgrade.
    Two,
    /// HTTP/2 from the first byte.
    OnlyTwo,
    /// HTTP/3, or else the best that TLS agrees on.
    Three,
    OnlyThree,
}
impl Speech {
    pub(crate) fn read(opts: &Options) -> Self {
        let older = ["http1.0", "http1.1", "http2", "http2-prior-knowledge"];
        match opts.last(&[&older[..], &["http3", "http3-only"]].concat()) {
            None => Self::Auto,
            Some("http1.0" | "http1.1") => Self::One,
            Some("http2") => Self::Two,
            Some("http3") => Self::Three,
            Some("http3-only") => Self::OnlyThree,
            Some(_) => Self::OnlyTwo,
        }
    }
    /// What to offer in TLS (RFC 7301).
    fn protocols(self, opts: &Options) -> &'static [&'static [u8]] {
        match self {
            _ if opts.lacks("alpn") => &[],
            Self::One => &[b"http/1.1"],
            Self::OnlyTwo => &[b"h2"],
            Self::Auto | Self::Two | Self::Three | Self::OnlyThree => &[b"h2", b"http/1.1"],
        }
    }
}

/// The versions of TLS between --tlsv1.x and --tls-max. This curl has none
/// before 1.2, so an older minimum stands for that one.
fn versions(opts: &Options) -> Result<(Version, Version)> {
    let minimums = ["tlsv1", "tlsv1.0", "tlsv1.1", "tlsv1.2", "tlsv1.3"];
    let oldest = match opts.last(&minimums) {
        Some("tlsv1.3") => Version::Tls13,
        _ => Version::Tls12,
    };
    let newest = match opts.get("tls-max") {
        None | Some(b"default" | b"1.3") => Version::Tls13,
        Some(b"1.2") => Version::Tls12,
        Some(b"1.0" | b"1.1") => return Err((35, "TLS before 1.2 is unsupported")),
        Some(_) => return Err((2, "option --tls-max: is badly used here")),
    };
    if newest < oldest {
        return Err((35, "--tls-max is older than the least version of TLS"));
    }
    Ok((oldest, newest))
}

/// The file and the password of --cert, where "\:" is a colon of the name.
fn certificate(value: &[u8]) -> Vec<u8> {
    let mut name = Vec::new();
    let mut rest = value.iter().copied().peekable();
    while let Some(byte) = rest.next() {
        match byte {
            b':' => break,
            b'\\' if matches!(rest.peek(), Some(b':' | b'\\')) => name.extend(rest.next()),
            _ => name.push(byte),
        }
    }
    name
}
/// The certificate of --cert and the key of --key, which can share a file.
fn identity(opts: &Options) -> Result<Option<Identity>> {
    let Some(value) = opts.get("cert") else {
        return Ok(None);
    };
    let name = certificate(value);
    let key = opts.get("key").unwrap_or(&name);
    // The files tell what they are, so the types only have to agree.
    let unread = |name: &[u8], own: bool| {
        let shown = String::from_utf8_lossy(name);
        let kind = opts.get(if own { "cert-type" } else { "key-type" });
        let kind = String::from_utf8_lossy(kind.unwrap_or(b"PEM"));
        let text = if own {
            format!("could not load {kind} client certificate from {shown}")
        } else {
            format!("unable to set private key file: '{shown}' type {kind}")
        };
        message(58, text)
    };
    let read = |name: &[u8], own: bool| {
        let kind = opts.get(if own { "cert-type" } else { "key-type" });
        let kind = kind.unwrap_or(b"PEM");
        let der = match &kind.to_ascii_uppercase()[..] {
            b"PEM" => false,
            b"DER" => true,
            _ if own => {
                let kind = String::from_utf8_lossy(kind);
                let text = format!("not supported file type '{kind}' for certificate");
                return Err(message(58, text));
            }
            _ => return Err((58, "not supported file type for private key")),
        };
        let data = std::fs::read(OsStr::from_bytes(name)).ok();
        let data = data.filter(|data| (data.first() == Some(&48)) == der);
        data.ok_or_else(|| unread(name, own))
    };
    let chain = read(&name, true)?;
    let secret = read(key, false)?;
    Identity::read(&chain, &secret)
        .map(Some)
        .map_err(|error| match error {
            IdentityError::Certificate => unread(&name, true),
            IdentityError::Key => unread(key, false),
            IdentityError::Encrypted => {
                let (code, text) = unread(key, false);
                message(code, format!("{text}, which has a password"))
            }
            IdentityError::Mismatch => {
                (58, "Private key does not match the certificate public key")
            }
        })
}

/// The authorities that --cacert and --capath name, or else those of the
/// variables that curl(1) lists. None leaves it to the system.
fn authorities(opts: &Options) -> Result<Option<Authorities>> {
    let wrong = |name: &[u8]| {
        let name = String::from_utf8_lossy(name);
        message(77, format!("error setting certificate file: {name}"))
    };
    let set = |name: &str| {
        let value = std::env::var_os(name)?.as_bytes().to_vec();
        Some(value).filter(|value| !value.is_empty())
    };
    let own = |name: &str| opts.get(name).map(<[u8]>::to_vec);
    let (mut file, mut directory) = (own("cacert"), own("capath"));
    if file.is_none() && directory.is_none() {
        file = set("CURL_CA_BUNDLE");
        if file.is_none() {
            file = set("SSL_CERT_FILE");
            directory = set("SSL_CERT_DIR");
        }
    }
    let mut roots: Option<Authorities> = None;
    if let Some(name) = file {
        let text = std::fs::read(OsStr::from_bytes(&name)).ok();
        let found = text.and_then(|text| Authorities::read(&text));
        roots = Some(found.ok_or_else(|| wrong(&name))?);
    }
    if let Some(name) = directory {
        match Authorities::directory(std::path::Path::new(OsStr::from_bytes(&name))) {
            Some(found) => match &mut roots {
                Some(roots) => roots.join(found),
                None => roots = Some(found),
            },
            // The variable for a directory is one more place to look.
            None if roots.is_some() && opts.get("capath").is_none() => {}
            None => return Err(wrong(&name)),
        }
    }
    Ok(roots)
}

/// What the options say about TLS: trust the system's authorities, those that
/// the user names, or with -k anyone.
pub(crate) struct Credentials {
    roots: Option<Authorities>,
    identity: Option<Identity>,
    versions: (Version, Version),
    limits: Limits,
}
impl Credentials {
    /// `own` tells that the server is the one of the user, which alone sees the
    /// certificate of --cert.
    pub(crate) fn read(opts: &Options, own: bool) -> Result<Self> {
        let trusting = opts.has("insecure");
        Ok(Self {
            roots: if trusting { None } else { authorities(opts)? },
            identity: if own { identity(opts)? } else { None },
            versions: versions(opts)?,
            limits: Limits::read(opts)?,
        })
    }
    pub(crate) fn settings<'a>(
        &'a self,
        opts: &Options,
        protocols: &'a [&'a [u8]],
    ) -> bu_tls::Settings<'a> {
        bu_tls::Settings {
            trust: match &self.roots {
                _ if opts.has("insecure") => Trust::Anyone,
                Some(roots) => Trust::Only(roots),
                None => Trust::System,
            },
            protocols,
            identity: self.identity.as_ref(),
            oldest: self.versions.0,
            newest: self.versions.1,
            suites: &self.limits.suites,
            groups: &self.limits.groups,
            schemes: &self.limits.schemes,
        }
    }
}
/// The error of a handshake.
pub(crate) fn distrust(e: io::Error) -> Error {
    match Fault::of(&e) {
        Some(Fault::Untrusted(reason)) => message(60, format!("SSL certificate problem: {reason}")),
        _ if e.kind() == io::ErrorKind::InvalidData => {
            message(35, format!("TLS connect error: {e}"))
        }
        _ if e.kind() == io::ErrorKind::NotFound => {
            message(77, format!("error setting certificate file: {e}"))
        }
        _ if transport(e) == TIME => TIME,
        _ => (35, "TLS connect error: the connection ended"),
    }
}
/// Compare the key of a server to the one that the user expects.
pub(crate) fn pinned(opts: &Options, key: &[u8]) -> Result<()> {
    // This client never asks for the status of a certificate, so no server
    // sends one.
    if opts.has("cert-status") {
        return Err((91, "No OCSP response received"));
    }
    let pin = opts.get("pinnedpubkey");
    if pin.is_some_and(|pin| !bu_tls::pin::matches(pin, key)) {
        return Err((90, "SSL: public key does not match pinned public key"));
    }
    Ok(())
}
/// TLS over a connection.
fn secure(
    opts: &Options,
    connection: Connection,
    host: &[u8],
    speech: Speech,
    own: bool,
) -> Result<Client<Connection>> {
    let credentials = Credentials::read(opts, own)?;
    let settings = credentials.settings(opts, speech.protocols(opts));
    if !settings.protocols.is_empty() {
        let offered = settings.protocols.join(&b","[..]);
        let offered = String::from_utf8_lossy(&offered);
        trace::info(&format!("ALPN: curl offers {offered}"));
    }
    let client = Client::connect(connection, host, &settings);
    let client = client.inspect(|client| {
        let version = match client.version() {
            Version::Tls12 => "TLSv1.2",
            Version::Tls13 => "TLSv1.3",
        };
        trace::info(&format!("SSL connection using {version}"));
        match client.protocol() {
            Some(name) => {
                let name = String::from_utf8_lossy(name);
                trace::info(&format!("ALPN: server accepted {name}"));
            }
            None if settings.protocols.is_empty() => {}
            None => trace::info("ALPN: server did not agree on a protocol. Uses default."),
        }
        trace::info(match settings.trust {
            Trust::Anyone => "SSL certificate verification failed, continuing anyway.",
            _ => "SSL certificate verified.",
        });
    });
    let client = client.map_err(distrust)?;
    pinned(opts, client.public_key())?;
    Ok(client)
}
/// What the user leaves of the suites, the groups, and the signatures.
#[derive(Default)]
struct Limits {
    suites: Vec<u16>,
    groups: Vec<u16>,
    schemes: Vec<u16>,
}
impl Limits {
    fn read(opts: &Options) -> Result<Self> {
        use bu_tls::names;
        let bad = |what: &str, list: &[u8]| {
            let list = String::from_utf8_lossy(list);
            message(59, format!("failed setting {what}: {list}"))
        };
        let quoted = |what: &str, list: &[u8]| {
            let list = String::from_utf8_lossy(list);
            message(59, format!("failed setting {what}: '{list}'"))
        };
        let given = |name| opts.get(name).filter(|list: &&[u8]| !list.is_empty());
        let mut limits = Self::default();
        let (older, modern) = (given("ciphers"), given("tls13-ciphers"));
        if older.is_some() || modern.is_some() {
            // The list for one version leaves the suites of the other.
            for (list, version) in [(older, Version::Tls12), (modern, Version::Tls13)] {
                let own = names::SUITES.iter().filter(|(_, v, _)| *v == version);
                limits.suites.extend(match (list, version) {
                    (None, _) => own.map(|(_, _, id)| *id).collect(),
                    (Some(list), Version::Tls12) => {
                        names::older_suites(list).ok_or_else(|| bad("cipher list", list))?
                    }
                    (Some(list), Version::Tls13) => names::modern_suites(list)
                        .ok_or_else(|| bad("TLS 1.3 cipher suite", list))?,
                });
            }
        }
        if let Some(list) = given("curves") {
            let groups = names::codes(&names::GROUPS, list);
            limits.groups = groups.ok_or_else(|| quoted("curves list", list))?;
        }
        if let Some(list) = given("sigalgs") {
            let schemes = names::codes(&names::SCHEMES, list);
            limits.schemes = schemes.ok_or_else(|| quoted("signature algorithms", list))?;
        }
        Ok(limits)
    }
}

trait Stream: Read + Write {
    /// Whether nothing waits on the socket, which does not block now, that the
    /// next request would take for its reply.
    fn quiet(&mut self) -> bool;
}
impl Stream for Connection {
    fn quiet(&mut self) -> bool {
        self.read(&mut [0]).is_err_and(|e| e.kind() == WouldBlock)
    }
}
impl Stream for Client<Connection> {
    fn quiet(&mut self) -> bool {
        Client::quiet(self)
    }
}
type Wire = Box<dyn Stream>;
type Two = h2::Exchange<Wire>;

/// What HTTP/2 and HTTP/3 do alike: one request after another, each with a
/// stream of its own, and replies that look like those of HTTP/1.1.
trait Streams: Read {
    const NAME: &'static str;
    /// The number of the stream of the request with this place in the row.
    fn stream(count: u32) -> u32;
    fn ask(&mut self, request: &[u8], secure: bool, body: bool) -> io::Result<()>;
    fn send(&mut self, body: &[u8], pace: Pace) -> io::Result<()>;
}
impl Streams for Two {
    const NAME: &'static str = "HTTP/2";
    fn stream(count: u32) -> u32 {
        2 * count - 1
    }
    fn ask(&mut self, request: &[u8], secure: bool, body: bool) -> io::Result<()> {
        self.ask(request, secure, body)
    }
    fn send(&mut self, body: &[u8], pace: Pace) -> io::Result<()> {
        self.send(body, pace)
    }
}
impl Streams for quic::Three {
    const NAME: &'static str = "HTTP/3";
    fn stream(count: u32) -> u32 {
        4 * (count - 1)
    }
    fn ask(&mut self, request: &[u8], _: bool, body: bool) -> io::Result<()> {
        self.ask(request, body)
    }
    fn send(&mut self, body: &[u8], pace: Pace) -> io::Result<()> {
        self.send(body, pace)
    }
}
/// Send a request as a stream, and wait for its reply to begin.
fn carry<T: Streams>(
    input: &mut BufReader<T>,
    request: &[u8],
    load: Option<Load>,
    (secure, count): (bool, u32),
    (rate, deadline): (Option<u64>, Option<Instant>),
    info: &mut Report,
) -> std::result::Result<(), (Again, Error)> {
    let body = load.map(|load| load.bytes);
    if trace::on() {
        stream(request, &info.effective, T::NAME, T::stream(count));
    }
    let mut sends = input.get_mut().ask(request, secure, body.is_some());
    let shown = String::from_utf8_lossy(request).replacen("HTTP/1.1", T::NAME, 1);
    trace::asked(shown.as_bytes());
    info.asked += shown.len() as u64;
    if let Some(body) = body {
        let pace = Pace::new(rate, deadline);
        sends = sends.and_then(|()| input.get_mut().send(body, pace));
        if sends.is_ok() && !body.is_empty() {
            trace::sent(body);
        }
        meter::sent(body.len());
        info.uploaded += body.len() as u64;
        let count = body.len();
        trace::info(&format!("upload completely sent off: {count} bytes"));
    } else {
        trace::info("Request completely sent off");
    }
    info.sent += info.hop.elapsed();
    let begun = sends.and_then(|()| input.fill_buf().map(drop));
    begun.map_err(unanswered)?;
    info.first += info.hop.elapsed();
    Ok(())
}

/// The protocol of a connection, and the bytes read ahead of their use.
enum Talk {
    One(BufReader<Wire>),
    /// Its bytes look like those of HTTP/1.1.
    Two(Box<BufReader<Two>>),
    Three(Box<BufReader<quic::Three>>),
}
impl Talk {
    /// Begin HTTP on a new connection over TCP. `reader` is a proxy that reads
    /// the requests.
    fn begin(
        opts: &Options,
        url: &Url,
        place: &Place,
        speech: Speech,
        mut connection: Connection,
        info: &mut Report,
    ) -> Result<(Self, Connection)> {
        introduce(opts, &mut connection)?;
        let kept = connection.clone();
        let (wire, two): (Wire, bool) = if url.scheme == Scheme::Https {
            info.unverified = opts.has("insecure");
            let tls = secure(opts, connection, &url.host, speech, place.own)?;
            info.secure += info.hop.elapsed();
            let two = tls.protocol() == Some(b"h2");
            (Box::new(tls), two)
        } else {
            let two = speech == Speech::OnlyTwo && place.path.reader().is_none();
            (Box::new(connection), two)
        };
        let talk = if two {
            let until = kept.duplex().map_err(transport)?;
            let two = h2::Exchange::new(wire, until);
            Self::Two(Box::new(BufReader::with_capacity(BUFFER, two)))
        } else {
            Self::One(BufReader::with_capacity(BUFFER, wire))
        };
        Ok((talk, kept))
    }
}

/// What a connection leads to. A request can use any connection for the same
/// place, as the options that shape one are the same for all of them.
#[derive(PartialEq)]
pub(crate) struct Place {
    pub(crate) path: Path,
    /// The server and its host and port, unless a proxy reads the requests
    /// and so takes those for any server.
    server: Option<(Vec<u8>, u16, Vec<u8>, bool)>,
    /// Whether the server is the one of the user, and not one that a redirect
    /// names, where --cert makes that a difference.
    own: bool,
    /// The options that shape a connection, as the ones after --next can
    /// differ.
    shape: Vec<crate::options::Given>,
}
/// The options that shape a connection.
const SHAPE: &[&str] = &[
    "abstract-unix-socket",
    "alpn",
    "cacert",
    "capath",
    "cert",
    "cert-status",
    "cert-type",
    "ciphers",
    "curves",
    "http1.0",
    "http1.1",
    "http2",
    "http2-prior-knowledge",
    "http3",
    "http3-only",
    "insecure",
    "ipv4",
    "ipv6",
    "key",
    "key-type",
    "local-port",
    "pinnedpubkey",
    "proxy-header",
    "resolve",
    "sigalgs",
    "socks5-basic",
    "tcp-nodelay",
    "tls-max",
    "tls13-ciphers",
    "tlsv1",
    "tlsv1.0",
    "tlsv1.1",
    "tlsv1.2",
    "tlsv1.3",
    "unix-socket",
];
impl Place {
    pub(crate) fn new(opts: &Options, url: &Url, path: Path, own: bool) -> Result<Self> {
        let server = match path.reader() {
            Some(_) => None,
            None => {
                let (host, port) = route::direct(opts, url)?;
                Some((host, port, url.host.clone(), url.scheme == Scheme::Https))
            }
        };
        let shape = opts.uses(SHAPE).collect();
        Ok(Self {
            path,
            server,
            own: own || opts.get("cert").is_none(),
            shape,
        })
    }
}

/// Whether a request that failed can go out again over another connection.
pub(crate) enum Again {
    /// The server says that it did not take the request.
    Refused,
    /// The server said nothing before the connection ended. One that was in
    /// use before can end at any time between two requests.
    Silent,
    No,
}

/// A connection that can carry one request after another.
pub(crate) struct Line {
    pub(crate) place: Place,
    talk: Talk,
    connection: Connection,
    secure: bool,
    /// The number of the connection, and the name of its server.
    pub(crate) id: u64,
    pub(crate) name: Vec<u8>,
    /// The requests so far.
    count: u32,
    /// How many of the bytes that wait to be read the trace has seen. None
    /// leaves them out, as those of a header.
    told: Option<usize>,
}

/// The body of a request, and how it goes out.
#[derive(Clone, Copy)]
pub(crate) struct Load<'a> {
    pub(crate) bytes: &'a [u8],
    pub(crate) chunked: bool,
    /// How long the server has to agree to it first, if it is asked.
    pub(crate) patience: Option<Duration>,
}
/// The most bytes to send or to read in one step.
const PIECE: usize = 1 << 16;
const BUFFER: usize = 100 << 10;

/// The most bytes to read of a body that no one wants, for the sake of the
/// connection.
const SPARE: u64 = 1 << 20;

impl Line {
    /// Connect to the server of a URL. The headers of a proxy that opens a
    /// tunnel go to `headers`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn open(
        opts: &Options,
        shared: &Shared,
        url: &Url,
        place: Place,
        speech: Speech,
        deadline: Option<Instant>,
        headers: &mut Vec<u8>,
        info: &mut Report,
    ) -> Result<Self> {
        let id = shared.connection();
        trace::connection(id);
        info.connection = Some(id);
        let secure = url.scheme == Scheme::Https;
        let ((talk, connection), name) = match quic::fits(opts, url, &place, speech)? {
            Some(sure) => {
                let end = limit(opts, deadline)?;
                let (name, port) = target(opts, url, info)?;
                let addresses = resolve(opts, shared, (&name, port), unknown(&name))?;
                info.lookup += info.hop.elapsed();
                info.reached = true;
                let goal = quic::Goal {
                    opts,
                    host: &url.host,
                    name: &name,
                    port,
                    addresses: &addresses,
                    own: place.own,
                    end,
                };
                let won = quic::race(&goal, speech, sure, info, |info| {
                    let connection = dial(opts, (&name, port), &addresses, end, info)?;
                    info.connects += 1;
                    Talk::begin(opts, url, &place, speech, connection, info)
                })?;
                let begun = match won {
                    quic::Won::Tcp(begun) => begun,
                    quic::Won::Quic(three, connection) => {
                        let input = BufReader::with_capacity(BUFFER, *three);
                        (Talk::Three(Box::new(input)), connection)
                    }
                };
                (begun, name)
            }
            None => {
                let reached = reach(opts, shared, url, &place.path, deadline, headers, info);
                let (connection, name) = reached?;
                (Talk::begin(opts, url, &place, speech, connection, info)?, name)
            }
        };
        let shown = String::from_utf8_lossy(&name);
        let (address, port) = &connection.remote;
        let address = String::from_utf8_lossy(address);
        trace::info(&format!("Connected to {shown} ({address}) port {port}"));
        trace::info(match &talk {
            Talk::Three(_) => "using HTTP/3",
            Talk::Two(_) if secure => "using HTTP/2",
            _ => "using HTTP/1.x",
        });
        Ok(Self {
            place,
            talk,
            connection,
            secure,
            id,
            name,
            count: 0,
            told: None,
        })
    }
    /// The two ends of the connection, the server's first.
    pub(crate) fn ends(&self) -> (End, End) {
        self.connection.ends()
    }
    /// Keep the connection for the next request, or end it.
    pub(crate) fn leave(self, lasts: bool, pool: &mut Pool) {
        let (id, name) = (self.id, String::from_utf8_lossy(&self.name).into_owned());
        if lasts {
            trace::info(&format!("Connection #{id} to host {name} left intact"));
            pool.keep(self);
        } else {
            trace::info(&format!("shutting down connection #{id}"));
        }
    }
    /// Whether the connection can take another request, as far as this side
    /// can tell.
    pub(crate) fn fit(&mut self) -> bool {
        // The time limit of the last transfer means nothing here.
        self.connection.deadline.set(None);
        self.connection.floor.set(None);
        let input = match &mut self.talk {
            Talk::One(input) => input,
            Talk::Two(_) => return !self.connection.closed(),
            Talk::Three(input) => return input.get_mut().alive(),
        };
        let socket = &self.connection.socket;
        let quiet = socket.set_nonblocking(true).is_ok() && input.get_mut().quiet();
        socket.set_nonblocking(false).is_ok() && quiet
    }
    pub(crate) fn settle(&self, opts: &Options, deadline: Option<Instant>) {
        self.connection.settle(opts, deadline);
    }
    /// Whether requests go out as HTTP/1.1.
    pub(crate) fn old(&self) -> bool {
        matches!(self.talk, Talk::One(_))
    }
    /// Send a request and read the header of its reply. `head` tells that the
    /// reply has no body, and `ancient` that it can lack a header too.
    pub(crate) fn exchange(
        &mut self,
        request: &[u8],
        load: Option<Load>,
        (head, ancient): (bool, bool),
        (rate, deadline): (Option<u64>, Option<Instant>),
        headers: &mut Vec<u8>,
        info: &mut Report,
    ) -> std::result::Result<Response, (Again, Error)> {
        let silent = |error| (Again::Silent, error);
        let sent = |e: io::Error| silent(sending(e));
        let no = |e: io::Error| (Again::No, failure(e));
        self.told = None;
        self.count += 1;
        info.told = 0;
        info.ready += info.hop.elapsed();
        let first = headers.len();
        let own = (self.secure, self.count);
        let limits = (rate, deadline);
        match &mut self.talk {
            Talk::One(input) => {
                let stream = input.get_mut();
                stream.write_all(request).map_err(sent)?;
                stream.flush().map_err(sent)?;
                trace::asked(request);
                info.asked += request.len() as u64;
                let mut agreed = true;
                // The start of the reply, as far as it came with an answer to
                // the question whether to send the body.
                let mut early = Vec::new();
                if let Some(time) = load.and_then(|load| load.patience) {
                    let own = &self.connection.deadline;
                    let end = own.get();
                    let soon = Instant::now().checked_add(time);
                    own.set(soon.into_iter().chain(end).min());
                    let answer = consent(input, &mut early);
                    own.set(end);
                    match answer {
                        Ok(Consent::Given) => {
                            for line in early.split_inclusive(|b| *b == b'\n') {
                                trace::answered(line);
                            }
                            headers.append(&mut early);
                            info.told = headers.len();
                        }
                        Ok(Consent::Refused) => agreed = false,
                        Ok(Consent::Endless) => {
                            let text = "A value or data field grew larger than allowed";
                            return Err((Again::No, (100, text)));
                        }
                        Err(e) if waits(&e) => {}
                        Err(e) => return Err(silent(failure(e))),
                    }
                }
                match load.filter(|_| agreed) {
                    Some(load) if !load.bytes.is_empty() || load.chunked => {
                        let mut paced = Paced::new(input.get_mut(), rate, deadline);
                        for piece in load.bytes.chunks(PIECE) {
                            let wire = if load.chunked {
                                let size = format!("{:x}\r\n", piece.len());
                                [size.as_bytes(), piece, b"\r\n"].concat()
                            } else {
                                piece.to_vec()
                            };
                            paced.write_all(&wire).map_err(sent)?;
                            trace::sent(&wire);
                            meter::sent(piece.len());
                            info.uploaded += piece.len() as u64;
                        }
                        if load.chunked {
                            paced.write_all(b"0\r\n\r\n").map_err(sent)?;
                            trace::sent(b"0\r\n\r\n");
                        }
                        let count = load.bytes.len();
                        trace::info(&format!("upload completely sent off: {count} bytes"));
                    }
                    _ if agreed => trace::info("Request completely sent off"),
                    _ => {}
                }
                let stream = input.get_mut();
                stream.flush().map_err(sent)?;
                info.sent += info.hop.elapsed();
                let input = &mut (&early[..]).chain(input);
                let begun = input.fill_buf().map_err(|e| silent(failure(e)))?;
                if begun.is_empty() {
                    return Err(silent((52, "Empty reply from server")));
                }
                info.first += info.hop.elapsed();
                let start = begun.len().min(5);
                if begun[..start] != b"HTTP/"[..start] {
                    if !ancient {
                        return Err((Again::No, (1, "Received HTTP/0.9 when not allowed")));
                    }
                    // A reply of HTTP/0.9 is nothing but a body.
                    let stand = &mut &b"HTTP/1.0 200 OK\r\n\r\n"[..];
                    let mut reply = Response::read_raw(stand, head, &mut Vec::new());
                    if let Ok(reply) = &mut reply {
                        reply.version = "0.9";
                    }
                    return reply.map_err(no);
                }
                let reply = Response::read_switch(input, head, headers);
                let reply = reply.map_err(no)?;
                if reply.status != 101 {
                    if !agreed && !(200..300).contains(&reply.status) {
                        let status = reply.status;
                        trace::info(&format!(
                            "Got HTTP failure {status} while waiting for a 100"
                        ));
                    }
                    return Ok(reply);
                }
            }
            Talk::Two(input) => {
                carry(input, request, load, own, limits, info)?;
                return Response::read_two(input, head, headers).map_err(no);
            }
            Talk::Three(input) => {
                carry(input, request, load, own, limits, info)?;
                return Response::read_three(input, head, headers).map_err(no);
            }
        }
        for line in headers[first..].split_inclusive(|b| *b == b'\n') {
            trace::answered(line);
        }
        trace::info("Received 101, Switching to HTTP/2");
        let first = headers.len();
        // The server took the Upgrade, and the reply comes over HTTP/2.
        let wrong = (56, "the server changed to an unknown protocol");
        let asks = |line: &[u8]| line.eq_ignore_ascii_case(b"Upgrade: h2c\r");
        if !request.split(|b| *b == b'\n').any(asks) {
            return Err((Again::No, wrong));
        }
        let until = self.connection.duplex().map_err(no)?;
        let empty: Wire = Box::new(self.connection.clone());
        let old = Talk::One(BufReader::new(empty));
        if let Talk::One(input) = std::mem::replace(&mut self.talk, old) {
            let two = h2::Exchange::upgraded(input, until, head);
            let two = two.map_err(no)?;
            self.talk = Talk::Two(Box::new(BufReader::with_capacity(BUFFER, two)));
        }
        let reply = Response::read_two(self, head, headers).map_err(no);
        info.told = first;
        reply
    }
    /// The bytes from here on are those of a body, which the trace shows.
    pub(crate) fn body(&mut self) {
        self.told = Some(0);
    }
    /// Read a body that no one wants, unless it is long. Then the connection
    /// may be good for the next request, which the result tells.
    pub(crate) fn skip(&mut self, reply: Response) -> Result<bool> {
        self.told = None;
        let lasts = reply.lasts() || !self.old();
        if !lasts || reply.length().is_some_and(|n| n > SPARE) {
            return Ok(false);
        }
        let mut rest = reply.body(&mut *self).take(SPARE + 1);
        let read = io::copy(&mut rest, &mut io::sink()).map_err(failure)?;
        Ok(read <= SPARE && self.finish(lasts)?)
    }
    /// End a reply after its body, and tell whether the connection is ready
    /// for another request. `lasts` is what the reply said, for HTTP/1.1. Bytes
    /// after its end belong to no request.
    pub(crate) fn finish(&mut self, lasts: bool) -> Result<bool> {
        match &mut self.talk {
            Talk::One(input) => Ok(lasts && input.buffer().is_empty()),
            // The end of a stream can come after the last of its bytes. Until
            // then, the server can still say that the reply failed.
            Talk::Two(input) => {
                let over = input.fill_buf().map_err(failure)?.is_empty();
                Ok(over && input.get_ref().idle())
            }
            Talk::Three(input) => {
                let over = input.fill_buf().map_err(failure)?.is_empty();
                Ok(over && input.get_ref().idle())
            }
        }
    }
}
/// What a server says to a request that waits to send its body.
enum Consent {
    Given,
    /// The final reply is there already.
    Refused,
    /// The header is longer than any that makes sense.
    Endless,
}
/// Read a reply before the final one, as its parts arrive. After an error,
/// `early` has the part that came.
fn consent(input: &mut impl BufRead, early: &mut Vec<u8>) -> io::Result<Consent> {
    const MOST: usize = 65536;
    while !early.ends_with(b"\r\n\r\n") {
        let waiting = input.fill_buf()?;
        if waiting.is_empty() {
            return match early.is_empty() {
                // The next read tells that the connection is over.
                true => Ok(Consent::Given),
                false => Err(io::ErrorKind::UnexpectedEof.into()),
            };
        }
        // All that decides is in the first bytes.
        let start = waiting.iter().take(STATUS.len());
        let start = [&early[..], &start.copied().collect::<Vec<_>>()].concat();
        let end = match interim(&start) {
            Some(false) => return Ok(Consent::Refused),
            Some(true) => waiting.iter().position(|b| *b == b'\n').map(|at| at + 1),
            None => None,
        };
        let taken = end.unwrap_or(waiting.len());
        early.extend(&waiting[..taken]);
        input.consume(taken);
        if early.len() > MOST {
            return Ok(Consent::Endless);
        }
    }
    Ok(Consent::Given)
}
const STATUS: &[u8] = b"HTTP/1.1 100";
/// Whether a reply starts with 100 or another status before the final one, once
/// enough of it is there.
fn interim(text: &[u8]) -> Option<bool> {
    let mut row = text[..text.len().min(STATUS.len())].to_vec();
    if let Some(minor) = row.get_mut(7).filter(|minor| **minor == b'0') {
        *minor = b'1';
    }
    let known = row.len().min(STATUS.len() - 2);
    if row[..known] != STATUS[..known] {
        return Some(false);
    }
    (row.len() == STATUS.len()).then(|| !row.ends_with(b"101"))
}
/// Whether nothing came for as long as the system was to wait.
fn waits(error: &io::Error) -> bool {
    matches!(error.kind(), WouldBlock | io::ErrorKind::TimedOut)
}
/// Tell what a request looks like as a stream of HTTP/2 or HTTP/3.
fn stream(request: &[u8], url: &[u8], protocol: &str, id: u32) {
    let url = String::from_utf8_lossy(url);
    trace::info(&format!("[{protocol}] [{id}] OPENED stream for {url}"));
    let text = String::from_utf8_lossy(request);
    let mut lines = text.lines();
    let first = lines.next().unwrap_or_default();
    let mut words = first.split(' ');
    let (verb, path) = (words.next().unwrap_or_default(), words.next());
    let scheme = url.split(':').next().unwrap_or_default();
    let fields: Vec<_> = lines
        .filter_map(|line| line.split_once(": "))
        .map(|(name, value)| (name.to_ascii_lowercase(), value))
        .collect();
    let host = fields.iter().find(|(name, _)| name == "host");
    let own = [
        (":method", verb),
        (":scheme", scheme),
        (":authority", host.map_or("", |(_, value)| value)),
        (":path", path.unwrap_or_default()),
    ];
    let others = fields.iter().filter(|(name, _)| name != "host");
    let others = others.map(|(name, value)| (&name[..], *value));
    for (name, value) in own.into_iter().chain(others) {
        trace::info(&format!("[{protocol}] [{id}] [{name}: {value}]"));
    }
}

impl Read for Line {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let waiting = self.fill_buf()?;
        let n = waiting.len().min(buf.len());
        buf[..n].copy_from_slice(&waiting[..n]);
        self.consume(n);
        Ok(n)
    }
}
impl BufRead for Line {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        let waiting = match &mut self.talk {
            Talk::One(input) => input.fill_buf(),
            Talk::Two(input) => input.fill_buf(),
            Talk::Three(input) => input.fill_buf(),
        }?;
        if let Some(told) = self.told.filter(|told| *told < waiting.len()) {
            trace::got(&waiting[told..]);
            self.told = Some(waiting.len());
        }
        Ok(waiting)
    }
    fn consume(&mut self, n: usize) {
        self.told = self.told.map(|told| told.saturating_sub(n));
        match &mut self.talk {
            Talk::One(input) => input.consume(n),
            Talk::Two(input) => input.consume(n),
            Talk::Three(input) => input.consume(n),
        }
    }
}

/// Open connections that wait for another request, the newest last.
#[derive(Default)]
pub(crate) struct Pool(pub(crate) Vec<Line>);
impl Pool {
    /// A connection to this place that can take a request.
    pub(crate) fn take(&mut self, place: &Place) -> Option<Line> {
        let at = self.0.iter().rposition(|line| line.place == *place)?;
        let mut line = self.0.remove(at);
        line.fit().then_some(line)
    }
    pub(crate) fn keep(&mut self, line: Line) {
        const MOST: usize = 5;
        if self.0.len() == MOST {
            self.0.remove(0);
        }
        self.0.push(line);
    }
}

/// The error of an exchange, which TLS or HTTP/2 can be behind.
pub(crate) fn failure(error: io::Error) -> Error {
    if let Some(fault) = h2::Fault::of(&error) {
        let code = match fault {
            h2::Fault::Stream(..) | h2::Fault::Refused(_) => 92,
            h2::Fault::Protocol(_) => 16,
        };
        return message(code, fault.to_string());
    }
    if let Some(error) = quic::failure(&error) {
        return error;
    }
    match Fault::of(&error) {
        Some(fault) => message(56, format!("TLS: {fault}")),
        None => match error.get_ref().and_then(|e| e.downcast_ref::<Slow>()) {
            Some(slow) => message(28, slow.to_string()),
            None => transport(error),
        },
    }
}
/// The error of an exchange over HTTP/2 without a reply. Only the server's own
/// word tells that it did nothing with the request.
fn unanswered(error: io::Error) -> (Again, Error) {
    let fault = h2::Fault::of(&error);
    if matches!(fault, Some(h2::Fault::Refused(_))) {
        return (Again::Refused, failure(error));
    }
    let three = bu_http3::Fault::of(&error);
    if matches!(three, Some(bu_http3::Fault::Refused(_))) {
        return (Again::Refused, failure(error));
    }
    if let Some(error) = quic::failure(&error) {
        return (Again::No, error);
    }
    let known = fault.is_some() || Fault::of(&error).is_some();
    let error = match failure(error) {
        error if known || error == TIME => error,
        _ => (16, "Error in the HTTP2 framing layer"),
    };
    (Again::No, error)
}
/// The end of the error of a server that takes a request only over HTTP/1.1.
pub(crate) const OLDER: &str = "HTTP_1_1_REQUIRED (err 13)";

#[test]
fn a_reply_outlives_its_server() {
    let (near, mut far) = UnixStream::pair().unwrap();
    far.write_all(b"ok").unwrap();
    drop(far);
    let end = Instant::now() + Duration::from_secs(10);
    let ends = Default::default();
    let mut connection = Connection::new(Socket::Unix(near), Some(end), ends);
    let mut text = Vec::new();
    connection.read_to_end(&mut text).unwrap();
    assert_eq!(text, b"ok");
}

/// The reference's answers, from its -v.
#[test]
fn the_last_entry_of_resolve_counts() {
    for (entries, want) in [
        ("*:80:127.0.0.1", "127.0.0.1"),
        ("*:80:127.0.0.1 -*:80", ""),
        ("*:80:127.0.0.1 *:80:127.0.0.2", "127.0.0.2"),
        ("*:80:127.0.0.1 x.test:80:127.0.0.2", "127.0.0.2"),
        ("x.test:80:127.0.0.2 *:80:127.0.0.1", "127.0.0.2"),
        ("*:80:127.0.0.1 -x.test:80", "127.0.0.1"),
        ("x.test:80:127.0.0.2 *:80:127.0.0.1 -x.test:80", "127.0.0.1"),
        ("x.test:80:127.0.0.2 *:80:127.0.0.1 -*:80", "127.0.0.2"),
        ("x.test:80:127.0.0.1 -X.TEST:80", ""),
        ("x.test:80:127.0.0.1 +x.test:80:127.0.0.2", "127.0.0.2"),
        ("x.test:80:127.0.0.1 x.test:81:127.0.0.2", "127.0.0.1"),
        ("-*:80 *:80:127.0.0.2", "127.0.0.2"),
    ] {
        let args: Vec<_> = entries.split(' ').flat_map(|e| ["--resolve", e]).collect();
        let opts = crate::options::sample(&args);
        let found = given(&opts, b"x.test", 80).unwrap();
        let found: Vec<_> = found.iter().map(|a| a.ip().to_string()).collect();
        assert_eq!(found.join(" "), want, "{entries}");
    }
}

#[test]
fn a_colon_ends_the_name_of_a_certificate() {
    for (value, name) in [
        ("a.pem", "a.pem"),
        ("a.pem:pass:word", "a.pem"),
        (r"C\:\\a.pem:x", r"C:\a.pem"),
        (r"a\b", r"a\b"),
    ] {
        assert_eq!(certificate(value.as_bytes()), name.as_bytes());
    }
}
