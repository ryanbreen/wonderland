//! What is told while a scan or an import goes on.
use crate::text::{crop, size, visible};
use std::{
    io::{self, Write},
    time::{Duration, Instant},
};

/// Why it ended before the end.
#[derive(Debug)]
pub enum Stop {
    /// The user has had enough.
    Quit,
    Signal,
    /// The scan or the import cannot go on.
    Said(String),
    /// What it writes to is full or gone.
    Output(io::Error),
    /// The terminal is.
    Terminal(io::Error),
}

pub trait Watch {
    /// Another item, and the space that it takes.
    fn found(&mut self, path: &[u8], disk: u64) -> Result<(), Stop>;
    /// Something could not be read. It goes on.
    fn failed(&mut self, _path: &[u8]) {}
}

/// `-0`
pub struct Quiet;
impl Watch for Quiet {
    fn found(&mut self, _: &[u8], _: u64) -> Result<(), Stop> {
        Ok(())
    }
}

/// How much was found, and when to say so again. The clock is not looked at for each item.
pub struct Pace {
    pub items: u64,
    pub disk: u64,
    every: Duration,
    last: Option<Instant>,
}
impl Pace {
    pub fn new(slow: bool) -> Self {
        Self {
            items: 0,
            disk: 0,
            every: Duration::from_millis(if slow { 2000 } else { 100 }),
            last: None,
        }
    }
    pub fn count(&mut self, disk: u64) -> bool {
        self.items += 1;
        self.disk = self.disk.saturating_add(disk);
        self.items % 32 == 1 && self.is_time()
    }
    pub fn is_time(&mut self) -> bool {
        let now = Instant::now();
        let is_time = self
            .last
            .is_none_or(|last| now.duration_since(last) >= self.every);
        if is_time {
            self.last = Some(now);
        }
        is_time
    }
}

/// `-1`: one line that is written again and again.
pub struct Line<W: Write> {
    out: W,
    pace: Pace,
    /// The unit of the sizes, or no sizes for an export.
    si: Option<bool>,
    written: bool,
}
impl<W: Write> Line<W> {
    pub fn new(out: W, slow: bool, si: Option<bool>) -> Self {
        Self {
            out,
            pace: Pace::new(slow),
            si,
            written: false,
        }
    }
    /// What comes next starts on a line of its own.
    pub fn end(mut self) {
        if self.written {
            let _ = self.out.write_all(b"\n").and_then(|()| self.out.flush());
        }
    }
}
impl<W: Write> Watch for Line<W> {
    fn found(&mut self, path: &[u8], disk: u64) -> Result<(), Stop> {
        if !self.pace.count(disk) {
            return Ok(());
        }
        let Pace { items, disk, .. } = self.pace;
        let path = visible(path, 0);
        let text = match self.si {
            Some(si) => {
                let (number, unit) = size(disk, si);
                // As long as a line of 80 columns, so that the next one can cover it.
                format!(
                    "\r{:<53} {items:>8} files / {number}{unit}",
                    crop(&path, 53)
                )
            }
            None => format!("\r{:<64} {items:>8} files", crop(&path, 64)),
        };
        self.written = true;
        // Nobody may be there to read it, which does not matter to the scan.
        let _ = self
            .out
            .write_all(text.as_bytes())
            .and_then(|()| self.out.flush());
        Ok(())
    }
}
