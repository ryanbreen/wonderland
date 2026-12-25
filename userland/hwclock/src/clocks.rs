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
        let mut file = File::create(path).map_err(|e| ("open", e))?;
        file.write_all(data).map_err(|e| ("update", e))
    }
}
