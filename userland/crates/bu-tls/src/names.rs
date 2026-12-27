//! The names that people use for what a handshake can agree on, so that a
//! client can take a list of them. TLS 1.2 suites go by OpenSSL's names, in the
//! order that a list has them.
use super::record::{By, Kind, Suite, MODERN, OLDER};
use super::{exchange, Version};

pub const SUITES: [(&str, Version, u16); 41] = [
    ("TLS_AES_128_GCM_SHA256", Version::Tls13, 0x1301),
    ("TLS_AES_256_GCM_SHA384", Version::Tls13, 0x1302),
    ("TLS_CHACHA20_POLY1305_SHA256", Version::Tls13, 0x1303),
    ("TLS_AES_128_CCM_SHA256", Version::Tls13, 0x1304),
    ("ECDHE-ECDSA-AES256-GCM-SHA384", Version::Tls12, 0xc02c),
    ("ECDHE-RSA-AES256-GCM-SHA384", Version::Tls12, 0xc030),
    ("DHE-RSA-AES256-GCM-SHA384", Version::Tls12, 0x009f),
    ("ECDHE-ECDSA-CHACHA20-POLY1305", Version::Tls12, 0xcca9),
    ("ECDHE-RSA-CHACHA20-POLY1305", Version::Tls12, 0xcca8),
    ("DHE-RSA-CHACHA20-POLY1305", Version::Tls12, 0xccaa),
    ("ECDHE-ECDSA-AES256-CCM", Version::Tls12, 0xc0ad),
    ("DHE-RSA-AES256-CCM", Version::Tls12, 0xc09f),
    ("ECDHE-ECDSA-AES128-GCM-SHA256", Version::Tls12, 0xc02b),
    ("ECDHE-RSA-AES128-GCM-SHA256", Version::Tls12, 0xc02f),
    ("DHE-RSA-AES128-GCM-SHA256", Version::Tls12, 0x009e),
    ("ECDHE-ECDSA-AES128-CCM", Version::Tls12, 0xc0ac),
    ("DHE-RSA-AES128-CCM", Version::Tls12, 0xc09e),
    ("ECDHE-ECDSA-AES256-SHA384", Version::Tls12, 0xc024),
    ("ECDHE-RSA-AES256-SHA384", Version::Tls12, 0xc028),
    ("DHE-RSA-AES256-SHA256", Version::Tls12, 0x006b),
    ("ECDHE-ECDSA-AES128-SHA256", Version::Tls12, 0xc023),
    ("ECDHE-RSA-AES128-SHA256", Version::Tls12, 0xc027),
    ("DHE-RSA-AES128-SHA256", Version::Tls12, 0x0067),
    ("ECDHE-ECDSA-AES256-SHA", Version::Tls12, 0xc00a),
    ("ECDHE-RSA-AES256-SHA", Version::Tls12, 0xc014),
    ("DHE-RSA-AES256-SHA", Version::Tls12, 0x0039),
    ("ECDHE-ECDSA-AES128-SHA", Version::Tls12, 0xc009),
    ("ECDHE-RSA-AES128-SHA", Version::Tls12, 0xc013),
    ("DHE-RSA-AES128-SHA", Version::Tls12, 0x0033),
    ("AES256-GCM-SHA384", Version::Tls12, 0x009d),
    ("AES256-CCM", Version::Tls12, 0xc09d),
    ("AES128-GCM-SHA256", Version::Tls12, 0x009c),
    ("AES128-CCM", Version::Tls12, 0xc09c),
    ("AES256-SHA256", Version::Tls12, 0x003d),
    ("AES128-SHA256", Version::Tls12, 0x003c),
    ("SRP-RSA-AES-256-CBC-SHA", Version::Tls12, 0xc021),
    ("SRP-AES-256-CBC-SHA", Version::Tls12, 0xc020),
    ("AES256-SHA", Version::Tls12, 0x0035),
    ("SRP-RSA-AES-128-CBC-SHA", Version::Tls12, 0xc01e),
    ("SRP-AES-128-CBC-SHA", Version::Tls12, 0xc01d),
    ("AES128-SHA", Version::Tls12, 0x002f),
];

/// The name of a suite.
pub fn suite(id: u16) -> Option<&'static str> {
    let own = SUITES.iter().find(|(_, _, own)| *own == id);
    own.map(|(name, ..)| *name)
}
/// What an alert says, as the log of a server has it (RFC 8446 section 6).
pub(super) fn alert(code: u8) -> &'static str {
    match code {
        10 => "tls alert unexpected message",
        20 => "tls alert bad record mac",
        22 => "tls alert record overflow",
        40 => "tls alert handshake failure",
        42 => "tls alert bad certificate",
        43 => "tls alert unsupported certificate",
        44 => "tls alert certificate revoked",
        45 => "tls alert certificate expired",
        46 => "tls alert certificate unknown",
        47 => "tls alert illegal parameter",
        48 => "tls alert unknown ca",
        49 => "tls alert access denied",
        50 => "tls alert decode error",
        51 => "tls alert decrypt error",
        70 => "tls alert protocol version",
        71 => "tls alert insufficient security",
        80 => "tls alert internal error",
        90 => "tls alert user cancelled",
        120 => "tls alert no application protocol",
        _ => "tls alert",
    }
}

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
        // A field has no name in TLS 1.2, and the server's key is no group.
        0 => "[blank]",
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

/// The name of a TLS 1.2 suite that its RFC gives it.
fn standard(suite: &Suite) -> String {
    let by = match suite.by {
        By::Ecdsa => "ECDHE_ECDSA",
        By::Curve => "ECDHE_RSA",
        By::Field => "DHE_RSA",
        By::Password => "SRP_SHA",
        By::PasswordRsa => "SRP_SHA_RSA",
        _ => "RSA",
    };
    let cipher = match suite.kind {
        Kind::Aes128 | Kind::Ccm128 => "AES_128",
        Kind::Aes256 | Kind::Ccm256 => "AES_256",
        Kind::ChaCha => "CHACHA20",
    };
    if suite.kind.ccm() {
        return format!("TLS_{by}_WITH_{cipher}_CCM");
    }
    let mode = match (suite.kind, suite.mac) {
        (Kind::ChaCha, _) => "POLY1305",
        (_, 0) => "GCM",
        _ => "CBC",
    };
    let hash = match suite.mac {
        160 => "SHA".to_string(),
        _ => format!("SHA{}", suite.bits),
    };
    format!("TLS_{by}_WITH_{cipher}_{mode}_{hash}")
}
/// Whether a word of a cipher list, such as AES128 or ECDSA+AESGCM, takes in
/// a TLS 1.2 suite.
fn covers(word: &str, suite: &Suite, name: &str) -> bool {
    let ecdhe = matches!(suite.by, By::Ecdsa | By::Curve);
    let login = matches!(suite.by, By::Password | By::PasswordRsa);
    let aead = suite.mac == 0;
    word == name
        || word == standard(suite)
        || !word.is_empty()
            && word.split('+').all(|part| match part {
                "ALL" | "HIGH" => true,
                "FIPS" => suite.kind != Kind::ChaCha,
                "TLSv1.2" => aead || suite.mac > 160,
                "TLSv1" | "TLSv1.0" => suite.mac == 160 && ecdhe,
                "SSLv3" => suite.mac == 160 && !ecdhe,
                "ECDHE" | "EECDH" | "kECDHE" | "kEECDH" | "ECDH" => ecdhe,
                "DHE" | "EDH" | "kDHE" | "kEDH" | "DH" => suite.by == By::Field,
                "RSA" | "kRSA" => suite.by == By::Rsa,
                "SRP" | "kSRP" => login,
                "aSRP" => suite.by == By::Password,
                "aRSA" => !matches!(suite.by, By::Ecdsa | By::Password),
                "ECDSA" | "aECDSA" => suite.by == By::Ecdsa,
                "AES" => suite.kind != Kind::ChaCha,
                "AESGCM" => suite.kind != Kind::ChaCha && aead && !suite.kind.ccm(),
                "AESCCM" => suite.kind.ccm(),
                "AES128" => suite.kind.key() == 16,
                "AES256" => suite.kind != Kind::ChaCha && suite.kind.key() == 32,
                "CHACHA20" => suite.kind == Kind::ChaCha,
                "SHA1" | "SHA" => suite.mac == 160,
                "SHA256" => suite.mac == 256,
                "SHA384" => suite.mac == 384,
                _ => false,
            })
}
/// The TLS 1.2 suites of a cipher list, in the order that it asks for, as
/// ciphers(1ssl) describes it. Colons, commas, semicolons, and spaces separate its
/// words. A word adds the suites that are not there yet, a - in front takes some
/// away, a ! keeps them away, and a + moves them to the end. DEFAULT can come first.
/// The other part tells whether keys of 1024 bits are enough, as with @SECLEVEL=1
/// and 0. The suites for a login are in it too, though they go out only with one.
/// None when the list leaves no suite, or has an unknown command.
pub fn older_suites(list: &[u8]) -> Option<(Vec<u16>, bool)> {
    let list = std::str::from_utf8(list).ok()?;
    let all = SUITES.iter().filter_map(|(name, _, id)| {
        let suite = OLDER.iter().find(|suite| suite.id == *id)?;
        Some((*name, suite))
    });
    let all: Vec<_> = all.collect();
    let mut found: Vec<&Suite> = Vec::new();
    let mut gone: Vec<&Suite> = Vec::new();
    let mut rest = list;
    let mut short = false;
    if let Some(more) = list.strip_prefix("DEFAULT") {
        found.extend(all.iter().map(|(_, suite)| *suite));
        found.retain(|suite| !suite.kind.ccm());
        rest = more;
    }
    let rest = rest.replace('@', ":@");
    for word in rest.split([':', ',', ';', ' ']) {
        if word == "@STRENGTH" {
            found.sort_by_key(|suite| suite.kind.key() == 16);
            continue;
        }
        if let Some(level) = word.strip_prefix("@SECLEVEL=") {
            short = match level {
                "0" | "1" => true,
                "2" => false,
                _ => return None,
            };
            continue;
        }
        if word.starts_with('@') {
            return None;
        }
        let bare = word.strip_prefix(['!', '-', '+']).unwrap_or(word);
        let own = all.iter().filter(|(name, suite)| covers(bare, suite, name));
        let own: Vec<_> = own.map(|(_, suite)| *suite).collect();
        let (some, others): (Vec<_>, Vec<_>) = found.iter().partition(|suite| own.contains(suite));
        match word.as_bytes().first() {
            Some(b'!') => {
                found = others;
                gone.extend(own);
            }
            Some(b'-') => found = others,
            Some(b'+') => found = [others, some].concat(),
            _ => {
                let fresh = |suite: &&Suite| !some.contains(suite) && !gone.contains(suite);
                found.extend(own.into_iter().filter(fresh));
            }
        }
    }
    let ids = found.iter().map(|suite| suite.id).collect();
    (!found.is_empty()).then_some((ids, short))
}
/// The suites that go out without a list, the preferred one first.
pub fn usual(version: Version) -> Vec<u16> {
    let own: &[Suite] = match version {
        Version::Tls13 => &MODERN,
        Version::Tls12 => &OLDER,
    };
    let own = own.iter().map(|suite| suite.id);
    own.filter(|id| common(*id)).collect()
}
/// Whether a suite goes out without a list. Those with AES-CCM do only on request.
pub(super) fn common(id: u16) -> bool {
    let mut own = MODERN.iter().chain(&OLDER);
    own.all(|suite| suite.id != id || !suite.kind.ccm())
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
    for (list, count, short) in [
        ("DEFAULT", 31, false),
        ("DEFAULT@SECLEVEL=1", 31, true),
        ("ALL:@SECLEVEL=0:@SECLEVEL=2", OLDER.len(), false),
    ] {
        let (all, own) = older_suites(list.as_bytes()).unwrap();
        assert_eq!((all.len(), own), (count, short));
    }
    // What the pinned curl offers for each with a login, without the suites that
    // are not here.
    for (list, want) in [
        ("DEFAULT:!AES", &[0xcca9, 0xcca8, 0xccaa][..]),
        ("nope,ECDHE-RSA-AES128-GCM-SHA256", &[0xc02f]),
        (
            "TLS_DHE_RSA_WITH_AES_128_CBC_SHA:TLS_RSA_WITH_AES_256_GCM_SHA384",
            &[0x33, 0x9d],
        ),
        (
            "AES256+SHA:+kRSA",
            &[0xc00a, 0xc014, 0x39, 0xc021, 0xc020, 0x35],
        ),
        ("aSRP:AES256+SRP", &[0xc020, 0xc01d, 0xc021]),
        ("AESCCM+AES128", &[0xc0ac, 0xc09e, 0xc09c]),
        ("SRP+aRSA", &[0xc021, 0xc01e]),
        ("SRP:!aRSA", &[0xc020, 0xc01d]),
        ("ECDHE+AESGCM:!aRSA", &[0xc02c, 0xc02b]),
        (
            "kRSA:+AES128:@STRENGTH",
            &[0x9d, 0xc09d, 0x3d, 0x35, 0x9c, 0xc09c, 0x3c, 0x2f],
        ),
        (
            "kRSA+AES128:-SHA:AES128+SHA+aRSA",
            &[0x9c, 0xc09c, 0x3c, 0xc013, 0x33, 0xc01e, 0x2f],
        ),
        (
            "ECDHE+SHA384;SSLv3+AES128 TLSv1@STRENGTH",
            &[
                0xc024, 0xc028, 0xc00a, 0xc014, 0x33, 0xc01e, 0xc01d, 0x2f, 0xc009, 0xc013,
            ],
        ),
    ] {
        assert_eq!(
            older_suites(list.as_bytes()),
            Some((want.to_vec(), false)),
            "{list}"
        );
    }
    for none in [
        "nope",
        "!ALL",
        "ALL:!ALL",
        "AES128-SHA:!SHA:AES128-SHA",
        "+AES",
        "AES+",
        "aes128-sha",
        "ALL@NOPE",
        "ALL@SECLEVEL=9",
    ] {
        assert_eq!(older_suites(none.as_bytes()), None, "{none}");
    }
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
    let modern = MODERN.iter().map(|suite| (Version::Tls13, suite.id));
    let older = OLDER.iter().map(|suite| (Version::Tls12, suite.id));
    for (version, id) in modern.chain(older) {
        let named = SUITES.iter().filter(|(_, v, i)| (*v, *i) == (version, id));
        assert_eq!(named.count(), 1, "{id:x}");
    }
    for code in super::hello::SCHEMES {
        assert!(SCHEMES.iter().any(|(_, named)| *named == code), "{code:x}");
    }
}
