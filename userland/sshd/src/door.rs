//! The listeners, and the limit on connections that have not logged in yet.
use crate::{
    config::Startups,
    file::Config,
    journal::{fault, note},
    patterns,
    penalty::Penalties,
};
use bu_sys::{
    handlers::caught,
    shell::wait,
    signal::{SIGCHLD, SIGHUP, SIGQUIT, SIGTERM},
    socket::{self, Kind, Setting},
};
use std::{
    collections::HashMap,
    io::{self, PipeReader, Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    os::fd::{AsFd, AsRawFd, OwnedFd},
    process::ExitStatus,
    thread::sleep,
    time::{Duration, Instant},
};

/// What a client reads whose connection is one too many.
const FULL: &[u8] = b"Not allowed at this time\r\n";
/// How soon to look again for the end of a connection, in milliseconds, for a signal that came
/// just before the wait began.
const LATER: i32 = 10_000;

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

/// The connections. One without a login has a pipe that its process holds until it ends. There can
/// be any number with one, so these have no open file here, and SIGCHLD tells that one ended.
pub struct Door {
    listeners: Vec<TcpListener>,
    guests: Vec<Guest>,
    users: HashMap<i32, SocketAddr>,
    ended: Vec<End>,
    /// How many times SIGCHLD had come when all users were looked at.
    seen: u32,
    /// The same of SIGHUP, when the server could not start itself again and went on.
    stayed: u32,
    limits: Limits,
    pub penalties: Option<Penalties>,
    /// Whether other children can end here: the connections from before the server started itself
    /// again.
    pub heir: bool,
    /// The listener to serve first, so that a busy one leaves room.
    turn: usize,
}
struct Guest {
    pipe: PipeReader,
    peer: SocketAddr,
    pid: i32,
    /// How it ended, when `inherit` was told before its pipe was read.
    status: Option<ExitStatus>,
}
/// A connection whose process has ended.
pub struct End {
    pub peer: SocketAddr,
    /// Whether a user had logged in.
    pub known: bool,
    pub status: Option<ExitStatus>,
}
/// What ended a wait.
pub enum Event {
    Client(TcpStream, SocketAddr),
    Over(End),
    /// Nothing within the time that the caller gave.
    Quiet,
    /// One of `ENDS` has come.
    Stop(i32),
}
/// The signals that end the server, or start it again.
pub const ENDS: [i32; 3] = [SIGTERM, SIGQUIT, SIGHUP];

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
                Err(e) => fault!(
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
            users: HashMap::new(),
            ended: Vec::new(),
            seen: 0,
            stayed: 0,
            limits,
            penalties: None,
            heir: false,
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
            status: None,
        });
    }
    /// The connections without a login, for the program that takes the place of this one in this
    /// process. Their pipes stay open for it.
    pub fn hand_over(&self) -> String {
        let words = self.guests.iter().filter_map(|guest| {
            let pipe = guest.pipe.as_raw_fd();
            bu_sys::launch::inherit(pipe, false).ok()?;
            Some(format!(" {pipe},{},{}", guest.pid, guest.peer))
        });
        words.collect()
    }
    /// Take them over from the one before.
    pub fn take_over(&mut self, words: &str) {
        for word in words.split_whitespace() {
            let mut parts = word.splitn(3, ',');
            let mut number = || parts.next()?.parse::<i32>().ok();
            let (Some(pipe), Some(pid)) = (number(), number()) else {
                continue;
            };
            let peer = parts.next().and_then(|peer| peer.parse().ok());
            // The copy closes when a connection starts a program.
            if let (Some(peer), Ok(own)) = (peer, bu_sys::shell::duplicate_number(pipe)) {
                bu_sys::shell::close(pipe);
                self.count(own.into(), peer, pid);
            }
        }
    }
    /// Go on after `hand_over`, because no other program came. The signals so far were for that.
    pub fn stay(&mut self, hangups: u32) {
        self.stayed = hangups;
        for guest in &self.guests {
            let _ = bu_sys::launch::inherit(guest.pipe.as_raw_fd(), true);
        }
    }
    /// Stop listening. The connections go on, and another server can have the addresses.
    #[cfg(any(test, target_os = "breenix"))]
    pub fn close(&mut self) {
        self.listeners.clear();
    }
    #[cfg(any(test, target_os = "breenix"))]
    pub fn closed(&self) -> bool {
        self.listeners.is_empty()
    }
    /// The processes of all connections that have not ended.
    #[cfg(target_os = "breenix")]
    pub fn processes(&self) -> impl Iterator<Item = i32> + '_ {
        let guests = self.guests.iter().map(|guest| guest.pid);
        guests.chain(self.users.keys().copied())
    }
    /// Look which users have gone.
    fn look(&mut self) {
        self.seen = caught(SIGCHLD);
        let ended = &mut self.ended;
        self.users.retain(|&pid, &mut peer| {
            let status = match status(pid, false) {
                Err(Runs) => return true,
                Ok(status) => status,
            };
            ended.push(End {
                peer,
                known: true,
                status,
            });
            false
        });
        if self.heir {
            self.inherit();
        }
    }
    /// Take the statuses of all other children too, so that no process stays because of them.
    fn inherit(&mut self) {
        while let Ok(Some((pid, status))) = wait(-1, false, false) {
            let status = Some(status);
            if let Some(guest) = self.guests.iter_mut().find(|guest| guest.pid == pid) {
                guest.status = status;
            } else if let Some(peer) = self.users.remove(&pid) {
                self.ended.push(End {
                    peer,
                    known: true,
                    status,
                });
            }
        }
    }
    /// The limit that a new connection of this peer is over.
    fn full(&self, peer: SocketAddr) -> Option<&'static str> {
        let limits = &self.limits;
        if limits.startups.refuse(self.guests.len(), chance()) {
            return Some("MaxStartups");
        }
        let near = |guest: &&Guest| {
            let bits = limits.bits[usize::from(peer.is_ipv6())];
            patterns::within(guest.peer.ip(), peer.ip(), bits)
        };
        let source = self.guests.iter().filter(near).count();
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
            let known = |end| if end == SIGHUP { self.stayed } else { 0 };
            if let Some(end) = ENDS.into_iter().find(|&end| caught(end) != known(end)) {
                return Ok(Event::Stop(end));
            }
            if self.seen != caught(SIGCHLD) {
                self.look();
            }
            if let Some(end) = self.ended.pop() {
                return Ok(Event::Over(end));
            }
            // A signal can come right before the wait, which does not see it then.
            let looks = timeout < 0;
            let pipes = self.guests.iter().map(|guest| guest.pipe.as_fd());
            let sockets = self.listeners.iter().map(AsFd::as_fd);
            let all: Vec<_> = pipes.chain(sockets).collect();
            if let (true, Ok(time)) = (all.is_empty(), u64::try_from(timeout)) {
                // After `close`, with only users left, whose ends the next call sees.
                sleep(Duration::from_millis(time));
                return Ok(Event::Quiet);
            }
            let ready =
                match bu_sys::terminal::poll_inputs(&all, if looks { LATER } else { timeout }) {
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    ready => ready?,
                };
            if !ready.contains(&true) {
                if looks {
                    self.look();
                    continue;
                }
                return Ok(Event::Quiet);
            }
            let (pipes, sockets) = ready.split_at(self.guests.len());
            if let Some(at) = pipes.iter().position(|ready| *ready) {
                let mut guest = self.guests.swap_remove(at);
                if let Ok(1) = guest.pipe.read(&mut [0]) {
                    self.users.insert(guest.pid, guest.peer);
                    // It can have ended before this.
                    self.look();
                    continue;
                }
                return Ok(Event::Over(End {
                    peer: guest.peer,
                    known: false,
                    status: guest
                        .status
                        .or_else(|| status(guest.pid, true).unwrap_or(None)),
                }));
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
                    fault!("sshd: accept: {}", bu_diag::file_error(&e));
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
            let waiting = self.guests.len();
            note!("sshd: drop connection #{waiting} from {peer}: {why}");
        }
    }
}
/// A process has not ended yet.
struct Runs;
/// How a process ended, if anyone can tell. With `hang`, wait until it has.
fn status(pid: i32, hang: bool) -> Result<Option<ExitStatus>, Runs> {
    loop {
        return match wait(pid, hang, false) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Ok(None) => Err(Runs),
            Ok(Some((_, status))) => Ok(Some(status)),
            Err(_) => Ok(None),
        };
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
/// Take a port so that nobody else can listen there, without doing that here.
pub fn hold(address: SocketAddr) -> io::Result<OwnedFd> {
    let socket = socket::create(address, Kind::Stream)?;
    if address.is_ipv6() {
        socket::set(socket.as_fd(), Setting::OnlySix, 1)?;
    }
    // With ReuseAddress, Linux would let another program have the port too.
    socket::set_local(socket.as_fd(), address)?;
    Ok(socket)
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
    use std::net::{IpAddr, Ipv4Addr};

    #[test]
    fn nobody_listens_at_a_port_that_is_held() {
        let held = TcpListener::from(hold(FREE).unwrap());
        let there = held.local_addr().unwrap();
        assert_eq!(
            listen(there, 1).unwrap_err().kind(),
            io::ErrorKind::AddrInUse
        );
        drop(held);
        soon(|| listen(there, 1).is_ok());
    }
    /// Wait for what comes once a socket is closed: a program that another test starts at this
    /// moment has the socket too until it runs.
    fn soon(mut done: impl FnMut() -> bool) {
        let end = Instant::now() + Duration::from_secs(20);
        while !done() {
            assert!(Instant::now() < end);
            sleep(Duration::from_millis(1));
        }
    }

    /// Any port that is free.
    const FREE: SocketAddr = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0);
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
        let mut door = Door::open(&[FREE, busy, FREE], false, Limits::default()).unwrap();
        let ports: Vec<_> = door.addresses().collect();
        let [one, two] = ports[..] else {
            panic!("{ports:?}");
        };
        for to in [two, one, two] {
            let (_stream, own) = dial(to);
            assert_eq!(client(&mut door), own);
        }
        assert!(matches!(door.next(0).unwrap(), Event::Quiet));
        assert!(Door::open(&[busy], false, Limits::default()).is_none());
    }

    #[test]
    fn a_closed_door_leaves_its_address_and_keeps_its_connections() {
        let mut door = Door::open(&[FREE], false, Limits::default()).unwrap();
        let to = door.addresses().next().unwrap();
        let (_stream, own) = dial(to);
        assert_eq!(client(&mut door), own);
        let (pipe, mut login) = io::pipe().unwrap();
        let (input, stay) = io::pipe().unwrap();
        let mut child = std::process::Command::new("cat");
        let child = child.stdin(input).spawn().unwrap();
        door.count(pipe, own, child.id() as i32);
        assert!(!door.closed());
        door.close();
        assert!(door.closed());
        soon(|| TcpStream::connect(to).is_err());
        let next = Door::open(&[to], false, Limits::default());
        assert!(next.is_some());
        // With a pipe to wait for, and then with nothing.
        assert!(matches!(door.next(1).unwrap(), Event::Quiet));
        login.write_all(&[1]).unwrap();
        for _ in 0..2 {
            assert!(matches!(door.next(1).unwrap(), Event::Quiet));
        }
        assert_eq!(door.users.len(), 1);
        drop(stay);
        while door.ended.is_empty() {
            sleep(Duration::from_millis(1));
            door.look();
        }
        assert!(matches!(door.next(1).unwrap(), Event::Over(end) if end.known));
    }

    #[test]
    fn connections_without_a_login_are_limited() {
        let limit = Limits {
            startups: Startups {
                start: 1,
                rate: 100,
                full: 1,
            },
            ..Limits::default()
        };
        let mut door = Door::open(&[FREE], false, limit).unwrap();
        let to = door.addresses().next().unwrap();
        let (_first, own) = dial(to);
        assert_eq!(client(&mut door), own);
        let (pipe, mut login) = io::pipe().unwrap();
        // It runs until its input ends.
        let (input, stay) = io::pipe().unwrap();
        let mut child = std::process::Command::new("cat");
        let child = child.stdin(input).spawn().unwrap();
        door.count(pipe, own, child.id() as i32);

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
        assert!(matches!(over, Event::Over(end) if (end.peer, end.known) == (own, false)));
        let (_fourth, own) = dial(to);
        assert_eq!(client(&mut door), own);

        // The end of a connection is news after its login too, when no pipe can tell it.
        assert!(login.write_all(&[1]).is_err());
        drop(stay);
        while door.ended.is_empty() {
            sleep(Duration::from_millis(1));
            door.look();
        }
        let Event::Over(end) = door.next(5000).unwrap() else {
            panic!("not over");
        };
        assert!(end.known && end.status.is_some_and(|status| status.success()));
    }
    #[test]
    fn connections_without_a_login_count_after_a_new_start() {
        let mut config = Config::default();
        let text = b"PerSourceMaxStartups 1\nMaxStartups 2:100:2";
        config.file(b"c", text).unwrap();
        let open = || Door::open(&[FREE], false, Limits::new(&config)).unwrap();
        let peers: [SocketAddr; 3] =
            ["10.0.0.1:5", "[fe80::1%3]:6", "10.0.0.2:7"].map(|text| text.parse().unwrap());
        let (mut before, mut after) = (open(), open());
        let mut logins = Vec::new();
        for (peer, pid) in peers.into_iter().zip([1, 2]) {
            let (pipe, login) = io::pipe().unwrap();
            before.count(pipe, peer, pid);
            logins.push(login);
        }
        after.take_over(&before.hand_over());
        // As after an exec, nobody has the old numbers.
        std::mem::forget(before);
        assert_eq!(after.full(peers[2]), Some("MaxStartups"));
        assert_eq!(after.guests[1].peer, peers[1]);
        // One that ends makes room, and the other still counts for its address.
        logins.pop();
        let over = after.next(5000).unwrap();
        assert!(matches!(over, Event::Over(end) if end.peer == peers[1] && !end.known));
        assert_eq!(after.full(peers[2]), None);
        assert_eq!(after.full(peers[0]), Some("PerSourceMaxStartups"));
        // A login still tells of itself.
        logins[0].write_all(&[1]).unwrap();
        assert!(matches!(
            after.next(1).unwrap(),
            Event::Quiet | Event::Over(_)
        ));
        assert_eq!(after.full(peers[0]), None);
    }
    #[test]
    fn one_source_can_be_limited_on_its_own() {
        let mut config = Config::default();
        let text = b"PerSourceMaxStartups 2\nPerSourceNetBlockSize 24:64\nMaxStartups 9";
        config.file(b"c", text).unwrap();
        let mut door = Door::open(&[FREE], false, Limits::new(&config)).unwrap();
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
