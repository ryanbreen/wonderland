//! Version 3 process accounting records, as acct(5) lays them out and as
//! acct(2) writes them: 64 bytes each, in the byte order the version byte
//! names, with times in AHZ ticks packed as comp_t.
#![forbid(unsafe_code)]
use std::{
    ffi::OsStr,
    fs,
    io::{self, Read},
    os::unix::{ffi::OsStrExt, ffi::OsStringExt, fs::FileTypeExt, fs::MetadataExt},
    path::Path,
};

/// The size of one record.
pub const RECORD: usize = 64;
/// Ticks per second in version 3 records.
pub const AHZ: f64 = 100.0;
/// Where the readers look when no file is named.
pub const DEFAULT_FILE: &str =
    if cfg!(target_os = "freebsd") { "/var/account/acct" } else { "/var/log/account/pacct" };

/// A help text, with FreeBSD's names of the files there.
pub fn help(text: &str) -> String {
    if cfg!(target_os = "freebsd") {
        text.replace("/var/log/account/pacct", DEFAULT_FILE)
    } else {
        text.into()
    }
}

pub const AFORK: u8 = 0x01;
pub const ASU: u8 = 0x02;
pub const ACOMPAT: u8 = 0x04;
pub const ACORE: u8 = 0x08;
pub const AXSIG: u8 = 0x10;
/// acct(5): the version byte's ACCT_BYTEORDER bit, set in records written
/// big-endian. The reference's --byteswap output, recorded in the
/// dump-acct suite, sets it on records it writes big-endian.
pub const BYTEORDER: u8 = 0x80;

/// The flag letters, in the order the readers print them.
const LETTERS: [(u8, u8); 5] = [(ASU, b'S'), (AFORK, b'F'), (ACOMPAT, b'C'), (ACORE, b'D'), (AXSIG, b'X')];

/// The size of a record that macOS writes, which acct(5) there lays out: struct
/// acct of sys/acct.h.
pub const APPLE_RECORD: usize = 40;

/// Whether a record is one of macOS's. Those have no version, and begin with the
/// command's name. The second byte of a name can look like version 3 too, as in
/// UTF-8's e3 83 95 or c4 83, but then the first has bits that no flag of acct(5)
/// has. Only macOS reads them, as the reference takes every file for its own
/// system's.
pub fn is_apple(record: &[u8]) -> bool {
    let version_3 = |r: &[u8]| r[1] & !BYTEORDER == 3 && r[0] & 0xc0 == 0;
    cfg!(target_os = "macos") && record.len() > 1 && !version_3(record)
}

/// The size of a record that FreeBSD writes, from a file of its kernel: the fields of struct
/// acctv3 in acct(5) there, with 4 bytes of padding after the terminal and 7 at the end.
pub const FREEBSD_RECORD: usize = 80;

/// Whether a record is one of FreeBSD's. It says its own length twice, at places where version 3
/// has a terminal and the command's name, and begins with a zero. Only FreeBSD reads them.
pub fn is_freebsd(record: &[u8]) -> bool {
    let length = (FREEBSD_RECORD as u16).to_ne_bytes();
    begins_freebsd(record) && record.get(68..70) == Some(&length[..])
}

/// Whether the first bytes are those of one: a reader that takes no more than a record at a time
/// learns from them that it is longer than version 3. As a terminal of version 3, whose major
/// number would be 0, no host has them.
pub fn begins_freebsd(record: &[u8]) -> bool {
    let length = (FREEBSD_RECORD as u16).to_ne_bytes();
    cfg!(target_os = "freebsd") && record.starts_with(&[0, 3, length[0], length[1]])
}

/// One record, its comp_t fields expanded.
#[derive(Debug, Clone, PartialEq)]
pub struct Record {
    pub flag: u8,
    pub version: u8,
    /// The terminal's major and minor numbers, both 0 for none.
    pub tty: (u32, u32),
    pub exitcode: u32,
    pub uid: u32,
    pub gid: u32,
    pub pid: u32,
    pub ppid: u32,
    pub btime: u32,
    /// Ticks per second in the three times: AHZ, or 64 in a record of macOS.
    pub hz: f64,
    pub etime: f32,
    pub utime: u64,
    pub stime: u64,
    pub mem: u64,
    /// How much of `mem` a kilobyte is. The reference takes 4 in version 3, and in a record of macOS.
    pub mem_unit: f64,
    pub io: u64,
    /// How much of `io` one operation is. In version 3 the reference takes AHZ. macOS and FreeBSD
    /// count operations.
    pub io_unit: f64,
    pub rw: u64,
    pub minflt: u64,
    pub majflt: u64,
    pub swaps: u64,
    /// The command name, up to its first NUL.
    pub comm: Vec<u8>,
    /// The record as stored.
    pub raw: [u8; RECORD],
}

/// comp_t: a 13-bit mantissa and a 3-bit base-8 exponent.
pub fn comp_t(c: u16) -> u64 {
    u64::from(c & 0x1fff) << (u32::from(c >> 13) * 3)
}

/// The comp_t nearest to a number.
fn packed(mut value: u64) -> u16 {
    let mut exponent = 0;
    while value > 0x1fff {
        if exponent == 7 {
            return u16::MAX;
        }
        value = (value + 4) >> 3;
        exponent += 1;
    }
    exponent << 13 | value as u16
}

impl Record {
    /// Decode a record in the byte order its version byte names: acct(5)'s
    /// ACCT_BYTEORDER bit (0x80) marks a big-endian record, and without it
    /// the fields are little-endian. `version` drops that bit; `raw` keeps
    /// the bytes as stored.
    pub fn parse(raw: &[u8; RECORD]) -> Record {
        let big = raw[1] & BYTEORDER != 0;
        let u16_at = |at: usize| {
            let b = [raw[at], raw[at + 1]];
            if big {
                u16::from_be_bytes(b)
            } else {
                u16::from_le_bytes(b)
            }
        };
        let u32_at = |at: usize| {
            let b = [raw[at], raw[at + 1], raw[at + 2], raw[at + 3]];
            if big {
                u32::from_be_bytes(b)
            } else {
                u32::from_le_bytes(b)
            }
        };
        let comm = &raw[48..64];
        let end = comm.iter().position(|&b| b == 0).unwrap_or(comm.len());
        let tty = u32::from(u16_at(2));
        Record {
            flag: raw[0],
            version: raw[1] & !BYTEORDER,
            tty: (tty >> 8, tty & 0xff),
            exitcode: u32_at(4),
            uid: u32_at(8),
            gid: u32_at(12),
            pid: u32_at(16),
            ppid: u32_at(20),
            btime: u32_at(24),
            hz: AHZ,
            etime: f32::from_bits(u32_at(28)),
            utime: comp_t(u16_at(32)),
            stime: comp_t(u16_at(34)),
            mem: comp_t(u16_at(36)),
            mem_unit: 4.0,
            io: comp_t(u16_at(38)),
            io_unit: AHZ,
            rw: comp_t(u16_at(40)),
            minflt: comp_t(u16_at(42)),
            majflt: comp_t(u16_at(44)),
            swaps: comp_t(u16_at(46)),
            comm: comm[..end].to_vec(),
            raw: *raw,
        }
    }

    /// Decode a record of macOS, with the version 3 record that says the same in
    /// `raw`. It counts 64 ticks a second, and has no process IDs, exit status, or
    /// faults.
    pub fn from_apple(a: &[u8; APPLE_RECORD]) -> Record {
        let u16_at = |at: usize| u16::from_ne_bytes([a[at], a[at + 1]]);
        let u32_at = |at: usize| u32::from_ne_bytes([a[at], a[at + 1], a[at + 2], a[at + 3]]);
        const HZ: f64 = 64.0;
        let time = |at: usize| comp_t(u16_at(at));
        let ticks = |at: usize| (time(at) as f64 * AHZ / HZ).round() as u64;
        let end = a[..10].iter().position(|&b| b == 0).unwrap_or(10);
        // dev_t is -1 for a process without a terminal.
        let tty = match u32_at(32) {
            u32::MAX => (0, 0),
            tty => (tty >> 24, tty & 0xff_ffff),
        };
        let mut raw = [0; RECORD];
        raw[0] = a[36];
        raw[1] = 3 | if cfg!(target_endian = "big") { BYTEORDER } else { 0 };
        if tty.0 < 0x100 && tty.1 < 0x100 {
            raw[2..4].copy_from_slice(&((tty.0 << 8 | tty.1) as u16).to_ne_bytes());
        }
        raw[8..12].copy_from_slice(&u32_at(20).to_ne_bytes());
        raw[12..16].copy_from_slice(&u32_at(24).to_ne_bytes());
        raw[24..28].copy_from_slice(&u32_at(16).to_ne_bytes());
        raw[28..32].copy_from_slice(&(ticks(14) as f32).to_ne_bytes());
        for (at, value) in [(32, ticks(10)), (34, ticks(12)), (36, u16_at(28).into()), (38, comp_t(u16_at(30)))] {
            raw[at..at + 2].copy_from_slice(&packed(value).to_ne_bytes());
        }
        raw[48..48 + end].copy_from_slice(&a[..end]);
        let record = Self::parse(&raw);
        // The numbers that version 3 has less room for are kept whole. The times
        // keep their own ticks: rounding each one would add up in a sum.
        let (utime, stime, etime) = (time(10), time(12), time(14) as f32);
        Self { tty, hz: HZ, utime, stime, etime, mem: u16_at(28).into(), io: comp_t(u16_at(30)), io_unit: 1.0, ..record }
    }

    /// Decode a record of FreeBSD, with the version 3 record that says the same in `raw`. Its times
    /// are microseconds, and it has no process IDs, exit status, or faults.
    pub fn from_freebsd(a: &[u8; FREEBSD_RECORD]) -> Record {
        let u32_at = |at: usize| u32::from_ne_bytes([a[at], a[at + 1], a[at + 2], a[at + 3]]);
        let float = |at: usize| f32::from_bits(u32_at(at)).max(0.0);
        let whole = |at: usize| float(at).round() as u64;
        const HZ: f64 = 1e6;
        let ticks = |at: usize| (f64::from(float(at)) * AHZ / HZ).round() as u64;
        // dev_t is -1 for a process without a terminal.
        let tty = match u64::from_ne_bytes(std::array::from_fn(|i| a[56 + i])) {
            u64::MAX => (0, 0),
            device => {
                let (major, minor) = split(device);
                (major as u32, minor as u32)
            }
        };
        // The bits that version 3 has too. FreeBSD sets one more in each record.
        let flag = a[72] & 0x1f;
        let mut raw = [0; RECORD];
        raw[0] = flag;
        raw[1] = 3 | if cfg!(target_endian = "big") { BYTEORDER } else { 0 };
        if tty.0 < 0x100 && tty.1 < 0x100 {
            raw[2..4].copy_from_slice(&((tty.0 << 8 | tty.1) as u16).to_ne_bytes());
        }
        raw[8..12].copy_from_slice(&a[40..44]);
        raw[12..16].copy_from_slice(&a[44..48]);
        // The low half of a time_t, which holds until 2106.
        let start = i64::from_ne_bytes(std::array::from_fn(|i| a[32 + i]));
        raw[24..28].copy_from_slice(&u32::try_from(start).unwrap_or(0).to_ne_bytes());
        raw[28..32].copy_from_slice(&(ticks(28) as f32).to_ne_bytes());
        for (at, value) in [(32, ticks(20)), (34, ticks(24)), (36, whole(48)), (38, whole(52))] {
            raw[at..at + 2].copy_from_slice(&packed(value).to_ne_bytes());
        }
        raw[48..64].copy_from_slice(&a[4..20]);
        let record = Self::parse(&raw);
        let (utime, stime, etime, mem, io) = (whole(20), whole(24), float(28), whole(48), whole(52));
        Self { tty, hz: HZ, utime, stime, etime, mem, mem_unit: 1.0, io, io_unit: 1.0, ..record }
    }

    /// The five flag columns, `SFCDX`, a space for each flag not set.
    pub fn flags(&self) -> String {
        LETTERS
            .iter()
            .map(|&(bit, letter)| if self.flag & bit != 0 { letter as char } else { ' ' })
            .collect()
    }

    pub fn forked(&self) -> bool {
        self.flag & AFORK != 0
    }

    /// The record in the host's byte order, as the reference's raw copies
    /// write each record whatever order it was read in.
    pub fn native(&self) -> [u8; RECORD] {
        if self.stored_natively() {
            self.raw
        } else {
            self.byteswapped()
        }
    }

    /// The record in the byte order the host does not use, for --byteswap.
    pub fn foreign(&self) -> [u8; RECORD] {
        if self.stored_natively() {
            self.byteswapped()
        } else {
            self.raw
        }
    }

    fn stored_natively(&self) -> bool {
        (self.raw[1] & BYTEORDER != 0) == cfg!(target_endian = "big")
    }

    /// User plus system time in seconds.
    pub fn cpu_seconds(&self) -> f64 {
        (self.utime + self.stime) as f64 / self.hz
    }

    /// The record with each multi-byte field's bytes reversed, for files
    /// written in the other byte order.
    pub fn byteswapped(&self) -> [u8; RECORD] {
        let mut out = self.raw;
        out[1] ^= BYTEORDER;
        for (at, len) in [(2, 2), (4, 4), (8, 4), (12, 4), (16, 4), (20, 4), (24, 4), (28, 4)] {
            out[at..at + len].reverse();
        }
        for at in (32..48).step_by(2) {
            out.swap(at, at + 1);
        }
        out
    }
}

/// Whole records from `data`; a trailing partial record is dropped and
/// reported by the second value.
pub fn records(data: &[u8]) -> (Vec<Record>, bool) {
    if is_apple(data) {
        let (chunks, rest) = data.as_chunks();
        return (chunks.iter().map(Record::from_apple).collect(), !rest.is_empty());
    }
    if is_freebsd(data) {
        let (chunks, rest) = data.as_chunks();
        return (chunks.iter().map(Record::from_freebsd).collect(), !rest.is_empty());
    }
    let chunks = data.chunks_exact(RECORD);
    let partial = !chunks.remainder().is_empty();
    let records = chunks
        .map(|chunk| Record::parse(chunk.try_into().expect("chunks_exact yields whole records")))
        .collect();
    (records, partial)
}

/// Read a whole accounting file, `-` meaning standard input.
pub fn read_file(path: &OsStr) -> io::Result<Vec<u8>> {
    let mut data = Vec::new();
    if path == "-" {
        io::stdin().lock().read_to_end(&mut data)?;
    } else {
        fs::File::open(path)?.read_to_end(&mut data)?;
    }
    Ok(data)
}

/// The readers' message for a file they cannot open.
pub fn open_message(path: &OsStr, error: &io::Error) -> String {
    format!("couldn't open file '{}': {}", path.to_string_lossy(), bu_diag::file_error(error))
}

/// `true` for the bytes the readers print as themselves.
pub fn printable(b: u8) -> bool {
    (0x20..0x7f).contains(&b)
}

/// The command name with each unprintable byte shown as `?`.
pub fn shown_name(comm: &[u8]) -> Vec<u8> {
    comm.iter().map(|&b| if printable(b) { b } else { b'?' }).collect()
}

/// Left-justify `bytes` in `width` columns, as `%-Ns` does.
pub fn pad(bytes: &[u8], width: usize) -> Vec<u8> {
    let mut out = bytes.to_vec();
    out.resize(width.max(bytes.len()), b' ');
    out
}

/// Names terminals from ac_tty: `__` for none, `pts/N` for the
/// pseudo-terminal majors, a /dev name when one has that number, and
/// `[major,minor]` otherwise.
pub struct Terminals {
    devices: Option<Vec<(u64, u64, Vec<u8>)>>,
}

impl Default for Terminals {
    fn default() -> Self {
        Self::new()
    }
}

impl Terminals {
    pub fn new() -> Self {
        Self { devices: None }
    }

    /// A namer that never looks in /dev, for tests.
    pub fn without_dev() -> Self {
        Self { devices: Some(Vec::new()) }
    }

    pub fn name(&mut self, tty: (u32, u32)) -> Vec<u8> {
        if tty == (0, 0) {
            return b"__".to_vec();
        }
        let (major, minor) = (u64::from(tty.0), u64::from(tty.1));
        if (136..144).contains(&major) {
            return format!("pts/{}", (major - 136) * 256 + minor).into_bytes();
        }
        let devices = self.devices.get_or_insert_with(|| {
            let mut found = scan(Path::new("/dev"));
            // FreeBSD's pseudo-terminals have no major number of their own.
            if cfg!(target_os = "freebsd") {
                let pts = scan(Path::new("/dev/pts")).into_iter();
                found.extend(pts.map(|(major, minor, name)| (major, minor, [b"pts/", &name[..]].concat())));
            }
            found
        });
        match devices.iter().find(|(a, b, _)| (*a, *b) == (major, minor)) {
            Some((_, _, name)) => name.clone(),
            None => format!("[{major},{minor}]").into_bytes(),
        }
    }
}

/// The character devices directly in `dir`, following symbolic links.
fn scan(dir: &Path) -> Vec<(u64, u64, Vec<u8>)> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let meta = fs::metadata(entry.path()).ok()?;
            meta.file_type().is_char_device().then(|| {
                let (major, minor) = split(meta.rdev());
                (major, minor, entry.file_name().as_bytes().to_vec())
            })
        })
        .collect()
}

#[cfg(any(target_os = "macos", target_os = "freebsd"))]
fn split(dev: u64) -> (u64, u64) {
    (bu_sys::device::major(dev), bu_sys::device::minor(dev))
}

#[cfg(not(any(target_os = "macos", target_os = "freebsd")))]
fn split(dev: u64) -> (u64, u64) {
    (((dev >> 8) & 0xfff) | ((dev >> 32) & 0xffff_f000), (dev & 0xff) | ((dev >> 12) & 0xffff_ff00))
}

/// ctime(3)'s layout without its newline: `Tue Nov 14 22:13:20 2023`.
pub struct Clock {
    zone: bu_time::Zone,
}

impl Default for Clock {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock {
    /// The zone TZ names, or localtime.
    pub fn new() -> Self {
        let tz = std::env::var("TZ").ok();
        Self { zone: bu_time::Zone::load(tz.as_deref()).unwrap_or_else(|_| bu_time::Zone::utc()) }
    }

    pub fn utc() -> Self {
        Self { zone: bu_time::Zone::utc() }
    }

    pub fn ctime(&self, seconds: u32) -> String {
        bu_time::Timestamp::new(i64::from(seconds), 0)
            .ok()
            .and_then(|t| self.zone.format(t, "%a %b %e %H:%M:%S %Y").ok())
            .unwrap_or_default()
    }
}

/// A user's name, or the number when the account database has none.
pub fn user_name(uid: u32) -> Vec<u8> {
    bu_sys::owner_name(uid).map_or_else(|| uid.to_string().into_bytes(), |n| n.into_vec())
}

/// A group's name, or the number.
pub fn group_name(gid: u32) -> Vec<u8> {
    bu_sys::group_name(gid).map_or_else(|| gid.to_string().into_bytes(), |n| n.into_vec())
}

/// atoi(3): optional blanks and sign, then leading digits; anything else is 0.
pub fn atoi(s: &OsStr) -> i64 {
    let bytes = s.as_bytes();
    let mut i = bytes.iter().take_while(|b| b.is_ascii_whitespace()).count();
    let negative = match bytes.get(i) {
        Some(b'-') => {
            i += 1;
            true
        }
        Some(b'+') => {
            i += 1;
            false
        }
        _ => false,
    };
    let mut n: i64 = 0;
    for &b in bytes[i..].iter().take_while(|b| b.is_ascii_digit()) {
        n = n.saturating_mul(10).saturating_add(i64::from(b - b'0'));
    }
    if negative {
        -n
    } else {
        n
    }
}


#[cfg(test)]
mod tests;
