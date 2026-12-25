//! lzip manual, File format: a member is the magic, version 1, a dictionary size,
//! an LZMA stream that ends with its marker, and then the CRC-32 of the data and
//! the sizes of the data and of the member. The LZMA properties are always 3, 0, 2.
use super::*;

struct Source<R> {
    inner: R,
    crc: u32,
    size: u64,
}
impl<R: Read> Read for Source<R> {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize> {
        let n = self.inner.read(buf)?;
        self.crc = bu_crc::crc32(self.crc, &buf[..n]);
        self.size += n as u64;
        Ok(n)
    }
}

/// Puts lzip's six bytes in place of the 13-byte header of a bare LZMA stream:
/// properties, a dictionary size, and the size of the data.
struct Member<W> {
    inner: W,
    header: Vec<u8>,
    size: u64,
}
const LEGACY: usize = 13;
impl<W: Write> Write for Member<W> {
    fn write(&mut self, buf: &[u8]) -> Result<usize> {
        let rest = LEGACY - self.header.len();
        if rest != 0 {
            let n = rest.min(buf.len());
            self.header.extend_from_slice(&buf[..n]);
            if self.header.len() == LEGACY {
                let dictionary = container_size(&self.header[1..5]);
                self.inner.write_all(b"LZIP\x01")?;
                self.inner.write_all(&[dictionary])?;
                self.size = 6;
            }
            return Ok(n);
        }
        let n = self.inner.write(buf)?;
        self.size += n as u64;
        Ok(n)
    }
    fn flush(&mut self) -> Result<()> {
        self.inner.flush()
    }
}

/// The smallest power of two that holds the dictionary, as its exponent.
fn container_size(bytes: &[u8]) -> u8 {
    let size = bytes.iter().rev().fold(0u32, |n, &b| n << 8 | u32::from(b));
    size.next_power_of_two().trailing_zeros() as u8
}

pub(super) fn encode(r: impl Read, w: impl Write) -> Result<()> {
    let mut source = Source {
        inner: r,
        crc: 0,
        size: 0,
    };
    let mut member = Member {
        inner: w,
        header: vec![],
        size: 0,
    };
    let options = bu_xz::Options {
        format: bu_xz::Format::Lzma,
        ..Default::default()
    };
    bu_xz::encode(&mut source, &mut member, options)?;
    let Member {
        inner: mut w, size, ..
    } = member;
    w.write_all(&source.crc.to_le_bytes())?;
    w.write_all(&source.size.to_le_bytes())?;
    w.write_all(&(size + 20).to_le_bytes())
}

/// The messages of lzip for a stream it cannot read. It ends with status 2.
pub(super) fn error(err: io::Error) -> io::Error {
    match err.kind() {
        ErrorKind::UnexpectedEof => bu_sys::eprintln!("lzip: (stdin): File ends unexpectedly"),
        ErrorKind::InvalidData if err.to_string() == "File format not recognized" => {
            bu_sys::eprintln!("lzip: (stdin): Bad magic number (file not in lzip format).")
        }
        ErrorKind::InvalidData => bu_sys::eprintln!("lzip: (stdin): {err}"),
        _ => return err,
    }
    child_error(2)
}
