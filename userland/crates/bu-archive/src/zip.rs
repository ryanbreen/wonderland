//! ZIP archives: the members, their data, and the programs that use them.
mod ahead;
mod crypt;
mod decode;
mod deflate64;
mod directory;
mod funzip;
mod legacy;
pub mod tools;
mod unzip;

#[cfg(test)]
pub use unzip::steps;
pub use unzip::{run_with_args, zipinfo};

use super::{bad, bytes, extract, path, DIR, FILE, PATH_LIMIT, SYM, TYPE};
use bu_time::{Timestamp, Zone};
use std::{
    collections::BTreeSet,
    ffi::OsString,
    fs::File,
    io::{self, IsTerminal, Read, Result, Seek, Write},
    os::unix::ffi::OsStringExt,
    process::ExitCode,
    sync::OnceLock,
};

/// Text for the user, and the exit status that goes with it.
pub(crate) struct Note(pub Vec<u8>, pub u8);

/// The diagnostic is already written in the reference's form; exit with this status.
#[derive(Debug)]
struct Exit(u8);
impl std::fmt::Display for Exit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "exit status {}", self.0)
    }
}
impl std::error::Error for Exit {}

/// Write `lines` to `out` and end the command with `status`.
fn fail(mut out: impl Write, lines: &[&[u8]], status: u8) -> io::Error {
    let text = lines.concat();
    // The status stands also when nobody can read why.
    let _ = out.write_all(&text).and_then(|()| out.flush());
    io::Error::other(Exit(status))
}

/// The local time zone, read once.
fn zone() -> &'static Zone {
    static ZONE: OnceLock<Zone> = OnceLock::new();
    ZONE.get_or_init(|| {
        Zone::load(std::env::var("TZ").ok().as_deref()).unwrap_or_else(|_| Zone::utc())
    })
}

struct Member {
    creator: u16,
    needed: u16,
    attr: u16,
    external: u32,
    extra: Vec<u8>,
    local_extra: (u64, u16),
    name: Vec<u8>,
    comment: Vec<u8>,
    flags: u16,
    method: u16,
    /// Of a member with AES.
    aes: Option<crypt::Strength>,
    // Local record start during indexing, then first byte of compressed data.
    offset: u64,
    compressed: u64,
    size: u64,
    crc: u32,
    kind: u32,
    modified: Option<i64>,
    dos: u32,
}

/// APPNOTE §4.4.6, MS-DOS local date and time, in two-second units.
fn dos_time(d: u32, zone: &Zone) -> Option<Timestamp> {
    let date = format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        1980 + (d >> 25),
        (d >> 21) & 15,
        (d >> 16) & 31,
        (d >> 11) & 31,
        (d >> 5) & 63,
        (d & 31) * 2
    );
    zone.parse(&date, Timestamp::new(0, 0).ok()?).ok()
}

/// A time of 32 bits, §4.6, is signed: files can be older than 1970. From 2038 on, which the
/// date `dos` tells, it is the low half of a longer number, as Info-ZIP writes it.
fn extended(time: i64, dos: u32) -> i64 {
    let late = 1980 + (dos >> 25) >= 2038;
    if time < 0 && late { time + (1 << 32) } else { time }
}

impl Member {
    fn timestamp(&self, zone: &Zone) -> Option<Timestamp> {
        match self.modified {
            Some(s) => Timestamp::new(s, 0).ok(),
            None => dos_time(self.dos, zone),
        }
    }

    /// The permissions to give the file, and whether the umask limits them.
    fn permissions(&self) -> (u32, bool) {
        // APPNOTE §4.4.2 and §4.4.15. These hosts have Unix permissions in the
        // high half of the attributes. An MS-DOS host has them if the owner's bits
        // agree with its own attributes. Captures of each host fix the list.
        let high = self.external >> 16;
        let writable = self.external & 1 == 0;
        let directory = self.kind == DIR || self.external & 0x10 != 0;
        let owner = 0o400 | u32::from(writable) << 7 | u32::from(directory) << 6;
        match self.creator >> 8 {
            2 | 3 | 5 | 12 | 13 | 16 | 17 | 18 | 30 => return (high, false),
            0 if high & 0o700 == owner => return (high, false),
            // The Amiga has bits for one owner: read, write, execute, and delete.
            1 => return ((high >> 1 & 7) * 0o111, true),
            _ => (),
        }
        let all = if directory { 0o777 } else { 0o666 };
        (if writable { all } else { all & 0o555 }, true)
    }
}

struct Work {
    limit: u64,
    steps: u64,
}
impl Work {
    fn left(&self) -> u64 {
        self.limit.saturating_sub(self.steps)
    }
    fn charge(&mut self, n: u64) -> Result<()> {
        self.steps = self.steps.saturating_add(n);
        if self.steps > self.limit {
            return Err(bad("ZIP decoder step limit exceeded"));
        }
        Ok(())
    }
}

/// A member name as the reference lists it, with ASCII controls as ^X. A
/// terminal also gets an escape for DEL and for U+0080 to U+009F.
fn shown(name: &[u8], terminal: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(name.len());
    for &b in name {
        if b < b' ' {
            out.extend([b'^', b ^ 0x40]);
        } else {
            out.push(b);
        }
    }
    bu_quote::shown(&out, terminal).into_owned()
}

/// A comment can have several lines. The reference drops its carriage
/// returns and writes only ESC as ^[. A terminal gets no other control.
fn remark(text: &[u8], terminal: bool) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len());
    for part in text.split_inclusive(|b| b"\r\n\t\x1b".contains(b)) {
        let (last, rest) = part.split_last().expect("a split part has a byte");
        let (body, end): (_, &[u8]) = match last {
            b'\r' => (rest, b""),
            b'\n' => (rest, b"\n"),
            b'\t' => (rest, b"\t"),
            b'\x1b' => (rest, b"^["),
            _ => (part, b""),
        };
        out.extend_from_slice(&bu_quote::shown(body, terminal));
        out.extend_from_slice(end);
    }
    out
}

#[test]
fn comments_keep_their_lines_and_lose_controls() {
    let text = b"one\r\ntwo\tx\x1b[2K\x7f\x9b\xc2\x9b\x01";
    assert_eq!(remark(text, false), b"one\ntwo\tx^[[2K\x7f\x9b\xc2\x9b\x01");
    assert_eq!(
        remark(text, true),
        b"one\ntwo\tx^[[2K\\177\x9b\\302\\233\\001"
    );
    assert_eq!(shown(b"a\nb\x7f", false), b"a^Jb\x7f");
    assert_eq!(shown(b"a\nb\x7f", true), b"a^Jb\\177");
}

/// At least 22 columns, as the reference has it.
fn column(mut place: Vec<u8>) -> Vec<u8> {
    place.resize(place.len().max(22), b' ');
    place
}

fn line(out: &mut impl Write, data: &[u8]) -> Result<()> {
    out.write_all(data)?;
    writeln!(out)
}

