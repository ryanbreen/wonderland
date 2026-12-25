//! The listeners, and the limit on connections that have not logged in yet.
use crate::{config::Startups, file::Config, patterns};
use std::{
    io::{self, PipeReader, Read, Write},
    net::{IpAddr, SocketAddr, SocketAddrV4, TcpListener, TcpStream},
    os::fd::AsFd,
    thread::sleep,
    time::Duration,
};

/// What a client reads whose connection is one too many.
const FULL: &[u8] = b"Not allowed at this time\r\n";

/// How many connections may wait without a login.
#[derive(Clone, Copy)]
pub struct Limits {
    pub startups: Startups,
    /// How many from one network of so many bits.
    pub source: Option<u32>,
    pub bits: u32,
}
impl Default for Limits {
    fn default() -> Self {
        Self {
            startups: Startups::DEFAULT,
            source: None,
            bits: 32,
        }
    }
}
impl Limits {
    pub fn new(config: &Config) -> Self {
        let source = config.given("persourcemaxstartups", None);
        let size = config.word("persourcenetblocksize", None);
        let bits = size.split(|b| *b == b':').next().unwrap_or_default();
        Self {
            startups: Startups::parse(config.word("maxstartups", None))
                .unwrap_or(Startups::DEFAULT),
            source: source.map(|_| config.number("persourcemaxstartups", None)),
            bits: std::str::from_utf8(bits)
                .ok()
                .and_then(|text| text.parse().ok())
                .unwrap_or(32),
        }
    }
}

/// Connections that have not logged in, each with the pipe that its process
/// holds until then.
pub struct Door {
    listeners: Vec<TcpListener>,
    waiting: Vec<Guest>,
    limits: Limits,
    /// The listener to serve first, so that a busy one leaves room.
    turn: usize,
}
struct Guest {
    pipe: PipeReader,
    peer: SocketAddrV4,
}
/// What ended a wait.
pub enum Event {
    Client(TcpStream, SocketAddrV4),
    /// The connection of this peer ended before a login.
    Gone(SocketAddrV4),
    /// Nothing within the time that the caller gave.
    Quiet,
}

impl Door {
    /// Listen on each address. One that cannot be had is reported, and is no
    /// reason to stop while another is left.
    pub fn open(addresses: &[SocketAddrV4], limits: Limits) -> Option<Self> {
        let mut listeners = Vec::new();
        for address in addresses {
            // Std's listener sets SO_REUSEADDR: a restarted server binds while
            // its predecessor's sessions, and connections in TIME_WAIT, still
            // use the port. A second listener is still refused.
            let bound = TcpListener::bind(address).and_then(|listener| {
                // A client can be gone again before it is accepted.
                listener.set_nonblocking(true).map(|()| listener)
            });
            match bound {
                Ok(listener) => listeners.push(listener),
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
            waiting: Vec::new(),
            limits,
            turn: 0,
        })
    }
    pub fn addresses(&self) -> impl Iterator<Item = SocketAddr> + '_ {
        self.listeners.iter().filter_map(|l| l.local_addr().ok())
    }
    /// Count a connection until its process writes to the pipe, or ends.
    pub fn count(&mut self, pipe: PipeReader, peer: SocketAddrV4) {
        self.waiting.push(Guest { pipe, peer });
    }
    /// The limit that a new connection of this peer is over.
    fn full(&self, peer: SocketAddrV4) -> Option<&'static str> {
        let limits = &self.limits;
        if limits.startups.refuse(self.waiting.len(), chance()) {
            return Some("MaxStartups");
        }
        let near = |guest: &&Guest| {
            let (one, other) = (IpAddr::V4(*guest.peer.ip()), IpAddr::V4(*peer.ip()));
            patterns::within(one, other, limits.bits)
        };
        let source = self.waiting.iter().filter(near).count();
        let over = |most| u32::try_from(source).unwrap_or(u32::MAX) >= most;
        limits
            .source
            .is_some_and(over)
            .then_some("PerSourceMaxStartups")
    }
    /// Wait for a client, for a connection that ended before its login, or for
    /// `timeout` milliseconds, without end when it is negative.
    pub fn next(&mut self, timeout: i32) -> io::Result<Event> {
        loop {
            let pipes = self.waiting.iter().map(|guest| guest.pipe.as_fd());
            let sockets = self.listeners.iter().map(AsFd::as_fd);
            let all: Vec<_> = pipes.chain(sockets).collect();
            let ready = match bu_sys::terminal::poll_inputs(&all, timeout) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                ready => ready?,
            };
            if !ready.contains(&true) {
                return Ok(Event::Quiet);
            }
            let (pipes, sockets) = ready.split_at(self.waiting.len());
            if let Some(at) = pipes.iter().position(|ready| *ready) {
                let mut guest = self.waiting.swap_remove(at);
                match guest.pipe.read(&mut [0]) {
                    Ok(1) => continue,
                    _ => return Ok(Event::Gone(guest.peer)),
                }
            }
            let count = self.listeners.len();
            let mut order = (0..count).map(|n| (n + self.turn) % count);
            let Some(at) = order.find(|&n| sockets[n]) else {
                continue;
            };
            self.turn = at + 1;
            let (mut client, peer) = match self.listeners[at].accept() {
                Ok((client, SocketAddr::V4(peer))) => (client, peer),
                Err(e) if e.kind() != io::ErrorKind::WouldBlock => {
                    bu_sys::eprintln!("sshd: accept: {}", bu_diag::file_error(&e));
                    // Too many open files do not go away at once.
                    sleep(Duration::from_millis(100));
                    continue;
                }
                _ => continue,
            };
            if let Some(limit) = self.full(peer) {
                if client.set_nonblocking(true).is_ok() {
                    let _ = client.write_all(FULL);
                }
                bu_sys::eprintln!(
                    "sshd: drop connection #{} from {peer}: {limit}",
                    self.waiting.len()
                );
                continue;
            }
            client.set_nonblocking(false)?;
            return Ok(Event::Client(client, peer));
        }
    }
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

    fn free() -> SocketAddrV4 {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        match listener.local_addr().unwrap() {
            SocketAddr::V4(address) => address,
            SocketAddr::V6(_) => unreachable!(),
        }
    }
    fn client(door: &mut Door) -> SocketAddrV4 {
        match door.next(5000).unwrap() {
            Event::Client(_, peer) => peer,
            _ => panic!("no client"),
        }
    }
    fn dial(to: SocketAddrV4) -> (TcpStream, SocketAddrV4) {
        let stream = TcpStream::connect(to).unwrap();
        let own = stream.local_addr().unwrap().to_string().parse().unwrap();
        (stream, own)
    }

    #[test]
    fn every_address_listens_and_a_taken_one_is_left_out() {
        let taken = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let busy = taken.local_addr().unwrap().to_string().parse().unwrap();
        let (one, two) = (free(), free());
        let mut door = Door::open(&[one, busy, two], Limits::default()).unwrap();
        for to in [two, one, two] {
            let (_stream, own) = dial(to);
            assert_eq!(client(&mut door), own);
        }
        assert!(matches!(door.next(0).unwrap(), Event::Quiet));
        assert!(Door::open(&[busy], Limits::default()).is_none());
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
        let mut door = Door::open(&[to], limit).unwrap();
        let (_first, own) = dial(to);
        assert_eq!(client(&mut door), own);
        let (pipe, mut login) = io::pipe().unwrap();
        door.count(pipe, own);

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
        let (pipe, login) = io::pipe().unwrap();
        door.count(pipe, own);
        drop(login);
        assert!(matches!(door.next(5000).unwrap(), Event::Gone(peer) if peer == own));
        let (_fourth, own) = dial(to);
        assert_eq!(client(&mut door), own);
    }
    #[test]
    fn one_source_can_be_limited_on_its_own() {
        let mut config = Config::default();
        let text = b"PerSourceMaxStartups 2\nPerSourceNetBlockSize 24\nMaxStartups 9";
        config.file(b"c", text).unwrap();
        let mut door = Door::open(&[free()], Limits::new(&config)).unwrap();
        let peer = |text: &str| -> SocketAddrV4 { text.parse().unwrap() };
        let mut kept = Vec::new();
        for guest in ["10.0.0.1:5", "10.0.0.2:5", "10.0.1.1:5"] {
            assert_eq!(door.full(peer(guest)), None);
            let (pipe, login) = io::pipe().unwrap();
            door.count(pipe, peer(guest));
            kept.push(login);
        }
        let over = Some("PerSourceMaxStartups");
        assert_eq!(door.full(peer("10.0.0.3:5")), over);
        assert_eq!(door.full(peer("10.0.1.3:5")), None);
        door.limits.source = Some(0);
        assert_eq!(door.full(peer("9.9.9.9:5")), over);
    }
}
