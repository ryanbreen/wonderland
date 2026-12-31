//! The keywords of ssh_config(5), in the order in which -G shows them, with the form of their
//! values and what they are when nobody sets them.
use bu_ssh::{
    algorithms::Family,
    config::{port_number, seconds, timeout},
    tunnel::{unit, ANY},
};

/// What the values of a keyword look like.
#[derive(Clone, Copy)]
pub enum Form {
    /// yes or no.
    Flag,
    /// One of these words, each with what -G calls it.
    Choice(&'static [[&'static str; 2]]),
    /// Any word.
    Text,
    /// A word that is read again for a place on this side.
    File,
    /// All that follows the keyword.
    Rest,
    /// Several words on one line.
    Words,
    /// Up to two files.
    Files,
    /// A whole number.
    Number,
    Port,
    /// A time, with what "none" stands for.
    Time(&'static str),
    /// A list of algorithms, and what a wrong one is called.
    List(&'static Family, &'static str),
    /// The key exchanges of GSSAPI, of which none is here.
    Gssapi,
    /// Values that add up, one for each line. The word is one that stands for none.
    Many,
    /// A place that listens, and one to go to.
    Forward,
    /// Names of variables, or patterns for them.
    Send,
    Set,
    /// What only one keyword has.
    Own,
}

pub struct Row {
    pub name: &'static str,
    pub form: Form,
    /// Without one, -G shows the keyword only when it is set.
    pub usual: &'static str,
}

/// The key exchanges that a client offers, which are more than those of a server.
pub const EXCHANGE: Family = Family {
    usual: &[
        "mlkem768x25519-sha256",
        "sntrup761x25519-sha512",
        "sntrup761x25519-sha512@openssh.com",
        "curve25519-sha256",
        "curve25519-sha256@libssh.org",
        "ecdh-sha2-nistp256",
        "ecdh-sha2-nistp384",
        "ecdh-sha2-nistp521",
        "diffie-hellman-group-exchange-sha256",
        "diffie-hellman-group16-sha512",
        "diffie-hellman-group18-sha512",
        "diffie-hellman-group14-sha256",
    ],
    ..Family::EXCHANGE
};
const KEYS: Form = Form::List(&Family::KEY, "key types");
/// Those that a server accepts and a client does not name on its own.
const YES: [&str; 2] = ["yes", "true"];
const TRUE: [&str; 2] = ["true", "true"];
const NO: [&str; 2] = ["no", "false"];
const FALSE: [&str; 2] = ["false", "false"];
const fn same(word: &'static str) -> [&'static str; 2] {
    [word, word]
}
const ASK: Form = Form::Choice(&[YES, TRUE, NO, FALSE, same("ask")]);

const fn row(name: &'static str, form: Form, usual: &'static str) -> Row {
    Row { name, form, usual }
}
use Form::*;
pub const TABLE: &[Row] = &[
    row("user", Text, ""),
    row("hostname", Text, ""),
    row("port", Port, "22"),
    row(
        "addressfamily",
        Choice(&[same("any"), same("inet"), same("inet6")]),
        "any",
    ),
    row("batchmode", Flag, "no"),
    row("canonicalizefallbacklocal", Flag, "yes"),
    row(
        "canonicalizehostname",
        Choice(&[YES, TRUE, NO, FALSE, same("always")]),
        "false",
    ),
    row("checkhostip", Flag, "no"),
    row("compression", Choice(&[same("yes"), same("no")]), "no"),
    row(
        "controlmaster",
        Choice(&[
            YES,
            TRUE,
            NO,
            FALSE,
            same("auto"),
            same("ask"),
            same("autoask"),
        ]),
        "false",
    ),
    row("enablesshkeysign", Flag, "no"),
    row("clearallforwardings", Flag, "no"),
    row("exitonforwardfailure", Flag, "no"),
    row("fingerprinthash", Own, "SHA256"),
    row("forwardx11", Flag, "no"),
    row("forwardx11trusted", Flag, "yes"),
    row("gatewayports", Flag, "no"),
    row("gssapiauthentication", Flag, "no"),
    row("gssapikeyexchange", Flag, "no"),
    row("gssapidelegatecredentials", Flag, "no"),
    row("gssapitrustdns", Flag, "no"),
    row("gssapirenewalforcesrekey", Flag, "no"),
    row("gssapiclientidentity", Text, ""),
    row("gssapiserveridentity", Text, ""),
    row(
        "gssapikexalgorithms",
        Gssapi,
        "gss-group14-sha256-,gss-group16-sha512-,gss-nistp256-sha256-,\
         gss-curve25519-sha256-,gss-group14-sha1-,gss-gex-sha1-",
    ),
    row("hashknownhosts", Flag, "no"),
    row("hostbasedauthentication", Flag, "no"),
    row("identitiesonly", Flag, "no"),
    row("kbdinteractiveauthentication", Flag, "yes"),
    row("nohostauthenticationforlocalhost", Flag, "no"),
    row("passwordauthentication", Flag, "yes"),
    row("permitlocalcommand", Flag, "no"),
    row("proxyusefdpass", Flag, "no"),
    row(
        "pubkeyauthentication",
        Choice(&[YES, TRUE, NO, FALSE, same("unbound"), same("host-bound")]),
        "true",
    ),
    row(
        "requesttty",
        Choice(&[YES, TRUE, NO, FALSE, same("force"), same("auto")]),
        "auto",
    ),
    row(
        "sessiontype",
        Choice(&[same("none"), same("subsystem"), same("default")]),
        "default",
    ),
    row("stdinnull", Flag, "no"),
    row("forkafterauthentication", Flag, "no"),
    row("streamlocalbindunlink", Flag, "no"),
    row(
        "stricthostkeychecking",
        Choice(&[
            YES,
            TRUE,
            NO,
            FALSE,
            ["off", "false"],
            same("ask"),
            same("accept-new"),
        ]),
        "ask",
    ),
    row("tcpkeepalive", Flag, "yes"),
    row(
        "tunnel",
        Choice(&[
            same("ethernet"),
            same("point-to-point"),
            ["yes", "point-to-point"],
            ["true", "point-to-point"],
            NO,
            FALSE,
        ]),
        "false",
    ),
    row("verifyhostkeydns", ASK, "false"),
    row("visualhostkey", Flag, "no"),
    row("updatehostkeys", ASK, "true"),
    row("enableescapecommandline", Flag, "no"),
    row("canonicalizemaxdots", Number, "1"),
    row("connectionattempts", Number, "1"),
    row("forwardx11timeout", Time("1200"), "1200"),
    row("numberofpasswordprompts", Number, "3"),
    row("serveralivecountmax", Number, "3"),
    row("serveraliveinterval", Time("0"), "0"),
    row("requiredrsasize", Number, "1024"),
    row("obscurekeystroketiming", Own, "yes"),
    row("bindaddress", Text, ""),
    row("bindinterface", Text, ""),
    row("ciphers", List(&Family::CIPHER, "SSH2 cipher spec"), ""),
    row("controlpath", File, ""),
    row("hostkeyalgorithms", KEYS, ""),
    row("hostkeyalias", Own, ""),
    row("hostbasedacceptedalgorithms", KEYS, ""),
    row("identityagent", File, ""),
    row("ignoreunknown", Text, ""),
    row("kbdinteractivedevices", Text, ""),
    row("kexalgorithms", List(&EXCHANGE, "SSH2 KexAlgorithms"), ""),
    row(
        "casignaturealgorithms",
        List(&Family::SIGNATURE, "key types"),
        "",
    ),
    row("localcommand", Rest, ""),
    row("remotecommand", Rest, ""),
    row("loglevel", Own, "INFO"),
    row("macs", List(&Family::MAC, "SSH2 MAC spec"), ""),
    row("pkcs11provider", File, ""),
    row("securitykeyprovider", File, "internal"),
    row("preferredauthentications", Text, ""),
    row("pubkeyacceptedalgorithms", KEYS, ""),
    row("revokedhostkeys", File, ""),
    row("xauthlocation", File, "/usr/bin/xauth"),
    row("knownhostscommand", Rest, ""),
    row("tag", Text, ""),
    row("versionaddendum", Rest, ""),
    row("dynamicforward", Forward, ""),
    row("localforward", Forward, ""),
    row("remoteforward", Forward, ""),
    row("identityfile", Many, ""),
    row("canonicaldomains", Words, "none"),
    row("certificatefile", Many, ""),
    row(
        "globalknownhostsfile",
        Files,
        "/etc/ssh/ssh_known_hosts /etc/ssh/ssh_known_hosts2",
    ),
    row(
        "userknownhostsfile",
        Files,
        "~/.ssh/known_hosts ~/.ssh/known_hosts2",
    ),
    row("sendenv", Send, ""),
    row("setenv", Set, ""),
    row("logverbose", Words, "none"),
    row("channeltimeout", Words, "none"),
    row("permitremoteopen", Words, "any"),
    row("addkeystoagent", Own, "false"),
    row("forwardagent", Own, "no"),
    row("connecttimeout", Time("none"), "none"),
    row("tunneldevice", Own, "any:any"),
    row("canonicalizePermittedcnames", Words, "none"),
    row("controlpersist", Own, "no"),
    row("escapechar", Own, "~"),
    row("ipqos", Own, "ef cs1"),
    row("rekeylimit", Own, "0 0"),
    row("streamlocalbindmask", Own, "0177"),
    row("syslogfacility", Own, "USER"),
    row("proxycommand", Rest, ""),
    row("proxyjump", Own, ""),
];
/// The keys that a user has when nothing names others.
pub const IDENTITIES: [&str; 5] = [
    "~/.ssh/id_rsa",
    "~/.ssh/id_ecdsa",
    "~/.ssh/id_ecdsa_sk",
    "~/.ssh/id_ed25519",
    "~/.ssh/id_ed25519_sk",
];

/// Other names, most of them from older versions.
const OTHERS: [[&str; 2]; 11] = [
    [
        "challengeresponseauthentication",
        "kbdinteractiveauthentication",
    ],
    ["skeyauthentication", "kbdinteractiveauthentication"],
    ["tisauthentication", "kbdinteractiveauthentication"],
    ["dsaauthentication", "pubkeyauthentication"],
    ["hostbasedkeytypes", "hostbasedacceptedalgorithms"],
    ["pubkeyacceptedkeytypes", "pubkeyacceptedalgorithms"],
    ["identityfile2", "identityfile"],
    ["keepalive", "tcpkeepalive"],
    ["setuptimeout", "connecttimeout"],
    ["protocolkeepalives", "serveraliveinterval"],
    ["smartcarddevice", "pkcs11provider"],
];
/// What older versions had, and the original takes without a word.
const PAST: [&str; 9] = [
    "protocol",
    "cipher",
    "useprivilegedport",
    "useroaming",
    "fallbacktorsh",
    "globalknownhostsfile2",
    "userknownhostsfile2",
    "usersh",
    "rhostsauthentication",
];
/// The same, but the original says that it has them no more.
const GONE: [&str; 6] = [
    "rsaauthentication",
    "rhostsrsaauthentication",
    "compressionlevel",
    "afstokenpassing",
    "kerberosauthentication",
    "kerberostgtpassing",
];
pub enum Found {
    Known(&'static Row),
    Past,
    Gone,
    Unknown,
}
/// The keyword of this name, in any case.
pub fn find(name: &str) -> Found {
    let name = name.to_ascii_lowercase();
    if PAST.contains(&&*name) {
        return Found::Past;
    }
    if GONE.contains(&&*name) {
        return Found::Gone;
    }
    let other = OTHERS.iter().find(|[old, _]| *old == name);
    let name = other.map_or(&*name, |[_, new]| new);
    let row = TABLE.iter().find(|row| row.name.eq_ignore_ascii_case(name));
    row.map_or(Found::Unknown, Found::Known)
}
pub fn row_of(name: &str) -> &'static Row {
    let row = TABLE.iter().find(|row| row.name == name);
    row.expect("each name in the program is in the table")
}

fn text(bytes: &[u8]) -> String {
    bu_ssh::config::shown(bytes)
}
/// The value of one word for a keyword that has one, as -G shows it.
pub fn value(row: &Row, word: &[u8]) -> Result<Vec<u8>, String> {
    let shown = text(word);
    let lower = shown.to_ascii_lowercase();
    let unsupported = || format!("unsupported option \"{shown}\".");
    let choose = |choices: &[[&'static str; 2]]| {
        let found = choices.iter().find(|[own, _]| *own == lower);
        found.map(|[_, name]| name.as_bytes().to_vec())
    };
    Ok(match row.form {
        Flag => choose(&[same("yes"), ["true", "yes"], same("no"), ["false", "no"]])
            .ok_or_else(unsupported)?,
        Choice(choices) => choose(choices).ok_or_else(unsupported)?,
        Number => number(&shown)?.to_string().into_bytes(),
        Port => {
            let port = port(word).ok_or_else(|| format!("Bad port '{shown}'."))?;
            port.to_string().into_bytes()
        }
        Time(none) if shown == "none" => none.into(),
        Time(_) => {
            let time = seconds(word).ok_or("invalid time value.")?;
            time.to_string().into_bytes()
        }
        List(family, what) => list(family, what, word)?,
        Gssapi => {
            let known = row_of(row.name).usual;
            let list = shown.trim_start_matches(['+', '-', '^']);
            let odd = list
                .split(',')
                .find(|one| !known.split(',').any(|own| own == *one));
            if let Some(odd) = odd {
                return Err(format!(
                    "Unsupported KEX algorithm \"{odd}\"\nBad GSSAPI KexAlgorithms '{shown}'."
                ));
            }
            word.to_vec()
        }
        Own => own(row.name, word, &shown, &lower)?,
        _ => word.to_vec(),
    })
}
/// The number of a port, or that of a service.
pub fn port(word: &[u8]) -> Option<u16> {
    let digits = word.strip_prefix(b"+").unwrap_or(word);
    let known = || bu_inet::service(word, b"tcp").ok();
    match digits.iter().all(u8::is_ascii_digit) {
        true => port_number(digits),
        false => known(),
    }
}
fn number(shown: &str) -> Result<i32, String> {
    use std::num::IntErrorKind::{NegOverflow, PosOverflow};
    match shown.parse::<i32>() {
        Ok(number) if number >= 0 => Ok(number),
        Ok(_) => Err("integer value too small.".into()),
        Err(error) => Err(match error.kind() {
            PosOverflow => "integer value too large.",
            NegOverflow => "integer value too small.",
            _ => "integer value invalid.",
        }
        .into()),
    }
}
/// A list as it is used: with the algorithms that are here, the best first.
fn list(family: &Family, what: &str, word: &[u8]) -> Result<Vec<u8>, String> {
    let shown = text(word);
    if matches!(word, b"+" | b"^") {
        return Err(format!("Bad {what} '{shown}'."));
    }
    let names = family.names(word).map_err(|odd| match what {
        "SSH2 KexAlgorithms" => format!(
            "Unsupported KEX algorithm \"{}\"\nBad {what} '{shown}'.",
            text(odd)
        ),
        _ => format!("Bad {what} '{shown}'."),
    })?;
    // As in the original, - can take away all, and then there is nothing to agree on.
    let nothing = names.is_empty() && word.starts_with(b"-");
    let ours = names.into_iter().filter(|name| family.has(name.as_bytes()));
    let ours: Vec<_> = ours.collect();
    if ours.is_empty() && !nothing {
        return Err(format!("no algorithm of '{shown}' is supported"));
    }
    Ok(ours.join(",").into_bytes())
}
/// The usual value of a list.
pub fn usual_list(family: &Family) -> Vec<u8> {
    let ours = family
        .usual
        .iter()
        .filter(|name| family.has(name.as_bytes()));
    ours.copied().collect::<Vec<_>>().join(",").into_bytes()
}

const LEVELS: [[&str; 2]; 9] = [
    ["silent", "SILENT"],
    ["quiet", "SILENT"],
    ["fatal", "FATAL"],
    ["error", "ERROR"],
    ["info", "INFO"],
    ["verbose", "VERBOSE"],
    ["debug", "DEBUG"],
    ["debug1", "DEBUG"],
    ["debug2", "DEBUG2"],
];
const FACILITIES: [&str; 12] = [
    "DAEMON", "USER", "AUTH", "LOCAL0", "LOCAL1", "LOCAL2", "LOCAL3", "LOCAL4", "LOCAL5", "LOCAL6",
    "LOCAL7", "AUTHPRIV",
];
/// What the kinds of RFC 1349 were called, which the original takes as none.
const TYPES: [&str; 3] = ["lowdelay", "throughput", "reliability"];
/// The names of the kinds of traffic, with their bits in the header of IP (RFC 2474, RFC 2597,
/// RFC 3246, and RFC 8622).
pub const TRAFFIC: [(&str, u8); 23] = [
    ("af11", 0x28),
    ("af12", 0x30),
    ("af13", 0x38),
    ("af21", 0x48),
    ("af22", 0x50),
    ("af23", 0x58),
    ("af31", 0x68),
    ("af32", 0x70),
    ("af33", 0x78),
    ("af41", 0x88),
    ("af42", 0x90),
    ("af43", 0x98),
    ("cs0", 0x00),
    ("cs1", 0x20),
    ("cs2", 0x40),
    ("cs3", 0x60),
    ("cs4", 0x80),
    ("cs5", 0xa0),
    ("cs6", 0xc0),
    ("cs7", 0xe0),
    ("ef", 0xb8),
    ("le", 0x04),
    ("none", 0xff),
];
fn traffic(word: &str) -> Option<String> {
    let lower = word.to_ascii_lowercase();
    if TYPES.contains(&&*lower) {
        return Some("none".into());
    }
    if let Some((name, _)) = TRAFFIC.iter().find(|(name, _)| *name == lower) {
        return Some((*name).into());
    }
    let number = lower.parse::<u8>().ok()?;
    let named = TRAFFIC.iter().find(|(_, own)| *own == number);
    Some(match named {
        Some((name, _)) if number != 0xff => (*name).into(),
        _ => format!("0x{number:02x}"),
    })
}
/// The words of a keyword that has a form of its own.
pub fn own_words(name: &str, words: &[Vec<u8>]) -> Result<Vec<u8>, String> {
    let shown: Vec<_> = words.iter().map(|word| text(word)).collect();
    match name {
        "ipqos" => {
            let kinds: Option<Vec<_>> = shown.iter().take(2).map(|word| traffic(word)).collect();
            let odd = || shown.iter().find(|word| traffic(word).is_none());
            let kinds = kinds.ok_or_else(|| {
                let odd = odd().map_or("", |odd| odd);
                format!("Bad IPQoS value: {odd}")
            })?;
            let [first, .., last] = &kinds[..] else {
                return Ok(format!("{} {}", kinds[0], kinds[0]).into_bytes());
            };
            Ok(format!("{first} {last}").into_bytes())
        }
        "rekeylimit" => {
            let size = match &*shown[0] {
                "default" => 0,
                size => bytes(size).map_err(|why| format!("Bad number '{size}': {why}"))?,
            };
            if size != 0 && size < 16 {
                return Err("RekeyLimit too small".into());
            }
            let time = match words.get(1) {
                None => 0,
                Some(word) if word == b"none" => 0,
                Some(word) => seconds(word).ok_or("invalid time value.")?,
            };
            Ok(format!("{size} {time}").into_bytes())
        }
        "addkeystoagent" => {
            let time = |word: Option<&Vec<u8>>| {
                word.map(|word| seconds(word).ok_or("invalid time value."))
            };
            let one = shown[0].to_ascii_lowercase();
            Ok(match &*one {
                "yes" | "true" | "no" | "false" | "ask" if words.len() == 1 => {
                    let one = [YES, TRUE, NO, FALSE, same("ask")]
                        .into_iter()
                        .find(|[own, _]| *own == one);
                    one.map_or("", |[_, name]| name).into()
                }
                "confirm" => match time(words.get(1)).transpose()? {
                    Some(time) => format!("confirm {time}").into_bytes(),
                    None => b"confirm".to_vec(),
                },
                _ => match time(words.first()).transpose() {
                    Ok(Some(0)) if words.len() == 1 => b"true".to_vec(),
                    Ok(Some(time)) if words.len() == 1 => time.to_string().into_bytes(),
                    _ => return Err("unsupported option".into()),
                },
            })
        }
        _ => value(row_of(name), &words[0]),
    }
}
/// A number of bytes, with K, M, or G.
fn bytes(word: &str) -> Result<u64, &'static str> {
    const INVALID: &str = "Invalid argument";
    let (digits, unit) = match word.to_ascii_uppercase().chars().last() {
        Some('K') => (&word[..word.len() - 1], 10),
        Some('M') => (&word[..word.len() - 1], 20),
        Some('G') => (&word[..word.len() - 1], 30),
        _ => (word, 0),
    };
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return Err(INVALID);
    }
    let whole = digits.parse::<u64>().ok();
    let size = whole.and_then(|n| n.checked_mul(1 << unit));
    size.filter(|size| i64::try_from(*size).is_ok())
        .ok_or("Numerical result out of range")
}
fn own(name: &str, word: &[u8], shown: &str, lower: &str) -> Result<Vec<u8>, String> {
    let known = |list: &[&'static str]| {
        list.iter()
            .find(|own| own.to_ascii_lowercase() == lower)
            .copied()
    };
    Ok(match name {
        "fingerprinthash" => known(&["MD5", "SHA1", "SHA256", "SHA384", "SHA512"])
            .ok_or_else(|| format!("Invalid hash algorithm \"{shown}\"."))?
            .into(),
        "loglevel" => {
            let found = LEVELS.iter().find(|[own, _]| *own == lower);
            let found = found.map(|[_, name]| *name);
            let found = found.or((lower == "debug3").then_some("DEBUG3"));
            found
                .ok_or_else(|| format!("unsupported log level '{shown}'"))?
                .into()
        }
        "syslogfacility" => known(&FACILITIES)
            .ok_or_else(|| format!("unsupported log facility '{shown}'"))?
            .into(),
        "obscurekeystroketiming" => match lower {
            "yes" | "true" => "yes".into(),
            "no" | "false" => "no".into(),
            _ => {
                let bad = || format!("unsupported argument \"{shown}\"");
                let time = shown.strip_prefix("interval:").ok_or_else(bad)?;
                let time = time
                    .parse::<u32>()
                    .ok()
                    .filter(|time| (1..=1000).contains(time));
                match time.ok_or_else(bad)? {
                    crate::veil::USUAL => "yes".into(),
                    time => time.to_string().into_bytes(),
                }
            }
        },
        "hostkeyalias" => lower.into(),
        "forwardagent" => match lower {
            "yes" | "true" => "yes".into(),
            "no" | "false" => "no".into(),
            _ => word.to_vec(),
        },
        "tunneldevice" => tunnel(shown).ok_or("Bad tun device.")?.into_bytes(),
        "controlpersist" => match lower {
            "yes" | "true" => "yes".into(),
            "no" | "false" => "no".into(),
            _ => {
                let time = seconds(word).ok_or("Bad ControlPersist argument.")?;
                match time {
                    0 => "yes".into(),
                    time => time.to_string().into_bytes(),
                }
            }
        },
        "escapechar" => escape(word).ok_or("Bad escape character.")?,
        "streamlocalbindmask" => {
            let mask = u32::from_str_radix(shown, 8)
                .ok()
                .filter(|mask| *mask <= 0o777);
            let mask = mask.ok_or("Bad mask.")?;
            format!("0{mask:o}").into_bytes()
        }
        _ => word.to_vec(),
    })
}
/// A key as -G shows it: ^X, a letter, or none.
pub fn escape(word: &[u8]) -> Option<Vec<u8>> {
    match word {
        b"none" => Some(b"none".to_vec()),
        [b'^', key] if key.is_ascii_graphic() => {
            let key = key & 31;
            Some(shown_key(key))
        }
        [key] => Some(shown_key(*key)),
        _ => None,
    }
}
fn shown_key(key: u8) -> Vec<u8> {
    match key {
        0..=31 => vec![b'\\', b'^', key + 64],
        127 => b"\\^?".to_vec(),
        _ => vec![key],
    }
}
/// The key of a value that `escape` made.
pub fn key_of(shown: &[u8]) -> Option<u8> {
    match shown {
        b"none" => None,
        [b'\\', b'^', b'?'] => Some(127),
        [b'\\', b'^', key] => Some(key - 64),
        [key, ..] => Some(*key),
        [] => None,
    }
}
/// The number of the device here and there, of a value that is one.
pub fn devices(value: &[u8]) -> (u32, u32) {
    let mut both = value.split(|b| *b == b':');
    let mut next = || both.next().and_then(unit).unwrap_or(ANY);
    (next(), next())
}
/// The numbers of two devices for a tunnel.
pub fn tunnel(shown: &str) -> Option<String> {
    let one = |word: &str| match word {
        "any" => Some("any".to_string()),
        _ => {
            let number = word
                .parse::<u32>()
                .ok()
                .filter(|n| *n < i32::MAX as u32 - 1);
            number.map(|number| number.to_string())
        }
    };
    Some(match shown.split_once(':') {
        Some((own, other)) => format!("{}:{}", one(own)?, one(other)?),
        None => format!("{}:any", one(shown)?),
    })
}
/// Check the words of a keyword that has several on one line.
pub fn check_words(name: &str, words: &[Vec<u8>]) -> Result<(), String> {
    for word in words {
        let shown = text(word);
        let alone = |word| words.len() == 1 && shown == word;
        let none = alone("none") || (name == "permitremoteopen" && alone("any"));
        match name {
            "channeltimeout" if !none && timeout(word).is_none() => {
                return Err(format!("invalid channel timeout {shown}"));
            }
            "canonicalizePermittedcnames" if !none && !shown.contains(':') && shown != "*" => {
                return Err(format!("Invalid permitted CNAME \"{shown}\""));
            }
            "canonicaldomains" if !none => {
                let shown = shown.to_ascii_lowercase();
                let odd = |b: char| !b.is_ascii_alphanumeric() && b != '_';
                let bad = |why| Err(format!("domain name \"{shown}\" {why}"));
                if shown.starts_with(odd) {
                    return bad("starts with invalid character");
                }
                if shown.contains(|b| odd(b) && !matches!(b, '-' | '.')) {
                    return bad("contains invalid characters");
                }
            }
            "permitremoteopen" if !none => {
                let (host, port) = shown
                    .rsplit_once(':')
                    .ok_or("missing port in permitremoteopen")?;
                if host.is_empty() {
                    return Err("missing host in permitremoteopen".into());
                }
                if port != "*" && self::port(port.as_bytes()).is_none() {
                    return Err("bad port number in permitremoteopen".into());
                }
            }
            _ => {}
        }
    }
    Ok(())
}
