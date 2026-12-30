//! The network and UNIX domain addresses: listening, connecting, and
//! datagrams, and connections by way of a proxy.
use super::{
    address::{owners, packets, path, remove_early, Address, Cleanup, Kind, Use},
    channel::{within, Datagram, End, Filter, Peer, Shut},
    log::*,
    options::{integer, Options},
    secure::Terms,
    waited, Context, Family,
};
use bu_inet::{
    socks::{self, Place},
    Cidr,
};
use bu_sys::socket::{self as sys, Setting};
use std::{
    io::{self, Read, Write},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream, UdpSocket},
    os::{
        fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd},
        unix::net::{UnixDatagram, UnixListener, UnixStream},
    },
    time::{Duration, Instant},
};

/// An address as the messages show it.
fn shown(address: SocketAddr) -> String {
    match address {
        SocketAddr::V4(a) => format!("AF=2 {a}"),
        SocketAddr::V6(a) => format!("AF=10 [{}]:{}", long(*a.ip()), a.port()),
    }
}
/// Every digit of an IPv6 address.
fn long(ip: Ipv6Addr) -> String {
    ip.segments().map(|s| format!("{s:04x}")).join(":")
}
fn length(address: SocketAddr) -> u32 {
    if address.is_ipv4() {
        16
    } else {
        28
    }
}

/// The versions of IP that an address uses: the only one that it names, or
/// the one that it prefers.
enum Versions {
    Only(Family),
    First(Family),
}
fn versions(ctx: &Context, a: &Address) -> Result<Versions> {
    let named = match a.options.text("pf") {
        None => None,
        Some(b"ip4" | b"ipv4" | b"IP4" | b"IPv4" | b"inet" | b"inet4" | b"2" | b"4") => {
            Some(Family::V4)
        }
        Some(b"ip6" | b"ipv6" | b"IP6" | b"IPv6" | b"inet6" | b"10" | b"6") => Some(Family::V6),
        Some(other) => {
            return Err(fail(format!("unknown protocol family \"{}\"", show(other))));
        }
    };
    Ok(match named.or(a.family) {
        Some(family) => Versions::Only(family),
        None => Versions::First(ctx.family),
    })
}

/// A port number or the name of a service. Numbers wrap at 65536, as the
/// original's do.
fn port(text: &[u8], protocol: &[u8]) -> Result<u16> {
    if !text.is_empty() && text.iter().all(u8::is_ascii_digit) {
        let digits = std::str::from_utf8(text).unwrap_or_default();
        return digits
            .parse::<u64>()
            .map(|n| n as u16)
            .map_err(|_| fail(format!("port number too large: {digits}")));
    }
    bu_inet::service(text, protocol).map_err(|_| {
        fail(format!(
            "getaddrinfo(NULL, \"{}\"): Servname not supported for ai_socktype",
            show(text)
        ))
    })
}

/// The addresses of a name.
fn look_up(name: &[u8], port: u16) -> io::Result<Vec<SocketAddr>> {
    if bu_inet::parse_ip(name).is_some() {
        return bu_inet::endpoints(name, port);
    }
    let owned = name.to_vec();
    waited(move || bu_inet::endpoints(&owned, port))
}

fn resolve(versions: &Versions, host: &[u8], port: u16) -> Result<Vec<SocketAddr>> {
    let name = host
        .strip_prefix(b"[")
        .and_then(|h| h.strip_suffix(b"]"))
        .unwrap_or(host);
    let failure = |reason: &str| Failure {
        text: format!("getaddrinfo(\"{}\", \"{port}\"): {reason}", show(name)).into_bytes(),
        status: 255,
    };
    let mut list = look_up(name, port).map_err(|e| failure(bu_inet::lookup_reason(&e)))?;
    let four = |a: &SocketAddr| a.is_ipv4();
    match versions {
        Versions::Only(family) => {
            list.retain(|a| four(a) == (*family == Family::V4));
            if list.is_empty() {
                return Err(failure("Address family for hostname not supported"));
            }
        }
        // A stable order keeps the resolver's within each version.
        Versions::First(Family::V4) => list.sort_by_key(|a| !four(a)),
        Versions::First(_) => list.sort_by_key(four),
    }
    Ok(list)
}

/// HOST:PORT, where either may be missing and HOST may be in brackets.
fn host_and_port(text: &[u8]) -> (Option<&[u8]>, Option<&[u8]>) {
    let after = text.iter().rposition(|&b| b == b']').map_or(0, |at| at + 1);
    let (host, port) = match text[after..].iter().position(|&b| b == b':') {
        Some(at) => (&text[..after + at], Some(&text[after + at + 1..])),
        None => (text, None),
    };
    (
        Some(host).filter(|h| !h.is_empty()),
        port.filter(|p| !p.is_empty()),
    )
}

/// Set the options that hold for a socket from the start, or with CONNECTED
/// those that the original sets on each connection as well.
fn set_options(fd: BorrowedFd<'_>, o: &Options, connected: bool) -> Result<()> {
    let check = |name: &str, result: io::Result<()>| {
        result.map_err(|e| fail(format!("option \"{name}\": {}", bu_inet::reason(&e))))
    };
    for name in o.order() {
        let setting = match name {
            "keepalive" => Setting::KeepAlive,
            "sndbuf" => Setting::SendBuffer,
            "rcvbuf" => Setting::ReceiveBuffer,
            "ttl" => Setting::TimeToLive,
            "tos" => Setting::TypeOfService,
            "unicast-hops" => Setting::HopLimit,
            "nodelay" => Setting::NoDelay,
            "keepidle" => Setting::KeepIdle,
            "keepintvl" => Setting::KeepInterval,
            "keepcnt" => Setting::KeepCount,
            "mss" if !connected => Setting::SegmentSize,
            "reuseport" if !connected => Setting::ReusePort,
            "broadcast" if !connected => Setting::Broadcast,
            "ipv6only" if !connected => Setting::OnlySix,
            _ => continue,
        };
        if let Some(value) = o.number(name) {
            check(name, sys::set(fd, setting, value as i32))?;
        }
    }
    if connected {
        return Ok(());
    }
    if let Some(name) = o.text("bindtodevice") {
        check("bindtodevice", sys::set_interface(fd, name))?;
    }
    for text in o.texts("setsockopt-int") {
        let numbers: Vec<i32> = text
            .split(|&b| b == b':')
            .filter_map(|n| integer(n).and_then(|n| i32::try_from(n).ok()))
            .collect();
        let [level, option, value] = numbers[..] else {
            return Err(fail("setsockopt-int: expected LEVEL:OPTION:VALUE"));
        };
        check(
            "setsockopt-int",
            sys::set_bytes(fd, level, option, &value.to_ne_bytes()),
        )?;
    }
    Ok(())
}

fn bind(fd: BorrowedFd<'_>, address: SocketAddr) -> Result<()> {
    sys::set_local(fd, address).map_err(|e| {
        fail(format!(
            "bind({}, {{{}}}, {}): {}",
            fd.as_raw_fd(),
            shown(address),
            length(address),
            bu_inet::reason(&e)
        ))
    })
}

/// An empty value, as of a variable that is not set, names no address. Taking
/// every one instead could open a service to the whole network.
fn bind_text(o: &Options) -> Result<Option<&[u8]>> {
    match o.text("bind") {
        Some(b"") => Err(fail("option \"bind\": the address is empty")),
        text => Ok(text),
    }
}

/// The address that a socket of this kind uses for itself, if an option
/// names one.
fn local_address(a: &Address, remote: SocketAddr, protocol: &[u8]) -> Result<Option<SocketAddr>> {
    let o = &a.options;
    let (host, own_port) = bind_text(o)?.map_or((None, None), host_and_port);
    let chosen = own_port.or(o.text("sourceport"));
    if host.is_none() && chosen.is_none() {
        return Ok(None);
    }
    let number = chosen.map_or(Ok(0), |p| port(p, protocol))?;
    let any: IpAddr = if remote.is_ipv4() {
        Ipv4Addr::UNSPECIFIED.into()
    } else {
        Ipv6Addr::UNSPECIFIED.into()
    };
    let family = if remote.is_ipv4() {
        Family::V4
    } else {
        Family::V6
    };
    match host {
        Some(host) => resolve(&Versions::Only(family), host, number).map(|l| l.first().copied()),
        None => Ok(Some(SocketAddr::new(any, number))),
    }
}

/// Bind a client's socket as bind, sourceport, and lowport ask.
fn bind_client(fd: BorrowedFd<'_>, a: &Address, remote: SocketAddr, protocol: &[u8]) -> Result<()> {
    let local = local_address(a, remote, protocol)?;
    if a.options.on("lowport") {
        let ip = local.map_or(
            if remote.is_ipv4() {
                Ipv4Addr::UNSPECIFIED.into()
            } else {
                Ipv6Addr::UNSPECIFIED.into()
            },
            |l| l.ip(),
        );
        let mut last = fail("no low port is free");
        for number in (640..1024).rev() {
            match bind(fd, SocketAddr::new(ip, number)) {
                Ok(()) => return Ok(()),
                Err(e) => last = e,
            }
        }
        return Err(last);
    }
    match local {
        Some(local) => bind(fd, local),
        None => Ok(()),
    }
}

/// The two ends of a connection, for the program's environment.
fn describe(ctx: &mut Context, peer: Option<SocketAddr>, own: Option<SocketAddr>) {
    for (what, address) in [("PEER", peer), ("SOCK", own)] {
        let Some(address) = address else { continue };
        let ip = match address.ip() {
            IpAddr::V4(ip) => ip.to_string(),
            IpAddr::V6(ip) => format!("[{}]", long(ip)),
        };
        ctx.set(&format!("{what}ADDR"), ip.into());
        ctx.set(&format!("{what}PORT"), address.port().to_string().into());
    }
}

pub(super) fn stream(ctx: &mut Context, a: &Address, way: Use) -> Result<End> {
    let fd = match a.kind {
        Kind::Secure => {
            let terms = Terms::new(ctx, a)?;
            let own = retrying(ctx, a, |ctx| {
                let stream = TcpStream::from(connect(ctx, a)?);
                terms.connect(ctx, &a.options, stream, (&a.words[0], &a.words[1]))
            })?;
            return Ok(End::secure(own, way)?);
        }
        Kind::SecureListen => {
            let terms = Terms::new(ctx, a)?;
            let stream = TcpStream::from(listen(ctx, a)?);
            return Ok(End::secure(terms.accept(ctx, &a.options, stream)?, way)?);
        }
        Kind::Listen => listen(ctx, a)?,
        _ => retrying(ctx, a, |ctx| connect(ctx, a))?,
    };
    Ok(End::both(fd, Shut::Down, way)?)
}

/// Try as often as retry and forever ask, and with fork go on from each
/// connection in a new process, one after each interval.
fn retrying<T>(
    ctx: &mut Context,
    a: &Address,
    mut attempt: impl FnMut(&mut Context) -> Result<T>,
) -> Result<T> {
    let o = &a.options;
    let interval = o.time("interval").unwrap_or(Duration::from_secs(1));
    let retries = o.number("retry").unwrap_or(0).max(0);
    let mut left = retries;
    if o.on("fork") {
        ctx.guard()?;
    }
    loop {
        ctx.wait_for_room(o)?;
        ctx.last_attempt = left == 0 && !o.on("forever");
        match attempt(ctx) {
            Ok(value) => {
                if o.on("fork") && !ctx.fork_for(o)? {
                    drop(value);
                    left = retries;
                    ctx.pause(interval)?;
                    continue;
                }
                return Ok(value);
            }
            Err(e) if ctx.last_attempt || e.text.is_empty() => return Err(e),
            Err(e) => {
                ctx.log.say(Notice, &e.text);
                left -= 1;
                ctx.guard()?;
                ctx.pause(interval)?;
            }
        }
    }
}

/// Connect to the first of the addresses of a name that answers.
fn reach(ctx: &mut Context, a: &Address, host: &[u8], port: u16, label: &str) -> Result<TcpStream> {
    let o = &a.options;
    let list = resolve(&versions(ctx, a)?, host, port)?;
    ctx.log.say(
        Notice,
        format!("opening connection to {}:{port}", show(host)),
    );
    let mut last = None;
    for (at, &address) in list.iter().enumerate() {
        ctx.log
            .say(Notice, format!("opening connection to {}", shown(address)));
        let fd = sys::create(address, sys::Kind::Stream)?;
        if o.on("reuseaddr") {
            sys::set(fd.as_fd(), Setting::ReuseAddress, 1)?;
        }
        set_options(fd.as_fd(), o, false)?;
        if let Err(e) = bind_client(fd.as_fd(), a, address, b"tcp") {
            // The local address can be of the version that comes next.
            ctx.log.say(Notice, &e.text);
            last = Some(show(&e.text).into_owned());
            continue;
        }
        let (own, limit) = (fd.try_clone()?, o.time("connect-timeout"));
        match waited(move || sys::set_remote(own.as_fd(), address, limit)) {
            Ok(()) => {
                let stream = TcpStream::from(fd);
                let own = stream.local_addr().ok();
                ctx.log.say(
                    Notice,
                    format!(
                        "successfully connected from local address {}",
                        own.map(shown).unwrap_or_default()
                    ),
                );
                return Ok(stream);
            }
            Err(e) => {
                ctx.check()?;
                let level = if ctx.last_attempt && at + 1 == list.len() {
                    Warning
                } else {
                    Notice
                };
                let reason = bu_inet::reason(&e);
                ctx.log.say(
                    level,
                    format!(
                        "connect({}, {}, {}): {reason}",
                        fd.as_raw_fd(),
                        shown(address),
                        length(address)
                    ),
                );
                last = Some(reason);
            }
        }
    }
    Err(fail(format!(
        "{label}:{}:{port}: {}",
        show(host),
        last.unwrap_or_else(|| "no address".into())
    )))
}

fn connect(ctx: &mut Context, a: &Address) -> Result<OwnedFd> {
    let (o, w) = (&a.options, &a.words);
    if matches!(a.kind, Kind::Connect | Kind::Secure) {
        let number = port(&w[1], b"tcp")?;
        return reach(ctx, a, &w[0], number, &a.name).map(OwnedFd::from);
    }
    // The proxy's own port is the last word but two of SOCKS5, or an option.
    let (host, target) = (&w[w.len() - 2], port(&w[w.len() - 1], b"tcp")?);
    let bare = host
        .strip_prefix(b"[")
        .and_then(|h| h.strip_suffix(b"]"))
        .unwrap_or(host);
    let server = match a.kind {
        Kind::Proxy => o.text("proxyport").map_or(Ok(8080), |p| port(p, b"tcp"))?,
        _ if w.len() == 4 => port(&w[1], b"tcp")?,
        _ => match o.text("socksport") {
            Some(p) => port(p, b"tcp")?,
            None => bu_inet::service(b"socks", b"tcp").unwrap_or(1080),
        },
    };
    let stream = reach(ctx, a, &w[0], server, &a.name)?;
    let mut talk = Talk {
        ctx,
        stream,
        stopped: None,
    };
    let address = |only: Versions| resolve(&only, host, target).map(|list| list[0]);
    let done = match a.kind {
        Kind::Socks4 | Kind::Socks4a => {
            let name = o.text("socksuser").map(<[u8]>::to_vec).or_else(|| {
                use std::os::unix::ffi::OsStringExt;
                ["LOGNAME", "USER"]
                    .iter()
                    .find_map(std::env::var_os)
                    .map(OsStringExt::into_vec)
            });
            let place = if a.kind == Kind::Socks4a && bu_inet::parse_ip(bare).is_none() {
                Place::Name(bare, target)
            } else {
                Place::Address(address(Versions::Only(Family::V4))?)
            };
            socks::four(&mut talk, place, &name.unwrap_or_default())
        }
        Kind::Socks5 => {
            let login = o.text("socks5username").zip(o.text("socks5password"));
            let place = match bu_inet::parse_ip(bare) {
                Some(ip) => Place::Address(SocketAddr::new(ip, target)),
                None => Place::Name(bare, target),
            };
            socks::five(&mut talk, place, login)
        }
        _ => {
            let to = if o.on("resolve") {
                address(Versions::First(Family::V4))?
                    .to_string()
                    .into_bytes()
            } else {
                [host, format!(":{target}").as_bytes()].concat()
            };
            tunnel(&mut talk, o, &to)
        }
    };
    let Talk {
        stream, stopped, ..
    } = talk;
    if let Some(stopped) = stopped {
        return Err(stopped);
    }
    done.map_err(|e| fail(format!("{}: {}", a.name, bu_inet::reason(&e))))?;
    ctx.log.say(
        Notice,
        format!(
            "successfully connected to {}:{target} by way of the proxy",
            show(host)
        ),
    );
    Ok(stream.into())
}

/// The connection to a proxy that has yet to answer. A signal ends the wait
/// for it. connect-timeout does not, as with the original.
struct Talk<'a> {
    ctx: &'a mut Context,
    stream: TcpStream,
    /// Why there is no answer any more.
    stopped: Option<Failure>,
}
impl Read for Talk<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self.ctx.readable(self.stream.as_fd(), None) {
            Ok(_) => self.stream.read(buf),
            Err(e) => {
                self.stopped = Some(e);
                Err(io::ErrorKind::Other.into())
            }
        }
    }
}
impl Write for Talk<'_> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.stream.write(data)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Ask an HTTP proxy for a connection (RFC 9110, section 9.3.6).
fn tunnel(stream: &mut (impl Read + Write), o: &Options, to: &[u8]) -> io::Result<()> {
    let version = o.text("http-version").unwrap_or(b"1.0");
    let mut ask = [b"CONNECT ", to, b" HTTP/", version, b"\r\n"].concat();
    if let Some(login) = o.text("proxy-auth") {
        ask.extend(b"Proxy-Authorization: Basic ");
        ask.extend(base64(login));
        ask.extend(b"\r\n");
    }
    if version != b"1.0" {
        ask.extend([b"Host: ", to, b"\r\n"].concat());
    }
    ask.extend(b"\r\n");
    stream.write_all(&ask)?;
    // One byte at a time, for the data of the connection follows at once.
    let mut head = Vec::new();
    let mut byte = [0];
    while !head.ends_with(b"\r\n\r\n") && !head.ends_with(b"\n\n") {
        stream.read_exact(&mut byte)?;
        head.push(byte[0]);
        if head.len() > 65536 {
            return Err(io::Error::other("the answer of the proxy is too long"));
        }
    }
    let status = head
        .split(|&b| b == b'\n')
        .next()
        .unwrap_or_default()
        .trim_ascii();
    let code = status.split(|&b| b == b' ').nth(1);
    if status.starts_with(b"HTTP/") && code.is_some_and(|c| c.len() == 3 && c[0] == b'2') {
        return Ok(());
    }
    Err(io::Error::other(format!(
        "the proxy answered \"{}\"",
        status.escape_ascii()
    )))
}
/// RFC 4648, section 4.
fn base64(data: &[u8]) -> Vec<u8> {
    const DIGITS: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = Vec::new();
    for group in data.chunks(3) {
        let bits =
            group.iter().fold(0u32, |n, &b| n << 8 | u32::from(b)) << (8 * (3 - group.len()));
        for place in 0..4 {
            out.push(if place <= group.len() {
                DIGITS[(bits >> (18 - 6 * place) & 63) as usize]
            } else {
                b'='
            });
        }
    }
    out
}

/// The address that a listening or receiving socket uses.
fn passive(ctx: &Context, a: &Address, protocol: &[u8]) -> Result<(SocketAddr, bool)> {
    let number = port(&a.words[0], protocol)?;
    let versions = versions(ctx, a)?;
    if let Some(name) = bind_text(&a.options)? {
        let (host, own_port) = host_and_port(name);
        if own_port.is_some() {
            // The port to listen on is the address's own argument.
            return Err(fail(format!("bind={}: a port is not allowed", show(name))));
        }
        if let Some(host) = host {
            return Ok((resolve(&versions, host, number)?[0], false));
        }
    }
    let (Versions::Only(family) | Versions::First(family)) = versions;
    Ok(match family {
        Family::V4 => (SocketAddr::new(Ipv4Addr::UNSPECIFIED.into(), number), false),
        Family::V6 => (SocketAddr::new(Ipv6Addr::UNSPECIFIED.into(), number), false),
        // An IPv6 socket that takes IPv4 peers too.
        Family::Any => (SocketAddr::new(Ipv6Addr::UNSPECIFIED.into(), number), true),
    })
}

/// The peers that range and lowport let in.
#[derive(Clone, Copy, Debug)]
pub(super) struct Guard {
    range: Option<Cidr>,
    low: bool,
}
impl Guard {
    fn new(o: &Options) -> Result<Self> {
        let range = match o.text("range") {
            None => None,
            Some(text) => Some(
                parse_range(text)
                    .ok_or_else(|| fail(format!("invalid address range \"{}\"", show(text))))?,
            ),
        };
        Ok(Self {
            range,
            low: o.on("lowport"),
        })
    }
    /// The option that turns PEER away.
    pub fn refusal(&self, peer: SocketAddr) -> Option<&'static str> {
        if self.range.is_some_and(|range| !within(range, peer.ip())) {
            Some("range")
        } else if self.low && peer.port() > 1023 {
            Some("lowport")
        } else {
            None
        }
    }
    fn admits(&self, ctx: &mut Context, peer: SocketAddr) -> bool {
        let option = self.refusal(peer);
        if let Some(option) = option {
            refuse(ctx, peer, option);
        }
        option.is_none()
    }
}
pub(super) fn refuse(ctx: &mut Context, peer: SocketAddr, option: &str) {
    ctx.log.say(
        Warning,
        format!(
            "refusing connection from {} due to {option} option",
            shown(peer)
        ),
    );
}
/// ADDRESS/BITS, ADDRESS:MASK, or an IPv6 address in brackets with /BITS.
fn parse_range(text: &[u8]) -> Option<Cidr> {
    if let Some(six) = text.strip_prefix(b"[") {
        let end = six.iter().position(|&b| b == b']')?;
        return Cidr::parse(&[&six[..end], &six[end + 1..]].concat());
    }
    if let Some(at) = text.iter().position(|&b| b == b':') {
        return match (
            bu_inet::parse_ip(&text[..at])?,
            bu_inet::parse_ip(&text[at + 1..])?,
        ) {
            (IpAddr::V4(address), IpAddr::V4(mask)) => Cidr::from_netmask(address, mask),
            _ => None,
        };
    }
    Cidr::parse(text)
}

/// Wait for a connection, or with fork for one after another.
fn accept<T>(
    ctx: &mut Context,
    a: &Address,
    listener: BorrowedFd<'_>,
    here: &str,
    mut take: impl FnMut(&mut Context) -> Result<Option<T>>,
) -> Result<T> {
    let o = &a.options;
    let limit = o.time("accept-timeout").map(|t| Instant::now() + t);
    ctx.guard()?;
    if o.on("fork") {
        ctx.log.settle();
    }
    loop {
        ctx.wait_for_room(o)?;
        ctx.log.say(Notice, format!("listening on {here}"));
        if !ctx.readable(listener, limit)? {
            ctx.log.say(Warning, "accept: Connection timed out");
            return Err(Failure {
                text: Vec::new(),
                status: 0,
            });
        }
        if let Some(connection) = take(ctx)? {
            if o.on("fork") && !ctx.fork_for(o)? {
                continue;
            }
            return Ok(connection);
        }
    }
}

fn listen(ctx: &mut Context, a: &Address) -> Result<OwnedFd> {
    let o = &a.options;
    let guard = Guard::new(o)?;
    let (address, both) = passive(ctx, a, b"tcp")?;
    let open = || -> Result<OwnedFd> {
        let fd = sys::create(address, sys::Kind::Stream)?;
        // On unless the option says otherwise.
        if !o.unset("reuseaddr") {
            let on = o.number("reuseaddr").unwrap_or(1);
            sys::set(fd.as_fd(), Setting::ReuseAddress, on as i32)?;
        }
        if both {
            sys::set(fd.as_fd(), Setting::OnlySix, 0)?;
        }
        set_options(fd.as_fd(), o, false)?;
        bind(fd.as_fd(), address)?;
        sys::set_listening(fd.as_fd(), o.number("backlog").unwrap_or(5) as i32)?;
        Ok(fd)
    };
    let interval = o.time("interval").unwrap_or(Duration::from_secs(1));
    let mut left = o.number("retry").unwrap_or(0);
    let fd = loop {
        match open() {
            Err(e) if left > 0 || o.on("forever") => {
                ctx.log.say(Notice, &e.text);
                left -= 1;
                ctx.pause(interval)?;
            }
            result => break result?,
        }
    };
    let listener = TcpListener::from(fd);
    let here = shown(listener.local_addr()?);
    let (stream, peer) = accept(ctx, a, listener.as_fd(), &here, |ctx| {
        let (stream, peer) = match listener.accept() {
            Ok(connection) => connection,
            // The peer has already given up, or accept(2) passes on an error
            // of the network that belongs to that one connection.
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::ConnectionAborted
                        | io::ErrorKind::NetworkDown
                        | io::ErrorKind::NetworkUnreachable
                        | io::ErrorKind::HostUnreachable
                ) =>
            {
                return Ok(None)
            }
            Err(e) => return Err(fail(format!("accept(): {}", bu_inet::reason(&e)))),
        };
        ctx.log.say(
            Notice,
            format!(
                "accepting connection from {} on {}",
                shown(peer),
                stream.local_addr().map(shown).unwrap_or_default()
            ),
        );
        if !guard.admits(ctx, peer) {
            let _ = stream.shutdown(std::net::Shutdown::Both);
            return Ok(None);
        }
        Ok(Some((stream, peer)))
    })?;
    set_options(stream.as_fd(), o, true)?;
    describe(ctx, Some(peer), stream.local_addr().ok());
    Ok(stream.into())
}

fn multicast(socket: &UdpSocket, o: &Options) -> Result<()> {
    let wrong = |name: &str| fail(format!("option \"{name}\": expected GROUP:INTERFACE"));
    for text in o.texts("membership") {
        let mut parts = text.split(|&b| b == b':').map(bu_inet::parse_ip);
        let (Some(Some(IpAddr::V4(group))), Some(Some(IpAddr::V4(own))), None) =
            (parts.next(), parts.next(), parts.next())
        else {
            return Err(fail(
                "option \"ip-add-membership\": expected GROUP:ADDRESS, both of IPv4",
            ));
        };
        socket.join_multicast_v4(&group, &own)?;
    }
    for text in o.texts("join-group") {
        let (Some(group), Some(name)) = host_and_port(text) else {
            return Err(wrong("ipv6-join-group"));
        };
        let bare = group.strip_prefix(b"[").and_then(|g| g.strip_suffix(b"]"));
        let Some(IpAddr::V6(group)) = bu_inet::parse_ip(bare.unwrap_or(group)) else {
            return Err(wrong("ipv6-join-group"));
        };
        let index = integer(name).or_else(|| {
            let file = format!("/sys/class/net/{}/ifindex", show(name));
            integer(std::fs::read(file).ok()?.trim_ascii())
        });
        let index = index.ok_or_else(|| fail(format!("unknown interface \"{}\"", show(name))))?;
        socket.join_multicast_v6(&group, index as u32)?;
    }
    if let Some(ttl) = o.number("multicast-ttl") {
        socket.set_multicast_ttl_v4(ttl as u32)?;
    }
    if let Some(on) = o.number("multicast-loop") {
        socket.set_multicast_loop_v4(on != 0)?;
    }
    Ok(())
}

pub(super) fn datagram(ctx: &mut Context, a: &Address, way: Use) -> Result<End> {
    let o = &a.options;
    let make = |address: SocketAddr, shared: bool, both: bool| -> Result<UdpSocket> {
        let fd = sys::create(address, sys::Kind::Datagram)?;
        if shared || o.on("reuseaddr") {
            sys::set(fd.as_fd(), Setting::ReuseAddress, 1)?;
            if !cfg!(any(target_os = "linux", target_os = "breenix")) {
                sys::set(fd.as_fd(), Setting::ReusePort, 1)?;
            }
        }
        if both {
            // An option can still say otherwise.
            sys::set(fd.as_fd(), Setting::OnlySix, 0)?;
        }
        set_options(fd.as_fd(), o, false)?;
        Ok(UdpSocket::from(fd))
    };
    if matches!(a.kind, Kind::UdpConnect | Kind::Send | Kind::Exchange) {
        let list = resolve(&versions(ctx, a)?, &a.words[0], port(&a.words[1], b"udp")?)?;
        // The first that the local address, if there is one, can reach.
        let fits = |peer: &&SocketAddr| local_address(a, **peer, b"udp").is_ok();
        let peer = *list.iter().find(fits).unwrap_or(&list[0]);
        ctx.log
            .say(Notice, format!("opening connection to {}", shown(peer)));
        let socket = make(peer, false, false)?;
        bind_client(socket.as_fd(), a, peer, b"udp")?;
        multicast(&socket, o)?;
        if a.kind == Kind::UdpConnect {
            sys::set_remote(socket.as_fd(), peer, None)
                .map_err(|e| fail(format!("connect({}): {}", shown(peer), bu_inet::reason(&e))))?;
            return Ok(packets(Datagram::Udp(socket), None, Filter::Any, None, way));
        }
        let from = if a.kind == Kind::Send {
            Filter::Only(peer)
        } else {
            Filter::Guard(Guard::new(o)?)
        };
        return Ok(packets(
            Datagram::Udp(socket),
            Some(Peer::Udp(peer)),
            from,
            None,
            way,
        ));
    }
    let guard = Guard::new(o)?;
    let (address, both) = passive(ctx, a, b"udp")?;
    let bound = || -> Result<UdpSocket> {
        let socket = make(address, a.kind == Kind::UdpListen && o.on("fork"), both)?;
        bind(socket.as_fd(), address)?;
        multicast(&socket, o)?;
        Ok(socket)
    };
    let mut socket = bound()?;
    if a.kind == Kind::Receive {
        if way.writing {
            ctx.log.say(
                Warning,
                "address is opened in read-write mode but only supports read-only",
            );
        }
        return Ok(packets(
            Datagram::Udp(socket),
            None,
            Filter::Guard(guard),
            None,
            way,
        ));
    }
    let limit = o.time("accept-timeout").map(|t| Instant::now() + t);
    ctx.guard()?;
    if o.on("fork") {
        ctx.log.settle();
    }
    let listens = a.kind == Kind::UdpListen;
    let mut buf = vec![0; 65536];
    loop {
        ctx.wait_for_room(o)?;
        let own = socket.local_addr()?;
        ctx.log.say(
            Notice,
            format!(
                "{} {}",
                if listens {
                    "listening on UDP"
                } else {
                    "receiving on"
                },
                shown(own)
            ),
        );
        if !ctx.readable(socket.as_fd(), limit)? {
            ctx.log.say(Warning, "accept: Connection timed out");
            return Err(Failure {
                text: Vec::new(),
                status: 0,
            });
        }
        let received = if listens {
            socket.peek_from(&mut buf)
        } else {
            socket.recv_from(&mut buf)
        };
        let (size, peer) = match received {
            Ok(packet) => packet,
            // An answer to an earlier packet found no one.
            Err(e) if e.kind() == io::ErrorKind::ConnectionRefused => continue,
            Err(e) => return Err(fail(format!("recvfrom(): {}", bu_inet::reason(&e)))),
        };
        if !guard.admits(ctx, peer) {
            if listens {
                socket.recv_from(&mut buf)?;
            }
            continue;
        }
        ctx.log.say(
            Notice,
            format!(
                "{} from {}",
                if listens {
                    "accepting UDP connection"
                } else {
                    "receiving packet"
                },
                shown(peer)
            ),
        );
        if listens {
            if let Err(e) = sys::set_remote(socket.as_fd(), peer, None) {
                // Anyone can send a packet that names a sender without a way
                // back. That ends nobody else's service.
                ctx.log.say(
                    Warning,
                    format!("connect({}): {}", shown(peer), bu_inet::reason(&e)),
                );
                let _ = socket.recv_from(&mut buf);
                continue;
            }
        }
        if o.on("fork") && !ctx.fork_for(o)? {
            if listens {
                // This socket belongs to the new process and its peer.
                socket = bound()?;
            }
            continue;
        }
        describe(ctx, Some(peer), socket.local_addr().ok());
        return Ok(if listens {
            // Packets of others can have come before the socket had a peer.
            packets(Datagram::Udp(socket), None, Filter::Only(peer), None, way)
        } else {
            buf.truncate(size);
            packets(
                Datagram::Udp(socket),
                Some(Peer::Udp(peer)),
                Filter::Any,
                Some(buf),
                way,
            )
        });
    }
}

/// A name in the UNIX domain: a path, or on Linux an abstract name.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Local {
    name: Vec<u8>,
    hidden: bool,
}
impl Local {
    fn new(name: &[u8], hidden: bool) -> Self {
        Self {
            name: name.to_vec(),
            hidden,
        }
    }
    #[cfg(target_os = "linux")]
    pub fn address(&self) -> io::Result<std::os::unix::net::SocketAddr> {
        use std::os::linux::net::SocketAddrExt;
        if self.hidden {
            return std::os::unix::net::SocketAddr::from_abstract_name(&self.name);
        }
        std::os::unix::net::SocketAddr::from_pathname(path(&self.name))
    }
    #[cfg(not(target_os = "linux"))]
    pub fn address(&self) -> io::Result<std::os::unix::net::SocketAddr> {
        if self.hidden {
            return Err(io::Error::other("this system has no abstract socket names"));
        }
        std::os::unix::net::SocketAddr::from_pathname(path(&self.name))
    }
    pub fn of(address: &std::os::unix::net::SocketAddr) -> Option<Self> {
        use std::os::unix::ffi::OsStrExt;
        if let Some(name) = address.as_pathname() {
            return Some(Self::new(name.as_os_str().as_bytes(), false));
        }
        #[cfg(target_os = "linux")]
        {
            use std::os::linux::net::SocketAddrExt;
            address.as_abstract_name().map(|name| Self::new(name, true))
        }
        #[cfg(not(target_os = "linux"))]
        None
    }
    fn shown(&self) -> String {
        let mark = if self.hidden { "\\0" } else { "" };
        format!("AF=1 \"{mark}{}\"", show(&self.name))
    }
}
fn unix_shown(address: io::Result<std::os::unix::net::SocketAddr>) -> String {
    address
        .ok()
        .and_then(|a| Local::of(&a))
        .map_or_else(|| "AF=1 \"<anon>\"".into(), |l| l.shown())
}

/// Make room for a new entry, bind it, and give it its owner and mode.
fn unix_bind<T>(
    ctx: &mut Context,
    o: &Options,
    name: &Local,
    bind: impl FnOnce(&std::os::unix::net::SocketAddr) -> io::Result<T>,
) -> Result<T> {
    let file = path(&name.name);
    if !name.hidden && (o.on("unlink-early") || o.on("unlink")) {
        remove_early(file)?;
    }
    if !name.hidden && file.symlink_metadata().is_ok() {
        return Err(fail(format!("\"{}\" exists", show(&name.name))));
    }
    // No one gets more rights than the mode gives, not even for a moment.
    let mode = o.number("mode").filter(|_| !name.hidden).map(|m| m as u32);
    let mask = mode.map(|m| bu_sys::replace_umask(!m & 0o777));
    let result = name.address().and_then(|address| bind(&address));
    if let Some(mask) = mask {
        bu_sys::replace_umask(mask);
    }
    let socket =
        result.map_err(|e| fail(format!("bind({}): {}", name.shown(), bu_inet::reason(&e))))?;
    if !name.hidden {
        if o.number("unlink-close") != Some(0) {
            ctx.cleanups.push(Cleanup::new(file)?);
        }
        let (user, group) = owners(o)?;
        if user.is_some() || group.is_some() {
            std::os::unix::fs::lchown(file, user, group)?;
        }
    }
    Ok(socket)
}

fn unix_failure(a: &Address, name: &Local, e: &io::Error) -> Failure {
    let reason = bu_inet::reason(e);
    fail(if a.kind == Kind::UnixConnect {
        format!("connect(, {}): {reason}", name.shown())
    } else {
        format!("{}: {}: {reason}", a.name, show(&name.name))
    })
}

/// A socket of whichever kind listens at the name: a stream, or datagrams.
pub(super) fn local_client(ctx: &mut Context, a: &Address, way: Use) -> Result<End> {
    let name = Local::new(&a.words[0], a.hidden);
    ctx.log
        .say(Notice, format!("opening connection to {}", name.shown()));
    if a.options.text("bind").is_some() {
        // Only datagrams have a use for a name of their own here.
        return unix_datagram(ctx, a, &name, way);
    }
    let address = name.address().map_err(|e| unix_failure(a, &name, &e))?;
    // A listener that is behind with its connections holds this one up.
    let connected = waited(move || UnixStream::connect_addr(&address));
    ctx.check()?;
    match connected {
        Ok(stream) => {
            ctx.log.say(
                Notice,
                format!(
                    "successfully connected from local address {}",
                    unix_shown(stream.local_addr())
                ),
            );
            Ok(End::both(stream.into(), Shut::Down, way)?)
        }
        // EPROTOTYPE: there is a socket of another type.
        Err(e) if a.kind != Kind::UnixConnect && matches!(e.raw_os_error(), Some(91 | 41)) => {
            unix_datagram(ctx, a, &name, way)
        }
        Err(e) => Err(unix_failure(a, &name, &e)),
    }
}

/// Send datagrams to a name, and receive them from it.
fn unix_datagram(ctx: &mut Context, a: &Address, name: &Local, way: Use) -> Result<End> {
    let made = ctx.cleanups.len();
    let socket = match a.options.text("bind") {
        Some(own) => {
            let own = Local::new(own, a.hidden);
            unix_bind(ctx, &Options::default(), &own, UnixDatagram::bind_addr)?
        }
        None => UnixDatagram::unbound()?,
    };
    // A connected socket also finds out now that no one is there, and hears
    // no one else.
    if let Err(e) = name
        .address()
        .and_then(|address| socket.connect_addr(&address))
    {
        // The next attempt makes its own name again.
        ctx.cleanups.drain(made..).for_each(|entry| entry.remove());
        return Err(unix_failure(a, name, &e));
    }
    Ok(packets(
        Datagram::Unix(socket),
        None,
        Filter::Any,
        None,
        way,
    ))
}

pub(super) fn local(ctx: &mut Context, a: &Address, way: Use) -> Result<End> {
    let o = &a.options;
    let name = Local::new(&a.words[0], a.hidden);
    match a.kind {
        Kind::UnixConnect | Kind::UnixClient => {
            if a.kind == Kind::UnixConnect && o.text("bind").is_some() {
                return Err(fail("option \"bind\" is not supported for UNIX-CONNECT"));
            }
            return retrying(ctx, a, |ctx| local_client(ctx, a, way));
        }
        Kind::UnixSend => {
            return retrying(ctx, a, |ctx| unix_datagram(ctx, a, &name, way));
        }
        Kind::UnixListen => {
            let listener = unix_bind(ctx, o, &name, UnixListener::bind_addr)?;
            let backlog = o.number("backlog").unwrap_or(5);
            sys::set_listening(listener.as_fd(), backlog as i32)?;
            let here = name.shown();
            let stream = accept(ctx, a, listener.as_fd(), &here, |ctx| {
                let (stream, peer) = listener
                    .accept()
                    .map_err(|e| fail(format!("accept(): {}", bu_inet::reason(&e))))?;
                ctx.log.say(
                    Notice,
                    format!(
                        "accepting connection from {} on {here}",
                        unix_shown(Ok(peer))
                    ),
                );
                Ok(Some(stream))
            })?;
            return Ok(End::both(stream.into(), Shut::Down, way)?);
        }
        _ => {}
    }
    let socket = unix_bind(ctx, o, &name, UnixDatagram::bind_addr)?;
    if a.kind == Kind::UnixReceive {
        if way.writing {
            ctx.log.say(
                Warning,
                "address is opened in read-write mode but only supports read-only",
            );
        }
        return Ok(packets(
            Datagram::Unix(socket),
            None,
            Filter::Any,
            None,
            way,
        ));
    }
    ctx.guard()?;
    let mut buf = vec![0; 65536];
    loop {
        ctx.wait_for_room(o)?;
        ctx.log
            .say(Notice, format!("receiving on {}", name.shown()));
        ctx.readable(socket.as_fd(), None)?;
        let (size, from) = socket
            .recv_from(&mut buf)
            .map_err(|e| fail(format!("recvfrom(): {}", bu_inet::reason(&e))))?;
        let peer = Local::of(&from);
        ctx.log.say(
            Notice,
            format!("receiving packet from {}", unix_shown(Ok(from))),
        );
        if o.on("fork") && !ctx.fork_for(o)? {
            continue;
        }
        buf.truncate(size);
        return Ok(packets(
            Datagram::Unix(socket),
            peer.map(Peer::Unix),
            Filter::Any,
            Some(buf),
            way,
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::{base64, host_and_port, parse_range};

    #[test]
    fn addresses_in_options() {
        assert_eq!(
            host_and_port(b"[::1]:80"),
            (Some(&b"[::1]"[..]), Some(&b"80"[..]))
        );
        assert_eq!(host_and_port(b":80"), (None, Some(&b"80"[..])));
        assert_eq!(host_and_port(b"[::1]"), (Some(&b"[::1]"[..]), None));
        assert_eq!(
            parse_range(b"10.0.0.0:255.0.0.0"),
            parse_range(b"10.0.0.0/8")
        );
        assert!(parse_range(b"[::1]/128").is_some_and(|r| r.prefix_len() == 128));
        assert!(parse_range(b"nonsense").is_none());
        assert_eq!(
            base64(b"Aladdin:open sesame"),
            b"QWxhZGRpbjpvcGVuIHNlc2FtZQ=="
        );
        assert_eq!(base64(b"ab"), b"YWI=");
    }
}
