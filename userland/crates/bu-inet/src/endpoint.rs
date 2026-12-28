use crate::Family;
use std::{
    fs::File,
    io::{self, Read},
    net::{IpAddr, SocketAddr, SocketAddrV6, TcpStream, UdpSocket},
    os::fd::{AsFd, BorrowedFd},
    time::Duration,
};

/// Each hosts, services, or resolver snapshot is limited to one MiB.
pub fn config(path: &str) -> io::Result<Vec<u8>> {
    let mut b = Vec::new();
    File::open(path)?.take(1048577).read_to_end(&mut b)?;
    if b.len() > 1048576 {
        return Err(io::Error::other("network configuration too large"));
    }
    Ok(b)
}
pub fn fields(line: &[u8]) -> impl Iterator<Item = &[u8]> {
    line.split(|b| matches!(b, b'#' | b';'))
        .next()
        .unwrap_or_default()
        .split(u8::is_ascii_whitespace)
        .filter(|s| !s.is_empty())
}
/// The first name /etc/hosts gives an address.
pub fn hosts_name(ip: IpAddr) -> Option<Vec<u8>> {
    config("/etc/hosts")
        .ok()?
        .split(|b| *b == b'\n')
        .find_map(|line| {
            let mut words = fields(line);
            (words.next().and_then(crate::parse_ip) == Some(ip))
                .then(|| words.next().map(Vec::from))
                .flatten()
        })
}
pub fn service(name: &[u8], proto: &[u8]) -> io::Result<u16> {
    if let Ok(p) = std::str::from_utf8(name).unwrap_or("").parse() {
        return Ok(p);
    }
    for line in config("/etc/services")?.split(|b| *b == 10) {
        let mut f = fields(line);
        if let (Some(n), Some(value)) = (f.next(), f.next()) {
            if n == name || f.any(|a| a == name) {
                let mut v = value.split(|b| *b == b'/');
                if let (Some(p), Some(kind)) = (v.next(), v.next()) {
                    if kind == proto {
                        if let Ok(port) = std::str::from_utf8(p).unwrap_or("").parse() {
                            return Ok(port);
                        }
                    }
                }
            }
        }
    }
    Err(io::Error::other("unknown service"))
}
/// An address in numbers. An IPv6 one can name its interface after a `%`, as
/// link-local ones have to (RFC 4007).
pub fn numeric(text: &[u8], port: u16) -> Option<SocketAddr> {
    if let Some(ip) = crate::parse_ip(text) {
        return Some(SocketAddr::new(ip, port));
    }
    let at = text.iter().position(|b| *b == b'%')?;
    let zone = &text[at + 1..];
    let number = std::str::from_utf8(zone).ok().and_then(|z| z.parse().ok());
    match crate::parse_ip(&text[..at])? {
        IpAddr::V4(_) => None,
        IpAddr::V6(ip) => {
            let zone = number.or_else(|| bu_sys::icmp6::interface_index(zone).ok())?;
            Some(SocketAddrV6::new(ip, port, 0, zone).into())
        }
    }
}
/// The addresses of a host, of both kinds.
pub fn endpoints(host: &[u8], port: u16) -> io::Result<Vec<SocketAddr>> {
    endpoints_of(host, port, Family::Any)
}
/// The addresses of a host. For `V4` and `V6`, name servers are asked only for that kind, so
/// that nothing about the other one, said or lost, can end the lookup.
pub fn endpoints_of(host: &[u8], port: u16, family: Family) -> io::Result<Vec<SocketAddr>> {
    named_endpoints(host, port, family).map(|(_, addresses)| addresses)
}
/// The same, after the canonical name of the host where the lookup gives one,
/// and the name that was asked for elsewhere.
pub fn named_endpoints(
    host: &[u8],
    port: u16,
    family: Family,
) -> io::Result<(Vec<u8>, Vec<SocketAddr>)> {
    if let Some(address) = numeric(host, port) {
        return match family.has(&address) {
            true => Ok((host.to_vec(), vec![address])),
            false => Err(io::Error::other(OTHER_FAMILY)),
        };
    }
    if let Some((own, found)) = listed(host, port, family) {
        // The order of the lines says nothing: localhost is ::1 before 127.0.0.1.
        let found = crate::stub::order(found.iter().map(SocketAddr::ip).collect());
        let found = found.into_iter().map(|ip| SocketAddr::new(ip, port));
        return Ok((own, found.collect()));
    }
    let name = std::str::from_utf8(host).map_err(io::Error::other)?;
    let (own, mut addresses) = system(name, port, family)?;
    addresses.retain(|address| family.has(address));
    match addresses.is_empty() {
        true => Err(io::Error::other(NO_ADDRESS)),
        false => Ok((own, addresses)),
    }
}
/// What a line of the hosts file with this address gives a program that wants IPv4 alone. As
/// seen of Debian's C library, a name of ::1 is this machine there too.
pub(crate) fn four(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V6(own) if own.is_loopback() => std::net::Ipv4Addr::LOCALHOST.into(),
        IpAddr::V6(own) => own.to_ipv4_mapped().map_or(ip, IpAddr::V4),
        IpAddr::V4(_) => ip,
    }
}
/// The same from the hosts file alone.
pub fn listed(host: &[u8], port: u16, family: Family) -> Option<(Vec<u8>, Vec<SocketAddr>)> {
    let mut canonical = None;
    let mut addresses = Vec::new();
    for line in config("/etc/hosts").ok()?.split(|b| *b == 10) {
        let mut f = fields(line);
        if let Some(ip) = f.next().and_then(crate::parse_ip) {
            let ip = if family == Family::V4 { four(ip) } else { ip };
            let address = SocketAddr::new(ip, port);
            let names: Vec<_> = f.collect();
            if family.has(&address) && names.iter().any(|n| n.eq_ignore_ascii_case(host)) {
                canonical.get_or_insert(names[0].to_vec());
                if !addresses.contains(&address) {
                    addresses.push(address);
                }
            }
        }
    }
    canonical.map(|name| (name, addresses))
}
/// What the system says about a name that the hosts file does not list.
#[cfg(any(target_os = "breenix", all(target_os = "linux", target_env = "musl")))]
fn system(name: &str, port: u16, family: Family) -> io::Result<(Vec<u8>, Vec<SocketAddr>)> {
    let (own, found) = crate::stub::lookup(name.as_bytes(), family)?;
    let found = found.into_iter().map(|ip| SocketAddr::new(ip, port));
    Ok((own, found.collect()))
}
#[cfg(not(any(target_os = "breenix", all(target_os = "linux", target_env = "musl"))))]
fn system(name: &str, port: u16, family: Family) -> io::Result<(Vec<u8>, Vec<SocketAddr>)> {
    let found = match family {
        Family::V4 | Family::V6 => {
            bu_sys::resolve_family(name.as_bytes(), port, family == Family::V6)?
        }
        _ => std::net::ToSocketAddrs::to_socket_addrs(&(name, port))?.collect(),
    };
    Ok((name.into(), found))
}
/// The canonical name of a host and its addresses, with the one first that a
/// connection would use.
#[cfg(any(target_os = "breenix", all(target_os = "linux", target_env = "musl")))]
pub fn host(name: &[u8]) -> io::Result<(Vec<u8>, Vec<IpAddr>)> {
    crate::stub::host(name)
}
#[cfg(any(
    all(target_os = "linux", not(target_env = "musl")),
    target_os = "macos",
    target_os = "freebsd"
))]
pub fn host(name: &[u8]) -> io::Result<(Vec<u8>, Vec<IpAddr>)> {
    bu_sys::resolve_host(name)
}
/// glibc's words for a lookup that failed. Each C library has its own.
pub fn lookup_reason(error: &io::Error) -> &'static str {
    let text = error.to_string();
    let words = [
        ("Try again", NO_ANSWER),
        ("Temporary failure", NO_ANSWER),
        // macOS and FreeBSD end this one with other words.
        ("No address associated with", NO_ADDRESS),
        (OTHER_FAMILY, OTHER_FAMILY),
    ];
    let known = words.iter().find(|(own, _)| text.contains(own));
    known.map_or(NO_HOST, |(_, reason)| *reason)
}
/// The name does not exist.
pub const NO_HOST: &str = "Name or service not known";
/// The name servers do not answer, or cannot tell.
pub const NO_ANSWER: &str = "Temporary failure in name resolution";
/// The name is there, and has no address of the kind that was asked for.
pub const NO_ADDRESS: &str = "No address associated with hostname";
pub(crate) const OTHER_FAMILY: &str = "Address family for hostname not supported";
pub use bu_sys::errno::reason;

pub fn try_addresses<T>(
    addresses: &[SocketAddr],
    mut attempt: impl FnMut(SocketAddr) -> io::Result<T>,
) -> io::Result<T> {
    let mut last = io::Error::other("no address");
    for &addr in addresses {
        match attempt(addr) {
            Ok(value) => return Ok(value),
            Err(e) => last = e,
        }
    }
    Err(last)
}
pub fn connect(addr: SocketAddr, timeout: Option<Duration>) -> io::Result<TcpStream> {
    let s = match timeout {
        // The system takes no limit of zero, which is one that has passed.
        Some(Duration::ZERO) => return Err(io::ErrorKind::TimedOut.into()),
        Some(t) => TcpStream::connect_timeout(&addr, t)?,
        None => TcpStream::connect(addr)?,
    };
    s.set_read_timeout(timeout)?;
    s.set_write_timeout(timeout)?;
    Ok(s)
}
pub fn udp(addr: SocketAddr, timeout: Option<Duration>) -> io::Result<UdpSocket> {
    let s = UdpSocket::bind(SocketAddr::new(
        if addr.is_ipv4() {
            std::net::Ipv4Addr::UNSPECIFIED.into()
        } else {
            std::net::Ipv6Addr::UNSPECIFIED.into()
        },
        0,
    ))?;
    s.set_read_timeout(timeout)?;
    s.set_write_timeout(timeout)?;
    Ok(s)
}
/// A socket for one server, which hears at once when none is there or when a
/// router says that it cannot be reached.
pub fn udp_to(server: SocketAddr, timeout: Option<Duration>) -> io::Result<UdpSocket> {
    let socket = udp(server, timeout)?;
    bu_sys::udp::hear(&socket);
    socket.connect(server)?;
    Ok(socket)
}
/// inet_ntop also writes a dotted suffix for deprecated compatible IPv6.
pub fn presentation(ip: IpAddr) -> String {
    if let IpAddr::V6(v) = ip {
        if (65536..=u32::MAX as u128).contains(&v.to_bits()) {
            return format!("::{}", std::net::Ipv4Addr::from_bits(v.to_bits() as u32));
        }
    }
    ip.to_string()
}
/// Wait for socket or unbuffered keyboard input, including hangup.
pub fn ready(
    fd: &impl AsFd,
    keyboard: bool,
    timeout: Option<Duration>,
) -> io::Result<(bool, bool)> {
    let stdin = io::stdin();
    ready_either(fd, keyboard.then(|| stdin.as_fd()), timeout)
}
/// Wait for a socket or for other input, including hangup.
pub fn ready_either(
    fd: &impl AsFd,
    input: Option<BorrowedFd<'_>>,
    timeout: Option<Duration>,
) -> io::Result<(bool, bool)> {
    #[cfg(not(target_os = "breenix"))]
    {
        let (r, _, i) = bu_sys::terminal::poll_terminal(
            fd.as_fd(),
            input,
            false,
            timeout.map_or(-1, |d| d.as_millis().min(i32::MAX as u128) as i32),
        )?;
        Ok((r, i))
    }
    #[cfg(target_os = "breenix")]
    {
        use libbreenix::{
            error::Error,
            io::{poll_events::POLLIN, poll_ns, PollFd},
            Fd,
        };
        use std::os::fd::AsRawFd;
        let other = input.map_or(Fd::STDIN, |fd| Fd::from_raw(fd.as_raw_fd() as u64));
        let mut fds = [
            PollFd::new(Fd::from_raw(fd.as_fd().as_raw_fd() as u64), POLLIN),
            PollFd::new(other, POLLIN),
        ];
        poll_ns(
            &mut fds[..1 + usize::from(input.is_some())],
            timeout.map(|d| d.as_nanos() as u64),
        )
        .map_err(|Error::Os(e)| io::Error::from_raw_os_error(e as i32))?;
        Ok((fds[0].revents != 0, fds[1].revents != 0))
    }
}
