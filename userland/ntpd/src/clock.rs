//! The system's clock, behind the calls that move it.
use crate::discipline::Clock;
use std::{
    io,
    time::{SystemTime, UNIX_EPOCH},
};

#[derive(Default)]
pub(super) struct Kernel {
    /// What was too little for the last call, in seconds.
    carry: f64,
    /// The rate, where the kernel has none and the daemon does its work.
    #[cfg(not(any(target_os = "linux", target_os = "breenix")))]
    rate: f64,
}

impl Kernel {
    /// The whole microseconds of a correction. The rest is for the next one.
    fn micros(&mut self, seconds: f64) -> i64 {
        let whole = ((seconds + self.carry) * 1e6).round();
        self.carry += seconds - whole / 1e6;
        whole as i64
    }
}

impl Clock for Kernel {
    fn step(&mut self, seconds: f64) -> io::Result<()> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_err(io::Error::other)?;
        let target = now.as_nanos() as i128 + (seconds * 1e9) as i128;
        let tv_sec = i64::try_from(target.div_euclid(1_000_000_000)).map_err(io::Error::other)?;
        let tv_nsec = target.rem_euclid(1_000_000_000) as i64;
        self.carry = 0.0;
        bu_sys::set_clock_time(0, &bu_sys::Timespec { tv_sec, tv_nsec })
            .map_err(|e| denied("clock_settime", e))
    }

    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    fn slew(&mut self, seconds: f64, _: f64) -> io::Result<()> {
        use bu_sys::klog::{adjtimex, Timex};
        let offset = self.micros(seconds);
        if offset == 0 {
            return Ok(());
        }
        let mut request = Timex { modes: Timex::SINGLESHOT, offset, ..Timex::default() };
        adjtimex(&mut request).map_err(|e| denied("adjtimex", e))?;
        // The kernel gives back what it had not done yet, and forgets it.
        self.carry += request.offset as f64 / 1e6;
        Ok(())
    }
    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    fn rate(&mut self, rate: f64) -> io::Result<()> {
        use bu_sys::klog::{adjtimex, Timex};
        // Millionths, with 16 bits of fraction.
        let frequency = (rate * 1e6 * 65536.0).round() as i64;
        let mut request = Timex { modes: Timex::FREQUENCY, frequency, ..Timex::default() };
        adjtimex(&mut request).map_err(|e| denied("adjtimex", e)).map(drop)
    }
    /// With its status in order, Linux copies the time to the battery clock
    /// and other programs can read how good it is.
    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    fn tell(&mut self, error: f64, jitter: f64, leap: u8, tai: i32) -> io::Result<()> {
        use bu_sys::klog::{adjtimex, Timex};
        const INSERT: i32 = 0x10;
        const DELETE: i32 = 0x20;
        const TAI: u32 = 0x80;
        let status = [0, INSERT, DELETE, Timex::UNSYNCHRONIZED][usize::from(leap & 3)];
        let mut request = Timex {
            modes: Timex::MAX_ERROR | Timex::ESTIMATED_ERROR | Timex::STATUS,
            max_error: (error * 1e6) as i64,
            estimated_error: (jitter * 1e6) as i64,
            status,
            ..Timex::default()
        };
        if tai != 0 {
            request.modes |= TAI;
            request.constant = tai.into();
        }
        adjtimex(&mut request).map_err(|e| denied("adjtimex", e)).map(drop)
    }

    #[cfg(not(any(target_os = "linux", target_os = "breenix")))]
    fn slew(&mut self, seconds: f64, passed: f64) -> io::Result<()> {
        let micros = self.micros(seconds + self.rate * passed);
        if micros == 0 {
            return Ok(());
        }
        bu_sys::klog::slew(micros * 1000).map_err(|e| denied("adjtime", e))
    }
    #[cfg(not(any(target_os = "linux", target_os = "breenix")))]
    fn rate(&mut self, rate: f64) -> io::Result<()> {
        self.rate = rate;
        Ok(())
    }
    #[cfg(not(any(target_os = "linux", target_os = "breenix")))]
    fn tell(&mut self, _: f64, _: f64, _: u8, _: i32) -> io::Result<()> {
        Ok(())
    }
}

fn denied(call: &str, e: io::Error) -> io::Error {
    let reason = match e.raw_os_error() {
        Some(bu_sys::errno::EPERM) => "Operation not permitted".into(),
        _ => bu_diag::file_error(&e),
    };
    io::Error::new(e.kind(), format!("{call}: {reason}"))
}
