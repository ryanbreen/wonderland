//! setkeycodes(8). Breenix's console has fixed positions and an encoding of its
//! own for e0, so it checks its numbers itself.
#![forbid(unsafe_code)]

#[cfg(target_os = "breenix")]
mod breenix;
#[cfg(not(target_os = "breenix"))]
mod linux;

#[cfg(target_os = "breenix")]
use breenix as system;
#[cfg(not(target_os = "breenix"))]
use linux as system;

pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> std::process::ExitCode {
    system::main(argv)
}
