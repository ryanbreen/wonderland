//! funzip(1): the first member of a ZIP archive or a gzip file, from a pipe or a
//! file, to standard output. The words, the statuses, and what counts as damage
//! come from captures of the reference.
use super::directory::{long, short, wide, DESCRIPTOR};
use super::*;
use std::io::{BufRead, BufReader};

const HELP: &str = "\
Usage: funzip [-PASSWORD] [FILE]
Write the first member of a ZIP archive, or the first of a gzip file, to
standard output. Without a FILE, read standard input. An encrypted member needs
a password. The terminal asks for it if it is not there.";

/// What goes out at a time. After damage the piece that has it stays away.
const PIECE: usize = 1 << 16;

const FORMAT: &str = "invalid compressed data--format violated";

fn stop(reason: &str, status: u8) -> io::Error {
    let line = format!("funzip error: {reason}\n");
    fail(io::stderr(), &[line.as_bytes()], status)
}

/// The input ended, or it can't be read.
fn cut(err: io::Error, reason: &str) -> io::Error {
    match err.kind() {
        io::ErrorKind::UnexpectedEof => stop(reason, 3),
        _ => err,
    }
}

/// Decrypts on the way, and takes no byte from the input before it is used.
struct Clear<R> {
    input: R,
    keys: Option<crypt::Keys>,
    /// The next bytes of the input as plain text.
    plain: Vec<u8>,
    used: usize,
    /// How many bytes were used in all.
    total: u64,
}
impl<R: BufRead> Read for Clear<R> {
    fn read(&mut self, data: &mut [u8]) -> Result<usize> {
        let n = self.fill_buf()?.read(data)?;
        self.consume(n);
        Ok(n)
    }
}
impl<R: BufRead> BufRead for Clear<R> {
    fn fill_buf(&mut self) -> Result<&[u8]> {
        let Some(keys) = &mut self.keys else {
            return self.input.fill_buf();
        };
        if self.used == self.plain.len() {
            self.plain = self.input.fill_buf()?.to_vec();
            self.used = 0;
            self.plain.iter_mut().for_each(|b| *b = keys.open(*b));
        }
        Ok(&self.plain[self.used..])
    }
    fn consume(&mut self, n: usize) {
        self.used += if self.keys.is_some() { n } else { 0 };
        self.total += n as u64;
        self.input.consume(n);
    }
}

/// Standard output, with the checksum and the size of what went there.
struct Pieces<W> {
    out: W,
    held: Vec<u8>,
    crc: u32,
    size: u64,
    failed: Option<io::Error>,
}
impl<W: Write> Pieces<W> {
    fn send(&mut self, n: usize) -> Result<()> {
        if let Err(err) = self.out.write_all(&self.held[..n]) {
            let kind = err.kind();
            self.failed = Some(err);
            return Err(kind.into());
        }
        self.held.drain(..n);
        Ok(())
    }
}
impl<W: Write> Write for Pieces<W> {
    fn write(&mut self, data: &[u8]) -> Result<usize> {
        let data = &data[..data.len().min(PIECE)];
        self.crc = bu_crc::crc32(self.crc, data);
        self.size += data.len() as u64;
        self.held.extend_from_slice(data);
        if self.held.len() >= PIECE {
            self.send(PIECE)?;
        }
        Ok(data.len())
    }
    fn flush(&mut self) -> Result<()> {
        Ok(())
    }
}

/// The first member's header, of either format.
struct Header {
    gzip: bool,
    sealed: bool,
    /// The last byte of the encryption header.
    check: u8,
    /// The sizes and the CRC follow the data.
    described: bool,
    method: u16,
    crc: u32,
    compressed: u64,
    size: u64,
    /// The sizes have 64 bits, APPNOTE §4.5.3.
    big: bool,
}

/// Read `n` bytes, or fail for this reason.
fn some(r: &mut impl Read, n: usize, reason: &str, status: u8) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    r.take(n as u64).read_to_end(&mut data)?;
    if data.len() < n {
        return Err(stop(reason, status));
    }
    Ok(data)
}

impl Header {
    fn read(r: &mut impl BufRead) -> Result<Self> {
        const NEITHER: &str = "input not a zip or gzip file";
        let mark = some(r, 2, NEITHER, 3)?;
        match &mark[..] {
            b"PK" => Self::zip(r),
            [31, 139] => Self::gzip(r),
            _ => Err(stop(NEITHER, 3)),
        }
    }

    /// APPNOTE §4.3.7. The offsets are two less, for the mark.
    fn zip(r: &mut impl BufRead) -> Result<Self> {
        const BAD: &str = "invalid zipfile";
        let h = some(r, 28, BAD, 3)?;
        if !h.starts_with(b"\x03\x04") {
            return Err(stop(BAD, 3));
        }
        let flags = short(&h, 4);
        let crc = long(&h, 12);
        some(r, short(&h, 24).into(), FORMAT, 4)?;
        let extra = some(r, short(&h, 26).into(), FORMAT, 4)?;
        let mut header = Self {
            gzip: false,
            sealed: flags & crypt::ENCRYPTED != 0,
            check: if flags & DESCRIPTOR != 0 { h[9] } else { h[15] },
            described: flags & DESCRIPTOR != 0,
            method: short(&h, 6),
            crc,
            compressed: long(&h, 16).into(),
            size: long(&h, 20).into(),
            big: false,
        };
        let all = u64::from(u32::MAX);
        header.big = header.compressed == all && header.size == all;
        if header.big {
            let mut rest = &extra[..];
            while rest.len() >= 4 {
                let (field, next) =
                    rest[4..].split_at(usize::from(short(rest, 2)).min(rest.len() - 4));
                if short(rest, 0) == 1 && field.len() >= 16 {
                    (header.size, header.compressed) = (wide(field, 0), wide(field, 8));
                }
                rest = next;
            }
        }
        Ok(header)
    }

    /// RFC 1952 section 2.3. Bit 5 stands for encryption, as in the reference.
    fn gzip(r: &mut impl BufRead) -> Result<Self> {
        let h = some(r, 8, "invalid gzip file", 3)?;
        if h[0] != 8 {
            return Err(stop("gzip file not deflated", 3));
        }
        let flags = h[1];
        if flags & 4 != 0 {
            let len = some(r, 2, FORMAT, 4)?;
            some(r, short(&len, 0).into(), FORMAT, 4)?;
        }
        for bit in [8, 16] {
            if flags & bit != 0 {
                let mut text = Vec::new();
                r.read_until(0, &mut text)?;
            }
        }
        if flags & 2 != 0 {
            some(r, 2, FORMAT, 4)?;
        }
        Ok(Self {
            gzip: true,
            sealed: flags & 32 != 0,
            check: 0,
            described: true,
            method: 8,
            crc: 0,
            compressed: 0,
            size: 0,
            big: false,
        })
    }

    /// Read what follows the data. A descriptor can come without its mark,
    /// APPNOTE §4.3.9.3.
    fn trailer(&mut self, r: &mut impl BufRead) -> Result<()> {
        let number = |r: &mut _| -> Result<u32> {
            let mut n = [0; 4];
            Read::read_exact(r, &mut n)?;
            Ok(u32::from_le_bytes(n))
        };
        if self.gzip {
            let end = |err| cut(err, "gzip file ended prematurely");
            self.crc = number(r).map_err(end)?;
            self.size = number(r).map_err(end)?.into();
        } else if self.described {
            let mut read = || -> Result<()> {
                self.crc = number(r)?;
                if self.crc == 0x0807_4b50 {
                    self.crc = number(r)?;
                }
                // The packed size counts for nothing.
                let sizes = if self.big { 4 } else { 2 };
                let sizes = (0..sizes).map(|_| number(r)).collect::<Result<Vec<_>>>()?;
                self.size = sizes[sizes.len() / 2].into();
                Ok(())
            };
            read().map_err(|err| cut(err, "zipfile ended prematurely"))?;
        }
        Ok(())
    }
}

/// Unpack the first member of `input`.
fn first(input: impl Read, out: impl Write, password: Option<Vec<u8>>) -> Result<()> {
    let mut r = BufReader::with_capacity(PIECE, input);
    let mut header = match Header::read(&mut r) {
        // Nothing can be read from a directory, so it is neither.
        Err(err) if err.kind() == io::ErrorKind::IsADirectory => {
            return Err(stop("input not a zip or gzip file", 3))
        }
        header => header?,
    };
    if !matches!(header.method, 0 | 8 | 9) {
        return Err(stop("first entry not deflated or stored--cannot unpack", 3));
    }
    let mut keys = None;
    if header.sealed {
        let password = match password {
            Some(password) => password,
            None => crypt::ask(b"Enter password: ")
                .map_err(|_| stop("no tty to prompt for password", 1))?,
        };
        let mut start = crypt::Keys::new(&password);
        let wrong = "incorrect password for first entry";
        let head = some(&mut r, crypt::HEADER as usize, wrong, 3)?;
        let last = head.into_iter().map(|b| start.open(b)).last();
        if last != Some(header.check) {
            return Err(stop(wrong, 3));
        }
        keys = Some(start);
    }
    let mut input = Clear {
        input: &mut r,
        keys,
        plain: Vec::new(),
        used: 0,
        total: 0,
    };
    let mut out = Pieces {
        out,
        held: Vec::with_capacity(2 * PIECE),
        crc: 0,
        size: 0,
        failed: None,
    };
    let result = match header.method {
        0 => {
            let packed = header.compressed;
            let size = packed.saturating_sub(if header.sealed { crypt::HEADER } else { 0 });
            if size != header.size {
                eprintln!("len {}, siz {packed}", header.size);
                return Err(stop("invalid compressed data--length mismatch", 4));
            }
            io::copy(&mut (&mut input).take(size), &mut out).and_then(|n| match n == size {
                true => Ok(()),
                false => Err(io::ErrorKind::UnexpectedEof.into()),
            })
        }
        8 => {
            let work = &mut bu_flate::Work::default();
            bu_flate::decode(&mut input, &mut out, bu_flate::Format::Raw, work).map(drop)
        }
        _ => {
            let mut work = Work {
                limit: u64::MAX,
                steps: 0,
            };
            deflate64::decode(&mut input, &mut out, &mut work)
        }
    };
    if let Some(err) = out.failed {
        return Err(err);
    }
    result.map_err(|err| match err.kind() {
        io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof => stop(FORMAT, 4),
        _ => err,
    })?;
    out.send(out.held.len())?;
    out.out.flush()?;
    header.trailer(&mut r)?;
    if out.crc != header.crc {
        return Err(stop("invalid compressed data--crc error", 4));
    }
    if out.size as u32 != header.size as u32 {
        return Err(stop("invalid compressed data--length error", 4));
    }
    let mut next = Vec::new();
    r.take(4).read_to_end(&mut next)?;
    if !header.gzip && next == b"PK\x03\x04" {
        eprintln!("funzip warning: zipfile has more than one entry--rest ignored");
    }
    Ok(())
}

pub(super) fn run(args: impl Iterator<Item = Vec<u8>>) -> Result<u8> {
    let mut args = args.peekable();
    let password = args.next_if(|a| a.len() > 1 && a.starts_with(b"-"));
    let file = args.next();
    if password.as_deref() == Some(b"--help") && file.is_none() {
        return bu_diag::stdout(|out| writeln!(out, "{HELP}")).map(|()| 0);
    }
    let password = password.map(|p| p[1..].to_vec());
    let out = io::stdout().lock();
    match file {
        Some(name) if name != b"-" => {
            let file = File::open(path(&name)).map_err(|_| stop("cannot find input file", 2))?;
            first(file, out, password)
        }
        _ if io::stdin().is_terminal() => {
            return Err(fail(io::stderr(), &[HELP.as_bytes(), b"\n"], 3));
        }
        _ => first(io::stdin().lock(), out, password),
    }
    .map(|()| 0)
}

/// A member that zip wrote to a pipe has a descriptor with sizes of 64 bits.
#[test]
fn a_streamed_member_is_read_whole() {
    let input = include_bytes!("../../../../zip/suite/golden/stream.out");
    let mut out = Vec::new();
    first(&input[..], &mut out, None).unwrap();
    assert_eq!(
        out,
        include_bytes!("../../../../zip/suite/inputs/stream.in")
    );
}
