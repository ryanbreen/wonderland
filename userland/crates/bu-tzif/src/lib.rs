//! Time zone compilation and inspection from zic(8), zdump(8), and RFC 8536.
#![forbid(unsafe_code)]
mod binary;
mod calendar;
mod compiler;
mod dump;
mod posix;
mod source;
use calendar::*;
pub use compiler::zic;
pub use dump::zdump;
use source::*;
use std::{
    ffi::{OsStr, OsString},
    fs,
    io::{self, Read, Write},
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    process::ExitCode,
};

type Result<T> = std::result::Result<T, &'static str>;
const BAD: &str = "invalid time zone data";
#[derive(Clone, PartialEq, Eq)]
struct Kind {
    offset: i64,
    dst: bool,
    name: Vec<u8>,
}
impl Kind {
    fn unknown() -> Self {
        Self {
            offset: 0,
            dst: false,
            name: b"-00".to_vec(),
        }
    }
}
struct Zone {
    initial: Kind,
    // The order in which a file lists its types. Types from elsewhere follow.
    order: Vec<Kind>,
    changes: Vec<(i64, Kind)>,
    // Last explicit transition before the recurring footer takes over.
    footer_start: Option<i64>,
    tail: String,
    // The tail names another weekday than the rule it comes from.
    moved: bool,
    leaps: Vec<(i64, i32)>,
}
impl Zone {
    fn new(initial: Kind) -> Self {
        Self {
            initial,
            order: vec![],
            changes: vec![],
            footer_start: None,
            tail: String::new(),
            moved: false,
            leaps: vec![],
        }
    }
    fn at(&self, t: i64) -> &Kind {
        let i = self.changes.partition_point(|(s, _)| *s <= t);
        if i == 0 {
            &self.initial
        } else {
            &self.changes[i - 1].1
        }
    }
    /// Add the leap seconds before a time. Compare on the same time scale,
    /// including the correction already in force just before each leap.
    fn corrected(&self, t: i64) -> i64 {
        let mut correction = 0;
        for &(at, count) in &self.leaps {
            if t + correction < at {
                break;
            }
            correction = i64::from(count)
        }
        t + correction
    }
    fn change(&mut self, t: i64, k: Kind) {
        if self.changes.last().is_some_and(|(s, _)| *s == t) {
            self.changes.pop();
        }
        if t == i64::MIN {
            self.initial = k
        } else if self.at(t) != &k {
            self.changes.push((t, k))
        }
    }
    /// A change that a rule or an era makes. The reference drops one that
    /// repeats the type of the change before it, but keeps the first change of
    /// a zone and one that takes the place of another at the same time.
    fn compiled(&mut self, t: i64, k: Kind) {
        match self.changes.last_mut() {
            _ if t == i64::MIN => self.initial = k,
            Some(last) if last.0 == t => last.1 = k,
            Some(last) if last.1 == k => {}
            _ => self.changes.push((t, k)),
        }
    }
    fn list(&mut self, k: Kind) {
        if !self.order.contains(&k) {
            self.order.push(k)
        }
    }
}
/// Validate both transport framing and referenced local time types.
pub fn valid(bytes: &[u8]) -> bool {
    Zone::decode(bytes, 1970).is_ok()
}
fn input(path: &OsStr) -> io::Result<Vec<u8>> {
    if path != "-" {
        return bounded(fs::File::open(path)?);
    }
    bounded(io::stdin().lock())
}

fn bounded(reader: impl Read) -> io::Result<Vec<u8>> {
    const MAX: u64 = 16 * 1024 * 1024;
    let mut data = vec![];
    reader.take(MAX + 1).read_to_end(&mut data)?;
    if data.len() as u64 > MAX {
        return Err(io::Error::other("time zone input too large"));
    }
    Ok(data)
}
fn fail(cmd: &str, arg: &OsStr, message: impl std::fmt::Display) -> ExitCode {
    let mut err = io::stderr().lock();
    let _ = write!(err, "{cmd}: ");
    if !arg.is_empty() {
        let _ = err.write_all(arg.as_bytes());
        let _ = err.write_all(b": ");
    }
    // The number that Rust adds to an error of the system says nothing to a user.
    let message = message.to_string();
    let _ = writeln!(err, "{}", message.split(" (os error ").next().unwrap_or_default());
    ExitCode::FAILURE
}
#[cfg(test)]
mod tests;
