//! How messages travel: over UDP and TCP, over TLS (RFC 7858), over HTTP/2 with
//! TLS or without it (RFC 8484), and through a proxy that wants to hear where
//! they come from.
use crate::options::Session;
use bu_dns::{ask::Server, talk::Stream};
use bu_http::{
    auth::base64,
    h2::{self, Got, Mux},
    Response,
};
use bu_sys::socket;
use bu_tls::{Authorities, Client, Identity, Reason, Settings, Trust};
use std::{
    io::{self, Read, Write},
    net::{IpAddr, SocketAddr, TcpStream},
    os::{fd::AsFd, unix::ffi::OsStrExt},
};

/// The path that RFC 8484 gives as its example, which servers took up.
pub const PATH: &str = "/dns-query";
/// The largest message.
const MOST: usize = 65535;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Way {
    Udp,
    Tcp,
    Tls,
    /// HTTP/2 over TLS.
    Https,
    /// HTTP/2 over TCP alone.
    Http,
}
impl Way {
    /// The port that servers have for it.
    pub fn port(self) -> u16 {
        match self {
            Self::Udp | Self::Tcp => 53,
            Self::Tls => 853,
            Self::Https => 443,
            Self::Http => 80,
        }
    }
    pub fn secure(self) -> bool {
        matches!(self, Self::Tls | Self::Https)
    }
}

/// What the options say about the way.
#[derive(Clone, Default)]
pub struct Travel {
    pub tls: bool,
    /// An option about TLS came, which stands for TLS where nothing else does.
    pub certain: bool,
    pub http: bool,
    pub plain: bool,
    pub get: bool,
    pub path: Option<String>,
    /// Whether someone has to vouch for the server: those in the file, or those
    /// that the system trusts.
    pub check: bool,
    pub authorities: Option<String>,
    pub host: Option<String>,
    pub certificate: Option<String>,
    pub key: Option<String>,
    pub proxy: Option<Proxy>,
}
/// The header of the PROXY protocol, version 2.
#[derive(Clone, Copy)]
pub struct Proxy {
    /// Where the message comes from and goes to. None says that the proxy asks
    /// for itself.
    pub ends: Option<[SocketAddr; 2]>,
    /// Whether it goes ahead of the encryption, and not into it.
    pub ahead: bool,
}
impl Proxy {
    pub fn header(&self, way: Way) -> Vec<u8> {
        let mut out = b"\r\n\r\n\0\r\nQUIT\n".to_vec();
        let Some(ends) = self.ends else {
            out.extend([0x20, 0, 0, 0]);
            return out;
        };
        let mut data = Vec::new();
        for end in ends {
            match end.ip() {
                IpAddr::V4(ip) => data.extend(ip.octets()),
                IpAddr::V6(ip) => data.extend(ip.octets()),
            }
        }
        data.extend(ends.iter().flat_map(|end| end.port().to_be_bytes()));
        let family = if ends[0].is_ipv4() { 0x10 } else { 0x20 };
        let kind = if way == Way::Udp { 2 } else { 1 };
        out.extend([0x21, family | kind, 0, data.len() as u8]);
        out.extend(data);
        out
    }
}
/// Whether a path can stand in a request (RFC 3986 section 3.3).
pub fn absolute(path: &str) -> bool {
    let known = |b: u8| b.is_ascii_alphanumeric() || b"/-._~!$&'()*+,;=:@%".contains(&b);
    let mut coded = path.split('%').skip(1);
    path.starts_with('/')
        && !path.starts_with("//")
        && path.bytes().all(known)
        && coded.all(|code| code.bytes().take(2).filter(u8::is_ascii_hexdigit).count() == 2)
}

/// What proves who the two sides are, from the files that the options name.
#[derive(Default)]
pub struct Papers {
    authorities: Option<Authorities>,
    identity: Option<Identity>,
}
impl Travel {
    pub fn way(&self, tcp: bool) -> Way {
        match self {
            Self { tls: true, .. } => Way::Tls,
            Self {
                http: true, plain, ..
            } => match plain {
                true => Way::Http,
                false => Way::Https,
            },
            Self { certain: true, .. } => Way::Tls,
            _ if tcp => Way::Tcp,
            _ => Way::Udp,
        }
    }
    /// The way as the statistics name it.
    pub fn name(&self, way: Way) -> &'static str {
        match (way, self.get) {
            (Way::Udp, _) => "UDP",
            (Way::Tcp, _) => "TCP",
            (Way::Tls, _) => "TLS",
            (Way::Https, false) => "HTTPS",
            (Way::Https, true) => "HTTPS-GET",
            (Way::Http, false) => "HTTP",
            (Way::Http, true) => "HTTP-GET",
        }
    }
    /// Read the files. The error is what to say about them, and what the matter
    /// is with one.
    pub fn papers(&self) -> Result<Papers, (&'static str, String)> {
        const USELESS: &str = "TLS context cannot be created";
        let read = |path: &String| {
            let file = std::path::Path::new(std::ffi::OsStr::from_bytes(path.as_bytes()));
            std::fs::read(file)
                .map_err(|e| (USELESS, format!("{path}: {}", bu_diag::file_error(&e))))
        };
        let mut papers = Papers::default();
        if let Some(path) = &self.authorities {
            let found = Authorities::issuers(&read(path)?);
            let none = || (USELESS, format!("{path}: no certificate of an authority"));
            papers.authorities = Some(found.ok_or_else(none)?);
        }
        papers.identity = match (&self.certificate, &self.key) {
            (None, None) => None,
            (Some(certificate), Some(key)) => {
                let own = Identity::open(&read(certificate)?, &read(key)?, &mut phrase);
                Some(own.map_err(|why| (USELESS, format!("{certificate}, {key}: {why}")))?)
            }
            // The words are dig's own.
            _ => {
                let both =
                    "both TLS client certificate and key file must be specified a the same time";
                return Err((both, String::new()));
            }
        };
        Ok(papers)
    }
}

/// The password of a private key, from the terminal.
fn phrase() -> Option<Vec<u8>> {
    let mut terminal = std::fs::File::options();
    let terminal = terminal.read(true).write(true).open("/dev/tty").ok()?;
    let found =
        bu_sys::accounts::session::read_password(terminal.as_fd(), "Enter PEM pass phrase:");
    found.ok().map(|secret| secret.0.clone())
}

pub trait Duplex: Read + Write {}
impl<T: Read + Write> Duplex for T {}

fn other(why: &'static str) -> io::Error {
    io::Error::other(why)
}
/// An error of TLS or HTTP/2 in dig's words. All others stay as they are.
fn plainly(e: io::Error) -> io::Error {
    match e.kind() {
        io::ErrorKind::InvalidData if h2::Fault::of(&e).is_some() => other("unexpected error"),
        io::ErrorKind::InvalidData => other("TLS error"),
        _ => e,
    }
}
/// A connection whose errors are in dig's words.
struct Plainly<S>(S);
impl<S: Read> Read for Plainly<S> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        self.0.read(out).map_err(plainly)
    }
}
impl<S: Write> Write for Plainly<S> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.0.write(data).map_err(plainly)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.flush().map_err(plainly)
    }
}

pub type Line = Stream<Box<dyn Duplex>>;
/// Why there is no connection.
pub enum Closed {
    Error(io::Error),
    /// No one vouches for the server, for this reason.
    Untrusted(&'static str),
}
impl From<io::Error> for Closed {
    fn from(e: io::Error) -> Self {
        Self::Error(e)
    }
}
impl Session {
    fn dial(&self, to: SocketAddr) -> io::Result<TcpStream> {
        let limit = Some(self.timeout);
        let Some(own) = self.source else {
            return bu_inet::connect(to, limit);
        };
        let socket = socket::create(to, socket::Kind::Stream)?;
        // The same port can be asked from twice in a row.
        socket::set(socket.as_fd(), socket::Setting::ReuseAddress, 1)?;
        socket::set_local(socket.as_fd(), own)?;
        socket::set_remote(socket.as_fd(), to, limit)?;
        let stream = TcpStream::from(socket);
        stream.set_read_timeout(limit)?;
        stream.set_write_timeout(limit)?;
        Ok(stream)
    }
    /// Connect to a server, and send what goes ahead of the messages.
    pub fn open(
        &self,
        travel: &Travel,
        papers: &Papers,
        way: Way,
        server: &Server,
        to: SocketAddr,
    ) -> Result<Line, Closed> {
        let mut stream = self.dial(to)?;
        let (ahead, inside) = match &travel.proxy {
            Some(proxy) if proxy.ahead || !way.secure() => (proxy.header(way), Vec::new()),
            Some(proxy) => (Vec::new(), proxy.header(way)),
            None => Default::default(),
        };
        stream.write_all(&ahead)?;
        if !way.secure() {
            return Ok(Stream(Box::new(stream)));
        }
        let host = travel.host.as_ref().unwrap_or(&server.name).as_bytes();
        let protocol: &[u8] = if way == Way::Tls { b"dot" } else { b"h2" };
        let settings = Settings {
            trust: match &papers.authorities {
                _ if !travel.check => Trust::Anyone,
                Some(own) => Trust::Only(own),
                None => Trust::System,
            },
            protocols: &[protocol],
            identity: papers.identity.as_ref(),
            ..Settings::default()
        };
        let client =
            Client::connect(stream, host, &settings).map_err(|e| match bu_tls::Fault::of(&e) {
                // The system has no authorities at all.
                None if e.kind() == io::ErrorKind::NotFound => {
                    Closed::Untrusted("no usable trust anchors in /etc/ssl/certs")
                }
                Some(bu_tls::Fault::Untrusted(Reason::Name)) => {
                    Closed::Untrusted(match bu_tls::address(host) {
                        Some(_) => "IP address mismatch",
                        None => "hostname mismatch",
                    })
                }
                Some(bu_tls::Fault::Untrusted(reason)) => Closed::Untrusted(reason.text()),
                _ => Closed::Error(plainly(e)),
            })?;
        if way == Way::Https && client.protocol() != Some(b"h2") {
            return Err(other("ALPN for HTTP/2 failed").into());
        }
        let mut client = Plainly(client);
        client.write_all(&inside)?;
        Ok(Stream(Box::new(client)))
    }
}
/// Ask over HTTP/2, and take the message from the reply.
pub fn exchange(
    line: Line,
    travel: &Travel,
    way: Way,
    server: &Server,
    port: u16,
    message: &[u8],
) -> io::Result<Vec<u8>> {
    let host = match server.name.split('%').next() {
        Some(address) if address.contains(':') => format!("[{address}]"),
        _ => server.name.clone(),
    };
    let path = travel.path.as_deref().unwrap_or(PATH);
    const KIND: &str = "application/dns-message";
    let (start, body): (_, &[u8]) = match travel.get {
        true => {
            let coded = String::from_utf8_lossy(&base64(message)).into_owned();
            let coded = coded
                .trim_end_matches('=')
                .replace('+', "-")
                .replace('/', "_");
            (format!("GET {path}?dns={coded}"), &[])
        }
        false => (format!("POST {path}"), message),
    };
    let mut head = format!("{start} HTTP/1.1\r\nHost: {host}:{port}\r\n");
    if !body.is_empty() {
        head += &format!("content-type: {KIND}\r\n");
    }
    head += &format!("accept: {KIND}\r\n");
    if !body.is_empty() {
        head += &format!("content-length: {}\r\n", body.len());
    }
    head += "cache-control: no-cache, no-store, must-revalidate\r\n\r\n";

    let mut mux = Mux::new(line.0);
    let id = mux.ask(head.as_bytes(), way == Way::Https, !body.is_empty(), |_| {})?;
    if !body.is_empty() {
        mux.part(id, body);
        mux.finish(id);
    }
    let (mut all, mut part) = (Vec::new(), Vec::new());
    loop {
        part.clear();
        match mux.read(id, &mut part).map_err(plainly)? {
            Got::Bytes => all.append(&mut part),
            Got::End => break,
            Got::Nothing if mux.turn().map_err(plainly)? => {}
            Got::Nothing => return Err(io::ErrorKind::TimedOut.into()),
        }
        // The fields before the message have a limit of their own.
        if all.len() > 2 * MOST {
            return Err(other("failure"));
        }
    }
    let mut rest = &all[..];
    let reply = Response::read_two(&mut rest, false, &mut Vec::new());
    match reply {
        Ok(reply) if reply.status == 200 && rest.len() <= MOST => Ok(rest.to_vec()),
        _ => Err(other("failure")),
    }
}
