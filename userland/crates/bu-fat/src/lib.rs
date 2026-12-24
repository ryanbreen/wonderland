//! FAT volumes: Microsoft's FAT specification 1.03, sections 3 through 7, and
//! ECMA-107 for FAT12 and FAT16.
#![forbid(unsafe_code)]
mod admin;
pub mod make;
pub mod names;
pub mod stamp;
pub use admin::admin;
use std::{
    fs::File,
    io::{Error, Result, Seek, SeekFrom, Write},
};
fn put(b: &mut [u8], p: usize, v: usize) {
    b[p..p + 2].copy_from_slice(&(v as u16).to_le_bytes())
}
fn put32(b: &mut [u8], p: usize, v: usize) {
    b[p..p + 4].copy_from_slice(&(v as u32).to_le_bytes())
}
fn write(f: &mut File, pos: usize, b: &[u8]) -> Result<()> {
    f.seek(SeekFrom::Start(pos as u64))?;
    f.write_all(b)
}
