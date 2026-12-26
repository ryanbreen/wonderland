//! The running macOS or FreeBSD system in proc(5) form. bu-sys reads the native
//! process table, and this module writes the records in the formats that
//! proc_pid_stat(5), proc_pid_status(5), proc_pid_maps(5), proc_uptime(5),
//! proc_meminfo(5), proc_loadavg(5), and proc_stat(5) describe. A value
//! the system does not keep is 0 in a fixed-position record and absent from a
//! keyed one. Files with no native counterpart, such as smaps and io, do
//! not exist here. A task directory is named by the thread's ID, as
//! pthread_threadid_np(3) reports it on macOS and thr_self(2) on FreeBSD.
use crate::{Ask, Internet, Open, USER_HZ as HZ};
use bu_sys::procinfo as host;
use std::{
    collections::BTreeMap,
    ffi::OsString,
    fs,
    io::{self, Result},
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::MetadataExt,
    },
    path::{Component, Path, PathBuf},
    time::{SystemTime, UNIX_EPOCH},
};

/// proc_pid_stat(5) and proc_pid_statm(5) count 4 KiB pages.
const PAGE: u64 = 4096;

fn missing() -> io::Error {
    io::ErrorKind::NotFound.into()
}

/// The words of a relative proc path. `self` names this process.
fn words(name: &Path) -> Result<Vec<Vec<u8>>> {
    name.components()
        .filter(|c| !matches!(c, Component::CurDir))
        .map(|c| match c {
            Component::Normal(w) if w == "self" => Ok(std::process::id().to_string().into_bytes()),
            Component::Normal(w) => Ok(w.as_bytes().to_vec()),
            _ => Err(missing()),
        })
        .collect()
}

fn pid(word: &[u8]) -> Option<u32> {
    std::str::from_utf8(word).ok()?.parse().ok()
}

fn fd(word: &[u8]) -> Result<i32> {
    std::str::from_utf8(word)
        .ok()
        .and_then(|s| s.parse().ok())
        .ok_or_else(missing)
}

/// macOS's KERN_PROCARGS2 refuses another account's process with EINVAL.
/// Report that as the permission failure it is.
fn refused(e: io::Error) -> io::Error {
    if e.kind() == io::ErrorKind::InvalidInput {
        io::ErrorKind::PermissionDenied.into()
    } else {
        e
    }
}

/// The major and minor numbers of a device, as the host splits them. FreeBSD
/// numbers devices in one series, and shows them as Linux would.
fn numbers(device: u64) -> (u64, u64) {
    if cfg!(target_os = "macos") {
        (device >> 24, device & 0xff_ffff)
    } else {
        (
            ((device >> 8) & 0xfff) | ((device >> 32) & 0xffff_f000),
            (device & 0xff) | ((device >> 12) & 0xffff_ff00),
        )
    }
}

fn joined(strings: Vec<Vec<u8>>) -> Vec<u8> {
    let mut out = Vec::new();
    for s in strings {
        out.extend_from_slice(&s);
        out.push(0);
    }
    out
}

/// A path in a record of one line, with a newline as proc_pid_maps(5) writes it.
fn one_line(path: &[u8]) -> Vec<u8> {
    path.split(|&b| b == b'\n')
        .collect::<Vec<_>>()
        .join(&b"\\012"[..])
}

fn since_boot(boot: (i64, i64), at: (u64, u64)) -> u64 {
    let micros = (at.0 as i64 - boot.0) * 1_000_000 + (at.1 as i64 - boot.1);
    micros.max(0) as u64 * HZ / 1_000_000
}

/// proc_pid_stat(5) tty_nr: minor bits 0-7 and 20-31, major bits 8-19.
fn tty(terminal: Option<(u32, u32)>) -> u32 {
    terminal.map_or(0, |(major, minor)| {
        (minor & 0xff) | ((major & 0xfff) << 8) | ((minor & !0xff) << 12)
    })
}

/// proc_pid_stat(5) for the process, or for one of its threads as in
/// task/TID/stat: the thread's ID, name, state, and processor time.
fn stat(task: &host::Task, thread: Option<&host::Thread>) -> Result<Vec<u8>> {
    let boot = host::boot_time()?;
    let c = task.counters.as_ref();
    let ticks = |ns: u64| ns / (1_000_000_000 / HZ);
    let mut fields = vec![0u64; 49];
    // Field n of proc_pid_stat(5) is fields[n - 4], from ppid onward.
    let mut set = |n: usize, value: u64| fields[n - 4] = value;
    set(4, task.ppid.into());
    set(5, task.pgid.into());
    set(6, task.sid.into());
    set(7, tty(task.terminal).into());
    set(8, task.terminal_group.into());
    if let Some(c) = c {
        set(10, c.faults);
        set(12, c.pageins);
        set(14, ticks(c.user_ns));
        set(15, ticks(c.system_ns));
        set(20, c.threads.into());
        set(23, c.virtual_bytes);
        set(24, c.resident_bytes / PAGE);
    }
    set(22, since_boot(boot, task.start));
    let (id, comm, state) = match thread {
        Some(t) => {
            set(14, ticks(t.user_ns));
            set(15, ticks(t.system_ns));
            // An unnamed thread shows the process name, as on Linux.
            let name = if t.name.is_empty() {
                &task.comm
            } else {
                &t.name
            };
            (t.id, name, t.state)
        }
        None => (task.pid.into(), &task.comm, task.state),
    };
    let mut out = format!("{id} (").into_bytes();
    out.extend_from_slice(comm);
    out.extend_from_slice(format!(") {}", state as char).as_bytes());
    for (i, value) in fields.iter().enumerate() {
        let n = i + 4;
        // Priority and nice are signed. A normal Linux task's priority is
        // 20 more than its nice value.
        match n {
            18 => out.extend_from_slice(format!(" {}", 20 + task.nice).as_bytes()),
            19 => out.extend_from_slice(format!(" {}", task.nice).as_bytes()),
            _ => out.extend_from_slice(format!(" {value}").as_bytes()),
        }
    }
    out.push(b'\n');
    Ok(out)
}

fn status(task: &host::Task) -> Vec<u8> {
    let state = match task.state {
        b'R' => "R (running)",
        b'T' => "T (stopped)",
        b'Z' => "Z (zombie)",
        b'D' => "D (disk sleep)",
        b'I' => "I (idle)",
        _ => "S (sleeping)",
    };
    let mut out = b"Name:\t".to_vec();
    out.extend_from_slice(&task.comm);
    let [ruid, euid, suid] = task.uid;
    let [rgid, egid, sgid] = task.gid;
    // The file system IDs follow the effective IDs.
    out.extend_from_slice(
        format!(
            "\nState:\t{state}\nTgid:\t{pid}\nPid:\t{pid}\nPPid:\t{ppid}\n\
             Uid:\t{ruid}\t{euid}\t{suid}\t{euid}\nGid:\t{rgid}\t{egid}\t{sgid}\t{egid}\n",
            pid = task.pid,
            ppid = task.ppid,
        )
        .as_bytes(),
    );
    if let Some(c) = &task.counters {
        out.extend_from_slice(
            format!(
                "VmSize:\t{} kB\nVmRSS:\t{} kB\nThreads:\t{}\n",
                c.virtual_bytes / 1024,
                c.resident_bytes / 1024,
                c.threads
            )
            .as_bytes(),
        );
    }
    out
}

fn maps(pid: u32) -> Result<Vec<u8>> {
    let mut out = Vec::new();
    for r in host::regions(pid)? {
        let (major, minor) = numbers(r.device);
        let bit = |mask: u32, c: u8| if r.protection & mask != 0 { c } else { b'-' };
        out.extend_from_slice(
            format!(
                "{:08x}-{:08x} {}{}{}{} {:08x} {:02x}:{:02x} {}",
                r.start,
                r.end,
                bit(1, b'r') as char,
                bit(2, b'w') as char,
                bit(4, b'x') as char,
                if r.shared { 's' } else { 'p' },
                r.offset,
                major,
                minor,
                r.inode,
            )
            .as_bytes(),
        );
        if !r.path.is_empty() {
            out.push(b' ');
            out.extend_from_slice(&one_line(&r.path));
        }
        out.push(b'\n');
    }
    Ok(out)
}

/// proc_pid_fd(5) link text. Pipes and sockets carry the kernel's handle
/// where Linux shows an inode.
fn link_text(d: &host::Descriptor) -> Vec<u8> {
    match d.kind {
        "vnode" => d.path.clone(),
        "pipe" | "socket" => format!("{}:[{}]", d.kind, d.handle).into_bytes(),
        kind => format!("anon_inode:[{kind}]").into_bytes(),
    }
}

/// proc_pid_fdinfo(5): position, octal open(2) access mode, and inode.
fn fdinfo(d: &host::Descriptor) -> Vec<u8> {
    // Kernel FREAD and FWRITE to O_RDONLY, O_WRONLY, and O_RDWR.
    let access = match d.flags & 3 {
        2 => 1,
        3 => 2,
        _ => 0,
    };
    let mut out = format!("pos:\t{}\nflags:\t0{access:o}\n", d.offset.max(0));
    if d.inode != 0 {
        out.push_str(&format!("ino:\t{}\n", d.inode));
    }
    out.into_bytes()
}

fn link(d: &host::Descriptor) -> PathBuf {
    PathBuf::from(OsString::from_vec(link_text(d)))
}

fn status_of(target: &Path) -> Result<fs::Metadata> {
    if !target.is_absolute() {
        return Err(missing());
    }
    fs::metadata(target)
}

/// The link text of every descriptor.
pub fn links(pid: u32) -> Result<BTreeMap<u32, PathBuf>> {
    let list = host::descriptors(pid)?;
    Ok(list.iter().map(|d| (d.fd as u32, link(d))).collect())
}

/// The kernel's TCP states as proc_net_tcp numbers them. Those that were not
/// observed on macOS are 0 there, which has no name.
fn tcp_state(state: i32) -> u8 {
    match state {
        1 => 10,
        4 => 1,
        5 => 8,
        _ if cfg!(target_os = "macos") => 0,
        // CLOSED, SYN_SENT, SYN_RCVD, FIN_WAIT_1, CLOSING, LAST_ACK,
        // FIN_WAIT_2, and TIME_WAIT, as netstat(1) names them.
        0 => 7,
        2 => 2,
        3 => 3,
        6 => 4,
        7 => 11,
        8 => 9,
        9 => 5,
        10 => 6,
        _ => 0,
    }
}

fn internet(s: &host::Internet) -> Internet {
    let tcp = s.protocol == 6;
    let peer = (!s.peer.ip().is_unspecified() || s.peer.port() != 0).then_some(s.peer);
    Internet {
        tcp,
        local: s.local,
        peer,
        // Linux shows a UDP socket as established (1) when it has a peer, and
        // as closed (7) when it has none.
        state: match (tcp, s.state) {
            (true, state) => tcp_state(state),
            (false, _) if peer.is_some() => 1,
            (false, _) => 7,
        },
    }
}
/// Every descriptor's records, from one listing.
pub fn open_files(pid: u32, ask: Ask<'_>) -> Result<BTreeMap<u32, Open>> {
    let open = |d: &host::Descriptor| {
        let path = link(d);
        let info = Some(fdinfo(d));
        let file = path.is_absolute();
        let metadata = file.then(|| ask(&path, info.as_deref(), &path)).flatten();
        // Another file can have the name by now, and a caller may signal who uses this one.
        let metadata = metadata.filter(|file| agrees((d.device, d.inode), file));
        (
            d.fd as u32,
            Open {
                path,
                metadata,
                info,
                internet: d.internet.as_ref().map(internet),
            },
        )
    };
    Ok(host::descriptors(pid)?.iter().map(open).collect())
}

fn uptime() -> Result<Vec<u8>> {
    let boot = host::boot_time()?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?;
    let up = now.as_secs_f64() - (boot.0 as f64 + boot.1 as f64 / 1e6);
    // The second value is idle time summed over the processors.
    let idle: u64 = host::processor_ticks()?.iter().map(|t| t[2]).sum();
    Ok(format!("{:.2} {:.2}\n", up.max(0.), idle as f64 / HZ as f64).into_bytes())
}

fn meminfo() -> Result<Vec<u8>> {
    let m = host::memory()?;
    let mut out = String::new();
    #[cfg(target_os = "macos")]
    let caches = [("Cached", m.file_backed)];
    // The inactive pages mostly hold what was read from files.
    #[cfg(target_os = "freebsd")]
    let caches = [
        ("Buffers", m.buffers),
        ("Cached", m.inactive),
        ("Shmem", m.shared),
    ];
    let rows = [
        ("MemTotal", m.total),
        ("MemFree", m.free),
        ("MemAvailable", m.available),
        ("Active", m.active),
        ("Inactive", m.inactive),
        ("Mlocked", m.wired),
        ("SwapTotal", m.swap_total),
        ("SwapFree", m.swap_free),
    ];
    for (key, bytes) in rows.into_iter().chain(caches) {
        out.push_str(&format!("{key}:{:>16} kB\n", bytes / 1024));
    }
    Ok(out.into_bytes())
}

fn system_stat() -> Result<Vec<u8>> {
    // proc_stat(5) order: user, nice, system, idle, then iowait, irq,
    // softirq, steal, guest, and guest_nice. FreeBSD counts irq of these, and
    // macOS none.
    let cpus = host::processor_ticks()?;
    let row = |name: &str, t: [u64; 5]| {
        let [user, system, idle, nice, irq] = t;
        format!("{name} {user} {nice} {system} {idle} 0 {irq} 0 0 0 0\n")
    };
    let mut sum = [0u64; 5];
    for t in &cpus {
        for (s, v) in sum.iter_mut().zip(t) {
            *s += v;
        }
    }
    let mut out = row("cpu ", sum);
    for (i, t) in cpus.iter().enumerate() {
        out.push_str(&row(&format!("cpu{i}"), *t));
    }
    let running = host::pids()?
        .into_iter()
        .filter(|&p| host::task(p).is_ok_and(|t| t.state == b'R'))
        .count();
    out.push_str(&format!(
        "btime {}\nprocs_running {running}\n",
        host::boot_time()?.0
    ));
    #[cfg(target_os = "freebsd")]
    {
        let a = host::activity()?;
        out.push_str(&format!(
            "intr {}\nctxt {}\nprocesses {}\nprocs_blocked {}\n",
            a.interrupts, a.switches, a.forks, a.blocked
        ));
    }
    Ok(out.into_bytes())
}

/// proc_cpuinfo(5): the processors, with the threads of a core next to each
/// other. A row has a `physical id` only where the socket is known.
#[cfg(target_os = "freebsd")]
fn cpuinfo(p: &host::Processors) -> Vec<u8> {
    let socket = if p.one_socket {
        "physical id\t: 0\n"
    } else {
        ""
    };
    let mut out = Vec::new();
    for n in 0..p.count {
        out.extend_from_slice(format!("processor\t: {n}\nmodel name\t: ").as_bytes());
        out.extend_from_slice(&p.model);
        out.extend_from_slice(
            format!(
                "\ncpu MHz\t\t: {}.000\n{socket}core id\t\t: {}\n\n",
                p.mhz,
                n / p.threads_per_core
            )
            .as_bytes(),
        );
    }
    out
}

/// proc_vmstat(5): what the disks moved in KiB, and the pages swapped.
#[cfg(target_os = "freebsd")]
fn vmstat() -> Result<Vec<u8>> {
    let a = host::activity()?;
    let mut moved = [0; 2];
    for d in host::disks()? {
        for (sum, bytes) in moved.iter_mut().zip(d.bytes) {
            *sum += bytes / 1024;
        }
    }
    Ok(format!(
        "pgpgin {}\npgpgout {}\npswpin {}\npswpout {}\n",
        moved[0], moved[1], a.swapped_in, a.swapped_out
    )
    .into_bytes())
}

/// proc_diskstats(5). FreeBSD does not count merged requests or give a disk a
/// number of its own here, so those are 0, and a sector is 512 bytes.
#[cfg(target_os = "freebsd")]
fn diskstats() -> Result<Vec<u8>> {
    let mut out = Vec::new();
    for d in host::disks()? {
        out.extend_from_slice(b"   0       0 ");
        out.extend_from_slice(&d.name);
        let [reads, writes] =
            [0, 1].map(|n| format!(" {} 0 {} {}", d.operations[n], d.bytes[n] / 512, d.spent[n]));
        let spent = d.spent[0] + d.spent[1];
        out.extend_from_slice(
            format!("{reads}{writes} {} {} {spent}\n", d.waiting, d.busy).as_bytes(),
        );
    }
    Ok(out)
}

/// The table of interfaces of proc_pid_net(5). A - is in the place of what FreeBSD
/// does not count: the errors of a queue or a frame, lost carriers, and compressed packets.
#[cfg(target_os = "freebsd")]
fn interfaces() -> Result<Vec<u8>> {
    let mut out = b"Inter-|   Receive                                                |  Transmit\n face \
        |bytes    packets errs drop fifo frame compressed multicast\
        |bytes    packets errs drop fifo colls carrier compressed\n"
        .to_vec();
    for i in bu_sys::interface_traffic()? {
        let [received, sent] = i
            .moved
            .map(|side| side.map(|n| n.to_string()).join(" "));
        out.extend_from_slice(&i.name);
        out.extend_from_slice(
            format!(
                ": {received} - - - {} {sent} - {} - -\n",
                i.multicast, i.collisions
            )
            .as_bytes(),
        );
    }
    Ok(out)
}

/// The tables of proc_pid_net(5), with a socket's number for its inode.
#[cfg(target_os = "freebsd")]
fn sockets(name: &[u8]) -> Result<Vec<u8>> {
    use std::net::SocketAddr;
    if name == b"unix" {
        let mut out = b"Num       RefCount Protocol Flags    Type St Inode Path\n".to_vec();
        for s in host::unix_sockets()? {
            let flags = if s.listening { 0x10000 } else { 0 };
            let state = if s.connected { 3 } else { 1 };
            out.extend_from_slice(
                format!(
                    "{0:016x}: 00000002 00000000 {flags:08X} {1:04X} {state:02X} {0:>5}",
                    s.handle, s.kind
                )
                .as_bytes(),
            );
            if !s.path.is_empty() {
                out.push(b' ');
                out.extend_from_slice(&one_line(&s.path));
            }
            out.push(b'\n');
        }
        return Ok(out);
    }
    let (tcp, version6) = match name {
        b"tcp" => (true, false),
        b"tcp6" => (true, true),
        b"udp" => (false, false),
        b"udp6" => (false, true),
        _ => return Err(missing()),
    };
    // An address is words of 32 bits in the host's order.
    let end = |a: SocketAddr| {
        let mut out = String::new();
        let octets = match a {
            SocketAddr::V4(a) => a.ip().octets().to_vec(),
            SocketAddr::V6(a) => a.ip().octets().to_vec(),
        };
        for w in octets.chunks_exact(4) {
            out.push_str(&format!(
                "{:08X}",
                u32::from_ne_bytes([w[0], w[1], w[2], w[3]])
            ));
        }
        format!("{out}:{:04X}", a.port())
    };
    let mut out = String::from(
        "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n",
    );
    let list = host::internet_sockets(tcp)?;
    for (i, s) in list.iter().filter(|s| s.version6 == version6).enumerate() {
        let state = match tcp {
            true => tcp_state(s.state),
            false if s.peer.port() != 0 => 1,
            false => 7,
        };
        out.push_str(&format!(
            "{i:4}: {} {} {state:02X} {:08X}:{:08X} 00:00000000 00000000 {:5}        0 {}\n",
            end(s.local),
            end(s.peer),
            s.sent,
            s.received,
            s.uid,
            s.handle
        ));
    }
    Ok(out.into_bytes())
}

fn loadavg() -> Result<Vec<u8>> {
    let [a, b, c] = bu_sys::load_averages()?;
    Ok(format!("{a:.2} {b:.2} {c:.2}\n").into_bytes())
}

pub fn read(name: &Path) -> Result<Vec<u8>> {
    let w = words(name)?;
    let w: Vec<&[u8]> = w.iter().map(Vec::as_slice).collect();
    match w.as_slice() {
        [b"uptime"] => uptime(),
        [b"meminfo"] => meminfo(),
        [b"stat"] => system_stat(),
        [b"loadavg"] => loadavg(),
        #[cfg(target_os = "freebsd")]
        [b"vmstat"] => vmstat(),
        #[cfg(target_os = "freebsd")]
        [b"diskstats"] => diskstats(),
        #[cfg(target_os = "freebsd")]
        [b"cpuinfo"] => Ok(cpuinfo(&host::processors()?)),
        #[cfg(target_os = "freebsd")]
        [b"net", b"dev"] => interfaces(),
        #[cfg(target_os = "freebsd")]
        [b"net", name] => sockets(name),
        #[cfg(target_os = "macos")]
        [b"vmstat" | b"diskstats"] => Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "paging and disk counters are not available on macOS",
        )),
        #[cfg(target_os = "macos")]
        [b"net", ..] => Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "socket tables are not available on macOS",
        )),
        [p, rest @ ..] => {
            let pid = pid(p).ok_or_else(missing)?;
            match rest {
                [b"stat"] => stat(&host::task(pid)?, None),
                [b"task", t, b"stat"] => {
                    let id = std::str::from_utf8(t)
                        .ok()
                        .and_then(|s| s.parse().ok())
                        .ok_or_else(missing)?;
                    let task = host::task(pid)?;
                    stat(&task, Some(&host::thread(pid, id)?))
                }
                [b"status"] => Ok(status(&host::task(pid)?)),
                [b"statm"] => {
                    let task = host::task(pid)?;
                    let c = task.counters.as_ref().ok_or_else(missing)?;
                    // The parts that the system does not tell are left out.
                    Ok(
                        format!("{} {}\n", c.virtual_bytes / PAGE, c.resident_bytes / PAGE)
                            .into_bytes(),
                    )
                }
                [b"cmdline"] => {
                    host::task(pid)?;
                    Ok(host::arguments(pid).map(joined).unwrap_or_default())
                }
                [b"environ"] => host::environment(pid).map(joined).map_err(refused),
                [b"maps"] => maps(pid),
                [b"fdinfo", n] => Ok(fdinfo(&host::descriptor(pid, fd(n)?)?)),
                _ => Err(missing()),
            }
        }
        _ => Err(missing()),
    }
}

pub fn read_link(name: &Path) -> Result<PathBuf> {
    let w = words(name)?;
    let w: Vec<&[u8]> = w.iter().map(Vec::as_slice).collect();
    let bytes = match w.as_slice() {
        [p, rest @ ..] => {
            let pid = pid(p).ok_or_else(missing)?;
            match rest {
                [b"exe"] => host::executable(pid)?,
                [b"cwd"] => host::directories(pid)?.0,
                [b"root"] => host::directories(pid)?.1,
                [b"fd", n] => link_text(&host::descriptor(pid, fd(n)?)?),
                _ => return Err(missing()),
            }
        }
        _ => return Err(missing()),
    };
    Ok(PathBuf::from(OsString::from_vec(bytes)))
}

/// The attributes of the file that a link stands for. The kernel gives a name, and the file
/// of that name can be another one by now.
pub fn metadata(name: &Path) -> Result<fs::Metadata> {
    let file = status_of(&read_link(name)?)?;
    is_same(name, &file).then_some(file).ok_or_else(missing)
}

/// Whether a file, found by the name in a link such as `42/exe`, is the one that the process
/// uses. Where the kernel does not say, it is not.
pub fn is_same(name: &Path, file: &fs::Metadata) -> bool {
    let identity = || {
        let w = words(name)?;
        let [p, rest @ ..] = &w[..] else {
            return Err(missing());
        };
        let pid = pid(p).ok_or_else(missing)?;
        match rest.iter().map(Vec::as_slice).collect::<Vec<_>>()[..] {
            [b"exe"] => host::identity(pid, host::Used::Program),
            [b"cwd"] => host::identity(pid, host::Used::Directory),
            [b"root"] => match host::identity(pid, host::Used::Root)? {
                // It never asked for another one.
                (_, 0) => fs::metadata("/").map(|root| (root.dev(), root.ino())),
                own => Ok(own),
            },
            [b"fd", n] => host::descriptor(pid, fd(n)?).map(|d| (d.device, d.inode)),
            _ => Err(missing()),
        }
    };
    identity().is_ok_and(|own| agrees(own, file))
}

fn agrees((device, inode): (u64, u64), file: &fs::Metadata) -> bool {
    // macOS has a sign on one of the two numbers for a device.
    let is_device = match cfg!(target_os = "macos") {
        true => device as u32 == file.dev() as u32,
        false => device == file.dev(),
    };
    is_device && inode == file.ino()
}

pub fn entries(name: &Path) -> Result<Vec<OsString>> {
    let w = words(name)?;
    let w: Vec<&[u8]> = w.iter().map(Vec::as_slice).collect();
    let names: Vec<String> = match w.as_slice() {
        [] => host::pids()?.iter().map(u32::to_string).collect(),
        [p, b"fd" | b"fdinfo"] => {
            let pid = pid(p).ok_or_else(missing)?;
            host::descriptors(pid)?
                .iter()
                .map(|d| d.fd.to_string())
                .collect()
        }
        [p, b"task"] => {
            let pid = pid(p).ok_or_else(missing)?;
            host::thread_ids(pid)?.iter().map(u64::to_string).collect()
        }
        _ => return Err(missing()),
    };
    Ok(names.into_iter().map(OsString::from).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Proc, Stat};

    #[test]
    fn this_process_reads_back() {
        let p = Proc::new("/");
        let me = std::process::id();
        let s = p.stat(me).unwrap();
        assert_eq!(s.pid, me);
        assert_eq!(s.ppid, std::os::unix::process::parent_id());
        assert!(matches!(s.state, b'R' | b'S'));
        let status = p.status(me).unwrap();
        let uid = bu_sys::user_ids().1.to_string();
        assert!(status.get(b"Uid").unwrap().split(|&b| b == b'\t').nth(1) == Some(uid.as_bytes()));
        let argv: Vec<Vec<u8>> = std::env::args_os().map(OsString::into_vec).collect();
        assert_eq!(p.cmdline(me).unwrap(), argv);
        assert_eq!(
            p.read_link(format!("{me}/cwd")).unwrap(),
            std::env::current_dir().unwrap()
        );
        assert_eq!(
            p.read_link("self/exe").unwrap(),
            std::env::current_exe().unwrap()
        );
        assert!(p.select(|s| s.pid == me).unwrap().len() == 1);
        assert!(p.maps(me).unwrap().iter().any(|m| m.inode != 0));
        assert!(p.meminfo().unwrap()[b"MemTotal".as_slice()] > 0);
        assert!(p.loadavg().unwrap().runnable.is_none());
        let stat = p.system_stat().unwrap();
        assert_eq!(stat[0].0, b"cpu");
        assert_eq!(stat[0].1.len(), 10);
        assert!(stat.iter().any(|(k, v)| k == b"btime" && v[0] > 0));
    }

    #[test]
    fn named_thread_reads_back() {
        let p = Proc::new("/");
        let me = std::process::id();
        let (ready, wait) = std::sync::mpsc::channel();
        let (stop, done) = std::sync::mpsc::channel::<()>();
        let worker = std::thread::Builder::new()
            .name("lane-probe".into())
            .spawn(move || {
                ready.send(()).unwrap();
                let _ = done.recv();
            })
            .unwrap();
        wait.recv().unwrap();
        let tids = p.tasks(me).unwrap();
        let named: Vec<Stat> = tids
            .iter()
            .filter_map(|&tid| p.task_stat(me, tid).ok())
            .filter(|s| s.comm == b"lane-probe")
            .collect();
        stop.send(()).unwrap();
        worker.join().unwrap();
        assert_eq!(named.len(), 1);
        assert!(tids.contains(&named[0].pid));
        assert_eq!(named[0].ppid, std::os::unix::process::parent_id());
    }

    #[test]
    fn descriptors_read_back() {
        let file = fs::File::open(std::env::current_exe().unwrap()).unwrap();
        use std::os::fd::AsRawFd;
        let n = file.as_raw_fd() as u32;
        let p = Proc::new("/");
        let me = std::process::id();
        assert_eq!(p.fd(me).unwrap()[&n], std::env::current_exe().unwrap());
        let info = p.read(format!("{me}/fdinfo/{n}")).unwrap();
        assert!(info.starts_with(b"pos:\t0\nflags:\t00\n"), "{info:?}");
        assert_eq!(
            p.metadata(format!("{me}/fd/{n}")).unwrap().ino(),
            file.metadata().unwrap().ino()
        );
        // The single pass gives the records that the lookups give.
        let open = &p.open_files(me).unwrap()[&n];
        assert_eq!(open.path, std::env::current_exe().unwrap());
        assert_eq!(open.info.as_deref(), Some(&info[..]));
        assert_eq!(
            open.metadata.as_ref().unwrap().ino(),
            file.metadata().unwrap().ino()
        );
    }

    /// fuser -k killed the process that had an old file open for one that took its name.
    #[test]
    fn a_new_file_is_not_the_one_that_had_its_name() {
        use std::os::fd::AsRawFd;
        let path = std::env::temp_dir().join(format!("bu-proc-name-{}", std::process::id()));
        fs::write(&path, "old").unwrap();
        let path = path.canonicalize().unwrap();
        let file = fs::File::open(&path).unwrap();
        let link = format!("{}/fd/{}", std::process::id(), file.as_raw_fd());
        let p = Proc::new("/");
        let open = || p.open_files(std::process::id()).unwrap().remove(&(file.as_raw_fd() as u32));
        assert!(p.metadata(&link).is_ok() && open().unwrap().metadata.is_some());
        let new = path.with_extension("new");
        fs::write(&new, "new").unwrap();
        fs::rename(&new, &path).unwrap();
        let other = fs::metadata(&path).unwrap();
        assert!(!p.is_same(&link, &other));
        assert!(p.metadata(&link).is_err() && open().unwrap().metadata.is_none());
        fs::remove_file(&path).unwrap();
        for link in ["exe", "cwd", "root"] {
            let link = format!("{}/{link}", std::process::id());
            assert!(p.metadata(&link).is_ok(), "{link}");
            assert!(!p.is_same(&link, &other), "{link}");
        }
    }

    #[test]
    fn sockets_carry_their_addresses() {
        use std::{
            net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream, UdpSocket},
            os::fd::AsRawFd,
        };
        let udp = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let open = Proc::new("/").open_files(std::process::id()).unwrap();
        let find = |fd: i32| {
            let s = open[&(fd as u32)].internet.as_ref().unwrap();
            (
                s.tcp,
                SocketAddr::V4(s.local),
                s.peer.map(SocketAddr::V4),
                s.state,
            )
        };
        // proc_net_tcp's states: 7 is closed, 10 listens, and 1 is established.
        let local = udp.local_addr().unwrap();
        assert_eq!(find(udp.as_raw_fd()), (false, local, None, 7));
        let server = listener.local_addr().unwrap();
        assert_eq!(find(listener.as_raw_fd()), (true, server, None, 10));
        let ours = client.local_addr().unwrap();
        assert_eq!(find(client.as_raw_fd()), (true, ours, Some(server), 1));
    }

    // A name with a newline would otherwise end the record, and the rest would
    // be read as a malformed one.
    #[test]
    fn a_path_stays_on_its_line() {
        assert_eq!(one_line(b"/tmp/my service.sock"), b"/tmp/my service.sock");
        assert_eq!(one_line(b"/tmp/a\nb\n"), b"/tmp/a\\012b\\012");
    }

    #[cfg(target_os = "freebsd")]
    #[test]
    fn a_unix_socket_keeps_its_whole_path() {
        let path = std::env::temp_dir().join(format!("bu proc\nunix-{}", std::process::id()));
        let _listener = std::os::unix::net::UnixListener::bind(&path).unwrap();
        let list = Proc::new("/").net(crate::Net::Unix).unwrap();
        fs::remove_file(&path).unwrap();
        let shown = one_line(path.as_os_str().as_bytes());
        assert!(list.iter().any(|s| s.path == shown));
    }

    #[cfg(target_os = "freebsd")]
    #[test]
    fn a_processor_names_its_socket_only_when_it_is_known() {
        let mut p = host::Processors {
            count: 4,
            threads_per_core: 2,
            one_socket: false,
            model: b"A processor".to_vec(),
            mhz: 2000,
        };
        let text = String::from_utf8(cpuinfo(&p)).unwrap();
        assert!(!text.contains("physical id"));
        assert_eq!(text.matches("core id\t\t: 1\n").count(), 2);
        p.one_socket = true;
        let text = String::from_utf8(cpuinfo(&p)).unwrap();
        assert_eq!(text.matches("\nphysical id\t: 0\n").count(), 4);
    }

    #[test]
    fn missing_process_is_not_found() {
        let p = Proc::new("/");
        for e in [
            p.stat(99_999_999).err().unwrap(),
            p.read("99999999/cmdline").unwrap_err(),
            p.read_link("99999999/cwd").unwrap_err(),
        ] {
            assert_eq!(e.kind(), io::ErrorKind::NotFound);
        }
    }

    #[test]
    fn fixture_roots_still_read_files() {
        // Only the running system's root is native.
        let p = Proc::new("/nonexistent-root");
        assert_eq!(p.stat(1).err().unwrap().kind(), io::ErrorKind::NotFound);
    }
}
