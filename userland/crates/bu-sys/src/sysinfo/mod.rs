//! System information: System V IPC tables, and on macOS the memory
//! counters and boot time that Linux and Breenix publish in proc(5).

#[cfg(target_os = "breenix")]
mod breenix;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "freebsd")]
mod freebsd;
// The XSI calls that create and remove are the same on FreeBSD. The memory and
// boot-time readers are macOS's own.
#[cfg(any(target_os = "macos", target_os = "freebsd"))]
mod macos;

#[cfg(target_os = "breenix")]
use breenix as backend;
#[cfg(target_os = "linux")]
use linux as backend;
#[cfg(target_os = "freebsd")]
use freebsd as backend;
#[cfg(target_os = "macos")]
use macos as backend;
#[cfg(target_os = "breenix")]
pub use breenix::{cpu_affinity, set_cpu_affinity};
#[cfg(target_os = "macos")]
pub use macos::{boot_time, memory};

use std::io::Result;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Ipc {
    Queue,
    Semaphore,
    Memory,
}
pub enum Query {
    Limits,
    Usage,
    ByIndex,
    ById,
    Remove,
}

/// The msgctl(2), semctl(2), or shmctl(2) operation for a query. IPC_RMID,
/// IPC_STAT, and IPC_INFO are 0, 2, and 3. The INFO and STAT_ANY requests
/// are Linux's numbers, which Breenix shares.
fn operation(kind: Ipc, query: &Query) -> i32 {
    let (info, stat) = match kind {
        Ipc::Queue => (12, 13),
        Ipc::Semaphore => (19, 20),
        Ipc::Memory => (14, 15),
    };
    match query {
        Query::Limits => 3,
        Query::Usage => info,
        Query::ByIndex => stat,
        Query::ById => 2,
        Query::Remove => 0,
    }
}

/// msgctl(2), semctl(2), and shmctl(2). Return the highest index or object
/// identifier and the native ABI record. No caller-supplied pointer or opcode.
/// macOS has no index scan, so it answers only `Remove`. FreeBSD answers from
/// the tables that sysctl(3) publishes, and has no `ByIndex`.
pub fn ipc_ctl(kind: Ipc, id: i32, query: Query) -> Result<(u64, [u64; 16])> {
    // Aligned storage covers the output records (the largest is msqid_ds,
    // 120 bytes on Linux and Breenix).
    let mut record = [0u64; 16];
    let value = backend::control(kind, id, operation(kind, &query), &mut record)?;
    Ok((value, record))
}

/// Make an object with shmget(2), msgget(2), or semget(2), and a key that no
/// other of its kind has. A key of 0 is IPC_PRIVATE, which finds nothing. The
/// size is in bytes for a segment, the number of semaphores for a set, and
/// unused for a queue.
pub fn ipc_create(kind: Ipc, key: i64, size: u64, mode: u32) -> Result<i32> {
    // IPC_CREAT and IPC_EXCL, which are the same on every host.
    backend::get(kind, key, size, mode & 0o777 | 0o3000)
}

/// The segment that has a key, of at least this size. It is made when there is
/// none.
pub(crate) fn ipc_shared(key: i64, size: u64, mode: u32) -> Result<i32> {
    backend::get(Ipc::Memory, key, size, mode & 0o777 | 0o1000)
}

/// The object that has a key. The key is not 0, which would make an object.
pub fn ipc_find(kind: Ipc, key: i64) -> Result<i32> {
    if key == 0 {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    backend::get(kind, key, 0, 0)
}

/// semctl(2) GETVAL, GETNCNT, GETZCNT, and GETPID for one semaphore.
pub fn semaphore_status(id: i32, index: u64) -> Result<[u64; 4]> {
    let get = |op| backend::semaphore(id, index, op);
    Ok([get(12)?, get(14)?, get(15)?, get(11)?])
}

/// How many messages a POSIX queue holds: mq_getattr(3). The file is one of
/// the mqueue filesystem, which mq_overview(7) says is the queue itself.
pub fn queued_messages(queue: &std::fs::File) -> Result<u64> {
    use crate::calls::{call, number};
    use std::os::fd::AsRawFd;
    // struct mq_attr: the flags, the two limits, the number of messages, and
    // four words that are unused.
    let mut attributes = [0i64; 8];
    let old = attributes.as_mut_ptr() as usize;
    // SAFETY: the descriptor is live, the null pointer changes no attribute,
    // and the kernel writes one mq_attr to the exclusive record of its size.
    unsafe { call(number::MQ_GETSETATTR, [queue.as_raw_fd() as usize, 0, old, 0, 0, 0]) }?;
    Ok(attributes[3] as u64)
}

/// A vacant slot or a concurrent removal during an IPC scan.
pub fn ipc_missing(error: &std::io::Error) -> bool {
    // msgctl(2), semctl(2), and shmctl(2) report EINVAL, or EIDRM on Linux
    // and Breenix.
    backend::missing(error)
}

/// How many bits of a key tell objects of this kind apart: 32, but 64 for a
/// FreeBSD segment, whose backend says more.
pub fn ipc_key_bits(kind: Ipc) -> u32 {
    match kind {
        Ipc::Memory if cfg!(target_os = "freebsd") => 64,
        _ => 32,
    }
}

/// The key in the record of one object, as the unsigned number that
/// `ipc_key_bits` holds.
pub fn ipc_key(record: &[u64; 16]) -> u64 {
    let low = u64::from(record[0] as u32);
    #[cfg(target_os = "freebsd")]
    return low | record[backend::KEY_HIGH] << 32;
    #[cfg(not(target_os = "freebsd"))]
    low
}

/// msgctl(2), shmctl(2), and semctl(2). Return identifiers with sequence
/// numbers so a reused slot cannot redirect a later IPC_RMID.
pub fn ipc_entries(kind: Ipc) -> Result<Vec<(i32, [u64; 16])>> {
    #[cfg(target_os = "freebsd")]
    return backend::entries(kind);
    #[cfg(not(target_os = "freebsd"))]
    scan(kind)
}

#[cfg(not(target_os = "freebsd"))]
fn scan(kind: Ipc) -> Result<Vec<(i32, [u64; 16])>> {
    let (last, _) = ipc_ctl(kind, 0, Query::Limits)?;
    let mut rows = Vec::new();
    for index in 0..=last as i32 {
        match ipc_ctl(kind, index, Query::ByIndex) {
            Ok((id, r)) => rows.push((id as i32, r)),
            Err(e) if ipc_missing(&e) => (),
            Err(e) => return Err(e),
        }
    }
    Ok(rows)
}
