//! The data of a file as -z packs it.
use crate::say::Quit;
use bu_rsync::{
    plan::{Agreed, Squeeze},
    wire::{number, Writer},
};
use std::io::{self, Write};

/// The most packed bytes in one piece, and the most plain ones that LZ4 surely gets into it.
const PIECE: usize = 16_383;
const LZ4_PLAIN: usize = 16_302;
/// What ends a part of a DEFLATE stream that was flushed. It is not sent.
const FLUSHED: [u8; 4] = [0, 0, 0xff, 0xff];

fn broken(e: impl std::fmt::Display) -> Quit {
    Quit::saying(12, "token.c(677)", format!("rsync: the packed data is damaged: {e}"))
}

enum Kind {
    None,
    Zlib(bu_flate::Packer, u8, bool),
    Lz4(bu_lz4::Blocks),
    Zstd(Box<bu_zstd::Stream>),
}
/// Writes the pieces of files.
pub struct Packer {
    kind: Kind,
    ready: Vec<u8>,
    /// The next block that a short form counts from, and those that wait to be written as one piece.
    last: usize,
    run: Option<(usize, usize)>,
    /// The end of a part of DEFLATE is still to write, because the part goes on.
    held: bool,
}
impl Packer {
    pub fn new(a: &Agreed, level: Option<i32>) -> Self {
        let zlib = level.and_then(|n| u8::try_from(n).ok()).filter(|n| (1..=9).contains(n)).unwrap_or(6);
        let kind = match a.squeeze {
            Squeeze::None => Kind::None,
            Squeeze::Zlib | Squeeze::Zlibx => {
                Kind::Zlib(bu_flate::Packer::at_level(zlib), zlib, a.squeeze == Squeeze::Zlib)
            }
            Squeeze::Lz4 => Kind::Lz4(bu_lz4::Blocks::default()),
            Squeeze::Zstd => Kind::Zstd(Box::new(bu_zstd::Stream::new(level.filter(|n| *n != 0).unwrap_or(3).clamp(-7, 22)))),
        };
        Self { kind, ready: Vec::new(), last: 0, run: None, held: false }
    }
    pub fn is_plain(&self) -> bool {
        matches!(self.kind, Kind::None)
    }
    /// A new file begins.
    pub fn start(&mut self) -> io::Result<()> {
        if let Kind::Zlib(packer, level, _) = &mut self.kind {
            *packer = bu_flate::Packer::at_level(*level);
            // Something was packed already, so there is no head.
            packer.learn(&[])?;
        }
        (self.last, self.run, self.held) = (0, None, false);
        Ok(())
    }
    /// Bytes that the other side does not have.
    pub fn bytes(&mut self, w: &mut Writer, data: &[u8]) -> io::Result<()> {
        if data.is_empty() {
            return Ok(());
        }
        self.end_run(w);
        self.ready.clear();
        match &mut self.kind {
            Kind::None => {
                w.int(number(data.len()));
                w.bytes(data);
            }
            Kind::Zlib(packer, ..) => {
                if std::mem::replace(&mut self.held, true) {
                    self.ready.extend_from_slice(&FLUSHED);
                }
                let packed = packer.pack(data)?;
                self.ready.extend_from_slice(packed.strip_suffix(&FLUSHED).unwrap_or(&packed));
            }
            Kind::Zstd(stream) => stream.pack(data, &mut self.ready).map_err(io::Error::other)?,
            Kind::Lz4(blocks) => {
                for part in data.chunks(LZ4_PLAIN) {
                    self.ready.clear();
                    blocks.pack(part, &mut self.ready);
                    pieces(w, &self.ready);
                }
                self.ready.clear();
            }
        }
        pieces(w, &self.ready);
        Ok(())
    }
    /// Block N of the old file, whose bytes are DATA.
    pub fn block(&mut self, w: &mut Writer, n: usize, data: &[u8]) -> io::Result<()> {
        self.held = false;
        self.flush(w);
        if self.is_plain() {
            w.int(!number(n));
            return Ok(());
        }
        if let Kind::Zlib(packer, _, true) = &mut self.kind {
            packer.learn(data)?;
        }
        match &mut self.run {
            Some((first, more)) if *first + *more + 1 == n && *more < 0xffff => *more += 1,
            _ => {
                self.end_run(w);
                self.run = Some((n, 0));
            }
        }
        Ok(())
    }
    /// The other side needs all bytes that are ahead of a block, or of the end.
    fn flush(&mut self, w: &mut Writer) {
        if let Kind::Zstd(stream) = &mut self.kind {
            self.ready.clear();
            stream.flush(&mut self.ready);
            pieces(w, &self.ready);
        }
    }
    fn end_run(&mut self, w: &mut Writer) {
        let Some((first, more)) = self.run.take() else { return };
        match first.checked_sub(self.last) {
            Some(step @ 0..=63) => w.byte(if more > 0 { 0xc0 } else { 0x80 } | step.to_le_bytes()[0]),
            _ => {
                w.byte(if more > 0 { 0x21 } else { 0x20 });
                w.int(number(first));
            }
        }
        if more > 0 {
            w.short(u16::try_from(more).unwrap_or(u16::MAX));
        }
        self.last = first + more;
    }
    /// The end of the file.
    pub fn end(&mut self, w: &mut Writer) {
        self.flush(w);
        self.end_run(w);
        if self.is_plain() { w.int(0) } else { w.byte(0) }
    }
}
fn pieces(w: &mut Writer, packed: &[u8]) {
    for part in packed.chunks(PIECE) {
        let [low, high, ..] = part.len().to_le_bytes();
        w.byte(0x40 | high);
        w.byte(low);
        w.bytes(part);
    }
}

enum Un {
    None,
    Zlib(Box<bu_flate::Unpacker>, bool),
    Lz4(bu_lz4::block::Window),
    Zstd(Box<bu_zstd::Unpacker>),
}
/// Reads what `Packer` wrote.
pub struct Unpacker {
    kind: Un,
    work: bu_flate::Work,
    /// Packed bytes came, and no block or end behind them yet.
    open: bool,
}
impl Unpacker {
    /// MOST is the size of --max-alloc, or 0.
    pub fn new(a: &Agreed, most: u64) -> Self {
        // Each reader of this format has to take a window of 8 MiB. The original makes none of more than 128.
        let window = if most == 0 { 128 << 20 } else { most.clamp(8 << 20, 128 << 20) };
        let kind = match a.squeeze {
            Squeeze::None => Un::None,
            Squeeze::Zlib | Squeeze::Zlibx => Un::Zlib(Box::default(), a.squeeze == Squeeze::Zlib),
            Squeeze::Lz4 => Un::Lz4(bu_lz4::block::Window::new(1 << 18, false)),
            Squeeze::Zstd => Un::Zstd(Box::new(bu_zstd::Unpacker::limited(window))),
        };
        Self { kind, work: bu_flate::Work::limited(u64::MAX), open: false }
    }
    pub fn start(&mut self) -> Result<(), Quit> {
        if let Un::Zlib(zlib, _) = &mut self.kind {
            **zlib = bu_flate::Unpacker::new();
            // The stream has no head of its own.
            zlib.unpack(&[0x78, 0x01], &mut self.work).map_err(broken)?;
        }
        self.open = false;
        Ok(())
    }
    /// Write the plain bytes of one piece to OUT. A few packed bytes can stand for very many, and so they go there in
    /// blocks as they come, and are never all here.
    pub fn bytes(&mut self, packed: &[u8], out: &mut dyn Write) -> Result<(), Quit> {
        self.open = true;
        match &mut self.kind {
            Un::None => out.write_all(packed).map_err(broken),
            Un::Zlib(zlib, _) => zlib.unpack_to(packed, out, &mut self.work).map_err(broken),
            Un::Lz4(window) => {
                let plain = window.expand(packed).map_err(|e| broken(format!("{e:?}")))?;
                out.write_all(plain).map_err(broken)
            }
            Un::Zstd(zstd) => zstd.unpack(packed, out).map_err(broken),
        }
    }
    /// A block or the end follows. This writes the plain bytes that were still held back.
    pub fn pause(&mut self, out: &mut dyn Write) -> Result<(), Quit> {
        match &mut self.kind {
            Un::Zlib(zlib, _) if std::mem::take(&mut self.open) => zlib.unpack_to(&FLUSHED, out, &mut self.work).map_err(broken),
            _ => Ok(()),
        }
    }
    /// Bytes that came from the old file.
    pub fn learn(&mut self, data: &[u8]) -> Result<(), Quit> {
        if let Un::Zlib(zlib, true) = &mut self.kind {
            for part in data.chunks(0xffff) {
                let size = u16::try_from(part.len()).unwrap_or(u16::MAX);
                let head = [&[0][..], &size.to_le_bytes(), &(!size).to_le_bytes()].concat();
                zlib.unpack(&head, &mut self.work).map_err(broken)?;
                zlib.unpack(part, &mut self.work).map_err(broken)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::{Packer, Unpacker};
    use bu_rsync::{
        data::{self, Head, Piece},
        plan::{Agreed, Options, Squeeze, Sum},
        wire::{Reader, Writer},
    };

    /// Pieces come back as they were, and the crate's own reader takes them too.
    #[test]
    fn packed_pieces() {
        let old: Vec<u8> = (0..200_000_u32).map(|n| (n.wrapping_mul(n) >> 9) as u8 % 61).collect();
        let head = Head { count: 200, block: 1000, strong: 16, rest: 0 };
        for squeeze in [Squeeze::None, Squeeze::Zlib, Squeeze::Zlibx, Squeeze::Lz4, Squeeze::Zstd] {
            let a = Agreed {
                protocol: 32, can: 0, seed: 1, sum: Sum::Md5, list_sum: Sum::Md5, seed_last: false, squeeze,
                options: Options::default(),
            };
            let (mut packer, mut unpacker) = (Packer::new(&a, None), Unpacker::new(&a, 0));
            for _ in 0..2 {
                let (mut w, mut wanted) = (Writer(Vec::new()), Vec::new());
                packer.start().unwrap();
                for (new, blocks) in [(100, 0..3), (90_000, 70..71), (0, 5..199), (32_768, 199..200), (1, 0..0)] {
                    let new = &old[7..7 + new];
                    for part in new.chunks(32_768) {
                        packer.bytes(&mut w, part).unwrap();
                    }
                    wanted.extend_from_slice(new);
                    for n in blocks {
                        let block = &old[n * 1000..][..1000];
                        packer.block(&mut w, n, block).unwrap();
                        wanted.extend_from_slice(block);
                    }
                }
                packer.end(&mut w);
                let mut r = Reader::new(&w.0);
                let pieces = data::read(&mut r, &a, &head).unwrap();
                assert_eq!(r.left(), 0);
                let mut out = Vec::new();
                unpacker.start().unwrap();
                for piece in pieces {
                    match piece {
                        Piece::Bytes(bytes) => unpacker.bytes(&bytes, &mut out).unwrap(),
                        Piece::Blocks(first, count) => {
                            unpacker.pause(&mut out).unwrap();
                            let bytes = &old[first * 1000..][..count * 1000];
                            unpacker.learn(bytes).unwrap();
                            out.extend_from_slice(bytes);
                        }
                    }
                }
                unpacker.pause(&mut out).unwrap();
                assert!(out == wanted, "{squeeze:?}");
            }
        }
    }
}
