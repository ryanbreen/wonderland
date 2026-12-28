//! How a connection starts: from which interface, address, and port, and with
//! what marks on its packets.
use super::{doh, message, reason, trace, Error, Options, Result};
use crate::options::ports;
use bu_http::url::split;
use bu_inet::Family;
use bu_sys::socket::{self, Setting};
use std::{
    io,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream, UdpSocket},
    os::fd::{AsFd, BorrowedFd, OwnedFd},
    time::Duration,
};

/// What the options ask of a socket before it connects.
#[derive(Clone, Default)]
pub(crate) struct Origin {
    /// --mptcp
    multipath: bool,
    /// --tcp-fastopen
    pub(crate) early: bool,
    /// --ip-tos
    service: Option<i32>,
    /// --vlan-priority
    priority: Option<i32>,
    /// --local-port
    ports: Option<(u16, u16)>,
    /// The interface of --interface, where the system can hold a socket to one.
    device: Option<Vec<u8>>,
    /// The addresses to start from, or None for any.
    addresses: Option<Vec<IpAddr>>,
    /// What --interface names, for messages.
    name: String,
}

/// The start of a connection failed, and not the connection.
#[derive(Debug)]
struct Unbound(String);
impl std::fmt::Display for Unbound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for Unbound {}
/// The error of a socket that could not start where it should.
pub(crate) fn unbound(error: &io::Error) -> Option<Error> {
    let unbound = error.get_ref()?.downcast_ref::<Unbound>()?;
    Some(message(45, unbound.to_string()))
}

/// The parts of --interface: an interface, a host, and whether the first can
/// also be a host.
#[derive(Debug, PartialEq)]
pub(crate) struct Named<'a> {
    device: Option<&'a [u8]>,
    host: Option<&'a [u8]>,
    either: bool,
}
/// Read NAME, if!NAME, host!NAME, or ifhost!NAME!HOST.
pub(crate) fn named(text: &[u8]) -> Option<Named<'_>> {
    let full = |text: &[u8]| !text.is_empty();
    let (device, host, either) = if let Some(name) = text.strip_prefix(b"if!") {
        (Some(name), None, false)
    } else if let Some(name) = text.strip_prefix(b"host!") {
        (None, Some(name), false)
    } else if let Some(both) = text.strip_prefix(b"ifhost!") {
        let (device, host) = split(both, b'!');
        (Some(device), Some(host), false)
    } else {
        (Some(text), None, true)
    };
    let good = device.is_none_or(full) && host.is_none_or(full);
    good.then_some(Named {
        device,
        host,
        either,
    })
}

/// The value of --ip-tos: a number, or one of the names of RFC 2474, RFC 2597,
/// RFC 3246, RFC 5865, RFC 3168, RFC 8622, and RFC 1349.
pub(crate) fn service(text: &[u8]) -> Option<u64> {
    let text = std::str::from_utf8(text).ok()?;
    if text.starts_with(|c: char| c.is_ascii_digit()) {
        return text.parse().ok();
    }
    let digits = |rest: &str| -> Option<Vec<u64>> {
        let digit = |c: char| c.to_digit(10).map(u64::from);
        rest.chars().map(digit).collect()
    };
    if let Some(class) = text.strip_prefix("CS").and_then(digits) {
        return match class[..] {
            [class @ 0..=7] => Some(class << 5),
            _ => None,
        };
    }
    if let Some(class) = text.strip_prefix("AF").and_then(digits) {
        return match class[..] {
            [class @ 1..=4, drop @ 1..=3] => Some(class << 5 | drop << 3),
            _ => None,
        };
    }
    Some(match text {
        "EF" => 0xb8,
        "VOICE-ADMIT" => 0xb0,
        "ECT1" => 1,
        "ECT0" | "LOWCOST" | "MINCOST" => 2,
        "CE" => 3,
        "LE" | "RELIABILITY" => 4,
        "THROUGHPUT" => 8,
        "LOWDELAY" => 0x10,
        _ => return None,
    })
}

/// Whether the system can hold a socket to this interface.
fn holds(name: &[u8]) -> bool {
    let any = SocketAddr::from((Ipv4Addr::UNSPECIFIED, 0));
    let socket = socket::create(any, socket::Kind::Datagram);
    socket.is_ok_and(|socket| socket::set_interface(socket.as_fd(), name).is_ok())
}
/// Every address of an interface, or None if there is no such interface.
fn every(name: &[u8]) -> Option<Vec<IpAddr>> {
    let all = bu_sys::network_interfaces().ok()?.into_iter();
    let own = all.filter(|entry| entry.name.as_encoded_bytes() == name);
    let own: Vec<_> = own.map(|entry| entry.address).collect();
    (!own.is_empty()).then_some(own)
}
/// The same without the addresses of the link alone, which do for no server that is further
/// away.
pub(crate) fn owned(name: &[u8]) -> Option<Vec<IpAddr>> {
    let near = |ip: &IpAddr| matches!(ip, IpAddr::V6(ip) if ip.is_unicast_link_local());
    Some(every(name)?.into_iter().filter(|ip| !near(ip)).collect())
}
/// The system's own lookup, also with --doh-url.
pub(crate) fn found(name: &[u8]) -> Option<Vec<IpAddr>> {
    let found = doh::system(name, 0, Family::Any).ok()?;
    Some(found.into_iter().map(|address| address.ip()).collect())
}

impl Origin {
    /// `early` tells that --tcp-fastopen can do some good.
    pub(crate) fn read(opts: &Options, early: bool) -> Result<Self> {
        let number = |name| opts.number(name).map(|n| n as i32);
        let mut origin = Self {
            multipath: opts.has("mptcp"),
            early: early && opts.has("tcp-fastopen"),
            service: opts
                .get("ip-tos")
                .and_then(service)
                .map(|value| value as i32),
            priority: number("vlan-priority"),
            ports: opts.get("local-port").and_then(ports),
            ..Self::default()
        };
        let Some(named) = opts.get("interface").and_then(named) else {
            return Ok(origin);
        };
        let missing = |name: &[u8], what: &str| {
            let name = String::from_utf8_lossy(name);
            let text = format!("Couldn't bind to {what}'{name}' with errno 19: No such device");
            message(45, text)
        };
        let shown = named.host.or(named.device).unwrap_or_default();
        origin.name = String::from_utf8_lossy(shown).into_owned();
        if let Some(name) = named.device {
            if holds(name) {
                origin.device = Some(name.to_vec());
            } else {
                origin.addresses = owned(name);
                if origin.addresses.is_none() && named.either {
                    origin.addresses = found(name);
                }
                if origin.addresses.is_none() {
                    let what = if named.either { "" } else { "interface " };
                    return Err(missing(name, what));
                }
            }
        }
        if let Some(name) = named.host {
            let mut all = found(name).ok_or_else(|| missing(name, ""))?;
            if let Some(device) = named.device.filter(|_| origin.device.is_none()) {
                // The system cannot hold a socket to the interface, so the address has to.
                let own = every(device).unwrap_or_default();
                all.retain(|ip| own.contains(ip));
                if all.is_empty() {
                    let (name, device) = (
                        String::from_utf8_lossy(name),
                        String::from_utf8_lossy(device),
                    );
                    let text = format!("'{name}' is no address of the interface '{device}'");
                    return Err(message(45, text));
                }
            }
            origin.addresses = Some(all);
        }
        Ok(origin)
    }
    /// The same for the second connection of FTP.
    pub(crate) fn second(&self) -> Self {
        Self {
            multipath: false,
            early: false,
            ports: None,
            ..self.clone()
        }
    }
    /// Mark a socket, and have it start at `port` of the right address.
    fn bind(&self, socket: BorrowedFd, to: SocketAddr, port: u16) -> io::Result<()> {
        let service = match to {
            SocketAddr::V4(_) => Setting::TypeOfService,
            SocketAddr::V6(_) => Setting::TrafficClass,
        };
        // The first of the two sets the other as well. Neither is a reason to stop.
        if let Some(value) = self.service {
            let _ = socket::set(socket, service, value);
        }
        if let Some(value) = self.priority {
            let _ = socket::set(socket, Setting::Priority, value);
        }
        let wrong = |error: io::Error| {
            let number = error.raw_os_error().unwrap_or_default();
            let text = format!("bind failed with errno {number}: {}", reason(&error));
            io::Error::new(error.kind(), Unbound(text))
        };
        if let Some(name) = &self.device {
            socket::set_interface(socket, name).map_err(wrong)?;
        }
        let any: IpAddr = match to {
            SocketAddr::V4(_) => Ipv4Addr::UNSPECIFIED.into(),
            SocketAddr::V6(_) => Ipv6Addr::UNSPECIFIED.into(),
        };
        let from = match &self.addresses {
            None if port == 0 => return Ok(()),
            None => any,
            // No way leads from an address of one kind to one of the other.
            Some(all) => *all
                .iter()
                .find(|ip| ip.is_ipv4() == to.is_ipv4())
                .ok_or(io::ErrorKind::ConnectionRefused)?,
        };
        socket::set_local(socket, SocketAddr::new(from, port)).map_err(wrong)
    }
    /// Make a socket that starts at the first of the ports that is free.
    fn start(
        &self,
        to: SocketAddr,
        create: impl Fn() -> io::Result<OwnedFd>,
    ) -> io::Result<OwnedFd> {
        let (first, last) = self.ports.unwrap_or_default();
        let mut port = first;
        loop {
            let socket = create()?;
            match self.bind(socket.as_fd(), to, port) {
                Err(e) if e.kind() == io::ErrorKind::AddrInUse && port < last => port += 1,
                result => return result.map(|()| socket),
            }
        }
    }
    /// Connect to an address. `lost` hears why that failed, and from where it was tried.
    pub(crate) fn connect(
        &self,
        address: SocketAddr,
        limit: Option<Duration>,
        lost: impl FnOnce(&io::Error, Option<SocketAddr>),
    ) -> io::Result<(TcpStream, SocketAddr)> {
        if limit == Some(Duration::ZERO) {
            return Err(io::ErrorKind::TimedOut.into());
        }
        let tcp = self.start(address, || {
            let tcp = match self.multipath {
                true => socket::create_multipath(address)?,
                false => socket::create(address, socket::Kind::Stream)?,
            };
            if self.early {
                // Only a speedup, so a system without it is no reason to stop.
                let _ = socket::set(tcp.as_fd(), Setting::FastOpen, 1);
            }
            Ok(tcp)
        })?;
        let gone = socket::set_remote(tcp.as_fd(), address, limit);
        let tcp = TcpStream::from(tcp);
        if let Err(e) = gone {
            lost(&e, tcp.local_addr().ok());
            return Err(e);
        }
        tcp.set_read_timeout(limit)?;
        tcp.set_write_timeout(limit)?;
        // The socket of --tcp-fastopen does not know its other end yet.
        Ok((tcp, address))
    }
    /// A socket for packets to this address.
    pub(crate) fn packets(&self, to: SocketAddr) -> io::Result<UdpSocket> {
        let socket = self.start(to, || socket::create(to, socket::Kind::Datagram))?;
        Ok(socket.into())
    }
    /// Whether anything here changes how a packet goes out.
    pub(crate) fn plain(&self) -> bool {
        let source = self.device.is_none() && self.addresses.is_none() && self.ports.is_none();
        source && self.service.is_none() && self.priority.is_none()
    }
    /// Tell where a connection started.
    pub(crate) fn tell(&self, to: SocketAddr, from: Option<SocketAddr>) {
        if !trace::on() {
            return;
        }
        let name = &self.name;
        if self.device.is_some() {
            trace::info(&format!("socket successfully bound to interface '{name}'"));
        }
        let Some(from) = from else {
            return;
        };
        if self.addresses.is_some() {
            let family = if to.is_ipv4() { 2 } else { 10 };
            let ip = from.ip();
            trace::info(&format!(
                "Name '{name}' family {family} resolved to '{ip}' family {family}"
            ));
        }
        if self.addresses.is_some() || self.ports.is_some() {
            let port = self.ports.map_or(0, |_| from.port());
            trace::info(&format!("Local port: {port}"));
        }
    }
}

#[test]
fn the_forms_of_interface() {
    let read = |text: &'static str| {
        named(text.as_bytes()).map(|named| {
            let text =
                |part: Option<&[u8]>| String::from_utf8_lossy(part.unwrap_or(b"-")).into_owned();
            (text(named.device), text(named.host), named.either)
        })
    };
    let want = |device: &str, host: &str, either| Some((device.into(), host.into(), either));
    assert_eq!(read("lo"), want("lo", "-", true));
    assert_eq!(read("if!lo"), want("lo", "-", false));
    assert_eq!(read("host!h"), want("-", "h", false));
    assert_eq!(read("ifhost!lo!h"), want("lo", "h", false));
    for wrong in ["if!", "host!", "ifhost!lo", "ifhost!!h", ""] {
        assert_eq!(read(wrong), None, "{wrong}");
    }
}

/// The names as Debian's curl puts them on its packets.
#[test]
fn types_of_service() {
    for (name, want) in [
        ("CS0", 0),
        ("CS7", 0xe0),
        ("AF11", 0x28),
        ("AF23", 0x58),
        ("AF43", 0x98),
        ("EF", 0xb8),
        ("255", 255),
        ("010", 10),
    ] {
        assert_eq!(service(name.as_bytes()), Some(want), "{name}");
    }
    for name in ["CS8", "CS", "CS12", "AF14", "AF1", "ef", "", "0x20", "CS1 "] {
        assert_eq!(service(name.as_bytes()), None, "{name}");
    }
}

/// Without a way to hold a socket to an interface, an address elsewhere would lead out of
/// another one.
#[cfg(target_os = "macos")]
#[test]
fn an_address_belongs_to_its_interface() {
    let read = |value: &str| {
        let origin = Origin::read(&crate::options::sample(&["--interface", value]), false);
        origin.map(|origin| origin.addresses.unwrap_or_default())
    };
    let own: IpAddr = Ipv4Addr::LOCALHOST.into();
    assert_eq!(read("ifhost!lo0!127.0.0.1"), Ok(vec![own]));
    assert_eq!(read("ifhost!lo0!192.0.2.1").unwrap_err().0, 45);
}
