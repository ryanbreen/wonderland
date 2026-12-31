//! Assuan, the protocol of the programs that keep keys and ask for passphrases: a command is a line,
//! and so is each part of its answer (the manual of the package libassuan, "Assuan").
#![forbid(unsafe_code)]

pub mod client;
pub mod fault;
pub mod place;
pub mod talk;
pub mod wire;

pub use client::Client;
pub use fault::{Fault, Result};
pub use talk::Talk;
