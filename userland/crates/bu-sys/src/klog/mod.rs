//! The kernel log, clock discipline, scheduling, I/O priority, CPU affinity,
//! and the real-time clock: the platform calls behind dmesg, klogd, adjtimex,
//! ntpd, hwclock, chrt, ionice, and taskset.
//!
//! Breenix and Linux share syslog(2), adjtimex(2), the sched_* calls,
//! ioprio_get(2), ioprio_set(2), and rtc(4). macOS and FreeBSD lack them, so
//! their backends report those calls as unsupported, and the suites declare
//! the affected cases in their hosts.tsv. A slew uses adjtime(2) there.
//! FreeBSD has the scheduling calls, with its own numbers, and CPU affinity.

#[cfg(target_os = "breenix")]
mod breenix;
#[cfg(target_os = "freebsd")]
mod freebsd;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(not(any(target_os = "breenix", target_os = "linux")))]
mod macos;

#[cfg(target_os = "breenix")]
use breenix as backend;
#[cfg(target_os = "freebsd")]
use freebsd as backend;
#[cfg(target_os = "linux")]
use linux as backend;
#[cfg(target_os = "macos")]
use macos as backend;

pub use backend::published_rate;

use crate::Timespec;
use std::{io, os::fd::BorrowedFd};

/// syslog(2) control actions that take no buffer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Control {
    Clear,
    ConsoleOff,
    ConsoleOn,
    ConsoleLevel(u8),
}

/// Apply one syslog(2) control action: 5, 6, 7, or 8 with its level.
pub fn control(op: Control) -> io::Result<()> {
    let (action, len) = match op {
        Control::Clear => (5, 0),
        Control::ConsoleOff => (6, 0),
        Control::ConsoleOn => (7, 0),
        Control::ConsoleLevel(level) => (8, usize::from(level)),
    };
    backend::syslog(action, &mut [], len).map(|_| ())
}

/// Read the kernel log ring with syslog(2) action 3, or 4 to clear it too.
/// The buffer is the ring's size (action 10), or `size` when that is smaller.
pub fn snapshot(clear: bool, size: Option<usize>) -> io::Result<Vec<u8>> {
    let capacity = backend::syslog(10, &mut [], 0)?;
    let mut data = vec![0; size.unwrap_or(capacity).min(capacity)];
    let len = data.len();
    let n = backend::syslog(if clear { 4 } else { 3 }, &mut data, len)?;
    data.truncate(n);
    Ok(data)
}

/// Position an open /dev/kmsg: SEEK_DATA starts at the last clear, and
/// SEEK_END skips the records already in the ring.
pub fn position(fd: BorrowedFd<'_>, new_only: bool) -> io::Result<()> {
    const SEEK_END: i32 = 2;
    const SEEK_DATA: i32 = 3;
    backend::seek(fd, if new_only { SEEK_END } else { SEEK_DATA })
}

/// The monotonic clock, which stamps the kernel's records.
pub fn monotonic() -> io::Result<Timespec> {
    let [[tv_sec, tv_nsec], _] = crate::util::clock(1)?;
    Ok(Timespec { tv_sec, tv_nsec })
}

/// A clock that nothing steps, and that goes on while the machine sleeps, unlike
/// `std::time::Instant`: CLOCK_BOOTTIME of clock_gettime(2), or CLOCK_MONOTONIC where
/// that one counts sleep, as macOS says of its own.
pub fn boot_time() -> io::Result<Timespec> {
    let id = if cfg!(any(target_os = "breenix", target_os = "linux")) {
        7
    } else {
        1
    };
    let [[tv_sec, tv_nsec], _] = crate::util::clock(id)?;
    Ok(Timespec { tv_sec, tv_nsec })
}

/// An adjtimex(2) request.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Request {
    Read,
    Rate {
        frequency: Option<i64>,
        tick: Option<i64>,
    },
    /// ADJ_OFFSET_SINGLESHOT: slew the clock by this many microseconds.
    Offset(i64),
}

/// The clock discipline's state after a request.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct State {
    pub offset: i64,
    pub frequency: i64,
    pub status: i32,
    pub tick: i64,
}

/// struct timex of adjtimex(2): the modes say what to set, and the call fills in the rest.
/// The time counts nanoseconds in `part` when `status` has STA_NANO, or microseconds.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Timex {
    pub modes: u32,
    pub offset: i64,
    pub frequency: i64,
    pub max_error: i64,
    pub estimated_error: i64,
    pub status: i32,
    pub constant: i64,
    pub precision: i64,
    pub tolerance: i64,
    pub seconds: i64,
    pub part: i64,
    pub tick: i64,
}

impl Timex {
    pub const OFFSET: u32 = 0x0001;
    pub const FREQUENCY: u32 = 0x0002;
    pub const MAX_ERROR: u32 = 0x0004;
    pub const ESTIMATED_ERROR: u32 = 0x0008;
    pub const STATUS: u32 = 0x0010;
    pub const CONSTANT: u32 = 0x0020;
    pub const TICK: u32 = 0x4000;
    /// ADJ_OFFSET_SINGLESHOT, which stands alone.
    pub const SINGLESHOT: u32 = 0x8001;
    /// Bits of the status: nothing disciplines the clock, and `part` has nanoseconds.
    pub const UNSYNCHRONIZED: i32 = 0x0040;
    pub const NANO: i32 = 0x2000;
}

/// adjtimex(2) with its whole record. The result is the state of the clock, such as
/// TIME_ERROR, 5.
pub fn adjtimex(t: &mut Timex) -> io::Result<i32> {
    let mut tx = [0; 26];
    tx[0] = t.modes.into();
    let fields = [t.offset, t.frequency, t.max_error, t.estimated_error];
    tx[1..5].copy_from_slice(&fields);
    tx[5] = t.status.into();
    (tx[6], tx[11]) = (t.constant, t.tick);
    let state = backend::adjtimex(&mut tx)?;
    *t = Timex {
        // The low half of words 0 and 5 holds an int.
        modes: tx[0] as u32,
        offset: tx[1],
        frequency: tx[2],
        max_error: tx[3],
        estimated_error: tx[4],
        status: tx[5] as i32,
        constant: tx[6],
        precision: tx[7],
        tolerance: tx[8],
        seconds: tx[9],
        part: tx[10],
        tick: tx[11],
    };
    Ok(state)
}

/// adjtimex(2). struct timex is 26 native words on both 64-bit hosts: modes in
/// word 0, offset 1, freq 2, status 5, and tick 11. ADJ_OFFSET_SS_READ
/// (0xa001) and ADJ_OFFSET_SINGLESHOT (0x8001) stand alone; ADJ_FREQUENCY
/// (0x0002) and ADJ_TICK (0x4000) combine.
pub fn adjust(request: Request) -> io::Result<State> {
    let mut tx = [0; 26];
    match request {
        Request::Read => tx[0] = 0xa001,
        Request::Offset(us) => {
            tx[0] = 0x8001;
            tx[1] = us;
        }
        Request::Rate { frequency, tick } => {
            if let Some(f) = frequency {
                tx[0] |= 0x0002;
                tx[2] = f;
            }
            if let Some(t) = tick {
                tx[0] |= 0x4000;
                tx[11] = t;
            }
        }
    }
    backend::adjtimex(&mut tx)?;
    Ok(State {
        offset: tx[1],
        frequency: tx[2],
        // The low half of word 5 holds the int.
        status: tx[5] as i32,
        tick: tx[11],
    })
}

/// Slew the system clock by `nanoseconds` without stepping it: an
/// ADJ_OFFSET_SINGLESHOT adjtimex(2) where the host has one, adjtime(2)
/// elsewhere. Both take whole microseconds.
#[cfg(any(target_os = "breenix", target_os = "linux"))]
pub fn slew(nanoseconds: i64) -> io::Result<()> {
    adjust(Request::Offset(nanoseconds / 1000)).map(drop)
}
#[cfg(not(any(target_os = "breenix", target_os = "linux")))]
pub fn slew(nanoseconds: i64) -> io::Result<()> {
    backend::slew(nanoseconds / 1000)
}

/// ioprio_get(2) for a query, ioprio_set(2) for a packed priority.
pub fn ioprio(which: u32, who: u32, priority: Option<u32>) -> io::Result<u32> {
    backend::ioprio(which, who, priority)
}

pub fn sched_getscheduler(pid: u32) -> io::Result<u32> {
    backend::sched_getscheduler(pid)
}

pub fn sched_getparam(pid: u32) -> io::Result<i32> {
    backend::sched_getparam(pid)
}

pub fn sched_setparam(pid: u32, priority: i32) -> io::Result<()> {
    backend::sched_setparam(pid, priority)
}

pub fn sched_setscheduler(pid: u32, policy: u32, priority: i32) -> io::Result<()> {
    backend::sched_setscheduler(pid, policy, priority)
}

/// The lowest and highest static priority for a policy.
pub fn sched_priority_range(policy: u32) -> io::Result<(i32, i32)> {
    backend::sched_priority_range(policy)
}

pub fn sched_rr_get_interval(pid: u32) -> io::Result<Timespec> {
    backend::sched_rr_get_interval(pid)
}

/// The raw sched_getaffinity(2) call: the number of mask bytes written.
pub fn sched_getaffinity(pid: u32, mask: &mut [u8]) -> io::Result<usize> {
    backend::sched_getaffinity(pid, mask)
}

pub fn sched_setaffinity(pid: u32, mask: &[u8]) -> io::Result<()> {
    backend::sched_setaffinity(pid, mask)
}

/// rtc(4) struct rtc_time: seconds, minutes, hours, day of the month, month
/// (0-11), years since 1900, day of the week, day of the year, and DST flag.
pub type RtcTime = [i32; 9];

/// The fields of a clock on UTC, `seconds` after the start of 1970 or, if negative, before
/// it, or `None` if they cannot hold the year. The calendar is the Gregorian one for all
/// years, and each day has 86,400 seconds (POSIX XBD 4.19).
pub fn rtc_fields(seconds: i64) -> Option<RtcTime> {
    let (day, second) = (seconds.div_euclid(86_400), seconds.rem_euclid(86_400));
    // Count from the first day of the year 1, where a cycle of 400 years begins, each part
    // of which has its longer years last.
    const YEARS: i64 = 1969;
    const EPOCH: i64 = YEARS * 365 + YEARS / 4 - YEARS / 100 + YEARS / 400;
    let day = day + EPOCH;
    // That day was a Monday, and the names count from Sunday.
    let weekday = (day + 1).rem_euclid(7);
    const FOUR: i64 = 4 * 365 + 1;
    const CENTURY: i64 = 25 * FOUR - 1;
    const CYCLE: i64 = 4 * CENTURY + 1;
    let (cycles, rest) = (day.div_euclid(CYCLE), day.rem_euclid(CYCLE));
    // The last day of a cycle, and of four years, would start a fifth part.
    let centuries = (rest / CENTURY).min(3);
    let rest = rest - centuries * CENTURY;
    let (fours, rest) = (rest / FOUR, rest % FOUR);
    let years = (rest / 365).min(3);
    let year_day = rest - years * 365;
    let leap = years == 3 && (fours < 24 || centuries == 3);
    let mut month = 0;
    let mut date = year_day;
    for length in [31, 28 + i64::from(leap), 31, 30, 31, 30, 31, 31, 30, 31, 30] {
        if date < length {
            break;
        }
        date -= length;
        month += 1;
    }
    let year = 1 + 400 * cycles + 100 * centuries + 4 * fours + years;
    Some([
        (second % 60) as i32,
        (second / 60 % 60) as i32,
        (second / 3600) as i32,
        date as i32 + 1,
        month,
        i32::try_from(year - 1900).ok()?,
        weekday as i32,
        year_day as i32,
        0,
    ])
}

/// RTC_RD_TIME, _IOR('p', 0x09, struct rtc_time).
const RTC_RD_TIME: u64 = 0x8024_7009;
/// RTC_SET_TIME, _IOW('p', 0x0a, struct rtc_time).
const RTC_SET_TIME: u64 = 0x4024_700a;

pub fn rtc_read(fd: BorrowedFd<'_>) -> io::Result<RtcTime> {
    let mut t = [0; 9];
    backend::rtc(fd, RTC_RD_TIME, &mut t)?;
    Ok(t)
}

pub fn rtc_set(fd: BorrowedFd<'_>, t: &RtcTime) -> io::Result<()> {
    let mut copy = *t;
    backend::rtc(fd, RTC_SET_TIME, &mut copy)
}

/// rtc(4) struct rtc_wkalrm: whether the alarm is enabled, whether it is
/// pending, and its time. In memory the two flags are the first two bytes,
/// then two bytes of padding align the struct rtc_time that follows.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct RtcAlarm {
    pub enabled: bool,
    pub pending: bool,
    pub time: RtcTime,
}

/// RTC_WKALM_SET, _IOW('p', 0x0f, struct rtc_wkalrm), and RTC_WKALM_RD,
/// _IOR('p', 0x10, struct rtc_wkalrm). rtc(4) names both; the numbers are
/// the published header's encoding of those definitions for the 40-byte
/// record (the libc crate has no binding for them).
const RTC_WKALM_SET: u64 = 0x4028_700f;
const RTC_WKALM_RD: u64 = 0x8028_7010;

impl RtcAlarm {
    fn record(&self) -> [i32; 10] {
        let mut words = [0; 10];
        words[0] = i32::from_ne_bytes([u8::from(self.enabled), u8::from(self.pending), 0, 0]);
        words[1..].copy_from_slice(&self.time);
        words
    }
}

/// Read the wake alarm (RTC_WKALM_RD).
pub fn rtc_alarm_read(fd: BorrowedFd<'_>) -> io::Result<RtcAlarm> {
    let mut words = [0; 10];
    backend::rtc_alarm(fd, RTC_WKALM_RD, &mut words)?;
    let flags = words[0].to_ne_bytes();
    let mut time = [0; 9];
    time.copy_from_slice(&words[1..]);
    Ok(RtcAlarm {
        enabled: flags[0] != 0,
        pending: flags[1] != 0,
        time,
    })
}

/// Set, or with `enabled` false clear, the wake alarm (RTC_WKALM_SET).
pub fn rtc_alarm_set(fd: BorrowedFd<'_>, alarm: &RtcAlarm) -> io::Result<()> {
    backend::rtc_alarm(fd, RTC_WKALM_SET, &mut alarm.record())
}

/// RTC_UIE_ON and RTC_UIE_OFF, _IO('p', 0x03) and _IO('p', 0x04).
const RTC_UIE_ON: u64 = 0x7003;
const RTC_UIE_OFF: u64 = 0x7004;
/// RTC_VL_READ, _IOR('p', 0x13, unsigned int), and RTC_VL_CLR, _IO('p', 0x14).
const RTC_VL_READ: u64 = 0x8004_7013;
const RTC_VL_CLR: u64 = 0x7014;
/// RTC_PARAM_GET and RTC_PARAM_SET, _IOW('p', 0x13, struct rtc_param) and
/// _IOW('p', 0x14, struct rtc_param). The record is 24 bytes: the parameter
/// and its value, a u64 each, then a u32 index and padding.
const RTC_PARAM_GET: u64 = 0x4018_7013;
const RTC_PARAM_SET: u64 = 0x4018_7014;

/// Have the clock interrupt at each new second, which makes the device readable
/// (RTC_UIE_ON), or end that (RTC_UIE_OFF).
pub fn rtc_ticks(fd: BorrowedFd<'_>, on: bool) -> io::Result<()> {
    let request = if on { RTC_UIE_ON } else { RTC_UIE_OFF };
    backend::rtc_request(fd, request, &mut [0; 3])
}

/// The bits that tell of a low voltage (RTC_VL_READ).
pub fn rtc_voltage(fd: BorrowedFd<'_>) -> io::Result<u32> {
    let mut words = [0; 3];
    backend::rtc_request(fd, RTC_VL_READ, &mut words)?;
    // The kernel writes an unsigned int, on a little-endian processor the low half.
    Ok(words[0] as u32)
}

pub fn rtc_voltage_clear(fd: BorrowedFd<'_>) -> io::Result<()> {
    backend::rtc_request(fd, RTC_VL_CLR, &mut [0; 3])
}

pub fn rtc_parameter(fd: BorrowedFd<'_>, parameter: u64, index: u32) -> io::Result<u64> {
    let mut words = [parameter, 0, index.into()];
    backend::rtc_request(fd, RTC_PARAM_GET, &mut words)?;
    Ok(words[1])
}

pub fn rtc_parameter_set(
    fd: BorrowedFd<'_>,
    parameter: u64,
    index: u32,
    value: u64,
) -> io::Result<()> {
    let mut words = [parameter, value, index.into()];
    backend::rtc_request(fd, RTC_PARAM_SET, &mut words)
}

#[test]
fn clock_fields_follow_the_calendar() {
    // Walk through 900 years day by day, with the rules alone: 365 days, and one more in a
    // year that 4 divides, unless 100 does and 400 does not.
    let (mut year, mut month, mut date, mut year_day) = (1500, 0, 1, 0);
    // 1500-01-01 was a Monday, 171,664 days before 1970.
    for day in -171_664..157_100_i64 {
        let weekday = (day + 171_665).rem_euclid(7) as i32;
        let second = day.rem_euclid(86_400) as i32;
        let clock = [second % 60, second / 60 % 60, second / 3600];
        let expected = [clock[0], clock[1], clock[2], date, month, year - 1900, weekday, year_day, 0];
        assert_eq!(rtc_fields(day * 86_400 + i64::from(second)), Some(expected), "{day}");
        let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
        let length = match month {
            1 => 28 + i32::from(leap),
            3 | 5 | 8 | 10 => 30,
            _ => 31,
        };
        (date, year_day) = (date + 1, year_day + 1);
        if date > length {
            (month, date) = (month + 1, 1);
        }
        if month == 12 {
            (year, month, year_day) = (year + 1, 0, 0);
        }
    }
    let last = [59, 59, 23, 31, 11, i32::MAX];
    let end = rtc_fields(67_768_036_191_676_799).unwrap();
    assert_eq!(end[..6], last);
    for past in [67_768_036_191_676_800, i64::MAX, i64::MIN] {
        assert_eq!(rtc_fields(past), None);
    }
}

/// Tell the kernel its time zone, in minutes west of UTC, with settimeofday(2)
/// and no time. The first such call after a boot also moves the system clock by
/// that much, unless it is 0. Only Linux and Breenix keep a zone.
pub fn set_kernel_zone(minutes_west: i32) -> io::Result<()> {
    backend::set_zone(minutes_west)
}

/// Store 0 to one byte per page of `buffer`, so its pages are resident before
/// a reader times or measures it. Callers pass a newly allocated buffer of 0
/// bytes; the store is volatile, so the compiler keeps it although the byte
/// already holds 0.
pub fn make_resident(buffer: &mut [u8]) {
    const PAGE: usize = 4096;
    let base = buffer.as_mut_ptr();
    for offset in (0..buffer.len())
        .step_by(PAGE)
        .chain(buffer.len().checked_sub(1))
    {
        // SAFETY: offset is below buffer.len(), inside the exclusive slice.
        unsafe { base.add(offset).write_volatile(0) };
    }
}
