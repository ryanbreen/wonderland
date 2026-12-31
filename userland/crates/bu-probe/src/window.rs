use std::{
    fs::File,
    io::{self, Cursor, Read, Seek, SeekFrom},
    os::unix::fs::{FileTypeExt, MetadataExt},
    path::Path,
};

/// What signatures are looked for in.
pub trait Source: Read + Seek {
    /// Whether this is a partition, and no disk or image. Some marks count only on a disk.
    fn is_partition(&self) -> bool {
        false
    }
}
impl Source for File {
    fn is_partition(&self) -> bool {
        self.metadata().is_ok_and(|meta| {
            let (major, minor) = bu_mount::device(meta.rdev());
            meta.file_type().is_block_device() && crate::entry::is_partition(Path::new("/"), major, minor)
        })
    }
}
impl Source for &File {
    fn is_partition(&self) -> bool {
        (**self).is_partition()
    }
}
impl<S: Source> Source for &mut S {
    fn is_partition(&self) -> bool {
        (**self).is_partition()
    }
}
impl<T: AsRef<[u8]>> Source for Cursor<T> {}
impl<F: Source> Source for Window<F> {
    fn is_partition(&self) -> bool {
        self.is_part || self.file.is_partition()
    }
}

/// Part of a file or a device, read as if it were all of it.
pub struct Window<F> {
    file: F,
    start: u64,
    len: u64,
    at: u64,
    is_part: bool,
}
impl<F> Window<F> {
    pub fn new(file: F, start: u64, len: u64) -> Self {
        Self { file, start, len, at: 0, is_part: false }
    }
    /// The same of a partition of a disk.
    pub fn partition(file: F, start: u64, len: u64) -> Self {
        Self { is_part: true, ..Self::new(file, start, len) }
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
