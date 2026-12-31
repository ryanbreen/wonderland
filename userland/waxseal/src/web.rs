//! One connection to an ACME server, or to the interface of a provider, kept open from request
//! to request.
use crate::{stop, talk::Talk, Failure};
use bu_http::url::{Scheme, Url};
use bu_http::{Request, Response};
use bu_inet::Family;
use bu_tls::{Authorities, Client, Settings, Trust};
use std::cell::Cell;
use std::io::{self, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// How long a server can say nothing.
const PATIENCE: Duration = Duration::from_secs(45);
/// A whole answer can take this many times as long.
const WHOLE: u32 = 4;
/// No answer of an ACME server comes near this size.
const MOST: usize = 1 << 22;

/// A connection whose waits end with the time, or with a signal.
struct Wire {
    stream: TcpStream,
    patience: Duration,
    /// When the whole answer has to be there.
    end: Rc<Cell<Instant>>,
}
impl Wire {
    fn wait<T>(&mut self, mut act: impl FnMut(&mut TcpStream) -> io::Result<T>) -> io::Result<T> {
        let end = self.end.get().min(Instant::now() + self.patience);
        // A server that sends a little now and then never comes to the end below.
        if Instant::now() >= end {
            return Err(io::ErrorKind::TimedOut.into());
        }
        loop {
            match act(&mut self.stream) {
                Err(error)
                    if matches!(
                        error.kind(),
                        io::ErrorKind::WouldBlock
                            | io::ErrorKind::TimedOut
                            | io::ErrorKind::Interrupted
                    ) =>
                {
                    if stop::asked() {
                        return Err(io::Error::other("stopped"));
                    }
                    if Instant::now() >= end {
                        return Err(io::ErrorKind::TimedOut.into());
                    }
                }
                done => return done,
            }
        }
    }
}
impl Read for Wire {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.wait(|stream| stream.read(bytes))
    }
}
impl Write for Wire {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.wait(|stream| stream.write(bytes))
    }
    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}
enum Line {
    Plain(Wire),
    /// TLS over another one, which is itself TLS on the way to a proxy that speaks it.
    Secure(Box<Client<Line>>),
}
impl Read for Line {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Plain(wire) => wire.read(bytes),
            Self::Secure(client) => client.read(bytes),
        }
    }
}
impl Write for Line {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        match self {
            Self::Plain(wire) => wire.write(bytes),
            Self::Secure(client) => client.write(bytes),
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Plain(wire) => wire.flush(),
            Self::Secure(client) => client.flush(),
        }
    }
}

pub struct Answer {
    pub status: u16,
    /// Its fields, in order.
    fields: Vec<(String, String)>,
    pub body: Vec<u8>,
}
impl Answer {
    pub fn header(&self, name: &str) -> Option<String> {
        let own = |(key, _): &&(String, String)| key.eq_ignore_ascii_case(name);
        self.fields.iter().find(own).map(|(_, value)| value.clone())
    }
    /// The places that Link fields name with this relation (RFC 8288).
    pub fn links(&self, relation: &str) -> Vec<String> {
        let mut found = Vec::new();
        let own = self
            .fields
            .iter()
            .filter(|(key, _)| key.eq_ignore_ascii_case("Link"));
        for (_, text) in own {
            for link in text
                .split(",<")
                .map(|link| link.trim_start_matches(['<', ' ']))
            {
                let Some((place, rest)) = link.split_once('>') else {
                    continue;
                };
                let is = |part: &str| {
                    let value = part.trim().strip_prefix("rel=");
                    value.is_some_and(|value| value.trim_matches('"') == relation)
                };
                if rest.split([';', ',']).any(is) {
                    found.push(place.to_string());
                }
            }
        }
        found
    }
}

/// A request to the interface of a provider. It can have keys in it, and the answer too, so
/// the log gets neither.
#[derive(Clone, Copy, Default)]
pub struct Call<'c> {
    pub method: &'c str,
    /// The type of its body.
    pub kind: &'c str,
    pub fields: &'c [(&'static str, String)],
    pub body: Option<&'c str>,
    /// Whether the address is one that only the host of this machine answers, over plain HTTP.
    pub near: bool,
    /// Whether the log can have all of it.
    pub open: bool,
}

pub struct Web<'a> {
    talk: &'a Talk,
    agent: String,
    /// None checks nothing.
    trust: Option<Option<Authorities>>,
    kept: Option<(String, BufReader<Line>)>,
    /// Whether the last answer was the last one of its connection.
    closes: bool,
    pub patience: Duration,
    end: Rc<Cell<Instant>>,
}
impl<'a> Web<'a> {
    pub fn new(talk: &'a Talk, agent: String, check: bool) -> Result<Self, Failure> {
        let trust = check.then(|| {
            let names = ["REQUESTS_CA_BUNDLE", "CURL_CA_BUNDLE"];
            let place = names
                .iter()
                .find_map(|name| std::env::var_os(name).filter(|v| !v.is_empty()));
            let Some(place) = place else {
                return Ok(None);
            };
            let path = Path::new(&place);
            let shown = path.display();
            if path.is_dir() {
                return Ok(Some(Authorities::directory(path)));
            }
            let text = crate::files::read(path);
            let text = text.map_err(|error| Failure::io(&shown.to_string(), &error))?;
            match Authorities::read(&text) {
                Some(own) => Ok(Some(own)),
                None => Err(Failure::Plain(format!("{shown}: no certificate in it"))),
            }
        });
        Ok(Self {
            talk,
            agent,
            trust: trust.transpose()?,
            kept: None,
            closes: false,
            patience: PATIENCE,
            end: Rc::new(Cell::new(Instant::now())),
        })
    }

    /// The proxy for this server, from the environment, as other programs find it.
    fn proxy(url: &Url) -> io::Result<Option<Url>> {
        let find = |names: [&str; 2]| {
            let value = names.iter().find_map(|name| std::env::var(name).ok());
            value.filter(|value| !value.trim().is_empty())
        };
        if let Some(list) = find(["no_proxy", "NO_PROXY"]) {
            let host = String::from_utf8_lossy(&url.host).into_owned();
            for part in list.split(',').map(str::trim) {
                let part = part.trim_start_matches('.');
                let below = host
                    .strip_suffix(part)
                    .is_some_and(|rest| rest.ends_with('.'));
                if part == "*" || !part.is_empty() && (host == part || below) {
                    return Ok(None);
                }
            }
        }
        let own = match url.scheme {
            Scheme::Https => find(["https_proxy", "HTTPS_PROXY"]),
            // HTTP_PROXY can be a field of a request that a server got (httpoxy).
            _ => std::env::var("http_proxy").ok(),
        };
        let Some(proxy) = own.or_else(|| find(["all_proxy", "ALL_PROXY"])) else {
            return Ok(None);
        };
        // The address can have a password, so an error does not show it.
        let read = Url::parse(proxy.trim().as_bytes()).ok();
        let read = read.filter(|proxy| !proxy.scheme.is_ftp());
        read.map(Some).ok_or_else(|| {
            io::Error::other(
                "the proxy in the environment has no address that begins with http:// or https://",
            )
        })
    }

    fn reach(&self, host: &[u8], port: u16) -> io::Result<Wire> {
        let addresses = bu_inet::endpoints(host, port)?;
        let addresses = Family::Any.order(&addresses);
        let pause = Duration::from_millis(250);
        let stream = bu_inet::race(
            &addresses,
            pause,
            Some(self.patience.min(Duration::from_secs(20))),
        )?;
        // Short waits, so that a signal is seen soon.
        stream.set_read_timeout(Some(Duration::from_secs(1)))?;
        stream.set_write_timeout(Some(Duration::from_secs(1)))?;
        Ok(Wire {
            stream,
            patience: self.patience,
            end: self.end.clone(),
        })
    }
    /// Speak TLS on a line, and check who is at its other end.
    fn secure(&self, line: Line, host: &[u8]) -> io::Result<Line> {
        let trust = match &self.trust {
            None => Trust::Anyone,
            Some(None) => Trust::System,
            Some(Some(own)) => Trust::Only(own),
        };
        let settings = Settings {
            trust,
            ..Settings::default()
        };
        let client = Client::connect(line, host, &settings)?;
        Ok(Line::Secure(Box::new(client)))
    }
    fn open(&self, url: &Url, near: bool) -> io::Result<BufReader<Line>> {
        let proxy = if near { None } else { Self::proxy(url)? };
        let line = match proxy {
            None => Line::Plain(self.reach(&url.host, url.port)?),
            Some(proxy) => {
                let mut line = Line::Plain(self.reach(&proxy.host, proxy.port)?);
                // Before it gets the login.
                if proxy.scheme == Scheme::Https {
                    line = self.secure(line, &proxy.host).map_err(|error| {
                        io::Error::other(format!("the proxy: {}", reason(&error)))
                    })?;
                }
                let place = [&url.host[..], b":", url.port.to_string().as_bytes()].concat();
                let mut request = Request::new(b"CONNECT", &place, &place)?;
                request.set(b"User-Agent", self.agent.as_bytes())?;
                if let Some(login) = &proxy.login {
                    let field = bu_http::auth::basic_field(&bu_http::url::decode(login));
                    request.set(b"Proxy-Authorization", &field)?;
                }
                request.send(&mut line, None)?;
                // A byte at a time, as TLS begins right after the answer.
                let mut one = BufReader::with_capacity(1, &mut line);
                let answer = Response::read(&mut one, true, io::sink())?;
                if answer.status / 100 != 2 {
                    let status = answer.status;
                    return Err(io::Error::other(format!(
                        "the proxy answered with status {status}"
                    )));
                }
                line
            }
        };
        if url.scheme == Scheme::Http {
            return Ok(BufReader::new(line));
        }
        self.secure(line, &url.host).map(BufReader::new)
    }

    fn once(
        &mut self,
        url: &Url,
        call: &Call,
        input: &mut BufReader<Line>,
    ) -> io::Result<Answer> {
        let mut request = Request::new(call.method.as_bytes(), &url.authority, &url.target)?;
        if self.agent.is_empty() {
            request.remove(b"User-Agent");
        } else {
            request.set(b"User-Agent", self.agent.as_bytes())?;
        }
        if call.body.is_some() {
            request.set(b"Content-Type", call.kind.as_bytes())?;
        }
        for (name, value) in call.fields {
            request.set(name.as_bytes(), value.as_bytes())?;
        }
        request.send(input.get_mut(), call.body.map(str::as_bytes))?;
        let head = call.method == "HEAD";
        let mut raw = Vec::new();
        let answer = loop {
            raw.clear();
            let answer = Response::read_raw(input, head, &mut raw)?;
            if !matches!(answer.status, 100..=199) {
                break answer;
            }
        };
        let (status, lasts) = (answer.status, answer.lasts());
        let mut whole = Whole(Vec::new());
        answer.copy_body(input, &mut whole)?;
        let fields = String::from_utf8_lossy(&raw).into_owned();
        if call.open {
            self.talk.debug(&format!(
                "Received response:\n{}\n{}",
                fields.replace('\r', "").trim_end(),
                String::from_utf8_lossy(&whole.0)
            ));
        } else {
            self.talk
                .debug(&format!("Received a response with status {status}"));
        }
        let fields = fields.lines().filter_map(|line| {
            let (key, value) = line.split_once(':')?;
            Some((key.to_string(), value.trim().to_string()))
        });
        self.closes = !lasts;
        Ok(Answer {
            status,
            fields: fields.collect(),
            body: whole.0,
        })
    }
    /// Send a request and get its answer, whatever its status.
    pub fn ask(&mut self, method: &str, url: &str, body: Option<&str>) -> Result<Answer, Failure> {
        let mut place = Url::parse(url.as_bytes())
            .map_err(|_| Failure::Unexpected(format!("The server's address {url} is no URL")))?;
        let call = Call {
            method,
            kind: "application/jose+json",
            body,
            open: true,
            ..Call::default()
        };
        for _ in 0..6 {
            let answer = self.fetch(&place, &call)?;
            let moved = matches!(answer.status, 301 | 302 | 303 | 307 | 308);
            let next = answer
                .header("Location")
                .filter(|_| moved && method == "GET");
            let Some(next) = next else {
                return Ok(answer);
            };
            place = place.resolve(next.as_bytes()).map_err(|_| {
                Failure::Unexpected(format!("{url} leads to {next}, which is no URL"))
            })?;
        }
        Err(Failure::Unexpected(format!(
            "{url} leads on without an end"
        )))
    }
    /// Ask a provider. What it answers is not followed to another place, which would get the
    /// keys.
    pub fn call(&mut self, url: &str, call: &Call) -> Result<Answer, Failure> {
        let place = Url::parse(url.as_bytes())
            .map_err(|_| Failure::Plain("the address of the provider is no URL".into()))?;
        if call.method != "GET" {
            // One that was sent on a connection that ends then could count twice.
            self.kept = None;
        }
        self.fetch(&place, call)
    }
    fn fetch(&mut self, url: &Url, call: &Call) -> Result<Answer, Failure> {
        stop::check()?;
        let method = call.method;
        let path = String::from_utf8_lossy(&url.target).into_owned();
        let host = String::from_utf8_lossy(&url.host).into_owned();
        let local = bu_tls::address(&url.host).map_or(host == "localhost", |ip| ip.is_loopback());
        if url.scheme != Scheme::Https && !(url.scheme == Scheme::Http && (local || call.near)) {
            return Err(Failure::Unexpected(format!(
                "waxseal talks to a server on another machine only over https, and not to {}",
                String::from_utf8_lossy(&url.authority)
            )));
        }
        let place = format!("{:?} {}:{}", url.scheme, host, url.port);
        self.talk.debug(&format!(
            "Sending {method} request to {}{path}{}",
            String::from_utf8_lossy(&url.authority),
            call.body
                .filter(|_| call.open)
                .map(|body| format!(":\n{body}"))
                .unwrap_or_default()
        ));
        let failed = |error: io::Error| {
            if stop::asked() {
                return Failure::Stopped;
            }
            Failure::Unexpected(format!("Requesting {host}{path}: {}", reason(&error)))
        };
        self.end.set(Instant::now() + self.patience * WHOLE);
        let kept = self.kept.take().filter(|(own, _)| *own == place);
        if let Some((_, mut input)) = kept {
            match self.once(url, call, &mut input) {
                Ok(answer) => {
                    self.keep(place, input);
                    return Ok(answer);
                }
                // The server closed it in the meantime. A request that it did get cannot
                // count twice, as its nonce is used up then.
                Err(error) if !stop::asked() && error.kind() != io::ErrorKind::TimedOut => {
                    self.talk
                        .debug(&format!("Connecting again: {}", reason(&error)));
                }
                Err(error) => return Err(failed(error)),
            }
        }
        let mut input = self.open(url, call.near).map_err(failed)?;
        let answer = self.once(url, call, &mut input).map_err(failed)?;
        self.keep(place, input);
        Ok(answer)
    }
    fn keep(&mut self, place: String, input: BufReader<Line>) {
        if !self.closes {
            self.kept = Some((place, input));
        }
    }
}

/// A body that does not grow without an end.
struct Whole(Vec<u8>);
impl Write for Whole {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.0.len() + bytes.len() > MOST {
            return Err(io::Error::other("the answer is too long"));
        }
        self.0.extend(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Why there was no answer.
fn reason(error: &io::Error) -> String {
    if let Some(fault) = bu_tls::Fault::of(error) {
        return match fault {
            bu_tls::Fault::Untrusted(why) => format!(
                "the server is not the one it says it is: {}. An authority of your own goes in \
                 the environment variable REQUESTS_CA_BUNDLE",
                why.text()
            ),
            fault => fault.to_string(),
        };
    }
    match error.kind() {
        io::ErrorKind::TimedOut => "the server does not answer".into(),
        io::ErrorKind::UnexpectedEof => "the server closed the connection".into(),
        _ if error.raw_os_error().is_some() => bu_sys::errno::reason(error),
        _ => {
            let text = error.to_string();
            // What std says about a name that nobody finds.
            if text.contains("lookup address") {
                return bu_inet::lookup_reason(error).into();
            }
            text
        }
    }
}
