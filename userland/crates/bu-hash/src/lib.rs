//! Streaming file checksums. Each engine keeps fixed-size state between updates.
//! MD5 and SHA-1 are for compatibility with existing checksums.
#![forbid(unsafe_code)]
mod blake2b;
mod blake2s;
mod crc;
mod md5;
mod ripemd;
mod sha;
mod sha3;
mod sm3;
mod sum;
pub use md5::Md5;
pub use sha::{hidden, After, Repeated};
pub use sha3::Shake;
pub use sum::{Bsd, Sysv};

pub trait Digest: Send {
    /// Feed the next bytes. An empty slice has no effect.
    fn update(&mut self, data: &[u8]);
    /// Consume the state and return raw digest bytes (big-endian for CRCs).
    fn finish(self: Box<Self>) -> Vec<u8>;
    /// Another one with the same bytes so far, for whoever needs the digests of several endings.
    /// Only MD5, SHA-1, SHA-2, SM3, and RIPEMD-160 have one.
    fn twin(&self) -> Option<Box<dyn Digest>> {
        None
    }
}

/// Select by cksum algorithm name and optional output length in bits.
/// sha2 and sha3 require 224, 256, 384 or 512. blake2b accepts whole
/// bytes up to 512 bits (default). Fixed-size names take no length.
/// Returns None for an unsupported name or length combination.
pub fn new(name: &str, bits: Option<usize>) -> Option<Box<dyn Digest>> {
    Some(match (name, bits) {
        ("bsd", None) => Box::new(Bsd::default()),
        ("sysv", None) => Box::new(Sysv::default()),
        ("crc", None) => Box::new(crc::Crc::posix()),
        ("crc32b", None) => Box::new(crc::Crc::reflected()),
        ("md5", None) => Box::new(md5::Md5::new()),
        ("ripemd160", None) => Box::new(ripemd::Ripemd::new()),
        ("sha1", None) => Box::new(sha::Sha::new(160)),
        ("sha224", None) => Box::new(sha::Sha::new(224)),
        ("sha256", None) => Box::new(sha::Sha::new(256)),
        ("sha384", None) => Box::new(sha::Sha::new(384)),
        ("sha512", None) => Box::new(sha::Sha::new(512)),
        ("sha512-224", None) => Box::new(sha::Sha::truncated(224)),
        ("sha512-256", None) => Box::new(sha::Sha::truncated(256)),
        ("sm3", None) => Box::new(sm3::Sm3::new()),
        ("blake2s", None) => Box::new(blake2s::Blake::new()),
        ("sha2", Some(n @ (224 | 256 | 384 | 512))) => Box::new(sha::Sha::new(n)),
        ("sha3", Some(n @ (224 | 256 | 384 | 512))) => Box::new(sha3::Sha3::new(n / 8)),
        ("blake2b", None | Some(0)) => Box::new(blake2b::Blake::new(64)),
        ("blake2b", Some(n @ 8..=512)) if n % 8 == 0 => Box::new(blake2b::Blake::new(n / 8)),
        _ => return None,
    })
}
