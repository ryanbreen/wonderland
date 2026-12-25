use std::io::{self, Read, Seek, SeekFrom};

/// Part of a file or a device, read as if it were all of it.
pub struct Window<F> {
    file: F,
    start: u64,
    len: u64,
    at: u64,
}
impl<F> Window<F> {
    pub fn new(file: F, start: u64, len: u64) -> Self {
        let at = 0;
        Self { file, start, len, at }
    }
}
impl<F: Read + Seek> Read for Window<F> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let left = self.len.saturating_sub(self.at).min(buf.len() as u64) as usize;
        self.file.seek(SeekFrom::Start(self.start + self.at))?;
        let n = self.file.read(&mut buf[..left])?;
        self.at += n as u64;
        Ok(n)
    }
}
impl<F> Seek for Window<F> {
    fn seek(&mut self, to: SeekFrom) -> io::Result<u64> {
        let at = match to {
            SeekFrom::Start(n) => Some(n),
            SeekFrom::End(n) => self.len.checked_add_signed(n),
            SeekFrom::Current(n) => self.at.checked_add_signed(n),
        };
        self.at = at.ok_or(io::ErrorKind::InvalidInput)?;
        Ok(self.at)
    }
}
