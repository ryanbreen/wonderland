//! Keep the battery clock with the system clock after each step, so the next
//! boot starts close. rtc(4) keeps UTC as broken-down time with whole seconds,
//! so the write waits for the system clock's next second edge.
use bu_sys::klog::rtc_fields as calendar;
use std::{fs::OpenOptions, io, os::fd::AsFd, path::Path, time::Duration};

/// Write the next whole second of the system clock to `device`. On a host
/// without that device, the write is skipped.
pub(super) fn write(device: &Path) -> io::Result<()> {
    let file = match OpenOptions::new().write(true).open(device) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
        r => r?,
    };
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(io::Error::other)?;
    std::thread::sleep(Duration::from_nanos(u64::from(
        1_000_000_000 - now.subsec_nanos(),
    )));
    let second = i64::try_from(now.as_secs()).map_err(io::Error::other)? + 1;
    let value = calendar(second).ok_or_else(|| io::Error::other("time out of the RTC's range"))?;
    bu_sys::klog::rtc_set(file.as_fd(), &value)
}

#[test]
fn calendar_dates() {
    // The epoch, a leap day, the day after it, and the last second of 2099.
    assert_eq!(calendar(0), Some([0, 0, 0, 1, 0, 70, 4, 0, 0]));
    assert_eq!(calendar(951_782_400), Some([0, 0, 0, 29, 1, 100, 2, 59, 0]));
    assert_eq!(
        calendar(951_868_799 + 1),
        Some([0, 0, 0, 1, 2, 100, 3, 60, 0])
    );
    assert_eq!(
        calendar(4_102_444_799),
        Some([59, 59, 23, 31, 11, 199, 4, 364, 0])
    );
    assert_eq!(calendar(-1), Some([59, 59, 23, 31, 11, 69, 3, 364, 0]));
}
