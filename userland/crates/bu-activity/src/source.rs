//! Where the readings of a report come from, and when each one is due.
use super::*;
use bu_sys::{
    handlers::caught,
    signal::{sigaction, Sigaction, SIGCHLD, SIGINT},
};
use std::{
    os::unix::process::ExitStatusExt,
    process::{Child, Command},
    time::{Duration, Instant},
};

pub(super) trait Source {
    /// The proc(5) files of this reading. Those of sysfs(5) are beside them.
    fn proc(&self) -> &Proc;
    fn now(&self) -> Result<u64>;
    /// Waits for the next reading. After an interrupt there is none, and a report ends
    /// with its averages.
    fn next(&mut self) -> Result<bool>;
}
pub(super) struct Live {
    pub proc: Proc,
    interval: Duration,
    due: Instant,
    interrupts: u32,
    /// The program that pidstat -e runs. The readings end with it.
    child: Option<Child>,
}
impl Live {
    pub fn new(interval: u32) -> Result<Self> {
        if interval > 0 {
            sigaction(SIGINT, Some(&Sigaction::counted()), None)?;
        }
        Ok(Self {
            proc: root(),
            interval: Duration::from_secs(interval.into()),
            due: Instant::now(),
            interrupts: caught(SIGINT),
            child: None,
        })
    }
    pub fn start(&mut self, command: &mut Command) -> Result<()> {
        // Its end interrupts the wait for a reading.
        sigaction(SIGCHLD, Some(&Sigaction::counted()), None)?;
        self.child = Some(command.spawn()?);
        Ok(())
    }
    /// The ID of the program that runs.
    pub fn child(&self) -> Option<u32> {
        self.child.as_ref().map(Child::id)
    }
    fn interrupted(&self) -> bool {
        caught(SIGINT) != self.interrupts
    }
    /// Waits for the program, and gives its exit status as a shell does.
    pub fn finish(mut self) -> Result<u8> {
        let Some(child) = &mut self.child else {
            return Ok(0);
        };
        let status = child.wait()?;
        let signal = status.signal().map(|signal| 128 + signal);
        Ok(status.code().or(signal).unwrap_or(1) as u8)
    }
}
impl Source for Live {
    fn proc(&self) -> &Proc {
        &self.proc
    }
    fn now(&self) -> Result<u64> {
        seconds()
    }
    fn next(&mut self) -> Result<bool> {
        self.due += self.interval;
        // Without an interval, the reading comes when the program has ended.
        let whole = self.interval.is_zero() && self.child.is_some();
        loop {
            if self.interrupted() {
                return Ok(false);
            }
            if let Some(child) = &mut self.child {
                if child.try_wait()?.is_some() {
                    return Ok(whole);
                }
            }
            let left = if whole {
                // The program can end just before the wait begins.
                Duration::from_secs(1)
            } else {
                self.due.saturating_duration_since(Instant::now())
            };
            if left.is_zero() {
                // Readings keep their pace, except after a stop.
                if self.due.elapsed() > self.interval {
                    self.due = Instant::now();
                }
                return Ok(true);
            }
            let ms = left.as_nanos().div_ceil(1_000_000).min(i32::MAX as u128);
            match bu_sys::terminal::poll_inputs(&[], ms as i32) {
                Err(e) if e.kind() != io::ErrorKind::Interrupted => return Err(e),
                _ => (),
            }
        }
    }
}
/// A report's error where the system does not count what it shows.
pub(super) fn missing(p: &Proc, what: &str) -> io::Error {
    let system = match env::consts::OS {
        "macos" if p.native() => "macOS",
        "freebsd" if p.native() => "FreeBSD",
        _ => "this system",
    };
    io::Error::other(format!("{what}: not available on {system}"))
}
/// A folder of sysfs(5).
pub(super) fn sys(p: &Proc, path: &str) -> PathBuf {
    p.procfs().with_file_name("sys").join(path)
}
/// The time since boot, in hundredths of a second, which all rates are for.
pub(super) fn ticks(p: &Proc) -> Result<u64> {
    Ok((uptime(p)? * 100.).round() as u64)
}
/// The length of an interval in seconds.
pub(super) fn span(now: u64, old: u64) -> f64 {
    now.saturating_sub(old).max(1) as f64 / 100.
}
/// The processors that the system has, those that are off line among them.
pub(super) fn processors(p: &Proc) -> Result<usize> {
    let folders = fs::read_dir(sys(p, "devices/system/cpu"))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|item| {
            let name = item.file_name();
            name.as_bytes()
                .strip_prefix(b"cpu")
                .is_some_and(|id| !id.is_empty() && id.iter().all(u8::is_ascii_digit))
        })
        .count();
    if folders > 0 {
        return Ok(folders);
    }
    let stat = p.system_stat()?;
    Ok(stat
        .iter()
        .filter(|(name, _)| name.len() > 3 && name.starts_with(b"cpu"))
        .count())
}
