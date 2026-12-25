//! The processes and the files they hold, from proc(5).
use crate::{
    kernel,
    sockets::{self, Sockets},
};
use bu_proc::Proc;
use std::{
    collections::{HashMap, HashSet},
    fs::Metadata,
    io,
    os::unix::{
        ffi::OsStringExt,
        fs::{FileExt, MetadataExt},
    },
    path::PathBuf,
};

pub struct Task {
    pub pid: u32,
    pub tid: u32,
    pub command: Vec<u8>,
    pub uid: Option<u32>,
    pub kernel: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Assoc {
    Named(&'static str),
    Descriptor(u32),
}

/// What stat(2) says of the file.
pub struct Status {
    pub mode: u32,
    pub device: (u64, u64),
    pub own: (u64, u64),
    pub inode: u64,
    pub links: u64,
    pub uid: u32,
    pub size: u64,
}

/// Major and minor numbers in a dev_t, as in makedev(3).
fn numbers(dev: u64) -> (u64, u64) {
    if cfg!(target_os = "macos") {
        return (dev >> 24, dev & 0xff_ffff);
    }
    (((dev >> 8) & 0xfff) | ((dev >> 32) & 0xffff_f000), (dev & 0xff) | ((dev >> 12) & 0xffff_ff00))
}

impl From<Metadata> for Status {
    fn from(m: Metadata) -> Self {
        Self {
            mode: m.mode(),
            device: numbers(m.dev()),
            own: numbers(m.rdev()),
            inode: m.ino(),
            links: m.nlink(),
            uid: m.uid(),
            size: m.len(),
        }
    }
}

impl Status {
    /// The type of the file. An anonymous inode has none.
    pub fn kind(&self) -> &'static str {
        match self.mode & 0o170000 {
            0o010000 => "FIFO",
            0o020000 => "CHR",
            0o040000 => "DIR",
            0o060000 => "BLK",
            0o100000 => "REG",
            0o120000 => "LINK",
            0o140000 => "SOCK",
            _ => "UNKN",
        }
    }
}

pub struct Mapping {
    pub pages: u64,
    pub offset: u64,
}

/// One file as one process holds it.
pub struct Entry {
    /// Its place in the list of tasks.
    pub task: usize,
    pub assoc: Assoc,
    /// The name the kernel gives it, or None where the link cannot be read.
    pub name: Option<Vec<u8>>,
    /// Or the call that failed, and how.
    pub status: Result<Status, (&'static str, i32)>,
    pub mapping: Option<Mapping>,
    /// proc_pid_fdinfo(5), for a descriptor.
    pub info: Vec<u8>,
    /// What the descriptor or the mapping lets the process do.
    pub access: [bool; 3],
    /// Whether an eventpoll or a call that waits for descriptors has it.
    pub watched: bool,
    /// The protocol the kernel names for a socket.
    pub protocol: Vec<u8>,
    /// The socket itself, where the descriptor's record holds its addresses.
    pub socket: Option<sockets::Socket>,
    /// What it shares with the descriptors on the other end.
    object: Option<Object>,
}

impl Entry {
    /// The values of a key in its fdinfo record.
    pub fn values<'a>(&'a self, key: &'static str) -> impl Iterator<Item = &'a [u8]> {
        let lines = self.info.split(|&b| b == b'\n');
        lines.filter_map(move |line| Some(line.strip_prefix(key.as_bytes())?.strip_prefix(b":")?.trim_ascii()))
    }
    pub fn value(&self, key: &'static str) -> Option<&[u8]> {
        self.values(key).next()
    }
    pub fn number(&self, key: &'static str) -> Option<u64> {
        std::str::from_utf8(self.value(key)?).ok()?.parse().ok()
    }
    pub fn flags(&self) -> Option<u64> {
        u64::from_str_radix(std::str::from_utf8(self.value("flags")?).ok()?, 8).ok()
    }
    /// The descriptors that an eventpoll watches.
    pub fn watches(&self) -> impl Iterator<Item = u32> + '_ {
        self.values("tfd").filter_map(|value| text(value.split(u8::is_ascii_whitespace).next()?).parse().ok())
    }
    /// The class of an anonymous inode, such as eventfd.
    pub fn class(&self) -> Option<&[u8]> {
        let name = self.name.as_deref()?.strip_prefix(b"anon_inode:")?;
        Some(name.strip_prefix(b"[").and_then(|name| name.strip_suffix(b"]")).unwrap_or(name))
    }
    /// A namespace's type, where the name is `type:[inode]`.
    pub fn namespace(&self) -> Option<&[u8]> {
        const TYPES: [&[u8]; 8] = [b"cgroup", b"ipc", b"mnt", b"net", b"pid", b"time", b"user", b"uts"];
        let name = self.name.as_deref()?;
        let end = name.windows(2).position(|pair| pair == b":[")?;
        TYPES.into_iter().find(|kind| *kind == &name[..end])
    }
}

/// What a table of numbered names holds, such as proc_devices(5).
type Named = HashMap<u64, Vec<u8>>;

/// What the system says of its devices and file systems.
#[derive(Default)]
pub struct Devices {
    pub character: Named,
    pub block: Named,
    pub misc: Named,
    pub partitions: HashMap<(u64, u64), Vec<u8>>,
    /// The type of the file system on a device without a driver, by its
    /// numbers in proc_pid_mountinfo(5).
    pub systems: HashMap<(u64, u64), Vec<u8>>,
    /// The device of the devpts(5) that a mount namespace has at /dev/pts.
    terminals: Option<(u64, u64)>,
}

fn text(word: &[u8]) -> &str {
    std::str::from_utf8(word).unwrap_or_default()
}
fn pair(word: &[u8]) -> Option<(u64, u64)> {
    let (major, minor) = text(word).split_once(':')?;
    Some((major.parse().ok()?, minor.parse().ok()?))
}

impl Devices {
    fn new(proc: &Proc) -> Self {
        let mut found = Self::default();
        let read = |name: &str| proc.read(name).unwrap_or_default();
        let words = |line: &[u8]| -> Vec<Vec<u8>> {
            line.split(u8::is_ascii_whitespace).filter(|word| !word.is_empty()).map(<[u8]>::to_vec).collect()
        };
        let mut block = false;
        for line in read("devices").split(|&b| b == b'\n') {
            block |= line.starts_with(b"Block devices:");
            if let [number, name] = &words(line)[..] {
                if let Ok(number) = text(number).parse() {
                    let table = if block { &mut found.block } else { &mut found.character };
                    table.entry(number).or_insert_with(|| name.clone());
                }
            }
        }
        for line in read("misc").split(|&b| b == b'\n') {
            if let [number, name] = &words(line)[..] {
                if let Ok(number) = text(number).parse() {
                    found.misc.insert(number, name.clone());
                }
            }
        }
        for line in read("partitions").split(|&b| b == b'\n') {
            if let [major, minor, _, name] = &words(line)[..] {
                if let (Ok(major), Ok(minor)) = (text(major).parse(), text(minor).parse()) {
                    found.partitions.insert((major, minor), name.clone());
                }
            }
        }
        found
    }
    fn mounts(&mut self, table: &[u8]) {
        self.terminals = None;
        for line in table.split(|&b| b == b'\n') {
            let words: Vec<&[u8]> = line.split(|&b| b == b' ').collect();
            let kind = words.iter().position(|word| *word == b"-").and_then(|dash| words.get(dash + 1));
            let (Some(device), Some(kind)) = (words.get(2).and_then(|word| pair(word)), kind) else { continue };
            self.systems.entry(device).or_insert_with(|| kind.to_vec());
            if words[4] == b"/dev/pts" {
                self.terminals = Some(device);
            }
        }
    }
}

/// What descriptors on the same object have in common.
#[derive(Clone, PartialEq, Eq, Hash)]
enum Object {
    /// A pipe, a named pipe, or a message queue.
    File((u64, u64), u64),
    Event(u64),
    /// The two sides of a pseudoterminal: the file system, and the number.
    Master(Option<(u64, u64)>, u64),
    Terminal(Option<(u64, u64)>, u64),
    Unix(u64),
}

/// What to read, beside the files themselves.
pub struct Wanted {
    pub threads: bool,
    /// Whether a call waits for the descriptors.
    pub watched: bool,
    pub sockets: bool,
}

pub struct Files {
    pub tasks: Vec<Task>,
    pub entries: Vec<Entry>,
    pub devices: Devices,
    pub sockets: Sockets,
    /// The descriptors on each object, by their place in the entries.
    holders: HashMap<Object, Vec<usize>>,
}

/// The files of a process by the names that proc(5) has for them.
const LINKS: [(&str, &str); 3] = [("exe", "exe"), ("cwd", "cwd"), ("root", "rtd")];
const NAMESPACES: [(&str, &str); 10] = [
    ("cgroup", "cgroup"),
    ("ipc", "ipc"),
    ("mnt", "mnt"),
    ("net", "net"),
    ("pid", "pid"),
    ("pid_for_children", "pid4c"),
    ("time", "time"),
    ("time_for_children", "time4c"),
    ("user", "user"),
    ("uts", "uts"),
];

fn code(error: &io::Error) -> i32 {
    error.raw_os_error().unwrap_or(match error.kind() {
        io::ErrorKind::PermissionDenied => 13,
        _ => 2,
    })
}

fn entry(task: usize, assoc: Assoc, link: io::Result<PathBuf>, status: impl FnOnce() -> io::Result<Metadata>) -> Entry {
    let (name, status) = match link {
        Ok(name) => {
            (Some(name.into_os_string().into_vec()), status().map(Status::from).map_err(|e| ("stat", code(&e))))
        }
        Err(e) => (None, Err(("readlink", code(&e)))),
    };
    Entry {
        task,
        assoc,
        name,
        status,
        mapping: None,
        info: Vec::new(),
        access: [false; 3],
        watched: false,
        protocol: Vec::new(),
        socket: None,
        object: None,
    }
}

/// The status of a pipe or a socket, where only its name is known.
fn nameless(name: &std::path::Path) -> Option<Status> {
    let name = name.to_str()?;
    let (mode, rest) = match name.strip_prefix("pipe:[") {
        Some(rest) => (0o010000, rest),
        None => (0o140000, name.strip_prefix("socket:[")?),
    };
    let inode = rest.strip_suffix(']')?.parse().ok()?;
    Some(Status { mode, device: (0, 0), own: (0, 0), inode, links: 1, uid: 0, size: 0 })
}

/// proc_pid_maps(5) writes a newline in a name as \012.
fn unescaped(name: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(name.len());
    let mut rest = name;
    while let Some(&b) = rest.first() {
        let newline = rest.starts_with(b"\\012");
        out.push(if newline { b'\n' } else { b });
        rest = &rest[if newline { 4 } else { 1 }..];
    }
    out
}

/// The descriptors that a system call waits for: poll(2), ppoll(2),
/// select(2), and pselect(2). proc_pid_syscall(5) gives the call and its
/// arguments, and proc_pid_mem(5) what they point to.
fn waited(proc: &Proc, base: &str) -> HashSet<u32> {
    // The numbers of the calls that take a list, and of those that take sets.
    const CALLS: [&[u64]; 2] = if cfg!(target_arch = "x86_64") { [&[7, 271], &[23, 270]] } else { [&[73], &[72]] };
    const MOST: usize = 1 << 16;
    let mut found = HashSet::new();
    let line = proc.read(format!("{base}/syscall")).unwrap_or_default();
    let mut words = text(&line).split_ascii_whitespace();
    let Some(call) = words.next().and_then(|word| word.parse().ok()) else { return found };
    if !CALLS.concat().contains(&call) {
        return found;
    }
    let args: Vec<u64> = words.map_while(|word| u64::from_str_radix(word.trim_start_matches("0x"), 16).ok()).collect();
    let (&[first, second, ..], Ok(memory)) = (&args[..], std::fs::File::open(proc.procfs().join(base).join("mem")))
    else {
        return found;
    };
    let read = |at: u64, len: usize| {
        let mut data = vec![0; len];
        memory.read_exact_at(&mut data, at).is_ok().then_some(data)
    };
    if CALLS[0].contains(&call) {
        // struct pollfd: a descriptor, and two short sets of events.
        let list = read(first, 8 * (second as usize).min(MOST)).unwrap_or_default();
        let numbers = list.chunks_exact(8).map(|poll| i32::from_ne_bytes([poll[0], poll[1], poll[2], poll[3]]));
        found.extend(numbers.filter_map(|fd| u32::try_from(fd).ok()));
    } else {
        // An fd_set is a row of long words.
        let count = (first as u32 as usize).min(MOST);
        for &set in args.iter().skip(1).take(3).filter(|&&set| set != 0) {
            let bytes = read(set, count.div_ceil(64) * 8).unwrap_or_default();
            let watched = |n: &usize| {
                let word = &bytes[n / 64 * 8..][..8];
                u64::from_ne_bytes(word.try_into().unwrap_or_default()) >> (n % 64) & 1 == 1
            };
            found.extend((0..count.min(bytes.len() * 8)).filter(watched).map(|n| n as u32));
        }
    }
    found
}

/// Leave out what a thread shares with the process, whose files are listed
/// first: always its memory, and mostly its directories and descriptors. It is
/// taken to share those that are the same.
fn apart(mut list: Vec<Entry>, leader: &[Entry]) -> Vec<Entry> {
    let same = |entry: &Entry| {
        let inode = |entry: &Entry| entry.status.as_ref().ok().map(|status| (status.device, status.inode));
        let alike = |other: &&Entry| other.assoc == entry.assoc && other.name == entry.name;
        entry.name.is_some() && leader.iter().find(alike).is_some_and(|other| inode(other) == inode(entry))
    };
    let descriptor = |entry: &&Entry| matches!(entry.assoc, Assoc::Descriptor(_));
    let count = leader.iter().filter(descriptor).count();
    let table = list.iter().filter(descriptor).count() == count && list.iter().filter(descriptor).all(same);
    let directories = [Assoc::Named("cwd"), Assoc::Named("rtd")];
    let shared = list.iter().filter(|entry| directories.contains(&entry.assoc)).all(same);
    list.retain(|entry| match entry.assoc {
        Assoc::Descriptor(_) => !table,
        assoc => !(entry.mapping.is_some() || shared && directories.contains(&assoc)),
    });
    list
}

/// The files that a task holds, in the order of the listing.
fn files(proc: &Proc, task: usize, held: &Task, wanted: &Wanted) -> Vec<Entry> {
    let pid = held.pid;
    let base = if held.tid == pid || proc.native() { pid.to_string() } else { format!("{pid}/task/{}", held.tid) };
    let mut list = Vec::new();
    let link = |path: String, assoc| entry(task, assoc, proc.read_link(&path), || proc.metadata(&path));
    list.extend(LINKS.map(|(name, assoc)| link(format!("{base}/{name}"), Assoc::Named(assoc))));
    if !proc.native() {
        list.extend(NAMESPACES.map(|(name, assoc)| {
            let mut entry = link(format!("{base}/ns/{name}"), Assoc::Named(assoc));
            // Without the right to read the links, util-linux shows the
            // directory they are in.
            if entry.name.is_none() {
                entry.status = match proc.metadata(format!("{base}/ns")) {
                    Ok(directory) => Ok(directory.into()),
                    Err(e) => Err(("stat", code(&e))),
                };
            }
            entry
        }));
    }
    // macOS gives one mapping per call, which for every process takes seconds.
    let maps = if cfg!(target_os = "macos") && proc.native() { Vec::new() } else { proc.maps(pid).unwrap_or_default() };
    let page = proc.page();
    // Reading map_files takes a right that reading the names does not. A file
    // that still has its name can be found by it.
    let mut refused = false;
    for map in maps.into_iter().filter(|map| map.inode != 0) {
        let shared = map.permissions.get(3) == Some(&b's');
        let name = unescaped(&map.path);
        let gone = name.ends_with(b" (deleted)");
        let mut status = || {
            if refused && !gone {
                return std::fs::metadata(PathBuf::from(std::ffi::OsString::from_vec(name.clone())));
            }
            let file = proc.metadata(format!("{pid}/map_files/{:x}-{:x}", map.start, map.end));
            refused |= file.is_err();
            match file {
                Err(_) if !gone => std::fs::metadata(PathBuf::from(std::ffi::OsString::from_vec(name.clone()))),
                file => file,
            }
        };
        let status = status().map(Status::from).map_err(|e| ("stat", code(&e)));
        let is = |at: usize, letter: u8| map.permissions.get(at) == Some(&letter);
        list.push(Entry {
            name: Some(name),
            status,
            mapping: Some(Mapping { pages: (map.end - map.start) / page, offset: map.offset }),
            access: [is(0, b'r'), is(1, b'w'), is(2, b'x')],
            ..entry(task, Assoc::Named(if shared { "shm" } else { "mem" }), Ok(PathBuf::new()), || {
                Err(io::ErrorKind::NotFound.into())
            })
        });
    }
    let first = list.len();
    if proc.native() {
        for (fd, open) in proc.open_files(pid).unwrap_or_default() {
            let status = open.metadata.map(Status::from).or_else(|| nameless(&open.path));
            let mut entry =
                entry(task, Assoc::Descriptor(fd), Ok(open.path), || Err(io::ErrorKind::PermissionDenied.into()));
            if let Some(status) = status {
                entry.status = Ok(status);
            }
            entry.info = open.info.unwrap_or_default();
            entry.socket = open.internet.map(sockets::Socket::from);
            list.push(entry);
        }
    } else {
        let names = proc.entries(format!("{base}/fd")).unwrap_or_default();
        let mut numbers: Vec<u32> = names.iter().filter_map(|name| name.to_str()?.parse().ok()).collect();
        numbers.sort_unstable();
        for fd in numbers {
            let path = format!("{base}/fd/{fd}");
            let mut entry = link(path.clone(), Assoc::Descriptor(fd));
            // Closed since the directory was read.
            if matches!(entry.status, Err((_, 2))) {
                continue;
            }
            entry.info = proc.record(format!("{base}/fdinfo/{fd}")).unwrap_or_default();
            if matches!(&entry.status, Ok(status) if status.kind() == "SOCK") {
                entry.protocol = protocol(&proc.procfs().join(path));
            }
            list.push(entry);
        }
    }
    let mut watched = if wanted.watched && !proc.native() { waited(proc, &base) } else { HashSet::new() };
    for entry in &list[first..] {
        watched.extend(entry.watches());
    }
    for entry in &mut list[first..] {
        if let Some(flags) = entry.flags().filter(|flags| flags & kernel::PATH == 0) {
            entry.access = [flags & 3 != 1, flags & 3 != 0, false];
        }
        entry.watched = matches!(entry.assoc, Assoc::Descriptor(fd) if watched.contains(&fd));
    }
    list
}

/// The name of a socket's protocol, which the kernel gives as an attribute.
fn protocol(path: &std::path::Path) -> Vec<u8> {
    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    {
        let mut name = [0; 64];
        let len = bu_sys::xattr::path::get(path, false, b"system.sockprotoname", &mut name).unwrap_or(0);
        name[..len].split(|&b| b == 0).next().unwrap_or_default().to_vec()
    }
    #[cfg(not(any(target_os = "linux", target_os = "breenix")))]
    {
        let _ = path;
        Vec::new()
    }
}

impl Files {
    /// The files of the processes with these IDs, or of every process.
    pub fn collect(proc: &Proc, pids: &[u32], wanted: &Wanted) -> io::Result<Self> {
        let processes = match pids {
            [] => proc.select(|_| true)?,
            pids => pids.iter().filter_map(|&pid| proc.stat(pid).ok()).collect(),
        };
        let mut found = Self {
            tasks: Vec::new(),
            entries: Vec::new(),
            devices: Devices::new(proc),
            sockets: Sockets::default(),
            holders: HashMap::new(),
        };
        let own = proc.read_link("self/ns/net").ok();
        let mut networks = HashSet::new();
        let mut mounts = HashMap::new();
        for process in processes {
            const KERNEL_THREAD: i128 = 0x200000;
            let pid = process.pid;
            let kernel = !proc.native() && process.field(9).is_some_and(|flags| flags & KERNEL_THREAD != 0);
            // util-linux lists the threads of the kernel only as threads.
            if kernel && !wanted.threads {
                continue;
            }
            let threads = if wanted.threads { proc.tasks(pid).unwrap_or_default() } else { vec![pid] };
            let first = found.entries.len();
            for tid in threads {
                let command = match tid == pid || proc.native() {
                    true => process.comm.clone(),
                    false => match proc.task_stat(pid, tid) {
                        Ok(stat) => stat.comm,
                        Err(_) => continue,
                    },
                };
                let place = found.tasks.len();
                let task = Task { pid, tid, command, uid: effective(proc, pid, tid), kernel };
                let list = files(proc, place, &task, wanted);
                let list = if tid == pid { list } else { apart(list, &found.entries[first..]) };
                found.tasks.push(task);
                let name = |assoc| {
                    let named = list.iter().find(|entry| entry.assoc == Assoc::Named(assoc));
                    named.and_then(|entry| Some((entry.name.clone()?, entry.status.as_ref().ok()?.inode)))
                };
                let space = name("mnt").map(|(name, _)| name);
                let terminals = *mounts.entry(space).or_insert_with(|| {
                    found.devices.mounts(&proc.read(format!("{pid}/mountinfo")).unwrap_or_default());
                    found.devices.terminals
                });
                let network = name("net");
                if wanted.sockets && networks.insert(network.clone()) {
                    let own = match (&network, &own) {
                        (Some((name, _)), Some(own)) => own.as_os_str().as_encoded_bytes() == name,
                        _ => own.is_none(),
                    };
                    // Without its links, a process's descriptors are out of
                    // reach as well.
                    if network.is_some() || own {
                        found.sockets.load(proc, pid, network.map_or(0, |(_, inode)| inode), own);
                    }
                }
                for mut entry in list {
                    entry.object = found.object(&entry, terminals);
                    if let Some(object) = &entry.object {
                        found.holders.entry(object.clone()).or_default().push(found.entries.len());
                    }
                    found.entries.push(entry);
                }
            }
        }
        Ok(found)
    }

    /// What a descriptor shares with those on the other end.
    fn object(&self, entry: &Entry, terminals: Option<(u64, u64)>) -> Option<Object> {
        let (Assoc::Descriptor(_), Ok(status)) = (entry.assoc, &entry.status) else { return None };
        let system = Some(status.device);
        match status.kind() {
            "FIFO" => Some(Object::File(status.device, status.inode)),
            "SOCK" => Some(Object::Unix(status.inode)),
            "REG" if self.devices.systems.get(&status.device).is_some_and(|kind| kind == b"mqueue") => {
                Some(Object::File(status.device, status.inode))
            }
            // The master side is 5,2, on a file system of any kind, and the
            // terminals have the majors from 136.
            "CHR" => match status.own {
                (5, 2) => {
                    let pts = self.devices.systems.get(&status.device).is_some_and(|kind| kind == b"devpts");
                    Some(Object::Master(if pts { system } else { terminals }, entry.number("tty-index")?))
                }
                (major @ 136..=143, minor) => Some(Object::Terminal(system, (major - 136) * 256 + minor)),
                _ => None,
            },
            _ => entry.number("eventfd-id").map(Object::Event),
        }
    }

    /// The descriptors on the other ends of this one's object.
    pub fn others(&self, at: usize) -> Vec<usize> {
        let entry = &self.entries[at];
        let Some(object) = &entry.object else { return Vec::new() };
        let object = match object {
            Object::Master(system, n) => Object::Terminal(*system, *n),
            Object::Terminal(system, n) => Object::Master(*system, *n),
            Object::Unix(inode) => match self.sockets.found.get(inode).map(|socket| &socket.detail) {
                Some(sockets::Detail::Unix { peer: Some(peer), .. }) => Object::Unix(*peer),
                _ => return Vec::new(),
            },
            object => object.clone(),
        };
        let holders = self.holders.get(&object).map_or(&[][..], Vec::as_slice);
        let same = |other: &Entry| other.task == entry.task && other.assoc == entry.assoc;
        holders.iter().copied().filter(|&other| !same(&self.entries[other])).collect()
    }
}

/// The effective user ID in proc_pid_status(5).
fn effective(proc: &Proc, pid: u32, tid: u32) -> Option<u32> {
    let thread = if tid == pid || proc.native() { String::new() } else { format!("task/{tid}/") };
    let status = proc.record(format!("{pid}/{thread}status")).ok()?;
    // Breenix writes a newline in a command as it is, before the user.
    let line = status.rsplit(|&b| b == b'\n').find_map(|line| line.strip_prefix(b"Uid:"))?;
    text(line).split_ascii_whitespace().nth(1)?.parse().ok()
}
