//! What a check costs, for -t.
use std::{
    io::{Result, Write},
    time::Instant,
};

/// A time in the life of a check, to measure from.
pub struct Since {
    clock: Instant,
    /// The seconds in the program and in the kernel.
    busy: [f64; 2],
    moved: [usize; 2],
}
fn busy() -> [f64; 2] {
    bu_sys::shell::times().map_or([0.; 2], |[user, system, ..]| [user, system])
}
/// The most memory that the program had at a time, in KiB, where proc(5) says it.
fn memory() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    let line = status.lines().find_map(|l| l.strip_prefix("VmHWM:"))?;
    line.trim().strip_suffix("kB")?.trim().parse().ok()
}
impl Since {
    pub fn now() -> Self {
        Self {
            clock: Instant::now(),
            busy: busy(),
            moved: bu_ext2::moved(),
        }
    }
    /// Say what was used since then, by a pass or by the whole check.
    pub fn tell(&self, out: &mut impl Write, what: &str) -> Result<()> {
        let real = self.clock.elapsed().as_secs_f64();
        let [user, system] = busy();
        write!(out, "{what}")?;
        if let Some(most) = memory() {
            write!(out, "Memory used: {most}k, ")?;
        }
        writeln!(
            out,
            "time: {real:5.2}/{:5.2}/{:5.2}",
            user - self.busy[0],
            system - self.busy[1]
        )?;
        let [read, written] = bu_ext2::moved();
        let (read, written) = (read - self.moved[0], written - self.moved[1]);
        let rate = (read + written) as f64 / (1 << 20) as f64 / real.max(1e-6);
        let size = |bytes: usize| bytes.div_ceil(1 << 20);
        writeln!(
            out,
            "{what}I/O read: {}MB, write: {}MB, rate: {rate:.2}MB/s",
            size(read),
            size(written)
        )
    }
}
