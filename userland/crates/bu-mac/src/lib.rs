//! Keyed hashes: HMAC (RFC 2104) over the digests of bu-hash, and how secrets
//! are shown and compared.
#![forbid(unsafe_code)]

/// The size of the block that a digest works on.
fn block(hash: &str) -> usize {
    match hash {
        "sha384" | "sha512" | "sha512-256" | "blake2b" => 128,
        _ => 64,
    }
}

/// The digest of some parts, one after the other. The name is one of bu-hash.
///
/// # Panics
///
/// For a name that bu-hash does not know. Names are fixed in the code.
pub fn digest(hash: &str, parts: &[&[u8]]) -> Vec<u8> {
    let mut state = bu_hash::new(hash, None).expect("fixed digest name");
    for part in parts {
        state.update(part);
    }
    state.finish()
}

/// The HMAC of some parts, one after the other.
///
/// # Panics
///
/// As [`digest`] does.
pub fn hmac(hash: &str, key: &[u8], parts: &[&[u8]]) -> Vec<u8> {
    let size = block(hash);
    let mut key = if key.len() > size {
        digest(hash, &[key])
    } else {
        key.to_vec()
    };
    key.resize(size, 0);
    let pad = |byte: u8| key.iter().map(|b| b ^ byte).collect::<Vec<_>>();
    let (inner, outer) = (pad(0x36), pad(0x5c));
    let mut all = vec![&inner[..]];
    all.extend(parts);
    digest(hash, &[&outer, &digest(hash, &all)])
}

/// Bytes as digits of base 16, in small letters.
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Whether two secrets are the same, in a time that depends only on their
/// lengths.
pub fn same(one: &[u8], two: &[u8]) -> bool {
    let differ = one.iter().zip(two).fold(0, |all, (a, b)| all | (a ^ b));
    one.len() == two.len() && std::hint::black_box(differ) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RFC 2202 sections 2 and 3, and RFC 4231 sections 4.3 and 4.7. No RFC has
    /// the last two, which are what Python's hmac makes.
    #[test]
    fn published_vectors() {
        let what = b"what do ya want for nothing?";
        let large = b"Test Using Larger Than Block-Size Key - Hash Key First";
        for (hash, key, text, want) in [
            (
                "md5",
                &b"Jefe"[..],
                &what[..],
                "750c783e6ab0b503eaa86e310a5db738",
            ),
            (
                "md5",
                &[0xaa; 80],
                large,
                "6b1ab7fe4bd7bf8f0b62e6ce61b9d0cd",
            ),
            (
                "sha1",
                b"Jefe",
                what,
                "effcdf6ae5eb2fa2d27416d5f184df9c259a7c79",
            ),
            (
                "sha256",
                b"Jefe",
                what,
                "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843",
            ),
            (
                "sha384",
                b"Jefe",
                what,
                "af45d2e376484031617f78d2b58a6b1b9c7ef464f5a01b47e42ec3736322445e\
                 8e2240ca5e69e2c78b3239ecfab21649",
            ),
            (
                "sha256",
                &[0xaa; 131],
                large,
                "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54",
            ),
            (
                "sha512-256",
                b"Jefe",
                what,
                "6df7b24630d5ccb2ee335407081a87188c221489768fa2020513b2d593359456",
            ),
            (
                "blake2b",
                b"Jefe",
                what,
                "6ff884f8ddc2a6586b3c98a4cd6ebdf14ec10204b6710073eb5865ade37a2643\
                 b8807c1335d107ecdb9ffeaeb6828c4625ba172c66379efcd222c2de11727ab4",
            ),
        ] {
            let (one, two) = text.split_at(9);
            assert_eq!(hex(&hmac(hash, key, &[one, two])), want, "{hash}");
        }
    }

    #[test]
    fn sameness() {
        assert!(same(b"abc", b"abc") && same(b"", b""));
        assert!(!same(b"abc", b"abd") && !same(b"abc", b"ab") && !same(b"", b"a"));
    }
}
