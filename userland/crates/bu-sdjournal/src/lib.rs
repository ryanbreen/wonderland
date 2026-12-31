//! The files in which journald keeps the messages of a Linux system that systemd runs, by the
//! published "Journal File Format" and "Journal Export Formats", and how journalctl(1) shows them.
//! It reads files with fields that are packed with xz, lz4, or zstd, the compact form, and both
//! hash functions, and it follows a file that journald writes to.
#![forbid(unsafe_code)]
pub mod file;
mod hash;
pub mod journal;
pub mod places;
pub mod show;
mod units;
mod verify;

pub use file::{Entry, Field, File, Header, Id, Names};
pub use journal::{hex, id, Ask, Cursor, Found, From, Journal, Match, Which};
pub use places::{Namespace, Places};
pub use show::{Form, Look, FORMS};
pub use units::{unit, user_unit, UNIT_FIELDS, USER_UNIT_FIELDS};
pub use verify::verify;

#[cfg(test)]
mod tests;
