//! Requests and responses over HTTP (RFC 6960 appendix A), on both sides.
use super::{
    data::{Request, Response},
    office::Office,
    written, LIMIT,
};
use crate::{args::Args, fail, fault, files::Out, Result};
use bu_cipher::pem;
use bu_tls::{Client, Settings, Trust};
use std::{
    ffi::OsString,
    io::{self, BufReader, ErrorKind, Read, Write},
    net::{Shutdown, SocketAddr, TcpListener, TcpStream},
    sync::{
        atomic::{AtomicI64, Ordering},
        mpsc, Arc, Mutex, PoisonError,
    },
    thread,
    time::{Duration, Instant},
};

/// A connection that ends at a moment, however slowly the other side sends.
struct Line {
    stream: TcpStream,
    end: Option<Instant>,
}
impl Line {
    fn wait(&self) -> io::Result<()> {
        let left = match self.end {
            None => None,
            Some(end) => match end.checked_duration_since(Instant::now()) {
                Some(own) if !own.is_zero() => Some(own),
                _ => return Err(ErrorKind::TimedOut.into()),
            },
        };
        self.stream.set_read_timeout(left)?;
        self.stream.set_write_timeout(left)
    }
}
/// A limit of the system says that nothing would come, which here is that it took too long.
fn late<T>(own: io::Result<T>) -> io::Result<T> {
    own.map_err(|e| match e.kind() {
        ErrorKind::WouldBlock => ErrorKind::TimedOut.into(),
        _ => e,
    })
}
impl Read for Line {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.wait()?;
        late(self.stream.read(buffer))
    }
}
impl Write for Line {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.wait()?;
        late(self.stream.write(data))
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// A responder, or a proxy on the way to it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    safe: bool,
    host: String,
    pub port: u16,
    path: String,
}
/// Without what a line of HTTP cannot have in it.
fn is_plain(text: &str) -> bool {
    text.bytes().all(|b| b > 32 && b != 127)
}
impl Place {
    /// `http://user@host:port/path?query#fragment`, of which the host alone has to be there.
    fn url(text: &str) -> Option<Self> {
        let (safe, rest) = match text.split_once("://") {
            None => (false, text),
            Some((scheme, rest)) => match &scheme.to_ascii_lowercase()[..] {
                "http" => (false, rest),
                "https" => (true, rest),
                _ => return None,
            },
        };
        let rest = rest.split('#').next()?;
        let end = rest.find(['/', '?']).unwrap_or(rest.len());
        let (host, path) = rest.split_at(end);
        let host = host.rsplit_once('@').map_or(host, |own| own.1);
        let (host, port) = split(host, if safe { 443 } else { 80 })?;
        let slash = if path.starts_with('/') { "" } else { "/" };
        Some(Self {
            safe,
            host,
            port,
            path: format!("{slash}{path}"),
        })
        .filter(|own| is_plain(&own.path))
    }
    /// The one that the options name.
    pub fn read(own: &Args) -> Result<Option<Self>> {
        for text in own.all("header") {
            let Some((name, value)) = text.split_once('=') else {
                bu_sys::eprintln!("Missing = in header key=value");
                return Err(own.usage());
            };
            let good = !name.is_empty() && is_plain(name) && !name.contains(':');
            if !good || value.contains(['\r', '\n', '\0']) {
                return fail("ocsp: A field of HTTP cannot be like that of -header");
            }
        }
        let mut place = match own.text("url") {
            None => None,
            Some(text) => match Self::url(&text) {
                Some(own) => Some(own),
                None => return fail("ocsp Error parsing -url argument"),
            },
        };
        if let Some(text) = own.text("host") {
            let Some((host, port)) = split(&text, 80) else {
                return fail(format!("ocsp: {text} is no host with a port"));
            };
            let path = place.map_or("/".into(), |own| own.path);
            place = Some(Self {
                safe: false,
                host,
                port,
                path,
            });
        }
        if let (Some(place), Some(path)) = (&mut place, own.text("path")) {
            let slash = if path.starts_with('/') { "" } else { "/" };
            place.path = format!("{slash}{path}");
            if !is_plain(&place.path) {
                return fail("ocsp: The path has a character that no path can have");
            }
        }
        Ok(place)
    }
    /// The host as a line of HTTP has it, with a port that is not the usual one.
    fn shown(&self, always: bool) -> String {
        let host = match self.host.contains(':') {
            true => format!("[{}]", self.host),
            false => self.host.clone(),
        };
        let usual = if self.safe { 443 } else { 80 };
        match self.port == usual && !always {
            true => host,
            false => format!("{host}:{}", self.port),
        }
    }
    /// The proxy on the way, if the options or the environment name one for this host.
    fn proxy(&self, own: &Args) -> Result<Option<Self>> {
        let variable = |names: [&str; 2]| {
            let mut all = names
                .into_iter()
                .filter_map(|name| std::env::var(name).ok());
            all.find(|own| !own.is_empty())
        };
        let names = match self.safe {
            true => ["https_proxy", "HTTPS_PROXY"],
            false => ["http_proxy", "HTTP_PROXY"],
        };
        let told = own.text("proxy").map(std::borrow::Cow::into_owned);
        let Some(text) = told.or_else(|| variable(names)) else {
            return Ok(None);
        };
        let without = own.text("no_proxy").map(std::borrow::Cow::into_owned);
        let without = without.or_else(|| variable(["no_proxy", "NO_PROXY"]));
        if self.is_in(&without.unwrap_or_default()) {
            return Ok(None);
        }
        match Self::url(&text) {
            Some(own) => Ok(Some(own)),
            None => fail(format!("ocsp: {text} is no proxy")),
        }
    }
    /// Whether a list has this host, or a domain that it is in.
    fn is_in(&self, list: &str) -> bool {
        let host = self.host.to_ascii_lowercase();
        list.split([',', ' ', '\t', '\n']).any(|own| {
            let own = own.trim_start_matches('[').trim_end_matches(']');
            let own = own.trim_start_matches('.').to_ascii_lowercase();
            let within = host.strip_suffix(&own[..]);
            !own.is_empty() && within.is_some_and(|own| own.is_empty() || own.ends_with('.'))
        })
    }
    fn connect(&self, end: Option<Instant>) -> Result<Line> {
        let host = &self.host;
        let family = bu_inet::Family::Any;
        let found = bu_inet::endpoints_of(host.as_bytes(), self.port, family);
        let found =
            found.map_err(|e| fault(format!("ocsp: {host}: {}", bu_inet::lookup_reason(&e))))?;
        let stream = bu_inet::try_addresses(&found, |address| {
            let left = end.map(|own| own.saturating_duration_since(Instant::now()));
            bu_inet::connect(address, left)
        });
        match stream {
            Ok(stream) => {
                let _ = stream.set_nodelay(true);
                Ok(Line { stream, end })
            }
            Err(e) => fail(format!("ocsp: {host}: {}", bu_diag::file_error(&e))),
        }
    }
    /// Send a request there, and give the response.
    pub fn ask(&self, own: &Args, request: &[u8]) -> Result<Vec<u8>> {
        let seconds = own
            .number("timeout")
            .and_then(|own| u64::try_from(own).ok());
        let end = seconds
            .filter(|own| *own > 0)
            .and_then(|own| Instant::now().checked_add(Duration::from_secs(own)));
        let proxy = self.proxy(own)?;
        let way = proxy.as_ref().unwrap_or(self);
        let mut line = way.connect(end)?;
        let stuck = |e: io::Error| fault(format!("ocsp: {}: {}", way.host, why(&e)));
        if !self.safe {
            let target = match proxy {
                Some(_) => format!("http://{}{}", self.shown(true), self.path),
                None => self.path.clone(),
            };
            let head = self.head(own, &target, request.len());
            return exchanged(line, &head, request).map_err(stuck)?;
        }
        if proxy.is_some() {
            let host = self.shown(true);
            let head = format!("CONNECT {host} HTTP/1.0\r\nHost: {host}\r\n\r\n");
            line.write_all(head.as_bytes()).map_err(stuck)?;
            tunnel(&mut line).map_err(stuck)?;
        }
        let head = self.head(own, &self.path, request.len());
        // What the response says stands or falls with the signature in it, as without TLS.
        let settings = Settings {
            trust: Trust::Anyone,
            ..Settings::default()
        };
        let stuck = |e: io::Error| fault(format!("ocsp: {}: {}", self.host, why(&e)));
        let line = Client::connect(line, self.host.as_bytes(), &settings).map_err(stuck)?;
        exchanged(line, &head, request).map_err(stuck)?
    }
    /// The lines ahead of a request, with those of -header.
    fn head(&self, own: &Args, target: &str, size: usize) -> String {
        let mut head = format!("POST {target} HTTP/1.0\r\n");
        let mut more = String::new();
        let mut named = false;
        for text in own.all("header") {
            let (name, value) = text.split_once('=').unwrap_or_default();
            named |= name.eq_ignore_ascii_case("host");
            more += &format!("{name}: {value}\r\n");
        }
        if !named {
            head += &format!("Host: {}\r\n", self.shown(false));
        }
        head += &more;
        head += "Content-Type: application/ocsp-request\r\n";
        format!("{head}Content-Length: {size}\r\n\r\n")
    }
}
/// A host and a port, by its number or by its name. An address of IPv6 stands in brackets.
fn split(text: &str, usual: u16) -> Option<(String, u16)> {
    let (host, port) = match text.strip_prefix('[') {
        Some(rest) => {
            let (host, rest) = rest.split_once(']')?;
            let port = match rest {
                "" => None,
                own => Some(own.strip_prefix(':')?),
            };
            (host, port)
        }
        None => match text.split_once(':') {
            Some((host, port)) => (host, Some(port)),
            None => (text, None),
        },
    };
    let port = match port {
        None => usual,
        Some(own) => bu_inet::service(own.as_bytes(), b"tcp").ok()?,
    };
    (!host.is_empty() && is_plain(host)).then(|| (host.into(), port))
}
fn why(e: &io::Error) -> String {
    match e.kind() {
        ErrorKind::TimedOut => "It takes too long".into(),
        ErrorKind::UnexpectedEof => "The connection ended too early".into(),
        _ => bu_diag::file_error(e),
    }
}
/// The answer of a proxy that is asked for a tunnel, byte by byte, as TLS follows it.
fn tunnel(line: &mut Line) -> io::Result<()> {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") && !head.ends_with(b"\n\n") {
        let mut byte = [0];
        line.read_exact(&mut byte)?;
        head.push(byte[0]);
        if head.len() > HEAD {
            return Err(io::Error::other("the answer of the proxy is too long"));
        }
    }
    let status = head.split(|b| *b == b' ').nth(1).unwrap_or_default();
    match status.first() {
        Some(b'2') => Ok(()),
        _ => Err(io::Error::other(format!(
            "the proxy refuses: {}",
            first_line(&head)
        ))),
    }
}
/// Send a request, and read what comes back: an error of the connection, or of the response.
fn exchanged<S: Read + Write>(
    mut line: S,
    head: &str,
    request: &[u8],
) -> io::Result<Result<Vec<u8>>> {
    line.write_all(&[head.as_bytes(), request].concat())?;
    line.flush()?;
    let mut from = BufReader::new(line);
    let reply = bu_http::Response::read(&mut from, false, io::sink())?;
    if reply.status != 200 {
        return Ok(fail(format!("ocsp: The server answers {}", reply.status)));
    }
    let kind = reply.header(b"Content-Type").unwrap_or_default();
    let kind = kind.split(|b| *b == b';').next().unwrap_or_default();
    if !kind
        .trim_ascii()
        .eq_ignore_ascii_case(b"application/ocsp-response")
    {
        return Ok(fail("ocsp: The server sent something else than a response"));
    }
    let mut raw = Vec::new();
    reply.body(from).take(LIMIT + 1).read_to_end(&mut raw)?;
    if raw.len() as u64 > LIMIT || Response::read(&raw).is_none() {
        return Ok(fail("ocsp: The response of the server is damaged"));
    }
    Ok(Ok(raw))
}

/// The most that the lines ahead of a request can have, and the request itself.
const HEAD: usize = 1 << 16;
const BODY: usize = 1 << 20;
/// How long a client can take if no option says so.
const PATIENCE: u64 = 30;

/// The first line of a message, for a message about it.
fn first_line(raw: &[u8]) -> String {
    let line = raw.split(|b| *b == b'\n').next().unwrap_or_default();
    let line = line.strip_suffix(b"\r").unwrap_or(line);
    let line = &line[..line.len().min(1024)];
    String::from_utf8_lossy(&bu_tls::printable(line)).into_owned()
}
/// What a client sent.
#[derive(Debug, PartialEq, Eq)]
pub enum Call {
    /// A request, which may still be damaged.
    Asks(Vec<u8>),
    /// Something that is no HTTP, or no method of it that asks.
    Foreign,
    Method,
}
/// Read a request of HTTP. Its first line comes back too.
pub fn call(from: &mut impl Read, path: &str) -> io::Result<(String, Call)> {
    let mut raw = Vec::new();
    let mut buffer = [0; 1 << 12];
    let mut more = |raw: &mut Vec<u8>| -> io::Result<bool> {
        let size = from.read(&mut buffer)?;
        raw.extend(&buffer[..size]);
        Ok(size > 0)
    };
    let mut seen = 0;
    let end = loop {
        if let Some(at) = ended(&raw[seen..]) {
            break seen + at;
        }
        // The end of the head may stand across two pieces.
        seen = raw.len().saturating_sub(3);
        if raw.len() > HEAD || !more(&mut raw)? {
            return match raw.is_empty() {
                true => Err(ErrorKind::UnexpectedEof.into()),
                false => Ok((first_line(&raw), Call::Foreign)),
            };
        }
    };
    let first = first_line(&raw);
    let head = String::from_utf8_lossy(&raw[..end]).into_owned();
    let mut lines = head.lines();
    let mut words = lines.next().unwrap_or_default().split(' ');
    let (method, target) = (words.next().unwrap_or_default(), words.next());
    let version = words.next().unwrap_or("HTTP/1.0");
    let (Some(target), true) = (target, version.starts_with("HTTP/1.")) else {
        return Ok((first, Call::Foreign));
    };
    match method {
        "GET" => {
            // Appendix A.1: the request in Base64 behind the path of the responder.
            let within = target.strip_prefix(path.trim_end_matches('/'));
            let own = within.unwrap_or(target).trim_start_matches('/');
            let own = bu_http::url::decode(own.as_bytes());
            Ok((first, Call::Asks(pem::decode(&own).unwrap_or_default())))
        }
        "POST" => {
            let mut size = None;
            for line in lines {
                let Some((name, value)) = line.split_once(':') else {
                    continue;
                };
                if name.eq_ignore_ascii_case("content-length") {
                    match value.trim().parse::<usize>() {
                        Ok(own) if own <= BODY && size.is_none_or(|had| had == own) => {
                            size = Some(own);
                        }
                        _ => return Ok((first, Call::Foreign)),
                    }
                }
            }
            let mut body = raw.split_off(end);
            // Without a length the request itself tells where it ends.
            let is_whole = |body: &[u8]| match size {
                Some(size) => body.len() >= size,
                None => bu_cipher::der::Der(body).read(48).is_some(),
            };
            while !is_whole(&body) && body.len() <= BODY {
                if !more(&mut body)? {
                    break;
                }
            }
            body.truncate(size.unwrap_or(BODY));
            Ok((first, Call::Asks(body)))
        }
        _ => Ok((first, Call::Method)),
    }
}
/// Where the head of a message ends, behind its empty line.
fn ended(raw: &[u8]) -> Option<usize> {
    let long = raw.windows(4).position(|own| own == b"\r\n\r\n");
    let short = raw.windows(2).position(|own| own == b"\n\n");
    let all = [long.map(|at| at + 4), short.map(|at| at + 2)];
    all.into_iter().flatten().min()
}

struct Server {
    office: Office,
    listener: TcpListener,
    path: String,
    patience: Duration,
    /// How many requests are still to be answered.
    left: Option<AtomicI64>,
    goes_on: bool,
    shows: [bool; 2],
    files: [Option<OsString>; 2],
    out: Mutex<Out>,
}
impl Server {
    /// What several clients at once would write goes out one after the other.
    fn tell(&self, says: impl FnOnce(&mut Out)) -> Result<()> {
        let mut out = self.out.lock().unwrap_or_else(PoisonError::into_inner);
        says(&mut out);
        out.finished()
    }
    fn run(&self) -> Result<()> {
        loop {
            let last = self.left.as_ref();
            if last.is_some_and(|own| own.fetch_sub(1, Ordering::SeqCst) < 1) {
                return Ok(());
            }
            let stream = loop {
                match self.listener.accept() {
                    Ok((stream, _)) => break stream,
                    Err(e) => match e.kind() {
                        // The second is a client that went away before its turn.
                        ErrorKind::Interrupted | ErrorKind::ConnectionAborted => {}
                        _ => return fail(format!("ocsp: {}", bu_diag::file_error(&e))),
                    },
                }
            };
            if !self.visit(stream)? && !self.goes_on {
                return fail("");
            }
        }
    }
    /// Answer one client. False for a request that is damaged.
    fn visit(&self, stream: TcpStream) -> Result<bool> {
        let end = Instant::now().checked_add(self.patience);
        let mut line = Line { stream, end };
        let gone = |e: &io::Error| bu_sys::eprintln!("ocsp: {}", why(e));
        let (first, call) = match call(&mut line, &self.path) {
            Ok(own) => own,
            Err(e) => {
                gone(&e);
                return Ok(true);
            }
        };
        bu_sys::eprintln!("ocsp: received request, 1st line: {first}");
        let mut good = true;
        let (status, body) = match call {
            Call::Asks(raw) => {
                match Request::read(&raw) {
                    Some(own) if self.shows[0] => self.tell(|out| out.add(own.show()))?,
                    Some(_) => {}
                    None => {
                        bu_sys::eprintln!("ocsp: error parsing DER-encoded request content");
                        good = false;
                    }
                }
                written(self.files[0].as_deref(), &raw)?;
                // A client can come back once the database can be read again.
                let raw = self.office.answer(&raw).unwrap_or_else(|own| {
                    bu_sys::eprintln!("{}", own.text);
                    Response::failure(3)
                });
                written(self.files[1].as_deref(), &raw)?;
                if let Some(own) = Response::read(&raw).filter(|_| self.shows[1]) {
                    self.tell(|out| out.add(own.show()))?;
                }
                ("200 OK", raw)
            }
            other => {
                bu_sys::eprintln!("ocsp: HTTP request does not begin with GET or POST: {first}");
                good = false;
                match other {
                    Call::Method => ("405 Method Not Allowed\r\nAllow: GET, POST", Vec::new()),
                    _ => ("400 Bad Request", Vec::new()),
                }
            }
        };
        let shown = status.split('\r').next().unwrap_or_default();
        bu_sys::eprintln!("ocsp: sending response, 1st line: HTTP/1.0 {shown}");
        let kind = match body.is_empty() {
            true => "",
            false => "Content-type: application/ocsp-response\r\n",
        };
        let size = body.len();
        let head = format!("HTTP/1.0 {status}\r\n{kind}Content-Length: {size}\r\n\r\n");
        if let Err(e) = line.write_all(&[head.as_bytes(), &body].concat()) {
            gone(&e);
            return Ok(good);
        }
        // What the client has sent besides would make the system throw the answer away.
        let _ = line.stream.shutdown(Shutdown::Write);
        line.end = Instant::now().checked_add(Duration::from_secs(1));
        let _ = io::copy(&mut line.take(HEAD as u64), &mut io::sink());
        Ok(good)
    }
}
pub fn serve(own: &Args, office: Office, port: u16, out: Out) -> Result<()> {
    let places: [SocketAddr; 2] = [([0u16; 8], port).into(), ([0u8; 4], port).into()];
    let listener = TcpListener::bind(&places[..]).map_err(|e| {
        fault(format!(
            "ocsp: error setting accept on port {port}\nocsp: {}",
            bu_diag::file_error(&e)
        ))
    })?;
    let seconds = own
        .number("timeout")
        .and_then(|own| u64::try_from(own).ok());
    let seconds = seconds.filter(|own| *own > 0).unwrap_or(PATIENCE);
    let shows = ["req_text", "resp_text"].map(|name| own.has(name) || own.has("text"));
    let place = Place::read(own)?;
    let server = Server {
        office,
        listener,
        path: place.map_or("/".into(), |own| own.path),
        patience: Duration::from_secs(seconds.min(1 << 32)),
        left: own.number("nrequest").map(AtomicI64::new),
        goes_on: own.has("ignore_err"),
        shows,
        files: ["reqout", "respout"].map(|name| own.value(name).map(Into::into)),
        out: Mutex::new(out),
    };
    if let Ok(place) = server.listener.local_addr() {
        server.tell(|out| out.line(format!("ACCEPT {place} PID={}", std::process::id())))?;
    }
    bu_sys::eprintln!("ocsp: waiting for OCSP client connections...");
    let count = own.number("multi").unwrap_or(1).clamp(1, 256);
    let server = Arc::new(server);
    let (ends, end) = mpsc::channel();
    for _ in 0..count {
        let (server, ends) = (Arc::clone(&server), ends.clone());
        thread::Builder::new()
            .spawn(move || {
                let _ = ends.send(server.run());
            })
            .map_err(|e| fault(format!("ocsp: {}", bu_diag::file_error(&e))))?;
    }
    drop(ends);
    // The first one that fails ends all of them, as the program ends then.
    end.iter().collect::<Result<Vec<()>>>()?;
    Ok(())
}
