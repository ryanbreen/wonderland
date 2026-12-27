//! Connections with the names /inet/tcp/LPORT/HOST/RPORT and /inet/udp/LPORT/HOST/RPORT, where
//! /inet4 and /inet6 choose the kind of address, and the host 0 waits for one that connects.
use super::{value::prefix, OsStr, OsStrExt};
use bu_inet::Family;
use std::{
    io::{self, Read, Write},
    net::{Ipv4Addr, Ipv6Addr, Shutdown, SocketAddr, TcpListener, TcpStream, UdpSocket},
    os::fd::{AsFd, BorrowedFd},
    rc::Rc,
    time::Duration,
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
pub(super) enum Link {
    Tcp(Rc<TcpStream>),
    /// The first datagram told whom to answer, and is still to be read.
    Udp(Rc<UdpSocket>, Vec<u8>),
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
            return Self::wait(&name, local);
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
            Some(_) => 20,
            None => 1,
        };
        let pause = Duration::from_millis(setting(b"GAWK_MSEC_SLEEP").unwrap_or(0.) as u64);
        let mut tried = 1;
        loop {
            let link = bu_inet::try_addresses(&addresses, |address| {
                if name.udp {
                    let socket = UdpSocket::bind(any(address.is_ipv6(), local))?;
                    socket.connect(address)?;
                    return Ok(Self::Udp(Rc::new(socket), Vec::new()));
                }
                let stream = match local {
                    0 => bu_inet::connect(address, None),
                    port => bu_sys::connect_bound(address, port, None),
                };
                Ok(Self::Tcp(Rc::new(stream?)))
            });
            if link.is_ok() || tried >= tries {
                return link;
            }
            std::thread::sleep(pause);
            tried += 1;
        }
    }
    /// Wait for the other side to connect, or for its first datagram.
    fn wait(name: &Name, port: u16) -> io::Result<Self> {
        let here = any(name.family == Family::V6, port);
        if !name.udp {
            let stream = TcpListener::bind(here)?.accept()?.0;
            return Ok(Self::Tcp(Rc::new(stream)));
        }
        let socket = UdpSocket::bind(here)?;
        let mut first = vec![0; DATAGRAM];
        let (len, from) = socket.recv_from(&mut first)?;
        socket.connect(from)?;
        first.truncate(len);
        Ok(Self::Udp(Rc::new(socket), first))
    }
    /// Tell the other side that nothing more comes.
    pub(super) fn finish(&self) {
        if let Self::Tcp(stream) = self {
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
        match self {
            Self::Tcp(stream) => (&**stream).read(out),
            Self::Udp(_, first) if !first.is_empty() => {
                let len = std::mem::take(first).as_slice().read(out)?;
                Ok(len)
            }
            Self::Udp(socket, _) => socket.recv(out),
        }
    }
}

impl Write for Link {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        match self {
            Self::Tcp(stream) => (&**stream).write(data),
            Self::Udp(socket, _) => socket.send(data),
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Link {
    /// What to wait for before the next read, if that has to wait.
    pub(super) fn handle(&self) -> Option<BorrowedFd<'_>> {
        match self {
            Self::Tcp(stream) => Some(stream.as_fd()),
            Self::Udp(socket, first) => first.is_empty().then(|| socket.as_fd()),
        }
    }
}
