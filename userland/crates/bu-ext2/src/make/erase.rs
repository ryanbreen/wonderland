//! Clearing what a disk held, without writing where that is not needed.
use std::{
    fs::File,
    io::{Error, Result},
    os::unix::fs::FileExt,
};

#[cfg(target_os = "linux")]
const PUNCH_AND_KEEP_SIZE: u32 = 3;

/// Make a range read as zeros. Holes of a file stay holes.
pub(super) fn zero(f: &File, start: usize, len: usize) -> Result<()> {
    const ZERO_RANGE: u32 = 16;
    if len == 0 {
        return Ok(());
    }
    #[cfg(target_os = "linux")]
    if len >= 1 << 16 && bu_sys::fallocate(f, ZERO_RANGE, start as u64, len as u64).is_ok() {
        return Ok(());
    }
    #[cfg(not(target_os = "linux"))]
    let _ = ZERO_RANGE;
    let mut buffer = vec![0; len.min(1 << 20)];
    let zeros = vec![0; buffer.len()];
    let mut at = start;
    while at < start + len {
        let n = buffer.len().min(start + len - at);
        f.read_exact_at(&mut buffer[..n], at as u64)?;
        if buffer[..n] != zeros[..n] {
            f.write_all_at(&zeros[..n], at as u64)?;
        }
        at += n;
    }
    Ok(())
}

/// Have a range of a file or a device take no room. The answer says whether it
/// does, or whether what holds it does not know how.
pub(crate) fn discard(f: &File, start: usize, len: usize) -> bool {
    #[cfg(target_os = "linux")]
    {
        let (start, len) = (start as u64, len as u64);
        if f.metadata().is_ok_and(|about| about.is_file()) {
            return bu_sys::fallocate(f, PUNCH_AND_KEEP_SIZE, start, len).is_ok();
        }
        bu_sys::storage::clear(f, bu_sys::storage::Clear::Discard, start, len).is_ok()
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = (f, start, len);
        false
    }
}

/// What came of discarding.
pub enum Erased {
    /// It reads as zeros now.
    Zeros,
    /// It may still hold what it did.
    Unknown,
    Failed(Error),
}

/// Discard bytes of a file or a device, so that they take no room.
pub fn erase(f: &File, start: usize, len: usize) -> Result<Erased> {
    let about = f.metadata()?;
    let (start, len) = (start as u64, len as u64);
    if !about.is_file() {
        #[cfg(target_os = "linux")]
        if let Err(e) = bu_sys::storage::clear(f, bu_sys::storage::Clear::Discard, start, len) {
            return Ok(Erased::Failed(e));
        }
        return Ok(Erased::Unknown);
    }
    #[cfg(target_os = "linux")]
    {
        if bu_sys::fallocate(f, PUNCH_AND_KEEP_SIZE, start, len).is_ok() {
            return Ok(Erased::Zeros);
        }
    }
    if about.len() > start + len {
        // What follows the filesystem is someone else's.
        return Ok(Erased::Unknown);
    }
    if about.len() > start {
        f.set_len(start)?;
        f.set_len(about.len())?;
    }
    Ok(Erased::Zeros)
}
