//! FreeBSD backend. sched_setscheduler(2) and its family are POSIX's, with
//! FreeBSD's own policy numbers, and CPU affinity is cpuset_getaffinity(2) and
//! cpuset_setaffinity(2). The numbers are the rust-lang libc crate's. The
//! kernel log is the sysctl(3) variable kern.msgbuf, which can only be read. The
//! clock discipline, I/O priority, and rtc(4) have no counterpart here.
use crate::Timespec;
use std::io::{Error, ErrorKind, Result};

pub use super::macos::{
    adjtimex, ioprio, published_rate, rtc, rtc_alarm, rtc_request, seek, set_zone, slew,
};

use crate::numbers;

mod c {
    // struct sched_param is one int, the priority.
    extern "C" {
        pub fn sched_getparam(pid: i32, priority: *mut i32) -> i32;
        pub fn sched_setparam(pid: i32, priority: *const i32) -> i32;
        pub fn sched_setscheduler(pid: i32, policy: i32, priority: *const i32) -> i32;
        pub fn sched_rr_get_interval(pid: i32, interval: *mut i64) -> i32;
        pub fn cpuset_getaffinity(
            level: i32,
            which: i32,
            id: i64,
            size: usize,
            mask: *mut u8,
        ) -> i32;
        pub fn cpuset_setaffinity(
            level: i32,
            which: i32,
            id: i64,
            size: usize,
            mask: *const u8,
        ) -> i32;
    }
}

fn checked(value: i32) -> Result<i32> {
    if value < 0 {
        return Err(Error::last_os_error());
    }
    Ok(value)
}
fn invalid() -> Error {
    // intro(2): EINVAL.
    Error::from_raw_os_error(22)
}

/// The lines of kern.msgbuf as syslog(2) of Linux has them, with a priority and a time that has
/// a fraction. FreeBSD writes no fraction where kern.msgbuf_show_timestamp is 1.
fn linux_text(log: &[u8]) -> Vec<u8> {
    let mut text = Vec::with_capacity(log.len() * 2);
    for line in log.split_inclusive(|&b| b == b'\n').filter(|line| *line != b"\n") {
        let priority = match line.iter().position(|&b| b == b'>') {
            Some(end) if line.starts_with(b"<") => end + 1,
            _ => 0,
        };
        let (priority, line) = line.split_at(priority);
        text.extend_from_slice(if priority.is_empty() { b"<6>" } else { priority });
        let digits = line.iter().skip(1).take_while(|b| b.is_ascii_digit()).count();
        match line.split_at_checked(digits + 1) {
            Some((time, rest)) if digits > 0 && time[0] == b'[' && rest.starts_with(b"] ") => {
                text.extend_from_slice(time);
                text.extend_from_slice(b".000000");
                text.extend_from_slice(rest);
            }
            _ => text.extend_from_slice(line),
        }
    }
    text
}

#[test]
fn lines_get_a_priority_and_a_whole_time() {
    let log = b"plain\n[12] second\n<118>[3.000450] user\n\n<5>[x] text\n[12]none\n";
    let text = b"<6>plain\n<6>[12.000000] second\n<118>[3.000450] user\n<5>[x] text\n<6>[12]none\n";
    assert_eq!(linux_text(log), text);
}

/// syslog(2) of Linux: 10 is the size of the log, 3 reads its last lines, 5 clears it, and 4 does
/// both. The variable kern.msgbuf_clear clears it, which only root may write. Nothing reads and
/// clears it in one step, so 4 clears it right after the reading. A line of
/// kern.msgbuf that a program wrote starts with its priority, as in `<118>`. The kernel's own
/// have none, and get the 6 of an information.
pub fn syslog(action: i32, buffer: &mut [u8], _: usize) -> Result<usize> {
    let clear = || crate::sysctl::write(c"kern.msgbuf_clear", 1);
    match action {
        3 | 4 | 10 => {}
        5 => return clear().map(|()| 0),
        _ => return Err(ErrorKind::Unsupported.into()),
    }
    let log = crate::sysctl::read(&crate::sysctl::mib(c"kern.msgbuf")?)?;
    if action == 4 {
        clear()?;
    }
    let text = linux_text(log.strip_suffix(&[0]).unwrap_or(&log));
    if action == 10 {
        // Room for the whole log, whatever comes until it is read.
        let size = crate::sysctl::read(&crate::sysctl::mib(c"kern.msgbufsize")?)?;
        let size = <[u8; 4]>::try_from(&size[..]).map_or(0, i32::from_ne_bytes);
        return Ok(text.len() + usize::try_from(size).unwrap_or(0).max(4096));
    }
    let last = &text[text.len().saturating_sub(buffer.len())..];
    buffer[..last.len()].copy_from_slice(last);
    Ok(last.len())
}

/// Linux's SCHED_OTHER, SCHED_FIFO, and SCHED_RR are 0, 1, and 2. Its other
/// policies, and its flag that resets the policy on fork, do not exist here.
const POLICIES: [i32; 3] = [2, 1, 3];

fn native(policy: u32) -> Result<i32> {
    POLICIES.get(policy as usize).copied().ok_or_else(invalid)
}

pub fn sched_getscheduler(pid: u32) -> Result<u32> {
    let policy = checked(numbers::sched_getscheduler(pid as i32))?;
    let found = POLICIES.iter().position(|&p| p == policy);
    found.map(|n| n as u32).ok_or_else(invalid)
}

pub fn sched_getparam(pid: u32) -> Result<i32> {
    let mut priority = 0;
    // SAFETY: the call writes one int to the private value.
    checked(unsafe { c::sched_getparam(pid as i32, &mut priority) })?;
    // Under SCHED_OTHER this is the value of the scheduler itself, not one that
    // anybody set.
    Ok(if sched_getscheduler(pid)? == 0 { 0 } else { priority })
}

pub fn sched_setparam(pid: u32, priority: i32) -> Result<()> {
    // SAFETY: the call reads one int, which outlives it.
    checked(unsafe { c::sched_setparam(pid as i32, &priority) }).map(drop)
}

pub fn sched_setscheduler(pid: u32, policy: u32, priority: i32) -> Result<()> {
    // The kernel lets only root ask, even for the policy already in force.
    // SCHED_OTHER takes no priority, so then there is nothing to change.
    if policy == 0 && priority == 0 && sched_getscheduler(pid)? == 0 {
        return Ok(());
    }
    let policy = native(policy)?;
    // SAFETY: the call reads one int, which outlives it.
    checked(unsafe { c::sched_setscheduler(pid as i32, policy, &priority) }).map(drop)
}

pub fn sched_priority_range(policy: u32) -> Result<(i32, i32)> {
    let policy = native(policy)?;
    Ok((
        checked(numbers::sched_get_priority_min(policy))?,
        checked(numbers::sched_get_priority_max(policy))?,
    ))
}

pub fn sched_rr_get_interval(pid: u32) -> Result<Timespec> {
    let mut time = [0i64; 2];
    // SAFETY: the call writes one struct timespec, two 64-bit integers.
    checked(unsafe { c::sched_rr_get_interval(pid as i32, time.as_mut_ptr()) })?;
    Ok(Timespec {
        tv_sec: time[0],
        tv_nsec: time[1],
    })
}

/// cpuset_t: CPU_SETSIZE is 1024 bits, and a shorter mask can fail (ERANGE).
type Set = [u8; 128];
/// The C type holds longs.
#[repr(C, align(8))]
struct Mask(Set);
/// CPU_LEVEL_ROOT is every processor that the process may ever use, and
/// CPU_LEVEL_WHICH the mask of the object itself.
const ROOT: i32 = 1;
const WHICH: i32 = 3;

/// CPU_WHICH_TID (1) or CPU_WHICH_PID (2), and the ID. Thread IDs start past
/// the highest process ID, 99999, and -1 is the caller.
fn object(id: u32) -> (i32, i64) {
    match id {
        0 => (2, -1),
        1..=99999 => (2, id.into()),
        _ => (1, id.into()),
    }
}

fn affinity(level: i32, id: u32) -> Result<Set> {
    let mut set = Mask([0; 128]);
    let (which, id) = object(id);
    // SAFETY: the call writes at most the size of the private set.
    checked(unsafe { c::cpuset_getaffinity(level, which, id, 128, set.0.as_mut_ptr()) })?;
    Ok(set.0)
}

pub fn sched_getaffinity(pid: u32, mask: &mut [u8]) -> Result<usize> {
    fill(mask, &affinity(WHICH, pid)?)
}

/// As sched_getaffinity(2) does on Linux, refuse a buffer that cannot hold
/// every processor in the set.
fn fill(mask: &mut [u8], set: &Set) -> Result<usize> {
    let len = mask.len().min(set.len());
    if set[len..].iter().any(|&b| b != 0) {
        return Err(invalid());
    }
    mask[..len].copy_from_slice(&set[..len]);
    Ok(len)
}

/// Linux leaves out the processors that the machine lacks, and refuses a set
/// that is then empty. FreeBSD refuses any of them.
pub fn sched_setaffinity(pid: u32, mask: &[u8]) -> Result<()> {
    let mut set = affinity(ROOT, pid)?;
    for (n, byte) in set.iter_mut().enumerate() {
        *byte &= mask.get(n).copied().unwrap_or(0);
    }
    if set.iter().all(|&b| b == 0) {
        return Err(invalid());
    }
    let (which, id) = object(pid);
    let set = Mask(set);
    // SAFETY: the call reads the whole set, which outlives it.
    checked(unsafe { c::cpuset_setaffinity(WHICH, which, id, 128, set.0.as_ptr()) }).map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_thread_keeps_to_one_processor() {
        // The set belongs to a process, so a child would keep the change. A
        // thread's own set is changed and read by its ID.
        extern "C" {
            fn pthread_getthreadid_np() -> i32;
        }
        std::thread::spawn(|| {
            // SAFETY: the call takes nothing and returns the caller's ID.
            let id = unsafe { pthread_getthreadid_np() } as u32;
            let mut all = [0; 128];
            assert_eq!(sched_getaffinity(id, &mut all).unwrap(), 128);
            let first = all.iter().position(|&b| b != 0).unwrap();
            let lowest = all[first] & all[first].wrapping_neg();
            // Processors that do not exist are left out. Others may exist, and be kept from this
            // test.
            let absent = affinity(ROOT, id).unwrap().map(|b| !b);
            let mut wanted = absent;
            wanted[first] |= lowest;
            sched_setaffinity(id, &wanted).unwrap();
            let mut found = [0; 128];
            sched_getaffinity(id, &mut found).unwrap();
            let mut one = [0; 128];
            one[first] = lowest;
            assert_eq!(found, one);
            assert!(sched_setaffinity(id, &absent).is_err());
        })
        .join()
        .unwrap();
    }

    #[test]
    fn a_short_buffer_must_hold_the_whole_set() {
        let mut set: Set = [0; 128];
        set[0] = 5;
        assert_eq!(fill(&mut [0; 8], &set).unwrap(), 8);
        // Processor 127.
        set[15] = 0x80;
        assert!(fill(&mut [0; 8], &set).is_err());
        let mut mask = [0; 1024];
        assert_eq!(fill(&mut mask, &set).unwrap(), 128);
        assert_eq!((mask[0], mask[15]), (5, 0x80));
    }

    #[test]
    fn policies_have_linux_numbers() {
        assert_eq!(sched_getscheduler(0).unwrap(), 0);
        for policy in 0..3 {
            let (low, high) = sched_priority_range(policy).unwrap();
            assert!(low < high);
        }
        assert!(sched_priority_range(3).is_err());
        sched_setscheduler(0, 0, 0).unwrap();
        assert!(sched_getparam(0).is_ok());
    }
}
