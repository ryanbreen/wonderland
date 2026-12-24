//! -E and +E: who holds the other ends of a pipe, a socket, a terminal, or the like.
use crate::output::{printable, Item};
use bu_holds::{
    net::{Endpoint, Protocol, Socket},
    File, Id,
};
use bu_netcfg::kernel::{word, Attrs, Request, DUMP};
use bu_sys::netcfg::Netlink;
use std::collections::{HashMap, HashSet};

/// An end that a descriptor holds. Each names the end that belongs to it.
#[derive(Clone, PartialEq, Eq, Hash)]
pub enum End {
    /// A pipe without a name, which all of its ends share.
    Pipe(u64),
    /// A named pipe or a message queue.
    Object(Id),
    Event(u64),
    Unix(u64),
    Inet(bool, Endpoint, Endpoint),
    /// The controlling side of a pseudoterminal, and the terminal. The number counts within
    /// a devpts(5) file system, whose device comes with it.
    Master(Option<(u64, u64)>, u64),
    Terminal(Option<(u64, u64)>, u64),
}
impl End {
    pub fn of(file: &File, socket: Option<&Socket>, native: bool) -> Option<Self> {
        if !file.fd.starts_with(|c: char| c.is_ascii_digit()) {
            return None;
        }
        match socket {
            Some(Socket::Inet(s)) => {
                // An IPv6 socket shows an IPv4 peer as ::ffff:a.b.c.d.
                let plain = |(address, port): Endpoint| (address.to_canonical(), port);
                let (local, peer) = (plain(s.local), plain(s.peer?));
                return Some(Self::Inet(s.protocol == Protocol::Tcp, local, peer));
            }
            Some(Socket::Unix { .. }) => return Some(Self::Unix(file.inode?)),
            _ => (),
        }
        let path = file.path.as_os_str().as_encoded_bytes();
        let number = |key: &str| {
            let info = String::from_utf8_lossy(&file.info);
            let mut lines = info.lines();
            lines.find_map(|line| line.strip_prefix(key)?.trim().parse().ok())
        };
        match file.kind {
            // macOS gives each end of a pipe a number of its own.
            _ if path.starts_with(b"pipe:[") => {
                let paired = !(native && cfg!(target_os = "macos"));
                file.inode.filter(|_| paired).map(Self::Pipe)
            }
            "FIFO" | "PSXMQ" => file.id.map(Self::Object),
            "a_inode" => number("eventfd-id:").map(Self::Event),
            // Linux: /dev/ptmx is 5,2, and terminals start at major number 136.
            "CHR" if !native => match file.rdev? {
                (5, 2) => number("tty-index:").map(|n| Self::Master(file.system, n)),
                (major @ 136..=143, minor) => {
                    Some(Self::Terminal(file.system, (major - 136) * 256 + minor))
                }
                _ => None,
            },
            _ => None,
        }
    }
    /// The end across from this one.
    fn other(&self, peers: &HashMap<u64, u64>) -> Option<Self> {
        Some(match self {
            Self::Pipe(_) | Self::Object(_) | Self::Event(_) => self.clone(),
            Self::Unix(inode) => Self::Unix(*peers.get(inode)?),
            Self::Inet(tcp, local, peer) => Self::Inet(*tcp, *peer, *local),
            Self::Master(system, n) => Self::Terminal(*system, *n),
            Self::Terminal(system, n) => Self::Master(*system, *n),
        })
    }
}
struct Holder {
    pid: u32,
    command: Vec<u8>,
    fd: String,
}
/// Every end that a process holds.
#[derive(Default)]
pub struct Ends {
    holders: HashMap<End, Vec<Holder>>,
    /// The inode of each connected UNIX domain socket's peer.
    peers: HashMap<u64, u64>,
}
impl Ends {
    /// The kernel itself knows the peers, so a tree of files in place of proc(5) has none.
    pub fn new(live: bool) -> Self {
        Self {
            holders: HashMap::new(),
            peers: live.then(peers).and_then(Result::ok).unwrap_or_default(),
        }
    }
    pub fn add(&mut self, end: End, pid: u32, command: &[u8], file: &File) {
        self.holders.entry(end).or_default().push(Holder {
            pid,
            command: command.to_vec(),
            fd: file.fd.clone(),
        });
    }
    /// The ends across from those of the items to show.
    pub fn wanted<'a>(&self, items: impl Iterator<Item = &'a Item>) -> HashSet<End> {
        let ends = items.filter(|item| !item.extra);
        ends.filter_map(|item| item.end.as_ref()?.other(&self.peers))
            .collect()
    }
    /// What the name of a file gains: PID, command, and descriptor of each holder.
    pub fn text(&self, pid: u32, item: &Item, width: usize) -> Vec<u8> {
        let mut text = Vec::new();
        let Some(other) = item.end.as_ref().and_then(|end| end.other(&self.peers)) else {
            return text;
        };
        let holders = self.holders.get(&other).map_or(&[][..], Vec::as_slice);
        let mut holders: Vec<&Holder> = holders
            .iter()
            .filter(|h| h.pid != pid || h.fd != item.file.fd)
            .collect();
        match &other {
            End::Unix(inode) => text.extend(format!(" ->INO={inode}").bytes()),
            End::Terminal(_, n) if !holders.is_empty() => {
                text.extend(format!(" ->/dev/pts/{n}").bytes())
            }
            _ => (),
        }
        // The last holder of a socket comes first.
        if matches!(other, End::Unix(_) | End::Inet(..)) {
            holders.reverse();
        }
        for holder in holders {
            let command = match width {
                0 => &holder.command[..],
                _ => &holder.command[..width.min(holder.command.len())],
            };
            text.extend(format!(" {},", holder.pid).bytes());
            text.extend(printable(command, false));
            text.extend(format!(",{}", holder.fd).bytes());
        }
        text
    }
}
/// unix_diag_req of sock_diag(7), which Linux alone answers.
fn peers() -> bu_netcfg::Result<HashMap<u64, u64>> {
    const BY_FAMILY: u16 = 20;
    const AF_UNIX: u8 = 1;
    const SHOW_PEER: u32 = 4;
    const PEER: u16 = 2;
    let mut header = vec![AF_UNIX, 0, 0, 0];
    // Every state and inode, without a cookie to compare.
    for n in [u32::MAX, 0, SHOW_PEER, u32::MAX, u32::MAX] {
        header.extend(n.to_ne_bytes());
    }
    let request = Request::new(BY_FAMILY, DUMP, &header);
    let answer = bu_netcfg::Net::open()?.ask(Netlink::SockDiag, request)?;
    let mut peers = HashMap::new();
    for message in answer.check()? {
        let body = &message.body;
        let peer = match body.get(16..) {
            Some(attributes) => Attrs::parse(attributes)?.u32(PEER),
            None => None,
        };
        if let (Some(inode), Some(peer)) = (word(body, 4), peer.filter(|&n| n != 0)) {
            peers.insert(inode.into(), peer.into());
        }
    }
    Ok(peers)
}
