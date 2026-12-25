//! What the native process tables of macOS and FreeBSD hold.
use std::net::SocketAddrV4;

/// A process's argument or environment strings, without their NULs.
pub type Strings = Vec<Vec<u8>>;

/// One process. On macOS task counters need the caller's own account or
/// root, and a zombie lacks them, so `counters` can be absent.
pub struct Task {
    pub pid: u32,
    pub ppid: u32,
    pub pgid: u32,
    pub sid: u32,
    /// Real, effective, and saved IDs.
    pub uid: [u32; 3],
    pub gid: [u32; 3],
    /// At most 15 bytes of the name, as in proc_pid_comm(5).
    pub comm: Vec<u8>,
    /// proc(5) state letter: R, S, D, I, T, or Z.
    pub state: u8,
    /// Major and minor numbers of the controlling terminal.
    pub terminal: Option<(u32, u32)>,
    pub terminal_group: u32,
    pub nice: i32,
    /// Start time since the epoch, in seconds and microseconds.
    pub start: (u64, u64),
    pub counters: Option<Counters>,
}

pub struct Counters {
    pub user_ns: u64,
    pub system_ns: u64,
    pub virtual_bytes: u64,
    pub resident_bytes: u64,
    pub faults: u64,
    pub pageins: u64,
    pub threads: u32,
}

/// One thread of a process.
pub struct Thread {
    pub id: u64,
    pub user_ns: u64,
    pub system_ns: u64,
    /// proc(5) state letter: R, S, D, T, X, or Z.
    pub state: u8,
    /// The name pthread_setname_np(3) set, or empty.
    pub name: Vec<u8>,
}

/// An IPv4 socket's protocol number, addresses, and state. An unset address is
/// 0.0.0.0:0. `state` is TCP's: 1 listens, 4 is established, and 5 waits to
/// close. It is 0 for UDP.
pub struct Internet {
    pub protocol: i32,
    pub local: SocketAddrV4,
    pub peer: SocketAddrV4,
    pub state: i32,
}

/// One open descriptor. `kind` names the object type. Files carry their
/// path and identity, and pipes and sockets their kernel handle.
pub struct Descriptor {
    pub fd: i32,
    pub kind: &'static str,
    pub path: Vec<u8>,
    pub device: u64,
    pub inode: u64,
    pub offset: i64,
    /// Kernel open flags: FREAD is 1 and FWRITE is 2.
    pub flags: u32,
    pub handle: u64,
    /// The addresses of an IPv4 TCP or UDP socket.
    pub internet: Option<Internet>,
}

/// A file that a process uses beside its descriptors.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Used {
    Program,
    Directory,
    Root,
}

/// One mapped region. Protection bits are VM_PROT_READ (1), WRITE (2),
/// and EXECUTE (4). A file mapping has a path and identity.
pub struct Region {
    pub start: u64,
    pub end: u64,
    pub protection: u32,
    pub shared: bool,
    pub offset: u64,
    pub device: u64,
    pub inode: u64,
    pub path: Vec<u8>,
}
