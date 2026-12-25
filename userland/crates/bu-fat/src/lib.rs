//! FAT volumes: Microsoft's FAT specification 1.03, sections 3 through 7, and
//! ECMA-107 for FAT12 and FAT16.
#![forbid(unsafe_code)]
mod check;
mod label;
pub mod make;
pub mod names;
pub mod stamp;
mod volume;
pub use check::fsck;
pub use label::fatlabel;
fn put(b: &mut [u8], p: usize, v: usize) {
    b[p..p + 2].copy_from_slice(&(v as u16).to_le_bytes())
}
fn put32(b: &mut [u8], p: usize, v: usize) {
    b[p..p + 4].copy_from_slice(&(v as u32).to_le_bytes())
}
