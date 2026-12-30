//! FreeBSD backend. kern.ipc.msqids, kern.ipc.shmsegs, and kern.ipc.sema are
//! arrays with one slot for each possible object: its msqid_ds, shmid_ds, or
//! semid_ds (the rust-lang libc crate's), and then kernel pointers. The slot
//! sizes, the identifiers, and the mark of a used slot were observed on 15.2
//! against ipcs(1). The records come back in Linux's layout, so ipcs, ipcrm,
//! and lsipc read the same words on each host.
//!
//! key_t is a long (the libc crate's). On 15.2 amd64, a segment keeps all 64
//! bits, so the keys 42 and 0x10000002a name two segments. A queue or a set of
//! semaphores keeps the low 32 bits, with the sign extended, so there the two
//! keys are one.
use super::Ipc;
use crate::sysctl::{named, number, u16_at, u32_at, u64_at};
use std::io::{Error, ErrorKind, Result};

pub use super::macos::{get, missing};

/// intro(2).
const EINVAL: i32 = 22;

/// A slot's length, and the offset of struct ipc_perm's sequence number: two
/// IDs each for the creator and the owner, the mode, the sequence, and a
/// 64-bit key.
const SEQUENCE: usize = 18;
const REMOVED: u16 = 0x400;

fn table(kind: Ipc) -> Result<Vec<(i32, [u64; 16])>> {
    let (name, slot) = match kind {
        Ipc::Queue => (c"kern.ipc.msqids", 120),
        Ipc::Memory => (c"kern.ipc.shmsegs", 104),
        Ipc::Semaphore => (c"kern.ipc.sema", 80),
    };
    let table = named(name)?;
    let used = |s: &[u8]| match kind {
        // A queue in use has a size limit.
        Ipc::Queue => u64_at(s, 64) != 0,
        Ipc::Memory => u16_at(s, 16) & 0x800 != 0,
        Ipc::Semaphore => u16_at(s, 16) & 0x200 != 0,
    };
    let slots = table.chunks_exact(slot).enumerate();
    Ok(slots
        .filter(|(_, s)| used(s))
        .map(|(n, s)| {
            let id = i32::from(u16_at(s, SEQUENCE)) << 16 | n as i32;
            (id, linux(kind, s))
        })
        .collect())
}

/// Where a segment's record has the high half of its key: the last word of
/// Linux's struct ipc64_perm, which Linux leaves unused.
pub const KEY_HIGH: usize = 5;

/// The slot as Linux's msgctl(2), shmctl(2), and semctl(2) write it.
fn linux(kind: Ipc, s: &[u8]) -> [u64; 16] {
    let pair = |low: usize, high: usize| {
        u64::from(u32_at(s, low)) | u64::from(u32_at(s, high)) << 32
    };
    let word = |at| u64_at(s, at);
    let mut r = [0; 16];
    let mode = u16_at(s, 16);
    // SHM_DEST is 01000 on Linux.
    let removed = matches!(kind, Ipc::Memory) && mode & REMOVED != 0;
    let mode = u64::from(mode & 0o777) | if removed { 0o1000 } else { 0 };
    // The key's low half and the owner, the owner's group and the creator, the
    // creator's group.
    r[0] = pair(24, 8);
    r[1] = pair(12, 0);
    r[2] = u64::from(u32_at(s, 4)) | mode << 32;
    match kind {
        Ipc::Queue => {
            r[6..9].copy_from_slice(&[word(80), word(88), word(96)]);
            r[9..12].copy_from_slice(&[word(48), word(56), word(64)]);
            r[12] = pair(72, 76);
        }
        Ipc::Memory => {
            r[KEY_HIGH] = u32_at(s, 28).into();
            r[6..10].copy_from_slice(&[word(32), word(56), word(64), word(72)]);
            r[10] = pair(44, 40);
            r[11] = u32_at(s, 48).into();
        }
        Ipc::Semaphore => {
            let (changed, count) = if cfg!(target_arch = "x86_64") {
                (8, 10)
            } else {
                (7, 8)
            };
            r[6] = word(48);
            r[changed] = word(56);
            r[count] = u16_at(s, 40).into();
        }
    }
    r
}

/// Linux's struct msginfo, seminfo, and shminfo, from the variables that
/// ipcs(1) names on FreeBSD.
fn limits(kind: Ipc, r: &mut [u64; 16]) -> Result<()> {
    match kind {
        Ipc::Queue => {
            r[1] = number(c"kern.ipc.msgmax")? | number(c"kern.ipc.msgmnb")? << 32;
            r[2] = number(c"kern.ipc.msgmni")? | number(c"kern.ipc.msgssz")? << 32;
        }
        Ipc::Semaphore => {
            r[0] = number(c"kern.ipc.semmni")? << 32;
            r[1] = number(c"kern.ipc.semmns")?;
            r[2] = number(c"kern.ipc.semmsl")? | number(c"kern.ipc.semopm")? << 32;
            r[4] = number(c"kern.ipc.semvmx")?;
        }
        Ipc::Memory => {
            r[0] = number(c"kern.ipc.shmmax")?;
            r[1] = number(c"kern.ipc.shmmin")?;
            r[2] = number(c"kern.ipc.shmmni")?;
            r[4] = number(c"kern.ipc.shmall")?;
        }
    }
    Ok(())
}

/// Linux's MSG_INFO, SEM_INFO, and SHM_INFO records, summed over the table.
fn usage(kind: Ipc, r: &mut [u64; 16]) -> Result<()> {
    let rows = table(kind)?;
    let count = rows.len() as u64;
    let sum = |field: usize| rows.iter().map(|(_, r)| r[field]).sum::<u64>();
    match kind {
        Ipc::Queue => {
            r[0] = count | sum(10) << 32;
            r[3] = sum(9);
        }
        Ipc::Semaphore => {
            r[3] = count << 32;
            r[4] = sum(if cfg!(target_arch = "x86_64") { 10 } else { 8 }) << 32;
        }
        Ipc::Memory => {
            r[0] = count;
            r[1] = rows.iter().map(|(_, r)| r[6].div_ceil(4096)).sum();
            // The kernel does not publish how much is resident or swapped.
            let unknown = if count == 0 { 0 } else { u64::MAX };
            r[2] = unknown;
            r[3] = unknown;
        }
    }
    Ok(())
}

pub fn control(kind: Ipc, id: i32, op: i32, record: &mut [u64; 16]) -> Result<u64> {
    match op {
        0 => return super::macos::control(kind, id, op, record),
        2 => {
            // IPC_STAT needs read permission. The table shows every object.
            let row = table(kind)?.into_iter().find(|(n, _)| *n == id);
            *record = row.ok_or_else(|| Error::from_raw_os_error(EINVAL))?.1;
        }
        3 => limits(kind, record)?,
        // Linux's MSG_INFO, SHM_INFO, and SEM_INFO.
        12 | 14 | 19 => usage(kind, record)?,
        // The table is read whole, so nothing is looked up by its slot.
        _ => return Err(ErrorKind::Unsupported.into()),
    }
    Ok(0)
}

pub fn entries(kind: Ipc) -> Result<Vec<(i32, [u64; 16])>> {
    table(kind)
}

pub fn semaphore(id: i32, index: u64, op: i32) -> Result<u64> {
    extern "C" {
        fn semctl(id: i32, index: i32, op: i32, ...) -> i32;
    }
    // Linux's GETPID, GETVAL, GETNCNT, and GETZCNT, and FreeBSD's.
    let op = match op {
        11 => 4,
        12 => 5,
        14 => 3,
        15 => 7,
        _ => return Err(Error::from_raw_os_error(EINVAL)),
    };
    // SAFETY: these four requests take scalar arguments only.
    let value = unsafe { semctl(id, index as i32, op) };
    if value < 0 {
        return Err(Error::last_os_error());
    }
    Ok(value as u64)
}

#[cfg(test)]
mod tests {
    use super::super::{
        ipc_create, ipc_ctl, ipc_entries, ipc_key, ipc_key_bits, semaphore_status, Ipc, Query,
    };

    extern "C" {
        fn msgget(key: i64, flags: i32) -> i32;
        fn semget(key: i64, count: i32, flags: i32) -> i32;
        fn shmget(key: i64, size: usize, flags: i32) -> i32;
        fn semop(id: i32, ops: *mut [u16; 3], count: usize) -> i32;
        fn shmat(id: i32, address: *const u8, flags: i32) -> *mut u8;
        fn shmdt(address: *const u8) -> i32;
        fn msgsnd(id: i32, message: *const u64, size: usize, flags: i32) -> i32;
    }

    fn row(kind: Ipc, id: i32) -> Option<[u64; 16]> {
        let rows = ipc_entries(kind).unwrap();
        rows.into_iter().find(|(n, _)| *n == id).map(|(_, r)| r)
    }

    #[test]
    fn objects_appear_in_linux_records() {
        let me = u64::from(std::process::id());
        let uid = u64::from(crate::user_ids().1);

        let id = ipc_create(Ipc::Queue, 0, 0, 0o640).unwrap();
        // struct msgbuf: a type, and then the data.
        // SAFETY: the message is live, and holds 8 bytes after its type.
        assert_eq!(unsafe { msgsnd(id, [1u64, 7].as_ptr(), 5, 0) }, 0);
        let r = row(Ipc::Queue, id).unwrap();
        assert_eq!((r[0] >> 32, r[2] >> 32), (uid, 0o640));
        assert_eq!((r[9], r[10], r[12] as u32), (5, 1, me as u32));
        assert!(r[6] != 0 && r[7] == 0 && r[8] != 0);
        assert_eq!(ipc_ctl(Ipc::Queue, id, Query::ById).unwrap().1, r);
        let (_, all) = ipc_ctl(Ipc::Queue, 0, Query::Usage).unwrap();
        assert!(all[0] as u32 >= 1 && all[0] >> 32 >= 1 && all[3] >= 5);
        ipc_ctl(Ipc::Queue, id, Query::Remove).unwrap();
        assert!(row(Ipc::Queue, id).is_none());

        let id = ipc_create(Ipc::Memory, 0, 8192, 0o600).unwrap();
        // SAFETY: a null address lets the kernel choose; nothing reads it.
        let at = unsafe { shmat(id, std::ptr::null(), 0) };
        assert_ne!(at as isize, -1);
        let r = row(Ipc::Memory, id).unwrap();
        assert_eq!((r[6], r[10] as u32, r[10] >> 32, r[11]), (8192, me as u32, me, 1));
        assert_eq!(r[2] >> 32, 0o600);
        // Removed, but attached: Linux's SHM_DEST.
        ipc_ctl(Ipc::Memory, id, Query::Remove).unwrap();
        assert_eq!(row(Ipc::Memory, id).unwrap()[2] >> 32, 0o1600);
        // SAFETY: the address came from shmat(2), and nothing refers to it.
        assert_eq!(unsafe { shmdt(at) }, 0);
        assert!(row(Ipc::Memory, id).is_none());

        let id = ipc_create(Ipc::Semaphore, 0, 3, 0o600).unwrap();
        // SAFETY: one struct sembuf: semaphore 1, plus 4, no flags.
        assert_eq!(unsafe { semop(id, &mut [1, 4, 0], 1) }, 0);
        let r = row(Ipc::Semaphore, id).unwrap();
        let (changed, count) = if cfg!(target_arch = "x86_64") { (8, 10) } else { (7, 8) };
        assert_eq!(r[count], 3);
        assert!(r[6] != 0 && r[changed] != 0);
        assert_eq!(semaphore_status(id, 0).unwrap()[0], 0);
        assert_eq!(semaphore_status(id, 1).unwrap(), [4, 0, 0, me]);
        ipc_ctl(Ipc::Semaphore, id, Query::Remove).unwrap();
        assert!(row(Ipc::Semaphore, id).is_none());
    }

    #[test]
    fn a_record_has_the_whole_key() {
        // IPC_CREAT and IPC_EXCL.
        const NEW: i32 = 0o3600;
        // Any program can have taken a key, so one is chosen that nothing has in any table.
        let taken: Vec<_> = [Ipc::Memory, Ipc::Queue, Ipc::Semaphore]
            .into_iter()
            .flat_map(|kind| ipc_entries(kind).unwrap())
            .map(|(_, r)| ipc_key(&r) as u32)
            .collect();
        let free = |key: i64| [key, key + 1, -key].iter().all(|&k| !taken.contains(&(k as u32)));
        let low = (i64::from(std::process::id()) + 1..).find(|&key| free(key)).unwrap();
        let wide = low | 1 << 32;
        // SAFETY: these calls take scalar arguments only.
        let make = |kind, key| unsafe {
            match kind {
                Ipc::Queue => msgget(key, NEW),
                Ipc::Semaphore => semget(key, 1, NEW),
                Ipc::Memory => shmget(key, 4096, NEW),
            }
        };
        for (kind, keys) in [
            (Ipc::Memory, [low, wide, -low]),
            // The kernel keeps the low half of these.
            (Ipc::Queue, [low, -low, wide + 1]),
            (Ipc::Semaphore, [low, -low, wide + 1]),
        ] {
            let ids = keys.map(|key| make(kind, key));
            let rows = ipc_entries(kind).unwrap();
            for id in ids {
                ipc_ctl(kind, id, Query::Remove).unwrap();
            }
            let mask = u64::MAX >> (64 - ipc_key_bits(kind));
            for (id, key) in ids.into_iter().zip(keys) {
                let same: Vec<_> = rows
                    .iter()
                    .filter(|(_, r)| ipc_key(r) == key as u64 & mask)
                    .map(|(n, _)| *n)
                    .collect();
                assert_eq!(same, [id], "{key:#x}");
            }
        }
    }

    #[test]
    fn a_slot_number_is_refused() {
        for kind in [Ipc::Queue, Ipc::Memory, Ipc::Semaphore] {
            assert!(ipc_ctl(kind, 0, Query::ByIndex).is_err());
        }
    }

    #[test]
    fn limits_are_in_range() {
        let r = ipc_ctl(Ipc::Queue, 0, Query::Limits).unwrap().1;
        assert!(r[1] as u32 > 0 && r[1] >> 32 > 0 && r[2] as u32 > 0);
        let r = ipc_ctl(Ipc::Memory, 0, Query::Limits).unwrap().1;
        assert!(r[0] > 4096 && r[1] == 1 && r[2] > 0 && r[4] > 0);
        let r = ipc_ctl(Ipc::Semaphore, 0, Query::Limits).unwrap().1;
        assert!(r[0] >> 32 > 0 && r[1] as u32 > 0 && r[2] >> 32 > 0 && r[4] == 32767);
    }
}
