//! Connections with the names /inet/tcp/LPORT/HOST/RPORT and /inet/udp/LPORT/HOST/RPORT, where
//! /inet4 and /inet6 choose the kind of address, and the host 0 waits for one that connects.
use super::{streams::readable, value::prefix, OsStr, OsStrExt};
use bu_inet::Family;
use std::{
    cell::RefCell,
    io::{self, Read, Write},
    net::{Ipv4Addr, Ipv6Addr, Shutdown, SocketAddr, TcpListener, TcpStream, UdpSocket},
    rc::Rc,
    time::{Duration, Instant},
};

/// The parts of the name of a connection.
struct Name<'a> {
    family: Family,
    udp: bool,
    local: &'a [u8],
    host: &'a [u8],
    remote: &'a [u8],
}

impl<'a> Name<'a> {
    fn new(path: &'a [u8]) -> Option<Self> {
        let mut parts = path.strip_prefix(b"/")?.split(|&b| b == b'/');
        let family = match parts.next()? {
            b"inet" => Family::Any,
            b"inet4" => Family::V4,
            b"inet6" => Family::V6,
            _ => return None,
        };
        let udp = match parts.next()? {
            b"tcp" => false,
            b"udp" => true,
            _ => return None,
        };
        let mut part = || parts.next().filter(|part| !part.is_empty());
        let (local, host, remote) = (part()?, part()?, part()?);
        parts.next().is_none().then_some(Self {
            family,
            udp,
            local,
            host,
            remote,
        })
    }
}

/// Whether PATH is the name of a connection. Others are files and commands.
pub(super) fn named(path: &[u8]) -> bool {
    Name::new(path).is_some()
}

/// An open connection. Its input and its output share it.
#[derive(Clone)]
pub(super) struct Link(Rc<RefCell<Socket>>);

enum Socket {
    /// Nobody has connected yet.
    Door(TcpListener),
    Tcp(TcpStream),
    Udp {
        socket: UdpSocket,
        /// Whether there is another side. For one that waits, the first datagram tells who it is.
        known: bool,
        /// That datagram, if it is still to be read.
        first: Option<Vec<u8>>,
    },
}

impl Socket {
    /// Wait for the other side to connect, or for its first datagram.
    fn meet(&mut self) -> io::Result<()> {
        match self {
            Self::Door(door) => *self = Self::Tcp(door.accept()?.0),
            Self::Udp {
                socket,
                known,
                first,
            } if !*known => {
                let mut data = vec![0; DATAGRAM];
                let (len, from) = socket.recv_from(&mut data)?;
                socket.connect(from)?;
                data.truncate(len);
                // One that only says who is there is not the end of what comes.
                (*known, *first) = (true, (len > 0).then_some(data));
            }
            _ => {}
        }
        Ok(())
    }
}

/// The longest datagram.
pub(super) const DATAGRAM: usize = 64 * 1024;

impl Link {
    /// Connect as PATH says. A connection that fails is tried again as the environment says.
    pub(super) fn open(path: &[u8]) -> io::Result<Self> {
        let name = Name::new(path).ok_or(io::ErrorKind::InvalidInput)?;
        let proto: &[u8] = if name.udp { b"udp" } else { b"tcp" };
        let local = bu_inet::service(name.local, proto)?;
        if name.host == b"0" {
            let here = any(name.family == Family::V6, local);
            return Ok(match name.udp {
                true => Self::datagrams(UdpSocket::bind(here)?, false),
                false => Self::new(Socket::Door(TcpListener::bind(here)?)),
            });
        }
        let remote = bu_inet::service(name.remote, proto)?;
        let addresses = bu_inet::endpoints_of(name.host, remote, name.family)
            .map_err(|e| io::Error::other(bu_inet::lookup_reason(&e)))?;
        let setting = |name| {
            let text = std::env::var_os(OsStr::from_bytes(name))?;
            Some(prefix(text.as_bytes()))
        };
        let tries = match setting(b"GAWK_SOCK_RETRIES") {
            Some(n) if n >= 1. => n as u32,
            _ => 20,
        };
        let pause = Duration::from_millis(setting(b"GAWK_MSEC_SLEEP").unwrap_or(0.) as u64);
        let mut tried = 1;
        loop {
            let link = bu_inet::try_addresses(&addresses, |address| {
                if name.udp {
                    let socket = UdpSocket::bind(any(address.is_ipv6(), local))?;
                    socket.connect(address)?;
                    return Ok(Self::datagrams(socket, true));
                }
                let stream = match local {
                    0 => bu_inet::connect(address, None),
                    port => bu_sys::connect_bound(address, port, None),
                };
                Ok(Self::new(Socket::Tcp(stream?)))
            });
            if link.is_ok() || tried >= tries {
                return link;
            }
            std::thread::sleep(pause);
            tried += 1;
        }
    }
    fn new(socket: Socket) -> Self {
        Self(Rc::new(RefCell::new(socket)))
    }
    fn datagrams(socket: UdpSocket, known: bool) -> Self {
        let first = None;
        Self::new(Socket::Udp {
            socket,
            known,
            first,
        })
    }
    /// Wait until there is another side.
    pub(super) fn meet(&self) -> io::Result<()> {
        self.0.borrow_mut().meet()
    }
    /// Wait until the next read has something to give, for LIMIT milliseconds at most.
    pub(super) fn ready(&self, limit: i32) -> io::Result<bool> {
        let start = Instant::now();
        let mut socket = self.0.borrow_mut();
        let begins = match &*socket {
            Socket::Door(door) => readable(door, limit)?,
            Socket::Udp { socket, known, .. } if !known => readable(socket, limit)?,
            _ => true,
        };
        if !begins {
            return Ok(false);
        }
        socket.meet()?;
        let left = limit.saturating_sub(start.elapsed().as_millis() as i32);
        match &*socket {
            Socket::Door(door) => readable(door, left.max(0)),
            Socket::Tcp(stream) => readable(stream, left.max(0)),
            Socket::Udp { socket, first, .. } => {
                Ok(first.is_some() || readable(socket, left.max(0))?)
            }
        }
    }
    /// Tell the other side that nothing more comes.
    pub(super) fn finish(&self) {
        if let Socket::Tcp(stream) = &*self.0.borrow() {
            // The other side may be gone.
            let _ = stream.shutdown(Shutdown::Write);
        }
    }
}

/// Every address of this machine.
fn any(six: bool, port: u16) -> SocketAddr {
    if six {
        (Ipv6Addr::UNSPECIFIED, port).into()
    } else {
        (Ipv4Addr::UNSPECIFIED, port).into()
    }
}

impl Read for Link {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        self.meet()?;
        match &mut *self.0.borrow_mut() {
            Socket::Tcp(stream) => stream.read(out),
            Socket::Udp { socket, first, .. } => match first.take() {
                Some(first) => first.as_slice().read(out),
                None => socket.recv(out),
            },
            _ => Ok(0),
        }
    }
}

impl Write for Link {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.meet()?;
        match &mut *self.0.borrow_mut() {
            Socket::Tcp(stream) => stream.write(data),
            Socket::Udp { socket, .. } => socket.send(data),
            _ => Ok(0),
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
