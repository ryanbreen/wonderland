//! The listeners, and the limit on connections that have not logged in yet.
use crate::config::Startups;
use std::{
    io::{self, PipeReader, Read, Write},
    net::{SocketAddr, SocketAddrV4, TcpListener, TcpStream},
    os::fd::AsFd,
    thread::sleep,
    time::Duration,
};

/// What a client reads whose connection is one too many.
const FULL: &[u8] = b"Not allowed at this time\r\n";

/// Connections that have not logged in, each with the pipe that its process
/// holds until then.
pub struct Door {
    listeners: Vec<TcpListener>,
    waiting: Vec<Guest>,
    startups: Startups,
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
    pub fn open(addresses: &[SocketAddrV4], startups: Startups) -> Option<Self> {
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
                Err(e) => eprintln!(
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
            startups,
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
                    eprintln!("sshd: accept: {}", bu_diag::file_error(&e));
                    // Too many open files do not go away at once.
                    sleep(Duration::from_millis(100));
                    continue;
                }
                _ => continue,
            };
            if self.startups.refuse(self.waiting.len(), chance()) {
                if client.set_nonblocking(true).is_ok() {
                    let _ = client.write_all(FULL);
                }
                eprintln!(
                    "sshd: drop connection #{} from {peer}: MaxStartups",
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
        let mut door = Door::open(&[one, busy, two], Startups::DEFAULT).unwrap();
        for to in [two, one, two] {
            let (_stream, own) = dial(to);
            assert_eq!(client(&mut door), own);
        }
        assert!(matches!(door.next(0).unwrap(), Event::Quiet));
        assert!(Door::open(&[busy], Startups::DEFAULT).is_none());
    }

    #[test]
    fn connections_without_a_login_are_limited() {
        let to = free();
        let limit = Startups {
            start: 1,
            rate: 100,
            full: 1,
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
}
