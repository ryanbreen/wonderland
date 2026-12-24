//! The names that people use for what a handshake can agree on, so that a
//! client can take a list of them. TLS 1.2 suites go by OpenSSL's names.
use super::{exchange, Version};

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

/// The groups of a key exchange. Some are known only by name, as they are not
/// safe enough or have no place in TLS 1.3.
pub const GROUPS: [(&str, u16); 34] = [
    ("X25519", 29),
    ("X448", 30),
    ("P-256", 23),
    ("prime256v1", 23),
    ("secp256r1", 23),
    ("P-384", 24),
    ("secp384r1", 24),
    ("P-521", 25),
    ("secp521r1", 25),
    ("ffdhe2048", 0x100),
    ("ffdhe3072", 0x101),
    ("ffdhe4096", 0x102),
    ("ffdhe6144", 0x103),
    ("ffdhe8192", 0x104),
    ("X25519MLKEM768", 0x11ec),
    ("SecP256r1MLKEM768", 0x11eb),
    ("SecP384r1MLKEM1024", 0x11ed),
    ("MLKEM512", 0x200),
    ("MLKEM768", 0x201),
    ("MLKEM1024", 0x202),
    ("brainpoolP256r1tls13", 31),
    ("brainpoolP384r1tls13", 32),
    ("brainpoolP512r1tls13", 33),
    ("brainpoolP256r1", 26),
    ("brainpoolP384r1", 27),
    ("brainpoolP512r1", 28),
    ("P-192", 19),
    ("prime192v1", 19),
    ("secp192r1", 19),
    ("P-224", 21),
    ("secp224r1", 21),
    ("secp256k1", 22),
    ("sect283r1", 10),
    ("sect571r1", 14),
];
/// Whether a handshake can use a group.
pub(super) fn usable(group: u16) -> bool {
    let known = GROUPS.iter().any(|(_, own)| *own == group);
    known && !matches!(group, 10 | 14 | 19 | 21 | 22 | 26..=28)
}

/// The name of a group, as logs have it.
pub(super) fn group(code: u16) -> &'static str {
    match code {
        29 => "x25519",
        30 => "x448",
        23 => "secp256r1",
        _ => {
            let own = GROUPS.iter().rev().find(|(_, own)| *own == code);
            own.map_or("", |(name, _)| name)
        }
    }
}
/// What a list of groups asks for: the groups, and those that the first message
/// has a key for. A colon or a slash ends each. A ? in front lets a name be
/// unknown, a * marks a group with a key, and a - takes one away. DEFAULT is the
/// list that there is without one. None when a name is unknown.
pub fn groups(list: &[u8]) -> Option<(Vec<u16>, Vec<u16>)> {
    let list = std::str::from_utf8(list).ok()?;
    let (mut groups, mut shares) = (Vec::new(), Vec::new());
    for word in list.split([':', '/']) {
        let name = word.trim_start_matches(['?', '*', '-']);
        let marks = &word[..word.len() - name.len()];
        if name == "DEFAULT" && marks.is_empty() {
            groups.extend(exchange::USUAL);
            shares.extend(&exchange::USUAL[..2]);
            continue;
        }
        let own = codes(&GROUPS, name.as_bytes());
        let Some(own) = own.and_then(|own| own.first().copied()) else {
            if marks.contains('?') {
                continue;
            }
            return None;
        };
        if marks.contains('-') {
            groups.retain(|other| *other != own);
            shares.retain(|other| *other != own);
        } else if !groups.contains(&own) {
            groups.push(own);
            if marks.contains('*') {
                shares.push(own);
            }
        }
    }
    // No groups at all would mean the usual ones.
    if groups.is_empty() {
        groups.push(0);
    }
    Some((groups, shares))
}

/// Signature schemes, by the names of RFC 8446 section 4.2.3 and by those of
/// a key and a hash. Those with SHA-1 are known only by name.
pub const SCHEMES: [(&str, u16); 40] = [
    ("ecdsa_secp256r1_sha256", 0x403),
    ("ECDSA+SHA256", 0x403),
    ("ecdsa_secp384r1_sha384", 0x503),
    ("ECDSA+SHA384", 0x503),
    ("ecdsa_secp521r1_sha512", 0x603),
    ("ECDSA+SHA512", 0x603),
    ("ecdsa_sha224", 0x303),
    ("ECDSA+SHA224", 0x303),
    ("ecdsa_sha1", 0x203),
    ("ECDSA+SHA1", 0x203),
    ("ed25519", 0x807),
    ("ed448", 0x808),
    ("ecdsa_brainpoolP256r1tls13_sha256", 0x81a),
    ("ecdsa_brainpoolP256r1_sha256", 0x81a),
    ("ecdsa_brainpoolP384r1tls13_sha384", 0x81b),
    ("ecdsa_brainpoolP384r1_sha384", 0x81b),
    ("ecdsa_brainpoolP512r1tls13_sha512", 0x81c),
    ("ecdsa_brainpoolP512r1_sha512", 0x81c),
    ("rsa_pss_pss_sha256", 0x809),
    ("rsa_pss_pss_sha384", 0x80a),
    ("rsa_pss_pss_sha512", 0x80b),
    ("rsa_pss_rsae_sha256", 0x804),
    ("RSA-PSS+SHA256", 0x804),
    ("PSS+SHA256", 0x804),
    ("rsa_pss_rsae_sha384", 0x805),
    ("RSA-PSS+SHA384", 0x805),
    ("PSS+SHA384", 0x805),
    ("rsa_pss_rsae_sha512", 0x806),
    ("RSA-PSS+SHA512", 0x806),
    ("PSS+SHA512", 0x806),
    ("rsa_pkcs1_sha224", 0x301),
    ("RSA+SHA224", 0x301),
    ("rsa_pkcs1_sha256", 0x401),
    ("RSA+SHA256", 0x401),
    ("rsa_pkcs1_sha384", 0x501),
    ("RSA+SHA384", 0x501),
    ("rsa_pkcs1_sha512", 0x601),
    ("RSA+SHA512", 0x601),
    ("rsa_pkcs1_sha1", 0x201),
    ("RSA+SHA1", 0x201),
];
/// The codes of a list of signature schemes that colons separate. One with a ?
/// in front may be unknown. None when another one is.
pub fn schemes(list: &[u8]) -> Option<Vec<u16>> {
    let mut found = Vec::new();
    for word in list.split(|b| *b == b':') {
        let (name, may) = match word.strip_prefix(b"?") {
            Some(name) => (name, true),
            None => (word, false),
        };
        match codes(&SCHEMES, name) {
            Some(own) => found.extend(own),
            None if may => {}
            None => return None,
        }
    }
    let mut seen = Vec::new();
    found.retain(|own| {
        let fresh = !seen.contains(own);
        seen.push(*own);
        fresh
    });
    Some(found)
}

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
fn codes(table: &[(&str, u16)], list: &[u8]) -> Option<Vec<u16>> {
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
    for (list, all, shares) in [
        (&b"p-384:X25519"[..], &[24, 29][..], &[][..]),
        (b"P-256:*x25519/?nope:P-256", &[23, 29], &[29]),
        (
            b"DEFAULT:-X25519",
            &[0x11ec, 23, 30, 24, 25, 0x100, 0x101],
            &[0x11ec],
        ),
        (b"secp256k1", &[22], &[]),
        (b"-X25519", &[0], &[]),
    ] {
        assert_eq!(groups(list), Some((all.to_vec(), shares.to_vec())));
    }
    assert_eq!(groups(b"X25519:nope"), None);
    let found = Some(vec![0x401, 0x807]);
    assert_eq!(schemes(b"RSA+SHA256:?nope:ED25519:RSA+SHA256"), found);
    assert_eq!(schemes(b"RSA+SHA256:nope"), None);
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
    for code in super::hello::SCHEMES {
        assert!(SCHEMES.iter().any(|(_, named)| *named == code), "{code:x}");
    }
}
