//! What `s_client` and `s_server` have in common: the options of SSL_CONF_cmd(3ssl), what they
//! say about a connection, and the words about the examination of a certificate.
use super::{
    args::{Any, Args, Flag, Missing, Row},
    fail, fault, keys,
    names::Look,
    text, trust, Result,
};
use bu_tls::{
    names,
    x509::{self, View},
    Identity, IdentityError, Version,
};
use std::{ffi::OsStr, fmt::Write as _};

/// The versions, suites, groups, and signatures.
pub const OPTIONS: &[Row] = &[
    (
        "tls1",
        Flag,
        "TLS 1.0 alone, which needs @SECLEVEL=0 in the list of -cipher",
    ),
    ("tls1_1", Flag, "TLS 1.1 alone, which needs it too"),
    ("tls1_2", Flag, "TLS 1.2 alone"),
    ("tls1_3", Flag, "TLS 1.3 alone"),
    ("no_tls1", Flag, "without TLS 1.0"),
    ("no_tls1_1", Flag, "without TLS 1.1"),
    ("no_tls1_2", Flag, "without TLS 1.2"),
    ("no_tls1_3", Flag, "without TLS 1.3"),
    ("no_ssl3", Flag, "nothing, since there is no SSL 3.0"),
    (
        "min_protocol",
        Any("VERSION"),
        "the oldest version, such as TLSv1.2",
    ),
    ("max_protocol", Any("VERSION"), "the newest version"),
    (
        "cipher",
        Any("LIST"),
        "the suites up to TLS 1.2, as in ciphers(1ssl)",
    ),
    ("ciphersuites", Any("LIST"), "the suites of TLS 1.3"),
    (
        "groups",
        Any("LIST"),
        "the groups of the key exchange, such as X25519:P-256",
    ),
    ("curves", Any("LIST"), "the same"),
    (
        "sigalgs",
        Any("LIST"),
        "the signatures, such as ECDSA+SHA256:RSA-PSS+SHA256",
    ),
    ("no_comp", Flag, "nothing, since data is never compressed"),
    (
        "no_renegotiation",
        Flag,
        "nothing, since no session is renegotiated",
    ),
    (
        "no_ticket",
        Flag,
        "no tickets, so that a server keeps the sessions itself",
    ),
    ("allow_no_dhe_kex", Missing, ""),
    ("bugs", Missing, ""),
    ("client_renegotiation", Missing, ""),
    ("client_sigalgs", Missing, ""),
    ("comp", Missing, ""),
    ("debug_broken_protocol", Missing, ""),
    ("legacy_renegotiation", Missing, ""),
    ("legacy_server_connect", Missing, ""),
    ("named_curve", Missing, ""),
    ("no_etm", Missing, ""),
    ("no_legacy_server_connect", Missing, ""),
    ("no_middlebox", Missing, ""),
    ("no_resumption_on_reneg", Missing, ""),
    ("prefer_no_dhe_kex", Missing, ""),
    ("prioritize_chacha", Missing, ""),
    ("record_padding", Missing, ""),
    ("ssl3", Missing, ""),
    ("strict", Missing, ""),
    ("async", Missing, ""),
    ("cert_comp", Missing, ""),
    ("ctlogfile", Missing, ""),
    ("debug", Missing, ""),
    ("dtls", Missing, ""),
    ("dtls1", Missing, ""),
    ("dtls1_2", Missing, ""),
    ("early_data", Missing, ""),
    ("enable_client_rpk", Missing, ""),
    ("enable_server_rpk", Missing, ""),
    ("keylogfile", Missing, ""),
    ("keymatexport", Missing, ""),
    ("keymatexportlen", Missing, ""),
    ("ktls", Missing, ""),
    ("max_pipelines", Missing, ""),
    ("max_send_frag", Missing, ""),
    ("msg", Missing, ""),
    ("msgfile", Missing, ""),
    ("mtu", Missing, ""),
    ("nbio", Missing, ""),
    ("nbio_test", Missing, ""),
    ("nextprotoneg", Missing, ""),
    ("no_ems", Missing, ""),
    ("no_rx_cert_comp", Missing, ""),
    ("no_tx_cert_comp", Missing, ""),
    ("psk", Missing, ""),
    ("psk_identity", Missing, ""),
    ("psk_session", Missing, ""),
    ("read_buf", Missing, ""),
    ("sctp", Missing, ""),
    ("sctp_label_bug", Missing, ""),
    ("security_debug", Missing, ""),
    ("security_debug_verbose", Missing, ""),
    ("serverinfo", Missing, ""),
    ("split_send_frag", Missing, ""),
    ("ssl_config", Missing, ""),
    ("state", Missing, ""),
    ("status", Missing, ""),
    ("tfo", Missing, ""),
    ("timeout", Missing, ""),
    ("tlsextdebug", Missing, ""),
    ("trace", Missing, ""),
    ("unix", Missing, ""),
    ("use_srtp", Missing, ""),
    ("verifyCAfile", Missing, ""),
    ("verifyCApath", Missing, ""),
    ("verifyCAstore", Missing, ""),
    ("chainCAfile", Missing, ""),
    ("chainCApath", Missing, ""),
    ("chainCAstore", Missing, ""),
    ("build_chain", Missing, ""),
    ("xcert", Missing, ""),
    ("xcertform", Missing, ""),
    ("xchain", Missing, ""),
    ("xchain_build", Missing, ""),
    ("xkey", Missing, ""),
    ("xkeyform", Missing, ""),
];
const VERSIONS: [(Version, &str, &str); 4] = [
    (Version::Tls10, "TLSv1", "tls1"),
    (Version::Tls11, "TLSv1.1", "tls1_1"),
    (Version::Tls12, "TLSv1.2", "tls1_2"),
    (Version::Tls13, "TLSv1.3", "tls1_3"),
];
pub fn version(own: Version) -> &'static str {
    VERSIONS
        .iter()
        .find(|row| row.0 == own)
        .map_or("", |row| row.1)
}

/// What the options leave to agree on.
pub struct Terms {
    /// The versions, the oldest first, and none left out between them.
    pub versions: Vec<Version>,
    pub suites: Vec<u16>,
    pub groups: Vec<u16>,
    pub shares: Vec<u16>,
    pub schemes: Vec<u16>,
    /// How strong keys and signatures have to be.
    pub level: u8,
}
impl Terms {
    pub fn read(own: &Args) -> Result<Self> {
        let list = |option: &str, read: &dyn Fn(&str) -> bool| match own.text(option) {
            Some(text) if !read(&text) => Err(fault(format!(
                "Call to SSL_CONF_cmd(-{option}, {text}) failed"
            ))),
            _ => Ok(()),
        };
        let limit = |option: &str, usual: Version| -> Result<Version> {
            let known = |text: &str| VERSIONS.iter().find(|row| row.1 == text).map(|row| row.0);
            list(option, &|text| text == "None" || known(text).is_some())?;
            Ok(own
                .text(option)
                .and_then(|text| known(&text))
                .unwrap_or(usual))
        };
        let (mut older, mut level) = (None, 2);
        if let Some(text) = own.text("cipher") {
            let found = names::older_suites(text.as_bytes());
            list("cipher", &|_| found.is_some())?;
            (older, level) = found.map_or((None, 2), |own| (Some(own.0), own.1));
        }
        let mut modern = None;
        if let Some(text) = own.text("ciphersuites") {
            modern = names::modern_suites(text.as_bytes());
            list("ciphersuites", &|_| modern.is_some())?;
        }
        let (mut groups, mut shares) = (Vec::new(), Vec::new());
        for option in ["groups", "curves"] {
            if let Some(text) = own.text(option) {
                let found = names::groups(text.as_bytes());
                list(option, &|_| found.is_some())?;
                (groups, shares) = found.unwrap_or_default();
            }
        }
        let mut schemes = Vec::new();
        if let Some(text) = own.text("sigalgs") {
            let found = names::schemes(text.as_bytes());
            list("sigalgs", &|_| found.is_some())?;
            schemes = found.unwrap_or_default();
        }

        let mut alone = VERSIONS.iter().filter(|row| own.has(row.2));
        let only = alone.next().map(|row| row.0);
        if alone.next().is_some() {
            return fail("Cannot supply multiple protocol flags");
        }
        // The usual oldest one is that of the level.
        let usual = if level == 0 {
            Version::Tls10
        } else {
            Version::Tls12
        };
        let (oldest, newest) = match only {
            Some(own) => (own, own),
            None => (
                limit("min_protocol", usual)?,
                limit("max_protocol", Version::Tls13)?,
            ),
        };
        if newest < Version::Tls12 && level > 0 {
            return fail(format!(
                "{}: TLS before 1.2 needs @SECLEVEL=0 in the list of -cipher",
                own.name
            ));
        }
        let oldest = oldest.max(usual);
        let takes = |row: &&(Version, &str, &str)| match row.0 {
            Version::Tls10 => !own.has("no_tls1"),
            Version::Tls11 => !own.has("no_tls1_1"),
            Version::Tls12 => !own.has("no_tls1_2"),
            Version::Tls13 => !own.has("no_tls1_3"),
        };
        let fits = |row: &&(Version, &str, &str)| oldest <= row.0 && row.0 <= newest;
        let all = VERSIONS.iter().rev().filter(fits);
        // No version may be missing between two others.
        let all = all.skip_while(|row| !takes(row)).take_while(takes);
        let mut versions: Vec<Version> = all.map(|row| row.0).collect();
        versions.reverse();
        if versions.is_empty() {
            return fail(format!("{}: The options leave no version of TLS", own.name));
        }
        let suites = match (&modern, &older) {
            (None, None) => Vec::new(),
            _ => {
                let modern = modern.unwrap_or_else(|| names::usual(Version::Tls13));
                let older = older.unwrap_or_else(|| names::usual(Version::Tls12));
                [modern, older].concat()
            }
        };
        Ok(Self {
            versions,
            suites,
            groups,
            shares,
            schemes,
            level,
        })
    }
    pub fn oldest(&self) -> Version {
        self.versions.first().copied().unwrap_or(Version::Tls12)
    }
    pub fn newest(&self) -> Version {
        self.versions.last().copied().unwrap_or(Version::Tls13)
    }
}

/// The protocols of -alpn, which commas separate (RFC 7301).
pub fn protocols(own: &Args) -> Result<Vec<Vec<u8>>> {
    let Some(text) = own.value("alpn") else {
        return Ok(Vec::new());
    };
    let list: Vec<_> = text
        .as_encoded_bytes()
        .split(|b| *b == b',')
        .map(<[u8]>::to_vec)
        .collect();
    match list.iter().all(|own| (1..256).contains(&own.len())) {
        true => Ok(list),
        false => fail("Error parsing -alpn argument"),
    }
}

/// A certificate, its key, and what leads to its issuer. `who` is server or client.
pub fn identity(
    own: &Args,
    who: &str,
    [certificate, key, chain]: [Option<&OsStr>; 3],
) -> Result<Option<Identity>> {
    let Some(path) = certificate else {
        return Ok(None);
    };
    let pass = own.text("pass");
    let [password, _] = super::files::passwords(pass.as_deref(), None)?;
    let what = format!("{who} certificate private key");
    let private = keys::private(
        key.or(Some(path)),
        own.told_form("keyform"),
        password.as_ref(),
        &what,
    )?;
    let what = format!("{who} certificate");
    let form = own.told_form("certform");
    let mut all = vec![keys::certificate(
        Some(path),
        form,
        password.as_ref(),
        &what,
    )?];
    if let Some(path) = chain {
        let what = format!("{who} certificate chain");
        all.extend(keys::certificates(Some(path), None, None, &what)?);
    }
    match Identity::new(all, private) {
        Ok(own) => Ok(Some(own)),
        Err(IdentityError::Mismatch) => {
            fail("Private key does not match the certificate public key")
        }
        Err(e) => fail(format!("{}: {e}", own.name)),
    }
}

/// How the lines about an examination go to standard error.
#[derive(Clone, Copy)]
pub struct Talk {
    pub look: Look,
    /// Only what is wrong.
    pub quiet: bool,
    /// Whether the first thing that is wrong ends it.
    pub stops: bool,
}
/// Say what an examination found, and give the number of the last thing that is wrong.
pub fn tell(answer: &x509::Answer, talk: Talk) -> u8 {
    let mut last = 0;
    for (code, at) in &answer.events {
        if *code == 0 && talk.quiet {
            continue;
        }
        let holder = answer.chain.get(*at).or(answer.chain.last());
        let raw = holder.map_or(&[][..], |own| &own.0);
        bu_sys::eprintln!(
            "depth={at} {}",
            String::from_utf8_lossy(&trust::holder(raw, talk.look))
        );
        if *code != 0 {
            last = *code;
            bu_sys::eprintln!("verify error:num={code}:{}", x509::explain(*code));
        }
        if let Some(own) = View::read(raw) {
            match last {
                9 => bu_sys::eprintln!("notBefore={}", text::time(own.start, false)),
                10 => bu_sys::eprintln!("notAfter={}", text::time(own.end, false)),
                _ => {}
            }
        }
        if *code != 0 && talk.stops {
            break;
        }
        if !talk.quiet {
            bu_sys::eprintln!("verify return:1");
        }
    }
    last
}
/// What a number says, with "ok" for none.
pub fn verdict(code: u8) -> &'static str {
    match code {
        0 => "ok",
        code => x509::explain(code),
    }
}

/// The names that a list has for some signature schemes: those of DSA (RFC 5246 section 7.4.1.4.1),
/// which nothing here signs with, and those of ML-DSA.
const OTHERS: [(&str, u16); 7] = [
    ("DSA+SHA224", 0x302),
    ("DSA+SHA256", 0x402),
    ("DSA+SHA384", 0x502),
    ("DSA+SHA512", 0x602),
    ("id-ml-dsa-44", 0x904),
    ("id-ml-dsa-65", 0x905),
    ("id-ml-dsa-87", 0x906),
];
/// A list of schemes, two bytes for each, by the names of a key and a hash where they have some.
pub fn schemes(list: impl Iterator<Item = u16>) -> String {
    let mut out = String::new();
    for own in list {
        if !out.is_empty() {
            out.push(':');
        }
        if let Some((name, _)) = OTHERS.iter().find(|row| row.1 == own) {
            out += name;
            continue;
        }
        let mut all = names::SCHEMES.iter().filter(|row| row.1 == own);
        let first = all.next();
        let short = first
            .filter(|row| row.0.contains('+'))
            .or(all.next())
            .or(first);
        match short {
            Some(own) => out += own.0,
            None => {
                let _ = write!(out, "0x{:02X}+0x{:02X}", own >> 8, own & 255);
            }
        }
    }
    out
}
pub fn codes(raw: &[u8]) -> impl Iterator<Item = u16> + Clone + '_ {
    raw.chunks_exact(2)
        .map(|own| u16::from_be_bytes([own[0], own[1]]))
}
/// The hash of a signature, if it has one of its own, and its name in RFC 8446 section 4.2.3.
pub fn signature(scheme: u16) -> (Option<&'static str>, &'static str) {
    let name = names::SCHEMES
        .iter()
        .find(|row| row.1 == scheme)
        .map_or("", |row| row.0);
    let hash = ["sha1", "sha224", "sha256", "sha384", "sha512"];
    let shown = ["SHA1", "SHA224", "SHA256", "SHA384", "SHA512"];
    let at = hash.iter().position(|own| name.ends_with(own));
    (at.map(|at| shown[at]), name)
}
/// The line about the key exchange: its group, or the bits of a field without a name.
pub fn exchange(group: u16, field: usize) -> Option<String> {
    let key = |text: String| Some(format!("Peer Temp Key: {text}"));
    let curve = |name: &str, bits: usize| key(format!("ECDH, {name}, {bits} bits"));
    match group {
        0 if field > 0 => key(format!("DH, {field} bits")),
        0 => None,
        29 => key("X25519, 253 bits".into()),
        30 => key("X448, 448 bits".into()),
        23 => curve("prime256v1", 256),
        24 => curve("secp384r1", 384),
        25 => curve("secp521r1", 521),
        26 | 31 => curve("brainpoolP256r1", 256),
        27 | 32 => curve("brainpoolP384r1", 384),
        28 | 33 => curve("brainpoolP512r1", 512),
        0x100..=0x104 => {
            let bits = [2048, 3072, 4096, 6144, 8192][usize::from(group - 0x100)];
            key(format!("DH, {bits} bits"))
        }
        _ => {
            let name = names::GROUPS.iter().find(|row| row.1 == group)?.0;
            Some(format!("Negotiated TLS1.3 group: {name}"))
        }
    }
}
/// The key of a certificate in a few words: its kind, its curve, and its bits.
pub fn key(info: &[u8]) -> (String, usize) {
    use keys::Public;
    match Public::read(info) {
        Some(Public::Rsa(n, ..) | Public::Pss(n, ..)) => {
            let bits = keys::bits(n);
            (format!("RSA, {bits} (bit)"), bits)
        }
        Some(Public::Curve(name, _)) => {
            let (name, _, bits) = keys::curve(name);
            (format!("EC, ({name})"), bits)
        }
        Some(Public::Edwards(_, raw)) if raw.len() == 32 => ("ED25519, 256 (bit)".into(), 256),
        Some(Public::Edwards(..)) => ("ED448, 456 (bit)".into(), 456),
        Some(Public::Exchange(_)) => ("X25519, 253 (bit)".into(), 253),
        Some(Public::Longer(_)) => ("X448, 448 (bit)".into(), 448),
        Some(Public::Quantum(set, raw)) => {
            let bits = 8 * raw.len();
            (format!("{}, {bits} (bit)", set.name()), bits)
        }
        Some(Public::Field(group, _)) => {
            let (name, bits) = (super::params::kind_name(group.kind), group.bits());
            (format!("{name}, {bits} (bit)"), bits)
        }
        None => ("(unknown)".into(), 0),
    }
}
