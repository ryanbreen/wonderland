//! TCP, UDP, and Unix connections from the command line, and checks of ports.
#![forbid(unsafe_code)]
mod options;
mod relay;

use bu_inet::{
    socks::{self, Place, Refusal},
    Family,
};
use bu_sys::{
    accounts::session::{read_password, Secret},
    socket::{self, Kind, Setting},
};
use options::{limited, usage, Options, Proxy, Request};
use relay::Packets;
use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, Read, Write},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream, UdpSocket},
    os::{
        fd::{AsFd, BorrowedFd, OwnedFd},
        unix::{
            ffi::OsStrExt,
            fs::{DirBuilderExt, FileTypeExt},
            net::{UnixDatagram, UnixListener, UnixStream},
        },
    },
    path::{Path, PathBuf},
    process::ExitCode,
    time::{Duration, Instant},
};

const USAGE: &str = "Usage: nc [-46bCDdFNnrStuvZz] [-i SECONDS] [-M TTL] [-m MINIMUM] [-T TOS]
          [-I SIZE] [-O SIZE] [-p PORT] [-q SECONDS] [-s ADDRESS] [-W PACKETS]
          [-w SECONDS] [-X 4|5|connect] [-x PROXY[:PORT]] [-P USER] HOST PORT...
       nc -l [-46CDdkNnStuvZ] [-s ADDRESS] [-p PORT] [ADDRESS] [PORT]
       nc -U [-CdklNuvz] [-s PATH] PATH";
const HELP: &str = "Copy between standard input and output and a TCP connection, UDP (-u), or a
Unix socket (-U).
  -4, -6       use IPv4 or IPv6 only
  -b           allow broadcast addresses
  -C           send CR LF for each line feed
  -D           turn on debugging of the socket
  -d           do not read standard input
  -F           hand the connected socket on over standard output, and end
  -I, -O SIZE  set the size of the receive or send buffer
  -i SECONDS   wait this long after each line sent
  -k           with -l, serve one client after another
  -l           listen for a connection; port 0 lets the system choose
  -M, -m TTL   set the time to live, or the least one to accept
  -N           end the sending side at the end of standard input
  -n           take numeric addresses only
  -P USER      the user for an HTTP proxy, which asks for the password
  -p PORT      use this source port, or listen on it
  -q SECONDS   as -N, and leave UDP this long after the end of standard input
  -r           take the ports in a random order
  -S           sign what goes over TCP with MD5, with a password that is asked for
  -s ADDRESS   use this source address
  -T TOS       set the type of service, by name or number
  -t           refuse the options that a TELNET server offers
  -v           describe connections and failures
  -W PACKETS   end after receiving this often
  -w SECONDS   give up after this long without a connection or data
  -X, -x       connect through a SOCKS or HTTP proxy
  -Z           use DCCP, on a system that has it
  -z           only check which ports are open
A PORT is a number, a service name, or a range LOW-HIGH.";

/// An error as standard error shows it. It is empty when a line said it
/// already, or when only -v would.
#[derive(Debug, Default)]
pub struct Failure {
    text: Vec<u8>,
}
fn fail(text: impl AsRef<[u8]>) -> Failure {
    Failure {
        text: text.as_ref().to_vec(),
    }
}
impl From<io::Error> for Failure {
    fn from(e: io::Error) -> Self {
        fail(format!("nc: {}", bu_inet::reason(&e)))
    }
}
const NO_SOURCE: &str = "nc: getaddrinfo: Address family for hostname not supported";

type Result<T> = std::result::Result<T, Failure>;

fn report(line: &[u8]) {
    let _ = io::stderr().write_all(&[line, b"\n"].concat());
}
fn stdin() -> io::Result<File> {
    Ok(File::from(io::stdin().as_fd().try_clone_to_owned()?))
}
fn stdout() -> io::Result<File> {
    Ok(File::from(io::stdout().as_fd().try_clone_to_owned()?))
}

/// The port a services file gives NAME for PROTO.
fn lookup_service(services: &[u8], name: &[u8], proto: &[u8]) -> Option<u16> {
    services.split(|b| *b == 10).find_map(|line| {
        let mut f = bu_inet::fields(line);
        let (n, value) = (f.next()?, f.next()?);
        if n != name && !f.any(|alias| alias == name) {
            return None;
        }
        let (port, kind) = value.split_at(value.iter().position(|b| *b == b'/')?);
        (&kind[1..] == proto).then(|| std::str::from_utf8(port).ok()?.parse().ok())?
    })
}
/// The name a services file gives PORT for PROTO, or `*`.
fn service_name(services: &[u8], port: u16, proto: &[u8]) -> Vec<u8> {
    let wanted = [port.to_string().as_bytes(), b"/", proto].concat();
    services
        .split(|b| *b == 10)
        .find_map(|line| {
            let mut f = bu_inet::fields(line);
            let name = f.next()?;
            (f.next()? == wanted.as_slice()).then(|| name.to_vec())
        })
        .unwrap_or_else(|| b"*".to_vec())
}
/// A port number in decimal, in the reference's words when it is not one.
fn port_number(text: &[u8]) -> Result<u16> {
    match limited(text, 1, 65535) {
        Ok(n) => Ok(n as u16),
        Err(problem) => {
            let words = format!("nc: port number {problem}: ");
            Err(fail([words.as_bytes(), text].concat()))
        }
    }
}
/// Each PORT operand: a number, a service name, or an inclusive range in
/// either order. All are checked before the first connection.
fn ports(operands: &[Vec<u8>], services: &[u8], proto: &[u8]) -> Result<Vec<u16>> {
    let mut list = Vec::new();
    for text in operands {
        if let Some(port) = lookup_service(services, text, proto) {
            list.push(port);
        } else if let Some(dash) = text
            .iter()
            .position(|b| *b == b'-')
            .filter(|_| text[0].is_ascii_digit())
        {
            let (low, high) = (port_number(&text[..dash])?, port_number(&text[dash + 1..])?);
            list.extend(low.min(high)..=low.max(high));
        } else {
            list.push(port_number(text)?);
        }
    }
    Ok(list)
}
/// The one port of -p, or of a listener, where 0 lets the system choose.
fn own_port(text: &[u8], services: &[u8], proto: &[u8]) -> Result<u16> {
    lookup_service(services, text, proto)
        .or_else(|| limited(text, 0, 65535).ok().map(|n| n as u16))
        .ok_or_else(|| fail("nc: getaddrinfo: Servname not supported for ai_socktype"))
}

/// How a connection line names the peer: the address alone for a numeric
/// host, or the host as given with the address in parentheses.
fn peer_label(host: &[u8], ip: IpAddr) -> Vec<u8> {
    let ip = ip.to_string();
    if bu_inet::parse_ip(host).is_some() {
        ip.into_bytes()
    } else {
        [host, b" (", ip.as_bytes(), b")"].concat()
    }
}
/// The name of an address for -v. An address without one stands for itself.
fn name(ip: IpAddr, o: &Options) -> Vec<u8> {
    let ip = ip.to_canonical();
    if o.numeric || ip.is_unspecified() {
        return ip.to_string().into_bytes();
    }
    bu_dns::name_of(ip, Duration::from_secs(2)).unwrap_or_else(|| ip.to_string().into_bytes())
}

/// The addresses of HOST, or the reason that there is none.
fn resolve(
    host: &[u8],
    port: u16,
    o: &Options,
) -> std::result::Result<Vec<SocketAddr>, &'static str> {
    const UNKNOWN: &str = "Name or service not known";
    if o.numeric && bu_inet::parse_ip(host).is_none() && !host.contains(&b':') {
        return Err(UNKNOWN);
    }
    let family = match (o.four, o.six) {
        (true, _) => Family::V4,
        (_, true) => Family::V6,
        _ => Family::Any,
    };
    let found = bu_inet::endpoints_of(host, port, family);
    let mut list = found.map_err(|e| bu_inet::lookup_reason(&e))?;
    // The hosts file has no order of preference, and IPv6 comes first in it.
    if list.iter().all(|a| a.ip().is_loopback()) {
        list.sort_by_key(SocketAddr::is_ipv4);
    }
    Ok(list)
}
fn addresses(host: &[u8], port: u16, o: &Options) -> Result<Vec<SocketAddr>> {
    resolve(host, port, o).map_err(|reason| {
        let rest = format!("\" port {port}: {reason}");
        fail([b"nc: getaddrinfo for host \"", host, rest.as_bytes()].concat())
    })
}

/// Set what the command line asks for on a new socket.
fn prepare(fd: BorrowedFd<'_>, four: bool, o: &Options) -> Result<()> {
    let choose = |a, b| if four { a } else { b };
    for (setting, value, what) in [
        (
            Setting::Broadcast,
            o.broadcast.then_some(1),
            "allow broadcast",
        ),
        (Setting::Debug, o.debug.then_some(1), "debug the socket"),
        (
            choose(Setting::TypeOfService, Setting::TrafficClass),
            o.service,
            "set IP ToS",
        ),
        (
            choose(Setting::TimeToLive, Setting::HopLimit),
            o.ttl,
            "set the TTL",
        ),
        (
            choose(Setting::LeastTimeToLive, Setting::LeastHopLimit),
            o.least_ttl,
            "set the minimum TTL",
        ),
        (Setting::ReceiveBuffer, o.receive, "set the receive buffer"),
        (Setting::SendBuffer, o.send, "set the send buffer"),
    ] {
        if let Some(value) = value {
            socket::set(fd, setting, value)
                .map_err(|e| fail(format!("nc: {what}: {}", bu_inet::reason(&e))))?;
        }
    }
    Ok(())
}

/// Have the socket sign what it sends to a peer, and take nothing from it that is not signed, with -S. A listener,
/// whose address OWN is, does so with every peer.
fn sign(fd: BorrowedFd<'_>, to: Option<SocketAddr>, own: IpAddr, o: &Options) -> Result<()> {
    let Some(key) = &o.key else { return Ok(()) };
    let result = match to {
        Some(to) => socket::set_signature(fd, to.ip(), None, &key.0),
        None => {
            let any = if own.is_ipv4() { Ipv4Addr::UNSPECIFIED.into() } else { Ipv6Addr::UNSPECIFIED.into() };
            let every = socket::set_signature(fd, any, Some(0), &key.0);
            // A peer with IPv4 comes to such a listener under a mapped address, whose prefix counts from its IPv4 part.
            let mapped = Ipv4Addr::UNSPECIFIED.to_ipv6_mapped().into();
            let both = own.is_ipv6() && own.is_unspecified() && !o.six;
            every.and_then(|()| if both { socket::set_signature(fd, mapped, Some(0), &key.0) } else { Ok(()) })
        }
    };
    result.map_err(|e| fail(format!("nc: cannot sign with MD5: {}", bu_inet::reason(&e))))
}
/// The password of -S, which the terminal gives before anything else happens.
fn ask_key() -> Result<Secret> {
    let terminal = File::options().read(true).write(true).open("/dev/tty");
    let key = terminal.ok().and_then(|terminal| read_password(terminal.as_fd(), "TCP MD5SIG password: ").ok());
    let key = key.ok_or_else(|| fail("nc: cannot read the password of -S from a terminal"))?;
    match key.0.len() {
        1..=socket::SIGNATURE_KEY => Ok(key),
        _ => Err(fail(format!("nc: the password of -S has 1 to {} bytes", socket::SIGNATURE_KEY))),
    }
}

/// The address of -s for a connection to TO. None when it has none of the same
/// version of IP, so that another address of the host can still fit.
fn source(host: &[u8], own: u16, to: SocketAddr, o: &Options) -> Result<Option<SocketAddr>> {
    let any = Options {
        numeric: o.numeric,
        ..Options::default()
    };
    let list = resolve(host, own, &any).map_err(|e| fail(format!("nc: getaddrinfo: {e}")))?;
    Ok(list.into_iter().find(|a| a.is_ipv4() == to.is_ipv4()))
}

/// A new socket for TO, of the kind that the command line asks for.
fn create(to: SocketAddr, o: &Options) -> io::Result<OwnedFd> {
    // The numbers of DCCP are those of socket(2) on Linux and of RFC 4340.
    const DCCP: (i32, i32) = (6, 33);
    match (o.dccp, o.udp) {
        (true, _) => socket::create_for(to, DCCP.0, DCCP.1),
        (_, true) => socket::create(to, Kind::Datagram),
        _ => socket::create(to, Kind::Stream),
    }
}
/// Connect to one address. The outer error ends the program, and the inner one
/// only this attempt.
fn connect(to: SocketAddr, own: u16, o: &Options) -> Result<io::Result<OwnedFd>> {
    let fd = create(to, o)?;
    prepare(fd.as_fd(), to.is_ipv4(), o)?;
    sign(fd.as_fd(), Some(to), to.ip(), o)?;
    if o.source.is_some() || own != 0 {
        let local = match &o.source {
            None if to.is_ipv4() => SocketAddr::new(Ipv4Addr::UNSPECIFIED.into(), own),
            None => SocketAddr::new(Ipv6Addr::UNSPECIFIED.into(), own),
            Some(host) => source(host, own, to, o)?.ok_or_else(|| fail(NO_SOURCE))?,
        };
        socket::set(fd.as_fd(), Setting::ReuseAddress, 1)?;
        socket::set_local(fd.as_fd(), local)
            .map_err(|e| fail(format!("nc: bind failed: {}", bu_inet::reason(&e))))?;
    }
    Ok(socket::set_remote(fd.as_fd(), to, o.timeout).map(|()| fd))
}

/// Connect to HOST through the proxy of -x.
fn through_proxy(proxy: &[u8], host: &[u8], port: u16, o: &Options) -> Result<TcpStream> {
    let default = if o.protocol == Proxy::Connect {
        3128
    } else {
        1080
    };
    let (server, text) = match proxy.strip_prefix(b"[") {
        Some(rest) => match rest.iter().position(|&b| b == b']') {
            Some(at) => (&rest[..at], rest[at + 1..].strip_prefix(b":")),
            None => return Err(usage("")),
        },
        None => match proxy.iter().rposition(|&b| b == b':') {
            Some(at) => (&proxy[..at], Some(&proxy[at + 1..])),
            None => (proxy, None),
        },
    };
    let services = bu_inet::config("/etc/services").unwrap_or_default();
    let number = match text {
        Some(text) => ports(&[text.to_vec()], &services, b"tcp")?[0],
        None => default,
    };
    let reach = || {
        let mut last = Failure::default();
        for address in addresses(server, number, o)? {
            match connect(address, 0, o)? {
                Ok(fd) => return Ok(TcpStream::from(fd)),
                Err(e) => last = failed(server, address, &e, o),
            }
        }
        Err(last)
    };
    // -w does not limit the wait for its answer, as with the original.
    let mut stream = reach()?;
    let place = match bu_inet::parse_ip(host) {
        Some(ip) => Place::Address(SocketAddr::new(ip, port)),
        None => Place::Name(host, port),
    };
    let (version, result) = match o.protocol {
        Proxy::Connect => {
            let mut left = TRIES;
            let mut login = None;
            while !http(&mut stream, host, port, login.as_deref(), o.user.is_some())? {
                if login.is_some() {
                    report(b"Proxy authentication failed");
                }
                let user = o.user.as_deref().filter(|_| left > 0);
                let user = user.ok_or_else(|| fail("nc: Too many authentication failures"))?;
                left -= 1;
                login = Some(ask_login(user, server)?);
                stream = reach()?;
            }
            return Ok(stream);
        }
        Proxy::Five => (5, socks::five(&mut stream, place, None)),
        // Version 4 has numeric addresses only.
        Proxy::Four => {
            let four = Options {
                four: true,
                numeric: o.numeric,
                ..Options::default()
            };
            let to = Place::Address(addresses(host, port, &four)?[0]);
            (4, socks::four(&mut stream, to, b""))
        }
    };
    let Err(e) = result else {
        return Ok(stream);
    };
    let refusal = e.get_ref().and_then(|e| e.downcast_ref::<Refusal>());
    Err(fail(match refusal {
        Some(Refusal::Login(_)) => "nc: authentication method negotiation failed".into(),
        Some(Refusal::Status(code)) => format!(
            "nc: connection failed, SOCKSv{version} error: {}",
            refused(version, *code)
        ),
        _ => format!("nc: proxy: {}", bu_inet::reason(&e)),
    }))
}
/// What a SOCKS reply says (RFC 1928, section 6).
fn refused(version: u8, code: u8) -> &'static str {
    match (version, code) {
        (4, 91) => "Request rejected or failed",
        (5, 1) => "General SOCKS server failure",
        (5, 2) => "Connection not allowed by ruleset",
        (5, 3) => "Network unreachable",
        (5, 4) => "Host unreachable",
        (5, 5) => "Connection refused",
        (5, 6) => "TTL expired",
        (5, 7) => "Command not supported",
        (5, 8) => "Address type not supported",
        _ => "Unknown error",
    }
}
/// How often a password is asked for.
const TRIES: usize = 3;
/// The header with USER and the password from the terminal (RFC 7617).
fn ask_login(user: &[u8], server: &[u8]) -> Result<Vec<u8>> {
    let at = [user, b"@", server].concat();
    let prompt = format!("Proxy password for {}: ", String::from_utf8_lossy(&at).escape_debug());
    let terminal = File::options().read(true).write(true).open("/dev/tty");
    let secret = terminal.ok().and_then(|terminal| read_password(terminal.as_fd(), &prompt).ok());
    let secret = secret.ok_or_else(|| fail("nc: cannot read the password for the proxy from a terminal"))?;
    let login = bu_http::auth::base64(&[user, b":", &secret.0[..]].concat());
    Ok([&b"Proxy-Authorization: Basic "[..], &login, b"\r\n"].concat())
}
/// Ask an HTTP proxy for a tunnel (RFC 9110, section 9.3.6), with the header LOGIN. It is false if the proxy
/// wants a login (section 15.5.8) and this side CAN give one.
fn http(stream: &mut (impl Read + Write), host: &[u8], port: u16, login: Option<&[u8]>, can: bool) -> Result<bool> {
    let (open, close): (&[u8], &[u8]) = if host.contains(&b':') {
        (b"[", b"]")
    } else {
        (b"", b"")
    };
    let rest = format!(":{port} HTTP/1.0\r\n");
    let login = login.unwrap_or_default();
    stream.write_all(&[b"CONNECT ", open, host, close, rest.as_bytes(), login, b"\r\n"].concat())?;
    // One byte at a time, for the data of the tunnel follows at once.
    let mut head = Vec::new();
    let mut byte = [0];
    while !head.ends_with(b"\r\n\r\n") && !head.ends_with(b"\n\n") {
        if head.len() > 65536 {
            return Err(fail("nc: the answer of the proxy is too long"));
        }
        match stream.read(&mut byte) {
            Ok(0) => return Err(fail("nc: proxy read: Broken pipe")),
            Ok(_) => head.push(byte[0]),
            Err(e) => return Err(fail(format!("nc: proxy read: {}", bu_inet::reason(&e)))),
        }
    }
    let status = head
        .split(|&b| b == b'\n')
        .next()
        .unwrap_or_default()
        .trim_ascii();
    if status.starts_with(b"HTTP/1.0 200") || status.starts_with(b"HTTP/1.1 200") {
        return Ok(true);
    }
    if can && (status.starts_with(b"HTTP/1.0 407") || status.starts_with(b"HTTP/1.1 407")) {
        return Ok(false);
    }
    Err(fail(format!(
        "nc: Proxy error: \"{}\"",
        String::from_utf8_lossy(status)
    )))
}

/// The line for a connection that failed, or nothing without -v.
fn failed(host: &[u8], to: SocketAddr, e: &io::Error, o: &Options) -> Failure {
    if !o.verbose {
        return Failure::default();
    }
    let proto = o.transport();
    // The time of -w ends a try that is still on its way, and the system's
    // own limit is a failure.
    let why = match (e.kind(), e.raw_os_error()) {
        (io::ErrorKind::TimedOut, None) => "timed out: Operation now in progress".into(),
        _ => format!("failed: {}", bu_inet::reason(e)),
    };
    let rest = format!(" port {} ({proto}) {why}", to.port());
    let label = peer_label(host, to.ip());
    fail([b"nc: connect to ", &label[..], rest.as_bytes()].concat())
}

/// Whether a UDP port seems open. Nothing says so but silence, or an answer, so
/// this sends a byte each second and waits for the news that it is closed.
fn answers(socket: &UdpSocket, limit: Duration) -> bool {
    let end = Instant::now() + limit;
    loop {
        if socket.send(b"X").is_err() {
            return false;
        }
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return true;
        }
        match bu_inet::ready(socket, false, Some(left.min(Duration::from_secs(1)))) {
            Ok((true, _)) => return socket.recv(&mut [0]).is_ok(),
            Ok(_) => {}
            Err(_) => return false,
        }
    }
}

/// Put the ports in a random order.
fn shuffle(list: &mut [u16]) -> io::Result<()> {
    for at in (1..list.len()).rev() {
        let mut bytes = [0; 8];
        bu_sys::random_bytes(&mut bytes)?;
        list.swap(at, (u64::from_ne_bytes(bytes) % (at as u64 + 1)) as usize);
    }
    Ok(())
}

fn client(o: &Options) -> Result<()> {
    let services = bu_inet::config("/etc/services").unwrap_or_default();
    let proto = o.transport().as_bytes();
    let own = match &o.port {
        Some(text) => own_port(text, &services, proto)?,
        None => 0,
    };
    let host = &o.operands[0];
    let mut list = ports(&o.operands[1..], &services, proto)?;
    if o.shuffle {
        shuffle(&mut list)?;
    }
    let mut good = false;
    for (index, port) in list.iter().copied().enumerate() {
        if let Some(pause) = o.interval.filter(|_| index > 0 && !o.zero) {
            std::thread::sleep(pause);
        }
        let mut found = None;
        if let Some(proxy) = &o.proxy {
            found = Some((through_proxy(proxy, host, port, o)?.into(), host.clone()));
        } else {
            let mut list = addresses(host, port, o)?;
            if let Some(from) = &o.source {
                let mut fits = Vec::new();
                for to in list {
                    if source(from, own, to, o)?.is_some() {
                        fits.push(to);
                    }
                }
                if fits.is_empty() {
                    return Err(fail(NO_SOURCE));
                }
                list = fits;
            }
            for address in list {
                match connect(address, own, o)? {
                    Ok(fd) => {
                        found = Some((fd, peer_label(host, address.ip())));
                        break;
                    }
                    Err(e) => {
                        let line = failed(host, address, &e, o).text;
                        if !line.is_empty() {
                            report(&line);
                        }
                    }
                }
            }
        }
        let Some((fd, label)) = found else { continue };
        good = true;
        if o.udp && o.zero {
            let socket = UdpSocket::from(fd.try_clone()?);
            good = answers(&socket, o.timeout.unwrap_or(Duration::from_secs(3)));
        }
        if good && (o.zero || o.verbose && !o.udp) {
            let service = match o.numeric {
                true => b"*".to_vec(),
                false => service_name(&services, port, proto),
            };
            report(
                &[
                    b"Connection to ",
                    &label[..],
                    format!(" {port} port [").as_bytes(),
                    proto,
                    b"/",
                    &service,
                    b"] succeeded!",
                ]
                .concat(),
            );
        }
        if o.hand_on {
            let to = UnixStream::from(io::stdout().as_fd().try_clone_to_owned()?);
            let sent = bu_sys::passing::send_file(&to, 0, fd.as_fd());
            return sent.map_err(|e| fail(format!("nc: cannot hand the socket on: {}", bu_inet::reason(&e))));
        }
        if o.zero {
            continue;
        }
        if o.udp {
            relay::packets(&Packets::Udp(fd.into()), o, stdin()?, b"")?;
        } else {
            relay::stream(TcpStream::from(fd), o, Some(stdin()?), stdout()?)?;
        }
    }
    if good {
        Ok(())
    } else {
        Err(Failure::default())
    }
}

/// Serve one client, or with -k each in turn. A failure of one is not the end.
fn serve<S: relay::Stream>(o: &Options, mut accept: impl FnMut() -> io::Result<S>) -> Result<()> {
    loop {
        let result = relay::stream(accept()?, o, Some(stdin()?), stdout()?);
        if !o.keep {
            return Ok(result?);
        }
        if let Err(e) = result {
            // A reader of our output that has gone will not come back.
            if e.kind() == io::ErrorKind::BrokenPipe {
                return Err(e.into());
            }
            if o.verbose {
                report(format!("nc: {}", bu_inet::reason(&e)).as_bytes());
            }
        }
    }
}

fn listen(o: &Options) -> Result<()> {
    let services = bu_inet::config("/etc/services").unwrap_or_default();
    let proto = o.transport().as_bytes();
    let (host, port) = match (&o.source, &o.port, &o.operands[..]) {
        (host, Some(port), []) => (host.as_ref(), port),
        (None, Some(port), [host]) | (None, None, [host, port]) => (Some(host), port),
        (None, None, [port]) => (None, port),
        _ => return Err(usage("")),
    };
    let port = own_port(port, &services, proto)?;
    let list = match host {
        Some(host) => resolve(host, port, o).map_err(|e| fail(format!("nc: getaddrinfo: {e}")))?,
        None if o.six => vec![SocketAddr::new(Ipv6Addr::UNSPECIFIED.into(), port)],
        None => vec![SocketAddr::new(Ipv4Addr::UNSPECIFIED.into(), port)],
    };
    let mut last = Failure::default();
    let mut bound = None;
    for address in list {
        let fd = create(address, o)?;
        if !o.udp {
            socket::set(fd.as_fd(), Setting::ReuseAddress, 1)?;
        }
        if o.six && address.is_ipv6() {
            // Not even IPv4 peers under a mapped address.
            socket::set(fd.as_fd(), Setting::OnlySix, 1)?;
        }
        prepare(fd.as_fd(), address.is_ipv4(), o)?;
        sign(fd.as_fd(), None, address.ip(), o)?;
        match socket::set_local(fd.as_fd(), address) {
            Ok(()) => {
                bound = Some(fd);
                break;
            }
            Err(e) => last = e.into(),
        }
    }
    let Some(fd) = bound else { return Err(last) };
    let announce = |word: &str, local: SocketAddr| {
        if o.verbose {
            let port = format!(" {}", local.port());
            report(
                &[
                    word.as_bytes(),
                    b" on ",
                    &name(local.ip(), o)[..],
                    port.as_bytes(),
                ]
                .concat(),
            );
        }
    };
    if o.udp {
        let socket = UdpSocket::from(fd);
        announce("Bound", socket.local_addr()?);
        return Ok(relay::packets(&Packets::Udp(socket), o, stdin()?, b"")?);
    }
    socket::set_listening(fd.as_fd(), if o.keep { 128 } else { 1 })?;
    let listener = TcpListener::from(fd);
    announce("Listening", listener.local_addr()?);
    serve(o, || {
        let (stream, from) = listener.accept()?;
        if o.verbose {
            relay::received(from, o);
        }
        Ok(stream)
    })
}

/// A Unix socket's address: a path, or on Linux a name after an @.
fn local(path: &[u8]) -> io::Result<std::os::unix::net::SocketAddr> {
    #[cfg(target_os = "linux")]
    if let Some(name) = path.strip_prefix(b"@") {
        use std::os::linux::net::SocketAddrExt;
        return std::os::unix::net::SocketAddr::from_abstract_name(name);
    }
    std::os::unix::net::SocketAddr::from_pathname(OsStr::from_bytes(path))
}
/// Remove a socket that an earlier listener left. Any other file stays.
fn clear(path: &[u8]) -> Result<()> {
    let file = Path::new(OsStr::from_bytes(path));
    match file.symlink_metadata() {
        Ok(found) if found.file_type().is_socket() => Ok(std::fs::remove_file(file)?),
        Ok(_) => Err(fail([b"nc: ", path, b": not a socket"].concat())),
        Err(_) => Ok(()),
    }
}
/// A directory of our own for the socket that receives the answers.
fn private_directory() -> io::Result<PathBuf> {
    loop {
        let mut bytes = [0; 8];
        bu_sys::random_bytes(&mut bytes)?;
        let path = PathBuf::from(format!("/tmp/nc-{:016x}", u64::from_ne_bytes(bytes)));
        match std::fs::DirBuilder::new().mode(0o700).create(&path) {
            Ok(()) => return Ok(path),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
}

fn unix(o: &Options) -> Result<()> {
    let path = &o.operands[0][..];
    let about = |e: io::Error| {
        let reason = format!(": {}", bu_inet::reason(&e));
        fail([b"nc: ", path, reason.as_bytes()].concat())
    };
    let say = |word: &str, path: &[u8]| {
        if o.verbose {
            report(&[word.as_bytes(), b" on ", path].concat());
        }
    };
    let address = local(path).map_err(about)?;
    if o.listen {
        clear(path)?;
        if o.udp {
            let socket = UnixDatagram::bind_addr(&address).map_err(about)?;
            say("Bound", path);
            return Ok(relay::packets(
                &Packets::Unix(socket, None),
                o,
                stdin()?,
                path,
            )?);
        }
        let listener = UnixListener::bind_addr(&address).map_err(about)?;
        say("Bound", path);
        say("Listening", path);
        return serve(o, || {
            let stream = listener.accept()?.0;
            say("Connection received", path);
            Ok(stream)
        });
    }
    if o.udp {
        // The answers need a name to come back to.
        let (own, ours) = match &o.source {
            Some(own) => {
                clear(own)?;
                (own.clone(), None)
            }
            None => {
                let file = private_directory()?.join("recv.sock");
                (file.as_os_str().as_bytes().to_vec(), Some(file))
            }
        };
        let bound = local(&own).and_then(|address| UnixDatagram::bind_addr(&address));
        let socket = match bound {
            Ok(socket) => Packets::Unix(socket, ours),
            Err(e) => {
                let _ = ours
                    .as_deref()
                    .and_then(Path::parent)
                    .map(std::fs::remove_dir);
                let reason = format!(": {}", bu_inet::reason(&e));
                return Err(fail([b"nc: ", &own[..], reason.as_bytes()].concat()));
            }
        };
        say("Bound", &own);
        if let Packets::Unix(socket, _) = &socket {
            socket.connect_addr(&address).map_err(about)?;
        }
        if o.zero {
            return Ok(());
        }
        return Ok(relay::packets(&socket, o, stdin()?, path)?);
    }
    let stream = UnixStream::connect_addr(&address).map_err(about)?;
    if o.zero {
        return Ok(());
    }
    Ok(relay::stream(stream, o, Some(stdin()?), stdout()?)?)
}

fn run(argv: impl Iterator<Item = OsString>) -> Result<()> {
    let mut o = match options::parse(argv.skip(1))? {
        Request::Run(o) => o,
        Request::Help => {
            bu_sys::quiet_sigpipe();
            return Ok(writeln!(bu_sys::stdout(), "{USAGE}\n{HELP}")?);
        }
        Request::Version => {
            let line = bu_diag::version_line("nc", env!("CARGO_PKG_VERSION"));
            bu_sys::quiet_sigpipe();
            return Ok(writeln!(bu_sys::stdout(), "{line}")?);
        }
    };
    if o.signed {
        o.key = Some(ask_key()?);
    }
    if o.unix {
        unix(&o)
    } else if o.listen {
        listen(&o)
    } else {
        client(&o)
    }
}
pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    match run(argv) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            if !e.text.is_empty() {
                report(&e.text);
            }
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Every port operand is checked before any connection, in the
    // reference's words.
    #[test]
    fn port_operands_are_checked_first() {
        let words = |list: &[&str]| -> Vec<Vec<u8>> {
            list.iter().map(|w| w.as_bytes().to_vec()).collect()
        };
        let services = b"http\t80/tcp\twww\n";
        assert_eq!(
            ports(&words(&["18080", "1", "2-4", "6-5"]), services, b"tcp").unwrap(),
            [18080, 1, 2, 3, 4, 5, 6]
        );
        assert_eq!(ports(&words(&["http"]), services, b"tcp").unwrap(), [80]);
        for (operand, text) in [
            ("0", "nc: port number too small: 0"),
            ("70000", "nc: port number too large: 70000"),
            ("1-70000", "nc: port number too large: 70000"),
            ("18080-", "nc: port number invalid: "),
            ("abc", "nc: port number invalid: abc"),
            ("http-alt-3", "nc: port number invalid: http-alt-3"),
        ] {
            let e = ports(&words(&["18080", operand]), services, b"tcp").unwrap_err();
            assert_eq!(e.text, text.as_bytes(), "{operand}");
        }
    }

    #[test]
    fn success_lines_name_the_host_and_service() {
        let services = b"# comment\nssh\t\t22/tcp\nhttp 80/udp\nhttp\t80/tcp www\n";
        assert_eq!(service_name(services, 80, b"tcp"), b"http");
        assert_eq!(service_name(services, 22, b"tcp"), b"ssh");
        assert_eq!(service_name(services, 18080, b"tcp"), b"*");
        let ip = IpAddr::V4(Ipv4Addr::LOCALHOST);
        assert_eq!(peer_label(b"127.0.0.1", ip), b"127.0.0.1");
        assert_eq!(
            peer_label(b"local\xffhost", ip),
            b"local\xffhost (127.0.0.1)"
        );
    }
}
