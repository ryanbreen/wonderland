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
    /// %FORCE_SESSION_HASH and %FORCE_ETM, as in the settings of bu-tls.
    pub extended: bool,
    pub outside: bool,
}

/// The words that this program has a use for, in the order in which it prefers
/// them, with their kinds. The names of suites are made of those of the first
/// three kinds, and `names` has those of the last two.
const WORDS: [(&str, &str, &str); 41] = [
    ("CIPHER", "AES-256-GCM", "AES256-GCM-SHA384"),
    ("CIPHER", "CHACHA20-POLY1305", "CHACHA20-POLY1305"),
    ("CIPHER", "AES-256-CCM", "AES256-CCM"),
    ("CIPHER", "AES-256-CBC", "AES256"),
    ("CIPHER", "AES-128-GCM", "AES128-GCM-SHA256"),
    ("CIPHER", "AES-128-CCM", "AES128-CCM"),
    ("CIPHER", "AES-128-CBC", "AES128"),
    ("KX", "ECDHE-ECDSA", "ECDHE-ECDSA-"),
    ("KX", "ECDHE-RSA", "ECDHE-RSA-"),
    ("KX", "RSA", ""),
    ("KX", "DHE-RSA", "DHE-RSA-"),
    ("MAC", "AEAD", ""),
    ("MAC", "SHA1", "-SHA"),
    ("VERS", "VERS-TLS1.3", ""),
    ("VERS", "VERS-TLS1.2", ""),
    ("GROUP-EC", "GROUP-X25519", "X25519"),
    ("GROUP-EC", "GROUP-SECP256R1", "P-256"),
    ("GROUP-EC", "GROUP-X448", "X448"),
    ("GROUP-EC", "GROUP-SECP384R1", "P-384"),
    ("GROUP-EC", "GROUP-SECP521R1", "P-521"),
    ("GROUP-DH", "GROUP-FFDHE2048", "ffdhe2048"),
    ("GROUP-DH", "GROUP-FFDHE3072", "ffdhe3072"),
    ("GROUP-DH", "GROUP-FFDHE4096", "ffdhe4096"),
    ("GROUP-DH", "GROUP-FFDHE6144", "ffdhe6144"),
    ("GROUP-DH", "GROUP-FFDHE8192", "ffdhe8192"),
    ("SIGN", "SIGN-ECDSA-SHA256", "ecdsa_secp256r1_sha256"),
    ("SIGN", "SIGN-ECDSA-SHA384", "ecdsa_secp384r1_sha384"),
    ("SIGN", "SIGN-ECDSA-SHA512", "ecdsa_secp521r1_sha512"),
    ("SIGN", "SIGN-EDDSA-ED25519", "ed25519"),
    ("SIGN", "SIGN-EDDSA-ED448", "ed448"),
    ("SIGN", "SIGN-RSA-PSS-SHA256", "rsa_pss_pss_sha256"),
    ("SIGN", "SIGN-RSA-PSS-SHA384", "rsa_pss_pss_sha384"),
    ("SIGN", "SIGN-RSA-PSS-SHA512", "rsa_pss_pss_sha512"),
    ("SIGN", "SIGN-RSA-PSS-RSAE-SHA256", "rsa_pss_rsae_sha256"),
    ("SIGN", "SIGN-RSA-PSS-RSAE-SHA384", "rsa_pss_rsae_sha384"),
    ("SIGN", "SIGN-RSA-PSS-RSAE-SHA512", "rsa_pss_rsae_sha512"),
    ("SIGN", "SIGN-RSA-SHA256", "rsa_pkcs1_sha256"),
    ("SIGN", "SIGN-RSA-SHA384", "rsa_pkcs1_sha384"),
    ("SIGN", "SIGN-RSA-SHA512", "rsa_pkcs1_sha512"),
    // Only a string that names them adds these two.
    ("MAC", "SHA256", "-SHA256"),
    ("MAC", "SHA384", "-SHA384"),
];
/// How many of the words belong to NORMAL and to the words for a whole kind.
const USUAL: usize = WORDS.len() - 2;
/// The words that stand for a whole kind, and the second names of some.
const MORE: [(&str, &str); 13] = [
    ("CIPHER-ALL", "CIPHER"),
    ("KX-ALL", "KX"),
    ("MAC-ALL", "MAC"),
    ("VERS-ALL", "VERS"),
    ("VERS-TLS-ALL", "VERS"),
    ("SIGN-ALL", "SIGN"),
    ("GROUP-ALL", "GROUP"),
    ("GROUP-EC-ALL", "GROUP-EC"),
    ("GROUP-DH-ALL", "GROUP-DH"),
    ("CURVE-ALL", "GROUP"),
    ("SIGN-ECDSA-SECP256R1-SHA256", "SIGN-ECDSA-SHA256"),
    ("SIGN-ECDSA-SECP384R1-SHA384", "SIGN-ECDSA-SHA384"),
    ("SIGN-ECDSA-SECP521R1-SHA512", "SIGN-ECDSA-SHA512"),
];
/// Words for what this program does not have, so they change nothing.
const FOREIGN: &str = "AES-128-CCM-8 AES-256-CCM-8 AES-192-CBC \
    CAMELLIA-128-CBC CAMELLIA-256-CBC CAMELLIA-128-GCM CAMELLIA-256-GCM 3DES-CBC ARCFOUR-128 \
    NULL RSA-PSK RSA-EXPORT DHE-DSS PSK DHE-PSK ECDHE-PSK ANON-ECDH ANON-DH MD5 SHA512 \
    COMP-NULL COMP-DEFLATE COMP-ALL VERS-SSL3.0 VERS-TLS1.0 VERS-TLS1.1 VERS-DTLS1.0 \
    VERS-DTLS1.2 VERS-DTLS-ALL SIGN-RSA-SHA1 SIGN-RSA-SHA224 SIGN-RSA-MD5 SIGN-ECDSA-SHA1 \
    SIGN-ECDSA-SHA224 SIGN-DSA-SHA1 SIGN-DSA-SHA256 GROUP-SECP192R1 GROUP-SECP224R1 CTYPE-X509 \
    CTYPE-X.509 CTYPE-OPENPGP CTYPE-RAWPK CTYPE-ALL CTYPE-SRV-ALL CTYPE-CLI-ALL CTYPE-SRV-X.509 \
    CTYPE-SRV-X509";
/// Marks that change nothing here either. They help with old servers, allow what
/// this program never does, or ask for what it always wants. GNU wget compares
/// names without DISABLE_WILDCARDS.
const MARKS: &str = "COMPAT DUMBFW NO_STATUS_REQUEST NO_TICKETS NO_TICKETS_TLS12 NO_SESSION_HASH \
    SERVER_PRECEDENCE SSL3_RECORD_VERSION LATEST_RECORD_VERSION DISABLE_TLS13_COMPAT_MODE \
    DISABLE_WILDCARDS NO_SHUFFLE_EXTENSIONS NO_ETM SAFE_RENEGOTIATION \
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
        .filter(|at| {
            let (kind, own, _) = WORDS[*at];
            full.is_some() && kind.starts_with(word) || own == word
        })
        .collect();
    (!found.is_empty() || has(FOREIGN, word)).then_some(found)
}
/// Read a priority string.
pub(super) fn read(text: &[u8]) -> Result<Priority, Refusal> {
    let text = std::str::from_utf8(text).map_err(|_| Refusal::Invalid)?;
    let mut parts = text.split(':').map(str::trim);
    let (mut strict, mut extended) = (false, false);
    let (mut outside, mut never) = (false, false);
    let base = parts.next().unwrap_or_default().to_ascii_uppercase();
    let mut kept: Vec<usize> = match &base[..] {
        "NORMAL" | "PERFORMANCE" | "SECURE" | "SECURE128" | "LEGACY" => (0..USUAL).collect(),
        // A key that someone learns later opens nothing that was recorded.
        "PFS" => (0..USUAL).filter(|at| WORDS[*at].1 != "RSA").collect(),
        "SECURE192" | "SECURE256" | "SUITEB128" | "SUITEB192" => {
            strict = true;
            (0..USUAL).collect()
        }
        "NONE" => Vec::new(),
        _ => return Err(Refusal::Invalid),
    };
    for part in parts {
        let mark = part.strip_prefix('%');
        never |= mark == Some("NO_ETM");
        if mark.is_some_and(|mark| has(STRICT, mark)) {
            strict = true;
        } else if mark == Some("FORCE_SESSION_HASH") {
            extended = true;
        } else if mark == Some("FORCE_ETM") {
            outside = true;
        } else if !mark.is_some_and(|mark| has(MARKS, mark)) {
            let word = part.strip_prefix(['+', '-', '!']);
            let found = word.and_then(meaning).ok_or(Refusal::Invalid)?;
            if !part.starts_with('+') {
                kept.retain(|at| !found.contains(at));
            } else {
                let whole = found.len() > 1;
                let more = found.into_iter();
                let more = more.filter(|at| !kept.contains(at) && (!whole || *at < USUAL));
                let more: Vec<_> = more.collect();
                kept.extend(more);
            }
        }
    }
    if strict {
        return Err(Refusal::Strict);
    }
    if outside && never {
        // No CBC suite can keep to both.
        kept.retain(|at| !WORDS[*at].1.ends_with("-CBC"));
    }
    let of = |kind: &'static str| {
        let own = kept
            .iter()
            .filter(move |at| WORDS[**at].0.starts_with(kind));
        own.map(|at| WORDS[*at].2).collect::<Vec<_>>()
    };
    let has = |word: &str| kept.iter().any(|at| WORDS[*at].1 == word);
    let codes = |table: &[(&str, u16)], kind| {
        let found = names::codes(table, of(kind).join(":").as_bytes());
        found.unwrap_or_default()
    };
    let mut groups = codes(&names::GROUPS, "GROUP");
    let schemes = codes(&names::SCHEMES, "SIGN");
    let known = |version: Version, name: &str| {
        let mut own = names::SUITES.iter();
        own.find(|(own, had, _)| *had == version && own.starts_with(name))
            .map(|(_, _, id)| *id)
    };
    let mut suites = Vec::new();
    // TLS 1.3 has no key exchange without a group, underscores in its names,
    // and nothing about keys in them.
    let new = has("VERS-TLS1.3") && has("AEAD") && !groups.is_empty();
    for cipher in of("CIPHER").iter().filter(|_| new) {
        let name = cipher.replacen("AES", "AES_", 1).replace('-', "_");
        if cipher.contains('-') {
            suites.extend(known(Version::Tls13, &format!("TLS_{name}")));
        }
    }
    let new = !suites.is_empty();
    for key in of("KX").iter().filter(|_| has("VERS-TLS1.2")) {
        // These need a curve, and the server of the others brings its own field.
        if key.starts_with("ECDHE") && of("GROUP-EC").is_empty() {
            continue;
        }
        for cipher in of("CIPHER") {
            // A cipher that vouches for the text itself has its hash in its name.
            let whole = cipher.contains('-');
            for mac in of("MAC").iter().filter(|mac| mac.is_empty() == whole) {
                let name = format!("{key}{cipher}{mac}");
                let own = names::SUITES.iter().find(|own| own.0 == name);
                suites.extend(own.map(|own| own.2));
            }
        }
    }
    if suites.is_empty() || schemes.is_empty() {
        return Err(Refusal::Empty);
    }
    if groups.is_empty() {
        // No groups at all would mean the usual ones.
        groups.push(0);
    }
    let old = |id: &u16| {
        let mut own = names::SUITES.iter();
        own.any(|own| own.1 == Version::Tls12 && own.2 == *id)
    };
    Ok(Priority {
        oldest: match suites.iter().any(old) {
            true => Version::Tls12,
            false => Version::Tls13,
        },
        newest: if new { Version::Tls13 } else { Version::Tls12 },
        suites,
        groups,
        schemes,
        extended,
        outside,
    })
}

#[test]
fn priority_strings() {
    let suites = |text: &str| read(text.as_bytes()).map(|found| found.suites);
    let all = read(b"NORMAL").unwrap();
    assert_eq!(
        (all.suites.len(), all.groups.len(), all.schemes.len()),
        (29, 10, 14)
    );
    assert_eq!(read(b" normal:%COMPAT: +RSA:+MAC-ALL"), Ok(all));
    assert_eq!(
        suites("NORMAL:-VERS-ALL:+VERS-TLS1.3:-aes-256-gcm"),
        Ok(vec![0x1303, 0x1301, 0x1304])
    );
    assert_eq!(
        suites("NONE:+VERS-TLS1.2:+AES-256-GCM:+ECDHE-RSA:+AEAD:+SIGN-ALL:+GROUP-ALL"),
        Ok(vec![0xc030])
    );
    // What GNU wget offers for these, without the suites that it cannot use then.
    assert_eq!(
        suites("PFS:-ECDHE-ECDSA:-AEAD"),
        Ok(vec![0xc014, 0xc013, 0x39, 0x33])
    );
    assert_eq!(
        suites("NORMAL:+SHA256:+SHA384:-AEAD:-SHA1:-ECDHE-RSA:-DHE-RSA"),
        Ok(vec![0xc024, 0xc023, 0x3d, 0x3c])
    );
    let field = read(b"NORMAL:-GROUP-EC-ALL:-AES-128-GCM:-AES-128-CBC").unwrap();
    assert_eq!(field.groups, vec![0x100, 0x101, 0x102, 0x103, 0x104]);
    assert_eq!(
        field.suites,
        [0x1302, 0x1303, 0x1304, 0x9d, 0xc09d, 0x35, 0xc09c, 0x9f, 0xccaa, 0xc09f, 0x39, 0xc09e]
    );
    let none = read(b"NORMAL:-GROUP-ALL:-DHE-RSA:-AES-256-CBC").unwrap();
    assert_eq!((none.newest, none.groups), (Version::Tls12, vec![0]));
    assert_eq!(none.suites, [0x9d, 0xc09d, 0x9c, 0xc09c, 0x2f]);
    let curve = read(b"NORMAL:-VERS-TLS1.3:-CURVE-ALL:+CURVE-SECP384R1").unwrap();
    assert_eq!((curve.newest, curve.groups), (Version::Tls12, vec![24]));
    let forced = read(b"NORMAL:%FORCE_ETM:%COMPAT").unwrap();
    assert!(forced.outside && !forced.extended);
    assert_eq!(
        suites("PFS:%FORCE_ETM:%NO_ETM"),
        suites("PFS:-AES-256-CBC:-AES-128-CBC")
    );
    assert!(read(b"PFS:%FORCE_SESSION_HASH").unwrap().extended);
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
        "NORMAL:-MAC-ALL",
        "NORMAL:-VERS-ALL",
        "NORMAL:-VERS-TLS1.2:-GROUP-ALL",
        "NORMAL:-SIGN-ALL",
    ] {
        assert_eq!(suites(text), Err(Refusal::Empty), "{text}");
    }
    for text in ["SECURE256", "NORMAL:%PROFILE_HIGH"] {
        assert_eq!(suites(text), Err(Refusal::Strict), "{text}");
    }
}
