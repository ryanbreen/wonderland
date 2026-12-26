//! setfont(8). Breenix's console has requests, limits, and a typeface of its
//! own, so it has a command line of its own.
#![forbid(unsafe_code)]

#[cfg(target_os = "breenix")]
mod breenix;
mod common;
#[cfg(not(target_os = "breenix"))]
mod font;
#[cfg(any(target_os = "breenix", test))]
mod format;
#[cfg(not(target_os = "breenix"))]
mod linux;
#[cfg(test)]
mod tests;

#[cfg(target_os = "breenix")]
use breenix as system;
#[cfg(not(target_os = "breenix"))]
use linux as system;

pub fn main(argv: impl Iterator<Item = std::ffi::OsString>) -> std::process::ExitCode {
    system::main(argv)
}
