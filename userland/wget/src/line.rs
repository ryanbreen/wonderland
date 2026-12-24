//! The connection of a request: an address that answers, TLS, and a server
//! that takes another request after the reply.
use super::*;
use bu_http::{Request, Response};
use bu_inet::Family;
use bu_tls::{Authorities, Client, Fault, Identity, IdentityError, Settings, Trust, Version};
use std::io::ErrorKind::{
    ConnectionReset, NotFound, PermissionDenied, TimedOut, UnexpectedEof, WouldBlock,
};

/// What the options say about TLS.
#[derive(Default)]
pub(super) struct Security {
    /// --no-check-certificate.
    pub insecure: bool,
    pub authority: Option<OsString>,
    pub directory: Option<OsString>,
    /// The file with a certificate, and whether it is DER.
    pub certificate: (Option<OsString>, bool),
    pub key: (Option<OsString>, bool),
    pub protocol: Protocol,
}
/// The versions of TLS that --secure-protocol leaves.
#[derive(Clone, Copy, Default, PartialEq)]
pub(super) enum Protocol {
    /// From TLS 1.2 up, also for a name of an older version of TLS.
    #[default]
    Any,
    Newest,
    /// SSL, which no program should speak.
    Never,
}
impl Protocol {
    pub fn read(name: &[u8]) -> Option<Self> {
        Some(match &name.to_ascii_lowercase()[..] {
            b"auto" | b"pfs" | b"tlsv1" | b"tlsv1_1" | b"tlsv1_2" => Self::Any,
            b"tlsv1_3" => Self::Newest,
            b"sslv2" | b"sslv3" => Self::Never,
            _ => return None,
        })
    }
}

/// TLS failed, which counts as a network failure. A time limit that passed
/// stays one.
fn failed(error: io::Error) -> io::Error {
    if passed(&error) {
        error
    } else {
        io::Error::other(error)
    }
}
/// Whether a time limit passed.
fn passed(error: &io::Error) -> bool {
    matches!(error.kind(), WouldBlock | TimedOut)
}
fn wrong(text: String) -> io::Error {
    io::Error::new(PermissionDenied, text)
}
impl Security {
    /// The authorities of --ca-certificate and --ca-directory. None leaves it
    /// to the system.
    fn authorities(&self) -> Result<Option<Authorities>> {
        let failed = |name| {
            let name = bu_quote::locale(name);
            wrong(format!("cannot load CA certificates from {name}"))
        };
        let mut roots = None;
        if let Some(name) = &self.authority {
            let text = std::fs::read(name).ok();
            let found = text.and_then(|text| Authorities::read(&text));
            roots = Some(found.ok_or_else(|| failed(name))?);
        }
        if let Some(name) = &self.directory {
            let more = Authorities::directory(Path::new(name)).ok_or_else(|| failed(name))?;
            match &mut roots {
                Some(roots) => roots.join(more),
                None => roots = Some(more),
            }
        }
        Ok(roots)
    }
    /// The certificate and the key to show. Either file can hold both.
    fn identity(&self) -> Result<Option<Identity>> {
        let given = |(name, der): &'_ (Option<OsString>, bool)| Some((name.clone()?, *der));
        let key = given(&self.key);
        let Some((chain, chain_der)) = given(&self.certificate).or(key.clone()) else {
            return Ok(None);
        };
        let (secret, secret_der) = key.unwrap_or_else(|| (chain.clone(), chain_der));
        let failed = |what: &str, name: &OsString| {
            let name = bu_quote::locale(name);
            wrong(format!("cannot use the {what} in {name}"))
        };
        let read = |what: &str, name: &OsString, der: bool| {
            let data = std::fs::read(name).ok();
            // A DER file starts with the tag of a sequence.
            let data = data.filter(|data| (data.first() == Some(&48)) == der);
            data.ok_or_else(|| failed(what, name))
        };
        let certificates = read("certificate", &chain, chain_der)?;
        let private = read("private key", &secret, secret_der)?;
        Identity::read(&certificates, &private)
            .map(Some)
            .map_err(|error| match error {
                IdentityError::Certificate => failed("certificate", &chain),
                IdentityError::Key => failed("private key", &secret),
                IdentityError::Encrypted => wrong(format!(
                    "the private key in {} has a password",
                    bu_quote::locale(&secret)
                )),
                IdentityError::Mismatch => {
                    wrong("the private key belongs to another certificate".into())
                }
            })
    }
    fn wrap(&self, tcp: TcpStream, host: &[u8]) -> Result<Client<TcpStream>> {
        let roots = if self.insecure {
            None
        } else {
            self.authorities()?
        };
        let oldest = match self.protocol {
            Protocol::Any => Version::Tls12,
            Protocol::Newest => Version::Tls13,
            Protocol::Never => return Err(io::Error::other("SSL is not supported, only TLS")),
        };
        let identity = self.identity()?;
        let settings = Settings {
            trust: match &roots {
                _ if self.insecure => Trust::Anyone,
                Some(roots) => Trust::Only(roots),
                None => Trust::System,
            },
            protocols: &[],
            identity: identity.as_ref(),
            oldest,
            newest: Version::Tls13,
            suites: &[],
            groups: &[],
            schemes: &[],
        };
        // Status 5 is for a server that no one vouches for.
        Client::connect(tcp, host, &settings).map_err(|e| match Fault::of(&e) {
            Some(Fault::Untrusted(_)) => io::Error::new(PermissionDenied, e),
            _ if e.kind() == NotFound => io::Error::new(PermissionDenied, e),
            _ => failed(e),
        })
    }
}

/// A time limit of zero stands for none.
pub(super) fn limits(opt: &Options) -> (Option<Duration>, Option<Duration>) {
    let connect = opt.connect_timeout.unwrap_or(Duration::from_secs(60));
    let some = |time: Duration| Some(time).filter(|t| !t.is_zero());
    (some(connect), opt.read_timeout.and_then(some))
}
pub(super) fn connect(opt: &Options, u: &Url) -> Result<TcpStream> {
    let (limit, read) = limits(opt);
    let addresses = opt.family.order(&bu_inet::endpoints(&u.host, u.port)?);
    if addresses.is_empty() {
        let kind = if opt.family == Family::V4 { 4 } else { 6 };
        return Err(io::Error::other(format!("no IPv{kind} address")));
    }
    let stream = bu_inet::race(&addresses, bu_inet::HEAD_START, limit)?;
    stream.set_read_timeout(read)?;
    stream.set_write_timeout(read)?;
    Ok(stream)
}

trait Stream: Read + Write {
    /// Whether nothing waits on the socket, which does not block now, that the
    /// next request would take for its reply.
    fn quiet(&mut self) -> bool;
}
impl Stream for TcpStream {
    fn quiet(&mut self) -> bool {
        self.read(&mut [0]).is_err_and(|e| e.kind() == WouldBlock)
    }
}
impl Stream for Client<TcpStream> {
    fn quiet(&mut self) -> bool {
        Client::quiet(self)
    }
}

/// A connection to a server that can carry one request after another.
pub(super) struct Line {
    host: Vec<u8>,
    port: u16,
    secure: bool,
    input: BufReader<Box<dyn Stream>>,
    tcp: TcpStream,
}
impl Line {
    fn open(url: &Url, opt: &Options) -> Result<Self> {
        let tcp = connect(opt, url)?;
        let secure = url.scheme == Scheme::Https;
        let other = tcp.try_clone()?;
        let stream: Box<dyn Stream> = if secure {
            if opt.security.insecure {
                opt.say(format_args!(
                    "wget: WARNING: server identity checking is disabled"
                ))
            }
            Box::new(opt.security.wrap(tcp, &url.host)?)
        } else {
            Box::new(tcp)
        };
        Ok(Self {
            host: url.host.clone(),
            port: url.port,
            secure,
            input: BufReader::new(stream),
            tcp: other,
        })
    }
    fn leads(&self, url: &Url) -> bool {
        self.secure == (url.scheme == Scheme::Https)
            && self.port == url.port
            && self.host == url.host
    }
    /// Whether the connection can take another request, as far as this side
    /// can tell.
    fn fit(&mut self) -> bool {
        let quiet = self.tcp.set_nonblocking(true).is_ok() && self.input.get_mut().quiet();
        self.tcp.set_nonblocking(false).is_ok() && quiet
    }
}

/// The body of a reply, on the connection that brings it.
pub(super) struct Body<'a> {
    line: Line,
    opt: &'a Options,
    lasts: bool,
}
impl Read for Body<'_> {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize> {
        self.line.input.read(buf)
    }
}
impl BufRead for Body<'_> {
    fn fill_buf(&mut self) -> Result<&[u8]> {
        self.line.input.fill_buf()
    }
    fn consume(&mut self, n: usize) {
        self.line.input.consume(n)
    }
}
impl Body<'_> {
    /// Leave the connection to the next request. The body was read to its end.
    pub fn keep(self) {
        if self.lasts && self.line.input.buffer().is_empty() {
            *self.opt.line.borrow_mut() = Some(self.line);
        }
    }
    /// Read a body that no one wants for the sake of the connection, unless
    /// it is long.
    pub fn skip(mut self, reply: Response) {
        const SPARE: u64 = 64 * 1024;
        if !self.lasts || reply.length().is_some_and(|n| n > SPARE) {
            return;
        }
        let mut rest = reply.body(&mut self).take(SPARE + 1);
        if io::copy(&mut rest, &mut io::sink()).is_ok_and(|n| n <= SPARE) {
            self.keep()
        }
    }
}

/// Send a request, over the connection of the last one if it leads to the
/// same server, and read the header of the reply. `again` lets the request go
/// out once more if the server ends that connection without a reply, as it can
/// at any time between two requests.
pub(super) fn send<'a>(
    url: &Url,
    opt: &'a Options,
    (head, again): (bool, bool),
    request: &Request,
    body: Option<&[u8]>,
) -> Result<(Response, Body<'a>)> {
    let kept = opt.line.take();
    let mut kept = kept.filter(|line| line.leads(url));
    kept.take_if(|line| !line.fit());
    loop {
        let again = again && kept.is_some();
        let mut line = match kept.take() {
            Some(line) => line,
            None => Line::open(url, opt)?,
        };
        let sent = request.send(line.input.get_mut(), body);
        let begun = sent.and_then(|()| Ok(!line.input.fill_buf()?.is_empty()));
        match begun {
            Ok(true) => {}
            Ok(false) if again => continue,
            Err(e) if again && !passed(&e) => continue,
            Ok(false) => return Err(io::Error::new(UnexpectedEof, "No data received.")),
            // In TLS 1.3 a server can refuse a certificate this late.
            Err(e) if Fault::of(&e).is_some() => return Err(failed(e)),
            // The system has several names for a connection that is lost, and one
            // of them would pass for trouble with the output.
            Err(e) if e.raw_os_error().is_some() && !passed(&e) => {
                return Err(io::Error::new(ConnectionReset, e));
            }
            Err(e) => return Err(e),
        }
        let reply = if opt.show {
            Response::read(&mut line.input, head, opt.messages.writer())?
        } else {
            Response::read(&mut line.input, head, io::sink())?
        };
        let lasts = reply.lasts() && !opt.single_use;
        return Ok((reply, Body { line, opt, lasts }));
    }
}
