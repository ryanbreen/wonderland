//! RFC 8878 frames. Each block is at most 128 KiB.
#![forbid(unsafe_code)]
use std::{
    ffi::OsStr,
    io::{self, Read, Result, Write},
    os::unix::ffi::OsStrExt,
};
mod checksum;
mod decode;
mod dict;
mod encode;
mod entropy;
mod list;
mod matcher;
mod optimal;
mod params;
mod train;
mod write;
use checksum::Hash;
pub use decode::{decode, decode_with, frames, Limits, Unpacker};
pub use dict::Dictionary;
pub use encode::{encode, encode_with, Settings, Stream};
pub use list::{list, Listing, Part};
pub use params::{Long, Params, MAX_LEVEL, MIN_LEVEL};
pub use train::{learned, train, Trained, Training, SMALLEST};

/// Decode recognized frames and pass other input through as zstdcat does.
pub fn cat(input: impl Read, mut out: impl Write) -> Result<()> {
    use io::BufRead;
    let mut input = io::BufReader::new(input);
    if is_plain(input.fill_buf()?) {
        io::copy(&mut input, &mut out)?;
        out.flush()
    } else {
        decode(input, out)
    }
}

/// Whether `cat` copies data that begin with these bytes unchanged. Four
/// bytes are enough.
pub fn is_plain(head: &[u8]) -> bool {
    !head.starts_with(&MAGIC.to_le_bytes()) && !matches!(head, [0x50..=0x5f, 0x2a, 0x4d, 0x18, ..])
}

/// zstd's line for an input it cannot stat. `reason` is the errno text.
/// zstd, unzstd, zstdcat, and zstdgrep report as zstd; names stay raw bytes.
pub fn cannot_stat(file: &OsStr, reason: &str) -> Vec<u8> {
    [
        b"zstd: can't stat ",
        file.as_bytes(),
        b" : ",
        reason.as_bytes(),
        b" -- ignored \n",
    ]
    .concat()
}

/// zstd's line for an input that failed after it was opened.
pub fn failed(file: &OsStr, reason: &str) -> Vec<u8> {
    [b"zstd: ", shown(file), b": ", reason.as_bytes(), b" \n"].concat()
}

/// How zstd names an input.
fn shown(file: &OsStr) -> &[u8] {
    match file.as_bytes() {
        b"-" => b"/*stdin*\\",
        name => name,
    }
}

/// zstd's lines for a fault in an input.
pub fn complaint(file: &OsStr, fault: Fault) -> Vec<u8> {
    let name = shown(file);
    let decoding = |reason: &str| {
        let text = format!(" : Decoding error (36) : {reason} \n");
        [name, text.as_bytes()].concat()
    };
    match fault {
        Fault::Unsupported | Fault::Trailing => failed(file, "unsupported format"),
        Fault::Short => failed(file, "unknown header"),
        Fault::Empty => failed(file, "unexpected end of file"),
        Fault::Truncated => [name, b" : Read error (39) : premature end \n"].concat(),
        Fault::Checksum => decoding("Restored data doesn't match checksum"),
        Fault::Dictionary => decoding("Dictionary mismatch"),
        Fault::Reserved => decoding("Unsupported frame parameter"),
        Fault::Corrupt => decoding("Data corruption detected"),
        Fault::Window { need, limit } => {
            let log = 64 - need.saturating_sub(1).leading_zeros();
            let more = need.div_ceil(1 << 20);
            let text = format!(" : Window size larger than maximum : {need} > {limit} \n");
            let advice = format!(" : Use --long={log} or --memory={more}MB \n");
            [
                &decoding("Frame requires too much memory for decoding")[..],
                name,
                text.as_bytes(),
                name,
                advice.as_bytes(),
            ]
            .concat()
        }
        Fault::Size => b"zstd: error 11 : Src size is incorrect \n".to_vec(),
    }
}

const BLOCK: usize = 128 << 10;
const MAGIC: u32 = 0xfd2fb528;
fn invalid() -> io::Error {
    fault(Fault::Corrupt)
}
/// What went wrong with a frame, for a command that words it itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    /// The input does not start with a frame.
    Unsupported,
    /// The input is too short to tell.
    Short,
    /// Something that is not a frame follows a good one.
    Trailing,
    Empty,
    Truncated,
    Corrupt,
    Checksum,
    Dictionary,
    /// The reserved bit of a header is set.
    Reserved,
    /// The frame needs a window over the limit.
    Window {
        need: u64,
        limit: u64,
    },
    /// The input's size is not the size that was announced.
    Size,
}
impl std::fmt::Display for Fault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Unsupported => "unsupported format",
            Self::Short => "unknown header",
            Self::Trailing | Self::Truncated | Self::Corrupt | Self::Reserved => {
                "invalid Zstandard frame"
            }
            Self::Empty => "unexpected end of file",
            Self::Checksum => "Zstandard checksum mismatch",
            Self::Dictionary => "Zstandard dictionary mismatch",
            Self::Window { .. } => "Zstandard window over the memory limit",
            Self::Size => "input size differs from the size given",
        })
    }
}
impl std::error::Error for Fault {}
fn fault(kind: Fault) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, kind)
}
/// The fault behind `e`, when a frame caused it.
pub fn fault_of(e: &io::Error) -> Option<Fault> {
    e.get_ref()?.downcast_ref().copied()
}
/// True when `e` reports input that does not start with a Zstandard frame.
pub fn is_unsupported(e: &io::Error) -> bool {
    matches!(fault_of(e), Some(Fault::Unsupported | Fault::Short))
}
#[inline(always)]
fn check(ok: bool) -> Result<()> {
    if ok {
        Ok(())
    } else {
        Err(invalid())
    }
}
fn take<'a>(b: &mut &'a [u8], n: usize) -> Result<&'a [u8]> {
    let (head, tail) = b.split_at_checked(n).ok_or_else(invalid)?;
    *b = tail;
    Ok(head)
}
fn num(b: &mut &[u8], n: usize) -> Result<usize> {
    Ok(take(b, n)?
        .iter()
        .rev()
        .fold(0, |a, &x| a * 256 + x as usize))
}

// RFC 8878 tables 16 and 17. Each range ends where the next begins.
const LL: &[usize] = &[
    0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 18, 20, 22, 24, 28, 32, 40, 48, 64,
    128, 256, 512, 1024, 2048, 4096, 8192, 16384, 32768, 65536, 131072,
];
const ML: &[usize] = &[
    3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27,
    28, 29, 30, 31, 32, 33, 34, 35, 37, 39, 41, 43, 47, 51, 59, 67, 83, 99, 131, 259, 515, 1027,
    2051, 4099, 8195, 16387, 32771, 65539, 131075,
];
const fn width(table: &[usize], sym: usize) -> usize {
    (table[sym + 1] - table[sym]).ilog2() as usize
}

#[derive(Clone, Copy, Default)]
struct Cell {
    base: u16,
    symbol: u8,
    bits: u8,
}
#[derive(Clone)]
struct Table {
    log: usize,
    /// As many as 2^`log` are in use.
    cells: [Cell; 512],
}
impl Table {
    // Section 4.1.1. Reserve low-probability slots at the top, scatter
    // positive counts, then divide the successor range among occurrences.
    fn build(counts: &[i32], log: usize) -> Self {
        let size = 1 << log;
        let mut all = [Cell::default(); 512];
        let cells = &mut all[..size];
        let mut end = size;
        for (sym, &n) in counts.iter().enumerate() {
            if n < 0 {
                end -= 1;
                cells[end].symbol = sym as u8;
            }
        }
        let mut p = 0;
        let step = size / 2 + size / 8 + 3;
        for (sym, &n) in counts.iter().enumerate() {
            for _ in 0..n {
                cells[p].symbol = sym as u8;
                loop {
                    p = (p + step) & (size - 1);
                    if p < end {
                        break;
                    }
                }
            }
        }
        // No kind of code has more than 53 symbols.
        let mut ranks = [0u32; 64];
        for (rank, n) in ranks.iter_mut().zip(counts) {
            *rank = n.unsigned_abs();
        }
        for c in cells {
            let rank = &mut ranks[usize::from(c.symbol) & 63];
            c.bits = (log as u32 - rank.ilog2()) as u8;
            c.base = ((*rank << c.bits) - size as u32) as u16;
            *rank += 1;
        }
        Self { log, cells: all }
    }
    fn cells(&self) -> &[Cell] {
        &self.cells[..1 << self.log]
    }
    /// Section 3.1.1.3.2.2, for literal lengths, offsets, and match lengths.
    fn standard(i: usize) -> (&'static [i32], usize) {
        match i {
            0 => (
                &[
                    4, 3, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 2, 1, 1, 1, 2, 2, 2, 2, 2, 2, 2, 2, 2, 3,
                    2, 1, 1, 1, 1, 1, -1, -1, -1, -1,
                ],
                6,
            ),
            1 => (
                &[
                    1, 1, 1, 1, 1, 1, 2, 2, 2, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, -1, -1,
                    -1, -1, -1,
                ],
                5,
            ),
            _ => (
                &[
                    1, 4, 3, 2, 2, 2, 2, 2, 2, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1,
                    1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, 1, -1, -1, -1, -1, -1,
                    -1, -1,
                ],
                6,
            ),
        }
    }
}
