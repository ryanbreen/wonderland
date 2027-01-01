//! Ciphers, keyed hashes, key exchanges, and signatures, and the files that keep
//! private keys. TLS and SSH are both built on them.
#![forbid(unsafe_code)]

use std::io;

// Safe, portable portions of Breenix's FIPS 197 and RFC 8439
// implementations, kept self-contained for the portable core.
pub mod aes;
pub mod argon2;
pub mod camellia;
pub mod cast5;
pub mod ccm;
pub mod chacha;
pub mod der;
pub mod des;
pub mod dh;
pub mod dsa;
pub mod ec;
mod ed25519;
mod ed448;
mod field448;
pub mod edwards;
pub mod elgamal;
pub mod field;
pub mod fresh;
pub mod gcm;
pub mod kem;
pub mod locked;
pub mod mldsa;
pub mod mlkem;
pub mod modes;
mod num;
pub mod ocb;
pub mod pem;
pub mod poly1305;
pub mod private;
pub mod pss;
pub mod quantum;
pub mod rc2;
pub mod rsa;
pub mod signature;
pub mod siv;
pub mod slhdsa;
pub mod sm2;
pub mod sntrup;
pub mod umac;
pub mod wrap;
pub mod x25519;
pub mod x448;

/// Whether two secrets are the same, in a time that depends on their length alone.
pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    // Lengths are public. Keep the accumulator opaque through every iteration.
    a.len() == b.len()
        && a.iter()
            .zip(b)
            .fold(0u8, |v, (x, y)| std::hint::black_box(v | (x ^ y)))
            == 0
}
/// Bytes that no one can guess.
pub fn random<const N: usize>() -> io::Result<[u8; N]> {
    let mut key = [0; N];
    if bu_sys::random_bytes(&mut key)? != N {
        return Err(io::Error::other("short random read"));
    }
    Ok(key)
}
/// The bits of an MD5 and a SHA-1 one after the other, which is the hash of TLS before 1.2.
pub const PAIR: usize = 128 + 160;
/// A hash of SHA-2, or an old one: MD5 with 128 bits, SHA-1 with 160, or both.
pub fn hash(bits: usize, bytes: &[u8]) -> Vec<u8> {
    if bits == PAIR {
        return [hash(128, bytes), hash(160, bytes)].concat();
    }
    let (name, length) = match bits {
        128 => ("md5", None),
        160 => ("sha1", None),
        _ => ("sha2", Some(bits)),
    };
    let mut d = bu_hash::new(name, length).unwrap();
    d.update(bytes);
    d.finish()
}

/// What goes ahead of the text in the inner and the outer hash of RFC 2104.
pub fn pads(bits: usize, key: &[u8]) -> (Vec<u8>, Vec<u8>) {
    let block = if bits > 256 { 128 } else { 64 };
    // The secret of a field can be longer.
    let short;
    let key = if key.len() > block {
        short = hash(bits, key);
        &short
    } else {
        key
    };
    let mut inner = vec![0x36; block];
    let mut outer = vec![0x5c; block];
    for (i, b) in key.iter().enumerate() {
        inner[i] ^= b;
        outer[i] ^= b;
    }
    (inner, outer)
}
pub fn hmac(bits: usize, key: &[u8], msg: &[u8]) -> Vec<u8> {
    let (mut front, mut outer) = pads(bits, key);
    let mut inner = joined(&[&front, msg]);
    outer.extend(hash(bits, &inner));
    let mac = hash(bits, &outer);
    // Each of these can have a part of a private key.
    [&mut front, &mut inner, &mut outer]
        .into_iter()
        .for_each(|own| bu_sys::wipe(own));
    mac
}
/// All parts in one buffer, which has its whole size at once, so that no copy stays behind.
fn joined(parts: &[&[u8]]) -> Vec<u8> {
    let mut all = Vec::with_capacity(parts.iter().map(|part| part.len()).sum());
    parts.iter().for_each(|part| all.extend(*part));
    all
}
/// Write over what the calls before this one left on the stack, such as the numbers of a private
/// key. Whoever made them calls this from the function that made the calls.
#[inline(never)]
pub fn clear_stack() {
    // More than the 32 powers of a number of 16384 bits take.
    let mut below = [0u64; 12288];
    bu_sys::wipe(&mut below);
}

/// The bytes that digits of base 16 stand for, in the vectors of the tests.
#[cfg(test)]
fn bytes(hex: &str) -> Vec<u8> {
    let digit = |i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap();
    (0..hex.len()).step_by(2).map(digit).collect()
}
