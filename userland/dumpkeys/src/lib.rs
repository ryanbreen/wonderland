//! dumpkeys(1): write a console's keymap, function key strings, and compose
//! table as the text of keymaps(5). linux.rs has the tables of Linux's
//! consoles, breenix.rs the ones of Breenix's.
#![forbid(unsafe_code)]
use std::{ffi::OsString, process::ExitCode};

#[cfg(target_os = "breenix")]
#[path = "breenix.rs"]
mod console;
#[cfg(not(target_os = "breenix"))]
#[path = "linux.rs"]
mod console;

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    console::main(argv)
}
