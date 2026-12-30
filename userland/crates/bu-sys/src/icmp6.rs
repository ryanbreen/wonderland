//! ICMP sockets of both kinds: ICMPv6 (RFC 4443 and RFC 3542) and, for IPv4,
//! ICMP (RFC 792). A socket for UDP or for raw TCP segments learns of the ICMP
//! errors about its own packets in the same way.
//!
//! The kernel fills in and checks the ICMPv6 checksum, and it hands over a
//! message without its IPv6 header. An IPv4 header that comes with a message
//! is taken off here. Linux keeps the errors of a socket's own packets in a
//! queue of their own (ip(7), IP_RECVERR, and ipv6(7), IPV6_RECVERR). macOS
//! and FreeBSD have no such queue, so an error is one more message to read.
use crate::numbers::open_socket;
use crate::socket::{set_bytes, set_local};
use crate::tcp::{Address, IPV6};
use std::{
    io,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4, SocketAddrV6, UdpSocket},
    os::fd::{AsFd, AsRawFd, BorrowedFd},
    time::{Duration, SystemTime},
};

// SAFETY: the signature follows recvmsg(2).
unsafe extern "C" {
    pub(crate) fn recvmsg(fd: i32, message: *mut Header, flags: i32) -> isize;
}

/// The level of IPv4's options.
const IPPROTO_IP: i32 = 0;
const IPPROTO_IPV6: i32 = 41;
const IPPROTO_ICMPV6: i32 = 58;
/// MSG_CTRUNC, the flag that says control data was cut off.
const CONTROL_CUT: i32 = if cfg!(any(target_os = "linux", target_os = "breenix")) {
    8
} else {
    0x20
};

/// The options a caller can set, each to an integer.
#[derive(Clone, Copy)]
pub enum Setting {
    /// SO_DEBUG
    Debug,
    /// SO_DONTROUTE
    DontRoute,
    /// SO_SNDBUF
    SendBuffer,
    /// SO_RCVBUF
    ReceiveBuffer,
    /// SO_MARK
    Mark,
    /// SO_BROADCAST
    Broadcast,
    UnicastHops,
    MulticastHops,
    /// An interface's index.
    MulticastInterface,
    MulticastLoop,
    TrafficClass,
    /// The path MTU discovery of ip(7) and ipv6(7): 0 is dont, 1 want, 2 do, and 3 probe.
    Discovery,
}

#[cfg(any(target_os = "linux", target_os = "breenix"))]
mod host {
    use super::{Setting, IPPROTO_IP, IPPROTO_IPV6};
    pub const TIMESTAMP: (i32, i32) = (1, 29);
    pub const TIMESTAMP_DATA: i32 = 29;
    /// IPV6_RECVHOPLIMIT and IP_RECVTTL, and their control messages.
    pub const RECEIVE_HOPS: [(i32, i32); 2] = [(IPPROTO_IP, 12), (IPPROTO_IPV6, 51)];
    pub const HOPS_DATA: [(i32, i32); 2] = [(IPPROTO_IP, 2), (IPPROTO_IPV6, 52)];
    /// IP_RECVOPTS and IP_OPTIONS. The first is also the type of its control message.
    pub const RECEIVE_OPTIONS: i32 = 6;
    pub const OPTIONS: i32 = 4;
    /// IP_RECVERR and IPV6_RECVERR, which are also the types of their control messages.
    pub const ERRORS: [(i32, i32); 2] = [(IPPROTO_IP, 11), (IPPROTO_IPV6, 25)];
    /// CMSG_ALIGN's unit, and the length of a cmsghdr with its padding.
    pub const ALIGN: usize = 8;
    pub const CONTROL_HEADER: usize = 16;

    pub fn option(setting: Setting, six: bool) -> Option<(i32, i32)> {
        Some(match setting {
            Setting::Debug => (1, 1),
            Setting::DontRoute => (1, 5),
            Setting::Broadcast => (1, 6),
            Setting::SendBuffer => (1, 7),
            Setting::ReceiveBuffer => (1, 8),
            Setting::Mark => (1, 36),
            Setting::TrafficClass if !six => (IPPROTO_IP, 1),
            Setting::UnicastHops if !six => (IPPROTO_IP, 2),
            Setting::Discovery if !six => (IPPROTO_IP, 10),
            Setting::MulticastInterface if !six => (IPPROTO_IP, 32),
            Setting::MulticastHops if !six => (IPPROTO_IP, 33),
            Setting::MulticastLoop if !six => (IPPROTO_IP, 34),
            Setting::UnicastHops => (IPPROTO_IPV6, 16),
            Setting::MulticastInterface => (IPPROTO_IPV6, 17),
            Setting::MulticastHops => (IPPROTO_IPV6, 18),
            Setting::MulticastLoop => (IPPROTO_IPV6, 19),
            Setting::Discovery => (IPPROTO_IPV6, 23),
            Setting::TrafficClass => (IPPROTO_IPV6, 67),
        })
    }
}

#[cfg(any(target_os = "macos", target_os = "freebsd"))]
mod host {
    use super::{Setting, IPPROTO_IP, IPPROTO_IPV6};
    pub const TIMESTAMP: (i32, i32) = (0xffff, 0x400);
    pub const TIMESTAMP_DATA: i32 = 2;
    /// IPv4's hops and options come in its header.
    pub const RECEIVE_HOPS: [(i32, i32); 1] = [(IPPROTO_IPV6, 37)];
    pub const HOPS_DATA: [(i32, i32); 1] = [(IPPROTO_IPV6, 47)];
    pub const OPTIONS: i32 = 1;
    pub const ALIGN: usize = if cfg!(target_os = "macos") { 4 } else { 8 };
    pub const CONTROL_HEADER: usize = 12usize.next_multiple_of(ALIGN);

    pub fn option(setting: Setting, six: bool) -> Option<(i32, i32)> {
        Some(match setting {
            Setting::Debug => (0xffff, 1),
            Setting::DontRoute => (0xffff, 0x10),
            Setting::Broadcast => (0xffff, 0x20),
            Setting::SendBuffer => (0xffff, 0x1001),
            Setting::ReceiveBuffer => (0xffff, 0x1002),
            Setting::TrafficClass if !six => (IPPROTO_IP, 3),
            Setting::UnicastHops if !six => (IPPROTO_IP, 4),
            Setting::MulticastInterface if !six => (IPPROTO_IP, 9),
            Setting::MulticastHops if !six => (IPPROTO_IP, 10),
            Setting::MulticastLoop if !six => (IPPROTO_IP, 11),
            Setting::UnicastHops => (IPPROTO_IPV6, 4),
            Setting::MulticastInterface => (IPPROTO_IPV6, 9),
            Setting::MulticastHops => (IPPROTO_IPV6, 10),
            Setting::MulticastLoop => (IPPROTO_IPV6, 11),
            Setting::TrafficClass => (
                IPPROTO_IPV6,
                if cfg!(target_os = "macos") { 36 } else { 61 },
            ),
            // IP_DONTFRAG and IPV6_DONTFRAG, which `set` gives a value of their own.
            Setting::Discovery if cfg!(target_os = "freebsd") => {
                if six { (IPPROTO_IPV6, 62) } else { (IPPROTO_IP, 67) }
            }
            Setting::Mark | Setting::Discovery => return None,
        })
    }
}

pub(crate) use host::{ALIGN, CONTROL_HEADER};

/// msghdr and cmsghdr count in a size_t on Linux, and in 32 bits on the BSDs.
#[cfg(any(target_os = "linux", target_os = "breenix"))]
type Length = usize;
#[cfg(any(target_os = "macos", target_os = "freebsd"))]
type Length = u32;

#[repr(C)]
pub(crate) struct Vector {
    pub base: *mut u8,
    pub len: usize,
}
#[repr(C)]
pub(crate) struct Header {
    pub name: *mut u8,
    pub name_len: u32,
    pub vectors: *mut Vector,
    pub vectors_len: Length,
    pub control: *mut u64,
    pub control_len: Length,
    pub flags: i32,
}

/// An ICMP error about a packet this socket sent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Trouble {
    /// Where the packet was going.
    pub target: IpAddr,
    /// The type and code.
    pub kind: u8,
    pub code: u8,
    /// The MTU of a packet that is too big, or the place of a bad parameter.
    pub info: u32,
}

pub struct Message {
    /// Who sent the message, or None for an error the local kernel found.
    pub from: Option<SocketAddr>,
    pub size: usize,
    pub hops: Option<u8>,
    /// The options of the IPv4 header.
    pub options: Vec<u8>,
    pub time: Option<SystemTime>,
    /// Set for a message from the error queue. The data is then the packet
    /// the error is about.
    pub trouble: Option<Trouble>,
    /// Set for an error that this system found itself, as for a packet that is
    /// too big for the first link, whose MTU this is.
    pub local: Option<u32>,
}

pub struct Socket {
    socket: UdpSocket,
    six: bool,
    /// Whether messages come with their IPv4 header.
    header: bool,
    /// A raw socket sees every message, and it keeps the identifier
    /// the caller writes. The other kind, on Linux, sees only replies to its
    /// own requests, whose identifier the kernel fills in.
    pub raw: bool,
}

impl AsFd for Socket {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.socket.as_fd()
    }
}

impl Socket {
    /// Open an echo socket, or a raw one where the system does not let this
    /// user have the first (ping_group_range) or the caller asks for it. The
    /// error comes with the kind that was refused last: true for raw.
    pub fn open(six: bool, raw: bool) -> Result<Self, (io::Error, bool)> {
        // AF_INET and IPPROTO_ICMP are 2 and 1.
        let (family, protocol) = if six {
            (IPV6.into(), IPPROTO_ICMPV6)
        } else {
            (2, 1)
        };
        let create = |raw: bool| {
            let mut socket = Self::create(family, protocol, raw).map_err(|error| (error, raw))?;
            socket.header |= !six && cfg!(any(target_os = "macos", target_os = "freebsd"));
            Ok(socket)
        };
        if raw {
            return create(true);
        }
        match create(false) {
            // EPROTONOSUPPORT is a kernel without echo sockets.
            Err((error, _))
                if error.kind() == io::ErrorKind::PermissionDenied
                    || matches!(error.raw_os_error(), Some(43 | 93)) =>
            {
                create(true)
            }
            result => result,
        }
    }

    /// A socket for UDP, or a raw one for whole TCP segments. Linux gives the
    /// second each segment that arrives, and macOS and FreeBSD give it none.
    pub fn transport(six: bool, tcp: bool) -> io::Result<Self> {
        let family = if six { IPV6.into() } else { 2 };
        Self::create(family, if tcp { 6 } else { 17 }, tcp)
    }

    /// A socket for packets of any PROTOCOL: a raw one, or one of a protocol that has datagrams,
    /// such as UDP-Lite.
    pub fn of(six: bool, protocol: u8, raw: bool) -> io::Result<Self> {
        Self::create(if six { IPV6.into() } else { 2 }, protocol.into(), raw)
    }

    fn create(family: i32, protocol: i32, raw: bool) -> io::Result<Self> {
        let socket = UdpSocket::from(open_socket(family, if raw { 3 } else { 2 }, protocol)?);
        socket.set_nonblocking(true)?;
        let six = family == i32::from(IPV6);
        Ok(Self {
            socket,
            six,
            header: raw && !six,
            raw,
        })
    }

    fn write_option(&self, (level, option): (i32, i32), value: &[u8]) -> io::Result<()> {
        set_bytes(self.socket.as_fd(), level, option, value)
    }

    pub fn set(&self, setting: Setting, value: i32) -> io::Result<()> {
        let option = host::option(setting, self.six).ok_or(io::ErrorKind::Unsupported)?;
        // Linux's way to find the path's size is one bit here: whether a packet may be split.
        // Its ways 2 and 3, `do` and `probe`, forbid that.
        let value = match setting {
            Setting::Discovery if cfg!(target_os = "freebsd") => i32::from(value >= 2),
            _ => value,
        };
        if matches!(setting, Setting::MulticastInterface) && !self.six {
            // An ip_mreqn: two addresses, which are not needed, and the index.
            let mut interface = [0; 12];
            interface[8..].copy_from_slice(&value.to_ne_bytes());
            return self.write_option(option, &interface);
        }
        self.write_option(option, &value.to_ne_bytes())
    }

    /// Put these options into the IPv4 header of each packet.
    pub fn send_options(&self, options: &[u8]) -> io::Result<()> {
        self.write_option((IPPROTO_IP, host::OPTIONS), options)
    }

    /// Ask for the hop limit and the arrival time of each message, and for
    /// the error queue. A kernel without one of them only leaves it out of
    /// the messages.
    pub fn request_details(&self) {
        let on = 1i32.to_ne_bytes();
        let own = |(level, _): &&(i32, i32)| (*level == IPPROTO_IPV6) == self.six;
        let _ = host::RECEIVE_HOPS
            .iter()
            .find(own)
            .map(|option| self.write_option(*option, &on));
        let _ = self.write_option(host::TIMESTAMP, &on);
        #[cfg(any(target_os = "linux", target_os = "breenix"))]
        {
            let _ = host::ERRORS
                .iter()
                .find(own)
                .map(|option| self.write_option(*option, &on));
            if !self.six {
                let _ = self.write_option((IPPROTO_IP, host::RECEIVE_OPTIONS), &on);
            }
        }
    }

    /// Send and receive on this interface only.
    pub fn bind_device(&self, name: &[u8], index: u32) -> io::Result<()> {
        bind_device(&self.socket, self.six, name, index)
    }

    /// Bind the source address. The port is the echo identifier that an echo
    /// socket is to use, or 0 for one that the kernel picks.
    pub fn bind(&self, local: SocketAddr) -> io::Result<()> {
        set_local(self.socket.as_fd(), local)
    }

    pub fn connect(&self, target: SocketAddr) -> io::Result<()> {
        self.socket.connect(target)
    }

    pub fn send(&self, data: &[u8], target: Option<SocketAddr>) -> io::Result<usize> {
        match target {
            Some(target) => self.socket.send_to(data, target),
            None => self.socket.send(data),
        }
    }

    pub fn local_address(&self) -> io::Result<SocketAddr> {
        self.socket.local_addr()
    }

    /// The echo identifier the kernel gave an echo socket on Linux.
    pub fn identifier(&self) -> Option<u16> {
        let own = cfg!(any(target_os = "linux", target_os = "breenix")) && !self.raw;
        own.then(|| self.socket.local_addr().ok().map(|a| a.port()))
            .flatten()
    }

    /// Take the next error about this socket's packets, if one waits.
    pub fn error(&self, data: &mut [u8]) -> io::Result<Option<Message>> {
        #[cfg(any(target_os = "linux", target_os = "breenix"))]
        return match self.read(data, 0x2000) {
            Ok(message) => Ok(Some(message)),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => Ok(None),
            Err(error) => Err(error),
        };
        #[cfg(any(target_os = "macos", target_os = "freebsd"))]
        {
            let _ = data;
            Ok(None)
        }
    }

    /// Take the next message. WouldBlock says that none waits.
    pub fn receive(&self, data: &mut [u8]) -> io::Result<Message> {
        self.read(data, 0)
    }

    fn read(&self, data: &mut [u8], flags: i32) -> io::Result<Message> {
        let mut name = Address([0; 28]);
        let mut control = [0u64; 64];
        let mut vector = Vector {
            base: data.as_mut_ptr(),
            len: data.len(),
        };
        let mut header = Header {
            name: name.0.as_mut_ptr(),
            name_len: 28,
            vectors: &mut vector,
            vectors_len: 1,
            control: control.as_mut_ptr(),
            control_len: size_of_val(&control) as Length,
            flags: 0,
        };
        // SAFETY: the name, the vector, the data, and the control buffer are
        // distinct live buffers of the lengths given. The socket does not block.
        let size = unsafe { recvmsg(self.socket.as_raw_fd(), &mut header, flags) };
        if size < 0 {
            return Err(io::Error::last_os_error());
        }
        let size = (size as usize).min(data.len());
        let bytes: Vec<u8> = control.into_iter().flat_map(u64::to_ne_bytes).collect();
        let length = if header.flags & CONTROL_CUT != 0 {
            0
        } else {
            bytes.len().min(header.control_len as usize)
        };
        let mut message = details(&bytes[..length]);
        message.size = size;
        // The name in an error is where the packet was going.
        let name = peer(&name.0[..28.min(header.name_len as usize)]);
        match (&mut message.trouble, name) {
            (Some(trouble), Some(name)) => trouble.target = name.ip(),
            (None, name) if flags == 0 => message.from = name,
            _ => {}
        }
        if self.header && flags == 0 {
            message.without_header(data);
        }
        Ok(message)
    }
}

impl Message {
    /// Take the IPv4 header (RFC 791) off the front of the data.
    fn without_header(&mut self, data: &mut [u8]) {
        let length = data.first().map_or(0, |first| usize::from(first & 15) * 4);
        if length < 20 || length > self.size {
            self.size = 0;
            return;
        }
        self.hops = Some(data[8]);
        self.options = data[20..length].to_vec();
        data.copy_within(length..self.size, 0);
        self.size -= length;
    }
}

/// Read a sockaddr_in or a sockaddr_in6.
fn peer(bytes: &[u8]) -> Option<SocketAddr> {
    let four = bytes.first_chunk::<8>().filter(|_| bytes.len() == 16);
    four.map(|b| {
        SocketAddrV4::new(
            Ipv4Addr::new(b[4], b[5], b[6], b[7]),
            u16::from_be_bytes([b[2], b[3]]),
        )
    })
    .map(SocketAddr::V4)
    .or_else(|| address(bytes).map(SocketAddr::V6))
}

/// Read a sockaddr_in6.
pub(crate) fn address(bytes: &[u8]) -> Option<SocketAddrV6> {
    let bytes: &[u8; 28] = bytes.try_into().ok()?;
    let family = if cfg!(any(target_os = "linux", target_os = "breenix")) {
        u16::from_ne_bytes([bytes[0], bytes[1]])
    } else {
        bytes[1].into()
    };
    if family != IPV6.into() {
        return None;
    }
    let ip: [u8; 16] = bytes[8..24].try_into().ok()?;
    let word = |at: usize| [bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]];
    Some(SocketAddrV6::new(
        Ipv6Addr::from(ip),
        u16::from_be_bytes([bytes[2], bytes[3]]),
        u32::from_be_bytes(word(4)),
        u32::from_ne_bytes(word(24)),
    ))
}

/// Read the control messages: a run of cmsghdr records.
fn details(mut control: &[u8]) -> Message {
    let mut message = Message {
        from: None,
        size: 0,
        hops: None,
        options: Vec::new(),
        time: None,
        trouble: None,
        local: None,
    };
    while let Some((length, level, kind)) = control_header(control) {
        let Some(data) = control.get(host::CONTROL_HEADER..length) else {
            break;
        };
        let word = |at: usize| {
            data.get(at..at + 4)
                .map(|b| u32::from_ne_bytes([b[0], b[1], b[2], b[3]]))
        };
        if (level, kind) == (host::TIMESTAMP.0, host::TIMESTAMP_DATA) {
            // A timeval: 64-bit seconds, then microseconds in 32 or 64 bits.
            let seconds = data.first_chunk::<8>().map(|b| u64::from_ne_bytes(*b));
            if let (Some(seconds), Some(micros @ 0..1_000_000)) = (seconds, word(8)) {
                message.time =
                    SystemTime::UNIX_EPOCH.checked_add(Duration::new(seconds, micros * 1000));
            }
        } else if host::HOPS_DATA.contains(&(level, kind)) {
            message.hops = word(0).and_then(|hops| u8::try_from(hops).ok());
        }
        // The sock_extended_err of recvmsg(2), then who reported the error.
        // Origins 2 and 3 are ICMP and ICMPv6. Origin 1 is the local kernel,
        // which the failed send has already reported.
        #[cfg(any(target_os = "linux", target_os = "breenix"))]
        if host::ERRORS.contains(&(level, kind)) && data.len() >= 16 && data[4] == 1 {
            message.local = word(8);
        } else if host::ERRORS.contains(&(level, kind))
            && data.len() >= 16
            && matches!(data[4], 2 | 3)
        {
            let (target, info) = (Ipv6Addr::UNSPECIFIED.into(), word(8).unwrap_or(0));
            message.trouble = Some(Trouble {
                target,
                kind: data[5],
                code: data[6],
                info,
            });
            message.from = data
                .get(16..if data[4] == 2 { 32 } else { 44 })
                .and_then(peer);
        } else if (level, kind) == (IPPROTO_IP, host::RECEIVE_OPTIONS) {
            message.options = data.to_vec();
        }
        control = control
            .get(length.next_multiple_of(host::ALIGN)..)
            .unwrap_or_default();
    }
    message
}

/// The length, level, and type of the first cmsghdr.
pub(crate) fn control_header(control: &[u8]) -> Option<(usize, i32, i32)> {
    let width = size_of::<Length>();
    let length = control
        .get(..width)?
        .iter()
        .rev()
        .fold(0usize, |n, b| n << 8 | usize::from(*b));
    let word = |at: usize| {
        control
            .get(at..at + 4)
            .map(|b| i32::from_ne_bytes([b[0], b[1], b[2], b[3]]))
    };
    (length >= host::CONTROL_HEADER).then_some((length, word(width)?, word(width + 4)?))
}

/// SO_BINDTODEVICE takes the interface's name. macOS has IP_BOUND_IF and
/// IPV6_BOUND_IF, which take its index. FreeBSD has neither.
fn bind_device(socket: &UdpSocket, six: bool, name: &[u8], index: u32) -> io::Result<()> {
    let (level, option, value) = if cfg!(any(target_os = "linux", target_os = "breenix")) {
        (1, 25, name.to_vec())
    } else if cfg!(target_os = "macos") {
        let (level, option) = if six {
            (IPPROTO_IPV6, 125)
        } else {
            (IPPROTO_IP, 25)
        };
        (level, option, index.to_ne_bytes().to_vec())
    } else {
        return Err(io::ErrorKind::Unsupported.into());
    };
    set_bytes(socket.as_fd(), level, option, &value)
}

/// The address this host would send from to reach the target, found by
/// connecting a datagram socket, which sends nothing. The device is an
/// interface's name and index. Linux refuses a broadcast address with
/// PermissionDenied unless `broadcast` is set.
pub fn source(
    mut target: SocketAddr,
    device: Option<(&[u8], u32)>,
    broadcast: bool,
) -> io::Result<SocketAddr> {
    let any: IpAddr = if target.is_ipv6() {
        Ipv6Addr::UNSPECIFIED.into()
    } else {
        Ipv4Addr::UNSPECIFIED.into()
    };
    let probe = UdpSocket::bind((any, 0))?;
    probe.set_broadcast(broadcast)?;
    if let Some((name, index)) = device {
        // Without the right to bind, the routing table's choice has to do.
        let _ = bind_device(&probe, target.is_ipv6(), name, index);
    }
    // The port is discard's. Port 0 is not a destination that macOS takes.
    target.set_port(9);
    probe.connect(target)?;
    probe.local_addr()
}

/// The index of a network interface.
#[cfg(any(target_os = "linux", target_os = "breenix"))]
pub fn interface_index(name: &[u8]) -> io::Result<u32> {
    let mut request = [0; crate::netcfg::IFREQ];
    // The name's field is 16 bytes, and the last of them ends it.
    if name.is_empty() || name.len() > 15 || name.contains(&0) {
        return Err(io::ErrorKind::NotFound.into());
    }
    request[..name.len()].copy_from_slice(name);
    crate::netcfg::interface(0x8933, &mut request)?;
    Ok(u32::from_ne_bytes([
        request[16],
        request[17],
        request[18],
        request[19],
    ]))
}

/// The name of the interface with this index.
#[cfg(any(target_os = "linux", target_os = "breenix"))]
pub fn interface_name(index: u32) -> Option<Vec<u8>> {
    let mut request = [0; crate::netcfg::IFREQ];
    request[16..20].copy_from_slice(&index.to_ne_bytes());
    crate::netcfg::interface(0x8910, &mut request).ok()?;
    request[..16]
        .split(|b| *b == 0)
        .next()
        .filter(|name| !name.is_empty())
        .map(Vec::from)
}

#[cfg(any(target_os = "macos", target_os = "freebsd"))]
pub fn interface_index(name: &[u8]) -> io::Result<u32> {
    // SAFETY: if_nametoindex(3) reads a terminated name.
    unsafe extern "C" {
        fn if_nametoindex(name: *const std::ffi::c_char) -> u32;
    }
    let name = std::ffi::CString::new(name)?;
    // SAFETY: the terminated name outlives the call.
    match unsafe { if_nametoindex(name.as_ptr()) } {
        0 => Err(io::Error::last_os_error()),
        index => Ok(index),
    }
}

#[cfg(any(target_os = "macos", target_os = "freebsd"))]
pub fn interface_name(index: u32) -> Option<Vec<u8>> {
    // SAFETY: if_indextoname(3) writes at most IF_NAMESIZE (16) bytes.
    unsafe extern "C" {
        fn if_indextoname(index: u32, name: *mut u8) -> *mut u8;
    }
    let mut name = [0u8; 16];
    // SAFETY: the buffer holds the 16 bytes the call may write.
    if unsafe { if_indextoname(index, name.as_mut_ptr()) }.is_null() {
        return None;
    }
    name.split(|b| *b == 0).next().map(Vec::from)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(level: i32, kind: i32, data: &[u8]) -> Vec<u8> {
        let length = host::CONTROL_HEADER + data.len();
        let mut record = (length as Length).to_ne_bytes().to_vec();
        record.extend(level.to_ne_bytes());
        record.extend(kind.to_ne_bytes());
        record.resize(host::CONTROL_HEADER, 0);
        record.extend(data);
        record.resize(length.next_multiple_of(host::ALIGN), 0);
        record
    }

    #[test]
    fn hops_and_time_come_from_the_control_messages() {
        let mut time = 1_700_000_000u64.to_ne_bytes().to_vec();
        time.extend(250_000u64.to_ne_bytes());
        let (level, kind) = *host::HOPS_DATA.last().unwrap();
        let mut control = record(level, kind, &64u32.to_ne_bytes());
        control.extend(record(host::TIMESTAMP.0, host::TIMESTAMP_DATA, &time));
        let message = details(&control);
        assert_eq!(message.hops, Some(64));
        assert_eq!(
            message.time,
            Some(SystemTime::UNIX_EPOCH + Duration::from_millis(1_700_000_000_250))
        );
        // A record that claims more than there is ends the list.
        let message = details(&control[..control.len() - 8]);
        assert_eq!((message.hops, message.time), (Some(64), None));
    }

    /// The reporter is the router in the control message, and an error the
    /// kernel itself found is not one from the network.
    #[cfg(target_os = "linux")]
    #[test]
    fn an_error_names_the_router_that_reported_it() {
        let mut data = vec![113, 0, 0, 0, 3, 1, 3, 0];
        data.extend(1300u32.to_ne_bytes());
        data.extend([0; 4]);
        data.extend(
            Address::of(SocketAddr::V6(SocketAddrV6::new(
                Ipv6Addr::LOCALHOST,
                0,
                0,
                7,
            )))
            .0,
        );
        let (level, kind) = host::ERRORS[1];
        let message = details(&record(level, kind, &data));
        let target = Ipv6Addr::UNSPECIFIED.into();
        assert_eq!(
            message.trouble,
            Some(Trouble {
                target,
                kind: 1,
                code: 3,
                info: 1300
            })
        );
        assert_eq!(
            message.from,
            Some(SocketAddrV6::new(Ipv6Addr::LOCALHOST, 0, 0, 7).into())
        );
        data[4] = 1;
        assert_eq!(details(&record(level, kind, &data)).trouble, None);
        // One about an IPv4 packet has the shorter address.
        data[4..7].copy_from_slice(&[2, 3, 1]);
        data.truncate(16);
        data.extend([2, 0, 0, 0, 10, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0]);
        let (level, kind) = host::ERRORS[0];
        let message = details(&record(level, kind, &data));
        assert_eq!(
            message.trouble,
            Some(Trouble {
                target,
                kind: 3,
                code: 1,
                info: 1300
            })
        );
        assert_eq!(message.from, Some("10.0.0.1:0".parse().unwrap()));
    }

    #[test]
    fn an_ipv4_header_is_taken_off_with_its_options() {
        let mut data = vec![
            0x46, 0, 0, 28, 0, 0, 0, 0, 61, 1, 0, 0, 10, 0, 0, 1, 10, 0, 0, 2, 1, 1, 1, 0,
        ];
        data.extend([0, 0, 0xff, 0xff]);
        let mut message = Message {
            size: 28,
            ..details(&[])
        };
        message.without_header(&mut data);
        assert_eq!(
            (message.size, message.hops, &message.options[..]),
            (4, Some(61), &[1, 1, 1, 0][..])
        );
        assert_eq!(data[..4], [0, 0, 0xff, 0xff]);
        // A header that claims more than there is leaves nothing.
        let mut message = Message {
            size: 3,
            ..details(&[])
        };
        message.without_header(&mut [0x4f, 0, 0]);
        assert_eq!(message.size, 0);
    }
}
