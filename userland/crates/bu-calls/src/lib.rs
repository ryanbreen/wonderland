//! The names of system calls, of errors, and of what calls take, with their numbers on Linux.
//!
//! Breenix takes Linux's numbers, so they hold there too.
mod tables;

pub use tables::*;

/// A system call, with its number on x86-64 and on ARM64, or -1 where the processor has none.
pub type Call = (&'static str, i16, i16);

/// Names with their values. For flags, the order is the one in which they are shown.
pub type Set = &'static [(&'static str, u64)];

/// The value on this processor. Those that Rust builds for apart from the two have ARM64's numbers.
const fn either(x86_64: u64, other: u64) -> u64 {
    if cfg!(target_arch = "x86_64") {
        x86_64
    } else {
        other
    }
}

/// The number of a call on this processor.
pub fn number(name: &str) -> Option<u32> {
    let call = CALLS[CALLS.binary_search_by(|call| call.0.cmp(name)).ok()?];
    either(call.1 as u64, call.2 as u64).try_into().ok()
}

/// The number of a call of the 32-bit programs that this processor can run.
pub fn old_number(name: &str) -> Option<u32> {
    let call = OLD_CALLS[OLD_CALLS.binary_search_by(|call| call.0.cmp(name)).ok()?];
    either(call.1 as u64, call.2 as u64).try_into().ok()
}

/// The name of a call of a 32-bit program.
pub fn old_name(number: u32) -> Option<&'static str> {
    let is_it = |call: &&(&str, i32, i32)| either(call.1 as u64, call.2 as u64) == u64::from(number);
    OLD_CALLS.iter().find(is_it).map(|call| call.0)
}

/// The first name of an error number.
pub fn error_name(number: u64) -> Option<&'static str> {
    ERRORS.iter().find(|error| u64::from(error.1) == number).map(|error| error.0)
}
