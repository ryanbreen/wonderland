//! Security keys: small devices that hold private keys, and sign only when a user touches them. The
//! commands are those of CTAP 2.1 (the FIDO Alliance's "Client to Authenticator Protocol"), in CBOR,
//! and in reports of USB HID. What a key says about itself has the form of WebAuthn, section 6.
//!
//! `device` finds the keys that are plugged in, `Channel` speaks to one, and `Token` gives it commands.
#![forbid(unsafe_code)]

pub mod cbor;
pub mod device;
#[cfg(any(test, feature = "fixture"))]
pub mod fixture;
pub mod hid;
mod pin;
#[cfg(test)]
mod tests;
mod token;

pub use hid::{Broken, Channel};
pub use pin::Ticket;
pub use token::{permission, status, Failure, Info, Kept, Made, Public, Signed, Token, Wish};

#[cfg(test)]
fn bytes(hex: &str) -> Vec<u8> {
    let digits = |at: usize| u8::from_str_radix(&hex[at..at + 2], 16).unwrap();
    (0..hex.len()).step_by(2).map(digits).collect()
}
