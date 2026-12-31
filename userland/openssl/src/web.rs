//! What the commands that speak HTTP have in common: places, connections that end in time, and
//! the requests that a server reads (RFC 9112).
use super::{args::Args, fail, fault, Result};
use bu_cipher::pem;
use std::{
    io::{self, ErrorKind, Read, Write},
    net::TcpStream,
    time::Instant,
};

/// A connection that ends at a moment, however slowly the other side sends.
pub struct Line {
    pub stream: TcpStream,
    pub end: Option<Instant>,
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

/// A server, or a proxy on the way to it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    /// Whose messages speak of it.
    pub who: &'static str,
    pub safe: bool,
    pub host: String,
    pub port: u16,
    pub path: String,
}
/// Without what a line of HTTP cannot have in it.
pub fn is_plain(text: &str) -> bool {
    text.bytes().all(|b| b > 32 && b != 127)
}
impl Place {
    /// `http://user@host:port/path?query#fragment`, of which the host alone has to be there.
    pub fn url(who: &'static str, text: &str) -> Option<Self> {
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
            who,
            safe,
            host,
            port,
            path: format!("{slash}{path}"),
        })
        .filter(|own| is_plain(&own.path))
    }
    /// The host as a line of HTTP has it, with a port that is not the usual one.
    pub fn shown(&self, always: bool) -> String {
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
    pub fn proxy(&self, own: &Args) -> Result<Option<Self>> {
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
        match Self::url(self.who, &text) {
            Some(own) => Ok(Some(own)),
            None => fail(format!("{}: {text} is no proxy", self.who)),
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
    pub fn connect(&self, end: Option<Instant>) -> Result<Line> {
        let host = &self.host;
        let family = bu_inet::Family::Any;
        let found = bu_inet::endpoints_of(host.as_bytes(), self.port, family);
        let found = found.map_err(|e| {
            fault(format!(
                "{}: {host}: {}",
                self.who,
                bu_inet::lookup_reason(&e)
            ))
        })?;
        let stream = bu_inet::try_addresses(&found, |address| {
            let left = end.map(|own| own.saturating_duration_since(Instant::now()));
            bu_inet::connect(address, left)
        });
        match stream {
            Ok(stream) => {
                let _ = stream.set_nodelay(true);
                Ok(Line { stream, end })
            }
            Err(e) => fail(format!("{}: {host}: {}", self.who, bu_diag::file_error(&e))),
        }
    }
}
/// A host and a port, by its number or by its name. An address of IPv6 stands in brackets.
pub fn split(text: &str, usual: u16) -> Option<(String, u16)> {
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
pub fn why(e: &io::Error) -> String {
    match e.kind() {
        ErrorKind::TimedOut => "It takes too long".into(),
        ErrorKind::UnexpectedEof => "The connection ended too early".into(),
        _ => bu_diag::file_error(e),
    }
}
/// The answer of a proxy that is asked for a tunnel, byte by byte, as TLS follows it.
pub fn tunnel(line: &mut Line) -> io::Result<()> {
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
/// The most that the lines ahead of a request can have, and the request itself.
pub const HEAD: usize = 1 << 16;
pub const BODY: usize = 1 << 20;

/// The first line of a message, for a message about it.
pub fn first_line(raw: &[u8]) -> String {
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
/// Whether the connection stays open behind a request (RFC 9112 section 9.3).
fn lasts(head: &str) -> bool {
    let newer = head.lines().next().is_some_and(|own| own.ends_with("/1.1"));
    let fields = head.lines().filter_map(|own| own.split_once(':'));
    let mut own = fields.filter(|own| own.0.eq_ignore_ascii_case("connection"));
    match own.next() {
        Some((_, own)) if newer => !own.trim().eq_ignore_ascii_case("close"),
        Some((_, own)) => own.trim().eq_ignore_ascii_case("keep-alive"),
        None => newer,
    }
}
/// Read a request of HTTP. Its first line comes back too, and whether the client wants to send
/// another one.
pub fn call(from: &mut impl Read, path: &str) -> io::Result<(String, Call, bool)> {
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
                false => Ok((first_line(&raw), Call::Foreign, false)),
            };
        }
    };
    let first = first_line(&raw);
    let head = String::from_utf8_lossy(&raw[..end]).into_owned();
    let lasts = lasts(&head);
    let mut lines = head.lines();
    let mut words = lines.next().unwrap_or_default().split(' ');
    let (method, target) = (words.next().unwrap_or_default(), words.next());
    let version = words.next().unwrap_or("HTTP/1.0");
    let (Some(target), true) = (target, version.starts_with("HTTP/1.")) else {
        return Ok((first, Call::Foreign, false));
    };
    match method {
        "GET" => {
            // Appendix A.1: the request in Base64 behind the path of the responder.
            let within = target.strip_prefix(path.trim_end_matches('/'));
            let own = within.unwrap_or(target).trim_start_matches('/');
            let own = bu_http::url::decode(own.as_bytes());
            let own = pem::decode(&own).unwrap_or_default();
            Ok((first, Call::Asks(own), lasts))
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
                        _ => return Ok((first, Call::Foreign, false)),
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
            Ok((first, Call::Asks(body), lasts))
        }
        _ => Ok((first, Call::Method, false)),
    }
}
/// Where the head of a message ends, behind its empty line.
fn ended(raw: &[u8]) -> Option<usize> {
    let long = raw.windows(4).position(|own| own == b"\r\n\r\n");
    let short = raw.windows(2).position(|own| own == b"\n\n");
    let all = [long.map(|at| at + 4), short.map(|at| at + 2)];
    all.into_iter().flatten().min()
}
