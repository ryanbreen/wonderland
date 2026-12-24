//! What --ciphers says about TLS: a priority string of GnuTLS, whose manual
//! describes them.
use bu_tls::{names, Version};

/// Why a priority string leads to no connection.
#[derive(Debug, PartialEq)]
pub(super) enum Refusal {
    /// It has a word without a meaning.
    Invalid,
    /// It leaves nothing that both sides could agree on.
    Empty,
    /// It wants certificates of a strength that this program does not measure.
    Strict,
}
/// What a priority string leaves.
#[derive(Debug, PartialEq)]
pub(super) struct Priority {
    pub oldest: Version,
    pub newest: Version,
    pub suites: Vec<u16>,
    pub groups: Vec<u16>,
    pub schemes: Vec<u16>,
}

/// The words that this program has a use for, in the order in which it prefers
/// them, with their kinds. The names of suites hold those of the first two
/// kinds, and `names` has those of the last two.
const WORDS: [(&str, &str, &str); 19] = [
    ("CIPHER", "AES-256-GCM", "AES256-GCM"),
    ("CIPHER", "CHACHA20-POLY1305", "CHACHA20"),
    ("CIPHER", "AES-128-GCM", "AES128-GCM"),
    ("KX", "ECDHE-ECDSA", "ECDHE-ECDSA"),
    ("KX", "ECDHE-RSA", "ECDHE-RSA"),
    ("MAC", "AEAD", ""),
    ("VERS", "VERS-TLS1.3", ""),
    ("VERS", "VERS-TLS1.2", ""),
    ("GROUP", "GROUP-X25519", "X25519"),
    ("GROUP", "GROUP-SECP256R1", "P-256"),
    ("GROUP", "GROUP-SECP384R1", "P-384"),
    ("SIGN", "SIGN-ECDSA-SHA256", "ecdsa_secp256r1_sha256"),
    ("SIGN", "SIGN-ECDSA-SHA384", "ecdsa_secp384r1_sha384"),
    ("SIGN", "SIGN-RSA-PSS-RSAE-SHA256", "rsa_pss_rsae_sha256"),
    ("SIGN", "SIGN-RSA-PSS-RSAE-SHA384", "rsa_pss_rsae_sha384"),
    ("SIGN", "SIGN-RSA-PSS-RSAE-SHA512", "rsa_pss_rsae_sha512"),
    ("SIGN", "SIGN-RSA-SHA256", "rsa_pkcs1_sha256"),
    ("SIGN", "SIGN-RSA-SHA384", "rsa_pkcs1_sha384"),
    ("SIGN", "SIGN-RSA-SHA512", "rsa_pkcs1_sha512"),
];
/// The words that stand for a whole kind, and the second names of some.
const MORE: [(&str, &str); 11] = [
    ("CIPHER-ALL", "CIPHER"),
    ("KX-ALL", "KX"),
    ("MAC-ALL", "MAC"),
    ("VERS-ALL", "VERS"),
    ("VERS-TLS-ALL", "VERS"),
    ("SIGN-ALL", "SIGN"),
    ("GROUP-ALL", "GROUP"),
    ("GROUP-EC-ALL", "GROUP"),
    ("CURVE-ALL", "GROUP"),
    ("SIGN-ECDSA-SECP256R1-SHA256", "SIGN-ECDSA-SHA256"),
    ("SIGN-ECDSA-SECP384R1-SHA384", "SIGN-ECDSA-SHA384"),
];
/// Words for what this program does not have, so they change nothing.
const FOREIGN: &str = "AES-128-CCM AES-256-CCM AES-128-CCM-8 AES-256-CCM-8 AES-128-CBC \
    AES-192-CBC AES-256-CBC CAMELLIA-128-CBC CAMELLIA-256-CBC CAMELLIA-128-GCM \
    CAMELLIA-256-GCM 3DES-CBC ARCFOUR-128 NULL RSA RSA-PSK RSA-EXPORT DHE-RSA DHE-DSS PSK \
    DHE-PSK ECDHE-PSK ANON-ECDH ANON-DH MD5 SHA1 SHA256 SHA384 SHA512 COMP-NULL COMP-DEFLATE \
    COMP-ALL VERS-SSL3.0 VERS-TLS1.0 VERS-TLS1.1 VERS-DTLS1.0 VERS-DTLS1.2 VERS-DTLS-ALL \
    SIGN-RSA-SHA1 SIGN-RSA-SHA224 SIGN-RSA-MD5 SIGN-ECDSA-SHA1 SIGN-ECDSA-SHA224 \
    SIGN-ECDSA-SHA512 SIGN-ECDSA-SECP521R1-SHA512 SIGN-DSA-SHA1 SIGN-DSA-SHA256 \
    SIGN-RSA-PSS-SHA256 SIGN-RSA-PSS-SHA384 SIGN-RSA-PSS-SHA512 SIGN-EDDSA-ED25519 \
    SIGN-EDDSA-ED448 GROUP-SECP192R1 GROUP-SECP224R1 GROUP-SECP521R1 GROUP-X448 \
    GROUP-FFDHE2048 GROUP-FFDHE3072 GROUP-FFDHE4096 GROUP-FFDHE6144 GROUP-FFDHE8192 \
    GROUP-DH-ALL CTYPE-X509 CTYPE-X.509 CTYPE-OPENPGP CTYPE-RAWPK CTYPE-ALL CTYPE-SRV-ALL \
    CTYPE-CLI-ALL CTYPE-SRV-X.509 CTYPE-SRV-X509";
/// Marks that change nothing here either. They help with old servers, or allow
/// what this program never does.
const MARKS: &str = "COMPAT DUMBFW NO_STATUS_REQUEST NO_TICKETS NO_TICKETS_TLS12 NO_SESSION_HASH \
    SERVER_PRECEDENCE SSL3_RECORD_VERSION LATEST_RECORD_VERSION DISABLE_TLS13_COMPAT_MODE \
    DISABLE_WILDCARDS NO_ETM FORCE_ETM FORCE_SESSION_HASH SAFE_RENEGOTIATION \
    UNSAFE_RENEGOTIATION DISABLE_SAFE_RENEGOTIATION PARTIAL_RENEGOTIATION STATELESS_COMPRESSION \
    VERIFY_ALLOW_BROKEN VERIFY_ALLOW_SIGN_RSA_MD5 VERIFY_ALLOW_SIGN_WITH_SHA1 \
    VERIFY_DISABLE_CRL_CHECKS VERIFY_ALLOW_X509_V1_CA_CRT ALLOW_SMALL_RECORDS PROFILE_VERY_WEAK \
    PROFILE_LOW PROFILE_LEGACY PROFILE_MEDIUM";
const STRICT: &str =
    "PROFILE_HIGH PROFILE_ULTRA PROFILE_FUTURE PROFILE_SUITEB128 PROFILE_SUITEB192";

fn has(words: &str, word: &str) -> bool {
    words.split_ascii_whitespace().any(|own| own == word)
}
/// The words of `WORDS` that one of the string stands for.
fn meaning(word: &str) -> Option<Vec<usize>> {
    let word = word.to_ascii_uppercase();
    // The old name of the groups on curves.
    let word = word
        .strip_prefix("CURVE-")
        .filter(|name| *name != "ALL")
        .map_or(word.clone(), |name| format!("GROUP-{name}"));
    let full = MORE.iter().find(|(own, _)| *own == word);
    let word = full.map_or(&word[..], |(_, full)| full);
    let found: Vec<_> = (0..WORDS.len())
        .filter(|at| WORDS[*at].0 == word && full.is_some() || WORDS[*at].1 == word)
        .collect();
    (!found.is_empty() || has(FOREIGN, word)).then_some(found)
}
/// Read a priority string.
pub(super) fn read(text: &[u8]) -> Result<Priority, Refusal> {
    let text = std::str::from_utf8(text).map_err(|_| Refusal::Invalid)?;
    let mut parts = text.split(':').map(str::trim);
    let mut strict = false;
    let base = parts.next().unwrap_or_default().to_ascii_uppercase();
    let mut kept: Vec<usize> = match &base[..] {
        "NORMAL" | "PERFORMANCE" | "SECURE" | "SECURE128" | "PFS" | "LEGACY" => {
            (0..WORDS.len()).collect()
        }
        "SECURE192" | "SECURE256" | "SUITEB128" | "SUITEB192" => {
            strict = true;
            (0..WORDS.len()).collect()
        }
        "NONE" => Vec::new(),
        _ => return Err(Refusal::Invalid),
    };
    for part in parts {
        let mark = part.strip_prefix('%');
        if mark.is_some_and(|mark| has(STRICT, mark)) {
            strict = true;
        } else if !mark.is_some_and(|mark| has(MARKS, mark)) {
            let word = part.strip_prefix(['+', '-', '!']);
            let found = word.and_then(meaning).ok_or(Refusal::Invalid)?;
            if !part.starts_with('+') {
                kept.retain(|at| !found.contains(at));
            } else {
                let more = found.into_iter().filter(|at| !kept.contains(at));
                let more: Vec<_> = more.collect();
                kept.extend(more);
            }
        }
    }
    if strict {
        return Err(Refusal::Strict);
    }
    let of = |kind: &'static str| {
        let own = kept.iter().filter(move |at| WORDS[**at].0 == kind);
        own.map(|at| WORDS[*at].2).collect::<Vec<_>>()
    };
    let has = |word: &str| kept.iter().any(|at| WORDS[*at].1 == word);
    let suite = |version: Version, start: &str, cipher: &str| {
        // TLS 1.3 has underscores in its names, and no kind of key.
        let cipher = match version {
            Version::Tls13 => cipher.replacen("AES", "AES_", 1).replace('-', "_"),
            Version::Tls12 => cipher.to_owned(),
        };
        let mut own = names::SUITES.iter();
        let fits = |name: &str| name.starts_with(start) && name.contains(&cipher);
        own.find(|(name, own, _)| *own == version && fits(name))
            .map(|(_, _, id)| *id)
    };
    let (new, old) = (has("VERS-TLS1.3"), has("VERS-TLS1.2"));
    let mut suites = Vec::new();
    for cipher in of("CIPHER").iter().filter(|_| has("AEAD")) {
        suites.extend(suite(Version::Tls13, "TLS", cipher).filter(|_| new));
    }
    for key in of("KX").iter().filter(|_| has("AEAD") && old) {
        for cipher in of("CIPHER") {
            suites.extend(suite(Version::Tls12, key, cipher));
        }
    }
    let codes = |table: &[(&str, u16)], kind| {
        let found = names::codes(table, of(kind).join(":").as_bytes());
        found.unwrap_or_default()
    };
    let groups = codes(&names::GROUPS, "GROUP");
    let schemes = codes(&names::SCHEMES, "SIGN");
    if suites.is_empty() || groups.is_empty() || schemes.is_empty() {
        return Err(Refusal::Empty);
    }
    // Without a key exchange there is no suite of TLS 1.2 to speak it with.
    let older = |id: &&u16| {
        names::SUITES
            .iter()
            .any(|s| s.1 == Version::Tls12 && s.2 == **id)
    };
    let old = suites.iter().any(|id| older(&id));
    Ok(Priority {
        oldest: if old { Version::Tls12 } else { Version::Tls13 },
        newest: if new { Version::Tls13 } else { Version::Tls12 },
        suites,
        groups,
        schemes,
    })
}

#[test]
fn priority_strings() {
    let suites = |text: &str| read(text.as_bytes()).map(|found| found.suites);
    let all = read(b"NORMAL").unwrap();
    assert_eq!(
        (all.suites.len(), all.groups.len(), all.schemes.len()),
        (9, 3, 8)
    );
    assert_eq!(read(b" normal:%COMPAT: +RSA"), Ok(all));
    assert_eq!(
        suites("NORMAL:-VERS-ALL:+VERS-TLS1.3:-aes-256-gcm"),
        Ok(vec![0x1303, 0x1301])
    );
    assert_eq!(
        suites("NONE:+VERS-TLS1.2:+AES-256-GCM:+ECDHE-RSA:+AEAD:+SIGN-ALL:+GROUP-ALL"),
        Ok(vec![0xc030])
    );
    let curve = read(b"NORMAL:-VERS-TLS1.3:-CURVE-ALL:+CURVE-SECP384R1").unwrap();
    assert_eq!((curve.newest, curve.groups), (Version::Tls12, vec![24]));
    for text in [
        "",
        "NORMAL:",
        ":NORMAL",
        "NORMAL:RSA",
        "NORMAL:+ RSA",
        "HIGH",
        "NORMAL:%compat",
    ] {
        assert_eq!(suites(text), Err(Refusal::Invalid), "{text}");
    }
    for text in [
        "NONE",
        "NORMAL:-AEAD",
        "NORMAL:-VERS-ALL",
        "NORMAL:-GROUP-ALL",
    ] {
        assert_eq!(suites(text), Err(Refusal::Empty), "{text}");
    }
    for text in ["SECURE256", "NORMAL:%PROFILE_HIGH"] {
        assert_eq!(suites(text), Err(Refusal::Strict), "{text}");
    }
}
