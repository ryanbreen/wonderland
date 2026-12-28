//! Expand the formats that zstd -d reads: zstd, gzip, xz, lzma, and lz4. A file can join
//! frames of all of them, in any order.
use crate::convert::Done;
use bu_zstd::{Fault, Limits, Output, Plain};
use std::io::{self, BufRead, BufWriter, Read, Write};

/// The input. A reader of one format hands back what it read past its last frame.
struct Source<'a> {
    input: &'a mut dyn Read,
    data: Vec<u8>,
    /// Where the bytes start that are not used yet.
    at: usize,
    /// How much to read at a time. It is little at first, and after each change of the
    /// format, so that what comes back is never much more than the frame before it.
    size: usize,
    /// Whether the input is over. It is not asked again.
    ended: bool,
}
const LEAST: usize = 4 << 10;
const MOST: usize = 128 << 10;

impl Source<'_> {
    fn some(&mut self, to: &mut [u8]) -> io::Result<usize> {
        if self.ended {
            return Ok(0);
        }
        let most = to.len().min(self.size);
        self.size = (2 * self.size).min(MOST);
        loop {
            match self.input.read(&mut to[..most]) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                done => {
                    self.ended = done.as_ref().is_ok_and(|&n| n == 0) && most != 0;
                    return done;
                }
            }
        }
    }
    /// The next bytes: `n`, or more, or all that are left.
    fn peek(&mut self, n: usize) -> io::Result<&[u8]> {
        while self.data.len() - self.at < n {
            self.data.drain(..self.at);
            self.at = 0;
            let (old, mut more) = (self.data.len(), [0; LEAST]);
            let got = self.some(&mut more)?;
            self.data.extend_from_slice(&more[..got]);
            if self.data.len() == old {
                break;
            }
        }
        Ok(&self.data[self.at..])
    }
    fn back(&mut self, mut bytes: Vec<u8>) {
        bytes.extend_from_slice(&self.data[self.at..]);
        (self.data, self.at, self.size) = (bytes, 0, LEAST);
    }
}
impl Read for Source<'_> {
    fn read(&mut self, to: &mut [u8]) -> io::Result<usize> {
        let have = &self.data[self.at..];
        if have.is_empty() {
            return self.some(to);
        }
        let n = have.len().min(to.len());
        to[..n].copy_from_slice(&have[..n]);
        self.at += n;
        Ok(n)
    }
}
impl BufRead for Source<'_> {
    fn fill_buf(&mut self) -> io::Result<&[u8]> {
        if self.at == self.data.len() {
            let mut data = std::mem::take(&mut self.data);
            data.resize(self.size, 0);
            let got = self.some(&mut data);
            data.truncate(*got.as_ref().unwrap_or(&0));
            (self.data, self.at) = (data, 0);
            got?;
        }
        Ok(&self.data[self.at..])
    }
    fn consume(&mut self, n: usize) {
        self.at += n;
    }
}

/// Write in larger pieces. What precedes a fault is written.
fn buffered<T>(
    out: &mut dyn Output,
    expand: impl FnOnce(&mut BufWriter<&mut dyn Output>) -> io::Result<T>,
) -> io::Result<T> {
    let mut out = BufWriter::new(out);
    let result = expand(&mut out);
    let flushed = out.flush();
    // A second attempt to flush on drop could write to a closed pipe again.
    let _ = out.into_parts();
    let value = result?;
    flushed.map(|()| value)
}

/// Expand every frame, whatever its format. With `copies`, data that are in none of
/// the formats are copied, also behind a frame. The result names the last of them.
pub fn expand(
    input: &mut dyn Read,
    out: &mut dyn Output,
    limits: &Limits,
    copies: bool,
) -> io::Result<Done> {
    let mut source = Source {
        input,
        data: Vec::new(),
        at: 0,
        size: LEAST,
        ended: false,
    };
    let mut done = None;
    loop {
        let head = source.peek(6)?;
        if head.is_empty() {
            return match done {
                Some(done) => Ok(done),
                None if copies => Ok(Done::Copy),
                None => Err(io::Error::new(io::ErrorKind::InvalidData, Fault::Empty)),
            };
        }
        match *head {
            // This writes whole blocks.
            [0x28, 0xb5, 0x2f, 0xfd, ..] => {
                let rest = bu_zstd::frames(&mut source, out, limits)?;
                source.back(rest);
                done = Some(Done::Zstd);
                continue;
            }
            [0x1f, 0x8b, _, _, ..] => {
                let mut work = bu_flate::Work::default();
                buffered(out, |mut out| {
                    bu_flate::decode_member(&mut source, &mut out, &mut work)
                })?;
            }
            [0xfd, b'7', b'z', b'X', b'Z', 0, ..] | [0x5d, 0, 0, _, ..] => {
                let options = bu_xz::Options::default();
                let meter = &mut bu_xz::Meter::default();
                let rest = buffered(out, |out| {
                    bu_xz::decode_first(&mut source, out, options, meter)
                })?;
                source.back(rest);
            }
            // A skippable frame belongs to both formats, so it does not tell which one
            // comes next.
            [0x04, 0x22, 0x4d, 0x18, ..] | [0x50..=0x5f, 0x2a, 0x4d, 0x18, ..] => {
                let next = buffered(out, |out| bu_lz4::frames(&mut source, out))?;
                source.back(next);
            }
            _ if copies => {
                io::copy(&mut source, out)?;
                return Ok(done.unwrap_or(Done::Copy));
            }
            _ => {
                let fault = match head.len() {
                    ..4 => Fault::Short,
                    _ => Fault::Unsupported,
                };
                return Err(io::Error::new(io::ErrorKind::InvalidData, fault));
            }
        }
        done = Some(Done::Other);
    }
}

/// `zstd -dcf` for the commands that search and compare.
pub fn cat(mut input: impl Read, out: impl Write) -> io::Result<()> {
    expand(&mut input, &mut Plain(out), &Limits::default(), true).map(drop)
}
/// Whether `cat` copies data that begin with these six bytes, or with all there are,
/// unchanged.
pub fn is_plain(head: &[u8]) -> bool {
    !matches!(
        head,
        [0x28, 0xb5, 0x2f, 0xfd, ..]
            | [0x1f, 0x8b, _, _, ..]
            | [0xfd, b'7', b'z', b'X', b'Z', 0, ..]
            | [0x5d, 0, 0, _, ..]
            | [0x04, 0x22, 0x4d, 0x18, ..]
            | [0x50..=0x5f, 0x2a, 0x4d, 0x18, ..]
    )
}
