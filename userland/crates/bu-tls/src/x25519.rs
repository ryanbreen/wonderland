//! X25519 (RFC 7748).

/// X25519 of a private key and the other side's public key.
pub fn x25519(scalar: &[u8; 32], point: &[u8; 32]) -> [u8; 32] {
    todo!("X25519 of {} and {} bytes", scalar.len(), point.len())
}

/// The public key of a private key.
pub fn x25519_basepoint(scalar: &[u8; 32]) -> [u8; 32] {
    todo!("X25519 of {} bytes and the base point", scalar.len())
}
