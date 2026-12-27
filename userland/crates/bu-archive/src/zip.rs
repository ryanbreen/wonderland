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
    os::{fd::AsFd, unix::ffi::OsStringExt},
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

/// No more fits where the output goes.
fn is_full(err: &io::Error) -> bool {
    use io::ErrorKind::{FileTooLarge, QuotaExceeded, StorageFull};
    matches!(err.kind(), FileTooLarge | QuotaExceeded | StorageFull)
}

/// Write `lines` to `out` and end the command with `status`.
fn fail(mut out: impl Write + AsFd, lines: &[&[u8]], status: u8) -> io::Error {
    let text = harmless(lines.concat(), out.as_fd().is_terminal());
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

/// APPNOTE §4.4.6, MS-DOS local date and time, in two-second units. Some programs write no
/// date at all, or one that no calendar has. A day, an hour, a minute, or a second too many
/// goes on into the next, day 0 is the day before the first, month 13 is that of January
/// after, and any other month that is none is January.
fn dos_time(d: u32, zone: &Zone) -> Option<Timestamp> {
    let (year, month) = match (d >> 21) & 15 {
        13 => (1981 + (d >> 25), 1),
        month @ 1..=12 => (1980 + (d >> 25), month),
        _ => (1980 + (d >> 25), 1),
    };
    let first = format!("{year:04}-{month:02}-01 00:00:00");
    let first = Zone::utc().parse(&first, Timestamp::new(0, 0).ok()?).ok()?;
    let [day, hour, minute, second] = [d >> 16, d >> 11, d >> 5, d << 1].map(i64::from);
    let clock = (hour & 31) * 3600 + (minute & 63) * 60 + (second & 62);
    let wall = first.seconds() + ((day & 31) - 1) * 86400 + clock;
    // Of a time that the clock shows twice, in autumn, this is the second, which has the offset
    // that is less. One that it skips, in spring, is an hour before the time that comes an hour
    // later.
    let told = |wall| zone.told(wall, None, &mut i64::from(i32::MIN)).ok();
    Timestamp::new(told(wall)?.min(told(wall + 3600)? - 3600), 0).ok()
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

/// Text of ours with names in it that others chose. A terminal gets the lines, and an escape
/// for each other control character.
fn harmless(text: Vec<u8>, terminal: bool) -> Vec<u8> {
    if terminal {
        remark(&text, true)
    } else {
        text
    }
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


#[test]
fn a_time_that_the_clock_skips_or_shows_twice() {
    // Half past each hour from 00:30 on, on the day when the clock goes forward and on that when
    // it goes back: how many minutes after midnight of UTC UnZip 6.0 has it.
    for (rule, spring, autumn) in [
        ("EST5EDT,M3.2.0,M11.1.0", (3, 8, [330, 390, 390, 450]), (11, 1, [270, 390, 450, 510])),
        ("CET-1CEST,M3.5.0,M10.5.0/3", (3, 29, [-30, 30, 30, 90]), (10, 25, [-90, -30, 90, 150])),
        ("GMT0BST,M3.5.0/1,M10.5.0", (3, 29, [30, 30, 90, 150]), (10, 25, [-30, 90, 150, 210])),
        ("AEST-10AEDT,M10.1.0,M4.1.0/3", (10, 4, [-570, -510, -510, -450]), (4, 5, [-630, -570, -450, -390])),
    ] {
        let zone = Zone::posix(rule).unwrap();
        for (month, day, expected) in [spring, autumn] {
            let date = 46 << 25 | month << 21 | day << 16;
            let midnight = dos_time(date, &Zone::utc()).unwrap().seconds();
            let minutes = [0, 1, 2, 3].map(|hour| {
                let time = dos_time(date | hour << 11 | 30 << 5, &zone).unwrap();
                (time.seconds() - midnight) / 60
            });
            assert_eq!(minutes, expected, "{rule} {month}");
        }
    }
}
