//! What the kernel knows of the sockets of a network namespace: the tables of
//! proc_pid_net(5), and from sock_diag(7) what they leave out.
use crate::kernel;
use bu_netcfg::kernel::{word, Attrs, Request, DUMP};
use bu_proc::Proc;
use bu_sys::netcfg::Netlink;
use std::{
    collections::HashMap,
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
};

pub enum Detail {
    /// `protocol` is that of a raw socket. The local port of an ICMP echo
    /// socket is its identifier.
    Internet {
        kind: Internet,
        local: (IpAddr, u16),
        remote: (IpAddr, u16),
    },
    Unix {
        path: Vec<u8>,
        /// The socket at the other end, by its inode.
        peer: Option<u64>,
    },
    Netlink {
        protocol: u64,
        port: u64,
        groups: u64,
    },
    Packet {
        protocol: u64,
        interface: Option<Vec<u8>>,
    },
    /// Contexts and ports. All ones stand for any.
    Vsock {
        local: (u32, u32),
        remote: (u32, u32),
    },
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Internet {
    Tcp,
    Udp,
    UdpLite,
    Raw,
    Ping,
}

pub struct Socket {
    /// The network namespace by its inode, or 0 where there are none.
    pub namespace: u64,
    pub state: Option<&'static str>,
    pub kind: Option<&'static str>,
    /// The directions that are shut, as bits: 1 receives, and 2 sends.
    pub shutdown: Option<u8>,
    pub detail: Detail,
}

#[derive(Default)]
pub struct Sockets {
    pub found: HashMap<u64, Socket>,
}

fn decimal(text: &[u8]) -> Option<u64> {
    std::str::from_utf8(text).ok()?.parse().ok()
}
fn hexadecimal(text: &[u8]) -> Option<u64> {
    u64::from_str_radix(std::str::from_utf8(text).ok()?, 16).ok()
}

/// An address of proc_pid_net(5): 32-bit words in the order of the host, and
/// a port.
fn endpoint(text: &[u8]) -> Option<(IpAddr, u16)> {
    let at = text.iter().position(|&b| b == b':')?;
    let port = hexadecimal(&text[at + 1..])?.try_into().ok()?;
    let words = text[..at].chunks(8).map(|word| Some((hexadecimal(word)? as u32).to_ne_bytes()));
    let bytes = words.collect::<Option<Vec<_>>>()?.concat();
    let address = match bytes.len() {
        4 => Ipv4Addr::from(<[u8; 4]>::try_from(bytes).ok()?).into(),
        _ => Ipv6Addr::from(<[u8; 16]>::try_from(bytes).ok()?).into(),
    };
    Some((address, port))
}

/// The first `N` words of a line, and what follows them.
fn words<const N: usize>(line: &[u8]) -> Option<([&[u8]; N], &[u8])> {
    let mut rest = line;
    let mut found = [&[][..]; N];
    for word in &mut found {
        rest = rest.trim_ascii_start();
        let end = rest.iter().position(u8::is_ascii_whitespace).unwrap_or(rest.len());
        if end == 0 {
            return None;
        }
        (*word, rest) = rest.split_at(end);
    }
    Some((found, rest))
}

pub fn internet(kind: Internet, namespace: u64, line: &[u8]) -> Option<(u64, Socket)> {
    let ([_, local, remote, state, _, _, _, _, _, inode], _) = words(line)?;
    let state = usize::try_from(hexadecimal(state)?).ok()?.checked_sub(1)?;
    let socket = Socket {
        namespace,
        state: kernel::TCP.get(state).copied(),
        kind: Some(match kind {
            Internet::Tcp => "stream",
            Internet::Raw => "raw",
            Internet::Udp | Internet::UdpLite | Internet::Ping => "dgram",
        }),
        shutdown: None,
        detail: Detail::Internet { kind, local: endpoint(local)?, remote: endpoint(remote)? },
    };
    Some((decimal(inode)?, socket))
}

pub fn unix(namespace: u64, line: &[u8]) -> Option<(u64, Socket)> {
    const LISTENS: u64 = 0x10000;
    let ([_, _, _, flags, kind, state, inode], path) = words(line)?;
    let state = match hexadecimal(state)? {
        _ if hexadecimal(flags)? & LISTENS != 0 => "listen",
        1 => "unconnected",
        2 => "connecting",
        3 => "connected",
        4 => "disconnecting",
        _ => "unknown",
    };
    // One blank sets the path apart, which can start with more of them.
    let path = path.strip_prefix(b" ").unwrap_or(path).to_vec();
    let socket = Socket {
        namespace,
        state: Some(state),
        kind: kernel::socket(hexadecimal(kind)?),
        shutdown: None,
        detail: Detail::Unix { path, peer: None },
    };
    Some((decimal(inode)?, socket))
}

fn netlink(namespace: u64, line: &[u8]) -> Option<(u64, Socket)> {
    let ([_, protocol, port, groups, _, _, _, _, _, inode], _) = words(line)?;
    let detail = Detail::Netlink { protocol: decimal(protocol)?, port: decimal(port)?, groups: hexadecimal(groups)? };
    Some((decimal(inode)?, Socket { namespace, state: None, kind: Some("raw"), shutdown: None, detail }))
}

/// The socket and the number of its interface.
fn packet(namespace: u64, line: &[u8]) -> Option<(u64, Socket, u32)> {
    let ([_, _, kind, protocol, interface, _, _, _, inode], _) = words(line)?;
    let detail = Detail::Packet { protocol: hexadecimal(protocol)?, interface: None };
    let kind = kernel::socket(decimal(kind)?);
    let socket = Socket { namespace, state: None, kind, shutdown: None, detail };
    Some((decimal(inode)?, socket, decimal(interface)?.try_into().ok()?))
}

/// vsock_diag_msg of sock_diag(7).
pub fn vsock(namespace: u64, message: &[u8]) -> Option<(u64, Socket)> {
    let n = |at| word(message, at);
    let &[_, kind, state, shutdown, ..] = message else { return None };
    let socket = Socket {
        namespace,
        state: kernel::TCP.get(usize::from(state).checked_sub(1)?).copied(),
        kind: kernel::socket(kind.into()),
        shutdown: Some(shutdown),
        detail: Detail::Vsock { local: (n(4)?, n(8)?), remote: (n(12)?, n(16)?) },
    };
    Some((n(20)?.into(), socket))
}

/// What only the kernel itself tells, and only inside the namespace.
#[derive(Default)]
struct Asked {
    /// The peer and what is shut, by the inode of a UNIX domain socket.
    unix: Vec<(u64, Option<u64>, Option<u8>)>,
    vsock: Vec<(u64, Socket)>,
    interfaces: HashMap<u32, Vec<u8>>,
}

fn ask(namespace: u64, interfaces: &[u32]) -> Asked {
    const BY_FAMILY: u16 = 20;
    let answer = |header: &[u8]| {
        let request = Request::new(BY_FAMILY, DUMP, header);
        let answer = bu_netcfg::Net::open().and_then(|mut net| net.ask(Netlink::SockDiag, request)?.check());
        answer.unwrap_or_default()
    };
    // unix_diag_req: every state and inode, with the peer. No cookie.
    let mut header = vec![1, 0, 0, 0];
    for n in [u32::MAX, 0, 4, u32::MAX, u32::MAX] {
        header.extend(n.to_ne_bytes());
    }
    let unix = answer(&header).into_iter().filter_map(|message| {
        const PEER: u16 = 2;
        const SHUTDOWN: u16 = 6;
        let known = Attrs::parse(message.body.get(16..)?).ok()?;
        let peer = known.u32(PEER).filter(|&n| n != 0).map(u64::from);
        Some((word(&message.body, 4)?.into(), peer, known.u8(SHUTDOWN)))
    });
    let unix = unix.collect();
    // vsock_diag_req: every state.
    let mut header = vec![40, 0, 0, 0];
    header.extend(u32::MAX.to_ne_bytes());
    header.extend([0; 16]);
    let vsock = answer(&header).iter().filter_map(|message| vsock(namespace, &message.body)).collect();
    let name = |&index: &u32| Some((index, bu_sys::icmp6::interface_name(index)?));
    Asked { unix, vsock, interfaces: interfaces.iter().filter_map(name).collect() }
}

impl Sockets {
    /// Add the sockets of the network namespace that a task is in, whose
    /// directory in proc(5) is `base`.
    /// `own` tells whether this program is in the same one.
    pub fn load(&mut self, proc: &Proc, base: &str, namespace: u64, own: bool) {
        let table = |name: &str| {
            let whose = if own { String::new() } else { format!("{base}/") };
            let data = proc.read(format!("{whose}net/{name}")).unwrap_or_default();
            data.split(|&b| b == b'\n').skip(1).map(<[u8]>::to_vec).collect::<Vec<_>>()
        };
        for (name, kind) in [
            ("tcp", Internet::Tcp),
            ("udp", Internet::Udp),
            ("udplite", Internet::UdpLite),
            ("raw", Internet::Raw),
            ("icmp", Internet::Ping),
        ] {
            let lines = [table(name), table(&format!("{name}6"))].concat();
            self.found.extend(lines.iter().filter_map(|line| internet(kind, namespace, line)));
        }
        self.found.extend(table("unix").iter().filter_map(|line| unix(namespace, line)));
        self.found.extend(table("netlink").iter().filter_map(|line| netlink(namespace, line)));
        let packets: Vec<_> = table("packet").iter().filter_map(|line| packet(namespace, line)).collect();
        let mut interfaces: Vec<u32> = packets.iter().map(|(_, _, index)| *index).filter(|&n| n != 0).collect();
        interfaces.sort_unstable();
        interfaces.dedup();
        let asked = if own {
            ask(namespace, &interfaces)
        } else {
            // A thread can enter the other namespace on its own.
            let link = proc.procfs().join(base).join("ns/net");
            let enter = move || {
                let file = std::fs::File::open(link)?;
                bu_sys::namespace::setns(std::os::fd::AsFd::as_fd(&file), bu_sys::namespace::NEWNET)?;
                Ok::<_, std::io::Error>(ask(namespace, &interfaces))
            };
            std::thread::spawn(enter).join().ok().and_then(Result::ok).unwrap_or_default()
        };
        for (inode, mut socket, index) in packets {
            if let Detail::Packet { interface, .. } = &mut socket.detail {
                *interface = asked.interfaces.get(&index).cloned();
            }
            self.found.insert(inode, socket);
        }
        for (inode, other, shut) in asked.unix {
            if let Some(socket) = self.found.get_mut(&inode) {
                socket.shutdown = shut;
                if let Detail::Unix { peer, .. } = &mut socket.detail {
                    *peer = other;
                }
            }
        }
        self.found.extend(asked.vsock);
    }
}

/// macOS and FreeBSD give the addresses with the descriptor.
impl From<bu_proc::Internet> for Socket {
    fn from(socket: bu_proc::Internet) -> Self {
        let plain = |end: std::net::SocketAddrV4| (IpAddr::V4(*end.ip()), end.port());
        let nobody = (IpAddr::V4(Ipv4Addr::UNSPECIFIED), 0);
        let kind = if socket.tcp { Internet::Tcp } else { Internet::Udp };
        Self {
            namespace: 0,
            state: usize::from(socket.state).checked_sub(1).and_then(|n| kernel::TCP.get(n)).copied(),
            kind: Some(if socket.tcp { "stream" } else { "dgram" }),
            shutdown: None,
            detail: Detail::Internet { kind, local: plain(socket.local), remote: socket.peer.map_or(nobody, plain) },
        }
    }
}
