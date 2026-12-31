//! The keys of hosts as records of DNS (RFC 4255, RFC 6594, and RFC 7479).
use super::{key, kind, Kind};

/// The hashes that a record can have, by their numbers: SHA-1 and SHA-256.
pub const HASHES: [u8; 2] = [1, 2];

/// The number of a hash that a user names.
pub fn hash(name: &[u8]) -> Option<u8> {
    match &name.to_ascii_lowercase()[..] {
        b"sha1" => Some(1),
        b"sha256" => Some(2),
        _ => None,
    }
}
/// The number of the kind of a key, and its hash. A certificate counts as the key in it.
pub fn record(public: &[u8], hash: u8) -> Option<(u8, Vec<u8>)> {
    let public = key::bare(public);
    let number = match kind(&public)? {
        Kind::Rsa => 1,
        Kind::Ed25519 => 4,
        Kind::P256 | Kind::P384 | Kind::P521 => 3,
        Kind::SkEd25519 | Kind::SkP256 => return None,
    };
    let sum = bu_cipher::hash(if hash == 1 { 160 } else { 256 }, &public);
    Some((number, sum))
}
/// The record of a name, as a line of a zone.
pub fn line(name: &str, public: &[u8], hash: u8) -> Option<String> {
    let (kind, sum) = record(public, hash)?;
    Some(format!("{name} IN SSHFP {kind} {hash} {}\n", hex(&sum)))
}
pub fn hex(sum: &[u8]) -> String {
    sum.iter().map(|byte| format!("{byte:02x}")).collect()
}
