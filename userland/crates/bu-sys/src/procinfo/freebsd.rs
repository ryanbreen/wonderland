//! FreeBSD backend. sysctl(3) publishes each process, its threads,
//! descriptors, and mappings under kern.proc, and memory, processor time, and
//! devices under names of their own. The layouts of kinfo_proc, kinfo_file,
//! kinfo_vmentry, vmtotal, and devstat are the libc crate's. It leaves the
//! part of kinfo_file that differs by type opaque, so the offsets there come
//! from observation on FreeBSD 15.2, with files, pipes, and sockets that std
//! describes. The tests repeat the comparison.
use super::{Counters, Descriptor, Internet, Region, Strings, Task, Thread, Used};
use crate::sysctl::{self, named, number, u16_at, u32_at, u64_at};
use std::{
    collections::HashMap,
    ffi::{c_char, CStr},
    io,
    mem::size_of,
    net::{Ipv6Addr, SocketAddr, SocketAddrV4},
    os::fd::BorrowedFd,
};

// sysctl(3) names: CTL_KERN, KERN_PROC, and what to list.
const KERN_PROC: [i32; 2] = [1, 14];
const PID: i32 = 1;
const ARGS: i32 = 7;
const PROC: i32 = 8;
const PATHNAME: i32 = 12;
const INC_THREAD: i32 = 0x10;
const VMMAP: i32 = 32;
const FILEDESC: i32 = 33;
const ENV: i32 = 35;

/// struct kinfo_proc on a 64-bit host.
#[repr(C)]
#[derive(Clone, Copy)]
struct Process {
    size: i32,
    layout: i32,
    addresses: [u64; 8],
    pid: i32,
    ppid: i32,
    pgid: i32,
    tpgid: i32,
    sid: i32,
    tsid: i32,
    job_control: [u16; 2],
    old_terminal: u32,
    signals: [[u32; 4]; 4],
    uid: u32,
    ruid: u32,
    svuid: u32,
    rgid: u32,
    svgid: u32,
    group_count: [u16; 2],
    groups: [u32; 16],
    virtual_bytes: u64,
    /// Pages.
    resident: u64,
    sizes: [u64; 4],
    exit: [u16; 2],
    estimates: [u32; 5],
    /// Microseconds on a processor.
    runtime: u64,
    start: [i64; 2],
    children: [i64; 2],
    flags: [i64; 2],
    trace: i32,
    state: u8,
    nice: i8,
    queue: [u8; 4],
    thread_name: [u8; 17],
    wait_message: [u8; 9],
    login: [u8; 18],
    lock_name: [u8; 9],
    comm: [u8; 20],
    emulation: [u8; 17],
    login_class: [u8; 18],
    more_thread_name: [u8; 4],
    spare_text: [u8; 46],
    spare_numbers: [i32; 2],
    terminal: u64,
    processors: [i32; 2],
    others: [i32; 5],
    threads: i32,
    tid: i32,
    priority: [u8; 4],
    /// struct rusage: user and system time, then 14 counters.
    usage: [i64; 18],
    child_usage: [i64; 18],
    kernel: [u64; 10],
    spare_longs: [i64; 12],
    thread_flags: [i64; 2],
}
const _: () = assert!(size_of::<Process>() == 1088);

/// kern.proc.WHAT for one process, or for all with 0. A process that is gone
/// reads as missing.
fn table(what: i32, pid: u32) -> io::Result<Vec<u8>> {
    const ESRCH: i32 = 3;
    sysctl::read(&[KERN_PROC[0], KERN_PROC[1], what, pid as i32]).map_err(|e| {
        if e.raw_os_error() == Some(ESRCH) {
            io::ErrorKind::NotFound.into()
        } else {
            e
        }
    })
}

fn processes(what: i32, pid: u32) -> io::Result<Vec<Process>> {
    table(what, pid)?
        .chunks_exact(size_of::<Process>())
        .map(|record| {
            // SAFETY: the chunk holds one whole record, and its fields are
            // integers and byte arrays. The read needs no alignment.
            let p = unsafe { record.as_ptr().cast::<Process>().read_unaligned() };
            if p.size as usize != size_of::<Process>() {
                return Err(io::ErrorKind::InvalidData.into());
            }
            Ok(p)
        })
        .collect()
}

fn text(bytes: &[u8]) -> Vec<u8> {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    bytes[..end].to_vec()
}

/// A process or thread name as proc_pid_comm(5) has it, of at most 15 bytes.
/// FreeBSD keeps 19, and a reader could not tell that such a name was cut.
fn command(bytes: &[u8]) -> Vec<u8> {
    let mut name = text(bytes);
    name.truncate(15);
    name
}

fn page_size() -> io::Result<u64> {
    number(c"hw.pagesize")
}

/// The PIDs of the process table, ascending.
pub fn pids() -> io::Result<Vec<u32>> {
    let mut pids: Vec<u32> = processes(PROC, 0)?.iter().map(|p| p.pid as u32).collect();
    pids.sort_unstable();
    pids.dedup();
    Ok(pids)
}

fn state(p: &Process) -> u8 {
    // The kernel's idle process runs whenever nothing else does. Linux shows
    // its own idle threads as I.
    if p.ppid == 0 && p.virtual_bytes == 0 && text(&p.comm) == b"idle" {
        return b'I';
    }
    // SRUN, SSTOP, SZOMB, and SLOCK. SIDL, SSLEEP, and SWAIT all sleep.
    match p.state {
        2 => b'R',
        4 => b'T',
        5 => b'Z',
        7 => b'D',
        _ => b'S',
    }
}

/// User and system time. The kernel's own threads keep only a total.
fn times(p: &Process) -> (u64, u64) {
    let ns = |at: usize| (p.usage[at] * 1_000_000_000 + p.usage[at + 1] * 1000).max(0) as u64;
    match (ns(0), ns(2)) {
        (0, 0) => (0, p.runtime * 1000),
        both => both,
    }
}

pub fn task(pid: u32) -> io::Result<Task> {
    let list = processes(PID, pid)?;
    let p = list.first().ok_or(io::ErrorKind::NotFound)?;
    let (user_ns, system_ns) = times(p);
    Ok(Task {
        pid: p.pid as u32,
        ppid: p.ppid as u32,
        pgid: p.pgid as u32,
        sid: p.sid as u32,
        uid: [p.ruid, p.uid, p.svuid],
        // The first group is the effective one.
        gid: [p.rgid, p.groups[0], p.svgid],
        comm: command(&p.comm),
        state: state(p),
        // Split as proc_pid_stat(5) joins them, so its field holds the whole
        // device number. NODEV is all ones.
        terminal: u32::try_from(p.terminal)
            .ok()
            .map(|d| ((d >> 8) & 0xfff, (d & 0xff) | ((d >> 12) & 0xfff00))),
        terminal_group: p.tpgid as u32,
        nice: p.nice.into(),
        start: (p.start[0].max(0) as u64, p.start[1].max(0) as u64),
        counters: Some(Counters {
            user_ns,
            system_ns,
            virtual_bytes: p.virtual_bytes,
            resident_bytes: p.resident * page_size()?,
            // ru_minflt and ru_majflt.
            faults: p.usage[8] as u64,
            pageins: p.usage[9] as u64,
            threads: p.threads as u32,
        }),
    })
}

/// The IDs of a process's threads, as thr_self(2) reports them.
pub fn thread_ids(pid: u32) -> io::Result<Vec<u64>> {
    let mut ids: Vec<u64> = processes(PID | INC_THREAD, pid)?
        .iter()
        .map(|p| p.tid as u64)
        .collect();
    ids.sort_unstable();
    Ok(ids)
}

pub fn thread(pid: u32, id: u64) -> io::Result<Thread> {
    let list = processes(PID | INC_THREAD, pid)?;
    let p = list
        .iter()
        .find(|p| p.tid as u64 == id)
        .ok_or(io::ErrorKind::NotFound)?;
    let (user_ns, system_ns) = times(p);
    Ok(Thread {
        id,
        user_ns,
        system_ns,
        state: state(p),
        name: command(&p.thread_name),
    })
}

fn strings(data: &[u8]) -> Strings {
    let data = data.strip_suffix(&[0]).unwrap_or(data);
    if data.is_empty() {
        return Strings::new();
    }
    data.split(|&b| b == 0).map(<[u8]>::to_vec).collect()
}

pub fn arguments(pid: u32) -> io::Result<Strings> {
    Ok(strings(&table(ARGS, pid)?))
}

pub fn environment(pid: u32) -> io::Result<Strings> {
    Ok(strings(&table(ENV, pid)?))
}

/// The path of the program. The kernel's own processes have none.
pub fn executable(pid: u32) -> io::Result<Vec<u8>> {
    let path = text(&table(PATHNAME, pid)?);
    if path.is_empty() {
        return Err(io::ErrorKind::NotFound.into());
    }
    Ok(path)
}

/// The records of a table whose records each begin with their size.
fn records(table: &[u8]) -> impl Iterator<Item = &[u8]> {
    let mut rest = table;
    std::iter::from_fn(move || {
        let size = u32_at(rest, 0) as usize;
        if size < 4 || size > rest.len() {
            return None;
        }
        let (record, tail) = rest.split_at(size);
        rest = tail;
        Some(record)
    })
}

/// struct kinfo_file: its type, descriptor, flags, offset, and path. Between
/// them is a part for each type, whose offsets were observed. A file keeps
/// its device and inode there, a pipe the addresses of both ends, and a
/// socket its family, type, protocol, addresses, and control block.
mod file {
    pub const KIND: usize = 4;
    pub const FD: usize = 8;
    pub const FLAGS: usize = 16;
    pub const OFFSET: usize = 24;
    pub const FAMILY: usize = 36;
    pub const PROTOCOL: usize = 44;
    pub const LOCAL: usize = 48;
    pub const PEER: usize = 176;
    pub const DEVICE: usize = 288;
    pub const INODE: usize = 304;
    pub const ENDS: [usize; 2] = [304, 312];
    pub const BLOCK: usize = 304;
    pub const PATH: usize = 368;
    // What a negative descriptor stands for.
    pub const CWD: i32 = -1;
    pub const ROOT: i32 = -2;
}

/// Current and root directories. An unset root is the file system root.
pub fn directories(pid: u32) -> io::Result<(Vec<u8>, Vec<u8>)> {
    let data = table(FILEDESC, pid)?;
    let find = |fd: i32| {
        records(&data)
            .find(|r| u32_at(r, file::FD) as i32 == fd)
            .and_then(|r| r.get(file::PATH..))
            .map(text)
    };
    // A zombie or a process of the kernel has no directories.
    let cwd = find(file::CWD).ok_or(io::ErrorKind::NotFound)?;
    Ok((cwd, find(file::ROOT).unwrap_or_else(|| b"/".to_vec())))
}

/// The device and the inode of a file that a process uses, as the kernel has them. Its name
/// can lead to another file by now.
pub fn identity(pid: u32, used: Used) -> io::Result<(u64, u64)> {
    let missing = || io::Error::from(io::ErrorKind::NotFound);
    let fd = match used {
        Used::Directory => file::CWD,
        Used::Root => file::ROOT,
        Used::Program => {
            let path = executable(pid)?;
            let regions = regions(pid)?;
            let program = regions.iter().find(|r| r.path == path);
            return program.map(|r| (r.device, r.inode)).ok_or_else(missing);
        }
    };
    let data = table(FILEDESC, pid)?;
    let r = records(&data).find(|r| u32_at(r, file::FD) as i32 == fd).ok_or_else(missing)?;
    Ok((u64_at(r, file::DEVICE), u64_at(r, file::INODE)))
}

const AF_INET: u32 = 2;
const AF_INET6: u32 = 28;
const TCP: i32 = 6;
const UDP: i32 = 17;

/// The number that stands for a socket where Linux has an inode: its control
/// block's address without the bits that alignment keeps at 0. It fits in 32
/// bits, and two sockets share one only 256 GiB of kernel memory apart.
fn handle(block: u64) -> u64 {
    u64::from((block >> 6) as u32)
}

fn descriptor_of(r: &[u8], states: &HashMap<u64, i32>) -> Descriptor {
    let mut d = Descriptor {
        fd: u32_at(r, file::FD) as i32,
        kind: match u32_at(r, file::KIND) {
            2 => "socket",
            3 => "pipe",
            5 => "kqueue",
            7 => "mqueue",
            8 => "shm",
            9 => "sem",
            11 => "procdesc",
            13 => "eventfd",
            _ => "unknown",
        },
        path: r.get(file::PATH..).map(text).unwrap_or_default(),
        device: 0,
        inode: 0,
        offset: u64_at(r, file::OFFSET) as i64,
        flags: u32_at(r, file::FLAGS),
        handle: 0,
        internet: None,
    };
    match d.kind {
        // Both ends of a pipe show the same number.
        "pipe" => d.handle = file::ENDS.map(|at| u64_at(r, at)).into_iter().min().unwrap(),
        "socket" => {
            d.handle = handle(u64_at(r, file::BLOCK));
            d.inode = d.handle;
            let protocol = u32_at(r, file::PROTOCOL) as i32;
            // struct sockaddr_in: length, family, port, and address, the last
            // two in network order.
            let address = |at: usize| {
                let [port, a, b] = [2, 4, 6].map(|n| u16_at(r, at + n).to_ne_bytes());
                SocketAddrV4::new([a[0], a[1], b[0], b[1]].into(), u16::from_be_bytes(port))
            };
            if u32_at(r, file::FAMILY) == AF_INET && matches!(protocol, TCP | UDP) {
                d.internet = Some(Internet {
                    protocol,
                    local: address(file::LOCAL),
                    peer: address(file::PEER),
                    state: states.get(&d.handle).copied().unwrap_or(0),
                })
            }
        }
        _ if d.path.starts_with(b"/") => {
            d.kind = "vnode";
            d.device = u64_at(r, file::DEVICE);
            d.inode = u64_at(r, file::INODE);
        }
        _ => (),
    }
    d
}

fn matching(pid: u32, wanted: impl Fn(i32) -> bool) -> io::Result<Vec<Descriptor>> {
    let data = table(FILEDESC, pid)?;
    let list: Vec<&[u8]> = records(&data)
        .filter(|r| {
            let fd = u32_at(r, file::FD) as i32;
            fd >= 0 && wanted(fd)
        })
        .collect();
    // A descriptor's record has no TCP state. The table of sockets has.
    let tcp = |r: &&[u8]| {
        u32_at(r, file::KIND) == 2
            && u32_at(r, file::FAMILY) == AF_INET
            && u32_at(r, file::PROTOCOL) as i32 == TCP
    };
    let mut states = HashMap::new();
    if list.iter().any(tcp) {
        states.extend(internet_sockets(true)?.iter().map(|s| (s.handle, s.state)));
    }
    Ok(list.iter().map(|r| descriptor_of(r, &states)).collect())
}

pub fn descriptors(pid: u32) -> io::Result<Vec<Descriptor>> {
    matching(pid, |_| true)
}

pub fn descriptor(pid: u32, fd: i32) -> io::Result<Descriptor> {
    matching(pid, |n| n == fd)?
        .pop()
        .ok_or_else(|| io::ErrorKind::NotFound.into())
}

/// struct kinfo_vmentry.
pub fn regions(pid: u32) -> io::Result<Vec<Region>> {
    const VNODE: u32 = 2;
    const DEVICE: u32 = 4;
    const COPY_ON_WRITE: u32 = 1;
    Ok(records(&table(VMMAP, pid)?)
        .map(|r| Region {
            start: u64_at(r, 8),
            end: u64_at(r, 16),
            protection: u32_at(r, 56),
            // An entry says whether it copies on write, not whether another
            // process maps the same memory. Only files and devices tell.
            shared: matches!(u32_at(r, 4), VNODE | DEVICE) && u32_at(r, 44) & COPY_ON_WRITE == 0,
            offset: u64_at(r, 24),
            device: u64_at(r, 88),
            inode: u64_at(r, 32),
            path: r.get(136..).map(text).unwrap_or_default(),
        })
        .collect())
}

/// A TCP or UDP socket of either IP version. A TCP state is numbered as in
/// [`Internet`].
pub struct InternetSocket {
    pub version6: bool,
    pub local: SocketAddr,
    pub peer: SocketAddr,
    pub state: i32,
    /// Bytes to read and to send. For a listening socket, the connections to
    /// accept and how many may wait.
    pub received: u32,
    pub sent: u32,
    pub uid: u32,
    /// The number its descriptors carry.
    pub handle: u64,
}

/// net.inet.tcp.pcblist and net.inet.udp.pcblist: a header, then the control
/// blocks, then the header again. Each begins with its size. The offsets come
/// from observation on FreeBSD 15.2, with sockets whose addresses std reports
/// and queues and states that netstat(1) shows.
pub fn internet_sockets(tcp: bool) -> io::Result<Vec<InternetSocket>> {
    const LISTEN: i32 = 1;
    let (name, start) = if tcp {
        (c"net.inet.tcp.pcblist", 8)
    } else {
        (c"net.inet.udp.pcblist", 0)
    };
    let data = named(name)?;
    let header = u32_at(&data, 0) as usize;
    let mut list = Vec::new();
    for r in records(&data).skip(1).take_while(|r| r.len() != header) {
        let state = if tcp { u32_at(r, 568) as i32 } else { 0 };
        // Every record has the UDP layout, after a second size for TCP.
        let r = &r[start..];
        let port = |at| u16::from_be(u16_at(r, at));
        // The flags at 392 tell IPv4 (1) from IPv6 (2). An IPv6 socket can
        // talk IPv4, whose address is in the last of the four words.
        let version6 = u32_at(r, 108) == AF_INET6;
        let v4 = u32_at(r, 392) & 3 == 1;
        let address = |at: usize, port: u16| -> SocketAddr {
            let mut bytes = [0; 16];
            if let Some(b) = r.get(at..at + 16) {
                bytes.copy_from_slice(b);
            }
            let [.., a, b, c, d] = bytes;
            match (version6, v4) {
                (false, _) => ([a, b, c, d], port).into(),
                (true, true) => {
                    let mapped: Ipv6Addr = std::net::Ipv4Addr::new(a, b, c, d).to_ipv6_mapped();
                    (mapped, port).into()
                }
                (true, false) => (bytes, port).into(),
            }
        };
        let queues = if tcp && state == LISTEN {
            [112, 120]
        } else {
            [176, 212]
        };
        list.push(InternetSocket {
            version6,
            local: address(272, port(254)),
            peer: address(256, port(252)),
            state,
            received: u32_at(r, queues[0]),
            sent: u32_at(r, queues[1]),
            uid: u32_at(r, 128),
            handle: handle(u64_at(r, 24)),
        });
    }
    Ok(list)
}

/// A Unix socket. `kind` is 1 for a stream, 2 for datagrams, and 5 for a
/// stream of packets, as socket(2) numbers them.
pub struct UnixSocket {
    pub kind: u16,
    pub listening: bool,
    pub connected: bool,
    pub path: Vec<u8>,
    pub handle: u64,
}

/// net.local.*.pcblist, in the form of [`internet_sockets`] and observed the
/// same way.
pub fn unix_sockets() -> io::Result<Vec<UnixSocket>> {
    const SO_ACCEPTCONN: u16 = 2;
    let mut list = Vec::new();
    for name in [
        c"net.local.stream.pcblist",
        c"net.local.dgram.pcblist",
        c"net.local.seqpacket.pcblist",
    ] {
        let data = named(name)?;
        let header = u32_at(&data, 0) as usize;
        for r in records(&data).skip(1).take_while(|r| r.len() != header) {
            // struct sockaddr_un: length, family, and path. An unbound socket
            // has no length.
            let end = usize::from(r[152]).max(2);
            list.push(UnixSocket {
                kind: u16_at(r, 820),
                listening: u16_at(r, 822) & SO_ACCEPTCONN != 0,
                connected: u64_at(r, 24) != 0,
                path: r.get(154..152 + end).map(text).unwrap_or_default(),
                handle: handle(u64_at(r, 8)),
            });
        }
    }
    Ok(list)
}

/// Seconds and microseconds since the epoch at boot.
pub fn boot_time() -> io::Result<(i64, i64)> {
    let time = named(c"kern.boottime")?;
    Ok((u64_at(&time, 0) as i64, u64_at(&time, 8) as i64))
}

/// Physical memory and swap in bytes. `available` is what is free and what
/// the kernel can take back without writing it out, the inactive pages.
pub struct Memory {
    pub total: u64,
    pub free: u64,
    pub available: u64,
    pub active: u64,
    pub inactive: u64,
    pub wired: u64,
    /// The buffer cache, whose memory is wired.
    pub buffers: u64,
    /// What processes share, files included, as the kernel last sampled it.
    pub shared: u64,
    pub swap_total: u64,
    pub swap_free: u64,
}

pub fn memory() -> io::Result<Memory> {
    let page = page_size()?;
    let pages = |name: &CStr| Ok::<_, io::Error>(number(name)? * page);
    let free = pages(c"vm.stats.vm.v_free_count")?;
    let inactive = pages(c"vm.stats.vm.v_inactive_count")?;
    // vm.swap_info.N, one area each: a version, the device, flags, the size,
    // and what is used, the last two in pages.
    let area = sysctl::mib(c"vm.swap_info")?;
    let (mut size, mut used) = (0, 0);
    for n in 0.. {
        let mut name = area.clone();
        name.push(n);
        match sysctl::read(&name) {
            Ok(r) => {
                size += u64::from(u32_at(&r, 20)) * page;
                used += u64::from(u32_at(&r, 24)) * page;
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => break,
            Err(e) => return Err(e),
        }
    }
    Ok(Memory {
        total: number(c"hw.physmem")?,
        free,
        available: free + inactive,
        active: pages(c"vm.stats.vm.v_active_count")?,
        inactive,
        wired: pages(c"vm.stats.vm.v_wire_count")?,
        buffers: number(c"vfs.bufspace")?,
        // struct vmtotal, t_rmshr.
        shared: u64_at(&named(c"vm.vmtotal")?, 48) * page,
        swap_total: size,
        swap_free: size.saturating_sub(used),
    })
}

/// The processors, of one model.
pub struct Processors {
    pub count: u32,
    pub threads_per_core: u32,
    /// Whether they are known to be in one socket. No name says how many
    /// sockets there are.
    pub one_socket: bool,
    pub model: Vec<u8>,
    pub mhz: u64,
}

/// Whether every processor shares a cache, and with it a socket. The value is
/// XML whose outermost group holds them all, with the level of the cache they
/// share, or 0 for none. One socket can have several such caches, so 0 leaves
/// the sockets unknown.
fn share_cache(topology: &[u8]) -> bool {
    const LEVEL: &[u8] = b"cache-level=\"";
    let level = topology
        .windows(LEVEL.len())
        .position(|w| w == LEVEL)
        .and_then(|at| topology.get(at + LEVEL.len()));
    matches!(level, Some(b'1'..=b'9'))
}

pub fn processors() -> io::Result<Processors> {
    let count = number(c"hw.ncpu")? as u32;
    Ok(Processors {
        count,
        one_socket: count == 1
            || named(c"kern.sched.topology_spec").is_ok_and(|spec| share_cache(&spec)),
        // A kernel without SMP does not have this name.
        threads_per_core: number(c"kern.smp.threads_per_core").unwrap_or(1).max(1) as u32,
        model: text(&named(c"hw.model")?),
        mhz: number(c"hw.clockrate").unwrap_or(0),
    })
}

/// Hundredths of a second per processor in user, system, idle, nice, and
/// interrupt time.
pub fn processor_ticks() -> io::Result<Vec<[u64; 5]>> {
    // struct clockinfo: hz, tick, a spare, and the statistics clock's rate,
    // which counts these.
    let rate = u64::from(u32_at(&named(c"kern.clockrate")?, 12)).max(1);
    let times = named(c"kern.cp_times")?;
    // The kernel's order is user, nice, system, interrupt, and idle.
    Ok(times
        .chunks_exact(5 * 8)
        .map(|cpu| [0, 2, 4, 1, 3].map(|n| u64_at(cpu, n * 8) * 100 / rate))
        .collect())
}

/// Counts since boot, and the processes that wait for a disk now.
pub struct Activity {
    pub interrupts: u64,
    pub switches: u64,
    pub forks: u64,
    pub blocked: u64,
    /// Pages.
    pub swapped_in: u64,
    pub swapped_out: u64,
}

pub fn activity() -> io::Result<Activity> {
    let mut forks = 0;
    for name in [
        c"vm.stats.vm.v_forks",
        c"vm.stats.vm.v_vforks",
        c"vm.stats.vm.v_rforks",
    ] {
        forks += number(name)?;
    }
    // struct vmtotal: nine sums, then the run queue and the disk and page waits.
    let total = named(c"vm.vmtotal")?;
    Ok(Activity {
        interrupts: number(c"vm.stats.sys.v_intr")?,
        switches: number(c"vm.stats.sys.v_swtch")?,
        forks,
        blocked: u64::from(u16_at(&total, 74)) + u64::from(u16_at(&total, 76)),
        swapped_in: number(c"vm.stats.vm.v_swappgsin")?,
        swapped_out: number(c"vm.stats.vm.v_swappgsout")?,
    })
}

/// What a disk has done since it appeared. Reads come first.
pub struct Disk {
    pub name: Vec<u8>,
    pub operations: [u64; 2],
    pub bytes: [u64; 2],
    /// Milliseconds that the operations took together.
    pub spent: [u64; 2],
    pub busy: u64,
    pub waiting: u32,
}

/// kern.devstat.all: a generation number, then one struct devstat a device.
pub fn disks() -> io::Result<Vec<Disk>> {
    const SIZE: usize = 288;
    const VERSION: u64 = 6;
    // DEVSTAT_TYPE_PASS and the kinds that move blocks: disks and CDs.
    const PASS: u32 = 0x100;
    const KIND: u32 = 0xf;
    if number(c"kern.devstat.version")? != VERSION {
        return Err(io::ErrorKind::Unsupported.into());
    }
    let data = named(c"kern.devstat.all")?;
    // struct bintime: seconds, and a 64-bit fraction of one.
    let ms = |r: &[u8], at: usize| u64_at(r, at) * 1000 + ((u64_at(r, at + 8) >> 32) * 1000 >> 32);
    Ok(data[8.min(data.len())..]
        .chunks_exact(SIZE)
        .filter(|r| {
            let kind = u32_at(r, 260);
            kind & PASS == 0 && matches!(kind & KIND, 0 | 5)
        })
        .map(|r| {
            let mut name = text(&r[44..60]);
            name.extend(u32_at(r, 60).to_string().bytes());
            Disk {
                name,
                bytes: [u64_at(r, 72), u64_at(r, 80)],
                operations: [u64_at(r, 104), u64_at(r, 112)],
                spent: [ms(r, 144), ms(r, 160)],
                busy: ms(r, 192),
                waiting: u32_at(r, 8).wrapping_sub(u32_at(r, 12)),
            }
        })
        .collect())
}

/// The name under /dev of a character device, by devname_r(3).
pub fn device_name(device: u64) -> Option<Vec<u8>> {
    extern "C" {
        fn devname_r(device: u64, kind: u16, buffer: *mut c_char, size: i32) -> *mut c_char;
    }
    const S_IFCHR: u16 = 0o020000;
    let mut buffer = [0u8; 256];
    // SAFETY: devname_r(3) writes at most the size passed, with a terminator,
    // to the private buffer. Std has no device names.
    unsafe { devname_r(device, S_IFCHR, buffer.as_mut_ptr().cast(), buffer.len() as i32) };
    // An unknown device is a number after a #.
    Some(text(&buffer)).filter(|name| !name.is_empty() && !name.starts_with(b"#"))
}

pub fn sigqueue(pid: i32, signal: i32, value: i32) -> io::Result<()> {
    super::queue(pid, signal, value)
}

pub fn record_lock_owner(fd: BorrowedFd<'_>) -> io::Result<Option<i32>> {
    // fcntl(2), struct flock: start, length, PID, type, whence, system ID.
    #[repr(C)]
    struct Lock {
        start: i64,
        len: i64,
        pid: i32,
        kind: i16,
        whence: i16,
        system: i32,
    }
    const F_GETLK: i32 = 11;
    const F_RDLCK: i16 = 1;
    const F_UNLCK: i16 = 2;
    let mut lock = Lock {
        start: 0,
        len: 0,
        pid: 0,
        kind: F_RDLCK,
        whence: 0,
        system: 0,
    };
    super::query_lock(fd, F_GETLK, &mut lock)?;
    Ok((lock.kind != F_UNLCK).then_some(lock.pid))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::Write,
        net::{Ipv4Addr, TcpListener, TcpStream, UdpSocket},
        os::{fd::AsRawFd, unix::fs::MetadataExt},
    };

    #[test]
    fn records_describe_this_process() {
        let me = std::process::id();
        let t = task(me).unwrap();
        assert_eq!((t.pid, t.ppid), (me, std::os::unix::process::parent_id()));
        let ids = crate::user_ids();
        assert_eq!((t.uid[0], t.uid[1]), (ids.0, ids.1));
        assert!(pids().unwrap().contains(&me));
        let argv = arguments(me).unwrap();
        assert_eq!(argv.len(), std::env::args_os().count());
        assert_eq!(environment(me).unwrap().len(), std::env::vars_os().count());
        let exe = std::env::current_exe().unwrap();
        assert_eq!(executable(me).unwrap(), exe.as_os_str().as_encoded_bytes());
        let cwd = std::env::current_dir().unwrap();
        assert_eq!(directories(me).unwrap().0, cwd.as_os_str().as_encoded_bytes());
        let meta = exe.metadata().unwrap();
        let regions = regions(me).unwrap();
        assert!(regions.windows(2).all(|w| w[0].end <= w[1].start));
        assert!(regions
            .iter()
            .any(|r| (r.device, r.inode) == (meta.dev(), meta.ino()) && !r.shared));
        assert_eq!(task(99_999_999).err().unwrap().kind(), io::ErrorKind::NotFound);
    }

    #[test]
    fn names_are_cut_where_proc_cuts_them() {
        assert_eq!(command(b"background-worker-1\0"), b"background-work");
        assert_eq!(command(b"worker\0rest"), b"worker");
    }

    // The first is the guest's own answer. The second has a group for each of
    // two caches inside one that shares none.
    #[test]
    fn processors_that_share_a_cache_share_a_socket() {
        let one = br#"<groups> <group level="1" cache-level="3">  <cpu count="4" mask="f">0, 1, 2, 3</cpu> </group></groups>"#;
        let two = br#"<groups> <group level="1" cache-level="0">  <children> <group level="2" cache-level="3">"#;
        assert!(share_cache(one));
        assert!(!share_cache(two));
        assert!(!share_cache(b""));
    }

    #[test]
    fn descriptors_report_files_and_pipes() {
        let file = std::fs::File::open("/etc/hosts").unwrap();
        let (reader, writer) = std::io::pipe().unwrap();
        let list = descriptors(std::process::id()).unwrap();
        let find = |fd: i32| list.iter().find(|d| d.fd == fd).unwrap();
        let (d, meta) = (find(file.as_raw_fd()), file.metadata().unwrap());
        assert_eq!((d.kind, d.flags & 3), ("vnode", 1));
        assert_eq!(d.path, b"/etc/hosts");
        assert_eq!((d.device, d.inode), (meta.dev(), meta.ino()));
        let (a, b) = (find(reader.as_raw_fd()), find(writer.as_raw_fd()));
        assert_eq!((a.kind, a.handle), ("pipe", b.handle));
        assert_ne!(a.handle, 0);
    }

    // Each socket is found by its descriptor's number, so this ties the two
    // tables together and compares both with what std says.
    #[test]
    fn sockets_agree_with_std() {
        let me = std::process::id();
        let udp = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let six = TcpListener::bind((Ipv6Addr::LOCALHOST, 0)).unwrap();
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (server, _) = listener.accept().unwrap();
        client.write_all(b"hello").unwrap();
        let _waiting = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(100));
        let (tcp, datagram) = (internet_sockets(true).unwrap(), internet_sockets(false).unwrap());
        let find = |fd: i32| {
            let d = descriptor(me, fd).unwrap();
            assert_eq!(d.kind, "socket");
            let s = tcp.iter().chain(&datagram).find(|s| s.handle == d.handle).unwrap();
            if let Some(i) = d.internet {
                assert_eq!((SocketAddr::V4(i.local), SocketAddr::V4(i.peer)), (s.local, s.peer));
                assert_eq!(i.state, s.state);
            }
            (s.local, s.peer, s.state, s.received)
        };
        let any = SocketAddr::from(([0, 0, 0, 0], 0));
        let server_at = listener.local_addr().unwrap();
        assert_eq!(find(udp.as_raw_fd()), (udp.local_addr().unwrap(), any, 0, 0));
        assert_eq!(find(listener.as_raw_fd()), (server_at, any, 1, 1));
        let ours = client.local_addr().unwrap();
        assert_eq!(find(client.as_raw_fd()), (ours, server_at, 4, 0));
        assert_eq!(find(server.as_raw_fd()), (server_at, ours, 4, 5));
        let (local, peer, state, _) = find(six.as_raw_fd());
        assert_eq!((local, state), (six.local_addr().unwrap(), 1));
        assert_eq!(peer, SocketAddr::from(([0u16; 8], 0)));
        assert!(tcp.iter().any(|s| s.uid == crate::user_ids().1));
    }

    #[test]
    fn unix_sockets_have_their_paths() {
        let path = std::env::temp_dir().join(format!("bu-sys-unix-{}", std::process::id()));
        let listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        let d = descriptor(std::process::id(), listener.as_raw_fd()).unwrap();
        let list = unix_sockets().unwrap();
        std::fs::remove_file(&path).unwrap();
        let s = list.iter().find(|s| s.handle == d.handle).unwrap();
        assert_eq!((s.kind, s.listening, s.connected), (1, true, false));
        assert_eq!(s.path, path.as_os_str().as_encoded_bytes());
    }

    #[test]
    fn threads_have_names_and_time() {
        let me = std::process::id();
        let (ready, wait) = std::sync::mpsc::channel();
        let (stop, done) = std::sync::mpsc::channel::<()>();
        let worker = std::thread::Builder::new()
            .name("a-lane-of-nineteen".into())
            .spawn(move || {
                let start = std::time::Instant::now();
                while start.elapsed() < std::time::Duration::from_millis(80) {
                    std::hint::spin_loop();
                }
                ready.send(()).unwrap();
                let _ = done.recv();
            })
            .unwrap();
        wait.recv().unwrap();
        let named: Vec<Thread> = thread_ids(me)
            .unwrap()
            .into_iter()
            .filter_map(|id| thread(me, id).ok())
            .filter(|t| t.name.starts_with(b"a-lane-of-ninet"))
            .collect();
        stop.send(()).unwrap();
        worker.join().unwrap();
        assert_eq!(named.len(), 1);
        let spent = named[0].user_ns + named[0].system_ns;
        assert!((20_000_000..2_000_000_000).contains(&spent), "{spent}");
    }

    #[test]
    fn host_totals() {
        let m = memory().unwrap();
        assert!(m.total > 0 && m.available <= m.total && m.free <= m.available);
        assert!(m.swap_free <= m.swap_total && m.shared <= m.total);
        let cpus = processor_ticks().unwrap();
        assert_eq!(cpus.len(), std::thread::available_parallelism().unwrap().get());
        let p = processors().unwrap();
        assert_eq!(p.count as usize, cpus.len());
        assert!(!p.model.is_empty());
        // Each processor has counted about as long as the system has been up.
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let up = now - boot_time().unwrap().0 as u64;
        let counted = cpus[0].iter().sum::<u64>() / 100;
        assert!(counted.abs_diff(up) <= 60 + up / 10, "{counted} {up}");
        let a = activity().unwrap();
        assert!(a.interrupts > 0 && a.switches > 0 && a.forks > 0);
        assert!(disks().unwrap().iter().all(|d| !d.name.is_empty()));
    }

    #[test]
    fn devices_have_names() {
        let null = std::fs::metadata("/dev/null").unwrap().rdev();
        assert_eq!(device_name(null).unwrap(), b"null");
        assert_eq!(device_name(u64::MAX), None);
    }
}
