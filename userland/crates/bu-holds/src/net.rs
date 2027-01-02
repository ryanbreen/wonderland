//! proc_pid_net(5) and proc_pid_fd(5). The tables are system-wide.
//! A readable descriptor links a row to a process. The UID can be shared.
//! On macOS and FreeBSD the descriptors carry their own addresses.
use super::{
    mounts::{held, Both},
    number,
    patience::Patience,
    split, Care, File, Id, Place,
};
use bu_netcfg::kernel::{word, Attrs, Request, DUMP};
use bu_proc::Proc;
use std::{
    cell::OnceCell,
    collections::HashMap,
    ffi::{OsStr, OsString},
    fs, io,
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    os::unix::ffi::OsStrExt,
    path::{Component, Path, PathBuf},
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
        let mut data = Vec::new();
        p.read_into(format!("net/{}", proto.name()), &mut data)?;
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
        let mut data = Vec::new();
        if p.read_into(format!("net/{table}"), &mut data).is_err() {
            return;
        }
        self.rows
            .extend(data.split(|&b| b == b'\n').filter_map(row));
        self.rows.remove(&0);
    }
    pub fn load_unix(&mut self, p: &Proc) -> io::Result<()> {
        let mut data = Vec::new();
        p.read_into("net/unix", &mut data)?;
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
    /// The file that a UNIX domain socket is bound to, and whether that is certain. The kernel
    /// tells its device and the low 32 bits of its inode number, unless it cannot be asked, and
    /// the table has the name that the socket was given, unix(7). Only where the name leads to
    /// the file that the kernel tells is it certain. The name alone can be that of another
    /// socket now. `wanted` says whether a file with such an inode number is asked for.
    pub fn bound(
        &self,
        file: &File,
        view: &View,
        wanted: &dyn Fn(u32) -> bool,
    ) -> Option<(Id, bool)> {
        let Some(Socket::Unix { path, .. }) = self.lookup(file) else {
            return None;
        };
        if path.is_empty() || path.starts_with(b"@") {
            return None;
        }
        let name = Path::new(OsStr::from_bytes(path));
        let Some(known) = file.inode.and_then(|inode| self.files.get(&inode)) else {
            return view.named(name).map(|(id, _)| (id, false));
        };
        if !wanted(known.inode as u32) {
            return None;
        }
        // A file has another device number here than for the kernel on btrfs and the like, so
        // the number of its mount is what compares.
        let same = |(id, device): &(Id, Option<(u64, u64)>)| {
            u64::from(id.inode as u32) == known.inode && *device == Some(known.device)
        };
        let named = view.named(name).filter(same);
        Some(named.map_or((*known, false), |(id, _)| (id, true)))
    }

    /// The socket with an inode number.
    pub fn numbered(&self, inode: u64) -> Option<&Socket> {
        self.rows.get(&inode)
    }
    /// The inode numbers of the sockets that `wanted` picks.
    pub fn picked<'a>(&'a self, wanted: impl Fn(&Socket) -> bool + 'a) -> impl Iterator<Item = u64> + 'a {
        let rows = self.rows.iter().filter(move |(_, socket)| wanted(socket));
        rows.map(|(inode, _)| *inode)
    }
    /// The inode numbers of the UNIX domain sockets that `bound` could answer for.
    pub fn named<'a>(&'a self, wanted: &'a dyn Fn(u32) -> bool) -> impl Iterator<Item = u64> + 'a {
        let rows = self.rows.iter().filter(|(inode, socket)| {
            let Socket::Unix { path, .. } = socket else {
                return false;
            };
            let file = self.files.get(inode);
            !path.is_empty()
                && !path.starts_with(b"@")
                && file.is_none_or(|file| wanted(file.inode as u32))
        });
        rows.map(|(inode, _)| *inode)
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

/// How a process sees names, to find what it called a socket.
pub struct View<'a> {
    pub p: &'a Proc,
    pub pid: u32,
    pub care: &'a dyn Care,
    pub patience: &'a Patience,
    pub mounts: &'a Both<'a>,
}
impl View<'_> {
    /// The file that a name leads to, and the device number of its mount. A process that has
    /// left for another root since may have used the name as it is here.
    fn named(&self, name: &Path) -> Option<(Id, Option<(u64, u64)>)> {
        let process = self.p.process(self.pid);
        let text = |link: &str| self.p.read_link(format!("{}/{link}", self.pid)).ok();
        let root = (
            process.join("root"),
            text("root").unwrap_or_else(|| "/".into()),
        );
        if name.is_relative() {
            return self.follow(&root, (process.join("cwd"), text("cwd")?), name);
        }
        let here = ("/".into(), "/".into());
        let near = || self.follow(&here, here.clone(), name);
        let there = self.follow(&root, root.clone(), name);
        there.or_else(|| (!self.mounts.apart()).then(near)?)
    }
    /// Follow a name one part at a time, from `start`. A link in it that starts with a slash
    /// goes on from the root of the process, and not from that of this one. Each place is where
    /// to ask, and the same as the process calls it.
    fn follow(
        &self,
        root: &(PathBuf, PathBuf),
        start: (PathBuf, PathBuf),
        name: &Path,
    ) -> Option<(Id, Option<(u64, u64)>)> {
        // As many links as Linux follows, path_resolution(7).
        const LINKS: usize = 40;
        let parts = |path: &Path| -> Vec<OsString> {
            let parts = path.components().rev();
            parts
                .filter(|part| matches!(part, Component::Normal(_) | Component::ParentDir))
                .map(|part| part.as_os_str().into())
                .collect()
        };
        fn place<'a>(at: &'a Path, path: &'a Path) -> Place<'a> {
            Place {
                path,
                at,
                mount: None,
                device: None,
            }
        }
        let (mut at, mut path) = start;
        let mut ahead = parts(name);
        let mut links = 0;
        while let Some(part) = ahead.pop() {
            if part == ".." {
                if path != root.1 {
                    at.push(part);
                    path.pop();
                }
                continue;
            }
            let next = (at.join(&part), path.join(&part));
            let there = place(&next.0, &next.1);
            if self.care.spare(&there) {
                return None;
            }
            let look = self
                .patience
                .within(fs::symlink_metadata, &there, self.mounts);
            if !look.ok()?.is_symlink() {
                (at, path) = next;
                continue;
            }
            links += 1;
            if links > LINKS {
                return None;
            }
            let to = self.patience.within(fs::read_link, &there, self.mounts);
            let to = to.ok()?;
            if to.is_absolute() {
                (at, path) = root.clone();
            }
            ahead.extend(parts(&to));
        }
        let there = place(&at, &path);
        // A system without O_PATH for sockets still has their attributes.
        let look = self.patience.within(held, &there, self.mounts);
        let (mount, file) = look
            .or_else(|_| {
                let look = self.patience.within(fs::metadata, &there, self.mounts);
                look.map(|file| (None, file))
            })
            .ok()?;
        let by_number = Place { mount, ..there };
        let mount = mount.and_then(|_| self.mounts.find(&by_number, &|_| true));
        Some((Id::of(&file), mount.and_then(|m| m.device)))
    }
}

// hosts(5), services(5). Resolve aliases on input, emit the first name on
// output. Keeping the original bytes also handles non-UTF-8 local names.
// Each file is read once there is something to look up in it.
#[derive(Default)]
pub struct Names {
    etc: PathBuf,
    hosts: OnceCell<Vec<(IpAddr, Vec<u8>)>>,
    services: OnceCell<Vec<(Protocol, u16, Vec<u8>)>>,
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
        Self {
            etc: p.procfs().with_file_name("etc"),
            ..Self::default()
        }
    }
    fn hosts(&self) -> &[(IpAddr, Vec<u8>)] {
        self.hosts.get_or_init(|| self.read_hosts())
    }
    fn read_hosts(&self) -> Vec<(IpAddr, Vec<u8>)> {
        let mut hosts = Vec::new();
        for line in fs::read(self.etc.join("hosts"))
            .unwrap_or_default()
            .split(|&b| b == b'\n')
        {
            let mut fields = words(line);
            if let Some(addr) = fields.next().and_then(address) {
                hosts.extend(fields.map(|name| (addr, name.to_vec())));
            }
        }
        hosts
    }
    fn services(&self) -> &[(Protocol, u16, Vec<u8>)] {
        self.services.get_or_init(|| self.read_services())
    }
    fn read_services(&self) -> Vec<(Protocol, u16, Vec<u8>)> {
        let mut services = Vec::new();
        for line in fs::read(self.etc.join("services"))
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
            services.extend(
                std::iter::once(name)
                    .chain(fields)
                    .map(|s| (protocol, port, s.to_vec())),
            );
        }
        services
    }
    pub fn addresses(&self, name: &[u8]) -> Vec<IpAddr> {
        if let Some(ip) = address(name) {
            return vec![ip];
        }
        self.hosts()
            .iter()
            .filter_map(|(ip, n)| n.eq_ignore_ascii_case(name).then_some(*ip))
            .collect()
    }
    pub fn host(&self, addr: IpAddr) -> Option<&[u8]> {
        self.hosts()
            .iter()
            .find(|(ip, _)| *ip == addr)
            .map(|(_, name)| name.as_slice())
    }
    pub fn port(&self, proto: Protocol, name: &[u8]) -> Option<u16> {
        if name.iter().all(u8::is_ascii_digit) {
            return number(name, 10)?.try_into().ok();
        }
        self.services()
            .iter()
            .find(|(p, _, n)| *p == proto && n == name)
            .map(|(_, port, _)| *port)
    }
    pub fn service(&self, proto: Protocol, port: u16) -> Option<&[u8]> {
        self.services()
            .iter()
            .find(|(p, n, _)| *p == proto && *n == port)
            .map(|(_, _, name)| name.as_slice())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        mounts::{Mounts, Spaces},
        Ask,
    };

    /// Both sockets as this process holds them, with what the table and the kernel say.
    struct Found {
        p: Proc,
        sockets: Sockets,
        mounts: Mounts,
    }
    impl Found {
        fn new() -> Self {
            let p = Proc::new("/");
            let mounts = Mounts::read(&p, None);
            Self {
                p,
                sockets: Sockets::default(),
                mounts,
            }
        }
        fn see<T>(&self, look: impl Fn(&View) -> T) -> T {
            let pid = std::process::id();
            let spaces = Spaces::new(&self.p);
            look(&View {
                p: &self.p,
                pid,
                care: &Ask,
                patience: &Patience::default(),
                mounts: &Both::of(&self.p, pid, &self.mounts, &spaces, false),
            })
        }
        fn bound(&self, inode: u64) -> Option<(Id, bool)> {
            let path = format!("socket:[{inode}]").into();
            let mut file = File::new("3u".into(), path, None, b'f');
            file.inode = Some(inode);
            self.see(|view| self.sockets.bound(&file, view, &|_| true))
        }
        fn row(&mut self, inode: u64, name: &Path) {
            let row = format!("0: 2 0 10000 1 1 {inode} {}", name.display());
            self.sockets.rows.extend(unix(row.as_bytes()));
        }
    }

    /// The table alone never makes it certain, however many sockets have the name.
    #[test]
    fn a_name_without_an_answer_of_the_kernel() {
        let at = std::env::current_exe().unwrap();
        let id = Id::of(&fs::metadata(&at).unwrap());
        let mut found = Found::new();
        found.row(8, &at);
        assert!(found.bound(8) == Some((id, false)));
        found.row(9, &at);
        assert!([8, 9].map(|n| found.bound(n)) == [Some((id, false)); 2]);
        found.row(10, Path::new("/nothing/here"));
        assert!(found.bound(10).is_none());
    }

    /// Two servers with one name, in two mount namespaces, whose files have one inode number.
    #[cfg(target_os = "linux")]
    #[test]
    fn one_inode_number_on_two_file_systems() {
        let at = std::env::current_exe().unwrap();
        let mut found = Found::new();
        let (id, device) = found.see(|view| view.named(&at)).unwrap();
        let device = device.unwrap();
        let there = Id {
            device,
            inode: u64::from(id.inode as u32),
        };
        let other = Id {
            device: (device.0, device.1 + 1),
            ..there
        };
        for (inode, file) in [(8, there), (9, other)] {
            found.row(inode, &at);
            found.sockets.files.insert(inode, file);
        }
        assert!(found.bound(8) == Some((id, true)));
        assert!(found.bound(9) == Some((other, false)));
    }

    /// A server whose name another one has bound since, by another way to the same folder.
    #[cfg(target_os = "linux")]
    #[test]
    fn an_old_and_a_new_listener() {
        use std::os::unix::net::UnixListener;
        let folder = std::env::temp_dir().join(format!("bu-holds-{}", std::process::id()));
        fs::create_dir_all(folder.join("run")).unwrap();
        std::os::unix::fs::symlink(folder.join("run"), folder.join("var")).unwrap();
        let [new, old] = ["run", "var"].map(|name| folder.join(name).join("service.sock"));
        let first = UnixListener::bind(&old).unwrap();
        fs::remove_file(&new).unwrap();
        let second = UnixListener::bind(&new).unwrap();
        let mut found = Found::new();
        found.sockets.load_unix(&found.p).unwrap();
        found.sockets.load_files(&found.p);
        let inode = |socket: &UnixListener| {
            use std::os::fd::AsRawFd;
            let link = format!("/proc/self/fd/{}", socket.as_raw_fd());
            std::os::unix::fs::MetadataExt::ino(&fs::metadata(link).unwrap())
        };
        let ids = [&first, &second].map(inode);
        let known = ids.map(|inode| found.bound(inode));
        found.sockets.files.clear();
        let unknown = ids.map(|inode| found.bound(inode));
        let id = Id::of(&fs::metadata(&new).unwrap());
        fs::remove_dir_all(&folder).unwrap();
        assert!(known[0].is_some_and(|(file, sure)| file != id && !sure));
        assert!(known[1] == Some((id, true)));
        assert!(unknown == [Some((id, false)); 2]);
    }
}
