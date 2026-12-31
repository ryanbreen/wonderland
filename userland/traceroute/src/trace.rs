//! A trace: many probes on the way at once, and their answers in order.
use crate::{
    extensions,
    options::{self, Method, Options},
    packets::{self, REQUEST},
    systems, Stop,
};
use bu_inet::{
    echo::{quoted, Sent},
    reason, Family,
};
use bu_sys::{
    accounts::session::{wait_ready, Ready},
    icmp6::{interface_index, Message, Setting, Socket},
};
use std::{
    collections::HashMap,
    ffi::OsStr,
    hash::{BuildHasher, Hasher, RandomState},
    io::{self, Write},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    os::fd::{AsFd, OwnedFd},
    time::{Duration, Instant},
};

const LINUX: bool = cfg!(any(target_os = "linux", target_os = "breenix"));
/// The first port of the default method, which nobody is likely to listen to.
const PORT: u16 = 33434;
/// The least time that an answer from the same hop or a later one leaves to the others. A probe on
/// a fast network must not count as lost because this system was busy for a moment.
const LEAST: Duration = Duration::from_millis(10);
/// How long to wait for the name of a router.
const NAME_WAIT: Duration = Duration::from_secs(2);

/// What came back for a probe.
#[derive(Clone, Debug)]
pub struct Answer {
    /// Nobody, if this system would not send the packet.
    pub from: Option<IpAddr>,
    pub time: Duration,
    /// Whether the trace goes no further than this hop.
    pub end: bool,
    /// What follows the time.
    pub mark: String,
    /// What follows the address: extensions, or what the host's answer has.
    pub note: String,
}

/// A message that answers a probe, and what its data says besides.
struct Found {
    at: usize,
    message: Message,
    note: String,
    /// The largest segment that the probe had when it met the router.
    largest: Option<u16>,
}

#[derive(Default)]
enum State {
    #[default]
    Under,
    /// Too big for a link. It goes out once more, with the size that fits, when its turn comes.
    Again,
    Answered(Answer),
    Lost,
}

struct Probe {
    state: State,
    at: Instant,
    sent: Sent,
    /// The ports, or the identifier and the sequence number of an echo request.
    key: (u16, u16),
    /// A socket of its own for UDP.
    socket: Option<Socket>,
    /// Keeps the port of a TCP probe from other programs. Nobody listens to it, so the system
    /// itself resets a connection that the host accepts.
    _port: Option<OwnedFd>,
    /// The size that was found to fit this probe.
    fits: Option<usize>,
}

/// The times of a trace: when a probe is lost, and which ones there are.
#[derive(Clone, Copy)]
pub struct Limits {
    pub wait: Duration,
    pub here: f64,
    pub near: f64,
    pub queries: usize,
}

impl Limits {
    /// How long the probe that is printed next can take, by the first answer from its own hop, or
    /// else from a later one.
    pub fn next(&self, head: usize, times: &[Option<Duration>]) -> Duration {
        let hop = head / self.queries * self.queries;
        let later = (hop + self.queries).min(times.len());
        let first = |times: &[Option<Duration>], factor: f64| {
            let time = times.iter().flatten().next().filter(|_| factor > 0.)?;
            Some(Duration::try_from_secs_f64(time.as_secs_f64() * factor).unwrap_or(self.wait))
        };
        first(&times[hop..later], self.here)
            .or_else(|| first(&times[later..], self.near))
            .map_or(self.wait, |time| time.max(LEAST).min(self.wait))
    }
}

/// The addresses of a hop's line.
struct Line<'a> {
    names: Option<HashMap<IpAddr, Option<Vec<u8>>>>,
    systems: Option<HashMap<IpAddr, String>>,
    out: &'a mut dyn Write,
    /// The address that the line had last, and what followed it.
    last: Option<(IpAddr, String)>,
}

impl Line<'_> {
    fn probe(&mut self, answer: Option<&Answer>) -> io::Result<()> {
        let Some(answer) = answer else {
            self.out.write_all(b" *")?;
            return self.out.flush();
        };
        match answer.from {
            None => self.out.write_all(b" *")?,
            Some(from) if self.last.as_ref().is_some_and(|last| *last == (from, answer.note.clone())) => {}
            Some(from) => {
                self.address(from)?;
                write!(self.out, "{}", answer.note)?;
                self.last = Some((from, answer.note.clone()));
            }
        }
        let milliseconds = answer.time.as_secs_f64() * 1000.;
        write!(self.out, "  {milliseconds:.3} ms{}", answer.mark)?;
        self.out.flush()
    }

    fn address(&mut self, from: IpAddr) -> io::Result<()> {
        match &mut self.names {
            None => write!(self.out, " {from}")?,
            Some(names) => {
                let name = names.entry(from).or_insert_with(|| bu_dns::name_of(from, NAME_WAIT));
                self.out.write_all(b" ")?;
                match name {
                    Some(name) => self.out.write_all(name)?,
                    None => write!(self.out, "{from}")?,
                }
                write!(self.out, " ({from})")?;
            }
        }
        if let Some(systems) = &mut self.systems {
            write!(self.out, " [{}]", systems.entry(from).or_insert_with(|| systems::of(from)))?;
        }
        Ok(())
    }
}

/// Data that is easy to know in a capture.
fn filler(size: usize) -> Vec<u8> {
    (0..size).map(|at| 64 + (at % 64) as u8).collect()
}

pub struct Trace<'a> {
    o: &'a Options,
    target: SocketAddr,
    size: usize,
    /// The bytes of a packet before UDP's data or the ICMP message.
    before: usize,
    /// The IPv4 option or the IPv6 routing header that names the gateways.
    gateways: Vec<u8>,
    source: Option<IpAddr>,
    interface: Option<(Vec<u8>, u32)>,
    /// The one socket for echo requests or TCP segments.
    shared: Option<Socket>,
    /// The address that TCP segments come from.
    own: IpAddr,
    /// Where macOS and FreeBSD tell of errors.
    reports: Option<Socket>,
    identifier: u16,
    /// The first sequence number of TCP and DCCP.
    sequence: u32,
    /// The largest segment that the routers so far let a TCP connection have.
    largest: u16,
    probes: Vec<Probe>,
    buffer: Vec<u8>,
}

fn call(what: &str) -> impl Fn(io::Error) -> Stop + '_ {
    move |error| Stop::Failed(format!("{what}: {}", reason(&error)).into())
}

/// FreeBSD has only the raw kind of ICMP socket, and a system can keep the other to itself.
fn privileges(error: io::Error) -> Stop {
    if error.kind() == io::ErrorKind::PermissionDenied {
        let text = "You do not have enough privileges to use this traceroute method.";
        return Stop::Failed(format!("{text}\nsocket: {}", reason(&error)).into());
    }
    call("socket")(error)
}

impl<'a> Trace<'a> {
    pub fn new(o: &'a Options) -> Result<Self, Stop> {
        let mut target = options::address(&o.host, o.family)?;
        let six = target.is_ipv6();
        if let (SocketAddr::V6(target), Some(label)) = (&mut target, o.label) {
            target.set_flowinfo(label.to_be());
        }
        let mut names = &o.gateways[..];
        // A mobile node's own address, the one type that systems let every program send.
        let mut kind = 2;
        if let [first, _, ..] = names {
            if let Some(number) = first.to_str().and_then(|first| first.parse().ok()).filter(|_| six) {
                (kind, names) = (number, &names[1..]);
            }
        }
        if names.len() > if six { 127 } else { 8 } {
            return Err(Stop::usage("no more than 8 gateways, or 127 with IPv6"));
        }
        let (mut four, mut long) = (Vec::new(), Vec::new());
        for host in names {
            match options::address(host, if six { Family::V6 } else { Family::V4 })?.ip() {
                IpAddr::V4(ip) => four.push(ip),
                IpAddr::V6(ip) => long.push(ip),
            }
        }
        let gateways = match target.ip() {
            IpAddr::V4(host) => options::source_route(&four, host),
            IpAddr::V6(_) => options::routing_header(kind, &long),
        };
        let source = match &o.source {
            None => None,
            Some(host) => {
                let found = options::address(host, Family::Any)?;
                if found.is_ipv6() != six {
                    return Err(Stop::usage("IP version mismatch in addresses specified"));
                }
                Some(found.ip())
            }
        };
        let interface = match o.interface.as_deref().map(OsStr::as_encoded_bytes) {
            None => None,
            Some(name) => {
                let index = interface_index(name).map_err(call("SO_BINDTODEVICE"))?;
                Some((name.to_vec(), index))
            }
        };
        if o.whole && !LINUX {
            return Err(Stop::usage("options -F and --mtu are not supported on this system"));
        }
        if matches!(o.method, Method::Tcp | Method::Lite) && !LINUX {
            return Err(Stop::usage("options -T and -UL are not supported on this system"));
        }
        // An option goes into the header with the room for the host's address, which the kernel
        // writes.
        let before = if six { 40 } else { 20 } + gateways.len();
        let ip = target.ip();
        let size = match (o.method, o.length) {
            (Method::Tcp, _) => before + packets::segment(ip, ip, (0, 0), 0, &o.details.tcp).len(),
            (Method::Dccp, _) => before + REQUEST,
            (_, None) if o.mtu => 65000,
            (_, None) => before + 40,
            (Method::Raw, Some(size)) => size.max(before),
            (_, Some(size)) => size.max(before + 8),
        };
        target.set_port(match o.method {
            Method::Ports | Method::Dccp => o.port.unwrap_or(PORT),
            Method::Udp | Method::Lite => o.port.unwrap_or(53),
            Method::Tcp => o.port.unwrap_or(80),
            Method::Icmp | Method::Raw => 0,
        });
        let random = RandomState::new().build_hasher().finish();
        let mut trace = Self {
            o,
            target,
            size,
            before,
            gateways,
            source,
            interface,
            shared: None,
            own: target.ip(),
            reports: None,
            identifier: std::process::id() as u16,
            sequence: random as u32,
            largest: o.details.tcp.largest.filter(|size| *size > 0).unwrap_or(packets::largest(six)),
            probes: Vec::new(),
            buffer: vec![0; 65536],
        };
        let shared = match o.method {
            Method::Icmp => {
                let own = Socket::open(six, o.details.raw != Some(false));
                let own = match o.details.raw {
                    None => own.or_else(|_| Socket::open(six, false)),
                    _ => own,
                };
                Some(own.map_err(|(error, _)| privileges(error))?)
            }
            Method::Tcp | Method::Dccp | Method::Raw => {
                Some(Socket::of(six, trace.protocol(), true).map_err(privileges)?)
            }
            _ => None,
        };
        if let Some(socket) = shared {
            trace.prepare(&socket)?;
            let mut target = target;
            target.set_port(0);
            socket.connect(target).map_err(call("connect"))?;
            if matches!(o.method, Method::Tcp | Method::Dccp) {
                trace.own = socket.local_address().map_err(call("connect"))?.ip();
            }
            trace.shared = Some(socket);
        } else {
            trace.connected(target.port())?;
        }
        if !LINUX && o.method != Method::Icmp {
            let socket = Socket::open(six, false).map_err(|(error, _)| privileges(error))?;
            socket.request_details();
            trace.reports = Some(socket);
        }
        Ok(trace)
    }

    /// The number of the protocol of the probes.
    fn protocol(&self) -> u8 {
        match self.o.method {
            Method::Ports | Method::Udp => 17,
            Method::Icmp if self.target.is_ipv6() => 58,
            Method::Icmp => 1,
            Method::Tcp => 6,
            Method::Lite => 136,
            Method::Dccp => 33,
            Method::Raw => self.o.details.protocol,
        }
    }

    /// Set what the options ask of a socket.
    fn prepare(&self, socket: &Socket) -> Result<(), Stop> {
        let o = self.o;
        socket.request_details();
        if let Some((name, index)) = &self.interface {
            socket.bind_device(name, *index).map_err(call("SO_BINDTODEVICE"))?;
        }
        let six = self.target.is_ipv6();
        let own_port = if self.o.method == Method::Icmp { 0 } else { o.from_port };
        if self.source.is_some() || own_port != 0 {
            let any = if six {
                IpAddr::from(Ipv6Addr::UNSPECIFIED)
            } else {
                Ipv4Addr::UNSPECIFIED.into()
            };
            let port = if socket.raw { 0 } else { own_port };
            let source = SocketAddr::new(self.source.unwrap_or(any), port);
            socket.bind(source).map_err(call("bind"))?;
        }
        let set = |setting, value, name: &str| socket.set(setting, value).map_err(call(name));
        if let Some(class) = o.class {
            set(Setting::TrafficClass, class, "IP_TOS")?;
        }
        if let Some(mark) = o.mark {
            set(Setting::Mark, mark as i32, "SO_MARK")?;
        }
        // The numbers are those of Linux's headers. Elsewhere the address alone is enough.
        let write = |level, option, value: &[u8], name: &str| {
            bu_sys::socket::set_bytes(socket.as_fd(), level, option, value).map_err(call(name))
        };
        if o.label.is_some() && six && LINUX {
            write(41, 33, &1i32.to_ne_bytes(), "IPV6_FLOWINFO_SEND")?;
        }
        if o.method == Method::Lite {
            // UDPLITE_SEND_CSCOV of udplite(7). The header has 8 bytes.
            let covered = o.details.coverage.unwrap_or(8);
            write(136, 10, &covered.to_ne_bytes(), "UDPLITE_SEND_CSCOV")?;
        }
        if o.near_only {
            set(Setting::DontRoute, 1, "SO_DONTROUTE")?;
        }
        if o.debug {
            set(Setting::Debug, 1, "SO_DEBUG")?;
        }
        if o.whole {
            // Whole packets, whatever the system knows about the path.
            set(Setting::Discovery, 3, "IP_MTU_DISCOVER")?;
        } else if LINUX {
            let _ = socket.set(Setting::Discovery, 0);
        }
        if !self.gateways.is_empty() && six {
            // IPV6_RTHDR of RFC 3542.
            let option = if LINUX { 57 } else { 51 };
            write(41, option, &self.gateways, "IPV6_RTHDR")?;
        } else if !self.gateways.is_empty() {
            socket.send_options(&self.gateways).map_err(call("IP_OPTIONS"))?;
        }
        Ok(())
    }

    /// A UDP socket for one port of the host.
    fn connected(&self, port: u16) -> Result<Socket, Stop> {
        let socket = Socket::of(self.target.is_ipv6(), self.protocol(), false).map_err(call("socket"))?;
        self.prepare(&socket)?;
        let mut target = self.target;
        target.set_port(port);
        socket.connect(target).map_err(call("connect"))?;
        Ok(socket)
    }

    pub fn heading(&self, out: &mut dyn Write) -> io::Result<()> {
        write!(out, "traceroute to ")?;
        out.write_all(self.o.host.as_encoded_bytes())?;
        let (last, size) = (self.o.last, self.size);
        writeln!(out, " ({}), {last} hops max, {size} byte packets", self.target.ip())?;
        out.flush()
    }

    /// Trace the route, and print a line for each hop.
    pub fn run(&mut self, out: &mut dyn Write) -> Result<(), Stop> {
        let o = self.o;
        let limits = Limits { wait: o.wait, here: o.here, near: o.near, queries: o.queries };
        let mut line = Line {
            names: o.names.then(HashMap::new),
            systems: o.systems.then(HashMap::new),
            out,
            last: None,
        };
        let mut end = usize::from(o.last - o.first + 1) * o.queries;
        let (mut head, mut pause) = (0, Instant::now());
        while head < end {
            while let Some(probe) = self.probes.get(head) {
                let answer = match &probe.state {
                    State::Under | State::Again => break,
                    State::Answered(answer) => Some(answer),
                    State::Lost => None,
                };
                if head % o.queries == 0 {
                    line.last = None;
                    write!(line.out, "{:2} ", head / o.queries + usize::from(o.first))?;
                }
                line.probe(answer)?;
                head += 1;
                if head % o.queries == 0 {
                    writeln!(line.out)?;
                    line.out.flush()?;
                }
                if head >= end {
                    return Ok(());
                }
            }
            let under = |probe: &&Probe| matches!(probe.state, State::Under);
            let mut count = self.probes[head.min(self.probes.len())..].iter().filter(under).count();
            while count < o.window && self.next() < end && Instant::now() >= pause {
                self.send(self.next())?;
                pause = Instant::now() + o.pause;
                count += 1;
                // An answer that is there already ends the trace before many probes are out.
                if self.next() % o.queries == 0 {
                    break;
                }
            }
            let full = count >= o.window || self.next() >= end;
            let limit = self.limit(head, &limits);
            let until = match limit {
                Some(limit) if full => limit,
                Some(limit) => limit.min(pause),
                None => pause,
            };
            self.receive(until.saturating_duration_since(Instant::now()))?;
            self.expire(head, &limits);
            let finals = self.probes.iter().position(
                |probe| matches!(&probe.state, State::Answered(answer) if answer.end),
            );
            if let Some(last) = finals {
                end = end.min((last / o.queries + 1) * o.queries);
            }
        }
        Ok(())
    }

    /// The number of the probe to send next.
    fn next(&self) -> usize {
        let again = self.probes.iter().position(|probe| matches!(probe.state, State::Again));
        again.unwrap_or(self.probes.len())
    }

    fn times(&self) -> Vec<Option<Duration>> {
        let time = |probe: &Probe| match &probe.state {
            State::Answered(answer) => Some(answer.time),
            _ => None,
        };
        self.probes.iter().map(time).collect()
    }

    /// When the probe that is printed next is lost, if it is on the way.
    fn limit(&self, head: usize, limits: &Limits) -> Option<Instant> {
        let probe = self.probes.get(head).filter(|probe| !matches!(probe.state, State::Again))?;
        Some(probe.at + limits.next(head, &self.times()))
    }

    fn expire(&mut self, head: usize, limits: &Limits) {
        let Some(first) = self.limit(head, limits) else {
            return;
        };
        let now = Instant::now();
        for (at, probe) in self.probes.iter_mut().enumerate().skip(head) {
            let limit = if at == head { first } else { probe.at + limits.wait };
            if matches!(probe.state, State::Under) && now >= limit {
                probe.state = State::Lost;
                (probe.socket, probe._port) = (None, None);
            }
        }
    }

    /// Send the probe with this number, counted from 0, again if it is there already.
    fn send(&mut self, number: usize) -> Result<(), Stop> {
        let o = self.o;
        let six = self.target.is_ipv6();
        let hops = o.first as usize + number / o.queries;
        let step = number as u16;
        let mut socket = None;
        let mut port = None;
        let sequence = self.sequence.wrapping_add(number as u32);
        let key = match o.method {
            Method::Ports | Method::Udp | Method::Lite => {
                let mut to = self.target.port();
                if o.method == Method::Ports {
                    to = to.wrapping_add(step);
                }
                let own = self.connected(to)?;
                let from = own.local_address().map_err(call("connect"))?.port();
                socket = Some(own);
                (from, to)
            }
            Method::Icmp => {
                let sequence = o.port.unwrap_or(1).wrapping_add(step);
                (self.identifier, sequence)
            }
            // The system knows neither ports of DCCP that it does not have, nor those of others.
            Method::Dccp if o.from_port != 0 => (o.from_port, self.target.port()),
            Method::Dccp => (0x8000 | (self.sequence as u16).wrapping_add(step), self.target.port()),
            Method::Raw => (0, step),
            Method::Tcp => {
                let mut from = o.from_port;
                if from == 0 {
                    let any = SocketAddr::new(self.own, 0);
                    let kept = bu_sys::socket::create(any, bu_sys::socket::Kind::Stream)
                        .map_err(call("socket"))?;
                    bu_sys::socket::set_local(kept.as_fd(), any).map_err(call("bind"))?;
                    let kept = std::net::TcpListener::from(kept);
                    from = kept.local_addr().map_err(call("bind"))?.port();
                    port = Some(kept.into());
                }
                (from, self.target.port())
            }
        };
        let mut fits = self.probes.get(number).and_then(|probe| probe.fits);
        let mut tries = 0;
        let (sent, state) = loop {
            let size = self.size - self.before;
            let data = match o.method {
                Method::Ports | Method::Udp | Method::Lite => filler(size - 8),
                Method::Raw => filler(size),
                Method::Icmp => packets::echo(six, key.0, key.1, size),
                Method::Tcp => {
                    packets::segment(self.own, self.target.ip(), key, sequence, &o.details.tcp)
                }
                Method::Dccp => {
                    packets::request(self.own, self.target.ip(), key, sequence, o.details.service)
                }
            };
            let Some(way) = socket.as_ref().or(self.shared.as_ref()) else {
                return Ok(());
            };
            way.set(Setting::UnicastHops, hops as i32).map_err(call("IP_TTL"))?;
            let sent = Sent::now();
            let error = match way.send(&data, None) {
                Ok(_) => break (sent, State::Under),
                Err(error) => error,
            };
            // EMSGSIZE: the packet is too big for the first link.
            if matches!(error.raw_os_error(), Some(90)) && LINUX {
                let mut found = None;
                while let Ok(Some(message)) = way.error(&mut self.buffer) {
                    found = message.local.or(found);
                }
                let size = found.unwrap_or(0) as usize;
                if o.mtu && size > self.before + 8 && size < self.size {
                    self.size = size;
                    fits = Some(size);
                    continue;
                }
                let mark = format!(" !F-{size}");
                let time = sent.elapsed(None);
                let note = String::new();
                break (sent, State::Answered(Answer { from: None, time, end: true, mark, note }));
            }
            // A send also reports an error that an earlier probe met.
            tries += 1;
            if tries > 3 || self.shared.is_none() {
                return Err(call("send")(error));
            }
        };
        if let Some(identifier) = self.shared.as_ref().and_then(Socket::identifier) {
            self.identifier = identifier;
        }
        let key = if o.method == Method::Icmp { (self.identifier, key.1) } else { key };
        let probe = Probe { state, at: Instant::now(), sent, key, socket, _port: port, fits };
        match self.probes.get_mut(number) {
            Some(old) => *old = probe,
            None => self.probes.push(probe),
        }
        Ok(())
    }

    /// Take the answers that are there, after at most this long.
    fn receive(&mut self, wait: Duration) -> Result<(), Stop> {
        let one = self.shared.is_some() || self.reports.is_some();
        let under = |probe: &Probe| matches!(probe.state, State::Under);
        let waiting: Vec<usize> = if one {
            Vec::new()
        } else {
            (0..self.probes.len()).filter(|at| under(&self.probes[*at])).collect()
        };
        let sockets: Vec<&Socket> = if one {
            self.shared.iter().chain(&self.reports).collect()
        } else {
            waiting.iter().filter_map(|at| self.probes[*at].socket.as_ref()).collect()
        };
        let mut fds: Vec<Ready> =
            sockets.iter().map(|socket| Ready::new(socket.as_fd(), true, false)).collect();
        match wait_ready(&mut fds, Some(wait)) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => return Ok(()),
            Err(error) => return Err(call("poll")(error)),
            Ok(_) => {}
        }
        let ready: Vec<bool> = fds.iter().map(|fd| fd.ready).collect();
        let mut found = Vec::new();
        let mut buffer = std::mem::take(&mut self.buffer);
        if one {
            for socket in self.shared.iter().chain(&self.reports) {
                self.shared_answers(socket, &mut buffer, &mut found);
            }
        } else {
            for at in waiting.iter().zip(&ready).filter(|(_, ready)| **ready).map(|(at, _)| *at) {
                let Some(socket) = &self.probes[at].socket else { continue };
                while let Ok(Some(message)) = socket.error(&mut buffer) {
                    // The data starts after the header of UDP.
                    let quote = &buffer[..message.size];
                    found.push(self.quoted(at, message, quote, self.before + 8));
                }
                // UDP that answers is the host, whatever it says.
                if let Ok(message) = socket.receive(&mut buffer) {
                    found.push(Found { at, message, note: String::new(), largest: None });
                }
            }
        }
        self.buffer = buffer;
        for found in found {
            self.answer(found);
        }
        Ok(())
    }

    /// An error about a probe, whose data is a packet without its first `start` bytes.
    fn quoted(&self, at: usize, message: Message, quote: &[u8], start: usize) -> Found {
        let note = Some(quote).filter(|_| self.o.extensions).and_then(|quote| extensions::of(quote, start));
        let header = quote.get(self.before.saturating_sub(start)..).unwrap_or_default();
        let largest = Some(header).filter(|_| self.o.details.changes).and_then(packets::largest_of);
        Found { at, message, note: note.unwrap_or_default(), largest }
    }

    /// The answers on a socket that several probes share.
    fn shared_answers(&self, socket: &Socket, data: &mut [u8], found: &mut Vec<Found>) {
        let six = self.target.is_ipv6();
        let method = self.o.method;
        // The probe that an error quotes, from the header after IP's on.
        let asked = |data: &[u8]| match method {
            Method::Icmp => self.find(packets::echoed(data, six, false)?),
            Method::Tcp => self.segment(packets::ports(data)?, Some(packets::sequence(data, false)?)),
            Method::Dccp => self.request(data),
            // One is on the way at a time.
            Method::Raw => self.latest(),
            _ => self.find(packets::ports(data)?),
        };
        while let Ok(Some(message)) = socket.error(data) {
            let quote = &data[..message.size];
            let whole = quote.get(usize::from(quote.first().map_or(0, |b| b & 15)) * 4..);
            let at = asked(quote).map(|at| (at, self.before));
            let at = at.or_else(|| Some((whole.and_then(asked)?, 0)));
            found.extend(at.map(|(at, start)| self.quoted(at, message, quote, start)));
        }
        // Other programs' answers come to a raw socket too, so there is an end to them.
        for _ in 0..1000 {
            let mut message = match socket.receive(data) {
                Ok(message) => message,
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => return,
                // An error that the queue had is told once more here.
                Err(_) => continue,
            };
            let data = &data[..message.size];
            let from_host = message.from.is_some_and(|from| from.ip() == self.target.ip());
            let answered = match method {
                Method::Icmp => packets::echoed(data, six, true).and_then(|key| self.find(key)),
                Method::Tcp => packets::acknowledged(data, self.o.details.tcp.flags)
                    .and_then(|(key, sequence)| self.segment(key, sequence)),
                Method::Dccp => packets::accepted(data)
                    .and_then(|(key, sequence)| self.segment(key, sequence)),
                Method::Raw if !std::ptr::eq(socket, self.reports.as_ref().unwrap_or(socket)) || LINUX => {
                    self.latest()
                }
                _ => None,
            };
            if let Some(at) = answered.filter(|_| from_host) {
                let shown = method == Method::Tcp && self.o.details.answer;
                let note = if shown { packets::described(data) } else { String::new() };
                found.push(Found { at, message, note, largest: None });
                continue;
            }
            if LINUX {
                continue;
            }
            // Elsewhere an error is a message like the others.
            let Some((error, protocol, quote)) = quoted(data, six) else { continue };
            let is_error = if six { error.kind < 128 } else { matches!(error.kind, 3 | 11 | 12) };
            if is_error && protocol == self.protocol() && error.target == self.target.ip() {
                if let Some(at) = asked(quote) {
                    message.trouble = Some(error);
                    // What the message quotes starts after its own header of 8 bytes.
                    found.push(self.quoted(at, message, &data[8..], 0));
                }
            }
        }
    }

    /// The probe on the way with these ports or numbers, the last one if several have them.
    fn find(&self, key: (u16, u16)) -> Option<usize> {
        self.probes
            .iter()
            .rposition(|probe| probe.key == key && matches!(probe.state, State::Under))
    }

    fn latest(&self) -> Option<usize> {
        self.probes.iter().rposition(|probe| matches!(probe.state, State::Under))
    }

    /// The TCP or DCCP probe on the way with this sequence number. With --sport the ports of all
    /// are the same, and an answer that is late must not count for the next one.
    fn segment(&self, key: (u16, u16), sequence: Option<u32>) -> Option<usize> {
        let Some(sequence) = sequence.filter(|_| self.o.from_port != 0) else {
            return self.find(key);
        };
        let at = sequence.wrapping_sub(self.sequence) as usize;
        let probe = self.probes.get(at)?;
        (probe.key == key && matches!(probe.state, State::Under)).then_some(at)
    }

    /// The DCCP probe that starts as DATA. A router need not quote more than 8 bytes of it, which
    /// are the ports and the checksum, and the number comes behind them.
    fn request(&self, data: &[u8]) -> Option<usize> {
        let key = packets::ports(data)?;
        let sequence = packets::sequence(data, true);
        if sequence.is_some() || self.o.from_port == 0 {
            return self.segment(key, sequence);
        }
        let ends = (self.own, self.target.ip());
        let numbers = (0..self.probes.len()).map(|at| self.sequence.wrapping_add(at as u32));
        match packets::request_of(data, ends, key, numbers, self.o.details.service) {
            Some(at) => self.segment(key, Some(self.sequence.wrapping_add(at as u32))),
            // Someone on the way has changed it, and only one is on the way at a time.
            None => self.find(key),
        }
    }

    fn answer(&mut self, Found { at, message, note, largest }: Found) {
        let six = self.target.is_ipv6();
        let probe = &mut self.probes[at];
        if !matches!(probe.state, State::Under) {
            return;
        }
        let time = probe.sent.elapsed(message.time);
        let (mut end, mut mark) = (true, String::new());
        if let Some(error) = &message.trouble {
            let size = packets::too_big(six, error).filter(|_| self.o.mtu);
            if let Some(size) = size.filter(|size| (self.before + 8..self.size).contains(size)) {
                self.size = size;
                // Its socket goes now, because the next one can need the same port.
                (probe.state, probe.socket, probe.fits) = (State::Again, None, Some(size));
                return;
            }
            (end, mark) = packets::meaning(six, error);
        } else if message.from.is_none() {
            return;
        }
        if let Some(left) = message.hops.filter(|_| self.o.back) {
            let back = packets::hops_back(left);
            if usize::from(back) != usize::from(self.o.first) + at / self.o.queries {
                mark = format!(" '-{back}'{mark}");
            }
        }
        if let Some(size) = probe.fits {
            mark = format!(" F={size}{mark}");
        }
        if let Some(largest) = largest.filter(|largest| *largest != self.largest) {
            self.largest = largest;
            mark = format!(" M={largest}{mark}");
        }
        let from = message.from.map(|from| from.ip());
        probe.state = State::Answered(Answer { from, time, end, mark, note });
        (probe.socket, probe._port) = (None, None);
    }
}
