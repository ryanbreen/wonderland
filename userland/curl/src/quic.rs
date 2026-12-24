//! HTTP/3: connections over QUIC, and their race with those over TCP.
use super::*;
use crate::connect::{self, Connection, Credentials, Place, Speech};
use crate::report::Report;
use crate::route::Way;
use crate::trace;
use crate::transfer::{transport, TIME};
use bu_http::url::{Scheme, Url};
use bu_http3::Exchange;
use bu_quic::Endpoint;
use bu_tls::quic::{Client, Settled};
use std::io::ErrorKind::{ConnectionRefused, Interrupted, WouldBlock};
use std::net::{SocketAddr, TcpStream, UdpSocket};
use std::os::fd::AsFd;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::mpsc::{channel, RecvTimeoutError};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

/// Why there is no connection, and whether that is because of the time.
#[derive(Clone, Copy)]
struct Failed(Error, bool);
/// A connection that is ready for HTTP/3.
type Met = Endpoint<Probe, Settled>;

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
        match socket.recv(buffer) {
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
}
pub(crate) type Three = Exchange<Wire>;

/// Whether a request goes to HTTP/3, and if so, the reason why that has to
/// fail, if there is one. An error is for a request that wants nothing else.
pub(crate) fn fits(
    opts: &Options,
    url: &Url,
    place: &Place,
    speech: Speech,
) -> Result<Option<Option<Error>>> {
    let only = speech == Speech::OnlyThree;
    if !only && speech != Speech::Three || opts.lacks("alpn") {
        return Ok(None);
    }
    let other = |error: Error| if only { Err(error) } else { Ok(None) };
    if url.scheme != Scheme::Https {
        return other((3, "HTTP/3 requested for non-HTTPS URL"));
    }
    if let Some(proxy) = place.path.proxies.last() {
        let error = match proxy.way {
            Way::Http => (3, "HTTP/3 is not supported over an HTTP proxy"),
            _ => (3, "HTTP/3 is not supported over a SOCKS proxy"),
        };
        trace::info(error.1);
        return other(error);
    }
    if opts.last(&["unix-socket", "abstract-unix-socket"]).is_some() {
        return other((96, "QUIC connection error"));
    }
    let old = matches!(opts.get("tls-max"), Some(b"1.0" | b"1.1" | b"1.2"));
    let error = (35, "QUIC needs at least TLS version 1.3");
    match old {
        true if only => Err(error),
        true => Ok(Some(Some(error))),
        false => Ok(Some(None)),
    }
}

/// Where to connect to, and how.
pub(crate) struct Goal<'a> {
    pub(crate) opts: &'a Options,
    /// The name in the certificate, and the one in messages.
    pub(crate) host: &'a [u8],
    pub(crate) name: &'a [u8],
    pub(crate) port: u16,
    pub(crate) addresses: &'a [SocketAddr],
    /// Whether the server is the one of the user.
    pub(crate) own: bool,
    pub(crate) end: Instant,
}
struct Plan<'a> {
    goal: &'a Goal<'a>,
    credentials: Credentials,
    start: Instant,
    /// Another connection was faster.
    stop: &'a AtomicBool,
}
/// The head start of an address, and of QUIC, which has a quarter of it.
fn pause(opts: &Options) -> Duration {
    Duration::from_millis(opts.number("happy-eyeballs-timeout-ms").unwrap_or(200))
}

impl Plan<'_> {
    /// Connect to the first address that answers.
    fn meet(&self) -> std::result::Result<Met, Failed> {
        // Between two connections, no look at one may take long.
        const SHORT: Duration = Duration::from_millis(2);
        const LONG: Duration = Duration::from_millis(10);
        let pause = pause(self.goal.opts);
        let mut addresses = self.goal.addresses.iter();
        let mut tries: Vec<(SocketAddr, Endpoint<Probe, Client>)> = Vec::new();
        let mut due = self.start;
        let mut first = None;
        loop {
            let now = Instant::now();
            if self.stop.load(Relaxed) || now >= self.goal.end {
                for (_, mut other) in tries {
                    other.close(0, false);
                }
                return Err(Failed(first.unwrap_or(TIME), true));
            }
            if tries.is_empty() || now >= due {
                if let Some(address) = addresses.next() {
                    trace::info(&format!("  Trying {address}..."));
                    match self.begin(address) {
                        Ok(new) => tries.push((*address, new)),
                        Err(error) => self.missed(address, error, &mut first),
                    }
                    due = Instant::now() + pause;
                    continue;
                }
            }
            if tries.is_empty() {
                let (shown, port) = (String::from_utf8_lossy(self.goal.name), self.goal.port);
                let spent = self.start.elapsed().as_millis();
                trace::info(&format!(
                    "Failed to connect to {shown} port {port} after {spent} ms: \
                     Could not connect to server"
                ));
                let error = first.unwrap_or((7, "Could not connect to server"));
                return Err(Failed(error, false));
            }
            let alone = tries.len() == 1;
            let wait = if alone { LONG } else { SHORT };
            let wait = wait.min(self.goal.end.saturating_duration_since(now));
            let mut at = 0;
            while at < tries.len() {
                let (address, own) = &mut tries[at];
                match own.pump(wait) {
                    Ok(()) if own.connection.complete() => {
                        let (_, mut own) = tries.swap_remove(at);
                        for (_, mut other) in tries {
                            other.close(0, false);
                        }
                        let key = own.tls.public_key();
                        if let Err(error) = connect::pinned(self.goal.opts, key) {
                            trace::info(error.1);
                            own.close(bu_http3::code::NO_ERROR, true);
                            return Err(Failed(error, false));
                        }
                        return Ok(own.with(|wire| wire, Client::settled));
                    }
                    Ok(()) => at += 1,
                    Err(error) => {
                        let address = *address;
                        tries.remove(at);
                        let answered = bu_tls::Fault::of(&error).is_some();
                        self.missed(&address, error, &mut first);
                        if answered {
                            // The server is there, and no other address of it
                            // has another certificate.
                            return Err(Failed(first.unwrap_or(TIME), false));
                        }
                    }
                }
            }
        }
    }
    fn begin(&self, address: &SocketAddr) -> io::Result<Endpoint<Probe, Client<'_>>> {
        let any = if address.is_ipv4() { "0.0.0.0" } else { "::" };
        let any = any.parse().map_err(io::Error::other)?;
        let ports = self.goal.opts.get("local-port").and_then(options::ports);
        let (first, last) = ports.unwrap_or((0, 0));
        let mut ports = first..=last;
        let socket = loop {
            let port = ports.next().ok_or(io::ErrorKind::AddrInUse)?;
            match UdpSocket::bind(SocketAddr::new(any, port)) {
                Err(e) if e.kind() == io::ErrorKind::AddrInUse => {}
                socket => break socket?,
            }
        };
        socket.connect(address)?;
        socket.set_nonblocking(true)?;
        // Only speedups, so a system without them is no reason to stop.
        const ROOM: i32 = 4 << 20;
        let _ = bu_sys::udp::room(&socket, ROOM);
        if bu_sys::udp::whole(&socket, address.is_ipv6()).is_err() {
            trace::info("cannot send whole datagrams");
        }
        let now = Instant::now();
        let connection = bu_quic::Connection::start(now)?;
        let parameters = connection.parameters();
        let settings = self.credentials.settings(self.goal.opts, &[bu_http3::NAME]);
        let (tls, events) = Client::start(self.goal.host, settings, &parameters)?;
        Ok(Endpoint::new(Probe(socket), tls, connection, events))
    }
    /// Tell that an address did not answer. The first error of all is the one
    /// that counts.
    fn missed(&self, address: &SocketAddr, error: io::Error, first: &mut Option<Error>) {
        let new = Self::failure(error);
        trace::info(new.1);
        let (ip, port) = (address.ip(), address.port());
        if new.0 != 60 {
            trace::info(&format!(
                "QUIC connect to {ip} port {port} failed: Could not connect to server"
            ));
        }
        first.get_or_insert(new);
    }
    fn failure(error: io::Error) -> Error {
        if error.kind() == ConnectionRefused {
            // The number is the one that OpenSSL gives to this error on Linux.
            return (7, "error:8000006F:system library::Connection refused");
        }
        if bu_quic::Fault::of(&error).is_some() {
            return message(7, format!("QUIC: {error}"));
        }
        connect::distrust(error)
    }
}

/// The error of an exchange, if QUIC or HTTP/3 is behind it.
pub(crate) fn failure(error: &io::Error) -> Option<Error> {
    let fault = bu_http3::Fault::of(error).map(|fault| fault.to_string());
    let below = || bu_quic::Fault::of(error).map(|fault| format!("QUIC: {fault}"));
    Some(message(95, fault.or_else(below)?))
}

/// What won the race: a connection over QUIC, or what `tcp` made.
pub(crate) enum Won<T> {
    Quic(Box<Three>, Connection),
    Tcp(T),
}
/// Connect over QUIC, and unless `only` that will do, over TCP too when that
/// does not answer at once. `sure` is the reason why QUIC has to fail.
pub(crate) fn race<T>(
    goal: &Goal,
    speech: Speech,
    sure: Option<Error>,
    info: &mut Report,
    tcp: impl FnOnce(&mut Report) -> Result<T>,
) -> Result<Won<T>> {
    let opts = goal.opts;
    let stop = AtomicBool::new(false);
    let plan = Plan {
        goal,
        credentials: Credentials::read(opts, goal.own)?,
        start: Instant::now(),
        stop: &stop,
    };
    let before = (info.connect, info.secure, info.connects);
    let won = |met: Met, info: &mut Report| {
        // What a slower connection did is not a part of this one.
        (info.connect, info.secure, info.connects) = before;
        let spent = info.hop.elapsed();
        info.connect += spent;
        info.secure += spent;
        info.connects += 1;
        info.unverified = opts.has("insecure");
        trace::info(match opts.has("insecure") {
            true => "SSL certificate verification failed, continuing anyway.",
            false => "SSL certificate verified.",
        });
        let kept = met.wire.0.try_clone().map_err(transport)?;
        let kept = Connection::udp(kept, Some(goal.end));
        let met = met.with(|_| Wire(kept.clone()), |tls| tls);
        let three = Exchange::new(met).map_err(connect::failure)?;
        Ok(Won::Quic(Box::new(three), kept))
    };
    if speech == Speech::OnlyThree {
        return match plan.meet() {
            Ok(met) => won(met, info),
            Err(Failed(error, late)) => {
                info.refused = error.0 == 7;
                Err(if late { (28, error.1) } else { error })
            }
        };
    }
    let done = Arc::new(AtomicBool::new(false));
    let at = trace::here();
    thread::scope(|scope| {
        let (send, results) = channel::<std::result::Result<Met, Failed>>();
        let mut earlier = sure;
        if sure.is_none() {
            let done = &done;
            let plan = &plan;
            scope.spawn(move || {
                trace::join(at);
                let met = plan.meet();
                done.store(met.is_ok(), Relaxed);
                // Without a receiver, TCP won.
                let _ = send.send(met);
            });
            match results.recv_timeout(pause(opts) / 4) {
                Ok(Ok(met)) => return won(met, info),
                Ok(Err(Failed(error, _))) => earlier = Some(error),
                Err(_) => {}
            }
        }
        info.rival = earlier.is_none().then(|| done.clone());
        let result = tcp(info);
        info.rival = None;
        let error = match result {
            Ok(connection) => {
                stop.store(true, Relaxed);
                if let Ok(Ok(mut late)) = results.recv() {
                    late.close(bu_http3::code::NO_ERROR, true);
                }
                return Ok(Won::Tcp(connection));
            }
            Err(error) => error,
        };
        if let Some(first) = earlier {
            return Err((error.0, first.1));
        }
        match results.recv() {
            Ok(Ok(met)) => won(met, info),
            Ok(Err(Failed(last, late))) => Err((if late { 28 } else { last.0 }, error.1)),
            Err(_) => Err(error),
        }
    })
}
/// Connect over TCP, unless a rival is faster.
pub(crate) fn against(
    rival: Option<&Arc<AtomicBool>>,
    addresses: &[SocketAddr],
    connect: impl FnOnce(&[SocketAddr]) -> io::Result<TcpStream> + Send + 'static,
) -> io::Result<TcpStream> {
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
