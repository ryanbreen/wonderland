//! The URLs that the user gives: their parts as typed, and what is wrong with
//! them.
use super::{message, split, Error, Options, Result};
use bu_http::url::{Scheme, Url};

/// What this curl transfers with, and the port of each. IPFS goes through a
/// gateway over HTTP.
pub(crate) const SCHEMES: [(&str, u16); 18] = [
    ("dict", 2628),
    ("file", 0),
    ("ftp", 21),
    ("ftps", 990),
    ("gopher", 70),
    ("gophers", 70),
    ("http", 80),
    ("https", 443),
    ("imap", 143),
    ("imaps", 993),
    ("pop3", 110),
    ("pop3s", 995),
    ("smtp", 25),
    ("smtps", 465),
    ("telnet", 23),
    ("tftp", 69),
    ("ws", 80),
    ("wss", 443),
];
/// The names of servers that tell their protocol.
const GUESSES: [&str; 6] = ["dict", "ftp", "imap", "ldap", "pop3", "smtp"];

/// A protocol that this curl has, by its name.
pub(crate) fn known(name: &[u8]) -> Option<(&'static str, u16)> {
    let own = |known: &&(&str, u16)| known.0.as_bytes() == name;
    SCHEMES.iter().find(own).copied()
}

/// A URL in pieces, each as typed but for the scheme.
#[derive(Clone, Default, Debug, PartialEq)]
pub(crate) struct Parts {
    pub(crate) scheme: Vec<u8>,
    pub(crate) login: Option<Vec<u8>>,
    /// With the brackets of an IPv6 address, but without its zone.
    pub(crate) host: Vec<u8>,
    pub(crate) zone: Option<Vec<u8>>,
    pub(crate) port: Option<Vec<u8>>,
    pub(crate) path: Vec<u8>,
    pub(crate) query: Option<Vec<u8>>,
    pub(crate) fragment: Option<Vec<u8>>,
}

/// The scheme in small letters, and what follows it and its slashes.
fn scheme(text: &[u8]) -> Option<(Vec<u8>, &[u8])> {
    let end = text.iter().position(|b| *b == b':')?;
    let name = text[..end].to_ascii_lowercase();
    let fits = |b: &u8| b.is_ascii_alphanumeric() || b"+-.".contains(b);
    if !name.first()?.is_ascii_alphabetic() || !name.iter().all(fits) {
        return None;
    }
    let mut rest = &text[end + 1..];
    let least: &[u8] = if known(&name).is_some() { b"/" } else { b"//" };
    if !rest.starts_with(least) {
        return None;
    }
    // Browsers take one slash or three for two, and so does the reference.
    let most = if name == b"file" { 2 } else { 3 };
    for _ in 0..most {
        rest = rest.strip_prefix(b"/").unwrap_or(rest);
    }
    Some((name, rest))
}

impl Parts {
    pub(crate) fn read(opts: Option<&Options>, text: &[u8]) -> Self {
        let mut parts = Self::default();
        let found = scheme(text);
        let rest = found.as_ref().map_or(text, |(_, rest)| rest);
        let end = rest.iter().position(|b| b"/?#".contains(b));
        let (mut place, tail) = rest.split_at(end.unwrap_or(rest.len()));
        if let Some(at) = place.iter().rposition(|b| *b == b'@') {
            parts.login = Some(place[..at].to_vec());
            place = &place[at + 1..];
        }
        let close = place.iter().position(|b| *b == b']');
        let name = close.map_or_else(|| split(place, b':').0, |at| &place[..=at]);
        parts.host = name.to_vec();
        parts.port = place[name.len()..].strip_prefix(b":").map(<[u8]>::to_vec);
        if let Some(inner) = name.strip_prefix(b"[").and_then(|n| n.strip_suffix(b"]")) {
            let (host, zone) = split(inner, b'%');
            if inner.contains(&b'%') {
                parts.host = [b"[", host, b"]"].concat();
                parts.zone = Some(zone.strip_prefix(b"25").unwrap_or(zone).to_vec());
            }
        }
        let (tail, fragment) = split(tail, b'#');
        parts.fragment = Some(fragment.to_vec()).filter(|f| !f.is_empty());
        let (path, query) = split(tail, b'?');
        parts.path = path.to_vec();
        parts.query = tail.contains(&b'?').then(|| query.to_vec());
        parts.scheme = match found {
            Some((name, _)) => name,
            None => {
                let named = opts.and_then(|opts| opts.get("proto-default"));
                let guess = GUESSES.iter().find(|guess| {
                    let rest = name.get(guess.len()..).unwrap_or_default();
                    starts(name, guess.as_bytes()) && rest.starts_with(b".")
                });
                named
                    .unwrap_or(guess.unwrap_or(&"http").as_bytes())
                    .to_vec()
            }
        };
        parts
    }
    /// The port of the URL or of its scheme.
    pub(crate) fn number(&self) -> Option<u16> {
        match &self.port {
            Some(port) if !port.is_empty() => std::str::from_utf8(port).ok()?.parse().ok(),
            _ => known(&self.scheme)
                .map(|(_, port)| port)
                .filter(|port| *port > 0),
        }
    }
    /// The URL with another path and query, for %{url_effective}.
    pub(crate) fn whole(&self, target: &[u8]) -> Vec<u8> {
        let mut out = [&self.scheme[..], b"://"].concat();
        if let Some(login) = &self.login {
            out.extend(login);
            out.push(b'@');
        }
        out.extend(&self.host);
        if self.port.as_ref().is_some_and(|port| !port.is_empty()) {
            out.extend(format!(":{}", self.number().unwrap_or(0)).bytes());
        }
        out.extend(target);
        if let Some(fragment) = &self.fragment {
            out.push(b'#');
            out.extend(fragment);
        }
        out
    }
}
fn starts(text: &[u8], start: &[u8]) -> bool {
    text.get(..start.len())
        .is_some_and(|text| text.eq_ignore_ascii_case(start))
}

/// Check a URL and read it.
pub(crate) fn read(opts: &Options, text: &[u8]) -> Result<(Parts, Url)> {
    const MALFORMED: Error = (3, "URL rejected: Malformed input to a URL function");
    const HOST: Error = (3, "URL rejected: Bad hostname");
    if text.iter().any(|b| *b <= b' ' || *b == 127) {
        return Err(MALFORMED);
    }
    let parts = Parts::read(Some(opts), text);
    let name = String::from_utf8_lossy(&parts.scheme);
    if known(&parts.scheme).is_none() {
        return Err(message(1, format!("Protocol \"{name}\" not supported")));
    }
    if parts.host.is_empty() {
        return Err((3, "URL rejected: No host part in the URL"));
    }
    if parts.port.as_ref().is_some_and(|port| !port.is_empty()) && parts.number().is_none() {
        let text = "URL rejected: Port number was not a decimal number between 0 and 65535";
        return Err((3, text));
    }
    if parts
        .login
        .as_ref()
        .is_some_and(|login| login.contains(&b'@'))
    {
        return Err(HOST);
    }
    let path = if parts.path.is_empty() {
        &b"/"[..]
    } else {
        &parts.path
    };
    let query = parts.query.as_ref();
    let query = query.map_or(Vec::new(), |query| [b"?", &query[..]].concat());
    let zone = parts.zone.as_ref();
    let host = match (zone, parts.host.strip_suffix(b"]")) {
        (Some(zone), Some(open)) => [open, b"%25", zone, b"]"].concat(),
        _ => parts.host.clone(),
    };
    let port = parts.port.as_ref().filter(|port| !port.is_empty());
    let port = port.map_or(String::new(), |_| {
        format!(":{}", parts.number().unwrap_or(0))
    });
    // The other protocols have URLs of the same form as FTP does.
    let kind: &[u8] = match &parts.scheme[..] {
        own @ (b"http" | b"https") => own,
        _ => b"ftp",
    };
    let text = [kind, b"://", &host, port.as_bytes(), path, &query].concat();
    let mut url = Url::parse_typed(&text).map_err(|_| HOST)?;
    if opts.has("path-as-is") {
        url.target = bu_http::url::typed(&[path, &query].concat());
    }
    url.login = parts.login.clone();
    url.port = parts.number().unwrap_or(url.port);
    Ok((parts, url))
}

/// The scheme of a reference that names one.
pub(crate) fn absolute(text: &[u8]) -> Option<Vec<u8>> {
    let mark = text.windows(3).position(|w| w == b"://")?;
    scheme(text)
        .map(|(name, _)| name)
        .filter(|name| name.len() == mark)
}

/// Whether a protocol takes mails.
pub(crate) fn mail(scheme: &[u8]) -> bool {
    matches!(scheme, b"imap" | b"imaps" | b"smtp" | b"smtps")
}

/// The word for a scheme.
pub(crate) fn word(scheme: Scheme) -> &'static str {
    match scheme {
        Scheme::Http => "http",
        Scheme::Https => "https",
        Scheme::Ftp => "ftp",
        Scheme::Ftps => "ftps",
    }
}

/// What the gateway of --ipfs-gateway gives for an ipfs:// or ipns:// URL.
pub(crate) fn gateway(opts: &Options, text: &[u8]) -> Result<Option<Vec<u8>>> {
    let kind: &[u8] = if starts(text, b"ipfs://") {
        b"ipfs"
    } else if starts(text, b"ipns://") {
        b"ipns"
    } else {
        return Ok(None);
    };
    let rest = &text[7..];
    let own = opts.get("ipfs-gateway").map(<[u8]>::to_vec);
    let own = own.or_else(|| {
        let set = std::env::var_os("IPFS_GATEWAY")?;
        Some(std::os::unix::ffi::OsStringExt::into_vec(set))
    });
    let file = || {
        let home = match std::env::var_os("IPFS_PATH") {
            Some(path) => std::path::PathBuf::from(path),
            None => std::path::PathBuf::from(std::env::var_os("HOME")?).join(".ipfs"),
        };
        let text = std::fs::read(home.join("gateway")).ok()?;
        Some(split(&text, b'\n').0.trim_ascii().to_vec())
    };
    let Some(base) = own.or_else(file).filter(|base| !base.is_empty()) else {
        super::console::detail("IPFS automatic gateway detection failed");
        super::console::hint();
        return Err((37, ""));
    };
    if rest.is_empty() {
        return Err((3, "URL rejected: No host part in the URL"));
    }
    let base = base.strip_suffix(b"/").unwrap_or(&base);
    Ok(Some([base, b"/", kind, b"/", rest].concat()))
}

#[test]
fn pieces() {
    let shown = |text: &str| {
        let p = Parts::read(None, text.as_bytes());
        let text = |b: &[u8]| String::from_utf8(b.to_vec()).unwrap();
        let maybe = |b: Option<Vec<u8>>| b.map_or("-".into(), |b| text(&b));
        [
            text(&p.scheme),
            maybe(p.login.clone()),
            text(&p.host),
            maybe(p.zone.clone()),
            p.number().map_or("-".into(), |n| n.to_string()),
            text(&p.path),
            maybe(p.query.clone()),
            maybe(p.fragment.clone()),
        ]
        .join(" ")
    };
    for (text, want) in [
        ("h", "http - h - 80  - -"),
        ("ftp.h:1/a?b#c", "ftp - ftp.h - 1 /a b c"),
        ("HTTPS://u:p@H/?", "https u:p H - 443 /  -"),
        ("http:/h/a", "http - h - 80 /a - -"),
        ("http:///h", "http - h - 80  - -"),
        ("h:80/a://b", "http - h - 80 /a://b - -"),
        ("http://[fe80::1%25en0]:8/", "http - [fe80::1] en0 8 / - -"),
        ("file:///a/b", "file -  - - /a/b - -"),
    ] {
        assert_eq!(shown(text), want, "{text}");
    }
    let opts = super::options::sample(&[]);
    for (text, want) in [
        ("http://a b/", "Malformed"),
        ("http://", "No host"),
        ("http://a:b/", "Port"),
        ("http://a:99999/", "Port"),
        ("http://a@b@c/", "Bad hostname"),
        ("ldap://h/", "\"ldap\" not supported"),
    ] {
        let Err((_, error)) = read(&opts, text.as_bytes()) else {
            panic!("{text}")
        };
        assert!(error.contains(want), "{error}");
    }
}
