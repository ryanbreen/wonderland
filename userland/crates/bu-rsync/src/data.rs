//! What a sender says about the content of a file: bytes, and blocks that the receiver has.
use crate::plan::{Agreed, Squeeze};
use crate::wire::{number, Fault, Reader, Result, Source, Writer};

/// How the receiver's old file was cut into blocks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Head {
    pub count: usize,
    pub block: usize,
    /// The bytes of the strong sum of a block.
    pub strong: usize,
    /// The length of the last block, or 0 if it is as long as the others.
    pub rest: usize,
}
impl Head {
    /// The longest block. An old protocol lets it grow with the file.
    pub fn longest(protocol: i32) -> usize {
        if protocol >= 30 { 1 << 17 } else { 1 << 29 }
    }
    pub fn read(r: &mut impl Source, a: &Agreed) -> Result<Self> {
        let head = Self { count: r.count()?, block: r.count()?, strong: r.count()?, rest: r.count()? };
        let is_odd = head.strong > a.sum.size() || head.block > Self::longest(a.protocol) || head.rest > head.block;
        if is_odd || head.count > 0 && (head.block == 0 || head.strong == 0) {
            return r.fault(format!("the blocks {head:?}"));
        }
        Ok(head)
    }
    pub fn write(&self, w: &mut Writer) {
        for n in [self.count, self.block, self.strong, self.rest] {
            w.int(number(n));
        }
    }
    /// The length of the old file.
    pub fn size(&self) -> u64 {
        if self.count == 0 { 0 } else { self.block as u64 * (self.count as u64 - 1) + self.length(self.count - 1) as u64 }
    }
    /// The length of block N.
    pub fn length(&self, n: usize) -> usize {
        if n + 1 == self.count && self.rest != 0 { self.rest } else { self.block }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Piece {
    /// Bytes, packed if a compression is on.
    Bytes(Vec<u8>),
    /// So many blocks from this one on.
    Blocks(usize, usize),
}

/// The pieces of one file, up to their end.
pub fn read(r: &mut Reader<'_>, a: &Agreed, head: &Head) -> Result<Vec<Piece>> {
    let mut pieces = Vec::new();
    let mut last = 0_usize;
    let blocks = |r: &Reader<'_>, first: usize, more: usize| -> Result<Piece> {
        match first.checked_add(more) {
            Some(end) if end < head.count => Ok(Piece::Blocks(first, more + 1)),
            _ => r.fault(format!("block {first} and {more} more, of {}", head.count)),
        }
    };
    loop {
        if a.squeeze == Squeeze::None {
            match r.int()? {
                0 => return Ok(pieces),
                n => match usize::try_from(n) {
                    Ok(n) => pieces.push(Piece::Bytes(r.take(n)?.to_vec())),
                    Err(_) => pieces.push(blocks(r, usize::try_from(!n).unwrap_or(usize::MAX), 0)?),
                },
            }
            continue;
        }
        let first = r.byte()?;
        let low = usize::from(first & 0x3f);
        match first {
            0 => return Ok(pieces),
            0x40..=0x7f => {
                let n = low << 8 | usize::from(r.byte()?);
                pieces.push(Piece::Bytes(r.take(n)?.to_vec()));
            }
            0x80.. | 0x20 | 0x21 => {
                let from = if first < 0x80 { r.count()? } else { last + low };
                let more = if first >= 0xc0 || first == 0x21 { usize::from(r.short()?) } else { 0 };
                pieces.push(blocks(r, from, more)?);
                last = from + more;
            }
            _ => return r.fault(format!("a piece that begins with {first:02x}")),
        }
    }
}

/// Unpack the bytes of one file that zlib, zlibx, or lz4 packed. Blocks of the old file are put in the
/// window of zlib, which has them there: OLD gives their bytes, or zeros where they are not known.
pub fn unpack(a: &Agreed, head: &Head, pieces: &[Piece], mut old: impl FnMut(usize) -> Vec<u8>) -> Result<Vec<Piece>> {
    let fault = |what: String| Fault { at: 0, what };
    let mut out = Vec::new();
    let mut work = bu_flate::Work::limited(u64::MAX);
    let mut zlib = bu_flate::Unpacker::new();
    let mut inflate = |part: &[u8]| zlib.unpack(part, &mut work).map_err(|e| fault(format!("zlib: {e}")));
    let zlibs = matches!(a.squeeze, Squeeze::Zlib | Squeeze::Zlibx);
    if zlibs {
        // The stream has no head of its own.
        inflate(&[0x78, 0x01])?;
    }
    let mut lz4 = bu_lz4::block::Window::new(1 << 18, false);
    for (i, piece) in pieces.iter().enumerate() {
        match (piece, a.squeeze) {
            (Piece::Bytes(bytes), Squeeze::Zlib | Squeeze::Zlibx) => {
                let mut plain = inflate(bytes)?;
                if !matches!(pieces.get(i + 1), Some(Piece::Bytes(_))) {
                    // The end of a flushed part, an empty block, is left off.
                    plain.extend(inflate(&[0, 0, 0xff, 0xff])?);
                }
                out.push(Piece::Bytes(plain));
            }
            (Piece::Bytes(bytes), Squeeze::Lz4) => {
                let plain = lz4.expand(bytes).map_err(|e| fault(format!("lz4: {e:?}")))?;
                out.push(Piece::Bytes(plain.to_vec()));
            }
            (Piece::Blocks(first, count), Squeeze::Zlib) => {
                for n in *first..first + count {
                    let block = old(n);
                    debug_assert_eq!(block.len(), head.length(n));
                    for part in block.chunks(0xffff) {
                        let size = u16::try_from(part.len()).unwrap_or(u16::MAX);
                        inflate(&[&[0][..], &size.to_le_bytes(), &(!size).to_le_bytes(), part].concat())?;
                    }
                }
                out.push(piece.clone());
            }
            _ => out.push(piece.clone()),
        }
    }
    Ok(out)
}
