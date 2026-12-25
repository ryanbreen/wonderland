//! Public keys that a user knows already (RFC 7469 section 2.4 has the form
//! of the hash).
use bu_cipher::pem::{blocks, decode};

/// The hash of a key, as `Client::public_key` gives it.
pub fn hash(key: &[u8]) -> Vec<u8> {
    super::hash(256, key)
}
/// Whether a key, as `Client::public_key` gives it, is one of those that a pin
/// names: hashes, as in "sha256//BASE64;sha256//BASE64", or a file with the
/// key in PEM or DER.
pub fn matches(pin: &[u8], key: &[u8]) -> bool {
    use std::os::unix::ffi::OsStrExt;
    if key.is_empty() {
        return false;
    }
    if pin.starts_with(b"sha256//") {
        let own = hash(key);
        let mut hashes = pin.split(|b| *b == b';');
        return hashes.any(|one| {
            let text = one.trim_ascii().strip_prefix(b"sha256//");
            text.and_then(decode).is_some_and(|hash| hash == own)
        });
    }
    let Ok(text) = std::fs::read(std::ffi::OsStr::from_bytes(pin)) else {
        return false;
    };
    let mut found = blocks(&text).into_iter();
    text == key || found.any(|(label, raw)| label == b"PUBLIC KEY" && raw.as_deref() == Some(key))
}
