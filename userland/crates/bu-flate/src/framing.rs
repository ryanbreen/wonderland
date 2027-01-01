use super::*;
use bu_crc::{adler32, crc32};
use std::cell::Cell;

#[derive(Default, Debug)]
pub struct Stats {
    pub size: u64,
    pub checksum: u32,
    pub header: u64,
    pub members: u64,
    /// Whether anything but zero bytes follows the last member, and whether such bytes do.
    pub trailing: bool,
    pub padded: bool,
    /// Whether that is a file of compress(1), whose first byte has been read.
    pub lzw: bool,
    /// Final component of the first member's FNAME (RFC 1952 section 2.3.1).
    pub basename: Vec<u8>,
    pub mtime: u32,
    pub extra: Option<u16>,
}

pub(super) struct Checked<'a, W> {
    pub out: &'a mut W,
    pub stats: Stats,
    pub format: Format,
}
impl<W: Write> Write for Checked<'_, W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = self.out.write(buf)?;
        self.stats.update(self.format, &buf[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}
impl Stats {
    /// What follows the data of a stream that is over.
    pub(super) fn trailer(&self, format: Format, out: &mut Vec<u8>) {
        match format {
            Format::Gzip => {
                out.extend(self.checksum.to_le_bytes());
                out.extend((self.size as u32).to_le_bytes());
            }
            Format::Zlib => out.extend(self.checksum.to_be_bytes()),
            Format::Raw => (),
        }
    }
    pub(super) fn update(&mut self, format: Format, buf: &[u8]) {
        self.size += buf.len() as u64;
        self.checksum = match format {
            Format::Zlib => adler32(self.checksum, buf),
            Format::Gzip => crc32(self.checksum, buf),
            Format::Raw => 0,
        };
    }
    pub(super) fn verify(&self, crc: u32, size: u32) -> io::Result<()> {
        if self.checksum != crc {
            return Err(invalid("invalid compressed data--crc error"));
        }
        if self.size as u32 != size {
            return Err(invalid("invalid compressed data--length error"));
        }
        Ok(())
    }
}

// RFC 1952 §2.3.1. Retain only the first member's metadata, even
// when reporting the final member's size and checksum.
fn gzip_header(input: &mut impl Read, work: &mut Work, stats: &mut Stats) -> io::Result<u64> {
    // What a bad header holds is known before the rest arrives.
    let refused = |what: String| {
        let text = what + " -- not supported";
        Err(io::Error::new(io::ErrorKind::InvalidData, text))
    };
    let mut header = [0; 10];
    input.read_exact(&mut header[..3])?;
    if header[..2] != [31, 139] {
        return Err(invalid("not in gzip format"));
    }
    if header[2] != 8 {
        return refused(format!("unknown method {}", header[2]));
    }
    input.read_exact(&mut header[3..4])?;
    let flags = header[3];
    if flags & 0x20 != 0 {
        return refused("is encrypted".into());
    }
    if flags & 0xc0 != 0 {
        return refused(format!("has flags {:#x}", flags & 0xc0));
    }
    input.read_exact(&mut header[4..])?;
    if stats.members == 1 {
        stats.mtime = u32::from_le_bytes(header[4..8].try_into().unwrap());
    }
    let mut crc = crc32(0, &header);
    let mut size = 10;
    let mut next = || -> io::Result<u8> {
        work.charge(1)?;
        let byte = read::<1>(input)?;
        crc = crc32(crc, &byte);
        size += 1;
        Ok(byte[0])
    };
    if flags & 4 != 0 {
        let length = u16::from_le_bytes([next()?, next()?]);
        if stats.members == 1 {
            stats.extra = Some(length);
        }
        for _ in 0..length {
            next()?;
        }
    }
    if flags & 8 != 0 {
        // Bound each component to Breenix NAME_MAX (255 bytes).
        // Skip an overlong name to avoid restoring a truncated one.
        let mut overflow = false;
        loop {
            let byte = next()?;
            if byte == 0 {
                break;
            }
            if stats.members != 1 {
                continue;
            }
            if byte == b'/' {
                stats.basename.clear();
                overflow = false;
            } else if stats.basename.len() == 255 {
                stats.basename.clear();
                overflow = true;
            } else if !overflow {
                stats.basename.push(byte);
            }
        }
        if matches!(stats.basename.as_slice(), b"." | b"..") {
            stats.basename.clear();
        }
    }
    if flags & 16 != 0 {
        while next()? != 0 {}
    }
    if flags & 2 != 0 {
        let (sum, crc) = (u16::from_le_bytes(read(input)?), crc as u16);
        if sum != crc {
            let text = format!("header checksum 0x{sum:04x} != computed checksum 0x{crc:04x}");
            return Err(io::Error::new(io::ErrorKind::InvalidData, text));
        }
        size += 2;
    }
    Ok(size)
}

/// Decode raw DEFLATE, a zlib stream, or concatenated gzip members.
/// Raw and zlib leave subsequent bytes in the caller's buffered reader.
/// Size and checksum describe the final member, as in gzip --list.
pub fn decode(
    input: &mut impl BufRead,
    out: &mut impl Write,
    format: Format,
    work: &mut Work,
) -> io::Result<Stats> {
    decode_inner::<inflate::Inflater>(input, out, format, work, Rest::Dropped)
}

/// Decode as `decode` does, for data that come slowly. Before this asks for more of the input,
/// all that the last part of it holds goes out. That is so before an error too.
pub fn decode_live(
    input: &mut impl BufRead,
    out: &mut impl Write,
    format: Format,
    work: &mut Work,
) -> io::Result<Stats> {
    decode_inner::<Unpacker>(input, out, format, work, Rest::Dropped)
}

/// Decode one gzip member, and leave what follows it in the reader.
pub fn decode_member(
    input: &mut impl BufRead,
    out: &mut impl Write,
    work: &mut Work,
) -> io::Result<Stats> {
    decode_inner::<inflate::Inflater>(input, out, Format::Gzip, work, Rest::Left)
}

/// Decode gzip members, and copy what follows the last one as it is.
pub fn decode_and_copy(
    input: &mut impl BufRead,
    out: &mut impl Write,
    work: &mut Work,
) -> io::Result<Stats> {
    decode_inner::<inflate::Inflater>(input, out, Format::Gzip, work, Rest::Copied)
}

// Many small streams would spend their time on asking for this storage.
thread_local!(static KEPT: Cell<Option<inflate::Inflater>> = const { Cell::new(None) });

/// What becomes of the bytes after a gzip member that no other member starts with.
#[derive(Clone, Copy, PartialEq)]
enum Rest {
    /// They stay in the input, as the next member does.
    Left,
    Dropped,
    Copied,
}

/// A way to decode the DEFLATE data of one member.
trait Inflate {
    /// One that is new, or that an earlier stream left.
    fn take() -> Self;
    fn give(self);
    fn inflate(
        &mut self,
        input: &mut impl BufRead,
        out: &mut impl Write,
        window: usize,
        work: &mut Work,
    ) -> io::Result<()>;
}
impl Inflate for inflate::Inflater {
    fn take() -> Self {
        KEPT.take().unwrap_or_else(Self::new)
    }
    fn give(self) {
        KEPT.set(Some(self));
    }
    #[inline(always)]
    fn inflate(
        &mut self,
        input: &mut impl BufRead,
        out: &mut impl Write,
        window: usize,
        work: &mut Work,
    ) -> io::Result<()> {
        self.inflate(input, out, window, work)
    }
}
impl Inflate for Unpacker {
    fn take() -> Self {
        Self::new()
    }
    fn give(self) {}
    fn inflate(
        &mut self,
        input: &mut impl BufRead,
        out: &mut impl Write,
        window: usize,
        work: &mut Work,
    ) -> io::Result<()> {
        self.again(window);
        while !self.over() {
            let part = input.fill_buf()?;
            if part.is_empty() {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
            let size = part.len();
            self.unpack_to(part, out, work)?;
            input.consume(size - self.after());
        }
        Ok(())
    }
}

fn decode_inner<I: Inflate>(
    input: &mut impl BufRead,
    out: &mut impl Write,
    format: Format,
    work: &mut Work,
    rest: Rest,
) -> io::Result<Stats> {
    let mut inflater = I::take();
    let result = members(&mut inflater, input, out, format, work, rest);
    inflater.give();
    result
}

fn members<I: Inflate>(
    inflater: &mut I,
    input: &mut impl BufRead,
    out: &mut impl Write,
    format: Format,
    work: &mut Work,
    rest: Rest,
) -> io::Result<Stats> {
    let mut first = Stats::default();
    loop {
        work.charge(1)?;
        let mut stats = Stats {
            members: first.members + 1,
            basename: first.basename,
            mtime: first.mtime,
            extra: first.extra,
            ..Default::default()
        };
        let mut window = WINDOW;
        match format {
            Format::Raw => (),
            Format::Gzip => {
                // The lookahead after a trailer consumed the first magic byte.
                let prefix: &[u8] = if stats.members == 1 { &[] } else { &[31] };
                stats.header = gzip_header(&mut prefix.chain(&mut *input), work, &mut stats)?;
            }
            Format::Zlib => {
                // RFC 1950 §2.2, including the advertised window bound.
                let [cmf, flg] = read(input)?;
                if cmf & 15 != 8 || cmf >> 4 > 7 || u16::from_be_bytes([cmf, flg]) % 31 != 0 {
                    return Err(corrupt());
                }
                if flg & 32 != 0 {
                    return Err(invalid("preset dictionary required"));
                }
                window = 1 << ((cmf >> 4) + 8);
                stats.header = 2;
                stats.checksum = 1;
            }
        }
        let mut checked = Checked { out, format, stats };
        inflater.inflate(input, &mut checked, window, work)?;
        let mut result = checked.stats;
        match format {
            Format::Raw => return Ok(result),
            Format::Zlib => {
                if u32::from_be_bytes(read(input)?) != result.checksum {
                    return Err(invalid("Adler-32 mismatch"));
                }
                return Ok(result);
            }
            Format::Gzip => {
                result.verify(
                    u32::from_le_bytes(read(input)?),
                    u32::from_le_bytes(read(input)?),
                )?;
                if rest == Rest::Left {
                    return Ok(result);
                }
                // The two magic bytes may straddle a buffer boundary.
                if let Some(&byte) = input.fill_buf()?.first() {
                    input.consume(1);
                    match input.fill_buf()?.first() {
                        Some(139) if byte == 31 => {
                            first = result;
                            continue;
                        }
                        Some(157) if byte == 31 => {
                            result.trailing = true;
                            result.lzw = true;
                            return Ok(result);
                        }
                        _ if rest == Rest::Copied => {
                            out.write_all(&[byte])?;
                            io::copy(input, out)?;
                            // The sizes no longer tell what the headers take.
                            result.header = 0;
                            return Ok(result);
                        }
                        // Too short to say whether a member was to follow.
                        None if byte != 0 => return Err(io::ErrorKind::UnexpectedEof.into()),
                        _ => {}
                    }
                    work.charge(1)?;
                    result.trailing = byte != 0;
                    result.padded = byte == 0;
                }
                loop {
                    let bytes = input.fill_buf()?;
                    if bytes.is_empty() {
                        return Ok(result);
                    }
                    let n = bytes.len();
                    work.charge(n as u64)?;
                    let more = bytes.iter().any(|&b| b != 0);
                    result.trailing |= more;
                    result.padded |= !more;
                    input.consume(n);
                }
            }
        }
    }
}

/// Decodes gzip members that come in parts, for a caller that cannot wait for the next one.
#[derive(Default)]
pub struct GzipUnpacker {
    inflater: Unpacker,
    stats: Stats,
    place: Place,
    /// The start of a header or of a trailer whose rest is still to come.
    held: Vec<u8>,
}
/// Where in a member the last part ended.
#[derive(Default, Clone, Copy, PartialEq)]
enum Place {
    #[default]
    Header,
    Data,
    Trailer,
}
impl GzipUnpacker {
    /// The longest header that this keeps until the rest of it is there.
    const HEADER: usize = 1 << 17;
    pub fn new() -> Self {
        Self::default()
    }
    /// Append what the next part holds. Up to about 1032 bytes come out of each byte, so it stops
    /// when about `most` of them did, and at the latest 128 KiB later. True means that more is
    /// there, which a call with an empty part gives.
    pub fn unpack(&mut self, part: &[u8], out: &mut Vec<u8>, most: usize) -> io::Result<bool> {
        let goes_on = |work: &Work| work.steps < most as u64;
        let mut work = Work::default();
        let held = std::mem::take(&mut self.held);
        let joined;
        let mut rest = part;
        if !held.is_empty() {
            joined = [&held[..], part].concat();
            rest = &joined;
        }
        while !rest.is_empty() {
            if !goes_on(&work) {
                self.held = rest.to_vec();
                return Ok(true);
            }
            match self.place {
                Place::Header => {
                    let mut input = rest;
                    match gzip_header(&mut input, &mut work, &mut Stats::default()) {
                        Ok(_) => rest = input,
                        Err(error)
                            if error.kind() == io::ErrorKind::UnexpectedEof
                                && rest.len() < Self::HEADER =>
                        {
                            break
                        }
                        Err(error) => return Err(error),
                    }
                    self.inflater.again(WINDOW);
                    self.stats = Stats {
                        members: self.stats.members + 1,
                        ..Default::default()
                    };
                    self.place = Place::Data;
                }
                Place::Data => {
                    let mut checked = Checked {
                        out: &mut *out,
                        stats: std::mem::take(&mut self.stats),
                        format: Format::Gzip,
                    };
                    let inflater = &mut self.inflater;
                    let result = inflater.unpack_while(rest, &mut checked, &mut work, goes_on);
                    self.stats = checked.stats;
                    result?;
                    rest = &rest[rest.len() - self.inflater.after()..];
                    if self.inflater.over() {
                        self.place = Place::Trailer;
                    } else if !goes_on(&work) {
                        self.held = self.inflater.take_rest();
                        return Ok(!self.held.is_empty());
                    }
                }
                Place::Trailer => {
                    let Some((trailer, after)) = rest.split_first_chunk::<8>() else {
                        break;
                    };
                    let [a, b, c, d, sizes @ ..] = *trailer;
                    self.stats
                        .verify(u32::from_le_bytes([a, b, c, d]), u32::from_le_bytes(sizes))?;
                    rest = after;
                    self.place = Place::Header;
                }
            }
        }
        self.held = rest.to_vec();
        Ok(false)
    }
    /// Whether the last part ended with a whole member.
    pub fn is_whole(&self) -> bool {
        self.stats.members > 0 && self.place == Place::Header && self.held.is_empty()
    }
}

/// Write one member. The optional name is a basename in native bytes.
/// Level 0 writes stored blocks, and levels 1 through 9 search for matches.
pub fn encode(
    input: &mut impl Read,
    out: &mut impl Write,
    format: Format,
    level: u8,
    name: Option<&[u8]>,
    mtime: u32,
) -> io::Result<Stats> {
    encode_inner(input, out, format, level, name, mtime, false)
}

/// Write a single gzip member with content-defined DEFLATE restarts.
pub fn encode_rsyncable(
    input: &mut impl Read,
    out: &mut impl Write,
    level: u8,
    name: Option<&[u8]>,
    mtime: u32,
) -> io::Result<Stats> {
    encode_inner(input, out, Format::Gzip, level, name, mtime, true)
}

fn encode_inner(
    input: &mut impl Read,
    out: &mut impl Write,
    format: Format,
    level: u8,
    name: Option<&[u8]>,
    mtime: u32,
    rsyncable: bool,
) -> io::Result<Stats> {
    if level > 9 {
        return Err(invalid("invalid compression level"));
    }
    let mut stats = Stats {
        members: 1,
        ..Stats::default()
    };
    let mut header = Vec::new();
    match format {
        Format::Raw => (),
        Format::Gzip => {
            if name.is_some_and(|n| n.contains(&0) || n.contains(&b'/')) {
                return Err(invalid("invalid gzip basename"));
            }
            header.extend([31, 139, 8, if name.is_some() { 8 } else { 0 }]);
            header.extend(mtime.to_le_bytes());
            // XFL and Unix OS, RFC 1952 §2.3.1.
            let xfl = match level {
                1 => 4,
                9 => 2,
                _ => 0,
            };
            header.extend([xfl, 3]);
            if let Some(n) = name {
                header.extend(n);
                header.push(0);
            }
        }
        Format::Zlib => {
            let flg = match level {
                0 | 1 => 0,
                2..=5 => 64,
                6 => 128,
                _ => 192,
            };
            let h = 0x7800u16 | flg;
            header.extend((h + (31 - h % 31) % 31).to_be_bytes());
            stats.checksum = 1;
        }
    }
    stats.header = header.len() as u64;
    deflate::deflate(input, out, &header, level, format, &mut stats, rsyncable)?;
    Ok(stats)
}
