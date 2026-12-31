//! Requests and responses over HTTP (RFC 6960 appendix A), on both sides.
use super::{
    data::{Request, Response},
    office::Office,
    written, LIMIT,
};
use crate::{
    args::Args,
    fail, fault,
    files::Out,
    web::{call, is_plain, split, tunnel, why, Call, Line, Place, HEAD},
    Result,
};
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

impl Place {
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
            Some(text) => match Self::url("ocsp", &text) {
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
                who: "ocsp",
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

/// How long a client can take if no option says so.
const PATIENCE: u64 = 30;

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
        let (first, call, _) = match call(&mut line, &self.path) {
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
