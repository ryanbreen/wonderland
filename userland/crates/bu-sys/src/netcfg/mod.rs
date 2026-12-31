//! Network configuration: the interface, neighbour, and route requests of
//! netdevice(7), arp(7), and route(8), and rtnetlink(7) route changes.
//!
//! Each request names one of the operations below, so the kernel never reads
//! or writes past the fixed record it is given. Linux and Breenix take the
//! Linux numbers. Other hosts refuse every request as unsupported.

#[cfg(any(target_os = "linux", target_os = "breenix"))]
mod linux;
#[cfg(not(any(target_os = "linux", target_os = "breenix")))]
mod macos;

#[cfg(any(target_os = "linux", target_os = "breenix"))]
use linux as backend;
#[cfg(not(any(target_os = "linux", target_os = "breenix")))]
use macos as backend;

use std::io::{ErrorKind, Result};

/// The size of struct ifreq on LP64 hosts.
pub const IFREQ: usize = 40;
/// The size of struct arpreq.
pub const ARPREQ: usize = 68;
/// The size of struct rtentry on LP64 hosts.
pub const RTENTRY: usize = 120;
/// The size of struct in6_ifreq: an address, the length of its prefix, and
/// the index of the interface.
pub const IN6_IFREQ: usize = 24;
/// The size of struct in6_rtmsg on LP64 hosts.
pub const IN6_RTMSG: usize = 80;
/// Where struct rtentry holds its device-name pointer.
const RT_DEV: std::ops::Range<usize> = 88..96;

/// The ifreq operations of netdevice(7) that the network commands use.
/// SIOCSIFNAME reads ifr_newname, and SIOCADDMULTI and SIOCDELMULTI read
/// ifr_hwaddr, and SIOCGIFNAME reads ifr_ifindex and writes ifr_name, each
/// within the ifreq.
const INTERFACE: [u32; 22] = [
    0x8910, // SIOCGIFNAME
    0x8913, // SIOCGIFFLAGS
    0x8914, // SIOCSIFFLAGS
    0x8915, // SIOCGIFADDR
    0x8916, // SIOCSIFADDR
    0x8917, // SIOCGIFDSTADDR
    0x8918, // SIOCSIFDSTADDR
    0x8919, // SIOCGIFBRDADDR
    0x891a, // SIOCSIFBRDADDR
    0x891b, // SIOCGIFNETMASK
    0x891c, // SIOCSIFNETMASK
    0x8921, // SIOCGIFMTU
    0x8922, // SIOCSIFMTU
    0x8923, // SIOCSIFNAME
    0x8924, // SIOCSIFHWADDR
    0x8927, // SIOCGIFHWADDR
    0x8931, // SIOCADDMULTI
    0x8932, // SIOCDELMULTI
    0x8933, // SIOCGIFINDEX
    0x8942, // SIOCGIFTXQLEN
    0x8943, // SIOCSIFTXQLEN
    0x8970, // SIOCGIFMAP
];
const SIOCGIFCONF: u32 = 0x8912;
const SIOCSIFADDR: u32 = 0x8916;
const SIOCDIFADDR: u32 = 0x8936;
/// Breenix's device-private DHCP requests: start and renew. Their
/// numbers are in SIOCDEVPRIVATE's range, which means something else to
/// every other kernel's drivers.
const DHCP: [u32; 2] = [0x89f0, 0x89f1];
const SIOCDARP: u32 = 0x8953;
const SIOCSARP: u32 = 0x8955;
const SIOCADDRT: u32 = 0x890b;
const SIOCDELRT: u32 = 0x890c;

/// Run one netdevice(7) request on an ifreq.
pub fn interface(request: u32, ifreq: &mut [u8; IFREQ]) -> Result<()> {
    let private = cfg!(target_os = "breenix") && DHCP.contains(&request);
    if !INTERFACE.contains(&request) && !private {
        return Err(ErrorKind::InvalidInput.into());
    }
    backend::ioctl(Family::Inet, request, ifreq)
}

/// Run one request of netdevice(7)'s SIOCETHTOOL about a network port. The
/// record begins with the request's number, and the answer takes its place.
pub fn port(name: &[u8; 16], record: &mut [u8]) -> Result<()> {
    if record.len() < 4 {
        return Err(ErrorKind::InvalidInput.into());
    }
    backend::port(name, record)
}

/// The address family of the socket that takes a request.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Family {
    Inet,
    Inet6,
}

/// Add or delete one IPv6 address: ipv6(7)'s in6_ifreq.
pub fn address6(add: bool, record: &mut [u8; IN6_IFREQ]) -> Result<()> {
    let request = if add { SIOCSIFADDR } else { SIOCDIFADDR };
    backend::ioctl(Family::Inet6, request, record)
}

/// The names that have an IPv4 address, aliases such as eth0:1 among them:
/// netdevice(7), SIOCGIFCONF. A name ends at its first zero byte.
pub fn addressed() -> Result<Vec<[u8; 16]>> {
    let mut room = 64;
    loop {
        let mut list = vec![0u8; room * IFREQ];
        // struct ifconf: the size of the list, then a pointer to it. The list
        // is exclusive and outlives the call, and the kernel writes no more
        // than the size.
        let mut conf = [0u8; 16];
        conf[..4].copy_from_slice(&(list.len() as i32).to_ne_bytes());
        conf[8..].copy_from_slice(&(list.as_mut_ptr() as u64).to_ne_bytes());
        backend::ioctl(Family::Inet, SIOCGIFCONF, &mut conf)?;
        let used = i32::from_ne_bytes([conf[0], conf[1], conf[2], conf[3]]) as usize;
        // A full list may lack some.
        if used < list.len() {
            let names = list[..used].chunks_exact(IFREQ);
            return Ok(names.map(|r| std::array::from_fn(|i| r[i])).collect());
        }
        if room > 1 << 20 {
            return Err(ErrorKind::OutOfMemory.into());
        }
        room *= 4;
    }
}

/// Add or delete one entry of the neighbor cache (arp(7)).
pub fn neighbor(add: bool, arpreq: &mut [u8; ARPREQ]) -> Result<()> {
    let request = if add { SIOCSARP } else { SIOCDARP };
    backend::ioctl(Family::Inet, request, arpreq)
}

/// Add or delete one route through the rtentry ioctl. The record's device
/// pointer is set here, to a terminated copy of `device` that outlives the
/// call; any pointer the caller left there is replaced.
pub fn route(add: bool, rtentry: &mut [u8; RTENTRY], device: Option<&[u8]>) -> Result<()> {
    let mut name = [0u8; 16];
    let pointer = match device {
        Some(d) if d.is_empty() || d.len() >= name.len() || d.contains(&0) => {
            return Err(ErrorKind::InvalidInput.into())
        }
        Some(d) => {
            name[..d.len()].copy_from_slice(d);
            name.as_ptr() as u64
        }
        None => 0,
    };
    rtentry[RT_DEV].copy_from_slice(&pointer.to_ne_bytes());
    let request = if add { SIOCADDRT } else { SIOCDELRT };
    backend::ioctl(Family::Inet, request, rtentry)
}

/// Add or delete one IPv6 route: ipv6(7)'s in6_rtmsg, which has no pointer.
pub fn route6(add: bool, message: &mut [u8; IN6_RTMSG]) -> Result<()> {
    let request = if add { SIOCADDRT } else { SIOCDELRT };
    backend::ioctl(Family::Inet6, request, message)
}

/// Send one rtnetlink(7) request to the kernel and return its first reply,
/// which must come from the kernel (port 0).
pub fn rtnetlink(request: &[u8]) -> Result<Vec<u8>> {
    if request.len() < 16 {
        return Err(ErrorKind::InvalidInput.into());
    }
    backend::rtnetlink(request)
}

/// The netlink(7) protocols the network commands use.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Netlink {
    /// NETLINK_ROUTE: links, addresses, routes, neighbours, and rules.
    Route = 0,
    /// NETLINK_SOCK_DIAG: sockets, sock_diag(7).
    SockDiag = 4,
    /// NETLINK_XFRM: the states and policies of IPsec.
    Xfrm = 6,
    /// NETLINK_NETFILTER: the tables of the firewall, in transactions.
    Netfilter = 12,
    /// NETLINK_GENERIC: the families that the kernel numbers as it loads them.
    Generic = 16,
}

/// Whether this kernel has a protocol of netlink(7). Breenix has the first two and the
/// firewall's, and older ones only the first or none.
pub fn answers(protocol: Netlink) -> bool {
    match protocol {
        _ if cfg!(target_os = "linux") => true,
        Netlink::Route | Netlink::SockDiag | Netlink::Netfilter | Netlink::Generic => {
            static ANSWERS: [std::sync::OnceLock<bool>; 4] =
                [const { std::sync::OnceLock::new() }; 4];
            let known = &ANSWERS[match protocol {
                Netlink::Route => 0,
                Netlink::SockDiag => 1,
                Netlink::Generic => 3,
                _ => 2,
            }];
            *known.get_or_init(|| backend::answers(protocol as i32))
        }
        _ => false,
    }
}

/// The most a kernel may answer one request with.
const ANSWER: usize = 64 << 20;

/// Send one netlink(7) request and return every message of the kernel's
/// answer. A request asks for a dump or for an acknowledgement, so the
/// answer ends with an NLMSG_DONE or NLMSG_ERROR message.
pub fn netlink(protocol: Netlink, request: &[u8]) -> Result<Vec<u8>> {
    const ACK_OR_DUMP: u16 = 0x4 | 0x300;
    if request.len() < 16 || u16::from_ne_bytes([request[6], request[7]]) & ACK_OR_DUMP == 0 {
        return Err(ErrorKind::InvalidInput.into());
    }
    let mut answer = Vec::new();
    backend::netlink(protocol as i32, request, &mut |datagram| {
        if answer.len() + datagram.len() > ANSWER {
            return Err(ErrorKind::OutOfMemory.into());
        }
        answer.extend_from_slice(datagram);
        ends(datagram)
    })?;
    Ok(answer)
}

/// What the kernel tells the multicast groups of a netlink(7) protocol: a
/// socket that has joined some.
pub struct Listener(backend::Listener);
impl Listener {
    pub fn join(protocol: Netlink, groups: &[u32]) -> Result<Self> {
        backend::Listener::join(protocol as i32, groups).map(Self)
    }
    /// Make room for this many bytes of what is told while the last of it is worked on.
    pub fn reserve(&self, bytes: usize) {
        self.0.reserve(bytes);
    }
    /// Listen as well to every network namespace that this one has a number
    /// for (NETLINK_LISTEN_ALL_NSID).
    pub fn everywhere(&self) -> Result<()> {
        self.0.everywhere()
    }
    /// The number of the namespace that the last datagram came from, or None
    /// for this one.
    pub fn namespace(&self) -> Option<u32> {
        self.0.namespace()
    }
    /// Wait for the next datagram, which holds whole messages.
    /// ErrorKind::OutOfMemory says that the kernel dropped some before it.
    pub fn next(&mut self) -> Result<Vec<u8>> {
        self.0.next()
    }
}

/// A conversation with the kernel over one netlink(7) socket: requests go out in datagrams, and
/// the messages that answer them come in. A transaction of the firewall needs it, because one
/// datagram of many messages draws an answer for each that fails, and none when all succeed.
pub struct Channel(backend::Listener);
impl Channel {
    pub fn open(protocol: Netlink) -> Result<Self> {
        let channel = backend::Listener::join(protocol as i32, &[])?;
        channel.explain();
        Ok(Self(channel))
    }
    /// Make room for a datagram of this many bytes to go out, and for its answers.
    pub fn reserve(&self, bytes: usize) {
        self.0.reserve(bytes);
    }
    /// Send one datagram, whose messages the kernel has worked on when this returns.
    pub fn send(&self, messages: &[u8]) -> Result<()> {
        self.0.send(messages)
    }
    /// Wait for the next datagram of the answer.
    pub fn next(&mut self) -> Result<Vec<u8>> {
        self.0.next()
    }
    /// The next datagram of the answer, or None when nothing waits to be read.
    pub fn waiting(&mut self) -> Result<Option<Vec<u8>>> {
        self.0.waiting()
    }
}

/// Whether a datagram of netlink(7) messages holds the answer's last one.
fn ends(mut datagram: &[u8]) -> Result<bool> {
    const NLMSG_ERROR: u16 = 2;
    const NLMSG_DONE: u16 = 3;
    while !datagram.is_empty() {
        let header = datagram.get(..16).ok_or(ErrorKind::InvalidData)?;
        let length = u32::from_ne_bytes([header[0], header[1], header[2], header[3]]) as usize;
        let kind = u16::from_ne_bytes([header[4], header[5]]);
        if length < 16 || length > datagram.len() {
            return Err(ErrorKind::InvalidData.into());
        }
        if matches!(kind, NLMSG_ERROR | NLMSG_DONE) {
            return Ok(true);
        }
        datagram = &datagram[length.next_multiple_of(4).min(datagram.len())..];
    }
    Ok(false)
}

pub mod packet;

/// Whether this host's kernel takes these requests and publishes the
/// proc(5) network tables the commands read.
pub fn supported() -> bool {
    cfg!(any(target_os = "linux", target_os = "breenix"))
}
