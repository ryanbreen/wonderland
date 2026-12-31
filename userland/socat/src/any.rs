//! The addresses beyond IP and paths: SOCKET-*, whose addresses are bytes, VSOCK, ACCEPT-FD, and
//! the network interfaces of INTERFACE and TUN.
use super::{
    address::{packets, Address, Kind, Use},
    channel::{Datagram, End, Filter, Peer, Reader, Shut, Way, Writer},
    log::*,
    options::{integer, Options},
    socket::{accept, listening, refuse, retrying, set_options, Guard, Stage},
    waited, Context,
};
use bu_netcfg::Net;
use bu_sys::{
    any_socket::{self as sys, Place},
    tuntap::{Device, DEVICE, NO_INFORMATION, TAP, TUN},
};
use std::{
    io,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
    os::{
        fd::{AsFd, AsRawFd, BorrowedFd, OwnedFd},
        unix::ffi::OsStrExt,
    },
};

/// AF_INET6, AF_PACKET, and AF_VSOCK (socket(2), packet(7), and vsock(7)).
const IPV6: u16 = if cfg!(target_os = "macos") {
    30
} else if cfg!(target_os = "freebsd") {
    28
} else {
    10
};
const PACKET: u16 = 17;
const VSOCK: u16 = 40;
/// Any context of vsock(7).
const ANYONE: u32 = u32::MAX;

/// An address of IP that came as bytes.
fn internet(place: &Place) -> Option<SocketAddr> {
    let rest = place.rest();
    let port = u16::from_be_bytes(rest.first_chunk().copied()?);
    let ip: IpAddr = if place.family() == 2 {
        Ipv4Addr::from(*rest.get(2..)?.first_chunk::<4>()?).into()
    } else if place.family() == IPV6 {
        Ipv6Addr::from(*rest.get(6..)?.first_chunk::<16>()?).into()
    } else {
        return None;
    };
    Some(SocketAddr::new(ip, port))
}
/// The context and the port of vsock(7).
fn context(place: &Place) -> Option<(u32, u32)> {
    let word = |at: usize| Some(u32::from_ne_bytes(*place.rest().get(at..)?.first_chunk()?));
    (place.family() == VSOCK).then_some((word(6)?, word(2)?))
}
pub(super) fn shown(place: &Place) -> String {
    if let Some(address) = internet(place) {
        return super::socket::shown(address);
    }
    if let Some((cid, port)) = context(place) {
        return format!("AF={VSOCK} cid:{cid} port:{port}");
    }
    let digits: String = place.rest().iter().map(|b| format!("{b:02x}")).collect();
    format!("AF={} 0x{digits}", place.family())
}

/// Bytes in the form that socat(1) calls dalan, under DATA VALUES: a letter for the type, and
/// one item or several of it with white space between them. A type can follow another at once,
/// and an item before any type is an integer.
pub(super) fn data(text: &[u8]) -> Result<Vec<u8>> {
    let wrong = || fail(format!("syntax error in \"{}\"", show(text)));
    let mut out = Vec::new();
    let (mut rest, mut kind) = (text, b'i');
    loop {
        rest = rest.trim_ascii_start();
        let Some(&first) = rest.first() else {
            return Ok(out);
        };
        if matches!(first, b'"' | b'\'') {
            rest = &rest[1..];
            let from = out.len();
            loop {
                let (&c, tail) = rest.split_first().ok_or_else(wrong)?;
                rest = tail;
                if c == first {
                    break;
                }
                out.push(if c == b'\\' {
                    let (&c, tail) = rest.split_first().ok_or_else(wrong)?;
                    rest = tail;
                    unescaped(c)
                } else {
                    c
                });
            }
            if first == b'\'' && out.len() != from + 1 {
                return Err(wrong());
            }
            continue;
        }
        if is_type(first) {
            kind = first;
            rest = &rest[1..];
        }
        if kind == b'x' {
            let count = rest.iter().take_while(|b| b.is_ascii_hexdigit()).count();
            let digits = &rest[..count];
            // A length that is odd says nothing about where the missing digit was.
            let foreign = rest.get(count).is_some_and(|b| !b.is_ascii_whitespace() && !is_type(*b));
            if count % 2 != 0 || count == 0 && foreign {
                return Err(wrong());
            }
            let digit = |b: u8| (b as char).to_digit(16).unwrap_or(0) as u8;
            out.extend(digits.chunks(2).map(|two| digit(two[0]) << 4 | digit(two[1])));
            rest = &rest[count..];
            continue;
        }
        let sign = usize::from(rest.starts_with(b"-"));
        let digits = rest[sign..].iter().take_while(|b| b.is_ascii_digit());
        let count = sign + digits.count();
        let number = std::str::from_utf8(&rest[..count]).ok();
        let number: i128 = number.and_then(|n| n.parse().ok()).ok_or_else(wrong)?;
        rest = &rest[count..];
        let size = match kind {
            b'i' | b'I' => 4,
            b'l' | b'L' => size_of::<std::ffi::c_long>(),
            b's' | b'S' => 2,
            _ => 1,
        };
        let signed = kind.is_ascii_lowercase();
        let bits = 8 * size as u32;
        let (least, most) = match signed {
            true => (-1i128 << (bits - 1), (1i128 << (bits - 1)) - 1),
            false => (0, (1i128 << bits) - 1),
        };
        if !(least..=most).contains(&number) {
            return Err(fail(format!("number too large in \"{}\"", show(text))));
        }
        let bytes = number.to_le_bytes();
        let from = out.len();
        out.extend(&bytes[..size]);
        if cfg!(target_endian = "big") {
            out[from..].reverse();
        }
    }
}
fn is_type(c: u8) -> bool {
    b"xiIlLsSbB\"'".contains(&c)
}
fn unescaped(c: u8) -> u8 {
    match c {
        b'n' => b'\n',
        b'r' => b'\r',
        b't' => b'\t',
        b'f' => 12,
        b'b' => 8,
        b'a' => 7,
        b'e' => 27,
        b'0' => 0,
        c => c,
    }
}

/// The three numbers of socket(2).
struct Shape {
    family: i32,
    kind: i32,
    protocol: i32,
}
impl Shape {
    /// From the words before the address, where a stream has no word for its type.
    fn of(a: &Address) -> Result<Self> {
        let words = &a.words[..a.words.len() - 1];
        let mut numbers = [0; 3];
        let stream = words.len() == 2;
        for (at, word) in words.iter().enumerate() {
            let at = if stream && at == 1 { 2 } else { at };
            let number = integer(word).and_then(|n| i32::try_from(n).ok());
            numbers[at] =
                number.ok_or_else(|| fail(format!("garbage in parameter: \"{}\"", show(word))))?;
        }
        let [family, mut kind, protocol] = numbers;
        if stream {
            kind = 1;
        }
        Ok(Self { family, kind, protocol })
    }
    fn open(&self, o: &Options) -> Result<OwnedFd> {
        let kind = o.number("type").map_or(self.kind, |n| n as i32);
        let protocol = o.number("protocol").map_or(self.protocol, |n| n as i32);
        sys::open(self.family, kind, protocol).map_err(|e| {
            let reason = bu_inet::reason(&e);
            fail(format!("socket({}, {kind}, {protocol}): {reason}", self.family))
        })
    }
    fn place(&self, bytes: &[u8]) -> Result<Place> {
        let family = u16::try_from(self.family).ok();
        family
            .and_then(|family| Place::new(family, bytes))
            .ok_or_else(|| fail("the address is too long, or its family is not one"))
    }
}
/// The number of a context or a port of vsock(7).
fn number(word: &[u8], what: &str) -> Result<u32> {
    let value = integer(word).filter(|_| !word.is_empty());
    let value = value.and_then(|n| match n {
        -1 => Some(ANYONE),
        n => u32::try_from(n).ok(),
    });
    value.ok_or_else(|| fail(format!("sockaddr_vm - garbage in {what}: \"{}\"", show(word))))
}
/// struct sockaddr_vm after its family: two bytes of zero, the port, the context, and four more.
fn meeting(shape: &Shape, cid: u32, port: u32) -> Result<Place> {
    let (port, cid) = (port.to_ne_bytes(), cid.to_ne_bytes());
    shape.place(&[&[0; 2], &port[..], &cid, &[0; 4]].concat())
}

fn bind(fd: BorrowedFd<'_>, place: &Place) -> Result<()> {
    sys::set_local(fd, place).map_err(|e| {
        let (number, reason) = (fd.as_raw_fd(), bu_inet::reason(&e));
        fail(format!("bind({number}, {{{}}}, {}): {reason}", shown(place), place.length()))
    })
}
/// The address of the bind option, for the family of the address.
fn own_place(a: &Address, shape: &Shape) -> Result<Option<Place>> {
    let Some(text) = a.options.text("bind") else {
        return Ok(None);
    };
    if text.is_empty() {
        return Err(fail("option \"bind\": the address is empty"));
    }
    if a.kind != Kind::VsockConnect && a.kind != Kind::VsockListen {
        return shape.place(&data(text)?).map(Some);
    }
    let (cid, port) = match text.iter().position(|&b| b == b':') {
        Some(at) => (&text[..at], Some(&text[at + 1..])),
        None => (text, None),
    };
    let cid = if cid.is_empty() { ANYONE } else { number(cid, "cid")? };
    let port = port.map_or(Ok(ANYONE), |port| number(port, "port"))?;
    meeting(shape, cid, port).map(Some)
}

/// SOCKET-CONNECT, SOCKET-LISTEN, VSOCK-CONNECT, VSOCK-LISTEN, and ACCEPT-FD.
pub(super) fn stream(ctx: &mut Context, a: &Address, way: Use) -> Result<End> {
    let o = &a.options;
    let fd = match a.kind {
        Kind::AcceptFd => {
            let word = &a.words[0];
            let number = integer(word).and_then(|n| i32::try_from(n).ok());
            let number =
                number.ok_or_else(|| fail(format!("invalid file descriptor \"{}\"", show(word))))?;
            let own = bu_sys::shell::duplicate_number(number).map_err(|e| {
                fail(format!("file descriptor {number}: {}", bu_inet::reason(&e)))
            })?;
            // A program run later gets the connection, and not the socket that listens.
            bu_sys::launch::inherit(number, true)?;
            let text = format!("using file descriptor {number} accepting a connection");
            ctx.log.say(Notice, text);
            next(ctx, a, own)?
        }
        Kind::AnyListen | Kind::VsockListen => {
            let (shape, place) = there(a)?;
            let place = match own_place(a, &shape)? {
                // The port is the address's own argument.
                Some(own) if a.kind == Kind::VsockListen => {
                    let (cid, _) = context(&own).unwrap_or((ANYONE, 0));
                    let (_, port) = context(&place).unwrap_or((ANYONE, 0));
                    meeting(&shape, cid, port)?
                }
                Some(own) => own,
                None => place,
            };
            let own = listening(ctx, o, || {
                let fd = shape.open(o)?;
                if !o.unset("reuseaddr") && a.kind == Kind::AnyListen {
                    let on = o.number("reuseaddr").unwrap_or(1) as i32;
                    use bu_sys::socket::{set, Setting::ReuseAddress};
                    // A family that does not know it has no old connections in the way.
                    let _ = set(fd.as_fd(), ReuseAddress, on);
                }
                set_options(fd.as_fd(), o, Stage::Listener)?;
                bind(fd.as_fd(), &place)?;
                Ok(fd)
            })?;
            next(ctx, a, own)?
        }
        _ => {
            let (shape, place) = there(a)?;
            retrying(ctx, a, |ctx| {
                let fd = shape.open(o)?;
                set_options(fd.as_fd(), o, Stage::Client)?;
                if let Some(own) = own_place(a, &shape)? {
                    bind(fd.as_fd(), &own)?;
                }
                let name = shown(&place);
                ctx.log.say(Notice, format!("opening connection to {name}"));
                let copy = fd.try_clone()?;
                waited(move || sys::set_remote(copy.as_fd(), &place)).map_err(|e| {
                    let reason = bu_inet::reason(&e);
                    let number = fd.as_raw_fd();
                    fail(format!("connect({number}, {name}, {}): {reason}", place.length()))
                })?;
                set_options(fd.as_fd(), o, Stage::Connected)?;
                let own = sys::local(fd.as_fd()).map(|own| shown(&own)).unwrap_or_default();
                let text = format!("successfully connected from local address {own}");
                ctx.log.say(Notice, text);
                Ok(fd)
            })?
        }
    };
    Ok(End::both(fd, Shut::Down, way)?)
}
/// The socket and the address that the words name.
fn there(a: &Address) -> Result<(Shape, Place)> {
    let vsock = Shape { family: VSOCK.into(), kind: 1, protocol: 0 };
    match a.kind {
        Kind::VsockConnect => {
            let (cid, port) = (number(&a.words[0], "cid")?, number(&a.words[1], "port")?);
            let place = meeting(&vsock, cid, port)?;
            Ok((vsock, place))
        }
        Kind::VsockListen => {
            let place = meeting(&vsock, ANYONE, number(&a.words[0], "port")?)?;
            Ok((vsock, place))
        }
        _ => {
            let shape = Shape::of(a)?;
            let bytes = data(a.words.last().map_or(&[][..], |w| w))?;
            let place = shape.place(&bytes)?;
            Ok((shape, place))
        }
    }
}
/// Wait for a connection of a socket that listens.
fn next(ctx: &mut Context, a: &Address, own: OwnedFd) -> Result<OwnedFd> {
    let sieve = Sieve::new(a)?;
    let here = shown(&sys::local(own.as_fd())?);
    let (fd, peer) = accept(ctx, a, own.as_fd(), &here, |ctx| {
        let (fd, peer) = sys::take(own.as_fd())
            .map_err(|e| fail(format!("accept(): {}", bu_inet::reason(&e))))?;
        let here = sys::local(fd.as_fd()).map(|own| shown(&own)).unwrap_or_default();
        let text = format!("accepting connection from {} on {here}", shown(&peer));
        ctx.log.say(Notice, text);
        if let Some(option) = sieve.refusal(&peer) {
            refuse(ctx, &shown(&peer), option);
            return Ok(None);
        }
        Ok(Some((fd, peer)))
    })?;
    set_options(fd.as_fd(), &a.options, Stage::Accepted)?;
    describe(ctx, &peer, sys::local(fd.as_fd()).ok());
    Ok(fd)
}
/// The two ends for a program's environment.
fn describe(ctx: &mut Context, peer: &Place, own: Option<Place>) {
    let own = own.unwrap_or(*peer);
    if let (Some(peer), Some(own)) = (internet(peer), internet(&own)) {
        return super::socket::describe(ctx, Some(peer), Some(own));
    }
    for (what, place) in [("PEER", *peer), ("SOCK", own)] {
        if let Some((cid, port)) = context(&place) {
            ctx.set(&format!("{what}ADDR"), cid.to_string().into());
            ctx.set(&format!("{what}PORT"), port.to_string().into());
        }
    }
}

/// The peers that range lets in: an address of IP in its usual form, or the bytes of an address
/// and a mask for them.
#[derive(Clone, Debug)]
pub(super) enum Sieve {
    Internet(Guard),
    Bytes(Vec<u8>, Vec<u8>),
}
impl Sieve {
    fn new(a: &Address) -> Result<Self> {
        if let (Some(text), false) = (a.options.text("range"), a.kind == Kind::AcceptFd) {
            let halves = text.iter().position(|&b| b == b':');
            let halves = halves.map(|at| (data(&text[..at]), data(&text[at + 1..])));
            if let Some((Ok(value), Ok(mask))) = halves {
                if value.len() == mask.len() {
                    return Ok(Self::Bytes(value, mask));
                }
            }
        }
        Guard::new(&a.options).map(Self::Internet)
    }
    pub fn refusal(&self, peer: &Place) -> Option<&'static str> {
        match self {
            Self::Internet(guard) => match internet(peer) {
                Some(peer) => guard.refusal(peer),
                // An address of another kind is in no range of IP.
                None => (!guard.is_open()).then_some("range"),
            },
            Self::Bytes(value, mask) => {
                let rest = peer.rest();
                let fits = |(at, mask): (usize, &u8)| {
                    rest.get(at).is_some_and(|own| own & mask == value[at] & mask) || *mask == 0
                };
                (!mask.iter().enumerate().all(fits)).then_some("range")
            }
        }
    }
}

/// SOCKET-SENDTO, SOCKET-DATAGRAM, SOCKET-RECV, and SOCKET-RECVFROM.
pub(super) fn datagram(ctx: &mut Context, a: &Address, way: Use) -> Result<End> {
    let o = &a.options;
    let (shape, place) = there(a)?;
    let fd = shape.open(o)?;
    if o.on("reuseaddr") {
        bu_sys::socket::set(fd.as_fd(), bu_sys::socket::Setting::ReuseAddress, 1)?;
    }
    set_options(fd.as_fd(), o, Stage::Client)?;
    let own = own_place(a, &shape)?;
    if matches!(a.kind, Kind::AnySend | Kind::AnyExchange) {
        if let Some(own) = own {
            bind(fd.as_fd(), &own)?;
        }
        ctx.log
            .say(Notice, format!("opening connection to {}", shown(&place)));
        let from = match a.kind {
            Kind::AnySend => Filter::Place(place),
            _ => Filter::Sieve(Sieve::new(a)?),
        };
        let socket = Datagram::Any { fd, tagged: false };
        return Ok(packets(socket, Some(Peer::Any(place)), from, None, way));
    }
    bind(fd.as_fd(), &own.unwrap_or(place))?;
    let sieve = Sieve::new(a)?;
    let socket = Datagram::Any { fd, tagged: false };
    if a.kind == Kind::AnyReceive {
        if way.writing {
            let text = "address is opened in read-write mode but only supports read-only";
            ctx.log.say(Warning, text);
        }
        return Ok(packets(socket, None, Filter::Sieve(sieve), None, way));
    }
    ctx.guard()?;
    if o.on("fork") {
        ctx.log.settle();
    }
    let mut buf = vec![0; 65536];
    loop {
        ctx.wait_for_room(o)?;
        let own = sys::local(socket.fd())?;
        ctx.log.say(Notice, format!("receiving on {}", shown(&own)));
        ctx.readable(socket.fd(), None)?;
        let (size, peer, _) = match sys::receive(socket.fd(), &mut buf) {
            // An answer to an earlier packet found no one.
            Err(e) if e.kind() == io::ErrorKind::ConnectionRefused => continue,
            result => {
                result.map_err(|e| fail(format!("recvfrom(): {}", bu_inet::reason(&e))))?
            }
        };
        if let Some(option) = sieve.refusal(&peer) {
            refuse(ctx, &shown(&peer), option);
            continue;
        }
        ctx.log
            .say(Notice, format!("receiving packet from {}", shown(&peer)));
        if o.on("fork") && !ctx.fork_for(o)? {
            continue;
        }
        describe(ctx, &peer, Some(own));
        buf.truncate(size);
        return Ok(packets(socket, Some(Peer::Any(peer)), Filter::Any, Some(buf), way));
    }
}

/// The interface with this name, by its number.
fn interface_index(name: &[u8]) -> Result<u32> {
    let unknown = || fail(format!("unknown interface \"{}\"", show(name)));
    if name.is_empty() || name.len() > 15 {
        return Err(unknown());
    }
    let net = Net::open().map_err(|_| unknown())?;
    net.index(name).map_err(|_| unknown())
}

/// All packets of an interface, with the headers of its link.
pub(super) fn interface(ctx: &mut Context, a: &Address, way: Use) -> Result<End> {
    let o = &a.options;
    if !cfg!(any(target_os = "linux", target_os = "breenix")) {
        return Err(fail("this system has no packet sockets"));
    }
    /// ETH_P_ALL of packet(7), in the order of the network.
    const ALL: u16 = 3u16.to_be();
    let shape = Shape {
        family: PACKET.into(),
        kind: 3,
        protocol: ALL.into(),
    };
    let name = &a.words[0];
    let index = interface_index(name)?;
    let fd = shape.open(o)?;
    set_options(fd.as_fd(), o, Stage::Client)?;
    let failed = |e: io::Error| {
        fail(format!("interface \"{}\": {}", show(name), bu_inet::reason(&e)))
    };
    // PACKET_MR_PROMISC and PACKET_MR_ALLMULTI of packet(7) end with the socket, so an interface
    // that others use does not stay that way. Its own flags are left alone, also with `promisc=0`.
    let members = [("iff-promisc", 1u16), ("iff-allmulti", 2)];
    for (option, kind) in members {
        if o.on(option) {
            let mut wish = [0; 16];
            wish[..4].copy_from_slice(&index.to_ne_bytes());
            wish[4..6].copy_from_slice(&kind.to_ne_bytes());
            // PACKET_ADD_MEMBERSHIP of SOL_PACKET.
            bu_sys::socket::set_bytes(fd.as_fd(), 263, 1, &wish).map_err(failed)?;
        }
    }
    let mut others = FLAGS.to_vec();
    others.retain(|(name, _)| members.iter().all(|(option, _)| name != option));
    if others.iter().any(|(option, _)| o.number(option).is_some()) {
        let mut net = Net::open().map_err(failed)?;
        set_flags(&mut net, name, o, &others).map_err(failed)?;
    }
    // struct sockaddr_ll after its family: the protocol, the number of the interface, and
    // nothing yet about its hardware.
    let mut bytes = [0; 18];
    bytes[..2].copy_from_slice(&ALL.to_ne_bytes());
    bytes[2..6].copy_from_slice(&index.to_ne_bytes());
    let place = shape.place(&bytes)?;
    bind(fd.as_fd(), &place)?;
    let tagged = o.on("retrieve-vlan");
    if tagged {
        sys::want_tags(fd.as_fd())?;
    }
    let mut own = sys::local(fd.as_fd())?;
    // The kernel leaves out the end of the hardware address, and wants it all to send.
    bytes[..own.rest().len().min(18)].copy_from_slice(&own.rest()[..own.rest().len().min(18)]);
    own = shape.place(&bytes)?;
    let text = format!("successfully prepared local socket {}", shown(&own));
    ctx.log.say(Notice, text);
    let socket = Datagram::Any { fd, tagged };
    Ok(packets(socket, Some(Peer::Any(own)), Filter::Arriving, None, way))
}
/// Whether a packet of an interface is one that this machine sent: PACKET_OUTGOING of packet(7),
/// in the type of the packet, which comes behind the type of the hardware.
pub(super) fn is_outgoing(from: &Place) -> bool {
    from.rest().get(8) == Some(&4)
}

/// The flags of an interface that an option can set, from netdevice(7).
const FLAGS: &[(&str, u16)] = &[
    ("iff-up", 1),
    ("iff-broadcast", 1 << 1),
    ("iff-debug", 1 << 2),
    ("iff-loopback", 1 << 3),
    ("iff-pointopoint", 1 << 4),
    ("iff-notrailers", 1 << 5),
    ("iff-running", 1 << 6),
    ("iff-noarp", 1 << 7),
    ("iff-promisc", 1 << 8),
    ("iff-allmulti", 1 << 9),
    ("iff-master", 1 << 10),
    ("iff-slave", 1 << 11),
    ("iff-multicast", 1 << 12),
    ("iff-portsel", 1 << 13),
    ("iff-automedia", 1 << 14),
];

/// Set and clear the FLAGS of an interface that the options name.
fn set_flags(net: &mut Net, name: &[u8], o: &Options, flags: &[(&str, u16)]) -> io::Result<()> {
    let before = net.flags(name)?;
    let mut after = before;
    for (option, bit) in flags {
        match o.number(option) {
            Some(0) => after &= !bit,
            Some(_) => after |= bit,
            None => {}
        }
    }
    match after == before {
        true => Ok(()),
        false => net.set_flags(name, after),
    }
}

/// ADDRESS/BITS of an interface.
fn network(text: &[u8]) -> Result<(Ipv4Addr, Ipv4Addr)> {
    let at = text.iter().position(|&b| b == b'/');
    let at = at.ok_or_else(|| fail(format!("missing netmask delimiter in \"{}\"", show(text))))?;
    let wrong = |what: &str| fail(format!("not a valid IPv4 {what} in \"{}\"", show(text)));
    let Some(IpAddr::V4(address)) = bu_inet::parse_ip(&text[..at]) else {
        return Err(wrong("address"));
    };
    let bits = integer(&text[at + 1..]).ok_or_else(|| wrong("netmask"))?;
    if bits > 32 {
        return Err(fail(format!("IPv4 netmask \"{}\" is too large", show(text))));
    }
    let bits = u32::try_from(bits).map_err(|_| wrong("netmask"))?;
    let mask = u32::MAX.checked_shl(32 - bits).unwrap_or(0);
    Ok((address, mask.into()))
}

/// A new network interface whose packets go to the other address.
pub(super) fn tunnel(ctx: &mut Context, a: &Address, way: Use) -> Result<End> {
    let o = &a.options;
    let network = a.words.first().map(|text| network(text)).transpose()?;
    let kind = match o.text("tun-type") {
        None | Some(b"tun") => TUN,
        Some(b"tap") => TAP,
        Some(other) => return Err(fail(format!("unknown tun-type \"{}\"", show(other)))),
    };
    let quiet = if o.on("iff-no-pi") { NO_INFORMATION } else { 0 };
    let wanted = o.text("tun-name").unwrap_or_default();
    if wanted.len() > 15 {
        // A name that is cut could be the one of another interface.
        let text = format!("tun-name \"{}\" is longer than 15 characters", show(wanted));
        return Err(fail(text));
    }
    ctx.log.say(Notice, "creating tunnel network interface");
    let file = o.text("tun-device").unwrap_or(DEVICE.as_bytes());
    let device = Device::open_at(std::ffi::OsStr::from_bytes(file).as_ref())
        .map_err(|e| fail(format!("open(\"{}\", 02, 0666): {}", show(file), bu_inet::reason(&e))))?;
    let name = device.attach(wanted, kind | quiet).map_err(|e| {
        let reason = bu_inet::reason(&e);
        fail(format!("ioctl(TUNSETIFF, \"{}\"): {reason}", show(wanted)))
    })?;
    ctx.log
        .say(Notice, format!("TUN: new device \"{}\"", show(&name)));
    let failed = |e: io::Error| {
        let reason = bu_inet::reason(&e);
        fail(format!("interface \"{}\": {reason}", show(&name)))
    };
    let mut net = Net::open().map_err(failed)?;
    if let Some((address, mask)) = network {
        net.set_address(&name, address.into(), Some(mask.into())).map_err(failed)?;
    }
    set_flags(&mut net, &name, o, FLAGS).map_err(failed)?;
    let file = device.into_file();
    let mut end = End::default();
    if way.writing {
        let mut writer = Writer::new(Way::Stream(file.try_clone()?), Shut::Nothing);
        // One write is one packet.
        writer.chunk = Some(usize::MAX);
        end.writer = Some(writer);
    }
    if way.reading {
        end.reader = Some(Reader::new(Way::Stream(file)));
    }
    Ok(end)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn data_have_types() {
        let read = |text: &str| data(text.as_bytes()).map_err(|e| e.text);
        assert_eq!(read("x007bxc0a80100x0000").unwrap(), [0, 0x7b, 0xc0, 0xa8, 1, 0, 0, 0]);
        assert_eq!(read("\"ab\\n\"'c'").unwrap(), b"ab\nc");
        let mut both = (-1000i32).to_ne_bytes().to_vec();
        both.extend(7i32.to_ne_bytes());
        both.extend([0xff, 200]);
        both.extend(1234u16.to_ne_bytes());
        assert_eq!(read("-1000 7b-1B200S1234").unwrap(), both);
        assert_eq!(read("x12 34 b5 6").unwrap(), [0x12, 0x34, 5, 6]);
        assert_eq!(read("zz").unwrap_err(), b"syntax error in \"zz\"");
        for wrong in ["x123", "x12g", "b300", "B-1", "'ab'", "\"ab", "s", "i-"] {
            assert!(read(wrong).is_err(), "{wrong}");
        }
        assert_eq!(read("").unwrap(), b"");
    }

    #[test]
    fn a_network_has_an_address_and_a_mask() {
        let (address, mask) = network(b"10.7.7.1/20").ok().unwrap();
        assert_eq!((address.octets(), mask.octets()), ([10, 7, 7, 1], [255, 255, 240, 0]));
        assert_eq!(network(b"10.7.7.1/0").ok().unwrap().1.octets(), [0; 4]);
        for wrong in ["10.7.7.1", "10.7.7.1/33", "10.7.7.1/-1", "::1/64", "10.7.7.1/255.0.0.0"] {
            assert!(network(wrong.as_bytes()).is_err(), "{wrong}");
        }
    }

    #[test]
    fn places_show_what_they_hold() {
        let place = |family, rest: &[u8]| shown(&Place::new(family, rest).unwrap());
        assert_eq!(place(2, &[0, 80, 10, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0]), "AF=2 10.0.0.1:80");
        assert_eq!(place(99, &[0, 0x1f]), "AF=99 0x001f");
        // Too short for what the family says it is.
        assert_eq!(place(2, &[0]), "AF=2 0x00");
        assert_eq!(place(VSOCK, &[0; 9]), "AF=40 0x000000000000000000");
    }
}
