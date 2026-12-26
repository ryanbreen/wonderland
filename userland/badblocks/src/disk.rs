//! Transfers that reach the medium. A comparison with what the page cache still holds
//! would pass on a disk that kept nothing.
use bu_sys::loopdev::OPEN_DIRECT;
use std::{
    cell::Cell,
    fs::File,
    io::{Error, ErrorKind, Result},
    os::{fd::AsFd, fd::AsRawFd, unix::fs::FileExt},
    time::Instant,
};

/// fadvise(2) with POSIX_FADV_DONTNEED drops the clean pages of a range.
const DROP: i32 = 4;

pub struct Disk {
    pub file: File,
    length: u64,
    direct: Cell<bool>,
    /// How long to wait after a read, as a percentage of the time it took.
    delay: u32,
}

impl Disk {
    pub fn new(file: File, length: u64, buffered: bool, delay: u32) -> Self {
        let direct = !buffered
            && OPEN_DIRECT != 0
            && bu_sys::change_status(file.as_fd(), OPEN_DIRECT, 0)
                .is_ok_and(|flags| flags | OPEN_DIRECT == flags);
        Self {
            file,
            length,
            direct: Cell::new(direct),
            delay,
        }
    }

    /// Make one transfer. A block smaller than a sector of the disk, or a file system
    /// without direct transfers, takes them through the page cache from then on.
    fn transfer(&self, act: impl Fn() -> Result<()>) -> Result<()> {
        match act() {
            Err(e) if self.direct.get() && e.kind() == ErrorKind::InvalidInput => {
                bu_sys::change_status(self.file.as_fd(), 0, OPEN_DIRECT)?;
                self.direct.set(false);
                act()
            }
            done => done,
        }
    }

    /// A transfer must end before the end of the disk: a write past it would make an
    /// image longer.
    fn check(&self, offset: u64, len: usize) -> Result<()> {
        match offset.checked_add(len as u64) {
            Some(end) if end <= self.length => Ok(()),
            _ => Err(Error::from(ErrorKind::UnexpectedEof)),
        }
    }

    pub fn read(&self, offset: u64, data: &mut [u8]) -> Result<()> {
        self.check(offset, data.len())?;
        let started = Instant::now();
        let data = Cell::new(data);
        self.transfer(|| {
            let part = data.take();
            let done = self.file.read_exact_at(part, offset);
            data.set(part);
            done
        })?;
        if self.delay != 0 {
            std::thread::sleep(started.elapsed().saturating_mul(self.delay) / 100);
        }
        Ok(())
    }

    pub fn write(&self, offset: u64, data: &[u8]) -> Result<()> {
        self.check(offset, data.len())?;
        self.transfer(|| self.file.write_all_at(data, offset))
    }

    /// Have what was written leave the page cache for the disk.
    pub fn write_back(&self) -> Result<()> {
        if self.direct.get() {
            return Ok(());
        }
        self.settle()
    }

    /// Have the disk keep what was written.
    pub fn settle(&self) -> Result<()> {
        self.file.sync_data()
    }

    /// Have the next reads of a range come from the disk.
    pub fn forget(&self, offset: u64, len: u64) {
        if !self.direct.get() {
            let part = |n: u64| i64::try_from(n).unwrap_or(i64::MAX);
            let len = part(len).min(i64::MAX - part(offset));
            // Only the cache is at stake, and a system without the call has no such cache.
            let _ = bu_sys::util::advise(self.file.as_raw_fd(), part(offset), len, DROP);
        }
    }
}
