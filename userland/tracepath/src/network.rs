//! The probes on a real network: a UDP socket, and what the system tells about
//! the datagrams it sent.
use crate::trace::{headers, Answer, Path, What};
use std::{
    io,
    net::{SocketAddr, UdpSocket},
    os::fd::AsFd,
    time::Instant,
};

pub struct Network {
    target: SocketAddr,
    socket: UdpSocket,
    #[cfg(any(target_os = "macos", target_os = "freebsd"))]
    reports: reports::Reports,
    /// The largest packet on the way out, after a larger one was refused.
    #[cfg(any(target_os = "macos", target_os = "freebsd"))]
    allowed: Option<u32>,
}

/// What an ICMP message means (RFC 792, RFC 1122, and RFC 1812), or an ICMPv6
/// one (RFC 4443).
pub fn meaning(six: bool, (kind, code): (u8, u8), size: u32) -> What {
    if six {
        return match (kind, code) {
            (1, 0) => What::Ended("!N"),
            (1, 1 | 5 | 6) => What::Ended("!A"),
            (1, 2 | 3) => What::Ended("!H"),
            (1, 4) => What::Reached,
            (2, _) => What::TooLarge(size),
            (3, _) => What::Passed,
            _ => What::Ended("!P"),
        };
    }
    match (kind, code) {
        (3, 0 | 6 | 9 | 11) => What::Ended("!N"),
        (3, 2) => What::Other("Protocol not available"),
        (3, 3) => What::Reached,
        (3, 4) => What::TooLarge(size),
        (3, 5) => What::Other("Operation not supported"),
        (3, 7) => What::Other("Host is down"),
        (3, 8) => What::Other("Machine is not on the network"),
        (3, _) => What::Ended("!H"),
        (11, _) => What::Passed,
        _ => What::Ended("!P"),
    }
}

impl Path for Network {
    fn six(&self) -> bool {
        self.target.is_ipv6()
    }

    fn send(&mut self, hops: u8, size: u32, port: u16) -> io::Result<()> {
        self.set_hops(hops)?;
        let result = self.send_whole(size, port);
        #[cfg(any(target_os = "macos", target_os = "freebsd"))]
        if result
            .as_ref()
            .is_err_and(|error| error.raw_os_error() == Some(40))
        {
            self.allowed = self.largest(size);
        }
        result
    }

    fn answer(&mut self, until: Instant) -> io::Result<Option<Answer>> {
        loop {
            if let Some(answer) = self.waiting()? {
                return Ok(Some(answer));
            }
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() || !self.ready(left)? {
                return self.waiting();
            }
        }
    }
}

impl Network {
    fn set_hops(&self, hops: u8) -> io::Result<()> {
        if self.six() {
            let level = bu_sys::socket::Setting::HopLimit;
            bu_sys::socket::set(self.socket.as_fd(), level, hops.into())
        } else {
            self.socket.set_ttl(hops.into())
        }
    }

    fn send_whole(&self, size: u32, port: u16) -> io::Result<()> {
        // UDP counts its length in 16 bits. Linux says what the way out allows
        // when it refuses a longer one, and macOS takes it and drops it.
        let length = size - headers(self.six());
        if cfg!(any(target_os = "macos", target_os = "freebsd")) && length > 65527 {
            return Err(io::Error::from_raw_os_error(40));
        }
        let data = vec![0; length.min(65536) as usize];
        let mut target = self.target;
        target.set_port(port);
        self.socket.send_to(&data, target).map(drop)
    }
}

#[cfg(any(target_os = "linux", target_os = "breenix"))]
impl Network {
    pub fn new(target: SocketAddr) -> io::Result<Self> {
        let socket = crate::socket(target)?;
        bu_sys::udp::watch(&socket)?;
        socket.set_nonblocking(true)?;
        Ok(Self { target, socket })
    }

    fn ready(&self, left: std::time::Duration) -> io::Result<bool> {
        bu_sys::screen::poll_input(Some(self.socket.as_fd()), left)
    }

    fn waiting(&mut self) -> io::Result<Option<Answer>> {
        let trouble = match bu_sys::udp::trouble(&self.socket) {
            Ok(trouble) => trouble,
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                return match self.socket.recv_from(&mut [0]) {
                    Ok(_) => Ok(Some(Answer::Data)),
                    // The error has an entry in the queue, which is next.
                    Err(_) => Ok(None),
                };
            }
            Err(error) => return Err(error),
        };
        if trouble.local && trouble.errno == 90 {
            return Ok(Some(Answer::Local(trouble.info)));
        }
        let what = match (trouble.local, trouble.errno) {
            (false, _) => meaning(self.six(), trouble.kind, trouble.info),
            // This system has no way to the next hop.
            (true, 101) => What::Ended("!N"),
            (true, _) => What::Ended("!H"),
        };
        let from = trouble.from.unwrap_or(self.target.ip());
        Ok(Some(Answer::Report {
            what,
            port: trouble.port,
            from,
            left: trouble.hops,
        }))
    }
}

/// macOS and FreeBSD tell a UDP socket little about its datagrams, so an ICMP
/// socket listens for the reports.
#[cfg(any(target_os = "macos", target_os = "freebsd"))]
mod reports {
    use super::*;
    use bu_sys::icmp6::Socket;
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

    pub enum Reports {
        V4(UdpSocket),
        V6(Socket),
    }

    fn word(bytes: &[u8], at: usize) -> Option<u16> {
        Some(u16::from_be_bytes(*bytes.get(at..)?.first_chunk()?))
    }

    /// The meaning of a message, and the port of the datagram that it quotes,
    /// if that went from our port to the destination.
    pub fn read(message: &[u8], target: IpAddr, own: u16) -> Option<(What, u16)> {
        let quote = message.get(8..)?;
        let (udp, going) = match target {
            IpAddr::V4(_) => {
                let going = Ipv4Addr::from(*quote.get(16..)?.first_chunk::<4>()?);
                (
                    quote.get(usize::from(quote[0] & 15) * 4..)?,
                    IpAddr::from(going),
                )
            }
            IpAddr::V6(_) => {
                let going = Ipv6Addr::from(*quote.get(24..)?.first_chunk::<16>()?);
                (quote.get(40..)?, IpAddr::from(going))
            }
        };
        let protocol = *quote.get(if target.is_ipv4() { 9 } else { 6 })?;
        let size = if target.is_ipv4() {
            word(message, 6)?.into()
        } else {
            u32::from_be_bytes(*message.get(4..)?.first_chunk()?)
        };
        // An answer to an echo request quotes nothing.
        let error = if target.is_ipv4() {
            matches!(message[0], 3 | 11 | 12)
        } else {
            message[0] < 128
        };
        (error && protocol == 17 && going == target && word(udp, 0)? == own).then_some(())?;
        Some((
            meaning(target.is_ipv6(), (message[0], message[1]), size),
            word(udp, 2)?,
        ))
    }

    impl Reports {
        pub fn new(six: bool) -> io::Result<Self> {
            if six {
                let socket = Socket::open(false)
                    .or_else(|_| Socket::open(true))
                    .map_err(|(error, _)| error)?;
                socket.request_details();
                return Ok(Self::V6(socket));
            }
            let (socket, _) = bu_sys::icmp::open()?;
            socket.set_nonblocking(true)?;
            Ok(Self::V4(socket))
        }

        pub fn ready(&self, left: std::time::Duration) -> io::Result<bool> {
            let socket = match self {
                Self::V4(socket) => socket.as_fd(),
                Self::V6(socket) => socket.as_fd(),
            };
            bu_sys::screen::poll_input(Some(socket), left)
        }

        /// The next message that is about one of our datagrams.
        pub fn next(&self, target: IpAddr, own: u16) -> io::Result<Option<Answer>> {
            let mut data = [0; 2048];
            loop {
                let received = match self {
                    Self::V4(socket) => socket
                        .recv_from(&mut data)
                        .map(|(size, from)| (size, Some(from.ip()), None)),
                    Self::V6(socket) => socket.receive(&mut data).map(|message| {
                        (
                            message.size,
                            message.from.map(|from| IpAddr::from(*from.ip())),
                            message.hops,
                        )
                    }),
                };
                let (size, from, mut left) = match received {
                    Ok(received) => received,
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(None),
                    Err(error) => return Err(error),
                };
                let mut message = &data[..size];
                // IPv4 messages come with their IP header.
                if target.is_ipv4() && size > 20 && message[0] >> 4 == 4 {
                    left = Some(message[8]);
                    message = message
                        .get(usize::from(message[0] & 15) * 4..)
                        .unwrap_or_default();
                }
                if let (Some((what, port)), Some(from)) = (read(message, target, own), from) {
                    return Ok(Some(Answer::Report {
                        what,
                        port,
                        from,
                        left,
                    }));
                }
            }
        }
    }
}

#[cfg(any(target_os = "macos", target_os = "freebsd"))]
impl Network {
    pub fn new(target: SocketAddr) -> io::Result<Self> {
        let socket = crate::socket(target)?;
        bu_sys::udp::whole(&socket, target.is_ipv6())?;
        // A system can refuse a size for want of room as well.
        let _ = bu_sys::udp::room(&socket, 1 << 17);
        socket.set_nonblocking(true)?;
        let reports = reports::Reports::new(target.is_ipv6())?;
        Ok(Self {
            target,
            socket,
            reports,
            allowed: None,
        })
    }

    /// The largest packet that this system sends, which it does not tell when
    /// it refuses one: one of the usual sizes of a link, or else what halving
    /// the range finds. The datagrams that try it go to the discard port, so
    /// that nothing takes a report about them for one about a probe.
    fn largest(&self, refused: u32) -> Option<u32> {
        let fits = |size: u32| self.send_whole(size, 9).is_ok();
        let (mut low, mut high) = (headers(self.six()), refused);
        for usual in [16384, 9000, 1500, 1280]
            .into_iter()
            .filter(|usual| *usual < refused)
        {
            if fits(usual) {
                low = usual;
                if !fits(usual + 1) {
                    return Some(usual);
                }
                break;
            }
            high = usual;
        }
        while high - low > 1 {
            let middle = low + (high - low) / 2;
            if fits(middle) {
                low = middle;
            } else {
                high = middle;
            }
        }
        (low > headers(self.six())).then_some(low)
    }

    fn ready(&self, left: std::time::Duration) -> io::Result<bool> {
        self.reports.ready(left)
    }

    fn waiting(&mut self) -> io::Result<Option<Answer>> {
        if let Some(size) = self.allowed.take() {
            return Ok(Some(Answer::Local(size)));
        }
        let report = self
            .reports
            .next(self.target.ip(), self.socket.local_addr()?.port())?;
        Ok(report.or_else(|| {
            self.socket
                .recv_from(&mut [0])
                .is_ok()
                .then_some(Answer::Data)
        }))
    }
}
