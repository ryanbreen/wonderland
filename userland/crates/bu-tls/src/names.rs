//! The names that people use for what a handshake can agree on, so that a
//! client can take a list of them. TLS 1.2 suites go by OpenSSL's names.
use super::hello::{P256, P384, X25519};
use super::Version;

pub const SUITES: [(&str, Version, u16); 9] = [
    ("TLS_AES_128_GCM_SHA256", Version::Tls13, 0x1301),
    ("TLS_AES_256_GCM_SHA384", Version::Tls13, 0x1302),
    ("TLS_CHACHA20_POLY1305_SHA256", Version::Tls13, 0x1303),
    ("ECDHE-ECDSA-AES128-GCM-SHA256", Version::Tls12, 0xc02b),
    ("ECDHE-ECDSA-AES256-GCM-SHA384", Version::Tls12, 0xc02c),
    ("ECDHE-RSA-AES128-GCM-SHA256", Version::Tls12, 0xc02f),
    ("ECDHE-RSA-AES256-GCM-SHA384", Version::Tls12, 0xc030),
    ("ECDHE-RSA-CHACHA20-POLY1305", Version::Tls12, 0xcca8),
    ("ECDHE-ECDSA-CHACHA20-POLY1305", Version::Tls12, 0xcca9),
];

pub const GROUPS: [(&str, u16); 6] = [
    ("X25519", X25519),
    ("P-256", P256),
    ("prime256v1", P256),
    ("secp256r1", P256),
    ("P-384", P384),
    ("secp384r1", P384),
];

/// The name of a group, as logs have it.
pub(super) fn group(code: u16) -> &'static str {
    match code {
        X25519 => "x25519",
        P256 => "secp256r1",
        P384 => "secp384r1",
        _ => "",
    }
}

/// Signature schemes, by the names of RFC 8446 section 4.2.3 and by those of
/// a key and a hash.
pub const SCHEMES: [(&str, u16); 13] = [
    ("ecdsa_secp256r1_sha256", 0x403),
    ("ECDSA+SHA256", 0x403),
    ("ecdsa_secp384r1_sha384", 0x503),
    ("ECDSA+SHA384", 0x503),
    ("rsa_pss_rsae_sha256", 0x804),
    ("rsa_pss_rsae_sha384", 0x805),
    ("rsa_pss_rsae_sha512", 0x806),
    ("rsa_pkcs1_sha256", 0x401),
    ("RSA+SHA256", 0x401),
    ("rsa_pkcs1_sha384", 0x501),
    ("RSA+SHA384", 0x501),
    ("rsa_pkcs1_sha512", 0x601),
    ("RSA+SHA512", 0x601),
];

/// Whether a word of a cipher list, such as AES128 or ECDSA+AESGCM, takes in
/// a TLS 1.2 suite.
fn covers(word: &str, name: &str) -> bool {
    word == name
        || word.split('+').all(|part| match part {
            "ALL" | "DEFAULT" | "HIGH" | "TLSv1.2" | "ECDHE" | "EECDH" | "kECDHE" => true,
            "ECDSA" | "aECDSA" => name.contains("-ECDSA-"),
            "RSA" | "aRSA" => name.contains("-RSA-"),
            "AES" | "AESGCM" => name.contains("-AES"),
            "AES128" | "AES256" | "CHACHA20" => name.contains(part),
            _ => false,
        })
}
/// The TLS 1.2 suites of a cipher list. Colons, commas, and spaces separate its
/// words, and one with a ! or a - in front takes suites away. None when no word
/// names a suite.
pub fn older_suites(list: &[u8]) -> Option<Vec<u16>> {
    let list = std::str::from_utf8(list).ok()?;
    let mut found = Vec::new();
    let mut known = false;
    for word in list.split([':', ',', ' ']).filter(|word| !word.is_empty()) {
        let (gone, word) = match word.strip_prefix(['!', '-']) {
            Some(word) => (true, word),
            None => (false, word),
        };
        for (name, version, id) in SUITES {
            if version != Version::Tls12 || !covers(word, name) {
                continue;
            }
            known = true;
            found.retain(|other| *other != id);
            if !gone {
                found.push(id);
            }
        }
    }
    known.then_some(found)
}
/// The TLS 1.3 suites of a list. None when it names none of them.
pub fn modern_suites(list: &[u8]) -> Option<Vec<u16>> {
    let list = std::str::from_utf8(list).ok()?;
    let id = |word: &str| {
        let mut own = SUITES.iter().filter(|(_, v, _)| *v == Version::Tls13);
        own.find(|(name, ..)| *name == word).map(|(_, _, id)| *id)
    };
    let found: Vec<u16> = list.split([':', ',', ' ']).filter_map(id).collect();
    (!found.is_empty()).then_some(found)
}
/// The codes of a list that colons separate. None when it has another word.
pub fn codes(table: &[(&str, u16)], list: &[u8]) -> Option<Vec<u16>> {
    let list = std::str::from_utf8(list).ok()?;
    let code = |word: &str| {
        let mut own = table.iter();
        own.find(|(name, _)| name.eq_ignore_ascii_case(word))
            .map(|(_, code)| *code)
    };
    list.split(':').map(code).collect()
}

#[test]
fn lists() {
    let all = older_suites(b"DEFAULT").unwrap();
    assert_eq!(all.len(), 6);
    assert_eq!(
        older_suites(b"ECDHE+AESGCM:!RSA"),
        Some(vec![0xc02b, 0xc02c])
    );
    assert_eq!(
        older_suites(b"nope,ECDHE-RSA-AES128-GCM-SHA256"),
        Some(vec![0xc02f])
    );
    assert_eq!(older_suites(b"ALL:!ECDHE"), Some(vec![]));
    assert_eq!(older_suites(b"nope"), None);
    assert_eq!(
        modern_suites(b"TLS_CHACHA20_POLY1305_SHA256:nope"),
        Some(vec![0x1303])
    );
    assert_eq!(modern_suites(b"ALL"), None);
    assert_eq!(codes(&GROUPS, b"p-384:X25519"), Some(vec![P384, X25519]));
    assert_eq!(codes(&GROUPS, b"X25519:nope"), None);
}

#[test]
fn every_suite_has_a_name() {
    use super::record::{MODERN, OLDER};
    let modern = MODERN.iter().map(|suite| (Version::Tls13, suite.id));
    let older = OLDER.iter().map(|(suite, _)| (Version::Tls12, suite.id));
    for (version, id) in modern.chain(older) {
        let named = SUITES.iter().filter(|(_, v, i)| (*v, *i) == (version, id));
        assert_eq!(named.count(), 1, "{id:x}");
    }
    for code in super::hello::SCHEMES.chunks_exact(2) {
        let code = u16::from_be_bytes([code[0], code[1]]);
        assert!(SCHEMES.iter().any(|(_, named)| *named == code), "{code:x}");
    }
}
