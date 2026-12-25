//! An archive has thousands of small headers and members next to one another. This reads a
//! part of the file at once, and answers from memory what lies in it.
use std::io::{Read, Result, Seek, SeekFrom};

/// The size of a part. A larger read goes past it.
const PART: usize = 16 << 10;

pub(super) struct Ahead<R> {
    inner: R,
    /// Where the next read starts.
    at: u64,
    /// Where `part` is in the file.
    from: u64,
    part: Vec<u8>,
}

impl<R: Read + Seek> Ahead<R> {
    pub fn new(inner: R) -> Self {
        Self {
            inner,
            at: 0,
            from: 0,
            part: Vec::new(),
        }
    }
    /// What the part has from the next byte on.
    fn known(&self) -> &[u8] {
        let skip = self.at.checked_sub(self.from).and_then(|n| usize::try_from(n).ok());
        skip.and_then(|n| self.part.get(n..)).unwrap_or_default()
    }
    fn fill(&mut self) -> Result<()> {
        // The headers are read from the last to the first. A part that is behind them
        // would have only one of them.
        let back = self.at < self.from;
        let from = if back {
            (self.at + PART as u64 / 8).saturating_sub(PART as u64)
        } else {
            self.at
        };
        self.part.clear();
        self.inner.seek(SeekFrom::Start(from))?;
        self.from = from;
        self.inner.by_ref().take(PART as u64).read_to_end(&mut self.part)?;
        Ok(())
    }
}

impl<R: Read + Seek> Read for Ahead<R> {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize> {
        if self.known().is_empty() {
            if buf.len() >= PART {
                self.inner.seek(SeekFrom::Start(self.at))?;
                let n = self.inner.read(buf)?;
                self.at += n as u64;
                return Ok(n);
            }
            self.fill()?;
        }
        let known = self.known();
        let n = known.len().min(buf.len());
        buf[..n].copy_from_slice(&known[..n]);
        self.at += n as u64;
        Ok(n)
    }
}

impl<R: Read + Seek> Seek for Ahead<R> {
    fn seek(&mut self, to: SeekFrom) -> Result<u64> {
        self.at = match to {
            SeekFrom::Start(at) => at,
            SeekFrom::End(_) => self.inner.seek(to)?,
            SeekFrom::Current(n) => {
                let at = self.at.checked_add_signed(n);
                at.ok_or(std::io::ErrorKind::InvalidInput)?
            }
        };
        Ok(self.at)
    }
}

#[test]
fn a_part_answers_like_the_file() {
    use std::io::Cursor;
    fn read(r: &mut (impl Read + Seek), at: u64, len: u64) -> (Vec<u8>, u64) {
        let mut out = Vec::new();
        r.seek(SeekFrom::Start(at)).unwrap();
        r.take(len).read_to_end(&mut out).unwrap();
        (out, r.stream_position().unwrap())
    }
    let data: Vec<u8> = (0..100_000u32).map(|n| (n / 7) as u8).collect();
    let mut file = Cursor::new(&data);
    let mut ahead = Ahead::new(Cursor::new(&data));
    let ends = [99_990, 100_000, 100_001, 0, 16 << 10];
    let back = (0..40).rev().map(|n| n * 2_500);
    for at in back.chain(ends).chain([5, 5, 40_000, 39_999]) {
        for len in [4, 30, 3_000, 40_000] {
            assert!(read(&mut file, at, len) == read(&mut ahead, at, len), "{len} at {at}");
        }
    }
}
