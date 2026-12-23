//! The connection of a transfer: to the server or through proxies, over
//! TCP or a Unix socket, and with TLS or without.
use super::*;
use crate::route::{Path, Proxy, Way};
use crate::transfer::{agent, duration, field, sending, transport, TIME};
use bu_http::url::Scheme;
use bu_http::{h2, Pace, Paced, Response};
use bu_inet::{socks, Family};
use bu_sys::accounts::session::{wait_ready, Ready};
use bu_tls::{Authorities, Client, Fault, Identity, IdentityError, Trust, Version};
use std::{
    cell::{Cell, RefCell},
    io::{BufRead, BufReader, ErrorKind::WouldBlock},
    net::{SocketAddr, TcpStream},
    os::{fd::AsFd, unix::net::UnixStream},
    rc::Rc,
    time::{Duration, Instant},
};

pub(crate) enum Socket {
    Tcp(TcpStream),
    Unix(UnixStream),
}
impl Socket {
    fn set_nonblocking(&self, on: bool) -> io::Result<()> {
        match self {
            Self::Tcp(tcp) => tcp.set_nonblocking(on),
            Self::Unix(unix) => unix.set_nonblocking(on),
        }
    }
    fn read(&self, b: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Tcp(tcp) => (&*tcp).read(b),
            Self::Unix(unix) => (&*unix).read(b),
        }
    }
    fn write(&self, b: &[u8]) -> io::Result<usize> {
        match self {
            Self::Tcp(tcp) => (&*tcp).write(b),
            Self::Unix(unix) => (&*unix).write(b),
        }
    }
    /// Wait until there is something to read, or room to write too.
    fn wait(&self, write: bool, time: Option<Duration>) -> io::Result<()> {
        let fd = match self {
            Self::Tcp(tcp) => tcp.as_fd(),
            Self::Unix(unix) => unix.as_fd(),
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
    /// What %{remote_ip} prints.
    pub(crate) remote: Vec<u8>,
}
impl Connection {
    fn new(socket: Socket, end: Option<Instant>, remote: Vec<u8>) -> Self {
        Self {
            socket: Rc::new(socket),
            deadline: Rc::new(Cell::new(end)),
            duplex: Rc::default(),
            remote,
        }
    }
    fn tcp(stream: TcpStream, end: Option<Instant>) -> Self {
        let peer = stream.peer_addr().map(|a| a.ip().to_string());
        Self::new(Socket::Tcp(stream), end, peer.unwrap_or_default().into())
    }
    fn remaining(&self) -> io::Result<Option<Duration>> {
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
            Socket::Unix(_) => Err(io::ErrorKind::Unsupported.into()),
        }
    }
    /// Replace the time limit, which TLS and HTTP/2 can own by now.
    pub(crate) fn settle(&self, deadline: Option<Instant>) {
        self.deadline.set(deadline);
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
            // Without peek, a request finds out.
            Socket::Unix(_) => false,
        }
    }
    /// Another connection for the same transfer, as FTP needs for its data.
    pub(crate) fn beside(&self, peer: SocketAddr, timeout: Option<Duration>) -> Result<Self> {
        let left = self.remaining().map_err(transport)?;
        let time = left.into_iter().chain(timeout).min();
        let tcp = bu_inet::connect(peer, time).map_err(|e| match transport(e) {
            TIME => TIME,
            _ => (7, "Failed to connect"),
        })?;
        let mut new = Self::tcp(tcp, None);
        new.deadline = self.deadline.clone();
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
        while let Some(duplex) = &mut *self.duplex.borrow_mut() {
            let left = self.remaining()?;
            duplex.drain(&self.socket);
            let idle = duplex.queue.is_empty();
            let until = duplex.until.get();
            if idle && until == h2::Wait::Written {
                return Err(WouldBlock.into());
            }
            match self.socket.read(b) {
                Err(e) if e.kind() == WouldBlock && !(idle && until == h2::Wait::Idle) => {
                    self.socket.wait(!idle, left)?
                }
                result => return result,
            }
        }
        let left = self.remaining()?;
        match &*self.socket {
            Socket::Tcp(tcp) => limited(tcp.set_read_timeout(left)).and_then(|()| (&*tcp).read(b)),
            Socket::Unix(unix) => {
                limited(unix.set_read_timeout(left)).and_then(|()| (&*unix).read(b))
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
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// The server refused the connection, which --retry-connrefused forgives.
pub(crate) const REFUSED: Error = (7, "Failed to connect: Connection refused");
pub(crate) const DNS: Error = (6, "Could not resolve host");

/// Which addresses -4 and -6 leave. The last of the two counts.
fn family(opts: &Options) -> Family {
    match opts.last(&["ipv4", "ipv6"]) {
        Some("ipv4") => Family::V4,
        Some(_) => Family::V6,
        None => Family::Any,
    }
}
/// The addresses that --resolve gives a name. The last entry for a name or for
/// the wildcard counts, and one for the name goes before the wildcard.
fn given(opts: &Options, name: &[u8], port: u16) -> Result<Vec<SocketAddr>> {
    const WRONG: Error = (49, "Couldn't parse CURLOPT_RESOLVE entry");
    let (mut own, mut any) = (Vec::new(), Vec::new());
    for entry in opts.all("resolve") {
        let entry = entry.strip_prefix(b"+").unwrap_or(entry);
        let removes = entry.starts_with(b"-");
        let (host, rest) = match entry.strip_prefix(b"[") {
            Some(inner) => {
                let (host, rest) = split(inner, b']');
                (host, rest.strip_prefix(b":").unwrap_or(rest))
            }
            None => split(entry.strip_prefix(b"-").unwrap_or(entry), b':'),
        };
        let (number, list) = split(rest, b':');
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
            let ip = bu_inet::parse_ip(bare.unwrap_or(text)).ok_or(WRONG)?;
            found.push(SocketAddr::new(ip, port));
        }
    }
    Ok(if own.is_empty() { any } else { own })
}
/// The addresses of a name in the order to try.
pub(crate) fn resolve(
    opts: &Options,
    (name, port): (&[u8], u16),
    dns: Error,
) -> Result<Vec<SocketAddr>> {
    let mut addresses = given(opts, name, port)?;
    if addresses.is_empty() {
        addresses = bu_inet::endpoints(name, port).map_err(|_| dns)?;
    }
    let ordered = family(opts).order(&addresses);
    if ordered.is_empty() {
        // An address of the other kind is known, but no way leads there.
        let literal = name.contains(&b':') || bu_inet::parse_ip(name).is_some();
        return Err(if literal {
            (7, "Failed to connect")
        } else {
            dns
        });
    }
    Ok(ordered)
}

/// Connect to a server or a proxy by the end of the time for connecting.
fn open(opts: &Options, place: (&[u8], u16), dns: Error, end: Instant) -> Result<Connection> {
    let addresses = resolve(opts, place, dns)?;
    // A head start for the first address, as RFC 8305 has it. The reference's
    // is 200 ms.
    let pause = opts.number("happy-eyeballs-timeout-ms")?.unwrap_or(200);
    let left = end.saturating_duration_since(Instant::now());
    let tcp = bu_inet::race(&addresses, Duration::from_millis(pause), Some(left));
    let tcp = tcp.map_err(|e| match e.kind() {
        io::ErrorKind::ConnectionRefused => REFUSED,
        _ if transport(e) == TIME => TIME,
        _ => (7, "Failed to connect"),
    })?;
    Ok(Connection::tcp(tcp, Some(end)))
}

/// A Unix socket stands for whatever server the URL names.
fn local(opts: &Options, end: Instant) -> Option<Result<Connection>> {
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
    Some(match stream {
        Ok(stream) => Ok(Connection::new(
            Socket::Unix(stream),
            Some(end),
            name.to_vec(),
        )),
        Err(_) => Err((7, "Failed to connect to the Unix socket")),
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
            let found = resolve(opts, (name, port), DNS)?;
            let four = matches!(way, Way::Socks4 { .. });
            let fits = |a: &&SocketAddr| a.is_ipv4() || !four;
            socks::Place::Address(*found.iter().find(fits).ok_or(DNS)?)
        }
    };
    let result = if matches!(proxy.way, Way::Socks4 { .. }) {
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
    })
}

/// Ask an HTTP proxy for a connection to the server, and return its reply's
/// header.
fn tunnel(
    opts: &Options,
    (name, port): (&[u8], u16),
    proxy: &Proxy,
    stream: &mut Connection,
) -> Result<Vec<u8>> {
    let place = if name.contains(&b':') {
        let bare = split(name, b'%').0;
        [b"[", bare, format!("]:{port}").as_bytes()].concat()
    } else {
        [name, format!(":{port}").as_bytes()].concat()
    };
    let mut ask = [b"CONNECT ", &place[..], b" HTTP/1.1\r\n"].concat();
    field(&mut ask, b"Host", &place)?;
    if let Some(login) = proxy.field() {
        field(&mut ask, b"Proxy-Authorization", &login)?;
    }
    field(&mut ask, b"User-Agent", agent(opts))?;
    field(&mut ask, b"Proxy-Connection", b"Keep-Alive")?;
    ask.extend(b"\r\n");
    stream.write_all(&ask).map_err(sending)?;
    // Read no further than the header, as the server's own bytes follow it.
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let mut byte = [0];
        if head.len() == 65536 || stream.read(&mut byte).map_err(transport)? == 0 {
            return Err((56, "Proxy CONNECT aborted"));
        }
        head.push(byte[0]);
    }
    let reply = Response::read_raw(&mut &head[..], true, &mut Vec::new()).map_err(transport)?;
    if !(200..300).contains(&reply.status) {
        let text = format!("CONNECT tunnel failed, response {}", reply.status);
        return Err(message(56, text));
    }
    Ok(head)
}

/// Connect to a server. The headers of a proxy that opens a tunnel go to
/// `headers`. `connects` counts a connection that opened, even if what comes
/// next fails. The time limit for connecting stays until `settle`.
pub(crate) fn reach(
    opts: &Options,
    url: &Url,
    path: &Path,
    deadline: Option<Instant>,
    headers: &mut Vec<u8>,
    connects: &mut usize,
) -> Result<Connection> {
    let timeout = duration(opts.get("connect-timeout"))?.unwrap_or(Duration::from_secs(300));
    let end = Instant::now().checked_add(timeout).ok_or(BAD)?;
    let end = deadline.map_or(end, |total| total.min(end));
    if let Some(connection) = local(opts, end) {
        *connects += usize::from(connection.is_ok());
        return connection;
    }
    let (host, port) = route::direct(opts, url)?;
    let server = (&host[..], port);
    let Some(first) = path.proxies.first() else {
        return open(opts, server, DNS, end).inspect(|_| *connects += 1);
    };
    let name = String::from_utf8_lossy(&first.host);
    let dns = message(5, format!("Could not resolve proxy: {name}"));
    let mut stream = open(opts, (&first.host, first.port), dns, end)?;
    *connects += 1;
    for (at, proxy) in path.proxies.iter().enumerate() {
        let next = path.proxies.get(at + 1);
        let next = next.map_or(server, |next| (&next.host[..], next.port));
        if proxy.way != Way::Http {
            ask(opts, proxy, next, &mut stream)?;
        } else if path.tunneled {
            *headers = tunnel(opts, next, proxy, &mut stream)?;
        }
    }
    Ok(stream)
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
}
impl Speech {
    pub(crate) fn read(opts: &Options) -> Self {
        match opts.last(&["http1.1", "http2", "http2-prior-knowledge"]) {
            None => Self::Auto,
            Some("http1.1") => Self::One,
            Some("http2") => Self::Two,
            Some(_) => Self::OnlyTwo,
        }
    }
    /// What to offer in TLS (RFC 7301).
    fn protocols(self, opts: &Options) -> &'static [&'static [u8]] {
        match self {
            _ if opts.last(&["alpn", "no-alpn"]) == Some("no-alpn") => &[],
            Self::One => &[b"http/1.1"],
            Self::OnlyTwo => &[b"h2"],
            Self::Auto | Self::Two => &[b"h2", b"http/1.1"],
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

/// TLS over a connection, trusting the system's authorities, those that the
/// user names, or with -k anyone.
fn secure(
    opts: &Options,
    connection: Connection,
    host: &[u8],
    speech: Speech,
) -> Result<Client<Connection>> {
    let roots = if opts.has("insecure") {
        None
    } else {
        authorities(opts)?
    };
    let identity = identity(opts)?;
    let (oldest, newest) = versions(opts)?;
    let settings = bu_tls::Settings {
        trust: match &roots {
            _ if opts.has("insecure") => Trust::Anyone,
            Some(roots) => Trust::Only(roots),
            None => Trust::System,
        },
        protocols: speech.protocols(opts),
        identity: identity.as_ref(),
        oldest,
        newest,
    };
    Client::connect(connection, host, &settings).map_err(|e| match Fault::of(&e) {
        Some(Fault::Untrusted(reason)) => message(60, format!("SSL certificate problem: {reason}")),
        _ if e.kind() == io::ErrorKind::InvalidData => {
            message(35, format!("TLS connect error: {e}"))
        }
        _ if e.kind() == io::ErrorKind::NotFound => {
            message(77, format!("error setting certificate file: {e}"))
        }
        _ if transport(e) == TIME => TIME,
        _ => (35, "TLS connect error: the connection ended"),
    })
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

/// The protocol of a connection, and the bytes read ahead of their use.
enum Talk {
    One(BufReader<Wire>),
    /// Its bytes look like those of HTTP/1.1.
    Two(Box<BufReader<Two>>),
}

/// What a connection leads to. A request can use any connection for the same
/// place, as the options that shape one are the same for all of them.
#[derive(PartialEq)]
pub(crate) struct Place {
    pub(crate) path: Path,
    /// The server and its host and port, unless a proxy reads the requests
    /// and so takes those for any server.
    server: Option<(Vec<u8>, u16, Vec<u8>, bool)>,
}
impl Place {
    pub(crate) fn new(opts: &Options, url: &Url, path: Path) -> Result<Self> {
        let server = match path.reader() {
            Some(_) => None,
            None => {
                let (host, port) = route::direct(opts, url)?;
                Some((host, port, url.host.clone(), url.scheme == Scheme::Https))
            }
        };
        Ok(Self { path, server })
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
}

/// The most bytes to read of a body that no one wants, for the sake of the
/// connection.
const SPARE: u64 = 1 << 20;

impl Line {
    /// Connect to the server of a URL. The headers of a proxy that opens a
    /// tunnel go to `headers`.
    pub(crate) fn open(
        opts: &Options,
        url: &Url,
        place: Place,
        speech: Speech,
        deadline: Option<Instant>,
        headers: &mut Vec<u8>,
        connects: &mut usize,
    ) -> Result<Self> {
        let connection = reach(opts, url, &place.path, deadline, headers, connects)?;
        let secure = url.scheme == Scheme::Https;
        let kept = connection.clone();
        let (wire, two): (Wire, bool) = if secure {
            let tls = self::secure(opts, connection, &url.host, speech)?;
            let two = tls.protocol() == Some(b"h2");
            (Box::new(tls), two)
        } else {
            let two = speech == Speech::OnlyTwo && place.path.reader().is_none();
            (Box::new(connection), two)
        };
        let talk = if two {
            let until = kept.duplex().map_err(transport)?;
            Talk::Two(Box::new(BufReader::new(h2::Exchange::new(wire, until))))
        } else {
            Talk::One(BufReader::new(wire))
        };
        Ok(Self {
            place,
            talk,
            connection: kept,
            secure,
        })
    }
    pub(crate) fn remote(&self) -> &[u8] {
        &self.connection.remote
    }
    /// Whether the connection can take another request, as far as this side
    /// can tell.
    pub(crate) fn fit(&mut self) -> bool {
        // The time limit of the last transfer means nothing here.
        self.settle(None);
        let Talk::One(input) = &mut self.talk else {
            return !self.connection.closed();
        };
        let socket = &self.connection.socket;
        let quiet = socket.set_nonblocking(true).is_ok() && input.get_mut().quiet();
        socket.set_nonblocking(false).is_ok() && quiet
    }
    pub(crate) fn settle(&self, deadline: Option<Instant>) {
        self.connection.settle(deadline);
    }
    /// Whether requests go out as HTTP/1.1.
    pub(crate) fn old(&self) -> bool {
        matches!(self.talk, Talk::One(_))
    }
    /// Send a request and read the header of its reply.
    pub(crate) fn exchange(
        &mut self,
        request: &[u8],
        body: Option<&[u8]>,
        (rate, deadline): (Option<u64>, Option<Instant>),
        headers: &mut Vec<u8>,
    ) -> std::result::Result<Response, (Again, Error)> {
        let head = request.starts_with(b"HEAD ");
        let silent = |error| (Again::Silent, error);
        let sent = |e: io::Error| silent(sending(e));
        let no = |e: io::Error| (Again::No, failure(e));
        match &mut self.talk {
            Talk::One(input) => {
                let stream = input.get_mut();
                stream.write_all(request).map_err(sent)?;
                let mut paced = Paced::new(&mut *stream, rate, deadline);
                paced.write_all(body.unwrap_or_default()).map_err(sent)?;
                stream.flush().map_err(sent)?;
                let begun = input.fill_buf().map_err(|e| silent(failure(e)))?;
                if begun.is_empty() {
                    return Err(silent((52, "Empty reply from server")));
                }
                let reply = Response::read_switch(input, head, headers);
                let reply = reply.map_err(no)?;
                if reply.status != 101 {
                    return Ok(reply);
                }
            }
            Talk::Two(input) => {
                let two = input.get_mut();
                let asked = two.ask(request, self.secure, body.is_some());
                let sent = asked.and_then(|()| match body {
                    Some(body) => two.send(body, Pace::new(rate, deadline)),
                    None => Ok(()),
                });
                let begun = sent.and_then(|()| input.fill_buf().map(drop));
                begun.map_err(unanswered)?;
                return Response::read_two(input, head, headers).map_err(no);
            }
        }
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
            self.talk = Talk::Two(Box::new(BufReader::new(two)));
        }
        Response::read_two(self, head, headers).map_err(no)
    }
    /// Read a body that no one wants, unless it is long. Then the connection
    /// may be good for the next request, which the result tells.
    pub(crate) fn skip(&mut self, reply: Response) -> Result<bool> {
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
        }
    }
}
impl Read for Line {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match &mut self.talk {
            Talk::One(input) => input.read(buf),
            Talk::Two(input) => input.read(buf),
        }
    }
}
impl BufRead for Line {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        match &mut self.talk {
            Talk::One(input) => input.fill_buf(),
            Talk::Two(input) => input.fill_buf(),
        }
    }
    fn consume(&mut self, n: usize) {
        match &mut self.talk {
            Talk::One(input) => input.consume(n),
            Talk::Two(input) => input.consume(n),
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
    match Fault::of(&error) {
        Some(fault) => message(56, format!("TLS: {fault}")),
        None => transport(error),
    }
}
/// The error of an exchange over HTTP/2 without a reply. Only the server's own
/// word tells that it did nothing with the request.
fn unanswered(error: io::Error) -> (Again, Error) {
    let fault = h2::Fault::of(&error);
    if matches!(fault, Some(h2::Fault::Refused(_))) {
        return (Again::Refused, failure(error));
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
    let mut connection = Connection::new(Socket::Unix(near), Some(end), Vec::new());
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
        let args = entries.split(' ').flat_map(|e| ["--resolve", e]);
        let args: Vec<_> = ["-q"].into_iter().chain(args).map(OsString::from).collect();
        let Ok(opts) = parse(&args) else {
            panic!("bad options")
        };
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
