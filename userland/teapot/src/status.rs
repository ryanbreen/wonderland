//! What the authorities say of certificates (OCSP, RFC 6960): of those of this server, which it
//! staples, and of those that its clients show. No question holds up a client that waits for
//! something else.
use crate::{
    conf::{Level, Protocol},
    listen::Address,
    log::{cause, shown},
    proxy::Url,
    resolver::{self, Answer, Resolver, Waiter},
    sessions::Kept,
    upstream::{Net, Socket, Start, Ways},
};
use bu_cipher::hash;
use bu_http::Response;
use bu_sys::events::Interest;
use bu_tls::{
    server::{Caller, Sessions, Staple},
    Inquiry, Status,
};
use std::{
    cell::Cell,
    collections::VecDeque,
    io::{self, Read},
    net::IpAddr,
    rc::Rc,
    time::{Duration, Instant, SystemTime},
};

/// How long a responder has for an answer.
const PATIENCE: Duration = Duration::from_secs(60);
/// The largest answer, with its head.
const LARGEST: usize = 1 << 16;
/// How long the answer about a certificate of this server is good enough, and how long a failure
/// is.
const FRESH: Duration = Duration::from_secs(3600);
const FAILED: Duration = Duration::from_secs(300);
/// How long an answer that names no end counts for a client, in seconds.
const SHORT: u64 = 300;

fn now() -> u64 {
    let since = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
    since.map_or(0, |since| since.as_secs())
}

/// Where to ask.
pub struct Responder {
    url: Url,
    /// The addresses that it had at the start, or that its URL says.
    known: Vec<Address>,
}
impl Responder {
    /// The one of a URL. Only with MAY_ASK does a name ask the system, which can take a while.
    pub fn new(word: &[u8], may_ask: bool) -> Result<Self, String> {
        let wrong = |what: &str, word: &[u8]| {
            let shown = shown(word);
            Err(format!("{what} in OCSP responder \"{shown}\""))
        };
        // What goes into the first line of a request has no blanks.
        let is_plain = word.iter().all(u8::is_ascii_graphic);
        let scheme = word
            .split_at_checked(7)
            .filter(|(scheme, _)| is_plain && scheme.eq_ignore_ascii_case(b"http://"));
        let Some((_, rest)) = scheme else {
            return wrong("invalid URL prefix", word);
        };
        let Some(url) = Url::parse(rest).ok().filter(|url| !url.is_local()) else {
            return wrong("invalid host or port", rest);
        };
        let known = match url.addresses(may_ask) {
            Some(known) => known,
            None if may_ask => return wrong("host not found", rest),
            None => Vec::new(),
        };
        Ok(Self { url, known })
    }
    /// The text of a request, whose path ends with the question (appendix A.1).
    fn request(&self, inquiry: &Inquiry) -> Vec<u8> {
        let mut out = b"GET ".to_vec();
        let uri = self.url.uri.as_deref().unwrap_or(b"/");
        if !uri.starts_with(b"/") {
            out.push(b'/');
        }
        out.extend(uri);
        if !uri.ends_with(b"/") {
            out.push(b'/');
        }
        for byte in bu_http::auth::base64(&inquiry.request()) {
            match byte {
                b'+' => out.extend(b"%2B"),
                b'/' => out.extend(b"%2F"),
                b'=' => out.extend(b"%3D"),
                byte => out.push(byte),
            }
        }
        out.extend(b" HTTP/1.0\r\nHost: ");
        out.extend(&self.url.host);
        out.extend(b"\r\n\r\n");
        out
    }
}

/// How the addresses of a responder are found while the server runs.
#[derive(Clone)]
pub struct Names {
    pub resolver: Option<Rc<Resolver>>,
    pub timeout: Duration,
}

/// Lines for a log.
pub type Notes = Vec<(Level, String)>;

/// A question on its way to a responder.
pub struct Errand {
    responder: Rc<Responder>,
    request: Vec<u8>,
    /// The token that events of it come with.
    owner: u64,
    /// The addresses that are left to try.
    left: VecDeque<Address>,
    /// The one that has the question.
    peer: Option<String>,
    step: Step,
    until: Instant,
    /// What stands behind each message.
    tail: String,
}
enum Step {
    /// Waiting for the addresses of the name.
    Name(Waiter),
    Talk(Box<Talk>),
    /// Between two addresses.
    Next,
}
struct Talk {
    socket: Socket,
    gone: usize,
    input: Vec<u8>,
}
impl Errand {
    fn new(
        net: &Rc<Net>,
        responder: Rc<Responder>,
        inquiry: &Inquiry,
        names: &Names,
        owner: u64,
        (tail, said): (String, &mut Notes),
    ) -> Self {
        let mut own = Self {
            request: responder.request(inquiry),
            owner,
            left: responder.known.iter().cloned().collect(),
            peer: None,
            step: Step::Next,
            until: Instant::now() + PATIENCE,
            tail,
            responder,
        };
        let url = &own.responder.url;
        if url.addresses(false).is_some() {
            return own;
        }
        let Some(resolver) = &names.resolver else {
            let host = shown(&url.host);
            let text = format!("no resolver defined to resolve {host}");
            own.say(said, Level::Warn, &text);
            return own;
        };
        // Whatever it was at the start, now the name may stand for another address.
        match resolver.ask(net, &url.host, owner) {
            Answer::Later(waiter) => {
                own.step = Step::Name(waiter);
                own.until = Instant::now() + names.timeout;
            }
            Answer::Addresses(list) => own.learn(Ok(list), said),
            Answer::Nothing(code) => own.learn(Err(resolver::reason(code)), said),
            Answer::Name(_) => own.learn(Err(resolver::reason(resolver::NO_NAME)), said),
        }
        own
    }
    fn say(&self, said: &mut Notes, level: Level, text: &str) {
        let host = shown(&self.responder.url.host);
        let peer = self.peer.as_ref();
        let peer = peer.map_or(String::new(), |peer| format!(", peer: {peer}"));
        let tail = &self.tail;
        said.push((
            level,
            format!("{text} while requesting certificate status, responder: {host}{peer}{tail}"),
        ));
    }
    /// Take the addresses of the name, or why there are none.
    fn learn(&mut self, found: Result<Vec<IpAddr>, String>, said: &mut Notes) {
        let port = self.responder.url.port();
        if let Err(why) = &found {
            let host = shown(&self.responder.url.host);
            let text = format!("{host} could not be resolved ({why})");
            self.say(said, Level::Error, &text);
        }
        let list = found.unwrap_or_default().into_iter();
        self.left = list.map(|ip| Address::Net((ip, port).into())).collect();
    }
    /// Go on as far as it goes. Nothing means that more has to come, and nothing within that the
    /// responder has no answer.
    fn go(&mut self, net: &Rc<Net>, said: &mut Notes) -> Option<Option<Vec<u8>>> {
        loop {
            let is_late = self.until <= Instant::now();
            match &mut self.step {
                Step::Name(waiter) => {
                    let found = match waiter.lookup.answer() {
                        Some(Answer::Addresses(list)) => Ok(list),
                        Some(Answer::Nothing(code)) => Err(resolver::reason(code)),
                        _ if is_late => Err("Operation timed out".into()),
                        _ => return None,
                    };
                    self.step = Step::Next;
                    self.learn(found, said);
                }
                Step::Next => {
                    let Some(address) = self.left.pop_front() else {
                        return Some(None);
                    };
                    self.peer = Some(address.to_string());
                    self.until = Instant::now() + PATIENCE;
                    let ways = Ways {
                        is_datagram: false,
                        protocol: Protocol::Http,
                        from: None,
                        keeps_alive: false,
                        safety: None,
                    };
                    match Socket::open(net, &address, &ways, Start::default(), self.owner) {
                        Ok(socket) => {
                            self.step = Step::Talk(Box::new(Talk {
                                socket,
                                gone: 0,
                                input: Vec::new(),
                            }));
                        }
                        Err(error) => {
                            let text = format!("connect() failed ({})", cause(&error));
                            self.say(said, Level::Error, &text);
                        }
                    }
                }
                Step::Talk(talk) => {
                    let result = match talk.go(&self.request) {
                        Ok(None) if !is_late => return None,
                        Ok(None) => Err("OCSP responder timed out".into()),
                        Ok(Some(answer)) => Ok(answer),
                        Err(why) => Err(why),
                    };
                    self.step = Step::Next;
                    match result {
                        Ok(answer) => return Some(Some(answer)),
                        Err(why) => self.say(said, Level::Error, &why),
                    }
                }
            }
        }
    }
    /// Say what is wrong with an answer, if something is.
    fn judge(&self, status: Status, said: &mut Notes) {
        let text = match status {
            Status::Refused(code) => {
                let names = [
                    "successful",
                    "malformedrequest",
                    "internalerror",
                    "trylater",
                    "(UNKNOWN)",
                    "sigrequired",
                    "unauthorized",
                ];
                let name = names.get(usize::from(code)).unwrap_or(&"(UNKNOWN)");
                format!("OCSP response not successful ({code}: {name})")
            }
            Status::Missing | Status::Broken => {
                "d2i_OCSP_RESPONSE() failed (SSL: bad object)".into()
            }
            Status::Unsigned | Status::NoIssuer => {
                "OCSP_basic_verify() failed (SSL: nobody with the right to do so signed it)".into()
            }
            Status::Other => "certificate status not found in the OCSP response".into(),
            Status::Stale => "OCSP_check_validity() failed (SSL: status expired)".into(),
            Status::Good | Status::Revoked(_) | Status::Unknown => return,
        };
        self.say(said, Level::Error, &text);
    }
}
impl Talk {
    /// Send the request, and read the answer. The error is a text for the log.
    fn go(&mut self, request: &[u8]) -> Result<Option<Vec<u8>>, String> {
        let failed = |call: &str, error: &io::Error| format!("{call}() failed ({})", cause(error));
        if let Err(error) = self.socket.is_connected() {
            return Err(failed("connect", &error));
        }
        while self.gone < request.len() {
            match self.socket.write(&request[self.gone..]) {
                Ok(count) => self.gone += count,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => (),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    let _ = self.socket.watch(Interest::Write);
                    return Ok(None);
                }
                Err(error) => return Err(failed("send", &error)),
            }
        }
        let _ = self.socket.watch(Interest::Read);
        loop {
            match self.socket.read(&mut self.input, 1 << 14) {
                Ok(0) => return answer(&self.input, true).map(Some),
                Ok(_) => {
                    if self.input.len() > LARGEST {
                        return Err("OCSP responder sent too large an answer".into());
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => (),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    let answer = answer(&self.input, false);
                    return answer.map(|answer| (!answer.is_empty()).then_some(answer));
                }
                Err(error) => return Err(failed("recv", &error)),
            }
        }
    }
}
/// The body of an answer over HTTP. One that is not whole has none, unless the connection is over.
fn answer(input: &[u8], is_over: bool) -> Result<Vec<u8>, String> {
    let has_head = [&b"\n\r\n"[..], b"\n\n"]
        .iter()
        .any(|end| input.windows(end.len()).any(|part| part == *end));
    if !has_head {
        return match is_over {
            true => Err("OCSP responder prematurely closed connection".into()),
            false => Ok(Vec::new()),
        };
    }
    let mut rest = input;
    let Ok(response) = Response::read(&mut rest, false, io::sink()) else {
        return Err("OCSP responder sent invalid response".into());
    };
    if response.status != 200 {
        let status = response.status;
        return Err(format!("OCSP responder answered with status {status}"));
    }
    let kind = response.header(b"content-type").unwrap_or_default();
    if !kind.eq_ignore_ascii_case(b"application/ocsp-response") {
        let kind = shown(kind);
        return Err(format!(
            "OCSP responder sent invalid \"Content-Type\" header: \"{kind}\""
        ));
    }
    let is_whole = response
        .length()
        .is_some_and(|size| rest.len() as u64 >= size);
    if !is_over && !is_whole {
        return Ok(Vec::new());
    }
    let mut body = Vec::new();
    match response.body(rest).read_to_end(&mut body) {
        Ok(1..) => Ok(body),
        Ok(0) => Err("OCSP responder sent no answer".into()),
        Err(_) => Err("OCSP responder prematurely closed connection".into()),
    }
}

/// An answer about a certificate of this server, which it staples, and how to get the next one.
pub struct Stapler {
    pub staple: Rc<Staple>,
    pub inquiry: Inquiry,
    pub url: Vec<u8>,
    pub is_checked: bool,
    pub responder: Rc<Responder>,
    pub names: Names,
    /// The file with the certificate.
    pub path: Vec<u8>,
    /// When to ask again. A question that is on its way has none.
    pub next: Cell<Option<Instant>>,
}
impl Stapler {
    /// Ask, if a client wants the answer, and it is time for a new one.
    pub fn ask(&self, net: &Rc<Net>, owner: u64, said: &mut Notes) -> Option<Errand> {
        let is_due = self.next.get().is_some_and(|next| next <= Instant::now());
        if !self.staple.was_wanted() || !is_due {
            return None;
        }
        self.next.set(None);
        let responder = Rc::clone(&self.responder);
        let tail = format!(", certificate: \"{}\"", shown(&self.path));
        let said = (tail, said);
        Some(Errand::new(
            net,
            responder,
            &self.inquiry,
            &self.names,
            owner,
            said,
        ))
    }
    /// Go on with a question. True means that it is over.
    pub fn go(&self, errand: &mut Errand, net: &Rc<Net>, said: &mut Notes) -> bool {
        let Some(raw) = errand.go(net, said) else {
            return false;
        };
        let pause = raw.and_then(|raw| self.learn(raw, errand, said));
        self.next
            .set(Some(Instant::now() + pause.unwrap_or(FAILED)));
        true
    }
    /// Take an answer, and say how long it is good enough. One that says nothing good helps no
    /// client.
    fn learn(&self, raw: Vec<u8>, errand: &Errand, said: &mut Notes) -> Option<Duration> {
        let answer = self.inquiry.answer(&raw, self.is_checked);
        errand.judge(answer.status, said);
        let what = match answer.status {
            Status::Good => "",
            Status::Revoked(_) => "revoked",
            Status::Unknown => "unknown",
            _ => return None,
        };
        if !what.is_empty() {
            let text = format!("certificate status \"{what}\" in the OCSP response");
            errand.say(said, Level::Error, &text);
            return None;
        }
        let until = answer.until.and_then(|until| u64::try_from(until).ok());
        // Without an end, it goes once the next question had its chance to fail.
        let until = until.unwrap_or_else(|| now() + (FRESH + 2 * FAILED).as_secs());
        self.staple.set(raw, until);
        let half = Duration::from_secs(until.saturating_sub(now()) / 2);
        Some(half.clamp(Duration::from_secs(1), FRESH))
    }
}
impl Errand {
    pub fn wake(&self) -> Instant {
        self.until
    }
}
/// Those of a configuration, with the bell that rings when a client wants one.
#[derive(Default)]
pub struct Staplers {
    pub bell: Rc<Cell<bool>>,
    pub all: Vec<Rc<Stapler>>,
}

/// How a server finds out what a certificate of a client is worth.
pub struct Checks {
    /// Whom to ask in place of the responder that the certificate names.
    pub responder: Option<Rc<Responder>>,
    pub names: Names,
    /// What is known of certificates, for all workers.
    pub cache: Option<Rc<Kept>>,
}
/// The questions about a client.
pub struct Inquest {
    checks: Rc<Checks>,
    left: VecDeque<Inquiry>,
    errand: Option<Errand>,
    owner: u64,
}
impl Inquest {
    /// Nothing where there is nothing to ask, as about a certificate that is wrong as it is.
    pub fn new(checks: &Rc<Checks>, caller: &Caller, owner: u64) -> Option<Self> {
        let left: VecDeque<_> = caller.inquiries().into();
        (caller.is_good() && !left.is_empty()).then(|| Self {
            checks: Rc::clone(checks),
            left,
            errand: None,
            owner,
        })
    }
    pub fn wake(&self) -> Option<Instant> {
        self.errand.as_ref().map(Errand::wake)
    }
    /// Go on as far as it goes. Nothing means that an answer has to come first, and nothing within
    /// that all certificates are good.
    pub fn go(&mut self, net: &Rc<Net>, said: &mut Notes) -> Option<Option<&'static str>> {
        while let Some(inquiry) = self.left.front() {
            let id: [u8; 32] = hash(256, &inquiry.id()).try_into().unwrap_or_default();
            let cache = self.checks.cache.as_ref();
            let status = match &mut self.errand {
                None => match cache.and_then(|cache| known(cache, &id)) {
                    Some(status) => Some(status),
                    None => {
                        self.errand = self.checks.ask(net, inquiry, self.owner, said);
                        if self.errand.is_some() {
                            continue;
                        }
                        None
                    }
                },
                Some(errand) => {
                    let raw = errand.go(net, said)?;
                    let answer = raw.map(|raw| inquiry.answer(&raw, true));
                    if let Some(answer) = &answer {
                        errand.judge(answer.status, said);
                    }
                    if let Some((cache, answer)) = cache.zip(answer) {
                        keep(cache, &id, answer);
                    }
                    answer.map(|answer| answer.status)
                }
            };
            self.errand = None;
            match status {
                Some(Status::Good) => drop(self.left.pop_front()),
                Some(Status::Revoked(_)) => return Some(Some("certificate revoked")),
                Some(Status::Unknown) => return Some(Some("certificate status unknown")),
                _ => return Some(Some("certificate status request failed")),
            }
        }
        Some(None)
    }
}
impl Checks {
    fn ask(
        &self,
        net: &Rc<Net>,
        inquiry: &Inquiry,
        owner: u64,
        said: &mut Notes,
    ) -> Option<Errand> {
        let responder = match (&self.responder, inquiry.responder()) {
            (Some(own), _) => Ok(Rc::clone(own)),
            (None, Some(url)) => Responder::new(url, false).map(Rc::new),
            (None, None) => Err("no OCSP responder URL in certificate".into()),
        };
        match responder {
            Ok(own) => {
                let said = (String::new(), said);
                Some(Errand::new(net, own, inquiry, &self.names, owner, said))
            }
            Err(text) => {
                said.push((Level::Error, format!("{text} while SSL handshaking")));
                None
            }
        }
    }
}
/// Keep an answer about a certificate for as long as it holds.
fn keep(cache: &Kept, id: &[u8; 32], answer: bu_tls::Answer) {
    let status = match answer.status {
        Status::Good => 0,
        Status::Revoked(_) => 1,
        Status::Unknown => 2,
        _ => return,
    };
    let until = answer.until.and_then(|until| u64::try_from(until).ok());
    let until = until.unwrap_or_else(|| now() + SHORT).to_le_bytes();
    cache.put(id, &[&[status], &until[..]].concat());
}
fn known(cache: &Kept, id: &[u8; 32]) -> Option<Status> {
    let state = cache.get(id)?;
    let (status, until) = state.split_first()?;
    if u64::from_le_bytes(until.try_into().ok()?) <= now() {
        return None;
    }
    Some(match status {
        0 => Status::Good,
        1 => Status::Revoked(None),
        _ => Status::Unknown,
    })
}

#[test]
fn answers_over_http() {
    let head = "HTTP/1.1 200 OK\r\nContent-Type: application/OCSP-response\r\n";
    let whole = format!("{head}Content-Length: 3\r\n\r\nabc");
    for end in 0..whole.len() {
        assert_eq!(answer(&whole.as_bytes()[..end], false), Ok(Vec::new()));
        assert!(answer(&whole.as_bytes()[..end], true).is_err());
    }
    assert_eq!(answer(whole.as_bytes(), false), Ok(b"abc".to_vec()));
    // Without a length, the end of the connection is that of the answer.
    let open = format!("{head}\r\nabc");
    assert_eq!(answer(open.as_bytes(), false), Ok(Vec::new()));
    assert_eq!(answer(open.as_bytes(), true), Ok(b"abc".to_vec()));
    for wrong in [
        whole.replace("200", "404"),
        whole.replace("application", "text"),
        whole.replace(" OK", "").replace("HTTP", "FTP"),
        format!("{head}\r\n"),
    ] {
        assert!(answer(wrong.as_bytes(), true).is_err(), "{wrong}");
    }
}
