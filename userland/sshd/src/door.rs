//! The listeners, and the limit on connections that have not logged in yet.
use crate::{config::Startups, file::Config, patterns, penalty::Penalties};
use bu_sys::socket::{self, Kind, Setting};
use std::{
    io::{self, PipeReader, Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    os::fd::AsFd,
    thread::sleep,
    time::{Duration, Instant},
};

/// What a client reads whose connection is one too many.
const FULL: &[u8] = b"Not allowed at this time\r\n";

/// How many connections may wait without a login.
#[derive(Clone, Copy)]
pub struct Limits {
    pub startups: Startups,
    /// How many from one network of so many bits, for IPv4 and for IPv6.
    pub source: Option<u32>,
    pub bits: [u32; 2],
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            startups: Startups::DEFAULT,
            source: None,
            bits: [32, 128],
        }
    }
}
impl Limits {
    pub fn new(config: &Config) -> Self {
        let source = config.given("persourcemaxstartups", None);
        let size = config.word("persourcenetblocksize", None);
        let mut bits = size.split(|b| *b == b':').map(std::str::from_utf8);
        let mut bits = |most| {
            let bits = bits.next().and_then(Result::ok);
            bits.and_then(|text| text.parse().ok()).unwrap_or(most)
        };
        Self {
            startups: Startups::parse(config.word("maxstartups", None))
                .unwrap_or(Startups::DEFAULT),
            source: source.map(|_| config.number("persourcemaxstartups", None)),
            bits: [bits(32), bits(128)],
        }
    }
}

/// The connections, each with the pipe that its process holds until it ends.
pub struct Door {
    listeners: Vec<TcpListener>,
    guests: Vec<Guest>,
    limits: Limits,
    pub penalties: Option<Penalties>,
    /// The listener to serve first, so that a busy one leaves room.
    turn: usize,
}
pub struct Guest {
    pipe: PipeReader,
    pub peer: SocketAddr,
    pub pid: i32,
    /// Whether a user has logged in.
    pub known: bool,
}
/// What ended a wait.
pub enum Event {
    Client(TcpStream, SocketAddr),
    /// The process of this connection has ended, or is about to.
    Over(Guest),
    /// Nothing within the time that the caller gave.
    Quiet,
}

impl Door {
    /// Listen on each address. One that cannot be had is reported, and is no
    /// reason to stop while another is left. When they are only all there could be, a family that
    /// the system does not have is nothing to report.
    pub fn open(addresses: &[SocketAddr], anywhere: bool, limits: Limits) -> Option<Self> {
        let mut listeners = Vec::new();
        for &address in addresses {
            let bound = listen(address, 128);
            match bound {
                Ok(listener) => listeners.push(listener),
                Err(_) if anywhere && address.is_ipv6() => {}
                Err(e) => bu_sys::eprintln!(
                    "sshd: Bind to port {} on {} failed: {}.",
                    address.port(),
                    address.ip(),
                    bu_diag::file_error(&e)
                ),
            }
        }
        (!listeners.is_empty()).then_some(Self {
            listeners,
            guests: Vec::new(),
            limits,
            penalties: None,
            turn: 0,
        })
    }
    pub fn addresses(&self) -> impl Iterator<Item = SocketAddr> + '_ {
        self.listeners.iter().filter_map(|l| l.local_addr().ok())
    }
    /// Keep a connection until its process ends. It counts as one without a login until that
    /// writes to the pipe.
    pub fn count(&mut self, pipe: PipeReader, peer: SocketAddr, pid: i32) {
        self.guests.push(Guest {
            pipe,
            peer,
            pid,
            known: false,
        });
    }
    fn waiting(&self) -> impl Iterator<Item = &Guest> {
        self.guests.iter().filter(|guest| !guest.known)
    }
    /// The limit that a new connection of this peer is over.
    fn full(&self, peer: SocketAddr) -> Option<&'static str> {
        let limits = &self.limits;
        if limits.startups.refuse(self.waiting().count(), chance()) {
            return Some("MaxStartups");
        }
        let near = |guest: &&Guest| {
            let bits = limits.bits[usize::from(peer.is_ipv6())];
            patterns::within(guest.peer.ip(), peer.ip(), bits)
        };
        let source = self.waiting().filter(near).count();
        let over = |most| u32::try_from(source).unwrap_or(u32::MAX) >= most;
        limits
            .source
            .is_some_and(over)
            .then_some("PerSourceMaxStartups")
    }
    /// Wait for a client, for the end of a connection, or for `timeout` milliseconds, without end
    /// when it is negative.
    pub fn next(&mut self, timeout: i32) -> io::Result<Event> {
        loop {
            let pipes = self.guests.iter().map(|guest| guest.pipe.as_fd());
            let sockets = self.listeners.iter().map(AsFd::as_fd);
            let all: Vec<_> = pipes.chain(sockets).collect();
            let ready = match bu_sys::terminal::poll_inputs(&all, timeout) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                ready => ready?,
            };
            if !ready.contains(&true) {
                return Ok(Event::Quiet);
            }
            let (pipes, sockets) = ready.split_at(self.guests.len());
            if let Some(at) = pipes.iter().position(|ready| *ready) {
                match self.guests[at].pipe.read(&mut [0]) {
                    Ok(1) => self.guests[at].known = true,
                    _ => return Ok(Event::Over(self.guests.swap_remove(at))),
                }
                continue;
            }
            let count = self.listeners.len();
            let mut order = (0..count).map(|n| (n + self.turn) % count);
            let Some(at) = order.find(|&n| sockets[n]) else {
                continue;
            };
            self.turn = at + 1;
            let (mut client, peer) = match self.listeners[at].accept() {
                Ok(ends) => ends,
                Err(e) if e.kind() != io::ErrorKind::WouldBlock => {
                    bu_sys::eprintln!("sshd: accept: {}", bu_diag::file_error(&e));
                    // Too many open files do not go away at once.
                    sleep(Duration::from_millis(100));
                    continue;
                }
                _ => continue,
            };
            let penalty = self.penalties.as_mut();
            let penalty = penalty.and_then(|all| all.refusal(peer.ip(), Instant::now()));
            let why = match penalty {
                Some(cause) => format!("penalty for {cause}"),
                None => match self.full(peer) {
                    Some(limit) => {
                        if client.set_nonblocking(true).is_ok() {
                            let _ = client.write_all(FULL);
                        }
                        limit.into()
                    }
                    None => {
                        client.set_nonblocking(false)?;
                        return Ok(Event::Client(client, peer));
                    }
                },
            };
            let waiting = self.waiting().count();
            bu_sys::eprintln!("sshd: drop connection #{waiting} from {peer}: {why}");
        }
    }
}
/// A listener that does not wait. One for IPv6 leaves IPv4 to its own.
pub fn listen(address: SocketAddr, backlog: i32) -> io::Result<TcpListener> {
    let socket = socket::create(address, Kind::Stream)?;
    // A restarted server binds while its predecessor's sessions, and connections in TIME_WAIT,
    // still use the port. A second listener is still refused.
    socket::set(socket.as_fd(), Setting::ReuseAddress, 1)?;
    if address.is_ipv6() {
        socket::set(socket.as_fd(), Setting::OnlySix, 1)?;
    }
    socket::set_local(socket.as_fd(), address)?;
    socket::set_listening(socket.as_fd(), backlog)?;
    let socket = TcpListener::from(socket);
    // A client can be gone again before it is accepted.
    socket.set_nonblocking(true).map(|()| socket)
}
/// A number below 100. Without a random one, a connection that might be
/// dropped is.
fn chance() -> u32 {
    let mut bytes = [0; 4];
    match bu_sys::random_bytes(&mut bytes) {
        Ok(4) => u32::from_ne_bytes(bytes) % 100,
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::Ipv4Addr;

    fn free() -> SocketAddr {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        listener.local_addr().unwrap()
    }
    fn client(door: &mut Door) -> SocketAddr {
        match door.next(5000).unwrap() {
            Event::Client(_, peer) => peer,
            _ => panic!("no client"),
        }
    }
    fn dial(to: SocketAddr) -> (TcpStream, SocketAddr) {
        let stream = TcpStream::connect(to).unwrap();
        let own = stream.local_addr().unwrap().to_string().parse().unwrap();
        (stream, own)
    }

    #[test]
    fn every_address_listens_and_a_taken_one_is_left_out() {
        let taken = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let busy = taken.local_addr().unwrap().to_string().parse().unwrap();
        let (one, two) = (free(), free());
        let mut door = Door::open(&[one, busy, two], false, Limits::default()).unwrap();
        for to in [two, one, two] {
            let (_stream, own) = dial(to);
            assert_eq!(client(&mut door), own);
        }
        assert!(matches!(door.next(0).unwrap(), Event::Quiet));
        assert!(Door::open(&[busy], false, Limits::default()).is_none());
    }

    #[test]
    fn connections_without_a_login_are_limited() {
        let to = free();
        let limit = Limits {
            startups: Startups {
                start: 1,
                rate: 100,
                full: 1,
            },
            ..Limits::default()
        };
        let mut door = Door::open(&[to], false, limit).unwrap();
        let (_first, own) = dial(to);
        assert_eq!(client(&mut door), own);
        let (pipe, mut login) = io::pipe().unwrap();
        door.count(pipe, own, 1);

        let (mut second, _) = dial(to);
        assert!(matches!(door.next(200).unwrap(), Event::Quiet));
        let mut said = Vec::new();
        second.read_to_end(&mut said).unwrap();
        assert_eq!(said, FULL);

        // A login makes room.
        login.write_all(&[1]).unwrap();
        let (_third, own) = dial(to);
        assert_eq!(client(&mut door), own);

        // So does a process that ends without one.
        let (pipe, end) = io::pipe().unwrap();
        door.count(pipe, own, 2);
        drop(end);
        let over = door.next(5000).unwrap();
        assert!(matches!(over, Event::Over(guest) if (guest.pid, guest.known) == (2, false)));
        let (_fourth, own) = dial(to);
        assert_eq!(client(&mut door), own);

        // The end of a connection is news after its login too.
        drop(login);
        let over = door.next(5000).unwrap();
        assert!(matches!(over, Event::Over(guest) if (guest.pid, guest.known) == (1, true)));
    }
    #[test]
    fn one_source_can_be_limited_on_its_own() {
        let mut config = Config::default();
        let text = b"PerSourceMaxStartups 2\nPerSourceNetBlockSize 24:64\nMaxStartups 9";
        config.file(b"c", text).unwrap();
        let mut door = Door::open(&[free()], false, Limits::new(&config)).unwrap();
        let peer = |text: &str| -> SocketAddr { text.parse().unwrap() };
        let mut kept = Vec::new();
        let six = ["[2001:db8::1]:5", "[2001:db8::2]:5"];
        for guest in ["10.0.0.1:5", "10.0.0.2:5", "10.0.1.1:5"]
            .into_iter()
            .chain(six)
        {
            assert_eq!(door.full(peer(guest)), None);
            let (pipe, login) = io::pipe().unwrap();
            door.count(pipe, peer(guest), 1);
            kept.push(login);
        }
        let over = Some("PerSourceMaxStartups");
        assert_eq!(door.full(peer("10.0.0.3:5")), over);
        assert_eq!(door.full(peer("10.0.1.3:5")), None);
        assert_eq!(door.full(peer("[2001:db8::3]:5")), over);
        assert_eq!(door.full(peer("[2001:db8:0:1::3]:5")), None);
        door.limits.source = Some(0);
        assert_eq!(door.full(peer("9.9.9.9:5")), over);
    }
}
