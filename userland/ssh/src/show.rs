//! -G and -Q: the settings for a host, and the names of what is here.
use crate::{
    keywords::{Form, EXCHANGE, TABLE},
    options::Plan,
    place::Way,
};
use bu_ssh::{algorithms::Family, certificate, ticket};

/// The settings as lines of ssh_config(5), in the order of the original.
pub fn settings(plan: &Plan) -> Vec<u8> {
    let mut out = Vec::new();
    let mut line = |name: &str, value: &[u8]| {
        out.extend([name.as_bytes(), b" ", value, b"\n"].concat());
    };
    line("host", &plan.facts.host);
    for row in TABLE {
        let way = match row.name {
            "dynamicforward" => Some(Way::Dynamic),
            "localforward" => Some(Way::Local),
            "remoteforward" => Some(Way::Remote),
            _ => None,
        };
        if let Some(way) = way {
            let all = plan.settings.forwards.iter();
            for forward in all.filter(|forward| forward.way == way) {
                let (name, value) = forward.shown();
                line(name, &value);
            }
            continue;
        }
        let all = plan.settings.all(row.name);
        let none = matches!(
            row.name,
            "proxycommand"
                | "proxyjump"
                | "controlpath"
                | "remotecommand"
                | "localcommand"
                | "knownhostscommand"
                | "pkcs11provider"
                | "securitykeyprovider"
                | "revokedhostkeys"
        );
        match row.form {
            Form::Many | Form::Send | Form::Set => all.iter().for_each(|one| line(row.name, one)),
            _ if none && all.iter().any(|one| one == b"none") => {}
            _ if !all.is_empty() => line(row.name, &all.join(&b" "[..])),
            _ if row.usual.is_empty() => {}
            _ => line(row.name, row.usual.as_bytes()),
        }
    }
    out
}

/// The names of one kind of algorithm, or the kinds themselves.
pub fn names(query: &[u8]) -> Option<Vec<&'static str>> {
    let query = String::from_utf8_lossy(query).to_ascii_lowercase();
    let family = |family: &Family| -> Vec<&'static str> {
        let own = family
            .known
            .iter()
            .filter(|name| family.has(name.as_bytes()));
        own.copied().collect()
    };
    let keys = |plain: bool, marked: bool| -> Vec<&'static str> {
        let known = Family::KEY.known.iter().copied();
        let own = known.filter(|name| {
            // The names of keys, and not those that only signatures of RSA have.
            let own = Family::KEY.has(name.as_bytes()) && !name.starts_with("rsa-");
            let is_marked = name.ends_with(certificate::MARK);
            (own || name.starts_with("ssh-rsa")) && (if is_marked { marked } else { plain })
        });
        own.collect()
    };
    Some(match &*query {
        "cipher" | "ciphers" => family(&Family::CIPHER),
        "cipher-auth" => {
            let whole = |name: &&str| name.contains("gcm") || name.contains("poly1305");
            family(&Family::CIPHER).into_iter().filter(whole).collect()
        }
        "mac" | "macs" => family(&Family::MAC),
        "kex" | "kexalgorithms" => family(&EXCHANGE),
        "key" => keys(true, true),
        "key-cert" => keys(false, true),
        "key-plain" => keys(true, false),
        "key-sig"
        | "pubkeyacceptedalgorithms"
        | "pubkeyacceptedkeytypes"
        | "hostkeyalgorithms"
        | "hostbasedacceptedalgorithms"
        | "hostbasedkeytypes" => family(&Family::KEY),
        "sig" | "key-ca-sign" | "casignaturealgorithms" => family(&Family::SIGNATURE),
        "kex-gss" => ticket::known().collect(),
        "compression" => vec!["none", "zlib@openssh.com"],
        "protocol-version" => vec!["2"],
        "help" => vec![
            "cipher",
            "cipher-auth",
            "compression",
            "kex",
            "kex-gss",
            "key",
            "key-cert",
            "key-plain",
            "key-sig",
            "mac",
            "protocol-version",
            "sig",
        ],
        _ => return None,
    })
}
