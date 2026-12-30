//! OpenPGP: packets and armor, keys and the files that hold them, what a signature proves, and
//! encrypted messages (RFC 9580, RFC 4880, and RFC 6637).
#![forbid(unsafe_code)]

pub mod algorithm;
pub mod armor;
pub mod beside;
pub mod cipher;
pub mod decrypt;
pub mod encrypt;
pub mod files;
pub mod key;
pub mod keyblock;
pub mod options;
pub mod packet;
mod parts;
mod pipe;
pub mod private;
pub mod ring;
pub mod say;
pub mod sealed;
pub mod sexp;
pub mod sign;
pub mod signature;
pub mod store;
pub mod trust;
pub mod verify;
