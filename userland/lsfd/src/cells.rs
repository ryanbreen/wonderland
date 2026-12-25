//! What each column shows of a file.
use crate::{
    collect::{Assoc, Entry, Files, Status},
    kernel,
    sockets::{Detail, Internet, Socket},
};
use std::net::IpAddr;

pub struct View<'a> {
    pub files: &'a Files,
    pub users: &'a bu_proc::Names,
}

fn numbers((major, minor): (u64, u64)) -> String {
    format!("{major}:{minor}")
}
fn endpoint((address, port): (IpAddr, u16)) -> String {
    match address {
        IpAddr::V4(address) => format!("{address}:{port}"),
        IpAddr::V6(address) => format!("[{address}]:{port}"),
    }
}
/// A vsock(7) context, or a port where `port` is set.
fn context(number: u32, port: bool) -> String {
    match number {
        u32::MAX => "*".into(),
        0 if !port => "hypervisor".into(),
        1 if !port => "local".into(),
        2 if !port => "host".into(),
        n => n.to_string(),
    }
}
/// Seconds and nanoseconds, written `(9998, 991958125)` in proc_pid_fdinfo(5).
fn seconds(value: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(value).ok()?.strip_prefix('(')?.strip_suffix(')')?;
    let (whole, part) = text.split_once(',')?;
    let (whole, part): (u64, u64) = (whole.trim().parse().ok()?, part.trim().parse().ok()?);
    Some(format!("{whole}.{part:09}"))
}
/// `KEY=value` for each value there is, with blanks between them.
fn told(parts: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let parts = parts.iter().filter(|(_, value)| !value.is_empty());
    parts.map(|(key, value)| [key.as_bytes(), b"=", value].concat()).collect::<Vec<_>>().join(&b' ')
}

/// The addresses of a socket and the like, in the columns of its family.
pub fn address(socket: &Socket, column: &str) -> String {
    match &socket.detail {
        Detail::Internet { kind, local, remote } => {
            let (family, wanted) = column.split_once('.').unwrap_or_default();
            let end = if wanted.starts_with('L') { local } else { remote };
            let own = match kind {
                Internet::Tcp => "TCP",
                Internet::Udp => "UDP",
                Internet::UdpLite => "UDPLITE",
                Internet::Raw => "RAW",
                Internet::Ping => "PING",
            };
            match (family, wanted) {
                ("INET", _) if end.0.is_ipv4() => end.0.to_string(),
                ("INET6", _) if end.0.is_ipv6() => end.0.to_string(),
                ("RAW", "PROTOCOL") | ("PING", "ID") if family == own => local.1.to_string(),
                (_, "LADDR" | "RADDR") if family == own => endpoint(*end),
                (_, "LPORT" | "RPORT") if family == own => end.1.to_string(),
                _ => String::new(),
            }
        }
        Detail::Netlink { protocol, port, groups } => match column {
            "NETLINK.PROTOCOL" => kernel::netlink(*protocol),
            "NETLINK.LPORT" => port.to_string(),
            "NETLINK.GROUPS" => groups.to_string(),
            _ => String::new(),
        },
        Detail::Vsock { local, remote } => {
            let end = if column.starts_with("VSOCK.L") { local } else { remote };
            match column {
                "VSOCK.LADDR" | "VSOCK.RADDR" => format!("{}:{}", context(end.0, false), context(end.1, true)),
                "VSOCK.LCID" | "VSOCK.RCID" => end.0.to_string(),
                "VSOCK.LPORT" | "VSOCK.RPORT" => end.1.to_string(),
                _ => String::new(),
            }
        }
        Detail::Unix { .. } | Detail::Packet { .. } => String::new(),
    }
}

impl View<'_> {
    fn socket<'a>(&'a self, entry: &'a Entry) -> Option<&'a Socket> {
        let status = entry.status.as_ref().ok().filter(|_| entry.is_socket())?;
        entry.socket.as_ref().or_else(|| self.files.sockets.found.get(&status.inode))
    }

    /// The protocol by its name in the kernel, which not every system tells.
    fn protocol(&self, entry: &Entry) -> Vec<u8> {
        if !entry.protocol.is_empty() {
            return entry.protocol.clone();
        }
        let Some(socket) = self.socket(entry) else { return Vec::new() };
        let name = match &socket.detail {
            Detail::Internet { kind, local, .. } => match (kind, local.0.is_ipv6()) {
                (Internet::Tcp, false) => "TCP",
                (Internet::Tcp, true) => "TCPv6",
                (Internet::Udp, false) => "UDP",
                (Internet::Udp, true) => "UDPv6",
                (Internet::UdpLite, false) => "UDP-Lite",
                (Internet::UdpLite, true) => "UDPLITEv6",
                (Internet::Raw, false) => "RAW",
                (Internet::Raw, true) => "RAWv6",
                (Internet::Ping, false) => "PING",
                (Internet::Ping, true) => "PINGv6",
            },
            Detail::Unix { .. } if socket.kind == Some("stream") => "UNIX-STREAM",
            Detail::Unix { .. } => "UNIX",
            Detail::Netlink { .. } => "NETLINK",
            Detail::Packet { .. } => "PACKET",
            Detail::Vsock { .. } => "AF_VSOCK",
        };
        name.into()
    }

    /// The name of a device by its driver, or its numbers without one.
    fn device(&self, block: bool, (major, minor): (u64, u64)) -> Vec<u8> {
        let devices = &self.files.devices;
        if let Some(name) = devices.partitions.get(&(major, minor)).filter(|_| block) {
            return name.clone();
        }
        let name = if block { devices.block.get(&major) } else { devices.character.get(&major) };
        match (block, major, minor) {
            (false, 4, 1..=63) => format!("tty:{minor}").into(),
            (false, 4, 64..) => format!("ttyS:{minor}").into(),
            (false, 4, 0) => b"vc/0".to_vec(),
            (false, 5, 0) => b"tty".to_vec(),
            (false, 5, 1) => b"console".to_vec(),
            (false, 5, 2) => b"ptmx".to_vec(),
            (false, 10, _) => [b"misc:", &self.misc(minor)[..]].concat(),
            _ => match name {
                Some(name) => [name, format!(":{minor}").as_bytes()].concat(),
                None => numbers((major, minor)).into(),
            },
        }
    }
    fn misc(&self, minor: u64) -> Vec<u8> {
        self.files.devices.misc.get(&minor).cloned().unwrap_or_else(|| minor.to_string().into())
    }

    /// The file system or the device that holds a file.
    fn system(&self, device: (u64, u64)) -> Vec<u8> {
        let devices = &self.files.devices;
        let known = if device.0 == 0 { devices.systems.get(&device) } else { devices.partitions.get(&device) };
        known.cloned().unwrap_or_else(|| numbers(device).into())
    }
    fn source(&self, entry: &Entry, status: &Status) -> Vec<u8> {
        let kind = status.kind();
        if matches!(kind, "BLK" | "CHR") {
            return self.device(kind == "BLK", status.own);
        }
        let name = entry.name.as_deref().unwrap_or_default();
        // The kernel's own file systems are mounted nowhere.
        if status.device.0 == 0 {
            if name.starts_with(b"pipe:[") {
                return b"pipefs".to_vec();
            } else if name.starts_with(b"socket:[") {
                return b"sockfs".to_vec();
            } else if name.starts_with(b"anon_inode:") {
                return b"anon_inodefs".to_vec();
            } else if entry.namespace().is_some() {
                return b"nsfs".to_vec();
            } else if [&b"/memfd:"[..], b"/dev/zero (deleted)", b"/SYSV"].iter().any(|start| name.starts_with(start)) {
                return b"tmpfs".to_vec();
            }
        }
        self.system(status.device)
    }

    /// The name without the mark of a deleted file.
    pub fn path(entry: &Entry) -> Vec<u8> {
        let name = entry.name.clone().unwrap_or_default();
        let gone = matches!(&entry.status, Ok(status) if status.links == 0);
        // The blank before the mark stays, as in util-linux.
        name.strip_suffix(b"(deleted)").filter(|_| gone).map_or(name.clone(), <[u8]>::to_vec)
    }

    /// NAME: the path, or what is known of an object that has none.
    fn name(&self, entry: &Entry) -> Vec<u8> {
        let get = |column: &str| self.cell(entry, 0, column);
        let some = |parts: &[(&str, &str)]| -> Vec<u8> {
            told(&parts.iter().map(|(key, column)| (*key, get(column))).collect::<Vec<_>>())
        };
        let known = match (self.socket(entry), entry.class()) {
            (Some(socket), _) => match &socket.detail {
                Detail::Internet { kind, local, remote } => {
                    let far = !remote.0.is_unspecified() || remote.1 != 0;
                    let bare = matches!(kind, Internet::Raw | Internet::Ping);
                    let end = |end: &(IpAddr, u16)| if bare { end.0.to_string() } else { endpoint(*end) };
                    told(&[
                        ("state", get("SOCK.STATE")),
                        ("protocol", get("RAW.PROTOCOL")),
                        ("id", get("PING.ID")),
                        ("laddr", end(local).into()),
                        ("raddr", if far { end(remote).into() } else { Vec::new() }),
                    ])
                }
                Detail::Unix { path, .. } => {
                    let kind = if socket.kind == Some("stream") { Vec::new() } else { get("SOCK.TYPE") };
                    told(&[("state", get("SOCK.STATE")), ("path", path.clone()), ("type", kind)])
                }
                Detail::Netlink { port, groups, .. } => {
                    let port = if *port == 0 && *groups == 0 { Vec::new() } else { get("NETLINK.LPORT") };
                    let groups = if *groups == 0 { Vec::new() } else { get("NETLINK.GROUPS") };
                    told(&[("protocol", get("NETLINK.PROTOCOL")), ("lport", port), ("groups", groups)])
                }
                Detail::Packet { .. } => {
                    some(&[("type", "SOCK.TYPE"), ("protocol", "PACKET.PROTOCOL"), ("iface", "PACKET.IFACE")])
                }
                Detail::Vsock { .. } => {
                    let far = if socket.state == Some("listen") { "" } else { "VSOCK.RADDR" };
                    some(&[("state", "SOCK.STATE"), ("type", "SOCK.TYPE"), ("laddr", "VSOCK.LADDR"), ("raddr", far)])
                }
            },
            (_, Some(b"eventfd")) => some(&[("id", "EVENTFD.ID")]),
            (_, Some(b"eventpoll")) => {
                let list = get("EVENTPOLL.TFDS");
                b"tfds=".iter().chain(&list).map(|&b| if b == b'\n' { b',' } else { b }).collect()
            }
            (_, Some(b"timerfd")) => {
                let time = |column| Some(get(column)).filter(|time| time != b"0.000000000").unwrap_or_default();
                told(&[
                    ("clockid", get("TIMERFD.CLOCKID")),
                    ("remaining", time("TIMERFD.REMAINING")),
                    ("interval", time("TIMERFD.INTERVAL")),
                ])
            }
            (_, Some(b"signalfd")) => some(&[("mask", "SIGNALFD.MASK")]),
            (_, Some(b"inotify")) => told(&[("inodes", self.inotify(entry, true).join(&b','))]),
            (_, Some(b"pidfd")) if entry.value("Pid").is_some() => [
                b"pid=".to_vec(),
                get("PIDFD.PID"),
                b" comm=".to_vec(),
                get("PIDFD.COMM"),
                b" nspid=".to_vec(),
                get("PIDFD.NSPID"),
            ]
            .concat(),
            (_, Some(b"bpf-map")) => some(&[("id", "BPF-MAP.ID"), ("type", "BPF-MAP.TYPE")]),
            (_, Some(b"bpf-prog")) => {
                some(&[("id", "BPF-PROG.ID"), ("type", "BPF-PROG.TYPE"), ("tag", "BPF-PROG.TAG")])
            }
            _ => match entry.value("iff") {
                Some(name) => [b"iface=", name].concat(),
                None => some(&[("tty-index", "PTMX.TTY-INDEX")]),
            },
        };
        if known.is_empty() {
            Self::path(entry)
        } else {
            known
        }
    }

    /// The inodes an inotify(7) descriptor watches. `cooked` names the file
    /// system in place of its device number.
    fn inotify(&self, entry: &Entry, cooked: bool) -> Vec<Vec<u8>> {
        let field = |line: &[u8], key: &str| -> Option<u64> {
            let words = std::str::from_utf8(line).ok()?.split_ascii_whitespace();
            u64::from_str_radix(words.filter_map(|word| word.strip_prefix(key)).next()?, 16).ok()
        };
        let watch = |line: &[u8]| {
            let (inode, device) = (field(line, "ino:")?, field(line, "sdev:")?);
            // The kernel's own form: 12 bits, and 20 for the minor number.
            let device = (device >> 20, device & 0xfffff);
            let system = if cooked { self.system(device) } else { numbers(device).into() };
            Some([inode.to_string().as_bytes(), b"@", &system].concat())
        };
        let lines = entry.info.split(|&b| b == b'\n').filter_map(|line| line.strip_prefix(b"inotify "));
        lines.filter_map(watch).collect()
    }

    fn endpoints(&self, entry: &Entry, at: usize) -> Vec<u8> {
        let ends = self.files.others(at).into_iter().map(|other| {
            let other = &self.files.entries[other];
            let task = &self.files.tasks[other.task];
            let mut text = format!("{},", task.tid).into_bytes();
            // One end takes one line, whatever its command is called.
            for &b in &task.command {
                text.extend(if b == b'\n' { &b"\\x0a"[..] } else { std::slice::from_ref(&b) });
            }
            text.push(b',');
            text.extend(self.cell(other, 0, "ASSOC"));
            match entry.status.as_ref().map(Status::kind) {
                Ok("SOCK") => text.extend(self.cell(other, 0, "SOCK.SHUTDOWN")),
                Ok("UNKN") => {}
                _ => text.extend(&self.cell(other, 0, "MODE")[..2]),
            }
            text
        });
        ends.collect::<Vec<_>>().join(&b'\n')
    }

    fn mode(entry: &Entry) -> Vec<u8> {
        if entry.status.is_err() {
            return b"???".to_vec();
        }
        let letters = b"rwx".iter().zip(entry.access);
        letters.map(|(&letter, may)| if may { letter } else { b'-' }).collect()
    }

    /// The value in a column, or nothing. `at` is the entry's own place.
    pub fn cell(&self, entry: &Entry, at: usize, column: &str) -> Vec<u8> {
        let task = &self.files.tasks[entry.task];
        let count = |n: Option<u64>| n.map(|n| n.to_string()).unwrap_or_default();
        let text = match column {
            "COMMAND" => return task.command.clone(),
            "PID" => task.pid.to_string(),
            "TID" => task.tid.to_string(),
            "UID" => count(task.uid.map(u64::from)),
            "USER" => return task.uid.map(|id| self.user(id)).unwrap_or_default(),
            "KTHREAD" => u8::from(task.kernel).to_string(),
            "ASSOC" => match entry.assoc {
                Assoc::Named(name) => name.into(),
                Assoc::Descriptor(fd) => fd.to_string(),
            },
            "FD" => match entry.assoc {
                Assoc::Named(_) => String::new(),
                Assoc::Descriptor(fd) => fd.to_string(),
            },
            "MODE" => return Self::mode(entry),
            "XMODE" => {
                let mut mode = Self::mode(entry);
                mode.push(match &entry.status {
                    Ok(status) => {
                        if status.links == 0 {
                            b'D'
                        } else {
                            b'-'
                        }
                    }
                    Err(_) => b'?',
                });
                let locks = |kind: &str| {
                    entry.values("lock").any(|lock| String::from_utf8_lossy(lock).split_whitespace().any(|w| w == kind))
                };
                mode.push(if locks("WRITE") {
                    b'L'
                } else if locks("READ") {
                    b'l'
                } else {
                    b'-'
                });
                mode.push(if entry.watched { b'm' } else { b'-' });
                return mode;
            }
            "KNAME" => return entry.name.clone().unwrap_or_default(),
            "NAME" => return self.name(entry),
            "POS" => count(entry.mapping.as_ref().map(|map| map.offset).or(entry.number("pos")).or(Some(0))),
            "MAPLEN" => count(entry.mapping.as_ref().map(|map| map.pages)),
            _ => return self.kept(entry, at, column),
        };
        text.into()
    }

    fn user(&self, id: u32) -> Vec<u8> {
        self.users.get(id).unwrap_or_else(|| id.to_string().into())
    }

    /// The columns that need the file's status.
    fn kept(&self, entry: &Entry, at: usize, column: &str) -> Vec<u8> {
        let status = match &entry.status {
            Ok(status) => status,
            Err((call, code)) => {
                return match column {
                    "TYPE" => "ERROR".into(),
                    "SOURCE" => format!("{call}:{}", kernel::errno(*code)),
                    "DEVTYPE" => "nodev".into(),
                    _ => String::new(),
                }
                .into();
            }
        };
        let kind = status.kind();
        let device = matches!(kind, "BLK" | "CHR");
        let count = |id: Option<u32>| id.map(|id| id.to_string()).unwrap_or_default();
        let driver = |block: bool| -> Vec<u8> {
            let devices = &self.files.devices;
            let table = if block { &devices.block } else { &devices.character };
            table.get(&status.own.0).cloned().unwrap_or_else(|| status.own.0.to_string().into())
        };
        let text = match column {
            "TYPE" if kind == "SOCK" => {
                let name = self.protocol(entry);
                return if name.is_empty() { kind.into() } else { name };
            }
            "TYPE" if kind == "REG" && self.system(status.device) == b"mqueue" => "mqueue".into(),
            "TYPE" => return entry.class().map_or_else(|| kind.into(), <[u8]>::to_vec),
            "STTYPE" => kind.into(),
            "AINODECLASS" => return entry.class().unwrap_or_default().to_vec(),
            "SOURCE" => return self.source(entry, status),
            "PARTITION" if kind == "BLK" => return self.device(true, status.own),
            "PARTITION" => {
                let name = self.files.devices.partitions.get(&status.device);
                return name.cloned().unwrap_or_else(|| numbers(status.device).into());
            }
            "BLKDRV" if kind == "BLK" => return driver(true),
            "CHRDRV" if kind == "CHR" => return driver(false),
            "MISCDEV" if kind == "CHR" && status.own.0 == 10 => return self.misc(status.own.1),
            "DEVTYPE" => match kind {
                "BLK" => "blk",
                "CHR" => "char",
                _ => "nodev",
            }
            .into(),
            "DEV" => numbers(status.device),
            "RDEV" => numbers(status.own),
            "MAJ:MIN" => numbers(if device { status.own } else { status.device }),
            "INODE" => status.inode.to_string(),
            "NLINK" => status.links.to_string(),
            "SIZE" => status.size.to_string(),
            "FUID" => count(status.uid),
            "OWNER" => return status.uid.map(|id| self.user(id)).unwrap_or_default(),
            "DELETED" => u8::from(status.links == 0).to_string(),
            "MNTID" => entry.number("mnt_id").unwrap_or(0).to_string(),
            "FLAGS" => entry.flags().map(kernel::flags).unwrap_or_default(),
            "ENDPOINTS" => return self.endpoints(entry, at),
            "NS.TYPE" => return entry.namespace().unwrap_or_default().to_vec(),
            "NS.NAME" => return entry.namespace().and(entry.name.clone()).unwrap_or_default(),
            _ if kind == "SOCK" => return self.of_socket(entry, column),
            _ => return self.of_object(entry, column),
        };
        text.into()
    }

    fn of_socket(&self, entry: &Entry, column: &str) -> Vec<u8> {
        if column == "SOCK.PROTONAME" {
            return self.protocol(entry);
        }
        let Some(socket) = self.socket(entry) else {
            return match column {
                "SOCK.SHUTDOWN" => b"??".to_vec(),
                "SOCK.LISTENING" => b"0".to_vec(),
                _ => Vec::new(),
            };
        };
        match (column, &socket.detail) {
            ("SOCK.LISTENING", _) => u8::from(socket.state == Some("listen")).to_string(),
            ("SOCK.STATE", _) => socket.state.unwrap_or_default().into(),
            ("SOCK.TYPE", _) => socket.kind.unwrap_or_default().into(),
            ("SOCK.NETNS", _) if socket.namespace != 0 => socket.namespace.to_string(),
            ("SOCK.SHUTDOWN", _) => match socket.shutdown {
                None => "??".into(),
                Some(shut) => {
                    let end = |bit: u8, letter| if shut & bit == 0 { letter } else { '-' };
                    String::from_iter([end(1, 'r'), end(2, 'w')])
                }
            },
            ("UNIX.PATH", Detail::Unix { path, .. }) => return path.clone(),
            ("PACKET.IFACE", Detail::Packet { interface, .. }) => return interface.clone().unwrap_or_default(),
            ("PACKET.PROTOCOL", Detail::Packet { protocol: 1.., .. }) => {
                let Detail::Packet { protocol, .. } = socket.detail else { return Vec::new() };
                kernel::ethernet(protocol).into()
            }
            _ => address(socket, column),
        }
        .into()
    }

    /// The columns of what is no file: descriptors whose record in
    /// proc_pid_fdinfo(5) tells what they are.
    fn of_object(&self, entry: &Entry, column: &str) -> Vec<u8> {
        let count = |key: &'static str| entry.number(key).map(|n| n.to_string()).unwrap_or_default();
        let class = entry.class().unwrap_or_default();
        let text = match (class, column) {
            (_, "PTMX.TTY-INDEX") => count("tty-index"),
            (_, "TUN.IFACE") => return entry.value("iff").unwrap_or_default().to_vec(),
            (b"eventfd", "EVENTFD.ID") => count("eventfd-id"),
            (b"eventpoll", "EVENTPOLL.TFDS") => {
                let mut list: Vec<u32> = entry.watches().collect();
                list.sort_unstable();
                list.iter().map(u32::to_string).collect::<Vec<_>>().join("\n")
            }
            (b"timerfd", "TIMERFD.CLOCKID") => entry.number("clockid").map(kernel::clock).unwrap_or_default(),
            (b"timerfd", "TIMERFD.REMAINING") => entry.value("it_value").and_then(seconds).unwrap_or_default(),
            (b"timerfd", "TIMERFD.INTERVAL") => entry.value("it_interval").and_then(seconds).unwrap_or_default(),
            (b"signalfd", "SIGNALFD.MASK") => {
                let mask = entry.value("sigmask").and_then(|mask| std::str::from_utf8(mask).ok());
                mask.and_then(|mask| u64::from_str_radix(mask, 16).ok()).map(kernel::signals).unwrap_or_default()
            }
            (b"inotify", "INOTIFY.INODES") => return self.inotify(entry, true).join(&b'\n'),
            (b"inotify", "INOTIFY.INODES.RAW") => return self.inotify(entry, false).join(&b'\n'),
            // The kernel gives -1 for a process that has ended.
            (b"pidfd", "PIDFD.PID") => {
                entry.value("Pid").map(|_| entry.number("Pid").unwrap_or(0).to_string()).unwrap_or_default()
            }
            (b"pidfd", "PIDFD.NSPID") => return entry.value("NSpid").unwrap_or_default().to_vec(),
            (b"pidfd", "PIDFD.COMM") => {
                let command = entry.number("Pid").and_then(|pid| self.files.commands.get(&pid));
                return command.cloned().unwrap_or_default();
            }
            (b"bpf-map", "BPF-MAP.ID") => count("map_id"),
            (b"bpf-map", "BPF-MAP.TYPE.RAW") => count("map_type"),
            (b"bpf-map", "BPF-MAP.TYPE") => entry.number("map_type").map(|n| kernel::bpf(false, n)).unwrap_or_default(),
            (b"bpf-prog", "BPF-PROG.ID") => count("prog_id"),
            (b"bpf-prog", "BPF-PROG.TYPE.RAW") => count("prog_type"),
            (b"bpf-prog", "BPF-PROG.TYPE") => {
                entry.number("prog_type").map(|n| kernel::bpf(true, n)).unwrap_or_default()
            }
            (b"bpf-prog", "BPF-PROG.TAG") => return entry.value("prog_tag").unwrap_or_default().to_vec(),
            _ => String::new(),
        };
        text.into()
    }
}
