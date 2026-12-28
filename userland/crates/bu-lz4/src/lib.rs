//! LZ4 frames and blocks, from the published "LZ4 Frame Format Description" (1.6.4) and
//! "LZ4 Block Format Description". The sections named here are theirs.
#![forbid(unsafe_code)]
pub mod block;
mod checksum;
mod chain;
mod fast;

use checksum::Hash;
use std::{
    fmt,
    io::{self, BufRead, Read, Write},
};

/// General structure of the frame: the magic number.
pub const MAGIC: [u8; 4] = [0x04, 0x22, 0x4d, 0x18];
/// A match reaches back this far at most.
const WINDOW: usize = 65535;
/// What `encode` puts into one block, and so what a reader needs for it.
const BLOCK: usize = 64 << 10;

// Frame descriptor, FLG byte.
const VERSION: u8 = 1 << 6;
const INDEPENDENT: u8 = 1 << 5;
const BLOCK_SUMS: u8 = 1 << 4;
const SIZE: u8 = 1 << 3;
const SUM: u8 = 1 << 2;
const DICTIONARY: u8 = 1;
/// Data blocks: the highest bit of a block's size says that it is not compressed.
const PLAIN: u32 = 1 << 31;

/// Legacy frame: its magic number, and what a block of it expands to at most.
const LEGACY: [u8; 4] = [0x02, 0x21, 0x4c, 0x18];
const LEGACY_BLOCK: usize = 8 << 20;

/// What is wrong with a frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    /// The input, or what follows a frame, is something else.
    Foreign,
    Truncated,
    /// A skippable frame has no end.
    Skipped,
    Version,
    Reserved,
    BlockSize,
    HeaderSum,
    BlockSum,
    Sum,
    /// The content is not as long as the frame says, or not as the caller said.
    Size,
    Data,
}
impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Foreign => "not in lz4 format",
            Self::Truncated => "unfinished stream",
            Self::Skipped => "unfinished skippable frame",
            Self::Version => "unknown version of the format",
            Self::Reserved => "reserved bits are set",
            Self::BlockSize => "a block is larger than the frame allows",
            Self::HeaderSum => "header checksum mismatch",
            Self::BlockSum => "block checksum mismatch",
            Self::Sum => "content checksum mismatch",
            Self::Size => "content size mismatch",
            Self::Data => "damaged data",
        })
    }
}
impl std::error::Error for Fault {}
impl From<Fault> for io::Error {
    fn from(fault: Fault) -> Self {
        let kind = match fault {
            Fault::Truncated | Fault::Skipped => io::ErrorKind::UnexpectedEof,
            _ => io::ErrorKind::InvalidData,
        };
        Self::new(kind, fault)
    }
}
/// The fault that an error of `decode` or `encode` stands for, if the data are to blame.
pub fn fault_of(e: &io::Error) -> Option<Fault> {
    e.get_ref()?.downcast_ref().copied()
}

fn cut(e: io::Error) -> io::Error {
    match e.kind() {
        io::ErrorKind::UnexpectedEof => Fault::Truncated.into(),
        _ => e,
    }
}
fn read<const N: usize>(input: &mut dyn BufRead) -> io::Result<[u8; N]> {
    let mut bytes = [0; N];
    input.read_exact(&mut bytes).map_err(cut)?;
    Ok(bytes)
}

/// Up to four bytes, and how many there were.
fn mark(input: &mut dyn BufRead) -> io::Result<([u8; 4], usize)> {
    let (mut bytes, mut count) = ([0; 4], 0);
    while count < 4 {
        match input.read(&mut bytes[count..]) {
            Ok(0) => break,
            Ok(n) => count += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok((bytes, count))
}

/// Whether this is one of the sixteen magic numbers of skippable frames.
fn skippable(magic: [u8; 4]) -> bool {
    matches!(magic, [0x50..=0x5f, 0x2a, 0x4d, 0x18])
}
/// Pass over the skippable frame whose magic number was just read.
fn skip(input: &mut dyn BufRead) -> io::Result<()> {
    let size = read(input).map_err(|e| match fault_of(&e) {
        Some(_) => Fault::Skipped.into(),
        None => e,
    })?;
    let length = u64::from(u32::from_le_bytes(size));
    if io::copy(&mut input.take(length), &mut io::sink())? != length {
        return Err(Fault::Skipped.into());
    }
    Ok(())
}

/// Expand frames, and pass over skippable ones. Return the start of what follows them, up
/// to four bytes, which is empty at the end of the input.
pub fn frames(input: &mut dyn BufRead, out: &mut dyn Write) -> io::Result<Vec<u8>> {
    loop {
        let (magic, count) = mark(input)?;
        if count == 4 && magic == MAGIC {
            decode(input, out)?;
        } else if count == 4 && skippable(magic) {
            skip(input)?;
        } else {
            return Ok(magic[..count].to_vec());
        }
    }
}

/// Expand all that lz4(1) reads: frames of both kinds, and none of a skippable one.
pub fn decode_all(input: &mut dyn BufRead, out: &mut dyn Write) -> io::Result<()> {
    let (mut magic, mut count) = mark(input)?;
    while count != 0 {
        match magic {
            MAGIC => decode(input, out)?,
            LEGACY => {
                let mut window = block::Window::new(LEGACY_BLOCK, false);
                let mut packed = Vec::new();
                loop {
                    (magic, count) = mark(input)?;
                    let length = u32::from_le_bytes(magic) as usize;
                    // No block is this large, so this is the start of something else.
                    if count < 4 || length > LEGACY_BLOCK + LEGACY_BLOCK / 255 + 16 {
                        break;
                    }
                    packed.clear();
                    if input.take(length as u64).read_to_end(&mut packed)? != length {
                        return Err(Fault::Truncated.into());
                    }
                    out.write_all(window.expand(&packed)?)?;
                }
                continue;
            }
            _ if skippable(magic) => skip(input)?,
            _ => return Err(Fault::Foreign.into()),
        }
        (magic, count) = mark(input)?;
    }
    Ok(())
}

/// Expand the frame whose magic number was just read, and leave what follows it.
pub fn decode(input: &mut dyn BufRead, out: &mut dyn Write) -> io::Result<()> {
    let mut header = read::<2>(input)?.to_vec();
    let (flags, descriptor) = (header[0], header[1]);
    if flags & 0xc0 != VERSION {
        return Err(Fault::Version.into());
    }
    if flags & 2 != 0 || descriptor & 0x8f != 0 {
        return Err(Fault::Reserved.into());
    }
    let most = match descriptor >> 4 {
        n @ 4..=7 => 1 << (8 + 2 * n),
        _ => return Err(Fault::BlockSize.into()),
    };
    let mut size = None;
    if flags & SIZE != 0 {
        let bytes = read(input)?;
        header.extend(bytes);
        size = Some(u64::from_le_bytes(bytes));
    }
    if flags & DICTIONARY != 0 {
        // The number helps a reader that has dictionaries. A match that needs one
        // reaches back too far, which is an error.
        header.extend(read::<4>(input)?);
    }
    let [sum] = read(input)?;
    if sum != (checksum::of(&header) >> 8) as u8 {
        return Err(Fault::HeaderSum.into());
    }
    let mut hash = Hash::new();
    let mut packed = Vec::new();
    let mut window = block::Window::new(most, flags & INDEPENDENT == 0);
    let mut total = 0u64;
    loop {
        let word = u32::from_le_bytes(read(input)?);
        if word == 0 {
            break;
        }
        let length = (word & !PLAIN) as usize;
        if length > most {
            return Err(Fault::BlockSize.into());
        }
        // A size without its data takes no memory.
        packed.clear();
        if input.take(length as u64).read_to_end(&mut packed)? != length {
            return Err(Fault::Truncated.into());
        }
        if flags & BLOCK_SUMS != 0 && u32::from_le_bytes(read(input)?) != checksum::of(&packed) {
            return Err(Fault::BlockSum.into());
        }
        let plain = if word & PLAIN != 0 {
            window.copy(&packed)
        } else {
            window.expand(&packed)?
        };
        total += plain.len() as u64;
        if flags & SUM != 0 {
            hash.add(plain);
        }
        out.write_all(plain)?;
    }
    if size.is_some_and(|size| size != total) {
        return Err(Fault::Size.into());
    }
    if flags & SUM != 0 && u32::from_le_bytes(read(input)?) != hash.finish() {
        return Err(Fault::Sum.into());
    }
    Ok(())
}

/// How `encode` works.
#[derive(Clone, Copy, Debug)]
pub struct Settings {
    /// From 1 to 12, or below 0 for more speed and less effect.
    pub level: i32,
    /// The size of the input, if that is known. The frame then holds it.
    pub size: Option<u64>,
    /// Whether to add a checksum of the content.
    pub checksum: bool,
}

/// Write the input as one frame of 64 KiB blocks, which can refer to those before them.
pub fn encode(input: &mut dyn Read, out: &mut dyn Write, settings: &Settings) -> io::Result<()> {
    // Zero in the header would say that the size is unknown.
    let size = settings.size.filter(|&n| n != 0);
    let mut flags = VERSION;
    if size.is_some() {
        flags |= SIZE;
    }
    if settings.checksum {
        flags |= SUM;
    }
    let mut header = vec![flags, 4 << 4];
    header.extend(size.iter().flat_map(|n| n.to_le_bytes()));
    out.write_all(&MAGIC)?;
    out.write_all(&header)?;
    out.write_all(&[(checksum::of(&header) >> 8) as u8])?;

    let mut finder = Finder::new(settings.level);
    let mut hash = Hash::new();
    // The window, and room for blocks before it has to move.
    let mut data = vec![0; if settings.size.is_some_and(|n| n <= BLOCK as u64) { BLOCK } else { 8 * BLOCK }];
    let mut packed = Vec::new();
    // The place of the first byte of `data` in the input. It wraps at 4 GiB, after which
    // the finders take only what they compare.
    let (mut base, mut end, mut total) = (0u32, 0, 0u64);
    loop {
        if end + BLOCK > data.len() {
            if settings.size.is_some_and(|n| n <= BLOCK as u64) && data.len() < 8 * BLOCK {
                data.resize(8 * BLOCK, 0);
            } else {
                let gone = end - BLOCK;
                data.copy_within(gone..end, 0);
                end = BLOCK;
                base = base.wrapping_add(gone as u32);
            }
        }
        let start = end;
        while end < start + BLOCK {
            match input.read(&mut data[end..start + BLOCK]) {
                Ok(0) => break,
                Ok(n) => end += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        if start == end {
            break;
        }
        let plain = &data[start..end];
        total += plain.len() as u64;
        if settings.checksum {
            hash.add(plain);
        }
        packed.clear();
        packed.extend([0; 4]);
        finder.pack(&data[..end], start, base, &mut packed);
        let length = packed.len() - 4;
        if length < plain.len() {
            packed[..4].copy_from_slice(&(length as u32).to_le_bytes());
            out.write_all(&packed)?;
        } else {
            out.write_all(&(plain.len() as u32 | PLAIN).to_le_bytes())?;
            out.write_all(plain)?;
        }
    }
    out.write_all(&[0; 4])?;
    if settings.checksum {
        out.write_all(&hash.finish().to_le_bytes())?;
    }
    if size.is_some_and(|n| n != total) {
        return Err(Fault::Size.into());
    }
    Ok(())
}

/// The ways to look for repeats.
/// Packs blocks that know nothing of one another, without a frame around them.
pub struct Blocks {
    finder: fast::Finder<13>,
    base: u32,
}
impl Default for Blocks {
    fn default() -> Self {
        Self { finder: fast::Finder::new(1), base: 0 }
    }
}
impl Blocks {
    /// Put DATA, which has less than 2^31 bytes, behind OUT as one block.
    pub fn pack(&mut self, data: &[u8], out: &mut Vec<u8>) {
        self.finder.pack(data, 0, self.base, out);
        self.base = self.base.wrapping_add(data.len() as u32);
    }
}

enum Finder {
    Fast(fast::Finder<13>),
    Second(fast::Finder<16>),
    Chain(Box<chain::Finder>),
}
impl Finder {
    fn new(level: i32) -> Self {
        match level {
            ..=1 => Self::Fast(fast::Finder::new(level)),
            2 => Self::Second(fast::Finder::new(level)),
            _ => Self::Chain(Box::new(chain::Finder::new(level))),
        }
    }
    /// Append the compressed form of `data[start..]`, which can refer to what is before.
    fn pack(&mut self, data: &[u8], start: usize, base: u32, out: &mut Vec<u8>) {
        match self {
            Self::Fast(finder) => finder.pack(data, start, base, out),
            Self::Second(finder) => finder.pack(data, start, base, out),
            Self::Chain(finder) => finder.pack(data, start, base, out),
        }
    }
}
