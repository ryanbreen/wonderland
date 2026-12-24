//! HTTP/3: connections over QUIC, and their race with those over TCP.
use super::*;
use crate::connect::{self, Connection, Place, Speech};
use crate::origin::{self, Origin};
use crate::report::Report;
use crate::route::Way;
use crate::transfer::{transport, TIME};
use crate::{tls, trace};
use bu_http::{
    url::{Scheme, Url},
    Pace,
};
use bu_http3::Exchange;
use bu_quic::Endpoint;
use bu_tls::quic::{Client, Settled};
use bu_tls::{Fault, Settings, Trust};
use std::cell::{Cell, RefCell};
use std::io::ErrorKind::{ConnectionRefused, Interrupted, WouldBlock};
use std::net::{SocketAddr, UdpSocket};
use std::os::fd::AsFd;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

/// Why there is no connection.
#[derive(Clone, Copy)]
struct Failed {
    error: Error,
    /// The time was up.
    late: bool,
    /// What is wrong with the certificate, as a number of verify(1ssl).
    verdict: u8,
}
/// A connection that is ready for HTTP/3, and what the server showed.
struct Met {
    end: Endpoint<Probe, Settled>,
    verdict: u8,
    certificates: Vec<Vec<u8>>,
}

/// The error of a connection over TCP that came too late.
#[derive(Debug)]
pub(crate) struct Overtaken;
impl std::fmt::Display for Overtaken {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("another connection was faster")
    }
}
impl std::error::Error for Overtaken {}

/// Send a datagram without waiting. One that finds no room, or is too large
/// for the path, is lost like any other.
pub(crate) fn send(socket: &UdpSocket, datagram: &[u8]) -> io::Result<()> {
    match socket.send(datagram) {
        // An earlier datagram can be behind this. The next read tells too.
        Err(error) if error.kind() == ConnectionRefused => Err(error),
        _ => Ok(()),
    }
}
/// Take a datagram, waiting for up to this long.
pub(crate) fn receive(
    socket: &UdpSocket,
    buffer: &mut [u8],
    wait: Duration,
) -> io::Result<Option<usize>> {
    use bu_sys::accounts::session::{wait_ready, Ready};
    for wait in [Some(wait).filter(|wait| !wait.is_zero()), None] {
        let read = match socket.recv(buffer) {
            // The server is gone, but what it sent before can still wait here.
            Err(e) if e.kind() == ConnectionRefused => socket.recv(buffer).map_err(|_| e),
            read => read,
        };
        match read {
            Err(e) if matches!(e.kind(), WouldBlock | Interrupted) => {}
            read => return read.map(Some),
        }
        let Some(wait) = wait else {
            break;
        };
        let ready = &mut [Ready::new(socket.as_fd(), true, false)];
        match wait_ready(ready, Some(wait)) {
            Err(e) if e.kind() != Interrupted => return Err(e),
            Ok(0) => break,
            _ => {}
        }
    }
    Ok(None)
}

/// The socket of a connection that begins.
struct Probe(UdpSocket);
impl bu_quic::Wire for Probe {
    fn send(&mut self, datagram: &[u8]) -> io::Result<()> {
        send(&self.0, datagram)
    }
    fn receive(&mut self, buffer: &mut [u8], wait: Duration) -> io::Result<Option<usize>> {
        receive(&self.0, buffer, wait)
    }
}
/// The socket of a connection in use, with the limits of its transfer.
pub(crate) struct Wire(Connection);
impl bu_quic::Wire for Wire {
    fn send(&mut self, datagram: &[u8]) -> io::Result<()> {
        self.0.post(datagram)
    }
    fn receive(&mut self, buffer: &mut [u8], wait: Duration) -> io::Result<Option<usize>> {
        self.0.fetch(buffer, wait)
    }
    fn moved(&mut self, bytes: u64) -> io::Result<()> {
        self.0.tally(bytes)
    }
}
/// A connection in use. A writer that takes its time can have it too, to answer
/// the server.
#[derive(Clone)]
pub(crate) struct Three(Rc<RefCell<Exchange<Wire>>>);
impl Three {
    pub(crate) fn alive(&self) -> bool {
        self.0.borrow_mut().alive()
    }
    pub(crate) fn idle(&self) -> bool {
        self.0.borrow().idle()
    }
    pub(crate) fn trailer(&self) -> Vec<u8> {
        std::mem::take(&mut self.0.borrow_mut().trailer)
    }
    pub(crate) fn ask(&self, request: &[u8], body: bool) -> io::Result<()> {
        self.0.borrow_mut().ask(request, body)
    }
    pub(crate) fn send(&self, body: &[u8], pace: Pace) -> io::Result<()> {
        self.0.borrow_mut().send(body, pace)
    }
}
impl io::Read for Three {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.0.borrow_mut().read(buf)
    }
}
/// A writer that is slow on purpose, for --limit-rate. A system answers for a
/// connection over TCP meanwhile, but no one does for QUIC.
pub(crate) struct Tended<W> {
    pub(crate) out: W,
    pub(crate) three: Option<Three>,
}
impl<W: io::Write> io::Write for Tended<W> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if let Some(three) = &self.three {
            three.0.borrow_mut().tend()?;
        }
        self.out.write(data)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}

/// There is no QUIC over a Unix socket.
pub(crate) const SOCKET: Error = (96, "QUIC connection error");
/// Whether a request goes to HTTP/3. If not, there can be a reason, which the
/// user hears when nothing else works either.
pub(crate) enum Fit {
    Try,
    No(Option<&'static str>),
}
/// An error is for a request that wants HTTP/3 and nothing else.
pub(crate) fn fits(opts: &Options, url: &Url, place: &Place, speech: Speech) -> Result<Fit> {
    let only = speech == Speech::OnlyThree;
    // As in the reference, there is no HTTP/3 without ALPN, not even for
    // --http3-only, except at a place of --alt-svc.
    let bare = opts.lacks("alpn") && place.path.instead.is_none();
    if !only && (speech != Speech::Three || bare) {
        return Ok(Fit::No(None));
    }
    if url.scheme != Scheme::Https {
        return match only {
            true => Err((3, "HTTP/3 requested for non-HTTPS URL")),
            false => Ok(Fit::No(None)),
        };
    }
    if let Some(proxy) = place.path.proxies.last() {
        let text = match proxy.way {
            Way::Http => "HTTP/3 is not supported over an HTTP proxy",
            _ => "HTTP/3 is not supported over a SOCKS proxy",
        };
        if only {
            return Err((3, text));
        }
        trace::info(text);
        return Ok(Fit::No(Some(text)));
    }
    if bare {
        return Ok(Fit::No(None));
    }
    if opts
        .last(&["unix-socket", "abstract-unix-socket"])
        .is_some()
    {
        return match only {
            true => Err(SOCKET),
            false => Ok(Fit::No(None)),
        };
    }
    Ok(Fit::Try)
}

/// Where to connect to, and how.
pub(crate) struct Goal<'a> {
    pub(crate) opts: &'a Options,
    pub(crate) peer: tls::Peer<'a>,
    /// The name of the server for messages.
    pub(crate) name: &'a [u8],
    pub(crate) port: u16,
    pub(crate) addresses: &'a [SocketAddr],
    pub(crate) end: Instant,
}
/// The head start of an address, and of QUIC, which has a quarter of it.
fn pause(opts: &Options) -> Duration {
    Duration::from_millis(opts.number("happy-eyeballs-timeout-ms").unwrap_or(200))
}
/// What the reference calls the errors of a connection that did not begin.
fn title(code: u8) -> &'static str {
    match code {
        28 => "Timeout was reached",
        35 => "SSL connect error",
        45 => "Failed binding local connection end",
        58 => "Problem with the local SSL certificate",
        59 => "Could not use specified SSL cipher",
        60 => "SSL peer certificate or SSH remote key was not OK",
        77 => "Problem with the SSL CA cert (path? access rights?)",
        82 => "Failed to load CRL file (path? access rights?, format?)",
        90 => "SSL public key does not match pinned public key",
        91 => "SSL server certificate status verification FAILED",
        _ => NOWHERE,
    }
}
const NOWHERE: &str = "Could not connect to server";

/// The errors of the addresses so far.
#[derive(Default)]
struct Missed {
    /// The first of them, which the user hears.
    text: Option<&'static str>,
    /// The status of the last address of the same kind as the first one, which
    /// counts.
    code: Option<u8>,
    verdict: u8,
}
struct Plan<'a> {
    goal: &'a Goal<'a>,
    origin: Origin,
    start: Instant,
    /// Another connection was faster.
    stop: &'a AtomicBool,
}
impl Plan<'_> {
    fn new<'a>(goal: &'a Goal<'a>, stop: &'a AtomicBool) -> Result<Plan<'a>> {
        Ok(Plan {
            goal,
            origin: Origin::read(goal.opts, false)?,
            start: Instant::now(),
            stop,
        })
    }
    /// Connect to the first address that answers.
    fn meet(&self) -> std::result::Result<Met, Failed> {
        // Between two connections, no look at one may take long.
        const SHORT: Duration = Duration::from_millis(2);
        const LONG: Duration = Duration::from_millis(10);
        let Goal {
            opts,
            ref peer,
            addresses,
            end,
            ..
        } = *self.goal;
        let mut missed = Missed::default();
        let unread = Cell::new(None);
        let find = |_| {
            let grounds = tls::grounds(opts, peer.side, || ());
            grounds.map_err(|error| {
                unread.set(Some(error));
                io::Error::other(error.1)
            })
        };
        // Only a server that a try can reach needs the certificate of the user.
        let terms = std::cell::OnceCell::new();
        let pause = pause(opts);
        let mut left = addresses.iter();
        let mut tries: Vec<(&SocketAddr, Endpoint<Probe, Client>)> = Vec::new();
        let mut due = self.start;
        loop {
            let now = Instant::now();
            if self.stop.load(Relaxed) || now >= end {
                quit(tries);
                return Err(Failed {
                    error: missed.text.map_or(TIME, |text| (28, text)),
                    late: true,
                    verdict: missed.verdict.max(1),
                });
            }
            if tries.is_empty() || now >= due {
                if let Some(address) = left.next() {
                    trace::info(&format!("  Trying {address}..."));
                    let terms = match terms.get() {
                        Some(terms) => Ok(terms),
                        None => tls::Terms::read(opts, peer).and_then(|new| match new.modern() {
                            true => Ok(terms.get_or_init(|| new)),
                            false => Err((35, "QUIC needs at least TLS version 1.3")),
                        }),
                    };
                    let new = terms.map_err(|error| (error, true)).and_then(|terms| {
                        let settings = Settings {
                            trust: Trust::Later(&find),
                            protocols: peer.protocols,
                            // TLS 1.3 has no use for a password.
                            login: None,
                            ..terms.settings(opts, peer.side)
                        };
                        let new = self.begin(address, settings);
                        new.map_err(|error| match unread.take() {
                            // The user knows this one already.
                            Some(error) => (error, false),
                            None if lacking(address, &error) => (LACKS, true),
                            None => (reason(error).1, true),
                        })
                    });
                    match new {
                        Ok(Some(new)) => tries.push((address, new)),
                        Ok(None) => {
                            missed.code.get_or_insert(7);
                        }
                        Err((error, tell)) => self.miss(address, (1, error), tell, &mut missed),
                    }
                    due = Instant::now() + pause;
                    continue;
                }
            }
            if tries.is_empty() {
                let (shown, port) = (String::from_utf8_lossy(self.goal.name), self.goal.port);
                let spent = self.start.elapsed().as_millis();
                let code = missed.code.unwrap_or(7);
                let title = title(code);
                trace::info(&format!(
                    "Failed to connect to {shown} port {port} after {spent} ms: {title}"
                ));
                return Err(Failed {
                    error: (code, missed.text.unwrap_or(title)),
                    late: false,
                    verdict: missed.verdict.max(1),
                });
            }
            let alone = tries.len() == 1;
            let wait = if alone { LONG } else { SHORT };
            let wait = wait.min(end.saturating_duration_since(now));
            let mut at = 0;
            while at < tries.len() {
                let (address, own) = &mut tries[at];
                let address = *address;
                let wrong = match own.pump(wait) {
                    Err(error) => reason(error),
                    Ok(()) if !own.connection.complete() => {
                        at += 1;
                        continue;
                    }
                    Ok(()) => {
                        let met = own.tls.met();
                        let good = met.map(|met| {
                            let (verdict, good) = tls::check(opts, peer.side, peer.server.0, met);
                            (verdict, good.map(|()| met.certificates().to_vec()))
                        });
                        let good = good.unwrap_or((1, Err((35, title(35)))));
                        match good {
                            (verdict, Err(error)) => {
                                own.close(bu_http3::code::NO_ERROR, true);
                                (verdict, error)
                            }
                            (verdict, Ok(certificates)) => {
                                let (_, own) = tries.swap_remove(at);
                                quit(tries);
                                return Ok(Met {
                                    end: own.with(|wire| wire, Client::settled),
                                    verdict,
                                    certificates,
                                });
                            }
                        }
                    }
                };
                tries.remove(at);
                self.miss(address, wrong, true, &mut missed);
                // The next address need not wait any longer.
                due = now;
            }
        }
    }
    /// Start a connection to an address, or None if it did not get that far.
    fn begin<'a>(
        &self,
        address: &SocketAddr,
        settings: Settings<'a>,
    ) -> io::Result<Option<Endpoint<Probe, Client<'a>>>>
    where
        Self: 'a,
    {
        let socket = match self.origin.packets(*address) {
            // None of the addresses to start from is of its kind.
            Err(error) if error.kind() == ConnectionRefused => return Ok(None),
            socket => socket?,
        };
        self.origin.tell(*address, socket.local_addr().ok());
        socket.connect(address)?;
        socket.set_nonblocking(true)?;
        // Only speedups, so a system without them is no reason to stop.
        const ROOM: i32 = 4 << 20;
        let _ = bu_sys::udp::room(&socket, ROOM);
        let _ = bu_sys::udp::whole(&socket, address.is_ipv6());
        let connection = bu_quic::Connection::start(Instant::now())?;
        let host = self.goal.peer.server.0;
        let (tls, events) = Client::start(host, settings, &connection.parameters())?;
        Ok(Some(Endpoint::new(Probe(socket), tls, connection, events)))
    }
    /// Tell that an address did not answer as it should.
    fn miss(
        &self,
        address: &SocketAddr,
        (verdict, error): (u8, Error),
        tell: bool,
        missed: &mut Missed,
    ) {
        if tell {
            trace::info(error.1);
        }
        let (ip, port) = (address.ip(), address.port());
        if error.0 != 45 {
            let title = title(error.0);
            trace::info(&format!("QUIC connect to {ip} port {port} failed: {title}"));
        }
        missed.text.get_or_insert(error.1);
        missed.verdict = verdict;
        let first = self.goal.addresses[0].is_ipv4();
        if first == address.is_ipv4() || missed.code.is_none() {
            missed.code = Some(error.0);
        }
    }
}
/// End the connections that lost.
fn quit(tries: Vec<(&SocketAddr, Endpoint<Probe, Client>)>) {
    for (_, mut other) in tries {
        other.close(0, false);
    }
}
/// Whether the system has no UDP over IPv6, as Breenix.
fn lacking(address: &SocketAddr, error: &io::Error) -> bool {
    const EAFNOSUPPORT: i32 = 97;
    let own = cfg!(target_os = "breenix") && address.is_ipv6();
    own && error.raw_os_error() == Some(EAFNOSUPPORT)
}
const LACKS: Error = (
    7,
    "HTTP/3 over IPv6 needs UDP over IPv6, which Breenix lacks",
);
/// Why a connection did not begin, with a number for the certificate.
fn reason(error: io::Error) -> (u8, Error) {
    if let Some(error) = origin::unbound(&error) {
        return (1, error);
    }
    if let Some(Fault::Untrusted(reason)) = Fault::of(&error) {
        return tls::untrusted(reason);
    }
    if error.kind() == ConnectionRefused {
        // The number is the one that OpenSSL gives to this error on Linux.
        return (1, (7, "error:8000006F:system library::Connection refused"));
    }
    if let Some(fault) = bu_quic::Fault::of(&error) {
        trace::info(&format!("QUIC: {fault}"));
        let text = match fault {
            bu_quic::Fault::Closed { .. } | bu_quic::Fault::Reset => GONE,
            _ => "error:0A00017E:SSL routines::quic protocol error",
        };
        return (1, (7, text));
    }
    if error.raw_os_error().is_none() {
        trace::info(&error.to_string());
        let text = "error:0A000189:SSL routines::quic handshake layer error";
        return (1, (7, text));
    }
    let text = super::reason(&error);
    (1, message(7, text.to_string()))
}

/// The error of an exchange, if QUIC or HTTP/3 is behind it. `begun` tells
/// that the reply began before it. The reference does not say what the server
/// gave as its reason, so -v has that.
pub(crate) fn failure(error: &io::Error, begun: bool) -> Option<Error> {
    use bu_http3::Fault::{Cut, Protocol, Refused, Stream};
    if let Some(fault) = bu_quic::Fault::of(error) {
        trace::info(&format!("QUIC: {fault}"));
        return Some((56, GONE));
    }
    let fault = bu_http3::Fault::of(error)?;
    let id = match fault {
        Protocol(..) => return Some(message(95, fault.to_string())),
        Cut => return Some((18, "partial file")),
        Stream(id, _) | Refused(id) => id,
    };
    trace::info(&fault.to_string());
    let code = if begun { 18 } else { 95 };
    let text = format!("HTTP/3 stream {id} reset by server");
    Some(message(code, text))
}
/// What the reference says when the server ends a connection.
const GONE: &str = "QUIC connection has been shut down";

/// What won the race: a connection over QUIC, or what `tcp` made.
pub(crate) enum Won<T> {
    Quic(Box<(Three, Connection)>),
    Tcp(T),
}
/// Connect over QUIC, and unless `only` that will do, over TCP too when that
/// does not answer at once.
pub(crate) fn race<T>(
    goal: &Goal,
    only: bool,
    info: &mut Report,
    tcp: impl FnOnce(&mut Report) -> Result<T>,
) -> Result<Won<T>> {
    let stop = AtomicBool::new(false);
    let plan = Plan::new(goal, &stop)?;
    info.heard = false;
    let before = (info.connect, info.secure, info.connects);
    let won = |met: Met, info: &mut Report| {
        // What a slower connection did is not a part of this one.
        (info.connect, info.secure, info.connects) = before;
        let spent = info.hop.elapsed();
        info.connect += spent;
        info.secure += spent;
        info.connects += 1;
        info.verdicts.0 = met.verdict;
        info.certificates = met.certificates;
        let kept = met.end.wire.0.try_clone().map_err(transport)?;
        let kept = Connection::udp(kept, Some(goal.end));
        let end = met.end.with(|_| Wire(kept.clone()), |tls| tls);
        let three = Exchange::new(end).map_err(connect::failure)?;
        let three = Three(Rc::new(RefCell::new(three)));
        Ok(Won::Quic(Box::new((three, kept))))
    };
    if only {
        return match plan.meet() {
            Ok(met) => won(met, info),
            Err(failed) => {
                info.refused = failed.error.0 == 7;
                info.verdicts.0 = failed.verdict;
                info.heard = !failed.late;
                Err(failed.error)
            }
        };
    }
    let done = Arc::new(AtomicBool::new(false));
    let at = trace::here();
    thread::scope(|scope| {
        let (send, results) = channel::<std::result::Result<Met, Failed>>();
        let (own, plan) = (done.clone(), &plan);
        scope.spawn(move || {
            trace::join(at);
            let met = plan.meet();
            own.store(met.is_ok(), Relaxed);
            // Without a receiver, TCP won.
            let _ = send.send(met);
        });
        let first = results.recv_timeout(pause(goal.opts) / 4);
        let earlier = match first {
            Ok(Ok(met)) => return won(met, info),
            Ok(Err(failed)) => Some(failed),
            Err(_) => None,
        };
        info.rival = earlier.is_none().then_some(done);
        let result = tcp(info);
        info.rival = None;
        let error = match result {
            Ok(connection) => {
                stop.store(true, Relaxed);
                if let Ok(Ok(mut late)) = results.recv() {
                    late.end.close(bu_http3::code::NO_ERROR, true);
                }
                return Ok(Won::Tcp(connection));
            }
            Err(error) => error,
        };
        trace::info(error.1);
        info.heard = true;
        // The status is that of QUIC, and the text that of the first failure.
        if let Some(first) = earlier {
            return Err(first.error);
        }
        match results.recv() {
            Ok(Ok(met)) => won(met, info),
            Ok(Err(last)) => Err((last.error.0, error.1)),
            Err(_) => Err(error),
        }
    })
}
/// Connect over TCP, unless a rival is faster.
pub(crate) fn against<T: Send + 'static>(
    rival: Option<&Arc<AtomicBool>>,
    addresses: &[SocketAddr],
    connect: impl FnOnce(&[SocketAddr]) -> io::Result<T> + Send + 'static,
) -> io::Result<T> {
    const LOOK: Duration = Duration::from_millis(5);
    let Some(rival) = rival else {
        return connect(addresses);
    };
    let (send, result) = channel();
    let addresses = addresses.to_vec();
    // The thread ends by itself, at the latest when the time is up.
    thread::spawn(move || send.send(connect(&addresses)));
    loop {
        match result.recv_timeout(LOOK) {
            Ok(tcp) => return tcp,
            Err(RecvTimeoutError::Timeout) if !rival.load(Relaxed) => {}
            Err(_) => return Err(io::Error::other(Overtaken)),
        }
    }
}
