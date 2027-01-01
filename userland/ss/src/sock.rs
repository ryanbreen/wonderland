//! Sockets, from sock_diag(7) or from the proc_pid_net(5) tables of a kernel
//! without it. The attribute numbers that sock_diag(7) does not list were
//! observed in a running kernel's answers.
use crate::filter::{BOUND, NEW_RECEIVED};
use bu_netcfg::kernel::{
    strerror, word, Answer, Attrs, KernelError, Netlink, Request, DUMP, SOCK_DESTROY,
};
use bu_netcfg::{fields, hex, invalid, local_rows, num, refuse, Net, Result};
use std::collections::HashMap;
use std::io::Read;
use std::net::IpAddr;

/// The kinds of socket, in the order they are listed.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Netlink = 1,
    PacketRaw = 2,
    PacketDatagram = 4,
    UnixStream = 8,
    UnixDatagram = 16,
    UnixPacket = 32,
    Raw = 64,
    Udp = 128,
    Tcp = 256,
    Dccp = 512,
    Sctp = 1024,
    VsockStream = 2048,
    VsockDatagram = 4096,
    Mptcp = 8192,
}
pub const PACKET: u16 = 2 | 4;
pub const UNIX: u16 = 8 | 16 | 32;
pub const VSOCK: u16 = 2048 | 4096;
pub const INET: u16 = 64 | 128 | 256 | 512 | 1024 | 8192;
/// The kinds that can be bound and no more.
const CONNECTED: u16 = 256 | 512 | 8192;
/// The kinds that the kernel tells of when they close.
pub const TOLD: u16 = 128 | 256;
impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Kind::Netlink => "nl",
            Kind::PacketRaw => "p_raw",
            Kind::PacketDatagram => "p_dgr",
            Kind::UnixStream => "u_str",
            Kind::UnixDatagram => "u_dgr",
            Kind::UnixPacket => "u_seq",
            Kind::Raw => "raw",
            Kind::Udp => "udp",
            Kind::Tcp => "tcp",
            Kind::Dccp => "dccp",
            Kind::Sctp => "sctp",
            Kind::VsockStream => "v_str",
            Kind::VsockDatagram => "v_dgr",
            Kind::Mptcp => "mptcp",
        }
    }
    /// The protocol number, for a kind that inet_diag knows.
    fn protocol(self) -> u16 {
        match self {
            Kind::Raw => 255,
            Kind::Udp => 17,
            Kind::Dccp => 33,
            Kind::Sctp => 132,
            Kind::Mptcp => 262,
            _ => 6,
        }
    }
    fn unix(kind: u32) -> Option<Self> {
        match kind {
            1 => Some(Kind::UnixStream),
            2 => Some(Kind::UnixDatagram),
            5 => Some(Kind::UnixPacket),
            _ => None,
        }
    }
}

/// One end of a socket.
#[derive(Clone, Debug)]
pub enum End {
    Inet(IpAddr, u16),
    /// A path or an abstract name, which starts with a zero byte, and the
    /// inode of the socket.
    Unix(Vec<u8>, u32),
    /// An Ethernet protocol, and the interface it is bound to.
    Packet(u32, u32),
    /// A netlink(7) protocol and port.
    Netlink(u32, u32),
    /// A vsock(7) context and port. All ones stand for any.
    Vsock(u32, u32),
    None,
}

/// What packet(7) sockets have besides. Each ring is seven words.
pub struct Packet {
    pub version: u32,
    pub threshold: u32,
    pub flags: u32,
    pub receive: Option<Vec<u8>>,
    pub transmit: Option<Vec<u8>>,
    pub fanout: Option<u32>,
    pub filter: Option<Vec<u8>>,
}

/// What the kernel says about one socket.
pub struct Socket {
    pub kind: Kind,
    pub state: u8,
    pub local: End,
    pub peer: End,
    pub received: u32,
    pub sent: u32,
    /// The timer's kind, the milliseconds left, and the retransmissions.
    pub timer: (u8, u32, u32),
    pub user: u32,
    pub inode: u32,
    pub cookie: Option<u64>,
    pub interface: u32,
    pub shutdown: Option<u8>,
    pub memory: Option<Vec<u8>>,
    pub info: Option<Vec<u8>>,
    pub control: Option<Vec<u8>>,
    pub tos: Option<u8>,
    pub class: Option<u8>,
    pub class_id: Option<u32>,
    pub mark: u32,
    pub only6: Option<u8>,
    /// Whether the kernel told of it as it closed.
    pub gone: bool,
    pub cgroup: Option<u64>,
    pub options: Option<Vec<u8>>,
    /// The inode and device of a Unix socket's path.
    pub file: Option<(u32, u32)>,
    /// The sockets waiting to be accepted.
    pub waiting: Option<Vec<u32>>,
    pub packet: Option<Packet>,
    /// Whether the kernel chose the local port or name, if it says.
    pub automatic: Option<bool>,
    /// The state of an SCTP association, which follows its socket, and the
    /// addresses of each end, as sockaddr_storage records.
    pub association: Option<u8>,
    pub ends: Option<(Vec<u8>, Vec<u8>)>,
}
impl Socket {
    /// The first column. The kernel's own list of raw sockets tells each by its
    /// protocol, as in the original.
    pub fn name(&self) -> &'static str {
        match self.local {
            End::Inet(_, protocol) if self.kind == Kind::Raw && self.cookie.is_some() => {
                match protocol {
                    6 => "tcp",
                    17 => "udp",
                    33 => "dccp",
                    58 => "icmp6",
                    132 => "sctp",
                    _ => "???",
                }
            }
            _ => self.kind.name(),
        }
    }
    fn new(kind: Kind, state: u8, local: End, peer: End) -> Self {
        Self {
            kind,
            state,
            local,
            peer,
            received: 0,
            sent: 0,
            timer: (0, 0, 0),
            user: 0,
            inode: 0,
            cookie: None,
            interface: 0,
            shutdown: None,
            memory: None,
            info: None,
            control: None,
            tos: None,
            class: None,
            class_id: None,
            mark: 0,
            only6: None,
            gone: false,
            cgroup: None,
            options: None,
            file: None,
            waiting: None,
            packet: None,
            automatic: None,
            association: None,
            ends: None,
        }
    }
}

/// Which sockets to read: their kinds, their states, and one IP version.
pub struct Wanted {
    pub kinds: u16,
    pub states: u16,
    pub version: Option<u8>,
    /// The inet_diag extensions to ask for, as bits.
    pub more: u8,
    /// Whether to ask which local ports the kernel chose.
    pub automatic: bool,
    /// Whether a table will not do where sock_diag(7) fails: it does not say
    /// enough to close a socket.
    pub whole: bool,
}
impl Wanted {
    fn has(&self, kind: Kind) -> bool {
        self.kinds & kind as u16 != 0
    }
}
/// The messages of an answer. A kernel without the protocol says ENOENT, and
/// has no sockets of it.
fn listed(answer: Answer) -> Result<Vec<bu_netcfg::kernel::Message>> {
    const NOTHING: i32 = 2;
    match answer.error {
        Some(KernelError { errno: NOTHING, .. }) => Ok(vec![]),
        _ => answer.check(),
    }
}

pub const BY_FAMILY: u16 = 20;
/// Every socket of the kinds and states asked for, a kind after a kind.
pub fn sockets(net: &mut Net, wanted: &Wanted) -> Result<Vec<Socket>> {
    let mut list = vec![];
    if wanted.kinds & Kind::Netlink as u16 != 0 {
        list.extend(netlink(net)?)
    }
    if wanted.kinds & PACKET != 0 {
        let found = if net.answers(Netlink::SockDiag) {
            packets(net).ok()
        } else {
            None
        };
        list.extend(match found {
            Some(l) => l,
            None => packet(net)?,
        })
    }
    if wanted.kinds & UNIX != 0 {
        let found = if net.answers(Netlink::SockDiag) {
            unix(net, wanted).ok()
        } else {
            None
        };
        list.extend(match found {
            Some(l) => l,
            None => unix_table(net)?,
        })
    }
    let families = [(4, 2, ""), (6, 10, "6")];
    let families = families.map(|f| Some(f).filter(|f| wanted.version.is_none_or(|v| v == f.0)));
    for (kind, table) in [(Kind::Raw, "raw"), (Kind::Udp, "udp"), (Kind::Tcp, "tcp")] {
        for (version, family, suffix) in families.into_iter().flatten() {
            if !wanted.has(kind) {
                continue;
            }
            let found = if net.answers(Netlink::SockDiag) {
                match inet(net, wanted, kind, family) {
                    Err(e) if wanted.whole => return Err(e),
                    found => found.ok().flatten(),
                }
            } else {
                None
            };
            list.extend(match found {
                Some(l) => l,
                None => inet_table(net, kind, &format!("{table}{suffix}"), version == 6)?,
            })
        }
    }
    if net.answers(Netlink::SockDiag) {
        for kind in [Kind::Dccp, Kind::Sctp] {
            list.extend(others(net, wanted, kind)?)
        }
        if wanted.kinds & VSOCK != 0 {
            list.extend(vsock(net, wanted)?)
        }
        list.extend(others(net, wanted, Kind::Mptcp)?)
    }
    // The kernel chose associations by the states of their sockets, and lists
    // raw sockets in every state. A socket that is only bound is among the
    // closed ones once it is listed.
    let state = |s: &Socket| {
        s.association.is_some()
            || s.kind == Kind::Raw && s.cookie.is_some()
            || s.kind as u16 & CONNECTED != 0 && s.state == 7 && wanted.states & BOUND != 0
            || s.state == 3 && wanted.states & NEW_RECEIVED != 0
            || wanted.states & (1 << s.state) != 0
    };
    list.retain(|s| wanted.has(s.kind) && state(s));
    Ok(list)
}
/// The sockets of a protocol that only sock_diag(7) tells of.
fn others(net: &mut Net, wanted: &Wanted, kind: Kind) -> Result<Vec<Socket>> {
    let mut list = vec![];
    if wanted.has(kind) {
        for (version, family) in [(4, 2), (6, 10)] {
            if wanted.version.is_none_or(|v| v == version) {
                list.extend(inet(net, wanted, kind, family)?.unwrap_or_default())
            }
        }
    }
    Ok(list)
}

/// Whether an error says that the kernel has no sockets of a kind: ENOENT, or for
/// MPTCP, whose number is an attribute of the request, EOPNOTSUPP from a kernel that
/// takes no attributes.
fn without(kind: Kind, errno: i32) -> bool {
    errno == 2 || errno == 95 && kind == Kind::Mptcp
}
/// The sockets of one protocol and IP version, or None when this kernel has no
/// sock_diag(7) for it: inet_diag_req_v2.
fn inet(net: &mut Net, wanted: &Wanted, kind: Kind, family: u8) -> Result<Option<Vec<Socket>>> {
    let request = |automatic: bool| {
        // The protocol's own field holds a byte. An attribute has the rest.
        let protocol = kind.protocol();
        let short = u8::try_from(protocol).unwrap_or(6);
        let mut header = vec![family, short, wanted.more, 0];
        header.extend(u32::from(wanted.states).to_ne_bytes());
        header.extend([0; 48]);
        let mut request = Request::new(BY_FAMILY, DUMP, &header);
        if automatic {
            // One operation of a filter: is the port the kernel's own choice?
            // Then go on by four bytes, to the end, or else beyond it.
            request.attr(1, &[6, 4, 8, 0]);
        }
        if u16::from(short) != protocol {
            request.u32(3, protocol.into());
        }
        request
    };
    let answer = net.ask(Netlink::SockDiag, request(false))?;
    if answer.error.as_ref().is_some_and(|e| without(kind, e.errno)) {
        return Ok(None);
    }
    let mut list = vec![];
    for m in answer.check()? {
        list.push(inet_message(kind, &m.body)?)
    }
    if wanted.automatic {
        let range = ports(net);
        let answer = net.ask(Netlink::SockDiag, request(true))?;
        let mut chosen = std::collections::HashSet::new();
        for m in listed(answer)? {
            // The one that accepts a connection has the port of its listener,
            // which the kernel does not say was asked for.
            let s = inet_message(kind, &m.body)?;
            if matches!(s.local, End::Inet(_, p) if range.contains(&p)) {
                chosen.insert(s.cookie);
            }
        }
        for s in &mut list {
            s.automatic = Some(chosen.contains(&s.cookie))
        }
    }
    Ok(Some(list))
}
/// The ports that the kernel chooses from: ip_local_port_range of ip(7).
fn ports(net: &Net) -> std::ops::RangeInclusive<u16> {
    let data = bu_netcfg::optional(net.root.join("proc/sys/net/ipv4/ip_local_port_range"));
    let data = data.unwrap_or_default();
    let mut ends = fields(&data).map(|n| num(n).ok());
    let mut next = || ends.next().flatten();
    next().unwrap_or(32768)..=next().unwrap_or(60999)
}
/// The bytes of an inet_diag_msg before its attributes.
const RECORD: usize = 72;
/// An inet_diag_msg of sock_diag(7).
fn inet_message(kind: Kind, b: &[u8]) -> Result<Socket> {
    const ENDS: (u16, u16) = (12, 13);
    if b.len() < RECORD {
        return Err(invalid());
    }
    let port = |i: usize| u16::from_be_bytes([b[i], b[i + 1]]);
    let ip = |i: usize| -> IpAddr {
        match b[0] {
            2 => IpAddr::from([b[i], b[i + 1], b[i + 2], b[i + 3]]),
            _ => {
                let mut a = [0u8; 16];
                a.copy_from_slice(&b[i..i + 16]);
                a.into()
            }
        }
    };
    let n = |i: usize| word(b, i).ok_or_else(invalid);
    let a = Attrs::parse(&b[RECORD..])?;
    let own = |kind: u16| a.get(kind).map(Into::into);
    let sctp = kind == Kind::Sctp;
    let association = Some(b[1]).filter(|_| sctp && a.get(ENDS.1).is_some());
    let state = if association.is_some() {
        1
    } else {
        b[1].min(15)
    };
    Ok(Socket {
        received: n(56)?,
        sent: n(60)?,
        timer: (b[2], n(52)?, b[3].into()),
        user: n(64)?,
        inode: n(68)?,
        cookie: Some(u64::from(n(44)?) | u64::from(n(48)?) << 32),
        interface: n(40)?,
        shutdown: a.u8(8),
        memory: own(7),
        info: own(2),
        control: a.text(4).map(Into::into),
        tos: a.u8(5),
        class: a.u8(6),
        class_id: a.u32(17),
        mark: a.u32(15).unwrap_or(0),
        only6: a.u8(11),
        cgroup: a
            .get(21)
            .and_then(|v| Some(u64::from_ne_bytes(v.try_into().ok()?))),
        options: own(22),
        association,
        ends: own(ENDS.0)
            .filter(|_| sctp)
            .map(|l| (l, own(ENDS.1).unwrap_or_default())),
        ..Socket::new(
            kind,
            state,
            End::Inet(ip(8), port(4)),
            End::Inet(ip(24), port(6)),
        )
    })
}
/// The whole messages of the TCP sockets that `admits` passes, as they come
/// from the kernel, each version's with its end.
pub fn dump(net: &mut Net, wanted: &Wanted, admits: &dyn Fn(&Socket) -> bool) -> Result<Vec<u8>> {
    const DONE: u16 = 3;
    const MULTIPLE: u16 = 2;
    let mut out = vec![];
    let mut add = |kind: u16, body: &[u8]| {
        let length = 16 + body.len();
        out.extend((length as u32).to_ne_bytes());
        out.extend(kind.to_ne_bytes());
        out.extend(MULTIPLE.to_ne_bytes());
        out.extend(1u32.to_ne_bytes());
        out.extend(0u32.to_ne_bytes());
        out.extend(body);
        out.resize(out.len().next_multiple_of(4), 0)
    };
    for (version, family) in [(4, 2), (6, 10)] {
        if wanted.version.is_some_and(|v| v != version) {
            continue;
        }
        let mut header = vec![family, 6, wanted.more, 0];
        header.extend(u32::from(wanted.states).to_ne_bytes());
        header.extend([0; 48]);
        let answer = net.ask(Netlink::SockDiag, Request::new(BY_FAMILY, DUMP, &header))?;
        for m in answer.check()? {
            if admits(&inet_message(Kind::Tcp, &m.body)?) {
                add(m.kind, &m.body)
            }
        }
        add(DONE, &[0; 4])
    }
    Ok(out)
}
/// Close a socket: SOCK_DESTROY. Whether the kernel did, or the reason that
/// it did not. A kernel that cannot close sockets of a kind says no more
/// than that, and a socket may be gone by now.
pub fn close(net: &mut Net, s: &Socket) -> Result<bool> {
    const GONE: i32 = 2;
    const UNSUPPORTED: i32 = 95;
    let (End::Inet(local, port), End::Inet(peer, other)) = (&s.local, &s.peer) else {
        return Ok(false);
    };
    let Some(cookie) = s.cookie else {
        return Ok(false);
    };
    let bytes = |ip: &IpAddr| match ip {
        IpAddr::V4(a) => {
            let mut all = [0; 16];
            all[..4].copy_from_slice(&a.octets());
            all
        }
        IpAddr::V6(a) => a.octets(),
    };
    let protocol = s.kind.protocol();
    let short = u8::try_from(protocol).unwrap_or(6);
    // A raw socket's port is its protocol, and has a field of its own.
    let raw = if s.kind == Kind::Raw { *port as u8 } else { 0 };
    let family = if local.is_ipv4() { 2 } else { 10 };
    let mut header = vec![family, short, 0, raw, 0, 0, 0, 0];
    header.extend(port.to_be_bytes());
    header.extend(other.to_be_bytes());
    header.extend(bytes(local));
    header.extend(bytes(peer));
    header.extend(s.interface.to_ne_bytes());
    header.extend(cookie.to_ne_bytes());
    let mut request = Request::new(SOCK_DESTROY, 0, &header);
    if u16::from(short) != protocol {
        request.u32(3, protocol.into());
    }
    match net.ask(Netlink::SockDiag, request)?.error {
        None => Ok(true),
        Some(e) if [GONE, UNSUPPORTED].contains(&e.errno) => Ok(false),
        Some(e) => {
            let why = strerror(e.errno);
            Err(refuse(format!("SOCK_DESTROY answers: {why}\n"), 1))
        }
    }
}
/// Whether the kernel, asked to close the raw socket `s`, may close `other`: it
/// takes the first one with this protocol whose own addresses and interface,
/// where it has any, are those of `s`, and does not compare the cookies.
pub fn mistaken(s: &Socket, other: &Socket) -> bool {
    let fits = |own: &End, asked: &End| match (own, asked) {
        (End::Inet(a, _), End::Inet(b, _)) => {
            a.is_ipv4() == b.is_ipv4() && (a.is_unspecified() || a == b)
        }
        _ => false,
    };
    let protocol = |s: &Socket| match s.local {
        End::Inet(_, n) => n,
        _ => 0,
    };
    (s.kind, other.kind) == (Kind::Raw, Kind::Raw)
        && protocol(s) == protocol(other)
        && fits(&other.local, &s.local)
        && fits(&other.peer, &s.peer)
        && [0, s.interface].contains(&other.interface)
}
/// How many of its addresses and interface a socket has set.
pub fn settled(s: &Socket) -> usize {
    let set = |e: &End| matches!(e, End::Inet(ip, _) if !ip.is_unspecified());
    usize::from(set(&s.local)) + usize::from(set(&s.peer)) + usize::from(s.interface != 0)
}
/// The multicast groups that tell of the sockets of these kinds as they close.
pub fn groups(kinds: u16) -> Vec<u32> {
    let all = [(Kind::Tcp, [1, 3]), (Kind::Udp, [2, 4])];
    let chosen = all.iter().filter(|g| kinds & g.0 as u16 != 0);
    chosen.flat_map(|g| g.1).collect()
}
/// A socket that has just closed.
pub fn closed(b: &[u8]) -> Result<Option<Socket>> {
    const PROTOCOL: u16 = 10;
    let attrs = Attrs::parse(b.get(RECORD..).ok_or_else(invalid)?)?;
    let kind = match attrs.u8(PROTOCOL) {
        Some(6) => Kind::Tcp,
        Some(17) => Kind::Udp,
        _ => return Ok(None),
    };
    let s = inet_message(kind, b)?;
    Ok(Some(Socket { gone: true, ..s }))
}
/// vsock_diag_req of sock_diag(7).
fn vsock(net: &mut Net, wanted: &Wanted) -> Result<Vec<Socket>> {
    let mut header = vec![40, 0, 0, 0];
    header.extend(u32::from(wanted.states).to_ne_bytes());
    header.extend([0; 16]);
    let answer = net.ask(Netlink::SockDiag, Request::new(BY_FAMILY, DUMP, &header))?;
    let mut list = vec![];
    for m in listed(answer)? {
        let b = &m.body;
        let n = |i: usize| word(b, i).ok_or_else(invalid);
        let cookie = u64::from(n(24)?) | u64::from(n(28)?) << 32;
        let kind = match b[1] {
            1 => Kind::VsockStream,
            2 => Kind::VsockDatagram,
            _ => continue,
        };
        let (local, peer) = (End::Vsock(n(4)?, n(8)?), End::Vsock(n(12)?, n(16)?));
        list.push(Socket {
            inode: n(20)?,
            cookie: Some(cookie),
            shutdown: Some(b[3]),
            ..Socket::new(kind, b[2].min(15), local, peer)
        })
    }
    Ok(list)
}
/// packet_diag_req of sock_diag(7).
fn packets(net: &mut Net) -> Result<Vec<Socket>> {
    const EVERYTHING: u32 = 0x3d;
    let mut header = vec![17, 0, 0, 0, 0, 0, 0, 0];
    header.extend(EVERYTHING.to_ne_bytes());
    header.extend([0; 8]);
    let answer = net.ask(Netlink::SockDiag, Request::new(BY_FAMILY, DUMP, &header))?;
    let mut list = vec![];
    for m in answer.check()? {
        let b = &m.body;
        let n = |i: usize| word(b, i).ok_or_else(invalid);
        let cookie = u64::from(n(8)?) | u64::from(n(12)?) << 32;
        let a = Attrs::parse(&b[16..])?;
        let own = |kind: u16| a.get(kind).map(Into::into);
        let info = a.get(0).ok_or_else(invalid)?;
        let i = |at: usize| word(info, at).ok_or_else(invalid);
        let kind = if b[1] == 3 {
            Kind::PacketRaw
        } else {
            Kind::PacketDatagram
        };
        let protocol = u16::from_ne_bytes([b[2], b[3]]);
        let memory: Option<Vec<u8>> = own(6);
        list.push(Socket {
            received: memory.as_ref().and_then(|m| word(m, 0)).unwrap_or(0),
            memory,
            inode: n(4)?,
            cookie: Some(cookie),
            user: a.u32(5).unwrap_or(0),
            packet: Some(Packet {
                version: i(4)?,
                threshold: i(12)?,
                flags: i(20)?,
                receive: own(2),
                transmit: own(3),
                fanout: a.u32(4),
                filter: own(7),
            }),
            ..Socket::new(kind, 7, End::Packet(protocol.into(), i(0)?), End::None)
        })
    }
    Ok(list)
}
/// unix_diag_req of sock_diag(7).
fn unix(net: &mut Net, wanted: &Wanted) -> Result<Vec<Socket>> {
    const EVERYTHING: u32 = 0x7f;
    let mut header = vec![1, 0, 0, 0];
    for n in [u32::from(wanted.states), 0, EVERYTHING, u32::MAX, u32::MAX] {
        header.extend(n.to_ne_bytes())
    }
    let answer = net.ask(Netlink::SockDiag, Request::new(BY_FAMILY, DUMP, &header))?;
    let mut list = vec![];
    for m in answer.check()? {
        let b = &m.body;
        if b.len() < 16 {
            return Err(invalid());
        }
        let Some(kind) = Kind::unix(b[1].into()) else {
            continue;
        };
        let inode = word(b, 4).ok_or_else(invalid)?;
        let a = Attrs::parse(&b[16..])?;
        let pair = |kind: u16| a.get(kind).and_then(|v| Some((word(v, 0)?, word(v, 4)?)));
        let (received, sent) = pair(4).unwrap_or((0, 0));
        let mut name = a.get(0).unwrap_or_default().to_vec();
        if name.first() != Some(&0) && name.last() == Some(&0) {
            name.pop();
        }
        let peer = End::Unix(vec![], a.u32(2).unwrap_or(0));
        list.push(Socket {
            automatic: Some(automatic(&name)),
            received,
            sent,
            inode,
            shutdown: a.u8(6),
            memory: a.get(5).map(Into::into),
            file: pair(1),
            waiting: a
                .get(3)
                .map(|v| (0..v.len() / 4).filter_map(|i| word(v, 4 * i)).collect()),
            ..Socket::new(kind, b[2].min(15), End::Unix(name, inode), peer)
        })
    }
    Ok(list)
}

/// Whether nobody chose the name of a Unix socket: it has none, or one from
/// autobind of unix(7).
fn automatic(name: &[u8]) -> bool {
    let digit = |b: &u8| matches!(b, b'0'..=b'9' | b'a'..=b'f');
    name.is_empty() || name.len() == 6 && name[0] == 0 && name[1..].iter().all(digit)
}

/// A table under /proc/net, or the running system's own on macOS and FreeBSD.
/// One that is missing has no sockets.
fn table(net: &Net, name: &str) -> Result<Vec<u8>> {
    const LIMIT: u64 = 64 << 20;
    let proc = bu_proc::Proc::new(&net.root);
    if proc.native() {
        return match proc.read(format!("net/{name}")) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(vec![]),
            answer => answer,
        };
    }
    let mut data = vec![];
    match std::fs::File::open(net.root.join("proc/net").join(name)) {
        Ok(f) => f.take(LIMIT + 1).read_to_end(&mut data)?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => 0,
        // The kernel may keep a table from an ordinary user.
        Err(e)
            if e.kind() == std::io::ErrorKind::PermissionDenied
                && !name.starts_with(['t', 'u']) =>
        {
            0
        }
        Err(e) => return Err(e),
    };
    if data.len() as u64 > LIMIT {
        return Err(std::io::Error::other("socket table exceeds 64 MiB"));
    }
    Ok(data)
}
fn rows(data: &[u8]) -> impl Iterator<Item = &[u8]> {
    bu_netcfg::lines(data).skip(1)
}
fn end(text: &[u8]) -> Result<End> {
    let i = text.iter().position(|&b| b == b':');
    let i = i.filter(|i| [8, 32].contains(i)).ok_or_else(invalid)?;
    let port = u16::try_from(hex(&text[i + 1..])?).map_err(|_| invalid())?;
    let mut bytes = vec![];
    for word in text[..i].chunks(8) {
        bytes.extend(hex(word)?.to_ne_bytes())
    }
    let ip = if let Ok(a) = <[u8; 4]>::try_from(&bytes[..]) {
        a.into()
    } else {
        <[u8; 16]>::try_from(&bytes[..])
            .map_err(|_| invalid())?
            .into()
    };
    Ok(End::Inet(ip, port))
}
/// tcp, udp, or raw, whose rows share their first ten fields.
fn inet_table(net: &Net, kind: Kind, name: &str, optional: bool) -> Result<Vec<Socket>> {
    let data = table(net, name)?;
    if data.is_empty()
        && !optional
        && !net.root.join("proc/net").join(name).exists()
        && kind != Kind::Raw
    {
        return Err(std::io::ErrorKind::NotFound.into());
    }
    let mut list = vec![];
    for row in rows(&data) {
        let f: Vec<_> = fields(row).collect();
        if f.len() < 10 {
            return Err(invalid());
        }
        let pair = |s: &[u8]| -> Result<(u32, u32)> {
            let i = s.iter().position(|&b| b == b':').ok_or_else(invalid)?;
            Ok((hex(&s[..i])?, hex(&s[i + 1..])?))
        };
        let (sent, received) = pair(f[4])?;
        // Hundredths of a second are left on the timer.
        let (timer, left) = pair(f[5])?;
        let state = hex(f[3])? as u8;
        list.push(Socket {
            received,
            sent,
            timer: (timer as u8, left.saturating_mul(10), hex(f[6])?),
            user: num(f[7])?,
            inode: num(f[9])?,
            ..Socket::new(kind, state.min(15), end(f[1])?, end(f[2])?)
        })
    }
    Ok(list)
}
/// How many sockets a table holds, in one state or outside TIME-WAIT.
pub fn count(net: &Net, kind: Kind, name: &str, state: Option<u8>) -> Result<u32> {
    let list = inet_table(net, kind, name, true)?;
    Ok(list
        .iter()
        .filter(|s| state.map_or(s.state != 6, |n| s.state == n))
        .count() as u32)
}
fn unix_table(net: &Net) -> Result<Vec<Socket>> {
    const LISTENING: u32 = 0x10000;
    let data = table(net, "unix")?;
    let mut list = vec![];
    let mut unread = 0;
    // This is read where sock_diag(7) cannot tell the names.
    for row in local_rows(&data, &HashMap::new()) {
        let Ok(row) = row else {
            unread += 1;
            continue;
        };
        let Some(kind) = Kind::unix(row.kind) else {
            continue;
        };
        let state = match row.state {
            3 => 1,
            2 => 2,
            _ if row.bits & LISTENING != 0 => 10,
            _ => 7,
        };
        // A socket that no process has accepted has no inode yet.
        let inode = u32::try_from(row.inode).unwrap_or(0);
        if inode == 0 {
            continue;
        }
        let mut name = row.path.to_vec();
        if name.first() == Some(&b'@') {
            name[0] = 0
        }
        let automatic = Some(automatic(&name));
        let ends = (End::Unix(name, inode), End::Unix(vec![], 0));
        list.push(Socket {
            inode,
            automatic,
            ..Socket::new(kind, state, ends.0, ends.1)
        })
    }
    if unread > 0 {
        bu_sys::eprintln!(
            "ss: passed over {unread} lines of the table of Unix sockets that are no sockets"
        )
    }
    Ok(list)
}
fn packet(net: &Net) -> Result<Vec<Socket>> {
    let data = table(net, "packet")?;
    let mut list = vec![];
    for row in rows(&data) {
        let f: Vec<_> = fields(row).collect();
        if f.len() < 9 {
            return Err(invalid());
        }
        let kind = if f[2] == b"3" {
            Kind::PacketRaw
        } else {
            Kind::PacketDatagram
        };
        let local = End::Packet(hex(f[3])?, num(f[4])?);
        list.push(Socket {
            received: num(f[6])?,
            user: num(f[7])?,
            inode: num(f[8])?,
            ..Socket::new(kind, 7, local, End::None)
        })
    }
    Ok(list)
}
fn netlink(net: &Net) -> Result<Vec<Socket>> {
    let data = table(net, "netlink")?;
    let mut list = vec![];
    for row in rows(&data) {
        let f: Vec<_> = fields(row).collect();
        if f.len() < 6 {
            return Err(invalid());
        }
        let local = End::Netlink(num(f[1])?, num(f[2])?);
        list.push(Socket {
            received: num(f[4])?,
            sent: num(f[5])?,
            inode: f.get(9).map_or(Ok(0), |i| num(i))?,
            ..Socket::new(Kind::Netlink, 7, local, End::None)
        })
    }
    Ok(list)
}

/// The names and indexes of the interfaces.
pub fn interfaces(net: &mut Net) -> Result<Vec<(u32, Vec<u8>)>> {
    const GET_LINK: u16 = 18;
    let mut list = vec![];
    if net.netlink() {
        for m in net
            .ask(Netlink::Route, Request::new(GET_LINK, DUMP, &[0; 16]))?
            .check()?
        {
            let index = word(&m.body, 4).ok_or_else(invalid)?;
            let attrs = Attrs::parse(m.body.get(16..).ok_or_else(invalid)?)?;
            list.push((index, attrs.text(3).unwrap_or_default().into()))
        }
    } else {
        for d in bu_netcfg::sorted_devices(&net.table("dev")?)? {
            // One that went away, or that the kernel says little about.
            if let Ok(link) = net.link(d.dev) {
                list.push((link.index, d.dev.into()))
            }
        }
    }
    Ok(list)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_addresses_are_words_in_host_order() {
        let Ok(End::Inet(ip, port)) = end(b"0100007F:0016") else {
            panic!()
        };
        assert_eq!((ip, port), ([127, 0, 0, 1].into(), 22));
        let Ok(End::Inet(ip, _)) = end(b"00000000000000000000000001000000:01BB") else {
            panic!()
        };
        assert_eq!(ip, std::net::Ipv6Addr::LOCALHOST);
        assert!(end(b"0100007F").is_err() && end(b"01:1").is_err());
    }

    #[test]
    fn only_a_request_for_mptcp_is_one_that_a_kernel_may_not_take() {
        assert!(without(Kind::Mptcp, 2) && without(Kind::Tcp, 2));
        assert!(without(Kind::Mptcp, 95) && !without(Kind::Tcp, 95));
    }

    #[test]
    fn a_raw_socket_has_the_name_of_its_protocol() {
        let end = |port| End::Inet(std::net::Ipv6Addr::UNSPECIFIED.into(), port);
        let named = |protocol, cookie| {
            let socket = Socket {
                cookie,
                ..Socket::new(Kind::Raw, 7, end(protocol), end(0))
            };
            socket.name()
        };
        assert_eq!([58, 1].map(|p| named(p, Some(1))), ["icmp6", "???"]);
        assert_eq!(named(58, None), "raw");
    }
    #[test]
    fn a_raw_socket_may_be_closed_in_place_of_a_narrower_one() {
        let raw = |local: [u8; 4], peer: [u8; 4], interface: u32| Socket {
            interface,
            ..Socket::new(
                Kind::Raw,
                7,
                End::Inet(local.into(), 253),
                End::Inet(peer.into(), 0),
            )
        };
        let (any, home, far) = ([0; 4], [127, 0, 0, 1], [127, 0, 0, 2]);
        let bound = raw(home, any, 0);
        for (other, may) in [
            (raw(home, any, 0), true),
            (raw(any, any, 0), true),
            (raw(home, far, 0), false),
            (raw(far, any, 0), false),
            (raw(any, any, 1), false),
        ] {
            assert_eq!(mistaken(&bound, &other), may);
        }
        assert!(mistaken(&raw(home, far, 1), &raw(any, any, 1)));
        assert!(!mistaken(&raw(any, any, 0), &bound));
    }
}
