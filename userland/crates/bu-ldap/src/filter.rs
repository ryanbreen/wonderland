//! The parts of a filter (RFC 4511 section 4.5.1.7), whose words need no escapes, as each one is a
//! value of its own.
use crate::{value, BYTES, LIST};

/// Whether there is such an attribute.
pub fn present(name: &str) -> Vec<u8> {
    value(0x87, &[name.as_bytes()])
}
pub fn equal(name: &str, own: &[u8]) -> Vec<u8> {
    let name = value(BYTES, &[name.as_bytes()]);
    value(0xa3, &[&name, &value(BYTES, &[own])])
}
/// Whether a value has these bytes somewhere.
pub fn holds(name: &str, own: &[u8]) -> Vec<u8> {
    let name = value(BYTES, &[name.as_bytes()]);
    value(0xa4, &[&name, &value(LIST, &[&value(0x81, &[own])])])
}
pub fn all(own: &[&[u8]]) -> Vec<u8> {
    value(0xa0, own)
}
pub fn any(own: &[&[u8]]) -> Vec<u8> {
    value(0xa1, own)
}
pub fn not(own: &[u8]) -> Vec<u8> {
    value(0xa2, &[own])
}
