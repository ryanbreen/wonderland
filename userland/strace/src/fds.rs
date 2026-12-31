//! What descriptors and process IDs stand for, for -y, -yy, and -Y.
use crate::options::decode;
use crate::show::Show;
use bu_calls::NETLINK;
use bu_holds::net::{Protocol, Socket, Sockets};
use bu_proc::Proc;
use std::collections::HashMap;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

/// What was found out about sockets, by the numbers of their inodes: the addresses of those that have a peer until the
/// next connect(2), and the kinds of netlink.
#[derive(Default)]
pub struct Facts {
    connected: HashMap<u64, Vec<u8>>,
    /// Whether a socket is one of netlink, and its protocol if the kernel's table has it.
    netlink: HashMap<u64, Option<Netlink>>,
    /// The names of the families of generic netlink.
    families: HashMap<u16, Option<String>>,
    /// The tasks that had a number of a PID namespace, by its inode.
    numbers: HashMap<(u64, Task, i32), i32>,
    /// The names of the commands of threads that have ended.
    commands: HashMap<i32, Vec<u8>>,
}

/// What a number for processes stands for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Task {
    Process,
    Thread,
    Group,
    Session,
}

/// The protocol of a netlink socket, where it is known.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Netlink(pub Option<u64>);

pub const AT_FDCWD: i32 = -100;

impl Show<'_> {
    /// A descriptor, or a directory in a call that takes AT_FDCWD.
    pub fn directory(&mut self, fd: i32) {
        if fd != AT_FDCWD {
            return self.fd(fd);
        }
        self.named(|show| show.put("-100"), |show| show.put("AT_FDCWD"));
        if self.config.fds & decode::PATH != 0 {
            let link = std::fs::read_link(format!("/proc/{}/cwd", self.thread));
            if let Ok(path) = link {
                self.object(path.as_os_str().as_bytes(), None);
            }
        }
    }

    pub fn fd(&mut self, fd: i32) {
        self.signed(i64::from(fd));
        let what = self.config.fds;
        if what == 0 || fd < 0 {
            return;
        }
        let link = format!("/proc/{}/fd/{fd}", self.thread);
        let Ok(target) = std::fs::read_link(&link) else {
            return;
        };
        let name = target.as_os_str().as_bytes();
        if what & decode::SOCKET != 0 {
            if let Some(inode) = numbered(name, b"socket:[") {
                let text = self.socket(&link, inode);
                self.put("<");
                self.text.extend_from_slice(&text);
                return self.put(">");
            }
        }
        if name == b"anon_inode:[pidfd]" && what & decode::PIDFD != 0 {
            if let Some(id) = self.fd_info(fd, "Pid:") {
                self.write(format_args!("<pid:{id}"));
                self.command(id.parse().unwrap_or(0));
                return self.put(">");
            }
        }
        if name == b"anon_inode:[signalfd]" && what & decode::SIGNALFD != 0 {
            if let Some(set) = self.fd_info(fd, "sigmask:").and_then(|set| u64::from_str_radix(&set, 16).ok()) {
                self.put("<signalfd:");
                self.signal_set(set);
                return self.put(">");
            }
        }
        if name == b"anon_inode:[eventfd]" && what & decode::EVENTFD != 0 {
            if let Some(count) = self.fd_info(fd, "eventfd-count:") {
                self.write(format_args!("<{{eventfd-count={:#x}", u64::from_str_radix(&count, 16).unwrap_or(0)));
                for field in ["eventfd-id", "eventfd-semaphore"] {
                    if let Some(value) = self.fd_info(fd, &format!("{field}:")) {
                        self.write(format_args!(", {field}={value}"));
                    }
                }
                return self.put("}>");
            }
        }
        if what & (decode::PATH | decode::DEVICE) != 0 {
            self.object(name, (what & decode::DEVICE != 0).then_some(link.as_ref()));
        }
    }

    /// What a descriptor speaks, if it is a netlink socket.
    pub fn is_netlink(&mut self, fd: i32) -> Option<Netlink> {
        let link = format!("/proc/{}/fd/{fd}", self.thread);
        let target = std::fs::read_link(&link).ok()?;
        let inode = numbered(target.as_os_str().as_bytes(), b"socket:[")?;
        if let Some(known) = self.facts.netlink.get(&inode) {
            return *known;
        }
        let process = Proc::new("/");
        let found = (socket_kind(&link) == b"NETLINK")
            .then(|| Netlink(netlink_row(&process, inode).map(|(protocol, _)| protocol)));
        // The kernel's table has a socket only from the time when it has an address.
        if found.is_none_or(|netlink| netlink.0.is_some()) {
            self.facts.netlink.insert(inode, found);
        }
        found
    }

    /// The name of a family of generic netlink, whose number the kernel gave it.
    pub fn generic_family(&mut self, number: u16) -> Option<String> {
        self.facts.families.entry(number).or_insert_with(|| generic_family(number)).clone()
    }

    /// The program calls connect(2), which can end the connection of a TCP socket or give it another peer.
    pub fn forget_peer(&mut self, fd: i32) {
        if self.facts.connected.is_empty() {
            return;
        }
        match std::fs::read_link(format!("/proc/{}/fd/{fd}", self.thread)) {
            Ok(target) => {
                if let Some(inode) = numbered(target.as_os_str().as_bytes(), b"socket:[") {
                    self.facts.connected.remove(&inode);
                }
            }
            Err(_) => self.facts.connected.clear(),
        }
    }
    /// Whether strace hears of each connect(2). Under --seccomp-bpf only the calls that are shown stop.
    fn sees_connect(&self) -> bool {
        !self.config.filter || bu_calls::number("connect").is_some_and(|number| self.config.traced.has(true, number))
    }

    /// A path in angle brackets, with the number of a device in it.
    fn object(&mut self, name: &[u8], link: Option<&Path>) {
        use std::os::unix::fs::FileTypeExt;
        let (name, is_deleted) = match name.strip_suffix(b" (deleted)") {
            Some(name) => (name, true),
            None => (name, false),
        };
        self.put("<");
        self.escaped(name, b"\"\\<>");
        // Only a name with a slash can be a device's.
        if let Some(file) = link.filter(|_| name.starts_with(b"/")).and_then(|link| std::fs::metadata(link).ok()) {
            let kind = file.file_type();
            if kind.is_char_device() || kind.is_block_device() {
                let word = if kind.is_char_device() { "char" } else { "block" };
                let (major, minor) = bu_holds::Id::device_of(&file);
                self.write(format_args!("<{word} {major}:{minor}>"));
            }
        }
        self.put(">");
        if is_deleted {
            self.put("(deleted)");
        }
    }

    /// One line of /proc/PID/fdinfo.
    fn fd_info(&self, fd: i32, field: &str) -> Option<String> {
        let info = std::fs::read_to_string(format!("/proc/{}/fdinfo/{fd}", self.thread)).ok()?;
        info.lines().find_map(|line| line.strip_prefix(field)).map(|value| value.trim().to_string())
    }

    /// `TCP:[127.0.0.1:80->127.0.0.1:4242]`, or the number of the inode where there is no address.
    fn socket(&mut self, link: &str, inode: u64) -> Vec<u8> {
        if let Some(text) = self.facts.connected.get(&inode) {
            return text.clone();
        }
        let kind = socket_kind(link);
        if kind.is_empty() {
            return format!("socket:[{inode}]").into_bytes();
        }
        // The tables of the network that strace itself is in. A socket of another one keeps its inode.
        let process = Proc::new("/");
        let mut sockets = Sockets::default();
        let (address, stays) = match &kind[..] {
            b"TCP" | b"UDP" | b"TCPv6" | b"UDPv6" => {
                let protocol = if kind.starts_with(b"TCP") { Protocol::Tcp } else { Protocol::Udp };
                if kind.ends_with(b"v6") {
                    sockets.load_inet6(&process, protocol);
                } else {
                    // Without the table there is no address, and the inode is shown.
                    let _ = sockets.load_inet(&process, protocol);
                }
                internet(&sockets, inode)
            }
            _ if kind.starts_with(b"UNIX") => {
                let (address, has_peer) = local(&mut sockets, &process, inode);
                // A socket for datagrams can get another peer.
                (address, has_peer && !kind.ends_with(b"DGRAM"))
            }
            b"NETLINK" => (netlink(&process, inode), false),
            _ => (None, false),
        };
        let address = address.unwrap_or_else(|| inode.to_string().into_bytes());
        let text = [&kind[..], b":[", &address, b"]"].concat();
        if stays && self.sees_connect() {
            self.facts.connected.insert(inode, text.clone());
        }
        text
    }

    /// Whether the thread is in the same namespace as strace, where a number stands for the same thing: "net" or "pid".
    pub fn shares(&self, kind: &str) -> bool {
        let link = |process: &str| std::fs::read_link(format!("/proc/{process}/ns/{kind}")).ok();
        link("self").is_some_and(|own| link(&self.thread.to_string()) == Some(own))
    }

    /// A process ID that the program knows, with the name of its command under -Y.
    pub fn pid(&mut self, id: i32) {
        self.task(Task::Process, id);
    }
    /// A process, or, for a number below -1, a group of them.
    pub fn process_or_group(&mut self, id: i32) {
        if id >= -1 {
            return self.pid(id);
        }
        self.put("-");
        self.task(Task::Group, id.wrapping_neg());
    }
    pub fn task(&mut self, kind: Task, id: i32) {
        self.signed(i64::from(id));
        let has_command = matches!(kind, Task::Process | Task::Thread) && self.config.pids & decode::COMMAND != 0;
        let has_number = self.config.pids & decode::NAMESPACE != 0;
        if id <= 0 || !has_command && !has_number {
            return;
        }
        if self.shares("pid") {
            if has_command {
                self.command(id);
            }
        } else if let Some(own) = self.own_number(kind, id) {
            if has_command {
                self.command(own);
            }
            if has_number {
                self.write(format_args!(" /* {own} in strace's PID NS */"));
            }
        }
    }
    /// The number that strace knows a task by, of which the thread knows this one.
    fn own_number(&mut self, kind: Task, id: i32) -> Option<i32> {
        let namespace = Namespace::of(&format!("/proc/{}", self.thread)).filter(|namespace| namespace.depth > 0)?;
        let key = (namespace.inode, kind, id);
        if let Some(task) = self.facts.numbers.get(&key) {
            if let Some(own) = namespace.translate(&format!("/proc/{task}"), kind, id) {
                return Some(own);
            }
        }
        // Few threads are not the first of their process, and there are many threads.
        let rounds: &[bool] = if kind == Task::Thread { &[false, true] } else { &[false] };
        for &has_threads in rounds {
            for process in numbers("/proc") {
                let tasks = format!("/proc/{process}/task");
                let threads = if has_threads { numbers(&tasks) } else { vec![process] };
                for thread in threads {
                    if let Some(own) = namespace.translate(&format!("{tasks}/{thread}"), kind, id) {
                        if self.facts.numbers.len() >= 4096 {
                            self.facts.numbers.clear();
                        }
                        self.facts.numbers.insert(key, thread);
                        return Some(own);
                    }
                }
            }
        }
        None
    }
    /// Keep the name of the command of a thread that has ended, for the line that says so.
    pub fn keep_command(&mut self, id: i32) {
        if let Some(name) = command_of(id) {
            self.facts.commands.insert(id, name);
        }
    }
    pub fn forget_command(&mut self, id: i32) {
        self.facts.commands.remove(&id);
    }
    /// A descriptor of another process, by the number that the thread knows the process by.
    pub fn fd_of(&mut self, process: i32, fd: i32) {
        let own = if self.shares("pid") { Some(process) } else { self.own_number(Task::Process, process) };
        let Some(own) = own else {
            return self.signed(i64::from(fd));
        };
        let caller = std::mem::replace(&mut self.thread, own);
        self.fd(fd);
        self.thread = caller;
    }
    /// A descriptor of the process that a descriptor stands for, pidfd_open(2).
    pub fn fd_of_pidfd(&mut self, pidfd: i32, fd: i32) {
        let Some(process) = self.fd_info(pidfd, "Pid:").and_then(|id| id.parse().ok()) else {
            return self.signed(i64::from(fd));
        };
        let caller = std::mem::replace(&mut self.thread, process);
        self.fd(fd);
        self.thread = caller;
    }
    /// The name of the command of a process, by the number that strace knows it by.
    pub fn command(&mut self, id: i32) {
        if self.config.pids & decode::COMMAND == 0 || id <= 0 {
            return;
        }
        if let Some(name) = command_of(id).or_else(|| self.facts.commands.get(&id).cloned()) {
            self.put("<");
            self.escaped(&name, b"\"\\<>");
            self.put(">");
        }
    }
}

/// The numbers that are names in a directory.
fn numbers(directory: &str) -> Vec<i32> {
    let entries = std::fs::read_dir(directory).into_iter().flatten().flatten();
    entries.filter_map(|entry| entry.file_name().to_str()?.parse().ok()).collect()
}

/// A PID namespace below that of strace, pid_namespaces(7).
struct Namespace {
    inode: u64,
    /// How far it is below that of strace.
    depth: usize,
}
impl Namespace {
    fn of(task: &str) -> Option<Self> {
        let inode = std::fs::metadata(format!("{task}/ns/pid")).ok()?.ino();
        let status = std::fs::read_to_string(format!("{task}/status")).ok()?;
        let depth = own_numbers(&status, "NSpid:")?.len().checked_sub(1)?;
        Some(Self { inode, depth })
    }
    /// What strace knows this number of the namespace by, if it is one of those that this task has.
    fn translate(&self, task: &str, kind: Task, id: i32) -> Option<i32> {
        let status = std::fs::read_to_string(format!("{task}/status")).ok()?;
        let field = match kind {
            Task::Process => "NStgid:",
            Task::Thread => "NSpid:",
            Task::Group => "NSpgid:",
            Task::Session => "NSsid:",
        };
        let numbers = own_numbers(&status, field)?;
        if numbers.get(self.depth) != Some(&id) {
            return None;
        }
        // Another namespace has the same numbers. A process in one further below is in this one as well.
        let below = numbers.len() - self.depth - 1;
        let mut namespace = std::fs::File::open(format!("{task}/ns/pid")).ok()?;
        for _ in 0..below {
            namespace = bu_sys::namespace::parent(&namespace).ok()?;
        }
        (namespace.metadata().ok()?.ino() == self.inode).then(|| numbers.first().copied())?
    }
}
/// The numbers of a task in all PID namespaces from that of strace on: proc_pid_status(5).
fn own_numbers(status: &str, field: &str) -> Option<Vec<i32>> {
    let line = status.lines().find_map(|line| line.strip_prefix(field))?;
    line.split_whitespace().map(|word| word.parse().ok()).collect()
}

/// The name of the command of a thread that is there.
fn command_of(id: i32) -> Option<Vec<u8>> {
    let mut name = std::fs::read(format!("/proc/{id}/comm")).ok()?;
    name.pop();
    Some(name)
}

/// The number in a link such as `socket:[42]`.
fn numbered(name: &[u8], kind: &[u8]) -> Option<u64> {
    let digits = name.strip_prefix(kind)?.strip_suffix(b"]")?;
    std::str::from_utf8(digits).ok()?.parse().ok()
}

/// The address of a socket, and whether it stays until connect(2): that of a TCP connection does, and a UDP socket gets
/// one from bind(2) and its first message as well.
fn internet(sockets: &Sockets, inode: u64) -> (Option<Vec<u8>>, bool) {
    const ESTABLISHED: u8 = 1;
    let Some(Socket::Inet(socket)) = sockets.numbered(inode) else {
        return (None, false);
    };
    let end = |(address, port): (std::net::IpAddr, u16)| std::net::SocketAddr::new(address, port).to_string();
    let text = match socket.peer {
        Some(peer) => format!("{}->{}", end(socket.local), end(peer)),
        None => end(socket.local),
    };
    let stays = socket.protocol == Protocol::Tcp && socket.peer.is_some() && socket.state == ESTABLISHED;
    (Some(text.into_bytes()), stays)
}

/// The inode of a UNIX domain socket, that of its peer, and its name.
fn local(sockets: &mut Sockets, process: &Proc, inode: u64) -> (Option<Vec<u8>>, bool) {
    let peer = peer(inode);
    let mut text = inode.to_string().into_bytes();
    if let Some(peer) = peer {
        text.extend(format!("->{peer}").into_bytes());
    }
    if sockets.load_unix(process).is_ok() {
        if let Some(Socket::Unix { path, .. }) = sockets.numbered(inode) {
            if !path.is_empty() {
                text.extend(b",\"");
                text.extend(path.iter().flat_map(|byte| std::ascii::escape_default(*byte)));
                text.extend(b"\"");
            }
        }
    }
    (Some(text), peer.is_some())
}

/// The socket at the other end, as sock_diag(7) tells it.
fn peer(inode: u64) -> Option<u32> {
    use bu_netcfg::kernel::{word, Attrs, Request, DUMP};
    const BY_FAMILY: u16 = 20;
    const AF_UNIX: u8 = 1;
    const SHOW_PEER: u32 = 4;
    const PEER: u16 = 2;
    let mut header = vec![AF_UNIX, 0, 0, 0];
    // Every state and inode, without a cookie to compare. The kernel has no way to ask for one without its cookie.
    for part in [u32::MAX, 0, SHOW_PEER, u32::MAX, u32::MAX] {
        header.extend(part.to_ne_bytes());
    }
    let mut net = bu_netcfg::Net::open().ok()?;
    let answer = net.ask(bu_sys::netcfg::Netlink::SockDiag, Request::new(BY_FAMILY, DUMP, &header)).ok()?;
    let messages = answer.check().ok()?;
    let message = messages.iter().find(|message| word(&message.body, 4).is_some_and(|found| u64::from(found) == inode))?;
    word(Attrs::parse(message.body.get(16..)?).ok()?.get(PEER)?, 0)
}

fn generic_family(number: u16) -> Option<String> {
    use bu_netcfg::kernel::{Attrs, Request};
    const GET_FAMILY: u8 = 3;
    const FAMILY_ID: u16 = 1;
    const FAMILY_NAME: u16 = 2;
    // The family that tells about them has the same number everywhere.
    if number == crate::decode::netlink::CONTROL {
        return Some("nlctrl".into());
    }
    let mut question = vec![GET_FAMILY, 1, 0, 0, 6, 0];
    question.extend(FAMILY_ID.to_ne_bytes());
    question.extend(u32::from(number).to_ne_bytes());
    let answer = bu_netcfg::Net::open().ok()?.ask(bu_sys::netcfg::Netlink::Generic, Request::new(crate::decode::netlink::CONTROL, 0, &question)).ok()?;
    let messages = answer.check().ok()?;
    let name = Attrs::parse(messages.first()?.body.get(4..)?).ok()?.get(FAMILY_NAME)?.to_vec();
    Some(String::from_utf8_lossy(name.strip_suffix(&[0]).unwrap_or(&name)).into_owned())
}

/// `ROUTE:42`: the protocol and the ID that the socket is bound to.
fn netlink(process: &Proc, inode: u64) -> Option<Vec<u8>> {
    let (protocol, id) = netlink_row(process, inode)?;
    let name = NETLINK.iter().find(|known| known.1 == protocol)?.0.strip_prefix("NETLINK_")?;
    (id != "0").then(|| format!("{name}:{id}").into_bytes())
}
fn netlink_row(process: &Proc, inode: u64) -> Option<(u64, String)> {
    let table = process.read("net/netlink").ok()?;
    let table = String::from_utf8_lossy(&table);
    let mut rows = table.lines().skip(1).map(|line| line.split_whitespace().collect::<Vec<_>>());
    let row = rows.find(|row| row.last().is_some_and(|last| last.parse() == Ok(inode)))?;
    Some((row.get(1)?.parse().ok()?, row.get(2)?.to_string()))
}

/// The name of the protocol of a socket, such as TCP or UNIX-STREAM.
fn socket_kind(link: &str) -> Vec<u8> {
    let mut kind = [0; 64];
    let length = bu_sys::xattr::path::get(link.as_ref(), false, b"system.sockprotoname", &mut kind).unwrap_or(0);
    kind[..length].split(|&byte| byte == 0).next().unwrap_or_default().to_vec()
}
