//! ext2, ext3, and ext4, by the kernel.org documentation of ext2 and ext4, and
//! by Card, Ts'o, and Tweedie, Design and Implementation of the Second Extended
//! Filesystem. All three are made and read, and their settings are changed.
//! The files of classic ext2 are changed as well.
#![forbid(unsafe_code)]
mod admin;
mod contents;
mod crc;
mod make;
pub use admin::{admin, feature, history, mount_options, now, spelled};
pub use admin::{check, visible, Damaged, Event, Halt, Mode, Problem, Report, Request, Undo};
use bu_uuid::Uuid;
pub use contents::{contents, unread};
pub use make::{erase, feature as features, Erased, Format, Ground, Medium, Plan, Source, Stats};
use std::{
    fs::File,
    io::{self, Error, Read, Result, Seek, SeekFrom, Write},
    sync::atomic::{AtomicUsize, Ordering::Relaxed},
};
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
    f.seek(SeekFrom::Start(pos as u64))?;
    MOVED[1].fetch_add(b.len(), Relaxed);
    f.write_all(b)
}
fn read(f: &mut File, pos: usize, n: usize) -> Result<Vec<u8>> {
    let mut b = vec![0; n];
    f.seek(SeekFrom::Start(pos as u64))?;
    f.read_exact(&mut b)?;
    MOVED[0].fetch_add(n, Relaxed);
    Ok(b)
}

fn bad() -> Error {
    Error::other("invalid or unsupported ext2 metadata")
}
fn bit(map: &[u8], i: usize) -> bool {
    map[i / 8] & (1 << (i % 8)) != 0
}
fn mark(map: &mut [u8], i: usize) {
    map[i / 8] |= 1 << (i % 8)
}
