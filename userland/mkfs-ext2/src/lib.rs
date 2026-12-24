#![forbid(unsafe_code)]
use std::{ffi::OsString, process::ExitCode};

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    run_with_args(env!("CARGO_PKG_VERSION"), argv)
}
pub fn run_with_args(version: &str, argv: impl Iterator<Item = OsString>) -> ExitCode {
    mke2fs::run_type(Some("ext2"), version, argv)
}
