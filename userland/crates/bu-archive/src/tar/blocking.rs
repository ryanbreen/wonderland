//! GNU tar manual, Blocking Factor and Reading Full Records.
//! Sizes apply to uncompressed records. Header and payload alignment
//! use POSIX pax's 512-byte blocks.
use super::*;
use bu_bytes::ByteSlice;

const BLOCK: usize = 512;
/// Where the usage is, with the name that tar was started by.
pub(crate) fn hint() -> String {
    format!(
        "Try 'tar --help' or '{} --usage' for more information.",
        started_by()
    )
}
pub(crate) fn started_by() -> String {
    let name = std::env::args_os().next().unwrap_or_else(|| "tar".into());
    name.to_string_lossy().into_owned()
}

pub(crate) struct Blocking {
    pub size: usize,
    pub full: bool,
    pub ignore_zeros: bool,
}

impl Default for Blocking {
    fn default() -> Self {
        // GNU tar, Blocking Factor, historical default.
        Self {
            size: 20 * BLOCK,
            full: false,
            ignore_zeros: false,
        }
    }
}

impl Blocking {
    pub fn buffer(&self) -> usize {
        // Reuse the local extension scratch limit for I/O. Stream larger
        // logical records in pieces instead of allocating an argv-sized buffer.
        self.size.min(EXT_LIMIT)
    }

    pub fn factor(&mut self, arg: &[u8]) -> Result<()> {
        // GNU tar 1.35 rejects factors beyond a signed int (bcapture
        // --linux, -t -b 2147483648), even on 64-bit systems.
        let n = digits(arg.trim_ascii_start(), 10)
            .ok()
            .filter(|&n| n > 0 && n <= i32::MAX as u64)
            .ok_or_else(|| invalid(arg, "blocking factor"))?;
        self.size = n as usize * BLOCK;
        Ok(())
    }

    pub fn record_size(&mut self, arg: &[u8]) -> Result<()> {
        let bytes = Self::bytes(arg, 1, "record size")?;
        if !bytes.is_multiple_of(BLOCK as u64) {
            return Err(io::Error::other(format!(
                "Record size must be a multiple of 512.\n{}",
                hint()
            )));
        }
        self.size = number(bytes)?;
        Ok(())
    }

    pub(super) fn bytes(arg: &[u8], default: u64, what: &str) -> Result<u64> {
        // tar(1), Size suffixes. A suffix alone means one unit.
        let s = arg.trim_ascii_start();
        let (digits_part, scale): (&[u8], u64) = match s {
            [n @ .., b'b'] => (n, BLOCK as u64),
            [n @ .., b'c'] => (n, 1),
            [n @ .., b'w'] => (n, 2),
            [n @ .., b'B' | b'K' | b'k'] => (n, 1 << 10),
            [n @ .., b'M'] => (n, 1 << 20),
            [n @ .., b'G'] => (n, 1 << 30),
            [n @ .., b'T'] => (n, 1 << 40),
            [n @ .., b'P'] => (n, 1 << 50),
            _ => (s, default),
        };
        let count = if digits_part.is_empty() && !s.is_empty() {
            Some(1)
        } else {
            digits(digits_part, 10).ok()
        };
        count
            .and_then(|n| n.checked_mul(scale))
            .ok_or_else(|| invalid(arg, what))
    }
}

fn invalid(arg: &[u8], what: &str) -> io::Error {
    io::Error::other(format!("{}: Invalid {what}\n{}", arg.diagnostic(), hint()))
}
