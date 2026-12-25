//! proc_pid_net(5) and proc_pid_fd(5). The tables are system-wide.
//! A readable descriptor links a row to a process. The UID can be shared.
//! On macOS and FreeBSD the descriptors carry their own addresses.
use super::{number, split, File, Id};
use bu_netcfg::kernel::{word, Attrs, Request, DUMP};
use bu_proc::Proc;
use std::{
    collections::HashMap,
    ffi::OsStr,
    fs, io,
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    os::unix::ffi::OsStrExt,
    path::Path,
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Protocol {
    Tcp,
    Udp,
}
impl Protocol {
    pub fn name(self) -> &'static str {
        match self {
            Self::Tcp => "tcp",
            Self::Udp => "udp",
        }
    }
}

pub type Endpoint = (IpAddr, u16);
pub struct Inet {
    pub protocol: Protocol,
    pub local: Endpoint,
    pub peer: Option<Endpoint>,
    pub state: u8,
    /// Bytes waiting to be sent and to be read.
    pub queues: (u64, u64),
}
pub enum Socket {
    Inet(Inet),
    Unix {
        /// The kernel's name for the socket, as the table spells it.
        address: Vec<u8>,
        kind: u16,
        listening: bool,
        state: u8,
        path: Vec<u8>,
    },
    /// A raw socket, with its addresses and state as the table spells them.
    Raw {
        six: bool,
        name: Vec<u8>,
    },
    /// netlink(7), with the number of the family it talks to.
    Netlink(u16),
    /// packet(7), with its type and the protocol it receives.
    Packet {
        kind: u16,
        protocol: u16,
    },
}

impl From<bu_proc::Internet> for Socket {
    fn from(s: bu_proc::Internet) -> Self {
        let endpoint = |addr: std::net::SocketAddrV4| (IpAddr::V4(*addr.ip()), addr.port());
        Self::Inet(Inet {
            protocol: if s.tcp { Protocol::Tcp } else { Protocol::Udp },
            local: endpoint(s.local),
            peer: s.peer.map(endpoint),
            state: s.state,
            queues: (0, 0),
        })
    }
}

#[derive(Default)]
pub struct Sockets {
    rows: HashMap<u64, Socket>,
    /// The file that each UNIX domain socket is bound to, where the kernel tells.
    files: HashMap<u64, Id>,
}
/// unix_diag_req of sock_diag(7), which Linux alone answers: the device and the inode of the
/// file that each socket is bound to. The inode has only its low 32 bits.
fn bound_files() -> bu_netcfg::Result<HashMap<u64, Id>> {
    const BY_FAMILY: u16 = 20;
    const AF_UNIX: u8 = 1;
    const SHOW_FILE: u32 = 2;
    const FILE: u16 = 1;
    let mut header = vec![AF_UNIX, 0, 0, 0];
    // Every state and inode, without a cookie to compare.
    for n in [u32::MAX, 0, SHOW_FILE, u32::MAX, u32::MAX] {
        header.extend(n.to_ne_bytes());
    }
    let request = Request::new(BY_FAMILY, DUMP, &header);
    let answer = bu_netcfg::Net::open()?.ask(bu_sys::netcfg::Netlink::SockDiag, request)?;
    let mut files = HashMap::new();
    for message in answer.check()? {
        let body = &message.body;
        let Some(attributes) = body.get(16..) else {
            continue;
        };
        let attributes = Attrs::parse(attributes)?;
        let file = attributes.get(FILE).and_then(|file| {
            let device = word(file, 4)?;
            // The kernel's own form of a device number: 12 bits and 20 bits.
            let device = ((device >> 20).into(), (device & 0xf_ffff).into());
            let inode = word(file, 0)?.into();
            Some(Id { device, inode })
        });
        if let (Some(socket), Some(file)) = (word(body, 4), file) {
            files.insert(socket.into(), file);
        }
    }
    Ok(files)
}

// proc_pid_net(5), as tools/bcapture/socket-tables.txt records it,
// prints IPv4 octets as a little-endian word and ports in host order.
fn endpoint(field: &[u8]) -> Option<Endpoint> {
    let (addr, port) = split(field, b':')?;
    if !matches!(addr.len(), 8 | 32) || port.len() != 4 {
        return None;
    }
    let mut bytes = Vec::new();
    for word in addr.chunks(8) {
        bytes.extend(u32::try_from(number(word, 16)?).ok()?.to_le_bytes());
    }
    let addr = match <[u8; 16]>::try_from(bytes) {
        Ok(six) => IpAddr::V6(Ipv6Addr::from(six)),
        Err(four) => IpAddr::V4(Ipv4Addr::from(<[u8; 4]>::try_from(four).ok()?)),
    };
    Some((addr, number(port, 16)?.try_into().ok()?))
}
fn inet(line: &[u8], protocol: Protocol) -> Option<(u64, Socket)> {
    let mut fields = line
        .split(u8::is_ascii_whitespace)
        .filter(|s| !s.is_empty());
    fields.next()?; // sl
    let local = endpoint(fields.next()?)?;
    let remote = endpoint(fields.next()?)?;
    let state = number(fields.next()?, 16)?.try_into().ok()?;
    let (sent, received) = split(fields.next()?, b':')?;
    let queues = (number(sent, 16)?, number(received, 16)?);
    // Skip timer, retransmits, UID and timeout.
    let inode = number(fields.nth(4)?, 10)?;
    let peer = (!remote.0.is_unspecified() || remote.1 != 0).then_some(remote);
    Some((
        inode,
        Socket::Inet(Inet {
            protocol,
            local,
            peer,
            state,
            queues,
        }),
    ))
}
fn raw(line: &[u8]) -> Option<(u64, Socket)> {
    let fields: Vec<&[u8]> = line
        .split(u8::is_ascii_whitespace)
        .filter(|s| !s.is_empty())
        .collect();
    let [_, local, remote, state, _, _, _, _, _, inode, ..] = fields[..] else {
        return None;
    };
    let (addr, _) = split(local, b':')?;
    let name = [local, b"->", remote, b" st=", state].concat();
    let six = addr.len() == 32;
    Some((number(inode, 10)?, Socket::Raw { six, name }))
}
/// Columns `wanted` of a table whose last column is the inode.
fn columns<const N: usize>(line: &[u8], wanted: [(usize, u32); N]) -> Option<(u64, [u16; N])> {
    let fields: Vec<&[u8]> = line
        .split(u8::is_ascii_whitespace)
        .filter(|s| !s.is_empty())
        .collect();
    let mut values = [0; N];
    for (value, (index, radix)) in values.iter_mut().zip(wanted) {
        *value = number(fields.get(index)?, radix)?.try_into().ok()?;
    }
    Some((number(fields.last()?, 10)?, values))
}
fn unix(mut line: &[u8]) -> Option<(u64, Socket)> {
    // One separator follows Inode. Preserve the remaining name
    // bytes after it, including spaces and the abstract namespace marker.
    let mut field = || {
        line = line.trim_ascii_start();
        let end = line
            .iter()
            .position(u8::is_ascii_whitespace)
            .unwrap_or(line.len());
        let word = &line[..end];
        line = line.get(end + 1..).unwrap_or_default();
        word
    };
    let address = field().strip_suffix(b":").unwrap_or_default().to_vec();
    field(); // RefCount
    field(); // Protocol
    let flags = number(field(), 16)?;
    let kind = number(field(), 16)?.try_into().ok()?;
    let state = number(field(), 16)?.try_into().ok()?;
    let inode = number(field(), 10)?;
    let path = line.to_vec();
    // The listener capture in tools/bcapture/socket-tables.txt.
    Some((
        inode,
        Socket::Unix {
            address,
            kind,
            listening: flags & 0x10000 != 0,
            state,
            path,
        },
    ))
}
impl Sockets {
    pub fn load_inet(&mut self, p: &Proc, proto: Protocol) -> io::Result<()> {
        if p.native() {
            return Ok(());
        }
        let data = p.read(format!("net/{}", proto.name()))?;
        self.rows.extend(
            data.split(|&b| b == b'\n')
                .filter_map(|line| inet(line, proto)),
        );
        // Half-open and orphaned connections have no descriptor.
        self.rows.remove(&0);
        Ok(())
    }
    /// The IPv6 sockets of one protocol. A kernel without IPv6 has no table of them.
    pub fn load_inet6(&mut self, p: &Proc, proto: Protocol) {
        if !p.native() {
            self.load(p, &format!("{}6", proto.name()), |line| inet(line, proto));
        }
    }
    /// raw(7), netlink(7), and packet(7) sockets, from the tables that exist.
    pub fn load_others(&mut self, p: &Proc, internet: bool) {
        if internet {
            self.load(p, "raw", raw);
            self.load(p, "raw6", raw);
        }
        self.load(p, "netlink", |line| {
            let (inode, [family]) = columns(line, [(1, 10)])?;
            Some((inode, Socket::Netlink(family)))
        });
        self.load(p, "packet", |line| {
            let (inode, [kind, protocol]) = columns(line, [(2, 10), (3, 16)])?;
            Some((inode, Socket::Packet { kind, protocol }))
        });
    }
    fn load(&mut self, p: &Proc, table: &str, row: impl Fn(&[u8]) -> Option<(u64, Socket)>) {
        let data = p.read(format!("net/{table}")).unwrap_or_default();
        self.rows
            .extend(data.split(|&b| b == b'\n').filter_map(row));
        self.rows.remove(&0);
    }
    pub fn load_unix(&mut self, p: &Proc) -> io::Result<()> {
        let data = p.read("net/unix")?;
        self.rows
            .extend(data.split(|&b| b == b'\n').filter_map(unix));
        Ok(())
    }
    /// Ask the kernel which file each UNIX domain socket is bound to.
    pub fn load_files(&mut self, p: &Proc) {
        if p.procfs() == Path::new("/proc") {
            self.files = bound_files().unwrap_or_default();
        }
    }
    /// What the file that a UNIX domain socket is bound to can be: the one that the kernel
    /// tells, and the one that `stat` finds by the name, unix(7). The name alone can be that
    /// of another socket now, and a relative one counts from where the process is. So where
    /// the kernel does not tell, a name that several sockets were bound to leads to no file.
    pub fn bound(
        &self,
        file: &File,
        cwd: &Path,
        stat: impl Fn(&Path) -> Option<fs::Metadata>,
    ) -> [Option<Id>; 2] {
        let Some(Socket::Unix { path, .. }) = self.lookup(file) else {
            return [None; 2];
        };
        if path.is_empty() || path.starts_with(b"@") {
            return [None; 2];
        }
        let known = file.inode.and_then(|inode| self.files.get(&inode)).copied();
        if known.is_none() && self.owners(path) > 1 {
            return [None; 2];
        }
        let named = stat(&cwd.join(OsStr::from_bytes(path))).map(|m| Id::of(&m));
        // A file has another device number here than for the kernel on btrfs and the like.
        let same = |id: &Id| known.is_none_or(|known| id.inode as u32 as u64 == known.inode);
        [known, named.filter(same)]
    }
    /// How many sockets were bound to a name. Those that a listener accepted share its name.
    fn owners(&self, name: &[u8]) -> usize {
        const CONNECTED: u8 = 3;
        let own = |socket: &&Socket| {
            matches!(socket, Socket::Unix { path, listening, state, .. }
                if path == name && (*listening || *state != CONNECTED))
        };
        self.rows.values().filter(own).count()
    }

    pub fn lookup<'a>(&'a self, file: &'a File) -> Option<&'a Socket> {
        if file.socket.is_some() {
            return file.socket.as_ref();
        }
        if !file.fd.as_bytes().first()?.is_ascii_digit() {
            return None;
        }
        let raw = file.path.as_os_str().as_encoded_bytes();
        let digits = raw.strip_prefix(b"socket:[")?.strip_suffix(b"]")?;
        if !digits.iter().all(u8::is_ascii_digit) {
            return None;
        }
        let ino = number(digits, 10)?;
        // A reused fd may have changed between readlink and fdinfo.
        if ino == 0 || file.inode != Some(ino) {
            return None;
        }
        self.rows.get(&ino)
    }
}

// hosts(5), services(5). Resolve aliases on input, emit the first name on
// output. Keeping the original bytes also handles non-UTF-8 local names.
#[derive(Default)]
pub struct Names {
    hosts: Vec<(IpAddr, Vec<u8>)>,
    services: Vec<(Protocol, u16, Vec<u8>)>,
}
fn words(line: &[u8]) -> impl Iterator<Item = &[u8]> {
    line.split(|&b| b == b'#')
        .next()
        .unwrap_or_default()
        .split(u8::is_ascii_whitespace)
        .filter(|s| !s.is_empty())
}
fn address(bytes: &[u8]) -> Option<IpAddr> {
    std::str::from_utf8(bytes).ok()?.parse().ok()
}
impl Names {
    pub fn read(p: &Proc) -> Self {
        let etc = p.procfs().with_file_name("etc");
        let mut names = Self::default();
        for line in fs::read(etc.join("hosts"))
            .unwrap_or_default()
            .split(|&b| b == b'\n')
        {
            let mut fields = words(line);
            if let Some(addr) = fields.next().and_then(address) {
                names.hosts.extend(fields.map(|name| (addr, name.to_vec())));
            }
        }
        for line in fs::read(etc.join("services"))
            .unwrap_or_default()
            .split(|&b| b == b'\n')
        {
            let mut fields = words(line);
            let Some(name) = fields.next() else { continue };
            let Some((port, proto)) = fields.next().and_then(|s| split(s, b'/')) else {
                continue;
            };
            let Some(port) = number(port, 10).and_then(|n| n.try_into().ok()) else {
                continue;
            };
            let protocol = match proto {
                b"tcp" => Protocol::Tcp,
                b"udp" => Protocol::Udp,
                _ => continue,
            };
            names.services.extend(
                std::iter::once(name)
                    .chain(fields)
                    .map(|s| (protocol, port, s.to_vec())),
            );
        }
        names
    }
    pub fn addresses(&self, name: &[u8]) -> Vec<IpAddr> {
        if let Some(ip) = address(name) {
            return vec![ip];
        }
        self.hosts
            .iter()
            .filter_map(|(ip, n)| n.eq_ignore_ascii_case(name).then_some(*ip))
            .collect()
    }
    pub fn host(&self, addr: IpAddr) -> Option<&[u8]> {
        self.hosts
            .iter()
            .find(|(ip, _)| *ip == addr)
            .map(|(_, name)| name.as_slice())
    }
    pub fn port(&self, proto: Protocol, name: &[u8]) -> Option<u16> {
        if name.iter().all(u8::is_ascii_digit) {
            return number(name, 10)?.try_into().ok();
        }
        self.services
            .iter()
            .find(|(p, _, n)| *p == proto && n == name)
            .map(|(_, port, _)| *port)
    }
    pub fn service(&self, proto: Protocol, port: u16) -> Option<&[u8]> {
        self.services
            .iter()
            .find(|(p, n, _)| *p == proto && *n == port)
            .map(|(_, _, name)| name.as_slice())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A server removed its socket and another one bound the name since.
    #[test]
    fn a_name_that_two_sockets_were_bound_to() {
        let at = std::env::current_exe().unwrap();
        let meta = fs::metadata(&at).unwrap();
        let mut sockets = Sockets::default();
        for (inode, flags, state) in [(8, 10000, 1), (9, 10000, 1), (10, 0, 3)] {
            let row = format!("0: 2 0 {flags} 1 {state} {inode} {}", at.display());
            sockets.rows.extend(unix(row.as_bytes()));
        }
        let bound = |sockets: &Sockets, inode: u64| {
            let mut file = File::new("3u".into(), format!("socket:[{inode}]").into(), None, b'f');
            file.inode = Some(inode);
            let ids = sockets.bound(&file, Path::new("/"), |path| fs::metadata(path).ok());
            ids.contains(&Some(Id::of(&meta)))
        };
        // Nothing tells which of them has the name now.
        assert!(!bound(&sockets, 8) && !bound(&sockets, 9));
        let mut file = Id::of(&meta);
        file.inode &= u64::from(u32::MAX);
        let old = Id {
            inode: file.inode ^ 1,
            ..file
        };
        sockets.files = HashMap::from([(8, old), (9, file), (10, file)]);
        assert!(!bound(&sockets, 8) && bound(&sockets, 9) && bound(&sockets, 10));
        // With one listener the name is enough, also for what that has accepted.
        sockets.files.clear();
        sockets.rows.remove(&8);
        assert!(bound(&sockets, 9) && bound(&sockets, 10));
    }
}
