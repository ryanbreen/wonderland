//! The URLs that the user gives: their parts as typed, and what is wrong with
//! them.
use super::{message, split, Error, Options, Result};
use bu_http::url::{Scheme, Url};
use std::net::{Ipv4Addr, Ipv6Addr};

const HOST: Error = (3, "URL rejected: Bad hostname");
const PORT: Error = (
    3,
    "URL rejected: Port number was not a decimal number between 0 and 65535",
);
/// The most bytes of a URL, as in the reference.
const MOST: usize = 8_000_000;

/// What this curl transfers with, and the port of each. IPFS goes through a
/// gateway over HTTP.
pub(crate) const SCHEMES: [(&str, u16); 28] = [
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
    ("ldap", 389),
    ("ldaps", 636),
    ("mqtt", 1883),
    ("pop3", 110),
    ("pop3s", 995),
    ("rtmp", 1935),
    ("rtmps", 443),
    ("rtsp", 554),
    ("scp", 22),
    ("sftp", 22),
    ("smb", 445),
    ("smbs", 445),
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
    let name = absolute(text)?;
    let mut rest = &text[name.len() + 1..];
    if !rest.starts_with(b"/") {
        return None;
    }
    // A file needs no place, which would come after two slashes.
    if name == b"file" && !rest.starts_with(b"//") {
        return Some((name, rest));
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
        parts.port = match &place[name.len()..] {
            [] => None,
            [b':', port @ ..] => Some(port.to_vec()),
            // What else is behind the brackets of an address is no port. A digit there would
            // be one without the bracket.
            other => Some([b"]", other].concat()),
        };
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
    /// Check the place, and give the host the form that counts.
    pub(crate) fn check(&mut self) -> Result<()> {
        if self.host.is_empty() {
            return Err((3, "URL rejected: No host part in the URL"));
        }
        if self.host.starts_with(b"[") && named(&self.host).is_none() {
            return Err((3, "URL rejected: Bad IPv6 address"));
        }
        if self.port.as_ref().is_some_and(|port| !port.is_empty()) && self.number().is_none() {
            return Err(PORT);
        }
        if self
            .login
            .as_ref()
            .is_some_and(|login| login.contains(&b'@'))
        {
            return Err(HOST);
        }
        self.host = named(&self.host).ok_or(HOST)?;
        Ok(())
    }
    /// The port of the URL or of its scheme.
    pub(crate) fn number(&self) -> Option<u16> {
        match &self.port {
            Some(port) if !port.is_empty() => {
                let digits = port.iter().all(u8::is_ascii_digit);
                let port = std::str::from_utf8(port).ok().filter(|_| digits);
                port?.parse().ok()
            }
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
        match (&self.zone, self.host.strip_suffix(b"]")) {
            (Some(zone), Some(open)) => out.extend([open, b"%25", zone, b"]"].concat()),
            _ => out.extend(&self.host),
        }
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

/// A host as it counts and as messages show it: without escapes, and with an address in
/// its usual form.
fn named(host: &[u8]) -> Option<Vec<u8>> {
    let shorter = |text: String| Some(text.into_bytes()).filter(|text| text.len() < host.len());
    if let Some(inner) = host.strip_prefix(b"[").and_then(|n| n.strip_suffix(b"]")) {
        let address: Ipv6Addr = std::str::from_utf8(inner).ok()?.parse().ok()?;
        return shorter(format!("[{address}]")).or_else(|| Some(host.to_vec()));
    }
    let escapes = host.iter().filter(|b| **b == b'%').count();
    let whole = |w: &&[u8]| w[0] == b'%' && w[1..].iter().all(u8::is_ascii_hexdigit);
    if host.windows(3).filter(whole).count() != escapes {
        return None;
    }
    let name = bu_http::url::decode(host);
    let bad = |b: &u8| b.is_ascii_control() || b" /:#?!@{}[]\\$'\"^`*<>=;,+&()%".contains(b);
    if name.iter().any(bad) {
        return None;
    }
    Some(address(&name).map_or(name, |ip| ip.to_string().into()))
}
/// A host as DNS has it.
pub(crate) fn spelled(host: &[u8]) -> Option<Vec<u8>> {
    bu_http::idn::ascii(&named(host)?)
}
/// An IPv4 address of one to four numbers, each of which can be octal or hexadecimal, as
/// inet_aton(3) reads it. The last number has all the bytes that are left.
fn address(name: &[u8]) -> Option<Ipv4Addr> {
    let number = |text: &str| match text.strip_prefix("0x").or(text.strip_prefix("0X")) {
        Some(digits) => u32::from_str_radix(digits, 16).ok(),
        None if text.len() > 1 && text.starts_with('0') => u32::from_str_radix(text, 8).ok(),
        None => text.parse().ok(),
    };
    let parts = std::str::from_utf8(name).ok()?.split('.').map(number);
    let mut parts = parts.collect::<Option<Vec<u32>>>()?;
    let last = parts.pop().filter(|_| parts.len() < 4)?;
    let left = 32 - 8 * parts.len() as u32;
    if parts.iter().any(|part| *part > 255) || u64::from(last) >> left != 0 {
        return None;
    }
    let first = (0..).zip(&parts).map(|(at, part)| part << (24 - 8 * at));
    Some(first.fold(last, |all, part| all | part).into())
}
/// The scheme and the rest of where a redirect leads, if it names one.
pub(crate) fn beginning(text: &[u8]) -> Result<Option<(Vec<u8>, &[u8])>> {
    let found = scheme(text);
    let bad = found
        .as_ref()
        .map_or(absolute(text).is_some(), |(_, rest)| rest.starts_with(b"/"));
    if bad {
        let text = "The redirect target URL could not be parsed: Unsupported number of slashes following scheme";
        return Err((3, text));
    }
    Ok(found)
}
/// Where a redirect leads. It keeps the characters that a request can have, and a space
/// in a query becomes a plus sign, as in a form.
pub(crate) fn onward(from: &Url, text: &[u8]) -> Result<Url> {
    let found = beginning(text)?;
    let text = match found {
        Some((name, rest)) => plain(&[&name, &b"://"[..], rest].concat()),
        None => text.to_vec(),
    };
    let mut next = from
        .resolve_typed(&coded(text.trim_ascii()))
        .map_err(|_| MALFORMED)?;
    if next.target.iter().position(|b| *b == b'?') == Some(next.target.len() - 1) {
        next.target.pop();
    }
    Ok(next)
}
/// The bytes of a Location as a URL has them.
pub(crate) fn coded(text: &[u8]) -> Vec<u8> {
    let mut query = false;
    let mut out = Vec::new();
    for &byte in text {
        query |= byte == b'?';
        match byte {
            b' ' if query => out.push(b'+'),
            _ if byte.is_ascii_graphic() => out.push(byte),
            _ => out.extend(format!("%{byte:02x}").bytes()),
        }
    }
    out
}
/// A URL with the name of its host as DNS has it.
pub(crate) fn plain(text: &[u8]) -> Vec<u8> {
    let mut parts = Parts::read(None, text);
    let host = spelled(&parts.host);
    match host.filter(|host| scheme(text).is_some() && *host != parts.host) {
        Some(host) => {
            parts.host = host;
            let query = parts.query.as_ref();
            let query = query.map_or(Vec::new(), |query| [b"?", &query[..]].concat());
            parts.whole(&[&parts.path[..], &query].concat())
        }
        None => text.to_vec(),
    }
}

const MALFORMED: Error = (3, "URL rejected: Malformed input to a URL function");
const LETTERS: Error = (3, "URL using bad/illegal format or missing URL");
/// Check a URL that something has to join, or that gives a file its name. `named` tells of a
/// file at either end. When it cannot be read, the command ends, as the reference does.
pub(crate) fn fits(opts: &Options, text: &[u8], named: bool) -> Result<()> {
    let query = opts.query.is_some() || opts.has("get") && opts.data.is_some();
    let local = Parts::read(Some(opts), text).scheme == b"file";
    match read(opts, text) {
        Err((3, _)) if (named || query) && !local => Err(LETTERS),
        _ => Ok(()),
    }
}

/// Check a URL and read it.
pub(crate) fn read(opts: &Options, text: &[u8]) -> Result<(Parts, Url)> {
    if text.iter().any(|b| *b <= b' ' || *b == 127) {
        return Err(MALFORMED);
    }
    if text.len() > MOST {
        return Err((3, "URL rejected: Longer than 8 MB"));
    }
    let found = scheme(text);
    if found
        .as_ref()
        .is_some_and(|(name, rest)| name != b"file" && rest.starts_with(b"/"))
    {
        return Err((
            3,
            "URL rejected: Unsupported number of slashes following scheme",
        ));
    }
    let mut parts = Parts::read(Some(opts), text);
    // Without a scheme, what comes before a colon alone was perhaps to be one.
    if found.is_none() && parts.port.as_ref().is_some_and(Vec::is_empty) {
        return Err(PORT);
    }
    let name = String::from_utf8_lossy(&parts.scheme);
    if known(&parts.scheme).is_none() {
        return Err(message(1, format!("Protocol \"{name}\" not supported")));
    }
    parts.check()?;
    let place = bu_http::idn::ascii(&parts.host).ok_or(LETTERS)?;
    let path = if parts.path.is_empty() {
        &b"/"[..]
    } else {
        &parts.path
    };
    // As in the reference, a query of nothing goes, and its mark with it.
    let query = parts.query.as_ref().filter(|query| !query.is_empty());
    let query = query.map_or(Vec::new(), |query| [b"?", &query[..]].concat());
    let zone = parts.zone.as_ref();
    let host = match (zone, place.strip_suffix(b"]")) {
        (Some(zone), Some(open)) => [open, b"%25", zone, b"]"].concat(),
        _ => place,
    };
    // Nothing listens at port 0, which only the attempt tells.
    let port = parts.port.as_ref().filter(|port| !port.is_empty());
    let port = port.and_then(|_| parts.number()).filter(|port| *port > 0);
    let port = port.map_or(String::new(), |port| format!(":{port}"));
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
    if url.port == 0 && parts.port.is_some() {
        // A proxy hears of it.
        url.authority.extend(b":0");
    }
    Ok((parts, url))
}

/// The name of a file as one part of a path. Whatever has a meaning in a URL, such as
/// "#", is an escape, so that the name comes back whole (RFC 3986 section 2.3).
fn component(name: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    for &byte in name {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            out.push(byte);
        } else {
            // The reference writes these in small letters.
            out.extend(format!("%{byte:02x}").bytes());
        }
    }
    out
}

/// The URL of a transfer, with what an IPFS gateway, -T, -G, and --url-query make of
/// it. One that they leave alone stays as typed.
pub(crate) fn complete(opts: &Options, text: &[u8], upload: Option<&[u8]>) -> Result<Vec<u8>> {
    let through = gateway(opts, text)?;
    let text = through.as_deref().unwrap_or(text);
    let get = opts.has("get");
    let data = opts.data.as_deref().filter(|_| get);
    let add = data.or(opts.query.as_ref());
    let named = upload.filter(|name| !matches!(*name, b"-" | b"."));
    let mut parts = Parts::read(Some(opts), text);
    parts.query = parts.query.filter(|query| !query.is_empty());
    let named = named.filter(|_| {
        let path = &parts.path;
        parts.query.is_none() && (path.is_empty() || path.ends_with(b"/"))
    });
    if add.is_none() && named.is_none() {
        return Ok(text.to_vec());
    }
    let mut target = match &parts.scheme[..] {
        b"file" => local(opts, &mut parts)?,
        _ => read(opts, text)?.1.target,
    };
    if parts.query.is_none() {
        target = split(&target, b'?').0.to_vec();
        // -T to a URL that ends in a slash names the remote file after the local one,
        // unless there is a query.
        if let Some(name) = named.filter(|_| target.ends_with(b"/")) {
            let base = name.rsplit(|b| *b == b'/').next().unwrap_or(name);
            target.extend(component(base));
        }
    }
    if let Some(add) = add.filter(|add| !add.is_empty()) {
        target.push(if parts.query.is_some() { b'&' } else { b'?' });
        let mut add = add.clone();
        if get {
            super::transfer::lower_escapes(&mut add);
        }
        target.extend(add);
    }
    Ok(parts.whole(&target))
}

/// The path and the query of a URL of a file, which is on this computer and so needs no
/// other part.
pub(crate) fn local(opts: &Options, parts: &mut Parts) -> Result<Vec<u8>> {
    let host = std::mem::take(&mut parts.host).to_ascii_lowercase();
    let more = parts.login.is_some() || parts.port.is_some() || parts.path.is_empty();
    if more || !matches!(&host[..], b"" | b"localhost" | b"127.0.0.1") {
        return Err((3, "URL rejected: Bad file:// URL"));
    }
    let query = parts.query.as_ref();
    let query = query.map_or(Vec::new(), |query| [b"?", &query[..]].concat());
    let text = [b"http://h", &parts.path[..], &query].concat();
    Ok(read(opts, &text)?.1.target)
}

/// The scheme of a reference that names one.
pub(crate) fn absolute(text: &[u8]) -> Option<Vec<u8>> {
    let mark = text.iter().position(|b| *b == b':')?;
    let fits = |b: &u8| b.is_ascii_alphanumeric() || b"+-.".contains(b);
    let name = &text[..mark];
    let named = name.first()?.is_ascii_alphabetic() && name.iter().all(fits);
    named.then(|| name.to_ascii_lowercase())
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
fn hosts() {
    let form = |text: &str| {
        let host = named(text.as_bytes())?;
        Some(String::from_utf8(host).unwrap())
    };
    for (text, want) in [
        ("H.test", "H.test"),
        ("h%41%2dx", "hA-x"),
        ("127.1", "127.0.0.1"),
        ("0x7f.0.0.1", "127.0.0.1"),
        ("%32130706433", "127.0.0.1"),
        ("0177.0.258", "127.0.1.2"),
        ("256.1.1.1", "256.1.1.1"),
        ("08.1.1.1", "08.1.1.1"),
        ("1.2.3.4.5", "1.2.3.4.5"),
        ("4294967296", "4294967296"),
        ("127.0.0.1.", "127.0.0.1."),
        ("[0:0::1]", "[::1]"),
        ("[FE80::1]", "[FE80::1]"),
    ] {
        assert_eq!(form(text).as_deref(), Some(want), "{text}");
    }
    for text in [
        "h%4", "h%", "h%00", "h%2fx", "h%40x", "h%25x", "h;x", "[::1::]", "[h]",
    ] {
        assert_eq!(form(text), None, "{text}");
    }
    let next = |text: &str| String::from_utf8(plain(text.as_bytes())).unwrap();
    let wide = "http://a@b\u{fc}cher.test:81/x?y#z";
    assert_eq!(next(wide), "http://a@xn--bcher-kva.test:81/x?y#z");
    assert_eq!(next("/b\u{fc}/x"), "/b\u{fc}/x");
    assert_eq!(next("http://h.test/%41?"), "http://h.test/%41?");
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
        ("ldapi://h/", "\"ldapi\" not supported"),
    ] {
        let Err((_, error)) = read(&opts, text.as_bytes()) else {
            panic!("{text}")
        };
        assert!(error.contains(want), "{error}");
    }
    let target = |text: &str| read(&opts, text.as_bytes()).map(|(_, url)| url.target);
    for (text, want) in [
        ("h/a/b/%2e%2E/.%2e/c", "/c"),
        ("h/a/%2e/b/%2e.", "/a/"),
        ("h/%2e%2ea/...?/%2e%2e/", "/%2e%2ea/...?/%2e%2e/"),
    ] {
        assert_eq!(target(text), Ok(want.into()), "{text}");
    }
    let most = "a".repeat(MOST - 2);
    assert_eq!(
        target(&format!("h/{most}")).map(|t| t.len()),
        Ok(most.len() + 1)
    );
    assert!(target(&format!("h/{most}a")).is_err());
}
