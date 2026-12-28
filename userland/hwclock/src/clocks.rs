//! The system clock and the hardware clock, and what hwclock asks of them.
use crate::moment::Moment;
use bu_sys::klog::{self, RtcTime};
use bu_time::Zone;
use std::{
    ffi::OsStr,
    fs::File,
    io::{self, Write},
    os::fd::{AsFd, AsRawFd},
    path::Path,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

pub trait Clocks {
    /// The system clock, which anything may step at any time.
    fn now(&mut self) -> Moment;
    /// The system clock when this was first asked, and the time that passed since, with the
    /// time that the machine slept. No step changes it.
    fn steady(&mut self) -> Moment;
    fn sleep(&mut self, time: Duration);
    /// The zone of local time.
    fn zone(&self) -> Zone;
    /// Open a hardware clock, and give its descriptor's number, for messages.
    fn open(&mut self, device: &OsStr) -> io::Result<i32>;
    /// Let others open it.
    fn close(&mut self) {}
    /// What sysfs calls the clock, or nothing where it does not know.
    fn name(&mut self, device: &OsStr) -> Option<String>;
    fn read(&mut self) -> io::Result<RtcTime>;
    fn write(&mut self, time: &RtcTime) -> io::Result<()>;
    /// Have the clock interrupt at each new second, or end that.
    fn ticks(&mut self, on: bool) -> io::Result<()>;
    /// Wait for the interrupt, and say whether it came.
    fn tick(&mut self, limit: Duration) -> io::Result<bool>;
    fn voltage(&mut self) -> io::Result<u32>;
    fn clear_voltage(&mut self) -> io::Result<()>;
    fn parameter(&mut self, parameter: u64, index: u32) -> io::Result<u64>;
    fn set_parameter(&mut self, parameter: u64, index: u32, value: u64) -> io::Result<()>;
    fn set_system(&mut self, time: Moment) -> io::Result<()>;
    /// Tell the kernel its time zone, in minutes west of UTC.
    fn set_zone(&mut self, minutes_west: i32) -> io::Result<()>;
    fn load(&mut self, path: &Path) -> io::Result<Vec<u8>>;
    /// Write a file, or say whether it failed to open or to update.
    fn store(&mut self, path: &Path, data: &[u8]) -> Result<(), (&'static str, io::Error)>;
}

#[derive(Default)]
pub struct Machine {
    device: Option<File>,
    start: Option<(Moment, Moment)>,
}

impl Machine {
    fn device(&self) -> io::Result<&File> {
        self.device
            .as_ref()
            .ok_or_else(|| io::ErrorKind::NotFound.into())
    }
}

impl Clocks for Machine {
    fn now(&mut self) -> Moment {
        match SystemTime::now().duration_since(UNIX_EPOCH) {
            Ok(d) => Moment::new(d.as_secs() as i64, d.subsec_micros().into()),
            Err(e) => {
                let d = e.duration();
                Moment::new(-(d.as_secs() as i64), -i64::from(d.subsec_micros()))
            }
        }
    }
    fn steady(&mut self) -> Moment {
        let time = klog::boot_time().expect("the clock since the start of the machine");
        let boot = Moment::new(time.tv_sec, time.tv_nsec / 1000);
        let now = self.now();
        let (start, first) = *self.start.get_or_insert((now, boot));
        start.and(Moment::new(boot.sec - first.sec, boot.micro - first.micro))
    }
    fn sleep(&mut self, time: Duration) {
        std::thread::sleep(time);
    }
    fn zone(&self) -> Zone {
        // The C library takes a zone that it does not know for UTC.
        let tz = std::env::var("TZ").ok();
        Zone::load(tz.as_deref()).unwrap_or_else(|_| Zone::utc())
    }
    fn open(&mut self, device: &OsStr) -> io::Result<i32> {
        let file = File::open(device)?;
        let number = file.as_raw_fd();
        self.device = Some(file);
        Ok(number)
    }
    fn close(&mut self) {
        self.device = None;
    }
    fn name(&mut self, device: &OsStr) -> Option<String> {
        let clock = Path::new("/sys/class/rtc").join(Path::new(device).file_name()?);
        let name = std::fs::read_to_string(clock.join("name")).ok()?;
        Some(name.trim_end().to_owned()).filter(|name| !name.is_empty())
    }
    fn read(&mut self) -> io::Result<RtcTime> {
        klog::rtc_read(self.device()?.as_fd())
    }
    fn write(&mut self, time: &RtcTime) -> io::Result<()> {
        klog::rtc_set(self.device()?.as_fd(), time)
    }
    fn ticks(&mut self, on: bool) -> io::Result<()> {
        klog::rtc_ticks(self.device()?.as_fd(), on)
    }
    fn tick(&mut self, limit: Duration) -> io::Result<bool> {
        let ready =
            bu_sys::terminal::poll_inputs(&[self.device()?.as_fd()], limit.as_millis() as i32)?;
        Ok(ready.contains(&true))
    }
    fn voltage(&mut self) -> io::Result<u32> {
        klog::rtc_voltage(self.device()?.as_fd())
    }
    fn clear_voltage(&mut self) -> io::Result<()> {
        klog::rtc_voltage_clear(self.device()?.as_fd())
    }
    fn parameter(&mut self, parameter: u64, index: u32) -> io::Result<u64> {
        klog::rtc_parameter(self.device()?.as_fd(), parameter, index)
    }
    fn set_parameter(&mut self, parameter: u64, index: u32, value: u64) -> io::Result<()> {
        klog::rtc_parameter_set(self.device()?.as_fd(), parameter, index, value)
    }
    fn set_system(&mut self, time: Moment) -> io::Result<()> {
        let time = bu_sys::Timespec {
            tv_sec: time.sec,
            tv_nsec: time.micro * 1000,
        };
        // CLOCK_REALTIME, clock_settime(2).
        bu_sys::set_clock_time(0, &time)
    }
    fn set_zone(&mut self, minutes_west: i32) -> io::Result<()> {
        klog::set_kernel_zone(minutes_west)
    }
    fn load(&mut self, path: &Path) -> io::Result<Vec<u8>> {
        match std::fs::read(path) {
            // A directory has no lines, as for the reference.
            Err(e) if e.kind() == io::ErrorKind::IsADirectory => Ok(Vec::new()),
            data => data,
        }
    }
    fn store(&mut self, path: &Path, data: &[u8]) -> Result<(), (&'static str, io::Error)> {
        if replace(path, data).map_err(|e| ("update", e))? {
            return Ok(());
        }
        let mut file = File::create(path).map_err(|e| ("open", e))?;
        file.write_all(data).map_err(|e| ("update", e))
    }
}

/// Put a new file in the place of a plain one, so that a full disk or a crash leaves the old
/// drift. The answer is false where only the file itself can be written: a device, one that is
/// mounted by itself, or one in a folder that takes no new files.
fn replace(path: &Path, data: &[u8]) -> io::Result<bool> {
    use std::os::unix::fs::{fchown, MetadataExt, OpenOptionsExt};
    // A link stays, and leads to the new file.
    let path = match std::fs::canonicalize(path) {
        Ok(path) => path,
        Err(e) if e.kind() == io::ErrorKind::NotFound => path.to_path_buf(),
        Err(_) => return Ok(false),
    };
    let known = std::fs::symlink_metadata(&path).ok();
    if known
        .as_ref()
        .is_some_and(|m| !m.is_file() || m.nlink() != 1)
    {
        return Ok(false);
    }
    let Some(name) = path.file_name() else {
        return Ok(false);
    };
    let mut new = name.to_owned();
    new.push(format!(".{}", std::process::id()));
    let new = path.with_file_name(new);
    let mode = known.as_ref().map_or(0o666, |m| m.mode() & 0o777);
    let made = File::options()
        .write(true)
        .create_new(true)
        .mode(mode)
        .open(&new);
    let Ok(mut file) = made else {
        return Ok(false);
    };
    let done = file.write_all(data).and_then(|()| file.sync_all());
    let kept = done.and_then(|()| {
        if let Some(known) = &known {
            let own = file.metadata()?;
            if (own.uid(), own.gid()) != (known.uid(), known.gid()) {
                fchown(&file, Some(known.uid()), Some(known.gid()))?;
            }
            file.set_permissions(known.permissions())?;
        }
        Ok(())
    });
    let moved = kept.map(|()| std::fs::rename(&new, &path).is_ok());
    if !matches!(moved, Ok(true)) {
        let _ = std::fs::remove_file(&new);
    }
    moved
}

#[test]
fn a_file_that_cannot_be_written_whole_stays() {
    use std::os::unix::fs::{symlink, PermissionsExt};
    let folder = std::env::temp_dir().join(format!("hwclock-store-{}", std::process::id()));
    std::fs::create_dir(&folder).unwrap();
    let (file, link) = (folder.join("adjtime"), folder.join("link"));
    std::fs::write(&file, "old").unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o640)).unwrap();
    symlink("adjtime", &link).unwrap();
    // Whoever has the old file open still has all of it.
    let mut open = File::open(&file).unwrap();
    assert!(replace(&link, b"new").unwrap());
    let mut text = String::new();
    io::Read::read_to_string(&mut open, &mut text).unwrap();
    assert_eq!(text, "old");
    assert_eq!(std::fs::read(&link).unwrap(), b"new");
    let mode = std::fs::metadata(&file).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o640);
    assert!(!replace(Path::new("/dev/null"), b"new").unwrap());
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 2);
    std::fs::remove_dir_all(folder).unwrap();
}
