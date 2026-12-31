//! The connection of a transfer: to the server or through proxies, over
//! TCP or a Unix socket, and with TLS or without.
use super::*;
use crate::ahead::{self, Ahead};
use crate::body::{self, Body};
use crate::doh;
use crate::door::{self, Door, Handshake};
use crate::flow::Flow;
use crate::mux::{self, Core, Handle, Hub, Maker, Trunks};
use crate::origin::{self, Origin};
use crate::request::{agent, field};
use crate::route::{Path, Proxy, Way};
use crate::transfer::{duration, held, sending, transport, Shared, TIME};
use crate::{meter, quic, report::Report, tls, trace};
use bu_http::url::{Scheme, Url};
use bu_http::{h2, Malformed, Pace, Response};
use bu_inet::{socks, Family};
use bu_sys::accounts::session::{wait_ready, Ready};
use bu_sys::socket::{self, Setting};
use bu_tls::Fault;
use std::{
    ffi::OsStr,
    io::{BufRead, BufReader, ErrorKind::WouldBlock, Read, Write},
    net::{SocketAddr, TcpStream, UdpSocket},
    os::{
        fd::{AsFd, BorrowedFd},
        unix::{ffi::OsStrExt, net::UnixStream},
    },
    sync::{
        atomic::{AtomicBool, Ordering::Relaxed},
        mpsc, Arc, Mutex,
    },
    time::{Duration, Instant},
};

pub(crate) enum Socket {
    Tcp(TcpStream),
    Unix(UnixStream),
    /// For QUIC, which takes whole datagrams.
    Udp(UdpSocket),
}
/// The end that a failed transfer brings to the others with --fail-early.
pub(crate) struct Halt {
    /// Whether that can happen, so that each wait looks after it.
    pub(crate) can: AtomicBool,
    pub(crate) is: AtomicBool,
}
pub(crate) static HALT: Halt = Halt {
    can: AtomicBool::new(false),
    is: AtomicBool::new(false),
};
impl Halt {
    /// How long a wait can be before the next look.
    fn look(&self) -> Option<Duration> {
        const LOOK: Duration = Duration::from_millis(50);
        self.can.load(Relaxed).then_some(LOOK)
    }
    /// Wait for so long, or until the transfer has to end, and tell whether it goes on.
    pub(crate) fn pause(&self, time: Duration) -> bool {
        let start = Instant::now();
        while !self.is.load(Relaxed) {
            let left = time.saturating_sub(start.elapsed());
            if left.is_zero() {
                return true;
            }
            std::thread::sleep(self.look().map_or(left, |look| look.min(left)));
        }
        false
    }
    /// Do what has no limit of its own on another thread, and wait for it until `end`. It can
    /// take longer, but nobody waits then, and the result is None.
    pub(crate) fn within<T: Send + 'static>(
        &self,
        end: Option<Instant>,
        run: impl Fn() -> T + Send + Sync + 'static,
    ) -> Option<T> {
        if end.is_none() && self.look().is_none() {
            return Some(run());
        }
        let run = Arc::new(run);
        let own = run.clone();
        let (tell, hear) = mpsc::channel();
        let work = move || drop(tell.send(own()));
        if std::thread::Builder::new().spawn(work).is_err() {
            return Some(run());
        }
        while !self.is.load(Relaxed) {
            let left = end.map(|end| end.saturating_duration_since(Instant::now()));
            let wait = left.into_iter().chain(self.look()).min();
            match hear.recv_timeout(wait.unwrap_or_default()) {
                Ok(done) => return Some(done),
                Err(mpsc::RecvTimeoutError::Disconnected) => return None,
                Err(_) if left.is_some_and(|left| left.is_zero()) => return None,
                Err(_) => {}
            }
        }
        None
    }
    /// The error of a transfer that has to end.
    pub(crate) fn check(&self) -> io::Result<()> {
        match self.is.load(Relaxed) {
            true => Err(io::Error::other("stopped")),
            false => Ok(()),
        }
    }
}
/// What -Y and -y ask for: at least this many bytes a second, or the transfer
/// ends after this much time.
#[derive(Clone, Copy)]
struct Floor {
    least: u64,
    time: Duration,
    since: Instant,
    bytes: u64,
}
impl Floor {
    fn read(opts: &Options) -> Option<Self> {
        let (least, time) = (opts.number("speed-limit"), opts.number("speed-time"));
        if least.is_none() && time.is_none() {
            return None;
        }
        let floor = Self {
            least: least.unwrap_or(1),
            time: Duration::from_secs(time.unwrap_or(30)),
            since: Instant::now(),
            bytes: 0,
        };
        (floor.least > 0 && !floor.time.is_zero()).then_some(floor)
    }
    /// How long to wait before the next look.
    fn rest(&self) -> Duration {
        let rest = self.time.saturating_sub(self.since.elapsed());
        rest.max(Duration::from_millis(1))
    }
    /// Count some bytes, and end a transfer that was too slow for too long.
    fn count(&mut self, bytes: u64) -> io::Result<()> {
        self.bytes += bytes;
        if self.since.elapsed() < self.time {
            return Ok(());
        }
        if self.bytes / self.time.as_secs() < self.least {
            return Err(io::Error::other(Slow(self.least, self.time.as_secs())));
        }
        (self.since, self.bytes) = (Instant::now(), 0);
        Ok(())
    }
}
/// The error of a transfer below that speed.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Slow(u64, u64);
impl std::fmt::Display for Slow {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let Self(least, time) = self;
        write!(
            f,
            "Operation too slow. Less than {least} bytes/sec transferred the last {time} seconds"
        )
    }
}
impl std::error::Error for Slow {}

/// An address, or the name of a Unix socket, and its port.
type End = (Vec<u8>, u16);
fn end(address: io::Result<SocketAddr>) -> End {
    address.map_or((Vec::new(), 0), |a| (a.ip().to_string().into(), a.port()))
}

impl Socket {
    fn set_nonblocking(&self, on: bool) -> io::Result<()> {
        match self {
            Self::Tcp(tcp) => tcp.set_nonblocking(on),
            Self::Unix(unix) => unix.set_nonblocking(on),
            Self::Udp(udp) => udp.set_nonblocking(on),
        }
    }
    fn read(&self, b: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Tcp(tcp) => (&*tcp).read(b),
            Self::Unix(unix) => (&*unix).read(b),
            Self::Udp(udp) => udp.recv(b),
        }
    }
    fn write(&self, b: &[u8]) -> io::Result<usize> {
        match self {
            Self::Tcp(tcp) => (&*tcp).write(b),
            Self::Unix(unix) => (&*unix).write(b),
            Self::Udp(udp) => udp.send(b),
        }
    }
    fn fd(&self) -> BorrowedFd<'_> {
        match self {
            Self::Tcp(tcp) => tcp.as_fd(),
            Self::Unix(unix) => unix.as_fd(),
            Self::Udp(udp) => udp.as_fd(),
        }
    }
    /// Wait until there is something to read, or room to write too. Tell
    /// whether that is so.
    fn wait(&self, write: bool, time: Option<Duration>) -> io::Result<bool> {
        match wait_ready(&mut [Ready::new(self.fd(), true, write)], time) {
            Err(e) if e.kind() != io::ErrorKind::Interrupted => Err(e),
            found => Ok(found.is_ok_and(|n| n > 0)),
        }
    }
}
/// What HTTP/2 needs of a socket that never blocks, as many transfers can use it.
struct Duplex {
    /// The handshake is still to come, and waits for the server.
    waits: bool,
    /// What the socket has not taken yet. HTTP/2 adds a part of a body only
    /// when this is short, and none of it was refused, so that and the answers
    /// to the server are all.
    queue: Vec<u8>,
    /// The socket had no room for what is in there.
    stuck: bool,
    /// A thread writes to the socket, and takes what others add meanwhile.
    writes: bool,
    /// Someone was told that there is no room, and has to hear once there is.
    crowded: bool,
    /// Why a write failed. The system tells of a reset only once, and what the server said
    /// before it is still to be read, so the end of that has this error.
    broken: Option<io::ErrorKind>,
}
/// What the socket had no room for when nothing was to wait (`Connection::at_once`). TLS and
/// tunnels put bytes into records, and cannot take back a part of one.
#[derive(Default)]
struct Rest {
    /// Whether a write leaves here what does not go out.
    keeps: bool,
    bytes: Vec<u8>,
}
/// What arrived for HTTP/2, so that one look at the socket is enough for many
/// small records and frames.
#[derive(Default)]
struct Arrived {
    bytes: Vec<u8>,
    at: usize,
    end: usize,
    /// The error that came after them.
    fault: Option<io::Error>,
    /// Nothing more was there a moment ago.
    dry: bool,
    /// That does not count now.
    doubts: bool,
}
impl Arrived {
    /// Look at the socket, which does not block. The buffer is empty.
    fn fill(&mut self, socket: &Socket) -> io::Result<usize> {
        const ROOM: usize = 1 << 16;
        self.bytes.resize(ROOM, 0);
        (self.at, self.end) = (0, 0);
        self.end = socket.read(&mut self.bytes)?;
        self.dry = (1..ROOM).contains(&self.end);
        Ok(self.end)
    }
    fn read(&mut self, socket: &Socket, b: &mut [u8]) -> io::Result<usize> {
        if self.at == self.end {
            if let Some(fault) = self.fault.take() {
                return Err(fault);
            }
            if std::mem::take(&mut self.dry) && !self.doubts {
                return Err(WouldBlock.into());
            }
            self.fill(socket)?;
        }
        let count = b.len().min(self.end - self.at);
        b[..count].copy_from_slice(&self.bytes[self.at..self.at + count]);
        self.at += count;
        Ok(count)
    }
}
/// A value that all the copies of a connection share, on whatever thread.
#[derive(Default)]
pub(crate) struct Common<T>(Arc<Mutex<T>>);
impl<T> Clone for Common<T> {
    fn clone(&self) -> Self {
        Self(self.0.clone())
    }
}
impl<T: Clone> Common<T> {
    fn new(value: T) -> Self {
        Self(Arc::new(Mutex::new(value)))
    }
    pub(crate) fn get(&self) -> T {
        held(&self.0).clone()
    }
    fn set(&self, value: T) {
        *held(&self.0) = value;
    }
}
#[derive(Clone)]
pub(crate) struct Connection {
    socket: Arc<Socket>,
    pub(crate) deadline: Common<Option<Instant>>,
    /// Set for HTTP/2, whose socket never blocks.
    duplex: Arc<Mutex<Option<Duplex>>>,
    arrived: Arc<Mutex<Arrived>>,
    floor: Common<Option<Floor>>,
    /// A read takes only what is there already.
    glance: Common<bool>,
    rest: Arc<Mutex<Rest>>,
    /// The socket has no time limit for writes.
    free: Common<bool>,
    /// Set once another connection was faster than this new one.
    rival: Common<Option<Arc<AtomicBool>>>,
    /// What %{remote_ip} and %{local_ip} print.
    pub(crate) remote: End,
    pub(crate) local: End,
    /// How another connection for the same transfer starts.
    origin: Origin,
    /// What ties a login to the TLS with the server, and to that with a proxy.
    pub(crate) bindings: Common<(Vec<u8>, Vec<u8>)>,
}
impl Connection {
    fn new(socket: Socket, end: Option<Instant>, (remote, local): (End, End)) -> Self {
        Self {
            socket: Arc::new(socket),
            deadline: Common::new(end),
            floor: Common::default(),
            glance: Common::default(),
            rest: Arc::default(),
            free: Common::default(),
            rival: Common::default(),
            duplex: Arc::default(),
            arrived: Arc::default(),
            remote,
            local,
            origin: Origin::default(),
            bindings: Common::default(),
        }
    }
    fn tcp(stream: TcpStream, remote: io::Result<SocketAddr>, limit: Option<Instant>) -> Self {
        let ends = (end(remote), end(stream.local_addr()));
        Self::new(Socket::Tcp(stream), limit, ends)
    }
    pub(crate) fn udp(socket: UdpSocket, limit: Option<Instant>) -> Self {
        let ends = (end(socket.peer_addr()), end(socket.local_addr()));
        Self::new(Socket::Udp(socket), limit, ends)
    }
    /// The same connection for another transfer, with limits of its own.
    pub(crate) fn view(&self) -> Self {
        Self {
            deadline: Common::default(),
            floor: Common::default(),
            ..self.clone()
        }
    }
    /// How long this transfer can wait, or the error if that is over.
    pub(crate) fn patience(&self) -> io::Result<Option<Duration>> {
        let left = self.remaining()?;
        self.tally(0)?;
        let next = self.floor.get().map(|floor| floor.rest());
        Ok(left.into_iter().chain(next).chain(HALT.look()).min())
    }
    /// Count some bytes of this transfer for the least speed.
    pub(crate) fn tally(&self, bytes: u64) -> io::Result<()> {
        if let Some(mut floor) = self.floor.get() {
            floor.count(bytes)?;
            self.floor.set(Some(floor));
        }
        Ok(())
    }
    /// The header of a request is out. As in the reference, it is not a part of the speed.
    fn asked(&self) {
        if let Some(floor) = self.floor.get() {
            self.floor.set(Some(Floor { bytes: 0, ..floor }));
        }
    }
    fn remaining(&self) -> io::Result<Option<Duration>> {
        HALT.check()?;
        let rival = self.rival.get();
        if rival.as_ref().is_some_and(|rival| rival.load(Relaxed)) {
            return Err(io::Error::other(quic::Overtaken));
        }
        self.deadline
            .get()
            .map(|end| {
                end.checked_duration_since(Instant::now())
                    .filter(|v| !v.is_zero())
                    .ok_or_else(|| io::ErrorKind::TimedOut.into())
            })
            .transpose()
    }
    /// The address of the server, which a Unix socket does not have.
    pub(crate) fn peer(&self) -> io::Result<SocketAddr> {
        match &*self.socket {
            Socket::Tcp(tcp) => tcp.peer_addr(),
            Socket::Udp(udp) => udp.peer_addr(),
            Socket::Unix(_) => Err(io::ErrorKind::Unsupported.into()),
        }
    }
    /// The address of this side.
    pub(crate) fn own(&self) -> io::Result<SocketAddr> {
        match &*self.socket {
            Socket::Tcp(tcp) => tcp.local_addr(),
            Socket::Udp(udp) => udp.local_addr(),
            Socket::Unix(_) => Err(io::ErrorKind::Unsupported.into()),
        }
    }
    pub(crate) fn ends(&self) -> (End, End) {
        (self.remote.clone(), self.local.clone())
    }
    /// Take the connection that the other side opens, by the same deadline.
    pub(crate) fn accept(&self, listener: &std::net::TcpListener) -> Result<Self> {
        const WAIT: Duration = Duration::from_millis(5);
        let start = Instant::now();
        listener.set_nonblocking(true).map_err(transport)?;
        loop {
            match listener.accept() {
                Ok((stream, _)) => {
                    stream.set_nonblocking(false).map_err(transport)?;
                    let peer = stream.peer_addr();
                    let mut new = Self::tcp(stream, peer, None);
                    new.deadline = self.deadline.clone();
                    new.floor = self.floor.clone();
                    return Ok(new);
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                Err(e) => return Err(transport(e)),
            }
            // The reference waits a minute.
            if start.elapsed() > Duration::from_secs(60) || self.remaining().is_err() {
                return Err((12, "FTP response timeout"));
            }
            std::thread::sleep(WAIT);
        }
    }
    /// Wait for room to write, or for something to read. Tell whether there is
    /// room.
    fn room(&self) -> io::Result<(bool, bool)> {
        let time = self.remaining()?;
        let fd = self.socket.fd();
        let mut both = [Ready::new(fd, false, true), Ready::new(fd, true, false)];
        match wait_ready(&mut both, time) {
            Err(e) if e.kind() != io::ErrorKind::Interrupted => Err(e),
            _ => Ok((both[0].ready, both[1].ready)),
        }
    }
    /// Wait for something to read, or for room to write if `write` asks for that, or until the
    /// least speed has to be looked at.
    pub(crate) fn either(&self, write: bool) -> io::Result<()> {
        let time = self.patience()?;
        match wait_ready(&mut [Ready::new(self.socket.fd(), true, write)], time) {
            Err(e) if e.kind() != io::ErrorKind::Interrupted => Err(e),
            _ => Ok(()),
        }
    }
    /// Let reads take only what is there already, or wait again.
    pub(crate) fn glance(&self, on: bool) {
        self.glance.set(on);
    }
    /// Let `call` use what is above the socket, and wait for nothing in it: a read takes only what is
    /// there already, and what the socket does not take of a write stays here for `owes`.
    pub(crate) fn at_once<T>(&self, call: impl FnOnce() -> T) -> T {
        self.glance.set(true);
        held(&self.rest).keeps = true;
        let done = call();
        held(&self.rest).keeps = false;
        self.glance.set(false);
        done
    }
    /// Write what stayed here, as far as there is room, and tell whether some of it still does.
    pub(crate) fn owes(&self) -> io::Result<bool> {
        let rest = &mut held(&self.rest).bytes;
        while !rest.is_empty() {
            match self.put(rest)? {
                0 => return Ok(true),
                n => drop(rest.drain(..n)),
            }
        }
        Ok(false)
    }
    /// Write as much as there is room for.
    fn put(&self, bytes: &[u8]) -> io::Result<usize> {
        self.socket.set_nonblocking(true)?;
        let written = self.socket.write(bytes);
        self.socket.set_nonblocking(false)?;
        let written = match written {
            Err(e) if matches!(e.kind(), WouldBlock | io::ErrorKind::Interrupted) => 0,
            written => written?,
        };
        self.tally(written as u64)?;
        Ok(written)
    }
    /// See whether there is room to write, if that matters, and whether `other`
    /// has something. With `wait`, that takes until one of these is so or the
    /// server sends something.
    pub(crate) fn watch(
        &self,
        wait: bool,
        write: bool,
        other: Option<BorrowedFd>,
    ) -> io::Result<(bool, bool)> {
        let left = self.remaining()?;
        self.look(if wait { left } else { Some(Duration::ZERO) }, write, other)
    }
    /// Wait until a source has something, for as long as the transfer may take.
    pub(crate) fn attend(&self, flow: &Flow) -> io::Result<()> {
        while !flow.ready() {
            let mut source = [Ready::new(flow.fd(), true, false)];
            match wait_ready(&mut source, self.patience()?) {
                Err(e) if e.kind() != io::ErrorKind::Interrupted => return Err(e),
                _ => {}
            }
        }
        Ok(())
    }
    /// Wait like `watch`, or until the least speed has to be looked at.
    pub(crate) fn stand(&self, write: bool, other: Option<BorrowedFd>) -> io::Result<(bool, bool)> {
        self.look(self.patience()?, write, other)
    }
    fn look(
        &self,
        time: Option<Duration>,
        write: bool,
        other: Option<BorrowedFd>,
    ) -> io::Result<(bool, bool)> {
        let fd = self.socket.fd();
        let mut all = vec![Ready::new(fd, true, false), Ready::new(fd, false, write)];
        all.extend(other.map(|other| Ready::new(other, true, false)));
        match wait_ready(&mut all, time) {
            Err(e) if e.kind() != io::ErrorKind::Interrupted => return Err(e),
            Err(_) => return Ok((false, false)),
            Ok(_) => {}
        }
        let other = all.get(2).is_some_and(|other| other.ready);
        Ok((write && all[1].ready, other))
    }
    /// Set another time limit, and give the one so far.
    pub(crate) fn until(&self, deadline: Option<Instant>) -> Option<Instant> {
        std::mem::replace(&mut *held(&self.deadline.0), deadline)
    }
    /// Replace the time limit, which TLS and HTTP/2 can own by now.
    pub(crate) fn settle(&self, opts: &Options, deadline: Option<Instant>) {
        self.deadline.set(deadline);
        self.floor.set(Floor::read(opts));
        self.rival.set(None);
    }
    /// Read and write at once from now on, for HTTP/2. `waits` tells that a
    /// handshake comes first.
    fn duplex(&self, waits: bool) -> io::Result<()> {
        self.socket.set_nonblocking(true)?;
        *held(&self.duplex) = Some(Duplex {
            waits,
            queue: Vec::new(),
            stuck: false,
            writes: false,
            crowded: false,
            broken: None,
        });
        Ok(())
    }
    /// From here on, no read waits.
    pub(crate) fn share(&self) {
        if let Some(duplex) = &mut *held(&self.duplex) {
            duplex.waits = false;
        }
    }
    /// Send what waits as far as the network takes it. If another thread does
    /// so already, it takes this too. The result tells whether someone has to
    /// see to the rest, or waits for room that is there now. A failure is for
    /// the next read to report, since the server can have replied before it
    /// went away.
    pub(crate) fn push(&self) -> bool {
        let mut own = held(&self.duplex);
        let mut spare = Vec::new();
        while let Some(duplex) = own.as_mut().filter(|own| !own.writes) {
            if duplex.queue.is_empty() {
                // Keep the larger buffer for the next time.
                if spare.capacity() > duplex.queue.capacity() {
                    duplex.queue = spare;
                }
                return std::mem::take(&mut duplex.crowded);
            }
            let mut out = std::mem::replace(&mut duplex.queue, spare);
            duplex.writes = true;
            // Others can add to the queue while the system copies this.
            drop(own);
            let (mut done, mut broken) = (0, None);
            while done < out.len() {
                match self.socket.write(&out[done..]) {
                    Ok(n) if n > 0 => done += n,
                    Err(e) if e.kind() == WouldBlock => break,
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                    other => {
                        broken = other.err().map(|error| error.kind());
                        done = out.len();
                    }
                }
            }
            out.drain(..done);
            own = held(&self.duplex);
            let Some(duplex) = own.as_mut() else {
                break;
            };
            duplex.broken = duplex.broken.or(broken);
            duplex.writes = false;
            duplex.stuck = !out.is_empty();
            if duplex.stuck {
                out.append(&mut duplex.queue);
                duplex.queue = out;
                return true;
            }
            spare = out;
        }
        false
    }
    /// The end of what the server sent, or the reason of a write that failed.
    fn ended(&self) -> io::Result<usize> {
        let broken = held(&self.duplex).as_ref().and_then(|own| own.broken);
        broken.map_or(Ok(0), |kind| Err(kind.into()))
    }
    /// Whether there is no room for more now. This only looks: if it sent
    /// something, those who heard before that there is no room would not learn
    /// that there is some.
    fn crowded(&self) -> bool {
        held(&self.duplex).as_mut().is_some_and(|duplex| {
            let full = duplex.stuck || duplex.queue.len() >= PIECE;
            duplex.crowded |= full;
            full
        })
    }
    /// Let each read look at the socket, whatever the last one found there, or
    /// save the looks that find nothing again.
    pub(crate) fn doubt(&self, on: bool) {
        held(&self.arrived).doubts = on;
    }
    /// The state in which a thread has just sent all that there was, while
    /// another one found no room.
    #[cfg(test)]
    pub(crate) fn crowd(&self) {
        self.duplex(false).unwrap();
        held(&self.duplex).as_mut().unwrap().crowded = true;
    }
    /// A connection that transfers share.
    #[cfg(test)]
    pub(crate) fn shared(stream: UnixStream, limit: Option<Instant>) -> Self {
        let new = Self::new(Socket::Unix(stream), limit, Default::default());
        new.duplex(false).unwrap();
        new
    }
    /// A connection of one transfer.
    #[cfg(test)]
    pub(crate) fn lone(stream: UnixStream, limit: Option<Instant>) -> Self {
        Self::new(Socket::Unix(stream), limit, Default::default())
    }
    /// Whether something waits for the network, without another try.
    pub(crate) fn queued(&self) -> bool {
        let duplex = held(&self.duplex);
        duplex
            .as_ref()
            .is_some_and(|own| !own.writes && !own.queue.is_empty())
    }
    /// Acknowledge at once what arrives next. A server can hold something short
    /// back until what came before it is acknowledged, which takes 40 ms when
    /// nothing else goes out.
    pub(crate) fn hurry(&self) {
        if let Socket::Tcp(tcp) = &*self.socket {
            let _ = socket::set(tcp.as_fd(), Setting::QuickAck, 1);
        }
    }
    /// Wait until something arrives, or until there is room if `write` asks for
    /// that, or until `bell` rings, which the result tells, or until `source` has
    /// something.
    pub(crate) fn stir(
        &self,
        write: bool,
        bell: Option<BorrowedFd>,
        source: Option<BorrowedFd>,
        time: Option<Duration>,
    ) -> io::Result<bool> {
        self.hurry();
        let mut all = vec![Ready::new(self.socket.fd(), true, write)];
        all.extend(bell.map(|bell| Ready::new(bell, true, false)));
        all.extend(source.map(|source| Ready::new(source, true, false)));
        match wait_ready(&mut all, time) {
            Err(e) if e.kind() != io::ErrorKind::Interrupted => return Err(e),
            Err(_) => return Ok(false),
            Ok(_) => {}
        }
        // Take what is there before the others wait for it.
        if all[0].ready && !matches!(*self.socket, Socket::Udp(_)) {
            let mut arrived = held(&self.arrived);
            if arrived.at == arrived.end && arrived.fault.is_none() {
                match arrived.fill(&self.socket) {
                    // The next read finds the end again.
                    Ok(_) => {}
                    Err(e) if e.kind() == WouldBlock => {}
                    Err(e) => arrived.fault = Some(e),
                }
            }
        }
        Ok(bell.is_some() && all[1].ready)
    }
    /// Whether nothing waits on the connection between two transfers, as
    /// `quiet` finds out while the socket does not block.
    pub(crate) fn idle(&self, quiet: impl FnOnce() -> bool) -> bool {
        // The time limit of the last transfer means nothing here.
        self.deadline.set(None);
        self.floor.set(None);
        let quiet = self.socket.set_nonblocking(true).is_ok() && quiet();
        self.socket.set_nonblocking(false).is_ok() && quiet
    }
    /// Another connection for the same transfer, as FTP needs for its data.
    pub(crate) fn beside(&self, peer: SocketAddr, timeout: Option<Duration>) -> Result<Self> {
        let left = self.remaining().map_err(transport)?;
        trace::info(&format!("  Trying {peer}..."));
        let time = left.into_iter().chain(timeout).min();
        let tcp = self.origin.connect(peer, time, |_, _| ()).map_err(|e| {
            if let Some(error) = origin::unbound(&e) {
                return error;
            }
            match transport(e) {
                TIME => TIME,
                _ => (7, "Failed to connect"),
            }
        })?;
        self.origin.tell(peer, tcp.0.local_addr().ok());
        let mut new = Self::tcp(tcp.0, Ok(peer), None);
        new.deadline = self.deadline.clone();
        new.floor = self.floor.clone();
        Ok(new)
    }
}
/// macOS takes no time limit for a socket whose peer is gone. Nothing waits on
/// such a socket, and what the peer sent before is still there to read.
fn limited(set: io::Result<()>) -> io::Result<()> {
    match set {
        Err(e) if e.kind() == io::ErrorKind::InvalidInput => Ok(()),
        set => set,
    }
}
impl Read for Connection {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        let many = held(&self.duplex).as_ref().map(|own| own.waits);
        if many == Some(false) {
            // Each of the transfers looks after its own limits.
            self.push();
            let read = held(&self.arrived).read(&self.socket, b);
            return match read {
                Ok(0) if !b.is_empty() => self.ended(),
                read => read,
            };
        }
        loop {
            let left = self.remaining()?;
            if self.glance.get() && !self.socket.wait(false, Some(Duration::ZERO))? {
                return Err(WouldBlock.into());
            }
            let floor = self.floor.get();
            let next = floor.map(|floor| floor.rest());
            const LOOK: Duration = Duration::from_millis(5);
            let look = self.rival.get().map(|_| LOOK).or(HALT.look());
            let time = left.into_iter().chain(next).chain(look).min();
            let read = match many {
                Some(_) => {
                    self.push();
                    match self.socket.read(b) {
                        Err(e) if e.kind() == WouldBlock => {
                            self.socket.wait(self.queued(), time)?;
                            None
                        }
                        Ok(0) if !b.is_empty() => Some(self.ended()),
                        read => Some(read),
                    }
                }
                None => Some(match &*self.socket {
                    Socket::Tcp(tcp) => {
                        limited(tcp.set_read_timeout(time)).and_then(|()| (&*tcp).read(b))
                    }
                    Socket::Unix(unix) => {
                        limited(unix.set_read_timeout(time)).and_then(|()| (&*unix).read(b))
                    }
                    socket @ Socket::Udp(_) => socket.read(b),
                }),
            };
            let read = match read {
                Some(Err(e)) if look.is_some() && transport_late(&e) => None,
                read => read,
            };
            let Some(mut floor) = floor else {
                match read {
                    Some(read) => return read,
                    None => continue,
                }
            };
            let got = match read {
                Some(Ok(n)) => Some(n),
                Some(Err(e)) if !transport_late(&e) => return Err(e),
                _ => None,
            };
            floor.count(got.unwrap_or(0) as u64)?;
            self.floor.set(Some(floor));
            if let Some(n) = got {
                return Ok(n);
            }
        }
    }
}
impl Write for Connection {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        if let Some(duplex) = &mut *held(&self.duplex) {
            // The largest request fits, with what TLS and HTTP/2 add.
            const MOST: usize = 2 << 20;
            if duplex.queue.len() + b.len() > MOST {
                return Err(io::Error::other("the server reads nothing"));
            }
            // Several records go out at once with the next push or read.
            duplex.queue.extend(b);
            return Ok(b.len());
        }
        let owes = self.owes()?;
        let keeps = held(&self.rest).keeps;
        if keeps {
            self.remaining()?;
            let now = if owes { 0 } else { self.put(b)? };
            let rest = &mut held(&self.rest).bytes;
            // A record of what this side sends is far smaller. The rest are answers to what comes.
            const MOST: usize = 2 << 20;
            if rest.len() > MOST {
                return Err(io::Error::other("the server reads nothing"));
            }
            rest.extend(&b[now..]);
            return Ok(b.len());
        }
        // Nothing may go ahead of it, and only `at_once` leaves something.
        if owes {
            return Err(WouldBlock.into());
        }
        let left = self.remaining()?;
        let same = left.is_none() && self.free.get();
        self.free.set(left.is_none());
        let limit = |set: &dyn Fn(Option<Duration>) -> io::Result<()>| match same {
            true => Ok(()),
            false => limited(set(left)),
        };
        // The system's limit can start over each time the peer takes a little,
        // so write no more than a small piece between looks at the clock.
        let most = left.map_or(usize::MAX, |_| 16 * 1024);
        let b = &b[..b.len().min(most)];
        let written = match &*self.socket {
            Socket::Tcp(tcp) => {
                limit(&|left| tcp.set_write_timeout(left)).and_then(|()| (&*tcp).write(b))
            }
            Socket::Unix(unix) => {
                limit(&|left| unix.set_write_timeout(left)).and_then(|()| (&*unix).write(b))
            }
            socket @ Socket::Udp(_) => socket.write(b),
        }?;
        self.tally(written as u64)?;
        Ok(written)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// The error of a name without an address.
pub(crate) fn unknown(name: &[u8]) -> Error {
    let name = String::from_utf8_lossy(name);
    message(6, format!("Could not resolve host: {name}"))
}

/// Which addresses -4 and -6 leave. The last of the two counts.
fn family(opts: &Options) -> Family {
    match opts.last(&["ipv4", "ipv6"]) {
        Some("ipv4") => Family::V4,
        Some(_) => Family::V6,
        None => Family::Any,
    }
}
/// Tell which entries of --resolve count.
pub(crate) fn announce(opts: &Options) {
    for entry in opts.all("resolve").filter(|entry| !entry.starts_with(b"-")) {
        let bare = entry.strip_prefix(b"+");
        let end = if bare.is_some() {
            " (non-permanent)"
        } else {
            ""
        };
        let entry = String::from_utf8_lossy(bare.unwrap_or(entry));
        trace::info(&format!("Added {entry} to DNS cache{end}"));
        if let Some(rest) = entry.strip_prefix("*:") {
            let port = rest.split(':').next().unwrap_or_default();
            trace::info(&format!("RESOLVE *:{port} using wildcard"));
        }
    }
}
/// The line of --haproxy-protocol, which tells the server who asks. It is
/// version 1 of the PROXY protocol.
pub(crate) fn introduce(
    opts: &Options,
    (server, own): (End, End),
    wire: &mut impl Write,
) -> Result<()> {
    let client = opts.get("haproxy-clientip");
    if client.is_none() && !opts.has("haproxy-protocol") {
        return Ok(());
    }
    let ((to, port), (from, own)) = (server, own);
    let line = if own == 0 {
        b"PROXY UNKNOWN\r\n".to_vec()
    } else {
        let kind: &[u8] = if to.contains(&b':') { b"TCP6" } else { b"TCP4" };
        let from = client.unwrap_or(&from);
        let ports = format!("{own} {port}\r\n");
        [b"PROXY", kind, from, &to, ports.as_bytes()].join(&b' ')
    };
    wire.write_all(&line).map_err(sending)
}
/// Whether each --resolve is well formed, which counts for a URL that needs no name too.
pub(crate) fn check(opts: &Options) -> Result<()> {
    given(opts, b"", 0).map(|_| ())
}
/// The addresses that --resolve gives a name. The last entry for a name or for
/// the wildcard counts, and one for the name goes before the wildcard.
fn given(opts: &Options, name: &[u8], port: u16) -> Result<Vec<SocketAddr>> {
    let (mut own, mut any) = (Vec::new(), Vec::new());
    for whole in opts.all("resolve") {
        let wrong = || {
            let entry = String::from_utf8_lossy(whole);
            message(
                49,
                format!("Couldn't parse CURLOPT_RESOLVE entry '{entry}'"),
            )
        };
        let entry = whole.strip_prefix(b"+").unwrap_or(whole);
        let removes = entry.starts_with(b"-");
        let (host, rest) = match entry.strip_prefix(b"[") {
            Some(inner) => {
                let (host, rest) = split(inner, b']');
                (host, rest.strip_prefix(b":").unwrap_or(rest))
            }
            None => split(entry.strip_prefix(b"-").unwrap_or(entry), b':'),
        };
        let (number, list) = split(rest, b':');
        let known = std::str::from_utf8(number).ok().map(str::parse::<u16>);
        if !matches!(known, Some(Ok(_))) || !removes && list.is_empty() {
            if removes {
                continue;
            }
            return Err(wrong());
        }
        // A wrong address counts, whoever it is for.
        let address = |text: &[u8]| {
            let bare = text.strip_prefix(b"[").and_then(|t| t.strip_suffix(b"]"));
            let ip = bu_inet::parse_ip(bare.unwrap_or(text)).ok_or_else(wrong)?;
            Ok(SocketAddr::new(ip, port))
        };
        let list = match removes {
            true => Vec::new(),
            false => list
                .split(|b| *b == b',')
                .map(address)
                .collect::<Result<_>>()?,
        };
        let found = if host.eq_ignore_ascii_case(name) {
            &mut own
        } else if host == b"*" {
            &mut any
        } else {
            continue;
        };
        if number != port.to_string().as_bytes() {
            continue;
        }
        *found = list;
    }
    Ok(if own.is_empty() { any } else { own })
}
/// The addresses of a name as a lookup found them.
#[derive(Clone)]
pub(crate) struct Found {
    /// Which kinds the lookup was about: IPv4 and IPv6.
    kinds: (bool, bool),
    /// Those that no server gave an answer for.
    missed: (bool, bool),
    addresses: Vec<SocketAddr>,
}
impl Found {
    /// An address that needs no lookup.
    pub(crate) fn one(address: SocketAddr) -> Self {
        Self {
            kinds: (true, true),
            missed: (false, false),
            addresses: vec![address],
        }
    }
    fn covers(&self, needs: (bool, bool)) -> bool {
        // One kind is enough for a transfer that takes either.
        let missed = match needs {
            (true, true) => false,
            (four, six) => four && self.missed.0 || six && self.missed.1,
        };
        !missed && self.kinds.0 >= needs.0 && self.kinds.1 >= needs.1
    }
}
/// The addresses of a name in the order to try.
pub(crate) fn resolve(
    opts: &Options,
    shared: &Shared,
    (name, port): (&[u8], u16),
    dns: Error,
    end: Option<Instant>,
) -> Result<Vec<SocketAddr>> {
    let place = (name.to_vec(), port);
    let mut addresses = given(opts, name, port)?;
    let literal = name.contains(&b':') || bu_inet::parse_ip(name).is_some();
    let server = doh::server(opts).filter(|_| !literal && !doh::local(name));
    let needs = match family(opts) {
        Family::V4 => (true, false),
        Family::V6 => (false, true),
        _ => (true, true),
    };
    let known = shared.names().get(&place).cloned();
    let known = known
        .filter(|known| known.covers(needs))
        .map(|known| known.addresses);
    let own = !addresses.is_empty();
    if known.is_some() || own {
        let name = String::from_utf8_lossy(name);
        trace::info(&format!("Hostname {name} was found in DNS cache"));
    }
    if addresses.is_empty() {
        addresses = match known {
            Some(known) => known,
            None => {
                let (found, missed) = match server {
                    Some(server) => doh::lookup(opts, shared, server, (name, port), needs, end)?,
                    None => {
                        // No way leads to a literal address of the other kind, but it is one.
                        let kind = if literal { Family::Any } else { family(opts) };
                        let found = doh::within(name, port, kind, end).ok_or(TIME)?;
                        (found.map_err(|_| dns)?, <_>::default())
                    }
                };
                if !literal && trace::on() {
                    found_names(name, port, &found);
                }
                let addresses = found.clone();
                let known = Found {
                    kinds: needs,
                    missed,
                    addresses,
                };
                shared.names().insert(place, known);
                found
            }
        };
    }
    let ordered = match family(opts) {
        // No system put those of --resolve in an order.
        Family::Any if own || doh::local(name) => Family::First6,
        family => family,
    };
    let ordered = ordered.order(&addresses);
    if ordered.is_empty() {
        // An address of the other kind is known, but no way leads there.
        return Err(if literal {
            (7, "Could not connect to server")
        } else {
            dns
        });
    }
    Ok(ordered)
}
/// Tell which addresses a name has.
fn found_names(name: &[u8], port: u16, found: &[SocketAddr]) {
    let name = String::from_utf8_lossy(name);
    trace::info(&format!("Host {name}:{port} was resolved."));
    for (kind, four) in [("IPv6", false), ("IPv4", true)] {
        let own = found.iter().filter(|a| a.is_ipv4() == four);
        let own: Vec<_> = own.map(|a| a.ip().to_string()).collect();
        let own = if own.is_empty() {
            "(none)".into()
        } else {
            own.join(", ")
        };
        trace::info(&format!("{kind}: {own}"));
    }
}

/// Connect to a server or a proxy by the end of the time for connecting. `leads`
/// tells that this side is the first to send something.
fn open(
    opts: &Options,
    shared: &Shared,
    (name, port): (&[u8], u16),
    leads: bool,
    dns: Error,
    end: Instant,
    info: &mut Report,
) -> Result<Connection> {
    let addresses = resolve(opts, shared, (name, port), dns, Some(end))?;
    info.lookup += info.hop.elapsed();
    info.reached = true;
    dial(opts, (name, port), &addresses, leads, end, info)
}
/// Connect to the first of these addresses that answers.
fn dial(
    opts: &Options,
    (name, port): (&[u8], u16),
    addresses: &[SocketAddr],
    leads: bool,
    end: Instant,
    info: &mut Report,
) -> Result<Connection> {
    // A server that speaks first would never hear of the connection of
    // --tcp-fastopen.
    let origin = Origin::read(opts, leads)?;
    let trying = |address: &SocketAddr| trace::info(&format!("  Trying {address}..."));
    trying(&addresses[0]);
    // A head start for the first address, as RFC 8305 has it. The reference's
    // is 200 ms.
    let pause = opts.number("happy-eyeballs-timeout-ms").unwrap_or(200);
    let left = end.saturating_duration_since(Instant::now());
    let from = origin.clone();
    let lost = Arc::new(Mutex::new(Vec::new()));
    let tell = lost.clone();
    let connect = move |address, limit| {
        from.connect(address, limit, |error, own| {
            use io::ErrorKind::{HostUnreachable, NetworkUnreachable};
            let at_once = matches!(error.kind(), NetworkUnreachable | HostUnreachable);
            held(&tell).push((address, own, at_once, super::reason(error)));
        })
    };
    let pause = Duration::from_millis(pause);
    let tcp = quic::against(info.rival.as_ref(), addresses, move |addresses| {
        bu_inet::race_by(connect, addresses, pause, Some(left))
    });
    let reached = tcp.as_ref().ok().map(|(_, address)| *address);
    let late = matches!(&tcp, Err(e) if e.kind() == io::ErrorKind::TimedOut);
    // The addresses before the one that answered did not.
    for (at, address) in addresses.iter().enumerate() {
        if at > 0 {
            trying(address);
        }
        if reached == Some(*address) || late {
            break;
        }
        let (ip, port) = (address.ip(), address.port());
        let lost = held(&lost);
        let Some((_, own, at_once, why)) = lost.iter().find(|lost| lost.0 == *address) else {
            continue;
        };
        origin.tell(*address, *own);
        trace::info(&if *at_once {
            format!("Immediate connect fail for {ip}: {why}")
        } else {
            let own = own.map(|own| format!(" from {} port {}", own.ip(), own.port()));
            let own = own.unwrap_or_default();
            format!("connect to {ip} port {port}{own} failed: {why}")
        });
    }
    let (tcp, address) = tcp.map_err(|e| {
        info.refused = e.kind() == io::ErrorKind::ConnectionRefused;
        let (name, spent) = (String::from_utf8_lossy(name), info.spent());
        if let Some(error) = origin::unbound(&e) {
            trace::info(&format!(
                "Failed to connect to {name} port {port} after {spent} ms: \
                 Failed binding local connection end"
            ));
            return error;
        }
        if late || transport(e) == TIME {
            return TIME;
        }
        let text = "Could not connect to server";
        message(
            7,
            format!("Failed to connect to {name} port {port} after {spent} ms: {text}"),
        )
    })?;
    origin.tell(address, tcp.local_addr().ok());
    // Only a speedup, so a system without it is no reason to stop.
    let _ = tcp.set_nodelay(!opts.lacks("tcp-nodelay"));
    if !opts.lacks("keepalive") {
        keep(opts, &tcp);
    }
    info.connect += info.hop.elapsed();
    let mut connection = Connection::tcp(tcp, Ok(address), Some(end));
    connection.origin = origin.second();
    connection.rival.set(info.rival.clone());
    Ok(connection)
}
/// Have the system probe a connection that is silent for a minute, so that one whose
/// other side is gone ends. A system without the settings keeps its own.
fn keep(opts: &Options, tcp: &TcpStream) {
    let given = |name, usual| {
        let own = opts.number(name).filter(|n| *n > 0);
        own.map_or(usual, |n| n.min(i32::MAX as u64) as i32)
    };
    let time = given("keepalive-time", 60);
    for (setting, value) in [
        (Setting::KeepAlive, 1),
        (Setting::KeepIdle, time),
        (Setting::KeepInterval, time),
        (Setting::KeepCount, given("keepalive-cnt", 9)),
    ] {
        let _ = socket::set(tcp.as_fd(), setting, value);
    }
}
/// A Unix socket stands for whatever server the URL names.
fn local(opts: &Options, end: Instant, info: &Report) -> Option<Result<Connection>> {
    let kind = opts.last(&["unix-socket", "abstract-unix-socket"])?;
    let name = opts.get(kind)?;
    let stream = if kind == "unix-socket" {
        if name.len() > 107 {
            let text = String::from_utf8_lossy(name);
            return Some(Err(message(
                6,
                format!("Unix socket path too long: '{text}'"),
            )));
        }
        UnixStream::connect(OsStr::from_bytes(name))
    } else {
        abstracted(name)
    };
    let shown = String::from_utf8_lossy(name);
    trace::info(&format!("  Trying {shown}:0..."));
    Some(match stream {
        Ok(stream) => Ok(Connection::new(
            Socket::Unix(stream),
            Some(end),
            ((name.to_vec(), 0), (Vec::new(), 0)),
        )),
        Err(error) => {
            let why = super::reason(&error);
            trace::info(&format!("Immediate connect fail for {shown}: {why}"));
            let (host, port) = match &info.url {
                Some(url) => (String::from_utf8_lossy(&url.host), url.port),
                None => ("".into(), 0),
            };
            let spent = info.spent();
            let text = "Could not connect to server";
            Err(message(
                7,
                format!("Failed to connect to {host} port {port} after {spent} ms: {text}"),
            ))
        }
    })
}
#[cfg(target_os = "linux")]
fn abstracted(name: &[u8]) -> io::Result<UnixStream> {
    use std::os::{linux::net::SocketAddrExt, unix::net::SocketAddr};
    UnixStream::connect_addr(&SocketAddr::from_abstract_name(name)?)
}
#[cfg(not(target_os = "linux"))]
fn abstracted(_: &[u8]) -> io::Result<UnixStream> {
    Err(io::ErrorKind::Unsupported.into())
}

/// Ask a SOCKS proxy for a connection to a place.
fn ask(
    opts: &Options,
    shared: &Shared,
    proxy: &Proxy,
    (name, port): (&[u8], u16),
    end: Instant,
    stream: &mut Wire,
) -> Result<()> {
    let login = proxy.login.as_deref().map(|login| split(login, b':'));
    let literal = bu_inet::parse_ip(name).map(|ip| SocketAddr::new(ip, port));
    let named = socks::Place::Name(name, port);
    let shown = String::from_utf8_lossy(name);
    let old = matches!(proxy.way, Way::Socks4 { .. });
    if old {
        trace::info(&format!("SOCKS4 communication to {shown}:{port}"));
    }
    let to = match (proxy.way, literal) {
        (Way::Socks4 { names: true }, _) => named,
        (_, Some(address)) => socks::Place::Address(address),
        (Way::Socks5 { names: true }, None) => named,
        (_, None) => {
            let dns = unknown(name);
            let found = resolve(opts, shared, (name, port), dns, Some(end))?;
            let fits = |a: &&SocketAddr| a.is_ipv4() || !old;
            socks::Place::Address(*found.iter().find(fits).ok_or(dns)?)
        }
    };
    let (version, names) = match proxy.way {
        Way::Socks4 { names: false } => ("4", false),
        Way::Socks4 { names: true } => ("4a", true),
        Way::Socks5 { names } => ("5", names),
        Way::Http => ("", false),
    };
    match to {
        _ if old && names => {}
        socks::Place::Address(address) if old => trace::info(&format!(
            "SOCKS4 connect to IPv4 {} (locally resolved)",
            address.ip()
        )),
        socks::Place::Address(address) if !names => {
            trace::info(&format!("SOCKS5 connect to {address} (locally resolved)"));
        }
        _ => trace::info(&format!(
            "SOCKS5 connect to {shown}:{port} (remotely resolved)"
        )),
    }
    let result = if old {
        let user = login.map(|(user, _)| user).unwrap_or_default();
        socks::four(stream, to, user)
    } else {
        // With --socks5-gssapi alone, the password is for no proxy.
        let basic = opts.has("socks5-basic") || !opts.has("socks5-gssapi");
        socks::five(stream, to, login.filter(|_| basic))
    };
    result.map_err(|e| match e.kind() {
        io::ErrorKind::UnexpectedEof => (97, "connection to proxy closed"),
        io::ErrorKind::Other => {
            let refusal = e.get_ref().and_then(|e| e.downcast_ref());
            let text = match refusal {
                Some(socks::Refusal::Status(code)) if old => format!(
                    "cannot complete SOCKS4 connection to {shown}:{port}. ({code}), \
                     request rejected or failed."
                ),
                Some(socks::Refusal::Status(code)) => {
                    format!("cannot complete SOCKS5 connection to {shown}. ({code})")
                }
                Some(socks::Refusal::Login(Some([version, status]))) => {
                    format!("User was rejected by the SOCKS5 server ({version} {status}).")
                }
                Some(socks::Refusal::Login(None)) => {
                    "No authentication method was acceptable.".into()
                }
                _ => e.to_string(),
            };
            message(97, text)
        }
        _ if transport(e) == TIME => TIME,
        _ => (97, "the SOCKS proxy failed"),
    })?;
    trace::info(&format!("SOCKS{version} request granted."));
    Ok(())
}

/// What a proxy says to a request for a tunnel.
enum Answer {
    /// The tunnel.
    Open(Wire),
    /// It wants the login that waits first. The next request can use this
    /// connection, or needs a new one.
    Login(Option<Wire>),
}

/// Ask an HTTP proxy for a connection to the server. `gate` has the login that
/// waits.
#[allow(clippy::too_many_arguments)]
fn tunnel(
    opts: &Options,
    (name, port): (&[u8], u16),
    proxy: &Proxy,
    gate: Option<(&mut Door, &mut Handshake, &Url)>,
    mut stream: Wire,
    two: bool,
    headers: &mut Vec<u8>,
    info: &mut Report,
) -> Result<Answer> {
    trace::info(&format!(
        "CONNECT tunnel: HTTP/{} negotiated",
        if two { "2" } else { "1.1" }
    ));
    if !two {
        trace::info("allocate connect buffer");
    }
    let place = if name.contains(&b':') {
        let bare = split(name, b'%').0;
        [b"[", bare, format!("]:{port}").as_bytes()].concat()
    } else {
        [name, format!(":{port}").as_bytes()].concat()
    };
    let version: &[u8] = if proxy.old { b"1.0" } else { b"1.1" };
    let mut ask = [b"CONNECT ", &place[..], b" HTTP/", version, b"\r\n"].concat();
    let own = |ask: &mut Vec<u8>, name: &[u8], value: &[u8]| {
        let replaced = opts.proxy_headers.iter().any(|row| {
            let key = split(split(row, b':').0, b';').0;
            key.eq_ignore_ascii_case(name)
        });
        if replaced {
            return Ok(());
        }
        field(ask, name, value)
    };
    own(&mut ask, b"Host", &place)?;
    let mut gate = gate;
    let what = (&b"CONNECT"[..], &place[..], &b""[..]);
    let pass = match &mut gate {
        Some((door, shake, url)) => door.pass(shake, url, what)?,
        None => door::Pass::default(),
    };
    if pass.firm {
        if let Some(login) = &pass.field {
            field(&mut ask, b"Proxy-Authorization", login)?;
        }
    } else if let Some(login) = proxy.field().or(pass.field) {
        own(&mut ask, b"Proxy-Authorization", &login)?;
        let kind = String::from_utf8_lossy(split(&login, b' ').0);
        let user = proxy.login.as_deref().unwrap_or_default();
        let user = String::from_utf8_lossy(split(user, b':').0);
        trace::info(&format!("Proxy auth using {kind} with user '{user}'"));
    }
    if !agent(opts).is_empty() {
        own(&mut ask, b"User-Agent", agent(opts))?;
    }
    own(&mut ask, b"Proxy-Connection", b"Keep-Alive")?;
    for row in &opts.proxy_headers {
        let (key, value) = split(row, b':');
        if !value.trim_ascii().is_empty() {
            field(&mut ask, key, value.trim_ascii())?;
        }
    }
    ask.extend(b"\r\n");
    let shown = String::from_utf8_lossy(&place);
    if two {
        trace::info(&format!("Establish HTTP/2 proxy tunnel to {shown}"));
        return tunnel_two(&ask, gate, stream, headers, info);
    }
    trace::info(&format!("Establish HTTP proxy tunnel to {shown}"));
    stream.write_all(&ask).map_err(sending)?;
    trace::asked(&ask);
    info.asked += ask.len() as u64;
    // Read no further than the header, as the server's own bytes follow it.
    let mut head = Vec::new();
    while !over(&head) {
        let mut byte = [0];
        if head.len() == 65536 || stream.read(&mut byte).map_err(transport)? == 0 {
            return Err((56, "Proxy CONNECT aborted"));
        }
        head.push(byte[0]);
    }
    for line in head.split_inclusive(|b| *b == b'\n') {
        trace::answered(line);
    }
    info.answered += head.len() as u64;
    headers.extend(&head);
    let reply = Response::read_raw(&mut &head[..], false, &mut Vec::new()).map_err(transport)?;
    info.tunnel = reply.status;
    let status = reply.status;
    let refused = |(door, shake, url): &mut (&mut Door, &mut Handshake, &Url)| {
        let again = door.refused(shake, url, &reply, reply.lasts());
        door::complain(door.failed.take());
        again
    };
    if status == 407 && gate.as_mut().is_some_and(refused) {
        // The next request follows the body, unless that is long and a new
        // connection does as well.
        let needed = gate.is_some_and(|(door, _, url)| door.binds(url));
        let most = if needed { u64::MAX } else { SPARE };
        let lasts = reply.lasts() && reply.length().is_none_or(|n| n <= most);
        if !lasts {
            return Ok(Answer::Login(None));
        }
        if let Some(size) = reply.length() {
            trace::info(&format!("Ignore {size} bytes of response-body"));
        }
        // It reads no byte beyond the body.
        let input = BufReader::with_capacity(1, &mut stream);
        let mut rest = reply.body(input).take(most.saturating_add(1));
        let read = io::copy(&mut rest, &mut io::sink()).map_err(transport)?;
        return Ok(Answer::Login((read <= most).then_some(stream)));
    }
    if (200..300).contains(&reply.status) {
        trace::info("CONNECT phase completed");
        trace::info(&format!("CONNECT tunnel established, response {status}"));
        proven(gate, &reply)?;
        return Ok(Answer::Open(stream));
    }
    Err(shut(opts, status))
}

/// The error of a proxy that opens no tunnel.
fn shut(opts: &Options, status: u16) -> Error {
    match opts.has("fail") {
        true => message(22, format!("The requested URL returned error: {status}")),
        false => message(56, format!("CONNECT tunnel failed, response {status}")),
    }
}

/// Check who a proxy is that opened a tunnel.
fn proven(gate: Option<(&mut Door, &mut Handshake, &Url)>, reply: &Response) -> Result<()> {
    gate.map_or(Ok(()), |(door, _, url)| door.proven(url, reply))
}
/// A proxy that gave no tunnel over HTTP/2.
pub(crate) const LOST: Error = (56, "Failure when receiving data from the peer");
/// The same over HTTP/2, where the tunnel is one stream.
fn tunnel_two(
    ask: &[u8],
    gate: Option<(&mut Door, &mut Handshake, &Url)>,
    stream: Wire,
    headers: &mut Vec<u8>,
    info: &mut Report,
) -> Result<Answer> {
    let lost = |e: io::Error| if transport(e) == TIME { TIME } else { LOST };
    let mut head = Vec::new();
    info.asked += ask.len() as u64;
    let (tunnel, reply) = h2::Tunnel::open(stream, ask, &mut head).map_err(lost)?;
    info.answered += head.len() as u64;
    headers.extend(&head);
    info.tunnel = reply.status;
    if (200..300).contains(&reply.status) {
        let status = reply.status;
        trace::info(&format!("CONNECT tunnel established, response {status}"));
        trace::info("CONNECT phase completed");
        proven(gate, &reply)?;
        return Ok(Answer::Open(Box::new(tunnel)));
    }
    let gate = gate.filter(|_| reply.status == 407);
    let refused = |(door, shake, url): (&mut Door, &mut Handshake, &Url)| {
        let again = door.refused(shake, url, &reply, reply.lasts());
        door::complain(door.failed.take());
        again
    };
    if gate.is_some_and(refused) {
        return Ok(Answer::Login(None));
    }
    Err(LOST)
}

/// Where a connection leads through the proxies on its way.
pub(crate) struct Reached {
    /// What carries the bytes, with the TLS and the tunnels of the proxies.
    pub(crate) wire: Wire,
    pub(crate) connection: Connection,
    /// The name of what it is connected to.
    pub(crate) name: Vec<u8>,
    /// The proxy that reads the requests speaks HTTP/2.
    two: bool,
    /// NTLM logged the connection in at the proxy that made the tunnel.
    pub(crate) bound: bool,
}

impl Reached {
    /// A connection to the server itself.
    fn straight(connection: Connection, name: Vec<u8>) -> Self {
        Self {
            wire: Box::new(connection.clone()),
            connection,
            name,
            two: false,
            bound: false,
        }
    }
}

/// How long a connection can take, until the server is ready for the transfer.
pub(crate) fn patience(opts: &Options) -> Result<Duration> {
    Ok(duration(opts.get("connect-timeout"))?.unwrap_or(Duration::from_secs(300)))
}
/// When the time to connect is up.
fn limit(opts: &Options, deadline: Option<Instant>) -> Result<Instant> {
    let end = Instant::now().checked_add(patience(opts)?).ok_or(BAD)?;
    Ok(deadline.map_or(end, |total| total.min(end)))
}

/// Which server a connection is for.
struct Target {
    host: Vec<u8>,
    port: u16,
    /// The name for messages, and the one for the error of a lookup.
    typed: Vec<u8>,
    wanted: Vec<u8>,
}
impl Target {
    fn new(opts: &Options, url: &Url, path: &Path, info: &Report) -> Result<Self> {
        let (host, port) = match &path.instead {
            Some(instead) => instead.clone(),
            None => route::direct(opts, url)?,
        };
        if (&host, port) != (&url.host, url.port) && path.instead.is_none() {
            let name = String::from_utf8_lossy(&host);
            if host != url.host {
                trace::info(&format!("Connecting to hostname: {name}"));
            }
            if port != url.port {
                trace::info(&format!("Connecting to port: {port}"));
            }
        }
        // The name as the user wrote it, for messages.
        let typed = crate::address::Parts::read(Some(opts), &info.effective).host;
        let (host, typed, wanted) = if typed.eq_ignore_ascii_case(&host) {
            (typed.clone(), typed.clone(), typed)
        } else if bu_http::idn::ascii(&typed).as_ref() == Some(&host) {
            (host, typed.clone(), typed)
        } else if path.instead.is_none() {
            (host.clone(), host, typed)
        } else {
            (host.clone(), host.clone(), host)
        };
        Ok(Self {
            host,
            port,
            typed,
            wanted,
        })
    }
}

/// Connect to a server, and give its name too. The headers of a proxy that
/// opens a tunnel go to `headers`. The report counts a connection that opened,
/// even if what comes next fails. The time limit for connecting stays until
/// `settle`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn reach(
    opts: &Options,
    shared: &Shared,
    url: &Url,
    path: &Path,
    speech: Speech,
    deadline: Option<Instant>,
    headers: &mut Vec<u8>,
    info: &mut Report,
) -> Result<Reached> {
    let end = limit(opts, deadline)?;
    if let Some(connection) = local(opts, end, info) {
        info.reached = true;
        info.connects += usize::from(connection.is_ok());
        return connection.map(|own| Reached::straight(own, url.host.clone()));
    }
    let target = Target::new(opts, url, path, info)?;
    let server = (&target.host[..], target.port);
    let Some(first) = path.proxies.first() else {
        let waits = ["ftp", "imap", "pop3", "smtp", "telnet"];
        let leads = !info.scheme.is_some_and(|name| waits.contains(&name));
        let dns = unknown(&target.wanted);
        let stream = open(opts, shared, server, leads, dns, end, info)?;
        info.connects += 1;
        return Ok(Reached::straight(stream, target.typed));
    };
    let name = String::from_utf8_lossy(&first.host);
    let dns = message(5, format!("Could not resolve proxy: {name}"));
    let mut gate = path
        .proxies
        .last()
        .and_then(|proxy| Some(proxy.door(opts)?.until(Some(end))));
    // It stays for the next connection, so a proxy that closes each one does
    // not get another for ever.
    let mut shake = Handshake::default();
    'fresh: loop {
        let connection = open(
            opts,
            shared,
            (&first.host, first.port),
            true,
            dns,
            end,
            info,
        )?;
        info.connects += 1;
        let mut wire: Wire = Box::new(connection.clone());
        let mut two = false;
        for (at, proxy) in path.proxies.iter().enumerate() {
            let next = path.proxies.get(at + 1);
            let next = next.map_or(server, |next| (&next.host[..], next.port));
            if proxy.way != Way::Http {
                ask(opts, shared, proxy, next, end, &mut wire)?;
                continue;
            }
            if proxy.secure {
                // NTLM logs in a whole connection of HTTP/1.1.
                let old = gate.as_ref().is_some_and(|gate| gate.binds(url))
                    || speech == Speech::Old && path.reader().is_some();
                let protocols: &[&[u8]] = if opts.has("proxy-http2") && !old {
                    &[b"h2", b"http/1.1"]
                } else if url.scheme == Scheme::Http {
                    &[]
                } else {
                    &[b"http/1.1"]
                };
                let peer = tls::Peer {
                    side: tls::Side::Proxy,
                    inner: false,
                    own: true,
                    server: (&proxy.host, proxy.port),
                    protocols,
                    sessions: &shared.sessions,
                    only: None,
                };
                let tls = tls::secure(opts, &peer, wire, info)?;
                two = tls.protocol() == Some(b"h2");
                let binding = tls::binding(tls.certificates());
                shake.bind(binding.clone());
                connection.bindings.set((Vec::new(), binding));
                wire = Box::new(tls);
            }
            if path.tunneled {
                loop {
                    let gate = gate.as_mut().map(|gate| (gate, &mut shake, url));
                    match tunnel(opts, next, proxy, gate, wire, two, headers, info)? {
                        Answer::Open(stream) => {
                            wire = stream;
                            two = false;
                            break;
                        }
                        Answer::Login(Some(stream)) => wire = stream,
                        Answer::Login(None) => continue 'fresh,
                    }
                }
            }
        }
        return Ok(Reached {
            wire,
            connection,
            name: first.host.clone(),
            two,
            bound: path.tunneled && gate.is_some_and(|gate| gate.binds(url)),
        });
    }
}

/// The options about the version of HTTP, of which the last one counts.
pub(crate) const VERSIONS: [&str; 6] = [
    "http1.0",
    "http1.1",
    "http2",
    "http2-prior-knowledge",
    "http3",
    "http3-only",
];
/// Which HTTP a request speaks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Speech {
    /// HTTP/2 where TLS agrees on it.
    Auto,
    One,
    /// HTTP/1.1, and with a proxy that reads the request too, as a login or the
    /// server needs it.
    Old,
    /// HTTP/2 without TLS too, if the server takes an Upgrade.
    Two,
    /// HTTP/2 from the first byte.
    OnlyTwo,
    /// HTTP/3, or else the best that TLS agrees on.
    Three,
    OnlyThree,
    /// HTTP/1.1, which TLS does not hear about.
    Bare,
}
impl Speech {
    pub(crate) fn read(opts: &Options) -> Self {
        match opts.last(&VERSIONS) {
            None => Self::Auto,
            Some("http1.0" | "http1.1") => Self::One,
            Some("http2") => Self::Two,
            Some("http3") => Self::Three,
            Some("http3-only") => Self::OnlyThree,
            Some(_) => Self::OnlyTwo,
        }
    }
    /// What to offer in TLS (RFC 7301).
    fn protocols(self, opts: &Options) -> &'static [&'static [u8]] {
        match self {
            _ if opts.lacks("alpn") => &[],
            Self::Bare => &[],
            Self::One | Self::Old => &[b"http/1.1"],
            Self::OnlyTwo => &[b"h2"],
            Self::Auto | Self::Two | Self::Three | Self::OnlyThree => &[b"h2", b"http/1.1"],
        }
    }
}

pub(crate) trait Stream: Read + Write {
    /// Whether nothing waits on the socket, which does not block now, that the
    /// next request would take for its reply.
    fn quiet(&mut self) -> bool;
    /// Whether some of what was written still waits for the network. That can
    /// be so only for HTTP/2, whose writes do not wait.
    fn waits(&mut self) -> bool;
    /// Whether a tunnel has something to read that is no longer on the socket.
    fn holds(&mut self) -> bool {
        false
    }
    /// Write a part, inside of `at_once`. What TLS or a tunnel makes of it can wait there.
    fn dash(&mut self, bytes: &[u8]) -> io::Result<usize> {
        const PIECE: usize = 16 << 10;
        self.write(&bytes[..bytes.len().min(PIECE)])
    }
}
impl Stream for Connection {
    fn dash(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.remaining()?;
        match self.put(bytes)? {
            0 if !bytes.is_empty() => Err(WouldBlock.into()),
            written => Ok(written),
        }
    }
    fn quiet(&mut self) -> bool {
        self.read(&mut [0]).is_err_and(|e| e.kind() == WouldBlock)
    }
    fn waits(&mut self) -> bool {
        self.crowded()
    }
}
impl Stream for h2::Tunnel<Wire> {
    fn quiet(&mut self) -> bool {
        self.read(&mut [0]).is_err_and(|e| e.kind() == WouldBlock)
    }
    fn waits(&mut self) -> bool {
        h2::Tunnel::waits(self) || self.below().waits()
    }
    fn holds(&mut self) -> bool {
        h2::Tunnel::holds(self)
    }
}
pub(crate) type Wire = Box<dyn Stream + Send>;
/// A wire that has several users, one at a time: FTP can end TLS and go on
/// below it.
#[derive(Clone)]
pub(crate) struct Cable(Arc<Mutex<Wire>>);
impl Cable {
    pub(crate) fn new(wire: Wire) -> Self {
        Self(Arc::new(Mutex::new(wire)))
    }
}
impl Read for Cable {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        held(&self.0).read(buf)
    }
}
impl Write for Cable {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        held(&self.0).write(bytes)
    }
    fn flush(&mut self) -> io::Result<()> {
        held(&self.0).flush()
    }
}
impl Stream for Cable {
    fn dash(&mut self, bytes: &[u8]) -> io::Result<usize> {
        held(&self.0).dash(bytes)
    }
    fn quiet(&mut self) -> bool {
        held(&self.0).quiet()
    }
    fn waits(&mut self) -> bool {
        held(&self.0).waits()
    }
}
/// Send a request as a stream, and wait for its reply to begin. `idle` tells
/// that the connection had earlier transfers and has none now.
fn carry(
    streams: &mut Handle,
    request: &[u8],
    load: Option<Load>,
    ahead: Option<&Ahead>,
    (secure, idle): (bool, bool),
    (rate, deadline): (Option<u64>, Option<Instant>),
    info: &mut Report,
) -> std::result::Result<(), (Again, Error)> {
    let body = load.map(|load| load.bytes);
    let name = streams.protocol();
    let shown = String::from_utf8_lossy(request).replacen("HTTP/1.1", name, 1);
    info.asked += shown.len() as u64;
    if let Some(ahead) = ahead {
        ahead.say(shown.clone().into_bytes());
        // No one knows when more of a flow comes.
        if body.is_none_or(|body| body.flow().is_some()) {
            ahead.go();
        }
    }
    let url = &info.effective;
    let tell = |id| {
        if trace::on() {
            stream(request, secure, url, name, id);
        }
    };
    let asked = streams.ask(request, secure, body.is_some(), tell);
    asked.map_err(|error| unanswered(error, false))?;
    if ahead.is_none() {
        trace::asked(shown.as_bytes());
    }
    let mut sends = Ok(());
    if let Some(body) = body {
        let mut pace = Pace::new(rate, deadline);
        if let Some(ahead) = ahead {
            ahead.limit(&mut pace);
        }
        let whole = streams.send(body.clone(), pace);
        match ahead.filter(|ahead| ahead.waits()) {
            // The next read lets it go.
            Some(ahead) => {
                ahead.add(body);
                ahead.go();
            }
            None if ahead.is_some_and(Ahead::failed) => {}
            None if body.is_empty() => trace::info("Request completely sent off"),
            // Its bytes have been told.
            None if body.flow().is_some() => {}
            None if matches!(whole, Ok(true)) => ahead::loaded(body),
            None => {}
        }
        sends = whole.map(drop);
        info.uploaded += streams.fed();
    } else {
        trace::info("Request completely sent off");
    }
    info.sent += info.hop.elapsed();
    let begun = sends.and_then(|()| streams.fill_buf().map(drop));
    let begun = begun.map_err(|error| unanswered(error, idle && !streams.begun()));
    begun.map_err(|(again, error)| match error == RESET && body.is_some() {
        // The status of the original for a request with a body.
        true => (again, (55, error.1)),
        false => (again, error),
    })?;
    info.first += info.hop.elapsed();
    Ok(())
}

/// How the requests of a transfer go out.
enum Talk {
    /// HTTP/1.1, with the bytes read ahead of their use.
    One(BufReader<Wire>),
    /// A place on a connection of HTTP/2 or HTTP/3.
    Many(Box<Handle>),
}
/// The protocol of a new connection.
enum Spoken {
    One(BufReader<Wire>),
    Many(Core),
}
/// A connection that is ready for a request.
struct Begun {
    spoken: Spoken,
    connection: Connection,
    name: Vec<u8>,
    bound: bool,
    ahead: Option<Arc<Ahead>>,
}
impl Begun {
    /// Begin HTTP on a connection over TCP or a Unix socket.
    fn new(
        opts: &Options,
        shared: &Shared,
        url: &Url,
        place: &Place,
        speech: Speech,
        reached: Reached,
        info: &mut Report,
    ) -> Result<Self> {
        let Reached {
            mut wire,
            connection,
            name,
            two: proxied,
            bound,
        } = reached;
        introduce(opts, connection.ends(), &mut wire)?;
        let mut ahead = None;
        let bind = |certificates: &[Vec<u8>]| {
            let (_, proxy) = connection.bindings.get();
            connection.bindings.set((tls::binding(certificates), proxy));
        };
        let (wire, two): (Wire, bool) = if url.scheme == Scheme::Https {
            let peer = tls::Peer {
                side: tls::Side::Server,
                inner: place.path.proxies.iter().any(|proxy| proxy.secure),
                own: place.own,
                server: (&url.host, url.port),
                protocols: speech.protocols(opts),
                sessions: &shared.sessions,
                only: None,
            };
            let session = tls::recall(opts, &peer);
            let fits = |session: &Box<_>| {
                place.path.proxies.is_empty() && ahead::fits(opts, &peer, session)
            };
            match session {
                Some(session) if fits(&session) => {
                    let two = session.protocol() == Some(b"h2");
                    bind(session.certificates());
                    let (wire, waits) = ahead::wait(opts, &peer, session, wire)?;
                    ahead = Some(waits);
                    (wire, two)
                }
                session => {
                    let tls = tls::resume(opts, &peer, session, wire, info)?;
                    info.secure += info.hop.elapsed();
                    bind(tls.certificates());
                    let two = tls.protocol() == Some(b"h2");
                    (Box::new(tls), two)
                }
            }
        } else {
            let two = speech == Speech::OnlyTwo && place.path.reader().is_none();
            (wire, two || proxied)
        };
        let spoken = if two {
            connection.duplex(ahead.is_some()).map_err(transport)?;
            Spoken::Many(Core::Two(Box::new(h2::Mux::new(wire))))
        } else {
            Spoken::One(BufReader::with_capacity(BUFFER, wire))
        };
        Ok(Self {
            spoken,
            connection,
            name,
            bound,
            ahead,
        })
    }
    /// Connect over QUIC, and over TCP too unless only HTTP/3 will do.
    fn race(
        opts: &Options,
        shared: &Shared,
        url: &Url,
        place: &Place,
        speech: Speech,
        deadline: Option<Instant>,
        info: &mut Report,
    ) -> Result<Self> {
        let end = limit(opts, deadline)?;
        let target = Target::new(opts, url, &place.path, info)?;
        let server = (&target.host[..], target.port);
        let dns = unknown(&target.wanted);
        let addresses = resolve(opts, shared, server, dns, Some(end))?;
        info.lookup += info.hop.elapsed();
        info.reached = true;
        let goal = quic::Goal {
            opts,
            peer: tls::Peer {
                side: tls::Side::Server,
                inner: false,
                own: place.own,
                server: (&url.host, url.port),
                protocols: &[bu_http3::NAME],
                sessions: &shared.sessions,
                only: None,
            },
            name: &target.typed,
            port: target.port,
            addresses: &addresses,
            end,
        };
        let only = speech == Speech::OnlyThree;
        let won = quic::race(&goal, only, info, |info| {
            let connection = dial(opts, server, &addresses, true, end, info)?;
            info.connects += 1;
            let reached = Reached::straight(connection, target.typed.clone());
            Self::new(opts, shared, url, place, speech, reached, info)
        })?;
        Ok(match won {
            quic::Won::Tcp(begun) => begun,
            quic::Won::Quic(won) => {
                let (three, connection) = *won;
                let binding = tls::binding(&info.certificates);
                connection.bindings.set((binding, Vec::new()));
                Self {
                    spoken: Spoken::Many(Core::Three(Box::new(three))),
                    connection,
                    name: target.typed,
                    bound: false,
                    ahead: None,
                }
            }
        })
    }
}

/// What a connection leads to. A request can use any connection for the same
/// place, as the options that shape one are the same for all of them.
#[derive(Clone, PartialEq)]
pub(crate) struct Place {
    pub(crate) path: Path,
    /// The server and its host and port, unless a proxy reads the requests
    /// and so takes those for any server.
    server: Option<(Vec<u8>, u16, Vec<u8>, bool)>,
    /// Whether the server is the one of the user, and not one that a redirect
    /// names, where --cert or --tlsuser makes that a difference.
    own: bool,
    /// The options that shape a connection, as the ones after --next can
    /// differ.
    shape: Vec<crate::options::Given>,
}
/// The options that shape a connection.
const SHAPE: &[&str] = &[
    "abstract-unix-socket",
    "alpn",
    "cacert",
    "capath",
    "cert",
    "cert-status",
    "cert-type",
    "ciphers",
    "crlfile",
    "curves",
    "http1.0",
    "http1.1",
    "http2",
    "http2-prior-knowledge",
    "http3",
    "http3-only",
    "insecure",
    "interface",
    "ipv4",
    "ipv6",
    "key",
    "key-type",
    "local-port",
    "pass",
    "pinnedpubkey",
    "proxy-cacert",
    "proxy-capath",
    "proxy-cert",
    "proxy-cert-type",
    "proxy-ciphers",
    "proxy-crlfile",
    "proxy-header",
    "proxy-http2",
    "proxy-insecure",
    "proxy-key",
    "proxy-key-type",
    "proxy-pass",
    "proxy-pinnedpubkey",
    "proxy-tls13-ciphers",
    "proxy-tlspassword",
    "proxy-tlsuser",
    "proxy-tlsv1",
    "resolve",
    "sigalgs",
    "socks5-basic",
    "tcp-nodelay",
    "tls-max",
    "tls13-ciphers",
    "tlspassword",
    "tlsuser",
    "tlsv1",
    "tlsv1.0",
    "tlsv1.1",
    "tlsv1.2",
    "tlsv1.3",
    "unix-socket",
];
/// Those that matter to a connection without TLS and without HTTP, beside those
/// about a proxy, which can have TLS of its own.
const BARE: &[&str] = &[
    "abstract-unix-socket",
    "interface",
    "ipv4",
    "ipv6",
    "local-port",
    "resolve",
    "socks5-basic",
    "tcp-nodelay",
    "unix-socket",
];
impl Place {
    #[cfg(test)]
    pub(crate) fn plain() -> Self {
        let path = Path {
            proxies: Vec::new(),
            tunneled: false,
            instead: None,
        };
        Self {
            path,
            server: None,
            own: true,
            shape: Vec::new(),
        }
    }
    /// Whether two places are the same for a connection without TLS.
    pub(crate) fn bare_eq(&self, other: &Self) -> bool {
        let shape = |place: &Self| -> Vec<crate::options::Given> {
            let all = place.shape.iter().copied();
            let counts = |name: &str| name.starts_with("proxy-") || BARE.contains(&name);
            all.filter(|given| counts(given.name)).collect()
        };
        self.path == other.path
            && self.server == other.server
            && self.own == other.own
            && shape(self) == shape(other)
    }
    pub(crate) fn new(opts: &Options, url: &Url, path: Path, own: bool) -> Result<Self> {
        let server = match path.reader() {
            Some(_) => None,
            None => {
                let (host, port) = route::direct(opts, url)?;
                Some((host, port, url.host.clone(), url.scheme == Scheme::Https))
            }
        };
        // The last one of these replaces the others. With TLS, --http2 asks for
        // what is so anyway.
        let secure = url.scheme == Scheme::Https;
        let version = opts.last(&VERSIONS);
        let version = version.filter(|name| !(secure && *name == "http2"));
        let counts = |given: &crate::options::Given| {
            !VERSIONS.contains(&given.name) || Some(given.name) == version
        };
        let shape = opts.uses(SHAPE).filter(counts).collect();
        Ok(Self {
            path,
            server,
            own: own || opts.get("cert").is_none() && opts.get("tlsuser").is_none(),
            shape,
        })
    }
    /// Lead to this host and port, which stand for those of the URL.
    pub(crate) fn turn(&mut self, (host, port): (Vec<u8>, u16)) {
        if let Some(server) = &mut self.server {
            (server.0, server.1) = (host.clone(), port);
        }
        self.path.instead = Some((host, port));
    }
}

/// Whether a request that failed can go out again over another connection.
pub(crate) enum Again {
    /// The server says that it did not take the request.
    Refused,
    /// The request did not go out, as the connection ends.
    Moved,
    /// The server said nothing before the connection ended. One that was in
    /// use before can end at any time between two requests.
    Silent,
    No,
}

/// A connection that can carry one request after another.
pub(crate) struct Line {
    pub(crate) place: Place,
    talk: Talk,
    connection: Connection,
    secure: bool,
    /// The number of the connection, and the name of its server.
    pub(crate) id: u64,
    pub(crate) name: Vec<u8>,
    /// The connection had earlier transfers, and has no other one now.
    idle: bool,
    trunks: Arc<Trunks>,
    /// How many of the bytes that wait to be read the trace has seen. None
    /// leaves them out, as those of a header.
    told: Option<usize>,
    /// A reply came before the whole request was out, so no other can follow.
    stopped: bool,
    /// What is left of a body whose reply is there already, over HTTP/1.1.
    rest: Option<Outgo>,
    /// How many bytes of it went out, and no one heard of.
    news: u64,
    /// Why no more of it did, though the server never said that it leaves.
    fault: Option<io::Error>,
    /// NTLM logged it in at the proxy that made the tunnel.
    bound: bool,
    /// How far a login is that belongs to the connection, at the server and at
    /// the proxy that gets the requests, and whose login the server's is.
    pub(crate) login: Handshake,
    pub(crate) entry: Handshake,
    pub(crate) owner: Option<door::Owner>,
    /// The handshake waits for the first request.
    ahead: Option<Arc<Ahead>>,
    /// A reply with the status 101 is one for the caller.
    pub(crate) switches: bool,
}

/// The body of a request, and how it goes out.
#[derive(Clone, Copy)]
pub(crate) struct Load<'a> {
    pub(crate) bytes: &'a Body,
    pub(crate) chunked: bool,
    /// How long the server has to agree to it first, if it is asked.
    pub(crate) patience: Option<Duration>,
}
/// The most bytes to send or to read in one step.
const PIECE: usize = 1 << 16;
const BUFFER: usize = 100 << 10;

/// The most bytes to read of a body that no one wants, for the sake of the
/// connection.
const SPARE: u64 = 1 << 20;

impl Line {
    /// Connect to the server of a URL. The headers of a proxy that opens a
    /// tunnel go to `headers`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn open(
        opts: &Options,
        shared: &Shared,
        url: &Url,
        place: Place,
        speech: Speech,
        deadline: Option<Instant>,
        headers: &mut Vec<u8>,
        info: &mut Report,
    ) -> Result<Self> {
        let id = shared.connection();
        trace::connection(id);
        info.connection = Some(id);
        let secure = url.scheme == Scheme::Https;
        let begun = match quic::fits(opts, url, &place, speech)? {
            quic::Fit::Try => Begun::race(opts, shared, url, &place, speech, deadline, info)?,
            quic::Fit::No(why) => {
                let path = &place.path;
                let reached = reach(opts, shared, url, path, speech, deadline, headers, info);
                let begun = reached
                    .and_then(|own| Begun::new(opts, shared, url, &place, speech, own, info));
                // As in the reference, the first thing that went wrong counts.
                begun.map_err(|(code, text)| {
                    if why.is_some() {
                        trace::info(text);
                        info.heard = true;
                    }
                    (code, why.unwrap_or(text))
                })?
            }
        };
        let Begun {
            spoken,
            connection,
            name,
            bound,
            ahead,
        } = begun;
        let bindings = connection.bindings.get();
        let shown = String::from_utf8_lossy(&name);
        let (address, port) = &connection.remote;
        let address = String::from_utf8_lossy(address);
        trace::info(&format!("Connected to {shown} ({address}) port {port}"));
        // Without TLS, the user already knows.
        let told = secure || place.path.reader().is_some();
        trace::info(match &spoken {
            Spoken::Many(Core::Three(_)) => "using HTTP/3",
            Spoken::Many(_) if told => "using HTTP/2",
            _ => "using HTTP/1.x",
        });
        let talk = match spoken {
            Spoken::One(input) => Talk::One(input),
            Spoken::Many(core) => {
                let known = (id, &name[..]);
                let ahead = ahead.clone();
                let trunks = &shared.trunks;
                let handle = trunks.add(&place, known, core, &connection, ahead, bound);
                Talk::Many(Box::new(handle))
            }
        };
        Ok(Self {
            place,
            talk,
            connection,
            secure,
            id,
            name,
            idle: false,
            trunks: shared.trunks.clone(),
            told: None,
            stopped: false,
            rest: None,
            news: 0,
            fault: None,
            bound,
            login: Handshake::over(bindings.0),
            entry: Handshake::over(bindings.1),
            owner: None,
            ahead,
            switches: false,
        })
    }
    /// A place on a connection of HTTP/2 or HTTP/3 that is there already, or
    /// else the task to make one, on which others wait.
    pub(crate) fn join(
        opts: &Options,
        shared: &Shared,
        (url, place, speech): (&Url, &Place, Speech),
        ntlm: bool,
        deadline: Option<Instant>,
        info: &mut Report,
    ) -> Result<(Option<Self>, Option<Maker>)> {
        let secure = url.scheme == Scheme::Https;
        if matches!(speech, Speech::Old | Speech::Bare) {
            return Ok((None, None));
        }
        let trunks = &shared.trunks;
        let two = |speech: Speech| speech.protocols(opts).contains(&&b"h2"[..]);
        let reader = place.path.reader();
        let can = match reader {
            Some(proxy) => proxy.secure && opts.has("proxy-http2"),
            None if secure => two(speech) || speech == Speech::OnlyThree,
            None => speech == Speech::OnlyTwo,
        };
        let shares = can && trunks.shares();
        let end = limit(opts, deadline)?;
        let patience = || {
            let left = end.checked_duration_since(Instant::now());
            left.filter(|left| !left.is_zero()).ok_or(TIME)
        };
        let found = trunks.find(place, info.since, ntlm, shares, patience);
        let found = found.inspect_err(|_| (info.reached, info.waited) = (true, true));
        let mux::Line {
            handle,
            id,
            name,
            idle,
        } = match found? {
            mux::Found::Line(line) => *line,
            mux::Found::Make(maker) => return Ok((None, maker)),
        };
        let bindings = handle.view().bindings.get();
        let line = Self {
            place: place.clone(),
            connection: handle.view().clone(),
            talk: Talk::Many(Box::new(handle)),
            secure,
            id,
            name,
            idle,
            trunks: trunks.clone(),
            told: None,
            stopped: false,
            rest: None,
            news: 0,
            fault: None,
            bound: false,
            login: Handshake::over(bindings.0),
            entry: Handshake::over(bindings.1),
            owner: None,
            ahead: None,
            switches: false,
        };
        Ok((Some(line), None))
    }
    /// The two ends of the connection, the server's first.
    pub(crate) fn ends(&self) -> (End, End) {
        self.connection.ends()
    }
    /// Keep the connection for the next request, or end it. One that others use
    /// goes on, and the last of them tells what becomes of it.
    pub(crate) fn leave(mut self, lasts: bool, pool: &mut Pool) {
        let (id, name) = (self.id, String::from_utf8_lossy(&self.name).into_owned());
        let lasts = match &mut self.talk {
            Talk::One(_) if lasts && !self.stopped => {
                pool.keep(self);
                true
            }
            Talk::One(input) => {
                // The end of TLS would wait behind a body that a tunnel has no room for.
                if input.get_mut().waits() {
                    self.connection.until(Some(Instant::now()));
                }
                false
            }
            Talk::Many(handle) => {
                if !lasts {
                    handle.retire();
                }
                let trunks = self.trunks.clone();
                drop(self);
                match trunks.state(id) {
                    Some((_, true)) => return,
                    left => left.is_some(),
                }
            }
        };
        if lasts {
            trace::info(&format!("Connection #{id} to host {name} left intact"));
        } else {
            trace::info(&format!("shutting down connection #{id}"));
        }
    }
    /// Whether another transfer had this connection of HTTP/3 before, though this
    /// one may have made it.
    pub(crate) fn later(&self) -> bool {
        matches!(&self.talk, Talk::Many(streams) if streams.three() && streams.later())
    }
    /// Take no more transfers on a connection of HTTP/2 or HTTP/3.
    pub(crate) fn retire(&self) {
        if let Talk::Many(streams) = &self.talk {
            streams.retire();
        }
    }
    /// Whether a connection of HTTP/1.1 can take another request, as far as
    /// this side can tell.
    pub(crate) fn fit(&mut self) -> bool {
        let Talk::One(input) = &mut self.talk else {
            return false;
        };
        // Bytes that no one read belong to the last reply, not to the next one.
        self.connection.idle(|| input.get_mut().quiet())
    }
    pub(crate) fn settle(&self, opts: &Options, deadline: Option<Instant>) {
        self.connection.settle(opts, deadline);
    }
    /// Whether requests go out as HTTP/1.1.
    pub(crate) fn old(&self) -> bool {
        matches!(self.talk, Talk::One(_))
    }
    /// Whether a body stays without its end, so that no other request can follow it.
    pub(crate) fn stopped(&self) -> bool {
        self.stopped
    }
    /// Send a request and read the header of its reply. `shape` tells that the
    /// reply has no body, and that it can lack a header too.
    pub(crate) fn exchange(
        &mut self,
        request: &[u8],
        load: Option<Load>,
        shape: (bool, bool),
        limits: (Option<u64>, Option<Instant>),
        headers: &mut Vec<u8>,
        info: &mut Report,
    ) -> std::result::Result<Response, (Again, Error)> {
        let ahead = self.ahead.take();
        let own = ahead.as_deref();
        let reply = self.trade(request, load, own, shape, limits, headers, info);
        if let Some(ahead) = ahead {
            ahead.report(info).map_err(|error| (Again::No, error))?;
        }
        reply
    }
    #[allow(clippy::too_many_arguments)]
    fn trade(
        &mut self,
        request: &[u8],
        load: Option<Load>,
        ahead: Option<&Ahead>,
        (head, ancient): (bool, bool),
        (rate, deadline): (Option<u64>, Option<Instant>),
        headers: &mut Vec<u8>,
        info: &mut Report,
    ) -> std::result::Result<Response, (Again, Error)> {
        const STATUS: Error = (8, "Invalid status line");
        let silent = |error| (Again::Silent, error);
        let sent = |e: io::Error| silent(sending(e));
        let no = |e: io::Error| (Again::No, failure(e));
        self.told = None;
        (info.told, info.stopped) = (0, None);
        // As in the reference, what went out is that of the last request.
        info.uploaded = 0;
        info.ready += info.hop.elapsed();
        let first = headers.len();
        let own = (self.secure, self.idle);
        match &mut self.talk {
            Talk::One(input) => {
                let stream = input.get_mut();
                stream.write_all(request).map_err(sent)?;
                // The start of a body goes with the request.
                let full = |load: &Load| !load.bytes.is_empty() || load.chunked;
                let along = load.filter(|load| load.patience.is_none() && full(load));
                let mut lead = Some((ahead, request));
                info.asked += request.len() as u64;
                if ahead.is_none() || along.is_none() {
                    show(stream, &mut lead).map_err(sent)?;
                    self.connection.asked();
                }
                (self.rest, self.news, self.fault) = (None, 0, None);
                let mut agreed = true;
                // The start of the reply, as far as it came with an answer to
                // the question whether to send the body.
                let mut early = Vec::new();
                if let Some(time) = load.and_then(|load| load.patience) {
                    let own = &self.connection.deadline;
                    let end = own.get();
                    let soon = Instant::now().checked_add(time);
                    own.set(soon.into_iter().chain(end).min());
                    let answer = consent(input, &mut early);
                    own.set(end);
                    // The replies that are whole are over, whatever comes next.
                    let rest = early.split_off(behind(&early));
                    if !early.is_empty() {
                        for line in early.split_inclusive(|b| *b == b'\n') {
                            trace::answered(line);
                        }
                        headers.append(&mut early);
                        info.told = headers.len();
                    }
                    early = rest;
                    match answer {
                        Ok(Consent::Given) => {}
                        Ok(Consent::Refused) => agreed = false,
                        Ok(Consent::Endless) => {
                            let text = "A value or data field grew larger than allowed";
                            return Err((Again::No, (100, text)));
                        }
                        Err(e) if transport_late(&e) => {
                            if end.is_none_or(|end| Instant::now() < end) {
                                trace::info("Done waiting for 100-continue");
                            }
                        }
                        Err(e) => return Err(silent(failure(e))),
                    }
                }
                match load.filter(|_| agreed) {
                    Some(load) if !load.bytes.is_empty() || load.chunked => {
                        let before = info.uploaded;
                        // The wait for a 100 counts too.
                        let mut pace = Pace::new(rate, deadline).since(info.hop);
                        // The handshake does not wait for the rate.
                        if let Some(ahead) = ahead {
                            ahead.limit(&mut pace);
                        }
                        let mut out = Outgo::new(load, pace);
                        let line = &self.connection;
                        let switches = self.switches;
                        let sent = upload(input, line, &mut out, lead, switches, &mut early);
                        info.uploaded += out.sent;
                        info.asked += out.sent;
                        let count = info.uploaded - before;
                        match sent? {
                            Sent::Whole => out.tell(),
                            Sent::Replied => self.rest = Some(out),
                            Sent::Stopped => {
                                self.stopped = true;
                                info.stopped = Some(count);
                            }
                        }
                    }
                    _ if agreed => trace::info("Request completely sent off"),
                    _ => {}
                }
                let stream = input.get_mut();
                stream.flush().map_err(sent)?;
                info.sent += info.hop.elapsed();
                let input = Both {
                    input,
                    connection: &self.connection,
                    rest: &mut self.rest,
                    news: &mut self.news,
                    stopped: &mut self.stopped,
                    fault: &mut self.fault,
                };
                let input = &mut (&early[..]).chain(input);
                let begun = input.fill_buf().map_err(|e| silent(failure(e)))?;
                if begun.is_empty() {
                    return Err(silent((52, "Empty reply from server")));
                }
                info.first += info.hop.elapsed();
                let start = begun.len().min(5);
                if !begun[..start].eq_ignore_ascii_case(&b"HTTP/"[..start]) {
                    if headers.len() > first {
                        return Err((Again::No, STATUS));
                    }
                    if !ancient {
                        return Err((Again::No, (1, "Received HTTP/0.9 when not allowed")));
                    }
                    // A reply of HTTP/0.9 is nothing but a body.
                    let stand = &mut &b"HTTP/1.0 200 OK\r\n\r\n"[..];
                    let mut reply = Response::read_raw(stand, head, &mut Vec::new());
                    if let Ok(reply) = &mut reply {
                        reply.version = "0.9";
                    }
                    return reply.map_err(no);
                }
                let reply = Response::read_switch(input, head, headers);
                let reply = reply.map_err(|e| {
                    let interim = over(&headers[first..]);
                    let nothing = interim || headers.len() == first;
                    let error = match e.kind() {
                        _ if nothing && bu_http::Cut::is(&e) => (52, "Empty reply from server"),
                        // A wrong length shows once the header is over.
                        _ if Malformed::of(&e) == Some(Malformed::Length) => failure(e),
                        io::ErrorKind::InvalidData if interim => STATUS,
                        _ => failure(e),
                    };
                    (Again::No, error)
                })?;
                let asks = |line: &[u8]| line.eq_ignore_ascii_case(b"Upgrade: h2c\r");
                let asked = || request.split(|b| *b == b'\n').any(asks);
                // One that nobody asked for is a reply like any other.
                if reply.status != 101 || self.switches || !asked() {
                    if !agreed && reply.status >= 300 {
                        // The server can still count on the body, and take the next request for
                        // it. One that knows no Expect did not wait for any.
                        info.stopped = Some(0);
                        self.stopped |= reply.status != 417;
                    }
                    return Ok(reply);
                }
            }
            Talk::Many(streams) => {
                carry(streams, request, load, ahead, own, (rate, deadline), info)?;
                let reply = if streams.three() {
                    Response::read_three(streams, head, headers)
                } else {
                    Response::read_two(streams, head, headers)
                };
                let reply = reply.map_err(no)?;
                info.uploaded += streams.fed();
                // As in the reference, a reply that is no success ends an
                // upload.
                if reply.status >= 300 {
                    info.stopped = streams.stop();
                }
                return Ok(reply);
            }
        }
        for line in headers[first..].split_inclusive(|b| *b == b'\n') {
            trace::answered(line);
        }
        trace::info("Received 101, Switching to HTTP/2");
        let first = headers.len();
        // The server took the Upgrade, and the reply comes over HTTP/2.
        self.connection.duplex(false).map_err(no)?;
        let empty: Wire = Box::new(self.connection.clone());
        let old = Talk::One(BufReader::new(empty));
        if let Talk::One(input) = std::mem::replace(&mut self.talk, old) {
            let waiting = input.buffer().to_vec();
            let mux = h2::Mux::upgraded(input.into_inner(), &waiting, head);
            let (known, core) = ((self.id, &self.name[..]), Core::Two(Box::new(mux)));
            let trunks = &self.trunks;
            let handle = trunks.add(&self.place, known, core, &self.connection, None, self.bound);
            self.talk = Talk::Many(Box::new(handle.first()));
        }
        let reply = Response::read_two(self, head, headers).map_err(no);
        info.told = first;
        reply
    }
    /// Send bytes that belong to no request, over HTTP/1.1.
    pub(crate) fn give(&mut self, bytes: &[u8]) -> io::Result<()> {
        let Talk::One(input) = &mut self.talk else {
            return Err(io::ErrorKind::Unsupported.into());
        };
        let stream = input.get_mut();
        stream.write_all(bytes).and_then(|()| stream.flush())
    }
    /// Show the end of a reply over HTTP/3, as the reference does.
    pub(crate) fn over(&self) {
        if self.three().is_some() {
            trace::got(b"");
        }
    }
    /// The fields after a body over HTTP/2 and 3, once the reply is over.
    pub(crate) fn trailer(&mut self) -> Vec<u8> {
        match &mut self.talk {
            Talk::One(_) => Vec::new(),
            Talk::Many(streams) => streams.trailer(),
        }
    }
    /// The connection to answer the server on while its reply goes out slowly.
    pub(crate) fn three(&self) -> Option<Arc<Hub>> {
        match &self.talk {
            Talk::Many(streams) if streams.three() => Some(streams.hub().clone()),
            _ => None,
        }
    }
    /// Count the bytes of a body that went out while the reply was read. Over
    /// HTTP/1.1, they belong to the request, as in the reference.
    pub(crate) fn tally(&mut self, info: &mut Report) {
        match &mut self.talk {
            Talk::One(_) => {
                let news = std::mem::take(&mut self.news);
                info.uploaded += news;
                info.asked += news;
            }
            Talk::Many(streams) => info.uploaded += streams.fed(),
        }
    }
    /// The bytes from here on are those of a body, which the trace shows.
    pub(crate) fn body(&mut self) {
        self.told = Some(0);
    }
    /// Read a body that no one wants, unless it is long. Then the connection
    /// may be good for the next request, which the result tells. `needed` says
    /// that the next request has to use this connection.
    pub(crate) fn skip(&mut self, reply: Response, needed: bool) -> Result<(bool, u64)> {
        self.told = None;
        let most = if needed { u64::MAX } else { SPARE };
        let lasts = (reply.lasts() || !self.old()) && !self.stopped;
        // The end of a stream leaves its connection as it is.
        let many = !self.old();
        if !lasts || reply.length().is_some_and(|n| n > most) {
            return Ok((many, 0));
        }
        let mut rest = reply.body(&mut *self).take(most.saturating_add(1));
        let read = io::copy(&mut rest, &mut meter::Unseen).map_err(failure)?;
        let whole = read <= most && self.finish(lasts)?;
        Ok((whole || many, read))
    }
    /// End a reply after its body, and tell whether the connection is ready
    /// for another request. `lasts` is what the reply said, for HTTP/1.1. Bytes
    /// after its end belong to no request.
    pub(crate) fn finish(&mut self, lasts: bool) -> Result<bool> {
        match &mut self.talk {
            Talk::One(input) => {
                // What is left of the body goes out. Only a server that said that
                // it leaves can do so before that.
                let mut both = Both {
                    input,
                    connection: &self.connection,
                    rest: &mut self.rest,
                    news: &mut self.news,
                    stopped: &mut self.stopped,
                    fault: &mut self.fault,
                };
                let clean = both.end(lasts).map_err(sending)?;
                if let Some(fault) = self.fault.take().filter(|_| lasts) {
                    return Err(sending(fault));
                }
                Ok(lasts && clean && !self.stopped)
            }
            // The end of a stream can come after the last of its bytes. Until
            // then, the server can still say that the reply failed.
            Talk::Many(streams) => {
                let over = streams.fill_buf().map_err(failure)?.is_empty();
                streams.told();
                Ok(over)
            }
        }
    }
}
/// See to it that a request is out, and show it, once.
fn show(stream: &mut Wire, lead: &mut Option<(Option<&Ahead>, &[u8])>) -> io::Result<()> {
    let Some((ahead, request)) = lead.take() else {
        return Ok(());
    };
    if let Some(ahead) = ahead {
        ahead.go();
    }
    stream.flush()?;
    trace::asked(request);
    Ok(())
}
/// A body on its way over HTTP/1.1.
struct Outgo {
    body: Body,
    chunked: bool,
    pace: Pace,
    /// Where the next part begins.
    at: u64,
    room: Vec<u8>,
    /// The bytes that go out now, with the lines around a chunk, and how many of
    /// them did.
    wire: Vec<u8>,
    gone: usize,
    /// They are the last ones.
    last: bool,
    /// How many bytes went out in all. As in the reference, the lines around a
    /// chunk count.
    sent: u64,
}
impl Outgo {
    fn new(load: Load, pace: Pace) -> Self {
        Self {
            body: load.bytes.clone(),
            chunked: load.chunked,
            pace,
            at: 0,
            room: Vec::new(),
            wire: Vec::new(),
            gone: 0,
            last: false,
            sent: 0,
        }
    }
    fn empty(&self) -> bool {
        self.gone == self.wire.len()
    }
    fn over(&self) -> bool {
        self.last && self.empty()
    }
    /// The source that has nothing yet for the next part.
    fn awaits(&self) -> Option<&Flow> {
        let flow = self.body.flow().filter(|_| self.empty() && !self.last);
        flow.filter(|flow| !flow.ready())
    }
    /// Take the next part of the body, for which a flow can have to wait.
    fn fill(&mut self) -> io::Result<()> {
        // The size of a chunk has its place in the buffer too.
        let most = if self.chunked { PIECE - 12 } else { PIECE };
        let piece = self.body.piece(self.at, most, &mut self.room)?;
        self.at += piece.len() as u64;
        // Chunks have an empty one at their end.
        self.last = piece.is_empty();
        self.gone = 0;
        if self.body.lies() && !self.chunked {
            std::mem::swap(&mut self.room, &mut self.wire);
            return Ok(());
        }
        self.wire.clear();
        if self.chunked {
            write!(self.wire, "{:x}\r\n", piece.len())?;
        }
        self.wire.extend(piece);
        if self.chunked {
            self.wire.extend(b"\r\n");
        }
        Ok(())
    }
    /// Send up to this many bytes, as far as the network takes them.
    fn write(&mut self, stream: &mut Wire, most: usize) -> io::Result<()> {
        let next = &self.wire[self.gone..(self.gone + most).min(self.wire.len())];
        match self.pace.write(next, |data| stream.write(data)) {
            Ok(0) if !next.is_empty() => Err(io::ErrorKind::WriteZero.into()),
            Ok(count) => {
                meter::sent(count);
                self.sent += count as u64;
                self.gone += count;
                Ok(())
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => Ok(()),
            Err(error) => Err(error),
        }
    }
    /// Show what went out of a part that is over.
    fn show(&self) {
        if self.gone > 0 {
            trace::sent(&self.wire[..self.gone]);
        }
    }
    fn tell(&self) {
        let count = self.sent;
        trace::info(&format!("upload completely sent off: {count} bytes"));
    }
}
/// The size of a record of TLS. With room for some, there is room for one.
const STEP: usize = 1 << 14;
/// What became of a body.
enum Sent {
    Whole,
    /// The server replies, and takes the rest meanwhile.
    Replied,
    /// The server refuses it, or left.
    Stopped,
}
/// Send a body over HTTP/1.1 until the reply begins. As in the reference, one
/// that is no success ends it. `lead` has the request, if it goes with the start
/// of the body. With `switches`, a reply can change the protocol, so all of the
/// body goes out first.
fn upload(
    input: &mut BufReader<Wire>,
    connection: &Connection,
    out: &mut Outgo,
    mut lead: Option<(Option<&Ahead>, &[u8])>,
    switches: bool,
    early: &mut Vec<u8>,
) -> std::result::Result<Sent, (Again, Error)> {
    let mut look = |input: &mut BufReader<Wire>| {
        connection.glance(true);
        let found = verdict(input, early);
        connection.glance(false);
        found
    };
    let silent = |error| (Again::Silent, sending(error));
    // Whether the reply is still to come, and whether some of it can be here.
    let mut open = true;
    let mut said = true;
    let mut first = true;
    loop {
        if out.empty() {
            if out.last {
                show(input.get_mut(), &mut lead).map_err(silent)?;
                return Ok(Sent::Whole);
            }
            let waits = out.awaits().is_some() && open;
            if waits {
                // The request does not wait for the first byte.
                show(input.get_mut(), &mut lead).map_err(silent)?;
                input.get_mut().flush().map_err(silent)?;
                first = false;
            } else {
                let filled = out.fill();
                filled.map_err(|error| (Again::No, sending(error)))?;
                if out.empty() {
                    continue;
                }
            }
        }
        if open && !std::mem::take(&mut first) {
            if std::mem::take(&mut said) {
                match look(input) {
                    Ok(Some(true)) => {
                        out.show();
                        return Ok(Sent::Stopped);
                    }
                    Ok(Some(false)) if switches => open = false,
                    Ok(Some(false)) => return Ok(Sent::Replied),
                    Ok(None) => {}
                    Err(error) => return Err((Again::Silent, failure(error))),
                }
            }
            // A server that has its reply can read nothing more.
            if open {
                if let Some(flow) = out.awaits() {
                    let stood = connection.stand(false, Some(flow.fd()));
                    stood.map_err(silent)?;
                    said = true;
                    continue;
                }
                // A tunnel has no room, and only what arrives can give it some.
                if input.get_mut().waits() {
                    connection.stand(false, None).map_err(silent)?;
                    said = true;
                    continue;
                }
                let ready = connection.room();
                let (room, more) = ready.map_err(silent)?;
                said = more;
                if said || !room {
                    continue;
                }
            }
        }
        if out.empty() {
            continue;
        }
        let most = if open { STEP } else { PIECE };
        if let Err(error) = out.write(input.get_mut(), most) {
            // A server can reply and go away.
            let late = transport_late(&error);
            if open && !late && matches!(look(input), Ok(Some(true))) {
                out.show();
                return Ok(Sent::Stopped);
            }
            return Err(silent(error));
        }
        // It can have read a part of the reply while it looked for room.
        said |= input.get_mut().holds() || input.get_mut().waits();
        if out.empty() {
            show(input.get_mut(), &mut lead).map_err(silent)?;
            out.show();
        }
    }
}
/// Both directions of a connection of HTTP/1.1, whose reply can begin before all
/// of the body is out. A server can wait for one while it sends the other, so the
/// body goes on whenever the reply does not.
struct Both<'a> {
    input: &'a mut BufReader<Wire>,
    connection: &'a Connection,
    rest: &'a mut Option<Outgo>,
    news: &'a mut u64,
    stopped: &'a mut bool,
    fault: &'a mut Option<io::Error>,
}
impl<'a> Both<'a> {
    /// Send what is left of the body until something arrives, or the end does.
    fn feed(&mut self) -> io::Result<()> {
        while let Some(out) = self
            .rest
            .as_mut()
            .filter(|_| self.input.buffer().is_empty())
        {
            if out.over() {
                out.tell();
                *self.rest = None;
                return self.input.get_mut().flush();
            }
            let waits = out.awaits().map(Flow::fd);
            let writes = waits.is_none();
            let (room, _) = self.connection.look(Some(Duration::ZERO), writes, None)?;
            let sent = out.sent;
            let done = if room {
                let filled = if out.empty() { out.fill() } else { Ok(()) };
                filled.and_then(|()| out.write(self.input.get_mut(), STEP))
            } else {
                Ok(())
            };
            *self.news += out.sent - sent;
            if room && out.empty() {
                out.show();
                self.input.get_mut().flush()?;
            }
            if let Err(error) = done {
                // The source broke, or the time is up.
                if body::short(&error).is_some() || transport_late(&error) {
                    return Err(error);
                }
                // The server takes no more. What it sent before is still good.
                self.fail(error);
                return Ok(());
            }
            self.connection.glance(true);
            let found = self.input.fill_buf().map(drop);
            self.connection.glance(false);
            match found {
                Err(error) if error.kind() == WouldBlock => {}
                // At the end, the buffer is still empty.
                found => return found,
            }
            if !room {
                let waits = out.awaits().map(Flow::fd);
                self.connection.stand(waits.is_none(), waits)?;
            }
        }
        Ok(())
    }
    /// Send no more of the body.
    fn fail(&mut self, error: io::Error) {
        (*self.rest, *self.stopped, *self.fault) = (None, true, Some(error));
    }
    /// The next bytes of the reply.
    fn waiting(mut self) -> io::Result<&'a [u8]> {
        self.feed()?;
        let waiting = self.input.fill_buf()?;
        let reset = |error: &mut io::Error| error.kind() == io::ErrorKind::ConnectionReset;
        // The system tells of it only once, and the body heard it.
        match waiting.is_empty().then(|| self.fault.take_if(reset)) {
            Some(Some(error)) => Err(error),
            _ => Ok(waiting),
        }
    }
    /// Send what is left of the body after the reply, and tell whether nothing
    /// else came. `lasts` tells that the server did not say that it leaves. As in
    /// the reference, the body goes out then even if the server sends no more.
    fn end(&mut self, lasts: bool) -> io::Result<bool> {
        let mut clean = self.input.buffer().is_empty();
        while self.rest.is_some() {
            // What comes now belongs to no request.
            self.input.consume(self.input.buffer().len());
            let fed = self.feed();
            let ends = self.input.buffer().is_empty();
            clean &= ends;
            let sent = match fed {
                Ok(()) if self.rest.is_none() || !ends => continue,
                Ok(()) if lasts => self.push(),
                Ok(()) => Err(io::ErrorKind::BrokenPipe.into()),
                Err(error) => Err(error),
            };
            match sent {
                Err(error) if body::short(&error).is_some() || transport_late(&error) => {
                    return Err(error);
                }
                Err(error) => self.fail(error),
                Ok(()) => *self.stopped = true,
            }
        }
        Ok(clean)
    }
    /// Send all that is left without a look at the reply, which is over.
    fn push(&mut self) -> io::Result<()> {
        while let Some(out) = self.rest {
            if out.over() {
                out.tell();
                *self.rest = None;
                break;
            }
            if out.empty() {
                out.fill()?;
            }
            let sent = out.sent;
            let done = out.write(self.input.get_mut(), PIECE);
            *self.news += out.sent - sent;
            done?;
            if out.empty() {
                out.show();
            }
        }
        self.input.get_mut().flush()
    }
}
impl Read for Both<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let count = self.fill_buf()?.read(buf)?;
        self.consume(count);
        Ok(count)
    }
}
impl BufRead for Both<'_> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        let own = Both {
            input: self.input,
            connection: self.connection,
            rest: self.rest,
            news: self.news,
            stopped: self.stopped,
            fault: self.fault,
        };
        own.waiting()
    }
    fn consume(&mut self, n: usize) {
        self.input.consume(n);
    }
}
/// Whether the final reply ends an upload, or None before its status is there.
/// The replies before it, and a status that is not complete, go to `early`.
fn verdict(input: &mut impl BufRead, early: &mut Vec<u8>) -> io::Result<Option<bool>> {
    const MOST: usize = 65536;
    loop {
        let waiting = match input.fill_buf() {
            Err(error) if error.kind() == WouldBlock => return Ok(None),
            waiting => waiting?,
        };
        if waiting.is_empty() {
            return Ok(Some(true));
        }
        if early.len() > MOST {
            return Ok(Some(false));
        }
        let row = first(&early[behind(early)..], waiting);
        match bu_http::arrived(&row) {
            None | Some(Ok((_, 100 | 102..200))) => {}
            Some(reply) => return Ok(Some(reply.is_ok_and(|(_, status)| status >= 300))),
        }
        let end = waiting.iter().position(|b| *b == b'\n');
        let taken = end.map_or(waiting.len(), |at| at + 1);
        early.extend(&waiting[..taken]);
        input.consume(taken);
    }
}
/// The first line of a header, as far as it is there, from the part that was read and the one
/// that waits.
fn first(known: &[u8], waiting: &[u8]) -> Vec<u8> {
    let text = [known, waiting].into_iter().flatten();
    let mut row: Vec<u8> = text.copied().take_while(|b| *b != b'\n').collect();
    if row.len() < known.len() + waiting.len() {
        row.push(b'\n');
    }
    row
}
/// What a server says to a request that waits to send its body.
enum Consent {
    Given,
    /// The final reply is there already.
    Refused,
    /// The header is longer than any that makes sense.
    Endless,
}
/// Read the replies before the final one, as their parts arrive. Only 100 (Continue) says that
/// the body can come: 103 (RFC 8297) and the others are on the way to an answer. After an
/// error, `early` has the part that came.
fn consent(input: &mut impl BufRead, early: &mut Vec<u8>) -> io::Result<Consent> {
    const MOST: usize = 65536;
    let mut given = false;
    loop {
        let begun = behind(early);
        let between = begun == early.len();
        if between && given {
            return Ok(Consent::Given);
        }
        let waiting = input.fill_buf()?;
        if waiting.is_empty() {
            return match between {
                // The next read tells that the connection is over.
                true if early.is_empty() => Ok(Consent::Given),
                true => Ok(Consent::Refused),
                false => Err(io::ErrorKind::UnexpectedEof.into()),
            };
        }
        let row = first(&early[begun..], waiting);
        match bu_http::arrived(&row) {
            None => {}
            Some(Ok((_, status @ (100 | 102..200)))) => given = status == 100,
            // As in the reference, a tail behind the status does not matter here.
            Some(Err(Malformed::Tail)) => {
                let blank = row.iter().position(u8::is_ascii_whitespace);
                let status = row[blank.unwrap_or(0)..].trim_ascii_start();
                given = status.starts_with(b"100");
            }
            Some(_) => return Ok(Consent::Refused),
        }
        let end = waiting.iter().position(|b| *b == b'\n');
        let taken = end.map_or(waiting.len(), |at| at + 1);
        early.extend(&waiting[..taken]);
        input.consume(taken);
        if early.len() > MOST {
            return Ok(Consent::Endless);
        }
    }
}
/// Whether a header is whole. Its lines can end in a line feed alone.
fn over(header: &[u8]) -> bool {
    header.ends_with(b"\n\r\n") || header.ends_with(b"\n\n")
}
/// Where the text after the last empty line begins, or 0 without such a line.
pub(crate) fn behind(headers: &[u8]) -> usize {
    let mut at = 0;
    let ends = headers.split_inclusive(|b| *b == b'\n').filter_map(|line| {
        at += line.len();
        matches!(line, b"\r\n" | b"\n").then_some(at)
    });
    ends.last().unwrap_or(0)
}
fn transport_late(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
    )
}
/// Tell what a request looks like as a stream of HTTP/2 or HTTP/3.
fn stream(request: &[u8], secure: bool, url: &[u8], protocol: &str, id: u64) {
    let url = String::from_utf8_lossy(url);
    trace::info(&format!("[{protocol}] [{id}] OPENED stream for {url}"));
    for (name, value) in h2::fields(request, secure).into_iter().flatten() {
        let (name, value) = (
            String::from_utf8_lossy(&name),
            String::from_utf8_lossy(&value),
        );
        trace::info(&format!("[{protocol}] [{id}] [{name}: {value}]"));
    }
}

impl Read for Line {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let waiting = self.fill_buf()?;
        let n = waiting.len().min(buf.len());
        buf[..n].copy_from_slice(&waiting[..n]);
        self.consume(n);
        Ok(n)
    }
}
impl BufRead for Line {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        let waiting = match &mut self.talk {
            Talk::One(input) => {
                let both = Both {
                    input,
                    connection: &self.connection,
                    rest: &mut self.rest,
                    news: &mut self.news,
                    stopped: &mut self.stopped,
                    fault: &mut self.fault,
                };
                both.waiting()
            }
            Talk::Many(streams) => streams.fill_buf(),
        }?;
        if let Some(told) = self.told.filter(|told| *told < waiting.len()) {
            trace::got(&waiting[told..]);
            self.told = Some(waiting.len());
        }
        Ok(waiting)
    }
    fn consume(&mut self, n: usize) {
        self.told = self.told.map(|told| told.saturating_sub(n));
        match &mut self.talk {
            Talk::One(input) => input.consume(n),
            Talk::Many(streams) => streams.consume(n),
        }
    }
}

/// Open connections that wait for another transfer, the newest last: those of
/// HTTP/1.1, of the protocols that talk in lines, of FTP, and of SSH.
#[derive(Default)]
pub(crate) struct Pool(
    pub(crate) Vec<Line>,
    pub(crate) Vec<crate::talk::Talk>,
    pub(crate) Vec<crate::ftp::Kept>,
    pub(crate) Vec<crate::ssh::Kept>,
);
impl Pool {
    /// A connection to this place that can take a request. One that knows a
    /// user is for the same user alone, and best for that one. One that knows
    /// the user at a proxy is only for a transfer that lets `ntlm` do so.
    pub(crate) fn take(
        &mut self,
        place: &Place,
        owner: Option<&door::Owner>,
        ntlm: bool,
    ) -> Option<Line> {
        let find = |owner: Option<&door::Owner>| {
            let fits = |line: &Line| {
                let bound = line.bound || line.entry.begun();
                line.place == *place && line.owner.as_ref() == owner && (ntlm || !bound)
            };
            self.0.iter().rposition(fits)
        };
        let at = find(owner).or_else(|| find(None))?;
        let mut line = self.0.remove(at);
        line.fit().then_some(line)
    }
    pub(crate) fn keep(&mut self, line: Line) {
        const MOST: usize = 5;
        if self.0.len() == MOST {
            self.0.remove(0);
        }
        self.0.push(line);
    }
}

/// The error of an exchange, which TLS or HTTP/2 can be behind.
pub(crate) fn failure(error: io::Error) -> Error {
    if let Some(fault) = h2::Fault::of(&error) {
        let code = match fault {
            h2::Fault::Stream(..) | h2::Fault::Refused(_) => 92,
            h2::Fault::Protocol(h2::FOREIGN) => {
                let text = "Remote peer returned unexpected data while we expected SETTINGS \
                    frame.  Perhaps, peer does not support HTTP/2 properly.";
                return (16, text);
            }
            h2::Fault::Protocol(_) => 16,
        };
        return message(code, fault.to_string());
    }
    if let Some(error) = quic::failure(&error, true) {
        return error;
    }
    transport(error)
}
/// The error of a transfer below its least speed.
pub(crate) fn slow(error: &io::Error) -> Option<Error> {
    let slow = error.get_ref()?.downcast_ref::<Slow>()?;
    Some(message(TIME.0, slow.to_string()))
}
/// The server broke off the connection.
const RESET: Error = (56, "Recv failure: Connection reset by peer");
/// The error of an exchange over HTTP/2 or 3 without a reply. Only the server's
/// own word tells that it did nothing with the request. `dead` tells that it
/// said nothing on a connection that waited for one, which can end at any time.
fn unanswered(error: io::Error, dead: bool) -> (Again, Error) {
    if let Some(short) = body::short(&error) {
        return (Again::No, short);
    }
    let fault = h2::Fault::of(&error);
    if matches!(fault, Some(h2::Fault::Refused(0))) {
        return (Again::Moved, failure(error));
    }
    if matches!(fault, Some(h2::Fault::Refused(_))) {
        return (Again::Refused, failure(error));
    }
    if let Some(own) = quic::failure(&error, false) {
        // Over HTTP/3, the reference has no second try on a new connection.
        let gone = bu_quic::Fault::of(&error).is_some();
        let refused = matches!(
            bu_http3::Fault::of(&error),
            Some(bu_http3::Fault::Refused(_))
        );
        let again = if dead && gone || refused {
            Again::Silent
        } else {
            Again::No
        };
        return (again, own);
    }
    if error.kind() == io::ErrorKind::ConnectionRefused {
        // Only a datagram meets a refusal this late: no one is there anymore.
        let again = if dead { Again::Silent } else { Again::No };
        return (again, failure(error));
    }
    if matches!(
        error.kind(),
        io::ErrorKind::ConnectionReset | io::ErrorKind::BrokenPipe
    ) {
        return (Again::No, RESET);
    }
    let known = fault.is_some() || Fault::of(&error).is_some();
    let error = match failure(error) {
        error if known || error.0 == TIME.0 => error,
        _ => (16, "Error in the HTTP2 framing layer"),
    };
    (Again::No, error)
}
/// The end of the error of a server that takes a request only over HTTP/1.1.
pub(crate) const OLDER: &str = "HTTP_1_1_REQUIRED (err 13)";

#[test]
fn a_reply_outlives_its_server() {
    let (near, mut far) = UnixStream::pair().unwrap();
    far.write_all(b"ok").unwrap();
    drop(far);
    let end = Instant::now() + Duration::from_secs(10);
    let ends = Default::default();
    let mut connection = Connection::new(Socket::Unix(near), Some(end), ends);
    let mut text = Vec::new();
    connection.read_to_end(&mut text).unwrap();
    assert_eq!(text, b"ok");
}

/// A server can write its replies in any way that the parser takes, and send them in any parts.
#[test]
fn odd_replies_before_the_final_one_count() {
    let told = |text: &str, most: usize| {
        let input = || BufReader::with_capacity(most, text.as_bytes());
        let (mut early, mut sent) = (Vec::new(), Vec::new());
        let given = matches!(consent(&mut input(), &mut early), Ok(Consent::Given));
        (given, verdict(&mut input(), &mut sent).unwrap())
    };
    for most in [1, 7, 100] {
        for start in ["HTTP/1.1 ", "http/1.1 ", "HTTP/1.1\t", "HTTP/2.0 "] {
            let next = |status: &str| format!("{start}{status} x\r\nA: b\r\n\r\n");
            let (go, fine, no) = (next("100"), next("200"), next("417"));
            let text = [&*go, &no].concat();
            assert_eq!(told(&text, most), (true, Some(true)), "{text}");
            let text = [&*next("103"), &go, &fine].concat();
            assert_eq!(told(&text, most), (true, Some(false)), "{text}");
            // No other reply before the final one lets the body go.
            for other in ["102", "103"] {
                for (last, ends) in [(&no, true), (&fine, false)] {
                    let text = [&*next(other), last].concat();
                    assert_eq!(told(&text, most), (false, Some(ends)), "{text}");
                }
            }
            assert_eq!(told(&no, most), (false, Some(true)), "{no}");
            let other = next("101");
            assert_eq!(told(&other, most), (false, Some(false)), "{other}");
        }
        assert_eq!(told("hello", most), (false, Some(false)));
    }
}
/// The reference's answers, from its -v.
#[test]
fn the_last_entry_of_resolve_counts() {
    for (entries, want) in [
        ("*:80:127.0.0.1", "127.0.0.1"),
        ("*:80:127.0.0.1 -*:80", ""),
        ("*:80:127.0.0.1 *:80:127.0.0.2", "127.0.0.2"),
        ("*:80:127.0.0.1 x.test:80:127.0.0.2", "127.0.0.2"),
        ("x.test:80:127.0.0.2 *:80:127.0.0.1", "127.0.0.2"),
        ("*:80:127.0.0.1 -x.test:80", "127.0.0.1"),
        ("x.test:80:127.0.0.2 *:80:127.0.0.1 -x.test:80", "127.0.0.1"),
        ("x.test:80:127.0.0.2 *:80:127.0.0.1 -*:80", "127.0.0.2"),
        ("x.test:80:127.0.0.1 -X.TEST:80", ""),
        ("x.test:80:127.0.0.1 +x.test:80:127.0.0.2", "127.0.0.2"),
        ("x.test:80:127.0.0.1 x.test:81:127.0.0.2", "127.0.0.1"),
        ("-*:80 *:80:127.0.0.2", "127.0.0.2"),
    ] {
        let args: Vec<_> = entries.split(' ').flat_map(|e| ["--resolve", e]).collect();
        let opts = crate::options::sample(&args);
        let found = given(&opts, b"x.test", 80).unwrap();
        let found: Vec<_> = found.iter().map(|a| a.ip().to_string()).collect();
        assert_eq!(found.join(" "), want, "{entries}");
    }
}

#[test]
fn the_last_version_of_http_shapes_a_connection() {
    let place = |args: &[&str]| {
        let opts = crate::options::sample(args);
        let url = Url::parse(b"https://x.test/").unwrap();
        let path = route::path(&opts, &url).unwrap();
        Place::new(&opts, &url, path, true).unwrap()
    };
    let old = place(&["--http1.1"]);
    assert!(place(&["--http1.1", "--http2"]) != old);
    assert!(place(&["--http1.1", "--http2"]) == place(&[]));
    assert!(place(&["--http2", "--http1.1"]) == old);
    assert!(place(&["--http3", "--http2"]) == place(&["--http2"]));
}

/// The list of the connections ends them with itself, though each of them knows
/// it. One whose server did not say yet how many streams it takes does not stay
/// without a transfer.
#[test]
fn connections_end_with_their_list() {
    let opts = crate::options::sample(&[]);
    let url = Url::parse(b"http://x.test/").unwrap();
    let path = route::path(&opts, &url).unwrap();
    let place = Place::new(&opts, &url, path, true).unwrap();
    for settles in [true, false] {
        let trunks = Arc::new(Trunks::default());
        let (near, mut far) = UnixStream::pair().unwrap();
        let wait = Some(Duration::from_secs(10));
        far.set_read_timeout(wait).unwrap();
        let connection = Connection::new(Socket::Unix(near), None, Default::default());
        connection.duplex(false).unwrap();
        let core = Core::Two(Box::new(h2::Mux::new(Box::new(connection.clone()))));
        let handle = trunks.add(&place, (0, b"x"), core, &connection, None, false);
        drop(connection);
        if settles {
            let mut out = Vec::new();
            h2::frame(&mut out, h2::SETTINGS, 0, 0, &[]);
            far.write_all(&out).unwrap();
        }
        handle.hub().tend();
        drop(handle);
        assert_eq!(trunks.has(&place), settles);
        drop(trunks);
        far.read_to_end(&mut Vec::new()).unwrap();
    }
}
