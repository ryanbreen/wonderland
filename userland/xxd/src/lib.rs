#![forbid(unsafe_code)]
const HELP: &str =
    "Usage: xxd [-abCdEeiprtuv] [-c COLS] [-g GROUP] [-l LENGTH] [-s OFFSET] [INPUT [OUTPUT]]
Dump bytes as grouped hex, plain hex (-p), bits (-b), or a C array (-i).
-a shortens runs of zeros, -d counts in decimal, -E shows EBCDIC text, and
-R WHEN colors the output (always, auto, or never).
-t ends the array of -i with a zero, which its length does not count.
-r reads hex and patches the output at the specified addresses.
";

use bu_diag::Diagnostics;
use bu_opt::{Arg, Spec};
use std::{
    fs::{File, OpenOptions},
    io::{self, BufRead, BufReader, Read, Seek, SeekFrom, Write},
    os::{fd::AsFd, unix::fs::MetadataExt},
    process::ExitCode,
};

const OPT: &[Spec] = &[
    Spec::new("revert", Some('r'), Arg::Flag),
    Spec::new("plain", Some('p'), Arg::Flag),
    Spec::new("postscript", Some('P'), Arg::Flag),
    Spec::new("include", Some('i'), Arg::Flag),
    Spec::new("zero", Some('t'), Arg::Flag),
    Spec::new("cols", Some('c'), Arg::Required),
    Spec::new("len", Some('l'), Arg::Required),
    Spec::new("seek", Some('s'), Arg::Required),
    Spec::new("groupsize", Some('g'), Arg::Required),
    Spec::new("offset", Some('o'), Arg::Required),
    Spec::new("name", Some('n'), Arg::Required),
    Spec::new("capitalize", Some('C'), Arg::Flag),
    Spec::new("upper", Some('u'), Arg::Flag),
    Spec::new("bits", Some('b'), Arg::Flag),
    Spec::new("little", Some('e'), Arg::Flag),
    Spec::new("autoskip", Some('a'), Arg::Flag),
    Spec::new("EBCDIC", Some('E'), Arg::Flag),
    Spec::new("decimal", Some('d'), Arg::Flag),
    Spec::new("color", Some('R'), Arg::Required),
    Spec::new("help", Some('h'), Arg::Flag),
    Spec::new("version", Some('v'), Arg::Flag),
];
#[derive(Default)]

struct Config {
    plain: bool,
    include: bool,
    /// Whether a zero ends the array.
    zero: bool,
    reverse: bool,
    bits: bool,
    little: bool,
    upper: bool,
    capitalize: bool,
    autoskip: bool,
    ebcdic: bool,
    decimal: bool,
    color: bool,
    cols: usize,
    group: usize,
    offset: i64,
    seek: i64,
    name: Option<String>,
}

/// A count in decimal, octal, or hex, which blanks and a sign may precede.
/// Whatever follows its digits is ignored, and text without digits is 0.
fn number(s: &str) -> i64 {
    let s = s.trim_start_matches([' ', '\t', '\n', '\x0b', '\x0c', '\r']);
    let (negative, s) = sign(s, '-');
    let s = if negative { s } else { sign(s, '+').1 };
    let (digits, base) = match s.strip_prefix("0x").or(s.strip_prefix("0X")) {
        Some(s) => (s, 16),
        None if s.starts_with('0') => (s, 8),
        None => (s, 10),
    };
    let n = digits
        .chars()
        .map_while(|c| c.to_digit(base))
        .fold(0i64, |n, d| {
            n.saturating_mul(base.into()).saturating_add(d.into())
        });
    if negative {
        -n
    } else {
        n
    }
}
/// Whether S starts with SIGN, and the rest.
fn sign(s: &str, sign: char) -> (bool, &str) {
    s.strip_prefix(sign).map_or((false, s), |rest| (true, rest))
}
/// The signs of a position, which may come before a number with one of its own:
/// whether a plus and then a minus lead it, and its value.
fn position(s: &str) -> (bool, bool, i64) {
    let (plus, s) = sign(s, '+');
    let (minus, s) = sign(s, '-');
    let n = number(s);
    (plus, minus, if minus { n.saturating_neg() } else { n })
}

/// The EBCDIC characters from 0x40 on. A point stands for none, except at 0x4b.
const EBCDIC: &[u8; 192] = b" ...........<(+|&.........!$*);~-/.........,%_>?.........`:#@'=\"\
.abcdefghi.......jklmnopqr^.......stuvwxyz...[...............]..\
{ABCDEFGHI......}JKLMNOPQR......\\.STUVWXYZ......0123456789......";

/// The bytes of a reversed row, which end at two characters that are no digits.
fn decode(data: &[u8], base: u32, max: usize) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(max);
    let (mut value, mut digits, mut junk) = (0, 0, false);
    for b in data {
        if bytes.len() == max {
            break;
        }
        if let Some(digit) = (*b as char).to_digit(base) {
            junk = false;
            value = value * base + digit;
            digits += 1;
            if digits == if base == 2 { 8 } else { 2 } {
                bytes.push(value as u8);
                (value, digits) = (0, 0);
            }
        } else if junk {
            break;
        } else {
            // A space may stand between the bits of a byte, and what follows
            // half a hex byte does not count.
            junk = base == 2 || digits == 0;
            if base == 16 {
                (value, digits) = (0, 0);
            }
        }
    }
    bytes
}
/// What a row shows for a byte in its text, and the color for it.
fn shown(b: u8, ebcdic: bool) -> (u8, u8) {
    let (text, breaks): (_, &[u8]) = if ebcdic {
        let c = EBCDIC.get(usize::from(b).wrapping_sub(0x40)).copied();
        (c.filter(|&c| c != b'.' || b == 0x4b), &[0x05, 0x0d, 0x25])
    } else {
        (Some(b).filter(|b| (32..127).contains(b)), b"\t\n\r")
    };
    let color = match b {
        0 => b'7',
        0xff => b'4',
        b if breaks.contains(&b) => b'3',
        _ if text.is_some() => b'2',
        _ => b'1',
    };
    (text.unwrap_or(b'.'), color)
}

/// The two hex digits of each byte.
const fn pairs(digits: &[u8; 16]) -> [[u8; 2]; 256] {
    let mut pairs = [[0; 2]; 256];
    let mut b = 0;
    while b < 256 {
        pairs[b] = [digits[b >> 4], digits[b & 15]];
        b += 1;
    }
    pairs
}
static PAIRS: [[[u8; 2]; 256]; 2] = [pairs(b"0123456789abcdef"), pairs(b"0123456789ABCDEF")];

fn paint(out: &mut Vec<u8>, color: u8, text: &[u8]) {
    out.extend_from_slice(&[0x1b, b'[', b'1', b';', b'3', color, b'm']);
    out.extend_from_slice(text);
    out.extend_from_slice(b"\x1b[0m");
}

fn binary(b: u8) -> [u8; 8] {
    std::array::from_fn(|i| b'0' + (b >> (7 - i) & 1))
}

/// Where everything stands in a row without colors.
struct Layout {
    /// The first column of each byte's digits, after the address.
    cells: Vec<usize>,
    /// The first column of the text.
    text: usize,
    /// What the text has for each byte.
    shown: [u8; 256],
}

impl Config {
    fn layout(&self) -> Layout {
        let (group, width) = (self.group, if self.bits { 8 } else { 2 });
        let slots = if self.little {
            self.cols.next_multiple_of(group)
        } else {
            self.cols
        };
        let cell = |i: usize| {
            // The last byte of a group comes first, also where others are missing.
            let slot = if self.little {
                i / group * group + group - 1 - i % group
            } else {
                i
            };
            slot * width + slot / group
        };
        Layout {
            cells: (0..self.cols).map(cell).collect(),
            text: slots * width + slots.div_ceil(group).max(1) + 1,
            shown: std::array::from_fn(|b| shown(b as u8, self.ebcdic).0),
        }
    }
    /// One row of a dump without colors.
    fn plain_row(
        &self,
        layout: &Layout,
        at: u64,
        data: &[u8],
        out: &mut Vec<u8>,
    ) -> io::Result<()> {
        self.address(at, out)?;
        let start = out.len();
        out.resize(start + layout.text, b' ');
        let row = &mut out[start..];
        let pairs = self.pairs();
        for (&b, &at) in data.iter().zip(&layout.cells) {
            if self.bits {
                bu_bytes::copy(&mut row[at..at + 8], &binary(b));
            } else {
                row[at..at + 2].copy_from_slice(&pairs[usize::from(b)]);
            }
        }
        out.extend(data.iter().map(|&b| layout.shown[usize::from(b)]));
        out.push(b'\n');
        Ok(())
    }
    fn pairs(&self) -> &'static [[u8; 2]; 256] {
        &PAIRS[usize::from(self.upper)]
    }
    fn address(&self, at: u64, out: &mut Vec<u8>) -> io::Result<()> {
        let at = at.wrapping_add_signed(self.offset);
        match u32::try_from(at) {
            Ok(at) if !self.decimal => {
                for b in at.to_be_bytes() {
                    out.extend_from_slice(&PAIRS[0][usize::from(b)]);
                }
                out.extend_from_slice(b": ");
                Ok(())
            }
            _ if self.decimal => write!(out, "{:08}: ", at as i64),
            _ => write!(out, "{at:08x}: "),
        }
    }
    fn reverse(
        &self,
        input: impl Read,
        out: &mut impl Write,
        mut file: Option<&mut File>,
    ) -> io::Result<()> {
        let mut reader = BufReader::new(input);
        if self.plain {
            let mut high = None;
            let mut after_pair = false;
            let mut junk = false;
            let mut placed = false;
            let mut file = file.map(io::BufWriter::new);
            while let Some(b) = reader.by_ref().bytes().next() {
                let b = b?;
                if let Some(x) = (b as char).to_digit(16) {
                    if !std::mem::replace(&mut placed, true) {
                        let start = u64::try_from(self.seek).map_err(|_| backwards())?;
                        match &mut file {
                            Some(file) => drop(file.seek(SeekFrom::Start(start))?),
                            None => drop(io::copy(&mut io::repeat(0).take(start), out)?),
                        }
                    }
                    junk = false;
                    after_pair = high.is_some();
                    if let Some(a) = high.take() {
                        let byte = [(a * 16 + x) as u8];
                        match &mut file {
                            Some(file) => file.write_all(&byte)?,
                            None => out.write_all(&byte)?,
                        }
                    } else {
                        high = Some(x)
                    }
                } else if !b.is_ascii_whitespace() {
                    // A broken pair (including 0x) discards only its high digit.
                    // Two junk characters after a pair end the line's data.
                    high = None;
                    if junk {
                        reader.skip_until(b'\n')?;
                        after_pair = false;
                    }
                    junk = after_pair;
                }
            }
            return file.map_or(Ok(()), |mut file| file.flush());
        }
        let mut pos = 0;
        // A row has an address, a bounded number of hex cells and
        // an ignored display suffix. Do not buffer an arbitrary suffix.
        let mut line = Vec::new();
        loop {
            line.clear();
            let bound = 64 + self.cols * if self.bits { 9 } else { 4 };
            if reader
                .by_ref()
                .take(bound as u64)
                .read_until(b'\n', &mut line)?
                == 0
            {
                break;
            }
            let whole = line.last() == Some(&b'\n');
            if whole {
                line.pop();
            } else if line.len() == bound {
                reader.skip_until(b'\n')?;
            }
            // The first hex digits are the address, and one character of any
            // kind ends it.
            let Some(start) = line.iter().position(u8::is_ascii_hexdigit) else {
                continue;
            };
            let line = &line[start..];
            let Some(end) = line.iter().position(|b| !b.is_ascii_hexdigit()) else {
                continue;
            };
            let digits = std::str::from_utf8(&line[..end]).unwrap_or_default();
            let Ok(address) = u64::from_str_radix(digits, 16) else {
                continue;
            };
            let data = &line[end + 1..];
            // An address says where to go on, also without bytes, once anything follows.
            if data.is_empty() && !whole {
                continue;
            }
            let bytes = decode(data, if self.bits { 2 } else { 16 }, self.cols);
            let address = address
                .checked_add_signed(self.seek)
                .ok_or_else(backwards)?;
            if let Some(dst) = file.as_deref_mut() {
                dst.seek(SeekFrom::Start(address))?;
                dst.write_all(&bytes)?
            } else {
                if address < pos {
                    out.flush()?;
                    return Err(backwards());
                }
                io::copy(&mut io::repeat(0).take(address - pos), out)?;
                out.write_all(&bytes)?;
                pos = address
                    .checked_add(bytes.len() as u64)
                    .ok_or_else(|| io::Error::other("offset overflow"))?
            }
        }
        Ok(())
    }
    /// One row of a dump in colors: its address, its cells, and its text.
    fn row(&self, at: u64, data: &[u8], out: &mut Vec<u8>) -> io::Result<()> {
        self.address(at, out)?;
        let (group, width) = (self.group, if self.bits { 8 } else { 2 });
        let (slots, filled) = if self.little {
            (
                self.cols.next_multiple_of(group),
                data.len().next_multiple_of(group),
            )
        } else {
            (self.cols, data.len())
        };
        for i in 0..filled {
            if i > 0 && i % group == 0 {
                out.push(b' ');
            }
            if !self.little {
                self.cell(data[i], out);
                continue;
            }
            let start = i / group * group;
            let missing = (start + group).saturating_sub(data.len());
            // The bytes that a last group lacks come before the ones it has.
            if i - start >= missing {
                self.cell(data[start + group - 1 - (i - start)], out);
            } else if i == start {
                for _ in 0..missing {
                    paint(out, b'1', b" ");
                }
                bu_io::pad(out, b' ', missing)?;
            }
        }
        // There is a colored space for each cell that is not there, within the
        // same width. Bits have no colors.
        let end = |cells: usize| cells * width + cells.div_ceil(group).max(1) - 1;
        let empty = end(slots) - end(filled) + 2;
        let missing = slots - filled;
        if !self.bits && missing > 0 {
            let before = (2 * group + 1) * missing / group - missing
                + usize::from(filled.is_multiple_of(group));
            bu_io::pad(out, b' ', before)?;
            for _ in 0..missing {
                paint(out, b'1', b" ");
            }
            bu_io::pad(out, b' ', empty - before - missing)?;
        } else {
            bu_io::pad(out, b' ', empty)?;
        }
        for &b in data {
            let (c, color) = shown(b, self.ebcdic);
            paint(out, color, &[c]);
        }
        out.push(b'\n');
        Ok(())
    }
    fn cell(&self, b: u8, out: &mut Vec<u8>) {
        if self.bits {
            out.extend(binary(b));
        } else {
            let color = shown(b, self.ebcdic).1;
            paint(out, color, &self.pairs()[usize::from(b)]);
        }
    }
    /// The digits of all bytes, in lines of so many, or in one line.
    fn digits(&self, mut input: impl Read, out: &mut impl Write) -> io::Result<()> {
        let mut block = vec![0; bu_io::PIECE];
        let mut text = Vec::new();
        let mut col = 0;
        loop {
            let n = match input.read(&mut block) {
                Ok(0) => break,
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e),
            };
            let mut data = &block[..n];
            while !data.is_empty() {
                let room = match self.cols {
                    0 => data.len(),
                    cols => data.len().min(cols - col),
                };
                let (row, rest) = data.split_at(room);
                text.clear();
                text.extend(row.iter().flat_map(|&b| self.pairs()[usize::from(b)]));
                (data, col) = (rest, col + room);
                if col == self.cols {
                    text.push(b'\n');
                    col = 0;
                }
                out.write_all(&text)?;
            }
        }
        if col > 0 {
            writeln!(out)?;
        }
        Ok(())
    }
    fn dump(&self, input: impl Read, out: &mut impl Write) -> io::Result<()> {
        if self.plain {
            return self.digits(input, out);
        }
        let zero = u64::from(self.include && self.zero);
        let input = input.chain(io::repeat(0).take(zero));
        let mut input = BufReader::with_capacity(bu_io::PIECE, input);
        let layout = (!self.color && !self.include).then(|| self.layout());
        let mut total = 0u64;
        let mut row = vec![0; self.cols];
        let (mut line, mut held, mut between) = (Vec::new(), Vec::new(), Vec::new());
        let mut zeros = 0u64;
        if self.include {
            if let Some(n) = &self.name {
                writeln!(out, "unsigned char {n}[] = {{")?
            }
        }
        loop {
            let mut used = 0;
            while used < row.len() {
                let n = input.read(&mut row[used..])?;
                if n == 0 {
                    break;
                }
                used += n
            }
            if used == 0 {
                break;
            }
            let data = &row[..used];
            if self.include {
                if total > 0 {
                    writeln!(out, ",")?
                }
                line.clear();
                for (i, &b) in data.iter().enumerate() {
                    line.extend_from_slice(if i == 0 { b"  0" } else { b", 0" });
                    if self.bits {
                        line.push(b'b');
                        line.extend(binary(b));
                    } else {
                        line.push(if self.upper { b'X' } else { b'x' });
                        line.extend(self.pairs()[usize::from(b)]);
                    }
                }
                out.write_all(&line)?;
            } else {
                line.clear();
                match &layout {
                    Some(layout) => self.plain_row(layout, total, data, &mut line)?,
                    None => self.row(total, data, &mut line)?,
                }
                // The first of the rows of zeros is shown, and so is the last
                // of the dump. One row between is, but more become an asterisk.
                if self.autoskip && data.iter().all(|b| *b == 0) {
                    zeros += 1;
                    if zeros > 1 {
                        if zeros == 3 {
                            between.clone_from(&held);
                        }
                        std::mem::swap(&mut held, &mut line);
                        total += used as u64;
                        continue;
                    }
                } else {
                    if zeros == 2 {
                        out.write_all(&held)?;
                    } else if zeros > 2 {
                        writeln!(out, "*")?;
                    }
                    zeros = 0;
                }
                out.write_all(&line)?;
            }
            total += used as u64
        }
        if zeros == 3 {
            out.write_all(&between)?;
        } else if zeros > 3 {
            writeln!(out, "*")?;
        }
        if zeros > 1 {
            out.write_all(&held)?;
        }
        if self.include {
            if total != 0 {
                writeln!(out)?
            }
            total -= zero;
            if let Some(n) = &self.name {
                writeln!(
                    out,
                    "}};\nunsigned int {n}_{} = {total};",
                    if self.capitalize { "LEN" } else { "len" }
                )?
            }
        }
        Ok(())
    }
}

fn identifier(s: &std::ffi::OsStr) -> String {
    s.as_encoded_bytes()
        .iter()
        .map(|&b| {
            if b.is_ascii_alphanumeric() {
                char::from(b)
            } else {
                '_'
            }
        })
        .collect()
}
/// An error with an exit status of its own.
#[derive(Debug)]
struct Failure(u8, String);
impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.1)
    }
}
impl std::error::Error for Failure {}
fn failure(status: u8, message: impl Into<String>) -> io::Error {
    io::Error::other(Failure(status, message.into()))
}
fn backwards() -> io::Error {
    failure(5, "Sorry, cannot seek backwards.")
}
fn unseekable() -> io::Error {
    failure(4, "Sorry, cannot seek.")
}
/// Standard input or a file, whose errors are those of the input.
struct Input<R>(R);
impl<R: Read> Read for Input<R> {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.0
            .read(bytes)
            .map_err(|e| failure(2, bu_diag::file_error(&e)))
    }
}
/// Where -s puts the start of the input, or `None` when it stays where it is.
fn place((relative, from_end, seek): (bool, bool, i64)) -> io::Result<Option<SeekFrom>> {
    Ok(Some(match u64::try_from(seek) {
        Ok(0) if relative && !from_end => return Ok(None),
        _ if relative => SeekFrom::Current(seek),
        _ if from_end => SeekFrom::End(seek),
        Ok(start) => SeekFrom::Start(start),
        Err(_) => return Err(unseekable()),
    }))
}
/// Move INPUT to where -s puts it, and return the address of what follows. A pipe
/// is read up to there.
fn skip(
    mut file: &File,
    input: &mut dyn Read,
    start: (bool, bool, i64),
) -> io::Result<Option<i64>> {
    let Some(place) = place(start)? else {
        return Ok(None);
    };
    let (_, from_end, seek) = start;
    match (file.seek(place), place) {
        // A device may say that it is somewhere else.
        (Ok(_), SeekFrom::Start(_)) => Ok(Some(seek)),
        (Ok(at), _) => Ok(Some(at as i64)),
        (Err(_), _) if from_end => Err(unseekable()),
        (Err(_), _) => {
            let n = u64::try_from(seek).map_err(|_| unseekable())?;
            if io::copy(&mut input.take(n), &mut io::sink())? < n {
                return Err(unseekable());
            }
            Ok(Some(seek))
        }
    }
}
/// Report a file that does not open, which its name may need as bytes.
fn opening(status: u8, name: &std::ffi::OsStr, error: &io::Error) -> io::Error {
    let mut err = io::stderr().lock();
    let _ = err
        .write_all(b"xxd: ")
        .and_then(|()| err.write_all(name.as_encoded_bytes()))
        .and_then(|()| writeln!(err, ": {}", bu_diag::file_error(error)));
    failure(status, "")
}
fn execute(p: bu_opt::Parsed<'_>) -> io::Result<()> {
    let mut cfg = Config::default();
    let columns = || failure(1, "invalid number of columns (max. 256).");
    let automatic =
        bu_sys::isatty_fd(1) && std::env::var_os("NO_COLOR").is_none_or(|v| v.is_empty());
    cfg.color = automatic;
    let mut start = (true, false, 0);
    let mut limit = u64::MAX;
    let mut cols = None;
    let mut group = None;
    for o in p.options {
        let v = &*o.value.unwrap_or_default().to_string_lossy();
        match o.name {
            "plain" | "postscript" => cfg.plain = true,
            "include" => cfg.include = true,
            "zero" => cfg.zero = true,
            "revert" => cfg.reverse = true,
            "upper" => cfg.upper = true,
            "bits" => cfg.bits = true,
            "little" => cfg.little = true,
            "capitalize" => cfg.capitalize = true,
            "autoskip" => cfg.autoskip = !cfg.autoskip,
            "EBCDIC" => cfg.ebcdic = true,
            "decimal" => cfg.decimal = true,
            "color" => {
                cfg.color = match v {
                    "always" => true,
                    "never" => false,
                    "auto" => automatic,
                    _ => return Err(failure(1, format!("invalid -R value '{v}'"))),
                }
            }
            "cols" => {
                cols = Some(usize::try_from(number(v) as i32).map_err(|_| columns())?);
            }
            "groupsize" => group = usize::try_from(number(v) as i32).ok(),
            "len" => limit = u64::try_from(number(v)).unwrap_or(u64::MAX),
            "seek" => {
                start = position(v);
                cfg.seek = start.2;
            }
            "offset" => cfg.offset = position(v).2,
            "name" => cfg.name = Some(identifier(o.value.unwrap())),
            _ => unreachable!(),
        }
    }
    cfg.cols = cols
        .filter(|&n| n != 0 || cfg.plain)
        .unwrap_or(if cfg.plain {
            30
        } else if cfg.bits {
            6
        } else if cfg.include {
            12
        } else {
            16
        });
    if [cfg.plain, cfg.little, cfg.bits || cfg.include]
        .iter()
        .filter(|&&kind| kind)
        .count()
        > 1
    {
        return Err(failure(1, "only one of -b, -e, -u, -p, -i can be used"));
    }
    if cfg.reverse && (cfg.little || cfg.include) {
        return Err(failure(255, "Sorry, cannot revert this type of hexdump"));
    }
    if !cfg.plain && !cfg.include && cfg.cols > 256 {
        return Err(columns());
    }
    cfg.group = group
        .filter(|n| *n > 0 && *n <= cfg.cols)
        .unwrap_or(if group.is_some() {
            cfg.cols
        } else if cfg.bits {
            1
        } else if cfg.little {
            4
        } else {
            2
        });
    if cfg.little && !cfg.group.is_power_of_two() && group.is_some_and(|n| n <= cfg.cols) {
        return Err(failure(
            1,
            "number of octets per group must be a power of 2 with -e.",
        ));
    }
    if p.operands.len() > 2 {
        return Err(failure(1, "too many files"));
    }
    let mut source = None;
    let mut input: Box<dyn Read> = match p.operands.first() {
        Some(f) if *f != "-" => {
            let file = File::open(f).map_err(|e| opening(2, f, &e))?;
            let info = file.metadata()?;
            source = Some((info.dev(), info.ino()));
            if cfg.name.is_none() {
                let mut n = identifier(f);
                if n.starts_with(|c: char| c.is_ascii_digit()) {
                    n.insert_str(0, "__")
                }
                cfg.name = Some(n)
            }
            if !cfg.reverse {
                let at = skip(&file, &mut &file, start)?;
                cfg.offset = cfg.offset.wrapping_add(at.unwrap_or(0))
            }
            Box::new(Input(file))
        }
        _ => {
            let mut stdin = io::stdin().lock();
            // Another program may have read the start of the same file.
            let mut file = File::from(stdin.as_fd().try_clone_to_owned()?);
            if cfg.reverse {
                // A file is read from its start, and a pipe from where it is.
                let _ = file.rewind();
            } else {
                let at = skip(&file, &mut stdin, start)?;
                cfg.offset = cfg.offset.wrapping_add(at.unwrap_or(0))
            }
            Box::new(Input(stdin))
        }
    };
    if cfg.capitalize {
        if let Some(n) = cfg.name.as_mut() {
            n.make_ascii_uppercase()
        }
    }
    let mut file = match p.operands.get(1) {
        Some(f) if *f != "-" => {
            let dest = OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(false)
                .open(f)
                .map_err(|e| opening(3, f, &e))?;
            let info = dest.metadata()?;
            if source == Some((info.dev(), info.ino())) {
                return Err(io::Error::other("input and output refer to the same file"));
            }
            if !cfg.reverse && info.is_file() {
                dest.set_len(0)?
            }
            Some(dest)
        }
        _ => None,
    };
    if cfg.reverse {
        // Standard output may be a file too, whose addresses start where it is.
        if file.is_none() {
            let mut out = File::from(io::stdout().as_fd().try_clone_to_owned()?);
            if out.metadata()?.is_file() {
                let start = out.stream_position()?;
                cfg.seek = cfg.seek.saturating_add_unsigned(start);
                file = Some(out);
            }
        }
        // A pipe has no addresses, so what lies between its rows is written.
        if let Some(mut out) = file.take_if(|out| out.stream_position().is_err()) {
            return bu_io::buffered(&mut out, |out| cfg.reverse(input, out, None));
        }
        return bu_diag::stdout(|out| cfg.reverse(input, out, file.as_mut()));
    }
    let input = input.by_ref().take(limit);
    match file {
        Some(file) => bu_io::buffered(file, |out| cfg.dump(input, out)),
        None => bu_diag::stdout(|out| cfg.dump(input, out)),
    }
}

pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> ExitCode {
    bu_sys::restore_sigpipe();
    let d = Diagnostics("xxd");
    let mut args = argv.skip(1).collect::<Vec<_>>();
    let mut value = false;
    for a in &mut args {
        if std::mem::take(&mut value) {
            continue;
        }
        if a == "--" {
            break;
        }
        let Some(s) = a.to_str().filter(|s| !s.starts_with("--")) else {
            continue;
        };
        if matches!(
            s,
            "-cols" | "-len" | "-seek" | "-groupsize" | "-offset" | "-name" | "-capitalize"
        ) {
            value = s != "-capitalize";
            *a = format!("-{s}").into()
        } else if let Some(letter) = s.strip_prefix('-').and_then(|s| s.chars().next()) {
            // A flag is its first letter, so -ps, -plain, and -p are the same.
            if "abCdEehiPprtuv".contains(letter) {
                *a = format!("-{letter}").into()
            } else {
                value = s.len() == 2 && "cglnosR".contains(letter);
            }
        }
    }
    let p = match bu_opt::parse(OPT, &args, true) {
        Ok(p) => p,
        Err(e) => return d.usage(e, 1),
    };
    for o in &p.options {
        match o.name {
            "help" => return d.help(HELP, 0),
            "version" => return d.version(env!("CARGO_PKG_VERSION"), 0),
            _ => (),
        }
    }
    match execute(p) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => match e
            .get_ref()
            .and_then(|cause| cause.downcast_ref::<Failure>())
        {
            Some(Failure(status, message)) if message.is_empty() => (*status).into(),
            Some(Failure(status, message)) => d.error(message, *status),
            None => d.error(bu_diag::file_error(&e), 3),
        },
    }
}
