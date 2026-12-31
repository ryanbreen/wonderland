//! ext2, ext3, and ext4, by the kernel.org documentation of ext2 and ext4, and
//! by Card, Ts'o, and Tweedie, Design and Implementation of the Second Extended
//! Filesystem. All three are made and read, and their settings are changed.
//! The files of classic ext2 are changed as well.
#![forbid(unsafe_code)]
mod admin;
mod contents;
mod crc;
mod hash;
mod make;
pub use admin::{admin, feature, history, location, mount_options, now, spelled, unwritten, Apart};
pub use admin::{check, visible, Busy, Damaged, Event, Halt, Mode, Problem, Report, Request, Undo};
use bu_uuid::Uuid;
pub use contents::{contents, unread};
pub use make::{erase, feature as features, Erased, Format, Ground, Medium, Plan, Source, Stats};
use std::{
    fs::File,
    io::{self, Error, Read, Result, Seek, Write},
    os::unix::fs::FileExt,
    sync::atomic::{AtomicUsize, Ordering::Relaxed},
};
/// Where the superblock of ext4 says that a change of the volume was cut short, and how.
const CUT: (usize, &[u8; 8]) = (0x2c0, b"WLswitch");
/// How many bytes were read and written so far.
static MOVED: [AtomicUsize; 2] = [const { AtomicUsize::new(0) }; 2];
/// How many bytes of volumes this program has read and written.
pub fn moved() -> [usize; 2] {
    MOVED.each_ref().map(|count| count.load(Relaxed))
}
fn word(b: &[u8], p: usize) -> usize {
    u16::from_le_bytes(b[p..p + 2].try_into().unwrap()) as usize
}
fn long(b: &[u8], p: usize) -> usize {
    u32::from_le_bytes(b[p..p + 4].try_into().unwrap()) as usize
}
fn put(b: &mut [u8], p: usize, v: usize) {
    b[p..p + 2].copy_from_slice(&(v as u16).to_le_bytes())
}
fn put32(b: &mut [u8], p: usize, v: usize) {
    b[p..p + 4].copy_from_slice(&(v as u32).to_le_bytes())
}
fn write(f: &mut File, pos: usize, b: &[u8]) -> Result<()> {
    MOVED[1].fetch_add(b.len(), Relaxed);
    #[cfg(test)]
    tape::note(|| tape::Event::Write(pos, b.to_vec()));
    f.write_all_at(b, pos as u64)
}
/// Wait until all that was written is on the disk.
fn settle(f: &File) -> Result<()> {
    #[cfg(test)]
    tape::note(|| tape::Event::Settle);
    if cfg!(test) {
        return Ok(());
    }
    f.sync_all()
}
fn set_length(f: &File, len: usize) -> Result<()> {
    #[cfg(test)]
    tape::note(|| tape::Event::Length(len));
    f.set_len(len as u64)
}
/// What a test has done to the disk, in its order, to do it again up to any point.
#[cfg(test)]
mod tape {
    use std::cell::RefCell;

    pub enum Event {
        Write(usize, Vec<u8>),
        /// All before it is on the disk.
        Settle,
        Length(usize),
    }
    thread_local!(static TAPE: RefCell<Option<Vec<Event>>> = const { RefCell::new(None) });

    pub fn note(event: impl FnOnce() -> Event) {
        TAPE.with_borrow_mut(|tape| {
            if let Some(tape) = tape {
                tape.push(event());
            }
        });
    }
    /// Everything that `act` writes.
    pub fn record<T>(act: impl FnOnce() -> T) -> (T, Vec<Event>) {
        TAPE.set(Some(Vec::new()));
        let done = act();
        (done, TAPE.take().unwrap())
    }
}
fn read(f: &mut File, pos: usize, n: usize) -> Result<Vec<u8>> {
    let mut b = vec![0; n];
    read_into(f, pos, &mut b)?;
    Ok(b)
}
fn read_into(f: &File, pos: usize, b: &mut [u8]) -> Result<()> {
    f.read_exact_at(b, pos as u64)?;
    MOVED[0].fetch_add(b.len(), Relaxed);
    Ok(())
}

/// Refuse a device that the kernel only reads, before anything is said to be done to it.
pub fn writable(file: File) -> Result<File> {
    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    {
        use std::os::{fd::AsFd, unix::fs::FileTypeExt};
        let device = file.metadata()?.file_type().is_block_device();
        if device && bu_sys::disk::Block::ReadOnly.apply(file.as_fd())? & 0xffff_ffff != 0 {
            return Err(Error::from_raw_os_error(EPERM));
        }
    }
    Ok(file)
}
#[cfg(any(target_os = "linux", target_os = "breenix"))]
const EPERM: i32 = 1;

fn bad() -> Error {
    Error::other("invalid or unsupported ext2 metadata")
}
fn bit(map: &[u8], i: usize) -> bool {
    map[i / 8] & (1 << (i % 8)) != 0
}
fn mark(map: &mut [u8], i: usize) {
    map[i / 8] |= 1 << (i % 8)
}
