//! OpenPGP as far as public keys go: packets and armor, keys and the files that hold them, and
//! what a signature proves (RFC 9580, RFC 4880, and RFC 6637).
#![forbid(unsafe_code)]

pub mod algorithm;
pub mod armor;
pub mod files;
pub mod key;
pub mod keyblock;
pub mod options;
pub mod packet;
mod parts;
pub mod ring;
pub mod say;
pub mod signature;
pub mod trust;
pub mod verify;
