//! The connections over which servers give keys for Network Time Security to clients: NTS-KE, in
//! RFC 8915 section 4. Each runs on a thread, so that no slow host stops the clock.
use crate::{
    config,
    net::own_address,
    nts::{self, Deal, Jar, Keys, Session, COOKIES, MOST, PORT},
};
use bu_sys::socket::{self, Kind, Setting};
use bu_tls::{
    server::{Server, Site, Sites},
    Authorities, Client, Fault, Identity, Reason, Settings, Trust, Version,
};
use std::{
    cell::Cell,
    io::{self, Read, Write},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream},
    os::fd::AsFd,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc, Arc, Mutex, RwLock,
    },
    time::{Duration, Instant},
};

/// How long a server waits for a whole request, and a client for each step.
const PATIENCE: Duration = Duration::from_secs(5);
/// The clients that a server talks to at once.
const CROWD: usize = 64;

/// The nts lines of ntp.conf(5).
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Rules {
    pub serve: bool,
    pub certificate: PathBuf,
    pub key: PathBuf,
    /// Who vouches for servers, in place of the system's authorities.
    pub authorities: Option<PathBuf>,
    pub cookies: PathBuf,
    pub aead: u16,
    /// The suites and the groups of TLS 1.3. None at all means the usual ones.
    pub suites: Vec<u16>,
    pub groups: Vec<u16>,
}
impl Default for Rules {
    fn default() -> Self {
        Self {
            serve: false,
            certificate: "/etc/ntpsec/cert-chain.pem".into(),
            key: "/etc/ntpsec/key.pem".into(),
            authorities: None,
            cookies: "/var/lib/ntpsec/nts-keys".into(),
            aead: 15,
            suites: Vec::new(),
            groups: Vec::new(),
        }
    }
}

/// Whom to ask, and how.
pub(super) struct Question {
    pub host: Vec<u8>,
    pub port: u16,
    pub v4: Option<bool>,
    /// The port of the time server, unless the answer names another one.
    pub time_port: u16,
    pub aead: u16,
    pub authorities: Option<PathBuf>,
    /// Take any certificate.
    pub anyone: bool,
    /// It is at least this time, in seconds since 1970.
    pub since: i64,
    /// Which question it is. Each begins with another address of a name.
    pub turn: usize,
    pub suites: Vec<u16>,
    pub groups: Vec<u16>,
}
/// What came of it: the time server, and what it needs.
pub(super) struct Gain {
    pub address: SocketAddr,
    pub session: Session,
    /// For the log.
    pub said: String,
}

/// Reads and writes that end when the time is up, however slowly the other side sends.
struct Hurried {
    stream: TcpStream,
    end: Instant,
}
impl Hurried {
    fn left(&self) -> io::Result<Duration> {
        let left = self.end.saturating_duration_since(Instant::now());
        match left.is_zero() {
            true => Err(io::Error::from(io::ErrorKind::TimedOut)),
            false => Ok(left),
        }
    }
}
/// A timeout of a socket is told as if the call would block.
fn late(e: io::Error) -> io::Error {
    match e.kind() {
        io::ErrorKind::WouldBlock => io::ErrorKind::TimedOut.into(),
        _ => e,
    }
}
impl Read for Hurried {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.stream.set_read_timeout(Some(self.left()?))?;
        self.stream.read(buffer).map_err(late)
    }
}
impl Write for Hurried {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.stream.set_write_timeout(Some(self.left()?))?;
        self.stream.write(bytes).map_err(late)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}

fn authorities(path: &Path) -> Result<Authorities, String> {
    if path.is_dir() {
        return Ok(Authorities::hashed(path));
    }
    let name = bu_quote::locale(path.as_os_str());
    let text = std::fs::read(path).map_err(|e| format!("{name}: {}", bu_diag::file_error(&e)))?;
    Authorities::read(&text).ok_or_else(|| format!("{name}: no certificates"))
}
/// What a failure of TLS or of the connection is called.
fn reason(e: &io::Error) -> String {
    let fault = e.get_ref().and_then(|e| e.downcast_ref::<Fault>());
    fault.map_or_else(|| bu_diag::file_error(e), ToString::to_string)
}

/// Get keys and cookies from a server.
pub(super) fn obtain(question: &Question) -> Result<Gain, String> {
    let Question { host, port, .. } = question;
    let trusted = question.authorities.as_deref().filter(|_| !question.anyone);
    let trusted = trusted.map(authorities).transpose()?;
    let trust = match &trusted {
        _ if question.anyone => Trust::Anyone,
        Some(own) => Trust::Only(own),
        None => Trust::System,
    };
    // macOS itself judges by its own clock, unless a file names the authorities.
    let own = cfg!(target_os = "macos") && matches!(trust, Trust::System);
    let since = if own { i64::MIN } else { question.since };
    let settings = Settings {
        trust,
        protocols: &[nts::PROTOCOL],
        oldest: Version::Tls13,
        suites: &question.suites,
        groups: &question.groups,
        since,
        ..Settings::default()
    };
    let addresses = bu_inet::endpoints_of(host, *port, config::family(question.v4));
    let addresses = addresses.map_err(|e| bu_diag::file_error(&e))?;
    let (mut why, dated) = (Vec::new(), Cell::new(None));
    // Each address can be another host, so whatever is wrong with one says nothing of the next.
    for address in usable(addresses, question.turn, routed)?.into_iter().take(4) {
        let stream = TcpStream::connect_timeout(&address, PATIENCE);
        let gain = stream
            .map_err(|e| bu_diag::file_error(&e))
            .and_then(|stream| talk(question, address, stream, &settings, &dated));
        match gain {
            Ok(gain) => return Ok(gain),
            Err(e) => why.push(format!("{address}: {e}")),
        }
    }
    let advice = dated.get().map(|early| advice(early, since, crate::daemon::unix()));
    Err(why.join("; ") + &advice.unwrap_or_default())
}
fn routed(address: &SocketAddr) -> bool {
    own_address(*address).is_some()
}
/// The addresses that one host can have and this one can reach, from another one on with each
/// turn. There is at least one.
pub(super) fn usable(
    mut all: Vec<SocketAddr>,
    turn: usize,
    routed: impl Fn(&SocketAddr) -> bool,
) -> Result<Vec<SocketAddr>, String> {
    all.retain(|a| config::unicast(a.ip()));
    if all.is_empty() {
        return Err("no usable address".into());
    }
    all.retain(routed);
    if all.is_empty() {
        return Err("no route to any of its addresses".into());
    }
    let start = turn % all.len();
    all.rotate_left(start);
    Ok(all)
}
/// A certificate with a wrong date can mean that the clock of this host is the wrong one. True
/// is for one that is not valid yet.
fn dating(e: &io::Error) -> Option<bool> {
    match e.get_ref().and_then(|e| e.downcast_ref::<Fault>()) {
        Some(Fault::Untrusted(Reason::Path(code @ (9 | 10)))) => Some(*code == 9),
        _ => None,
    }
}
/// What to do then. The clock is asked before anything else, so to set it helps in each case.
fn advice(early: bool, since: i64, clock: i64) -> String {
    let day = |time| {
        let time = bu_time::Timestamp::new(time, 0).ok();
        time.and_then(|t| bu_time::Zone::utc().format(t, "%Y-%m-%d").ok()).unwrap_or_default()
    };
    let least = match early && since > clock {
        true => {
            let since = day(since);
            format!(", and {since}, when ntpd was built or last wrote its driftfile, does not fit either")
        }
        false => String::new(),
    };
    let clock = day(clock);
    format!(". The clock here says {clock}{least}. If the clock is wrong, set it with date(1), and start ntpd again")
}
fn talk(
    question: &Question,
    address: SocketAddr,
    stream: TcpStream,
    settings: &Settings<'_>,
    dated: &Cell<Option<bool>>,
) -> Result<Gain, String> {
    let end = Instant::now() + PATIENCE;
    let _ = stream.set_nodelay(true);
    let stream = Hurried { stream, end };
    let mut client =
        Client::connect(stream, &question.host, settings).map_err(|e| {
            dated.set(dated.get().max(dating(&e)));
            reason(&e)
        })?;
    if client.protocol() != Some(nts::PROTOCOL) {
        return Err("the server does not speak ntske/1".into());
    }
    let sent = client.write_all(&nts::question(question.aead)).and_then(|()| client.flush());
    sent.map_err(|e| reason(&e))?;
    let mut bytes = Vec::new();
    while !nts::is_whole(&bytes) {
        let mut buffer = [0; 4096];
        match client.read(&mut buffer) {
            _ if bytes.len() > MOST => return Err("the answer is too long".into()),
            Ok(0) => return Err("the answer is not complete".into()),
            Ok(size) => bytes.extend(&buffer[..size]),
            Err(e) => return Err(reason(&e)),
        }
    }
    let deal = Deal::read(&bytes)?;
    let exporter = client.exporter().ok_or("the server has only an older TLS version")?;
    let keys = Keys::draw(exporter, deal.aead);
    let said = format!(
        "keys from {address}: {}, {} cookies of {} bytes, AEAD {}",
        client.agreed().0,
        deal.cookies.len(),
        deal.cookies[0].len(),
        deal.aead
    );
    let _ = client.finish();
    let port = deal.port.unwrap_or(question.time_port);
    let address = match &deal.server {
        None => SocketAddr::new(address.ip(), port),
        Some(name) => {
            let found = bu_inet::endpoints_of(name, port, config::family(question.v4));
            let name = String::from_utf8_lossy(name);
            let found = found.map_err(|e| format!("{name}: {}", bu_diag::file_error(&e)))?;
            usable(found, question.turn, routed).map_err(|e| format!("{name}: {e}"))?[0]
        }
    };
    Ok(Gain { address, session: Session::new(keys, deal.cookies), said })
}

/// How the talk with a client went.
pub(super) struct Said {
    /// 0 for one that got keys, 1 for one with whom TLS did not come about, and 2 for others.
    pub class: usize,
    /// The seconds that it took, and those that this program worked.
    pub took: f64,
    pub worked: f64,
    pub text: String,
}

/// The certificates and the key of this host, as their files have them.
type Papers = (Vec<u8>, Vec<u8>);
/// A server that gives out keys.
pub(super) struct Giver {
    pub said: mpsc::Receiver<Said>,
    papers: Arc<RwLock<Papers>>,
}
impl Drop for Giver {
    fn drop(&mut self) {
        if let Ok(mut papers) = self.papers.write() {
            bu_sys::wipe(&mut papers.1);
        }
    }
}
fn papers(rules: &Rules) -> io::Result<Papers> {
    let read = |path: &Path| {
        let name = bu_quote::locale(path.as_os_str());
        std::fs::read(path)
            .map_err(|e| io::Error::other(format!("{name}: {}", bu_diag::file_error(&e))))
    };
    let own = (read(&rules.certificate)?, read(&rules.key)?);
    Identity::read(&own.0, &own.1).map_err(|e| {
        let name = bu_quote::locale(rules.certificate.as_os_str());
        io::Error::other(format!("{name}: {e}"))
    })?;
    Ok(own)
}

impl Giver {
    /// Listen for clients. `only` is the one kind of address that is in use.
    pub fn start(rules: &Rules, jar: &Arc<Mutex<Jar>>, only: Option<bool>) -> io::Result<Self> {
        let papers = Arc::new(RwLock::new(papers(rules)?));
        let (sender, said) = mpsc::channel();
        let crowd = Arc::new(AtomicUsize::new(0));
        let mut any = Err(io::Error::from(io::ErrorKind::AddrNotAvailable));
        for v4 in [false, true] {
            if only.is_some_and(|only| only != v4) {
                continue;
            }
            let listener = match listen(v4) {
                Ok(listener) => listener,
                Err(e) => {
                    // A host may have one kind of address alone.
                    if any.is_err() {
                        any = Err(e);
                    }
                    continue;
                }
            };
            any = Ok(());
            let give = Give {
                papers: Arc::clone(&papers),
                jar: Arc::clone(jar),
                aead: rules.aead,
                suites: rules.suites.clone(),
                groups: rules.groups.clone(),
                sender: sender.clone(),
            };
            let (give, crowd) = (Arc::new(give), Arc::clone(&crowd));
            std::thread::Builder::new().spawn(move || serve(&listener, &give, &crowd))?;
        }
        let port = |e| io::Error::other(format!("port {PORT}: {}", bu_diag::file_error(&e)));
        any.map_err(port)?;
        Ok(Self { said, papers })
    }
    /// Read the files again, which a renewed certificate has changed. The old ones stay if the
    /// new ones are no good.
    pub fn renew(&self, rules: &Rules) -> io::Result<()> {
        let new = papers(rules)?;
        if let Ok(mut papers) = self.papers.write() {
            bu_sys::wipe(&mut papers.1);
            *papers = new;
        }
        Ok(())
    }
}
fn listen(v4: bool) -> io::Result<TcpListener> {
    let ip: IpAddr = match v4 {
        true => Ipv4Addr::UNSPECIFIED.into(),
        false => Ipv6Addr::UNSPECIFIED.into(),
    };
    let address = SocketAddr::new(ip, PORT);
    let socket = socket::create(address, Kind::Stream)?;
    socket::set(socket.as_fd(), Setting::ReuseAddress, 1)?;
    if !v4 {
        socket::set(socket.as_fd(), Setting::OnlySix, 1)?;
    }
    socket::set_local(socket.as_fd(), address)?;
    socket::set_listening(socket.as_fd(), 128)?;
    Ok(socket.into())
}

/// What each thread that serves a client needs.
struct Give {
    papers: Arc<RwLock<Papers>>,
    jar: Arc<Mutex<Jar>>,
    aead: u16,
    suites: Vec<u16>,
    groups: Vec<u16>,
    sender: mpsc::Sender<Said>,
}
fn serve(listener: &TcpListener, give: &Arc<Give>, crowd: &Arc<AtomicUsize>) {
    loop {
        let Ok((stream, from)) = listener.accept() else {
            // Without a free descriptor this would go on at full speed.
            std::thread::sleep(Duration::from_millis(100));
            continue;
        };
        // Who comes when there is no place left has to come again.
        if crowd.fetch_add(1, Ordering::AcqRel) >= CROWD {
            crowd.fetch_sub(1, Ordering::AcqRel);
            continue;
        }
        let (own, places) = (Arc::clone(give), Arc::clone(crowd));
        let started = std::thread::Builder::new().spawn(move || {
            // When the daemon has gone, nobody is there to hear.
            let _ = own.sender.send(own.one(stream, from));
            places.fetch_sub(1, Ordering::AcqRel);
        });
        if started.is_err() {
            crowd.fetch_sub(1, Ordering::AcqRel);
        }
    }
}

/// The one site of this host, whatever name the client has for it.
struct Own(Rc<Site>);
impl Sites for Own {
    fn site(&self, _: Option<&[u8]>) -> Option<Rc<Site>> {
        Some(Rc::clone(&self.0))
    }
}
impl Give {
    fn site(&self) -> Option<Own> {
        let papers = self.papers.read().ok()?;
        let identity = Identity::read(&papers.0, &papers.1).ok()?;
        let mut site = Site::new(vec![(Rc::new(identity), None)]);
        site.versions = vec![Version::Tls13];
        site.protocols = vec![nts::PROTOCOL.to_vec()];
        if !self.suites.is_empty() {
            (site.suites, site.prefers_own) = (self.suites.clone(), true);
        }
        if !self.groups.is_empty() {
            site.groups.clone_from(&self.groups);
        }
        // Nobody comes back with a ticket: each client gets new keys.
        site.count = 0;
        Some(Own(Rc::new(site)))
    }
    fn one(&self, stream: TcpStream, from: SocketAddr) -> Said {
        let start = Instant::now();
        let _ = stream.set_nodelay(true);
        let mut stream = Hurried { stream, end: start + PATIENCE };
        let mut worked = Duration::ZERO;
        let mut server = Server::default();
        let result = self.talk(&mut stream, &mut server, &mut worked);
        let how = server.agreed.suite().filter(|_| server.agreed.exporter.is_some());
        let class = match (&result, how) {
            (Ok(_), _) => 0,
            (Err(_), None) => 1,
            _ => 2,
        };
        let took = start.elapsed().as_secs_f64();
        let said = match (result, how) {
            (Ok(aead), how) => format!("OK, {}, AEAD {aead}", how.unwrap_or_default()),
            (Err(why), Some(how)) => format!("failed, {how}: {why}"),
            (Err(why), None) => format!("no TLS: {why}"),
        };
        let text = format!("NTS-KE from {from}: {said}, took {took:.3} s");
        Said { class, took, worked: worked.as_secs_f64(), text }
    }
    /// The cipher that the client gets, or why it gets nothing.
    fn talk(
        &self,
        stream: &mut Hurried,
        server: &mut Server,
        worked: &mut Duration,
    ) -> Result<u16, String> {
        let begin = Instant::now();
        let site = self.site().ok_or("the certificate cannot be used")?;
        *worked += begin.elapsed();
        let mut end = None;
        let done = loop {
            let mut buffer = [0; 4096];
            let size = match stream.read(&mut buffer) {
                Ok(0) => break Err("the client left".to_owned()),
                Ok(size) => size,
                Err(e) => {
                    end = Some(1);
                    break Err(bu_diag::file_error(&e));
                }
            };
            let begin = Instant::now();
            let taken = server.take(&buffer[..size], &site);
            let whole = nts::is_whole(&server.plain);
            let reply = match taken {
                Err(failure) => Some(Err(failure.1.to_owned())),
                Ok(()) if server.is_open() && server.agreed.protocol.is_none() => {
                    Some(Err("the client does not ask for ntske/1".into()))
                }
                Ok(()) if server.plain.len() > MOST => {
                    end = Some(1);
                    Some(Err("the request is too long".into()))
                }
                Ok(()) if whole => Some(self.reply(server).map_err(|(code, why)| {
                    end = Some(code);
                    why
                })),
                Ok(()) => None,
            };
            *worked += begin.elapsed();
            if let Some(reply) = reply {
                break reply;
            }
            let out = std::mem::take(&mut server.out);
            stream.write_all(&out).map_err(|e| bu_diag::file_error(&e))?;
        };
        let words = match &done {
            Ok((_, words)) => Some(words.clone()),
            Err(_) => end.map(nts::refusal),
        };
        if let Some(words) = words.filter(|_| server.is_open()) {
            let _ = server.send(&words, 16384);
        }
        server.close();
        // The answer to a slow client may still go out.
        stream.end = stream.end.max(Instant::now() + Duration::from_millis(200));
        let sent = stream.write_all(&std::mem::take(&mut server.out));
        match done {
            Ok((aead, _)) => sent.map(|()| aead).map_err(|e| bu_diag::file_error(&e)),
            Err(why) => Err(why),
        }
    }
    /// The answer to a whole request.
    fn reply(&self, server: &Server) -> Result<(u16, Vec<u8>), (u16, String)> {
        let aead = nts::wanted(&server.plain, self.aead)?;
        let broken = |why: &str| (2, why.to_owned());
        let exporter = server.agreed.exporter.as_ref().ok_or_else(|| broken("no keys"))?;
        let keys = Keys::draw(exporter, aead);
        let mut jar = self.jar.lock().map_err(|_| broken("no cookies"))?;
        let cookies = (0..COOKIES).map(|_| jar.make(&keys)).collect::<io::Result<Vec<_>>>();
        let cookies = cookies.map_err(|e| broken(&bu_diag::file_error(&e)))?;
        Ok((aead, nts::answer(aead, &cookies)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_question_begins_with_another_address_that_has_a_route() {
        let all = [[127, 0, 0, 1], [0, 0, 0, 0], [127, 0, 0, 2], [127, 0, 0, 3]];
        let mut all: Vec<_> = all.iter().map(|ip| SocketAddr::from((*ip, 1))).collect();
        all.insert(1, "[2001:db8::1]:1".parse().unwrap());
        let last = |turn| {
            let found = usable(all.clone(), turn, SocketAddr::is_ipv4).unwrap();
            found.iter().map(|a| a.to_string().as_bytes()[8]).collect::<Vec<_>>()
        };
        assert_eq!([0, 1, 2, 3].map(last), [b"123", b"231", b"312", b"123"].map(|a| a.to_vec()));
        assert!(usable(Vec::new(), 3, |_| true).is_err() && usable(all, 3, |_| false).is_err());
    }

    #[test]
    fn the_advice_names_the_clock_and_what_else_was_tried() {
        let (clock, since) = (1000, 1_798_700_000);
        assert!(advice(true, since, clock).contains("says 1970-01-01, and 2026-12-31, when"));
        // What is known of the time was not asked about the end of a certificate.
        for text in [advice(false, since, clock), advice(true, 0, clock)] {
            assert!(text.contains("says 1970-01-01. If the clock is wrong, set it"), "{text}");
        }
    }
}
