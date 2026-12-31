//! Messages over HTTP (RFC 9811), on both sides.
use super::{certificates, client::LARGEST, first, mock::Mock, private, stop, Talk};
use crate::{
    args::Args,
    fail, fault,
    trust::Trust,
    web::{call, is_plain, tunnel, why, Call, Line, Place, HEAD},
    Result,
};
use bu_tls::{x509::Purpose, Client, Identity, IdentityError, Settings};
use std::{
    io::{self, BufReader, ErrorKind, Read, Write},
    net::{Shutdown, SocketAddr, TcpListener, TcpStream},
    sync::{mpsc, Arc, Mutex, PoisonError},
    thread,
    time::{Duration, Instant},
};

const KIND: &str = "application/pkixcmp";

/// A connection to a server, with TLS or without.
enum Wire {
    Plain(Line),
    Safe(Box<Client<Line>>),
}
impl Wire {
    fn line(&mut self) -> &mut Line {
        match self {
            Self::Plain(own) => own,
            Self::Safe(own) => own.get_mut(),
        }
    }
    /// Whether the server neither closed it nor sent something that nobody asked for.
    fn is_open(&mut self) -> bool {
        if matches!(self, Self::Safe(own) if own.holds()) {
            return false;
        }
        let stream = &self.line().stream;
        let waits = |own: io::Result<usize>| own.is_err_and(|e| e.kind() == ErrorKind::WouldBlock);
        stream.set_nonblocking(true).is_ok()
            && waits(stream.peek(&mut [0]))
            && stream.set_nonblocking(false).is_ok()
    }
}
impl Read for Wire {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Plain(own) => own.read(buffer),
            Self::Safe(own) => own.read(buffer),
        }
    }
}
impl Write for Wire {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        match self {
            Self::Plain(own) => own.write(data),
            Self::Safe(own) => own.write(data),
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Plain(own) => own.flush(),
            Self::Safe(own) => own.flush(),
        }
    }
}

/// The way to a server.
pub struct Web {
    talk: Talk,
    place: Place,
    proxy: Option<Place>,
    /// 0 for a connection for each message, 1 for one if the server wants to, and 2 for one alone.
    keeps: i64,
    /// Who vouches for the server under TLS, and the name in its certificate.
    trust: Option<Trust>,
    host: String,
    identity: Option<Identity>,
    open: Option<BufReader<Wire>>,
}
impl Web {
    pub fn read(own: &Args, talk: Talk, between: &[Vec<u8>]) -> Result<Self> {
        if own.has("rspin") {
            talk.warn("-server option is not used if enough filenames given for -rspin");
        }
        let text = own.text("server").unwrap_or_default();
        let Some(mut place) = Place::url("cmp", &text) else {
            return stop(format_args!("cannot parse -server URL: {text}"));
        };
        if let Some(path) = own.text("path") {
            let slash = if path.starts_with('/') { "" } else { "/" };
            place.path = format!("{slash}{path}");
            if !is_plain(&place.path) {
                return stop("the path has a character that no path can have");
            }
        }
        let keeps = own.number("keep_alive").unwrap_or(1);
        if !(0..=2).contains(&keeps) {
            return stop("-keep_alive argument must be 0, 1, or 2");
        }
        let options = ["tls_cert", "tls_key", "tls_keypass", "tls_extra"];
        let any = |options: &[&str]| options.iter().any(|option| own.has(option));
        let any = any(&options) || any(&["tls_trusted", "tls_host"]);
        if place.safe && !own.has("tls_used") {
            talk.warn("assuming -tls_used since -server URL indicates HTTPS");
        } else if own.has("tls_used") && !any {
            talk.warn("-tls_used given without any other TLS options");
        } else if !own.has("tls_used") && any {
            talk.warn("ignoring TLS options(s) since -tls_used is not given");
        }
        place.safe |= own.has("tls_used");
        let mut web = Self {
            talk,
            proxy: place.proxy(own)?,
            keeps,
            trust: None,
            host: own.text("tls_host").map_or(place.host.clone(), Into::into),
            identity: None,
            open: None,
            place,
        };
        if web.place.safe {
            web.secure(own, between)?;
        }
        Ok(web)
    }
    /// What TLS needs.
    fn secure(&mut self, own: &Args, between: &[Vec<u8>]) -> Result<()> {
        let talk = self.talk;
        if own.has("tls_trusted") {
            let all = certificates(own, "tls_trusted", "trusted TLS certificates")?;
            let mut trust = Trust::over(own, all, between.to_vec(), Vec::new())?;
            trust.purpose = trust.purpose.or(Some(Purpose::Server));
            self.trust = Some(trust.host(&self.host));
        } else {
            talk.warn("-tls_used given without -tls_trusted; will not authenticate the TLS server");
        }
        let what = "TLS client certificate (optionally with chain)";
        let mut others = first(own, "tls_cert", "tls_keypass", what)?;
        let key = private(own, "tls_key", "tls_keypass", "TLS client private key")?;
        let extra = certificates(own, "tls_extra", "extra certificates for TLS")?;
        match (own.text("tls_cert"), key) {
            (Some(path), Some(key)) => {
                let raw = others.remove(0);
                others.extend(between.iter().cloned());
                let mut chain = super::guard::way_up_to_root(&raw, &others);
                for raw in extra {
                    if !chain.contains(&raw) {
                        chain.push(raw);
                    }
                }
                let made = Identity::new(chain, key).map_err(|why| match why {
                    IdentityError::Mismatch => {
                        let key = own.text("tls_key").unwrap_or_default();
                        fault(format!(
                            "CMP error: TLS private key '{key}' does not match the TLS certificate \
                             '{path}'"
                        ))
                    }
                    why => fault(format!("CMP error: {why}")),
                })?;
                self.identity = Some(made);
            }
            (Some(_), None) => return stop("missing -tls_key option"),
            (None, Some(_)) => return stop("missing -tls_cert option"),
            _ => {
                talk.warn("-tls_used given without -tls_key; cannot authenticate to the TLS server")
            }
        }
        Ok(())
    }
    /// Where messages go, for a line about it.
    pub fn shown(&self) -> String {
        let own = url(&self.place);
        let proxy = self.proxy.as_ref().map(|own| format!(" via {}", at(own)));
        format!("{own}{}", proxy.unwrap_or_default())
    }
    /// Send a request, and give the answer to it. Nothing is sent twice.
    pub fn carry(
        &mut self,
        request: &[u8],
        end: Option<Instant>,
    ) -> std::result::Result<Vec<u8>, String> {
        let talk = self.talk;
        let kept = self.open.take().filter(|own| own.buffer().is_empty());
        let kept = kept.and_then(|mut own| own.get_mut().is_open().then_some(own));
        let mut wire = match kept {
            Some(own) => own,
            None => {
                talk.debug(&format!("connecting to CMP server via {}", self.shown()));
                BufReader::new(self.connect(end).map_err(plain)?)
            }
        };
        wire.get_mut().line().end = end;
        let proxy = self.proxy.as_ref();
        let place = format!(
            "error receiving:server={}{}",
            at(&self.place),
            proxy.map_or(String::new(), |own| format!(" proxy={}", at(own)))
        );
        let failed = |own: String| format!("{own}\n{place}");
        let late = |e: io::Error| match e.kind() {
            ErrorKind::TimedOut => failed("connect timeout".into()),
            _ => failed(why(&e)),
        };
        let head = self.head(request.len());
        let to = wire.get_mut();
        to.write_all(&[head.as_bytes(), request].concat())
            .map_err(late)?;
        to.flush().map_err(late)?;
        let reply = bu_http::Response::read(&mut wire, false, io::sink()).map_err(late)?;
        if reply.status / 100 == 3 {
            return Err(failed("redirection not enabled".into()));
        }
        if reply.status != 200 {
            let reason = bu_tls::printable(&reply.reason);
            let reason = String::from_utf8_lossy(&reason);
            return Err(failed(format!(
                "status code unsupported:code={}, reason={reason}",
                reply.status
            )));
        }
        let kind = reply.header(b"Content-Type").unwrap_or_default();
        let kind = kind.split(|b| *b == b';').next().unwrap_or_default();
        if kind.is_empty() {
            return Err(failed(format!("missing content type:expected={KIND}")));
        }
        if !kind.trim_ascii().eq_ignore_ascii_case(KIND.as_bytes()) {
            let kind = String::from_utf8_lossy(&bu_tls::printable(kind)).into_owned();
            return Err(failed(format!(
                "unexpected content type:expected={KIND}, actual={kind}"
            )));
        }
        let lasts = reply.lasts();
        if self.keeps == 2 && !lasts {
            return Err(failed("server canceled http keep-alive".into()));
        }
        let mut raw = Vec::new();
        let body = reply.body(&mut wire).take(LARGEST as u64 + 1);
        { body }.read_to_end(&mut raw).map_err(late)?;
        if raw.len() > LARGEST {
            return Err(failed("the answer is too long".into()));
        }
        talk.debug("finished reading response from CMP server");
        if self.keeps > 0 && lasts {
            self.open = Some(wire);
        } else {
            talk.debug("disconnected from CMP server");
        }
        Ok(raw)
    }
    /// The end of a transaction, which the server need not wait for.
    pub fn leave(&mut self) {
        if self.open.take().is_some() {
            self.talk.debug("disconnected from CMP server");
        }
    }
    fn head(&self, size: usize) -> String {
        let place = &self.place;
        let target = match (&self.proxy, place.safe) {
            (Some(_), false) => url(place),
            _ => place.path.clone(),
        };
        let keeps = match self.keeps {
            0 => "",
            _ => "Connection: keep-alive\r\n",
        };
        format!(
            "POST {target} HTTP/1.0\r\nPragma: no-cache\r\nHost: {}\r\n{keeps}\
             Content-Type: {KIND}\r\nContent-Length: {size}\r\n\r\n",
            place.shown(false)
        )
    }
    fn connect(&self, end: Option<Instant>) -> Result<Wire> {
        let place = &self.place;
        let way = self.proxy.as_ref().unwrap_or(place);
        let mut line = way.connect(end)?;
        if !place.safe {
            return Ok(Wire::Plain(line));
        }
        let stuck = |e: io::Error| fault(format!("{}: {}", way.host, why(&e)));
        if self.proxy.is_some() {
            let host = place.shown(true);
            let head = format!("CONNECT {host} HTTP/1.0\r\nHost: {host}\r\n\r\n");
            line.write_all(head.as_bytes()).map_err(stuck)?;
            tunnel(&mut line).map_err(stuck)?;
        }
        let look = |shown: &[Vec<u8>]| {
            let (Some(trust), Some((own, others))) = (&self.trust, shown.split_first()) else {
                return Ok(());
            };
            let mut all = others.to_vec();
            all.extend(trust.others.iter().cloned());
            match super::guard::verdict(&trust.with(&all), own) {
                Ok(_) => Ok(()),
                Err(why) => Err(io::Error::other(format!("certificate verify failed:{why}"))),
            }
        };
        let settings = Settings {
            trust: match self.trust {
                Some(_) => bu_tls::Trust::Shown(&look),
                None => bu_tls::Trust::Anyone,
            },
            identity: self.identity.as_ref(),
            ..Settings::default()
        };
        let stuck = |e: io::Error| fault(format!("{}: {}", place.host, why(&e)));
        let own = Client::connect(line, place.host.as_bytes(), &settings).map_err(stuck)?;
        Ok(Wire::Safe(Box::new(own)))
    }
}
/// Why there is no connection, without the name of this command.
fn plain(own: crate::Fault) -> String {
    let text = own.text.strip_prefix("cmp: ").map(String::from);
    text.unwrap_or(own.text)
}
/// A server without a path.
fn at(own: &Place) -> String {
    let scheme = if own.safe { "https" } else { "http" };
    format!("{scheme}://{}", own.shown(true))
}
fn url(own: &Place) -> String {
    format!("{}{}", at(own), own.path)
}

/// How long a client can take for a message, and how many can come at once.
const PATIENCE: Duration = Duration::from_secs(30);
const CLIENTS: usize = 16;

struct Server {
    mock: Mutex<Mock>,
    listener: TcpListener,
    /// How many requests are still to be answered, if not all that come.
    left: Mutex<Option<i64>>,
    talk: Talk,
}
/// Run the server until it had as many requests as an option says.
pub fn serve(own: &Args, mock: Mock) -> Result<()> {
    let text = own.text("port").unwrap_or_default();
    let (host, port) = match text.rsplit_once(':') {
        Some((host, port)) => (host.trim_matches(['[', ']', '*']), port),
        None => ("", &text[..]),
    };
    let bad = |why: &str| {
        fault(format!(
            "cmp: error setting accept on port {text}\ncmp: {why}"
        ))
    };
    let port =
        bu_inet::service(port.as_bytes(), b"tcp").map_err(|_| bad("There is no such port"))?;
    let places: Vec<SocketAddr> = match host {
        "" => vec![([0u16; 8], port).into(), ([0u8; 4], port).into()],
        own => bu_inet::endpoints_of(own.as_bytes(), port, bu_inet::Family::Any)
            .map_err(|e| bad(&bu_inet::lookup_reason(&e)))?,
    };
    let listener = TcpListener::bind(&places[..]).map_err(|e| bad(&bu_diag::file_error(&e)))?;
    if let Ok(place) = listener.local_addr() {
        bu_sys::println!("ACCEPT {place} PID={}", std::process::id());
    }
    let most = own.number("max_msgs").unwrap_or_default();
    if most < 0 {
        return stop("-max_msgs cannot be negative");
    }
    let server = Arc::new(Server {
        talk: Talk {
            serves: true,
            ..mock.talk()
        },
        mock: Mutex::new(mock),
        listener,
        left: Mutex::new((most > 0).then_some(most)),
    });
    let (ends, end) = mpsc::channel();
    for _ in 0..CLIENTS {
        let (server, ends) = (Arc::clone(&server), ends.clone());
        thread::Builder::new()
            .spawn(move || {
                let _ = ends.send(server.run());
            })
            .map_err(|e| fault(format!("cmp: {}", bu_diag::file_error(&e))))?;
    }
    // The first one that ends has seen the last request, or cannot go on, and ends the program.
    end.recv().unwrap_or(Ok(()))
}
impl Server {
    fn run(&self) -> Result<()> {
        loop {
            match self.listener.accept() {
                Ok((stream, _)) => {
                    if self.visit(stream) {
                        return Ok(());
                    }
                }
                Err(e) => match e.kind() {
                    // The second is a client that went away before its turn.
                    ErrorKind::Interrupted | ErrorKind::ConnectionAborted => {}
                    _ => return fail(format!("cmp: {}", bu_diag::file_error(&e))),
                },
            }
        }
    }
    /// Answer one client as long as it goes on. True behind the last request of all.
    fn visit(&self, stream: TcpStream) -> bool {
        let _ = stream.set_nodelay(true);
        let mut line = Line { stream, end: None };
        let mut is_first = true;
        loop {
            line.end = Instant::now().checked_add(PATIENCE);
            let (first, call, lasts) = match call(&mut line, "/") {
                Ok(own) => own,
                Err(e) => {
                    // A client that has all it wants just goes.
                    if is_first {
                        bu_sys::eprintln!("cmp: {}", why(&e));
                    }
                    return false;
                }
            };
            is_first = false;
            bu_sys::eprintln!("cmp: received request, 1st line: {first}");
            let answered = self.answer(&first, call);
            let (good, status, body) = match &answered {
                Ok(raw) => (true, "200 OK", &raw[..]),
                Err(status) => (false, *status, &[][..]),
            };
            bu_sys::eprintln!("cmp: sending response, 1st line: HTTP/1.0 {status}");
            let mut head = format!("HTTP/1.0 {status}\r\n");
            let lasts = lasts && good;
            if lasts {
                head += "Connection: keep-alive\r\n";
            }
            if good {
                head += &format!("Content-type: {KIND}\r\n");
            }
            head += &format!("Content-Length: {}\r\n\r\n", body.len());
            let sent = line.write_all(&[head.as_bytes(), body].concat());
            if let Err(e) = &sent {
                bu_sys::eprintln!("cmp: {}", why(e));
            }
            let is_last = good && self.was_last();
            if is_last || !lasts || sent.is_err() {
                // What the client has sent besides would make the system throw the answer away.
                let _ = line.stream.shutdown(Shutdown::Write);
                line.end = Instant::now().checked_add(Duration::from_secs(1));
                let _ = io::copy(&mut line.take(HEAD as u64), &mut io::sink());
                return is_last;
            }
        }
    }
    fn was_last(&self) -> bool {
        let mut left = self.left.lock().unwrap_or_else(PoisonError::into_inner);
        match &mut *left {
            Some(own) => {
                *own -= 1;
                *own <= 0
            }
            None => false,
        }
    }
    /// The answer to a request, or what is wrong with it.
    fn answer(&self, first: &str, call: Call) -> std::result::Result<Vec<u8>, &'static str> {
        let raw = match call {
            Call::Asks(raw) if first.starts_with("POST ") => raw,
            _ => {
                bu_sys::eprintln!("cmp: HTTP request does not begin with POST: {first}");
                return Err("400 Bad Request");
            }
        };
        let path = first.split(' ').nth(1).unwrap_or_default();
        let path = path.trim_start_matches('/');
        if !matches!(path, "" | "pkix/") {
            self.talk
                .error(&format!("expecting empty path or 'pkix/' but got '{path}'"));
            return Err("404 Not Found");
        }
        let mut mock = self.mock.lock().unwrap_or_else(PoisonError::into_inner);
        mock.answer_raw(&raw).ok_or_else(|| {
            bu_sys::eprintln!("cmp: error parsing DER-encoded request content");
            "400 Bad Request"
        })
    }
}
