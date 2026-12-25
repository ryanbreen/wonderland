//! Where a request connects: the server, a stand-in for it, or proxies on the
//! way. Also which protocols a transfer may use.
use super::door::{self, Door, Ways};
use super::*;
use bu_http::{
    auth::basic_field,
    url::{Scheme, Url},
};
use std::{net::IpAddr, os::unix::ffi::OsStrExt};

/// What a proxy speaks. With `names`, it looks up the names of servers.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Way {
    Http,
    Socks4 { names: bool },
    Socks5 { names: bool },
}
#[derive(Clone, PartialEq)]
pub(crate) struct Proxy {
    pub(crate) way: Way,
    pub(crate) host: Vec<u8>,
    pub(crate) port: u16,
    /// USER:PASSWORD.
    pub(crate) login: Option<Vec<u8>>,
    /// It takes TLS first.
    pub(crate) secure: bool,
    /// It speaks HTTP/1.0.
    pub(crate) old: bool,
    /// The login waits until the proxy asks for it, as Basic would show it.
    pub(crate) waits: bool,
}
impl Proxy {
    /// The Proxy-Authorization value that goes out unasked.
    pub(crate) fn field(&self) -> Option<Vec<u8>> {
        let login = self.login.as_deref().filter(|_| !self.waits);
        login.map(basic_field)
    }
    /// The login that waits.
    pub(crate) fn door(&self, opts: &Options) -> Option<Door> {
        // A ticket needs no name.
        let ticket = Ways::proxy(opts).only() == Some(door::Way::Negotiate);
        let login = self.login.as_deref().or(ticket.then_some(b""));
        let login = login.filter(|_| self.waits)?;
        Some(Door::proxy(opts, door::read(login), &self.host))
    }
}

/// The proxies on the way to a server, and whether the HTTP one passes the
/// connection on without reading it.
#[derive(Clone, Default, PartialEq)]
pub(crate) struct Path {
    pub(crate) proxies: Vec<Proxy>,
    pub(crate) tunneled: bool,
    /// The place of --alt-svc that stands for the server.
    pub(crate) instead: Option<(Vec<u8>, u16)>,
}
impl Path {
    /// The HTTP proxy that gets the whole request.
    pub(crate) fn reader(&self) -> Option<&Proxy> {
        let http = self.proxies.iter().find(|p| p.way == Way::Http);
        http.filter(|_| !self.tunneled)
    }
}

/// The first of these variables that says something.
fn variable(names: &[&str]) -> Option<Vec<u8>> {
    let mut found = names.iter().filter_map(std::env::var_os);
    let found = found.find(|value| !value.is_empty());
    found.map(|v| v.as_bytes().to_vec())
}

/// The options that name the proxy next to the server. The last one counts.
const PROXIES: [(&str, Way); 6] = [
    ("proxy", Way::Http),
    ("proxy1.0", Way::Http),
    ("socks4", Way::Socks4 { names: false }),
    ("socks4a", Way::Socks4 { names: true }),
    ("socks5", Way::Socks5 { names: false }),
    ("socks5-hostname", Way::Socks5 { names: true }),
];

/// The proxies for a URL: those of the options, or of the environment, unless
/// a list exempts it.
pub(crate) fn path(opts: &Options, url: &Url) -> Result<Path> {
    route(opts, url, (url.scheme == Scheme::Ftp).then_some("ftp"))
}
/// The proxies for a protocol other than HTTP. An HTTP proxy passes the
/// connection on, except that it can read what it is to do for ftp.
pub(crate) fn through(opts: &Options, url: &Url, name: &str) -> Result<Path> {
    route(opts, url, Some(name))
}
fn route(opts: &Options, url: &Url, name: Option<&str>) -> Result<Path> {
    // Whoever listens on a Unix socket stands for the proxies too.
    if opts.has("unix-socket") || opts.has("abstract-unix-socket") {
        return Ok(Path::default());
    }
    let given = opts.last(&PROXIES.map(|(name, _)| name));
    let given = given.and_then(|name| {
        let way = PROXIES.iter().find(|p| p.0 == name)?.1;
        Some((opts.get(name)?.to_vec(), way))
    });
    let first = opts.get("preproxy").filter(|raw| !raw.is_empty());
    // A web server's CGI program gets a request's Proxy field as HTTP_PROXY,
    // so only the small spelling counts for http.
    let last = given.or_else(|| {
        let own = format!("{}_proxy", name.unwrap_or_default());
        let raw = match url.scheme {
            _ if name.is_some() => {
                variable(&[&own, &own.to_ascii_uppercase(), "all_proxy", "ALL_PROXY"])
            }
            Scheme::Https => variable(&["https_proxy", "HTTPS_PROXY", "all_proxy", "ALL_PROXY"]),
            _ => variable(&["http_proxy", "all_proxy", "ALL_PROXY"]),
        };
        raw.map(|raw| (raw, Way::Http))
    });
    let last = last.filter(|(raw, _)| !raw.is_empty());
    if last.is_none() && first.is_none() {
        return Ok(Path::default());
    }
    let exempt = opts.get("noproxy").map(<[u8]>::to_vec);
    let exempt = exempt.or_else(|| variable(&["no_proxy", "NO_PROXY"]));
    if exempt.is_some_and(|list| matches(&list, &url.host)) {
        return Ok(Path::default());
    }
    let mut proxies = Vec::new();
    if let Some(raw) = first {
        let proxy = proxy(raw, Way::Http, None)?;
        if proxy.way == Way::Http {
            return Err((7, "--preproxy takes a SOCKS proxy"));
        }
        proxies.push(proxy);
    }
    if let Some((raw, way)) = last {
        let login = opts.get("proxy-user").map(<[u8]>::to_vec);
        let mut last = proxy(&raw, way, login)?;
        last.old = opts.last(&PROXIES.map(|(name, _)| name)) == Some("proxy1.0");
        last.waits = Ways::proxy(opts).only() != Some(door::Way::Basic);
        proxies.push(last);
    }
    // A proxy that reads an address of FTP could not go to another place.
    let reads = match name {
        Some("ftp") => chosen(opts, url)?.is_none(),
        Some(_) => false,
        None => url.scheme != Scheme::Https,
    };
    Ok(Path {
        proxies,
        tunneled: !reads || opts.has("proxytunnel"),
        instead: None,
    })
}

/// Read a proxy, whose own scheme counts before the one of its option.
fn proxy(raw: &[u8], way: Way, login: Option<Vec<u8>>) -> Result<Proxy> {
    let mark = raw.windows(3).position(|w| w == b"://");
    let scheme = mark.map(|at| raw[..at].to_ascii_lowercase());
    let way = match scheme.as_deref() {
        None => way,
        Some(b"http" | b"https") => Way::Http,
        Some(b"socks4") => Way::Socks4 { names: false },
        Some(b"socks4a") => Way::Socks4 { names: true },
        Some(b"socks" | b"socks5") => Way::Socks5 { names: false },
        Some(b"socks5h") => Way::Socks5 { names: true },
        Some(_) => {
            let shown = String::from_utf8_lossy(raw);
            return Err(message(
                7,
                format!("Unsupported proxy scheme for '{shown}'"),
            ));
        }
    };
    let secure = scheme.as_deref() == Some(b"https");
    let rest = mark.map_or(raw, |at| &raw[at + 3..]);
    let proxy = Url::parse(&address::plain(&[b"http://", rest].concat()));
    let proxy = proxy.map_err(|_| (5, "Could not resolve proxy: invalid name"))?;
    let after = proxy.authority.rsplit(|b| *b == b']').next();
    let port = if after.unwrap_or_default().contains(&b':') {
        proxy.port
    } else if secure {
        443
    } else {
        1080
    };
    let own = proxy.login.as_ref().map(|login| {
        let decode = bu_http::url::decode;
        let (user, secret) = split(login, b':');
        [&decode(user)[..], b":", &decode(secret)].concat()
    });
    Ok(Proxy {
        way,
        host: proxy.host,
        port,
        // As in the original, the one in the URL counts first.
        login: own.or(login),
        secure,
        old: false,
        waits: false,
    })
}

/// Whether a list such as "localhost,.example.com,10.0.0.0/8" names a host.
fn matches(list: &[u8], host: &[u8]) -> bool {
    if list.trim_ascii() == b"*" {
        return true;
    }
    // Without the zone of an address and the brackets that an entry can have.
    let address = |text: &[u8]| {
        let inner = text.strip_prefix(b"[").and_then(|t| t.strip_suffix(b"]"));
        bu_inet::parse_ip(split(inner.unwrap_or(text), b'%').0)
    };
    let bits = |ip: IpAddr| match ip {
        IpAddr::V4(ip) => (u128::from(u32::from(ip)) << 96, 32),
        IpAddr::V6(ip) => (u128::from(ip), 128),
    };
    // As in the reference, a blank ends an entry, and what follows up to the comma is none.
    let blank = |b: &u8| matches!(b, b' ' | b'\t');
    list.split(|b| *b == b',')
        .filter_map(|entry| entry.split(blank).find(|word| !word.is_empty()))
        .any(|entry| {
            if let Some(ip) = address(host) {
                let (net, size) = split(entry, b'/');
                let Some(net) = address(net).filter(|net| net.is_ipv4() == ip.is_ipv4()) else {
                    return false;
                };
                let ((net, whole), (ip, _)) = (bits(net), bits(ip));
                let size = match size {
                    b"" => Some(whole),
                    _ => std::str::from_utf8(size).ok().and_then(|b| b.parse().ok()),
                };
                let Some(size) = size.filter(|size| *size <= whole) else {
                    return false;
                };
                return (net ^ ip).checked_shr(128 - size).unwrap_or(0) == 0;
            }
            let entry = entry
                .strip_prefix(b".")
                .unwrap_or(entry)
                .to_ascii_lowercase();
            // A dot at the end changes no name.
            let plain = |name: &[u8]| name.strip_suffix(b".").unwrap_or(name).to_vec();
            plain(host)
                .strip_suffix(&plain(&entry)[..])
                .is_some_and(|rest| rest.is_empty() || rest.ends_with(b"."))
        })
}

/// The host and the port to connect to without a proxy.
pub(crate) fn direct(opts: &Options, url: &Url) -> Result<(Vec<u8>, u16)> {
    let own = || (url.host.clone(), url.port);
    Ok(chosen(opts, url)?.unwrap_or_else(own))
}
/// The host and the port of the first --connect-to that matches HOST1:PORT1. An
/// empty part matches or keeps anything.
pub(crate) fn chosen(opts: &Options, url: &Url) -> Result<Option<(Vec<u8>, u16)>> {
    const BAD: Error = (2, "option --connect-to: is badly used here");
    for value in opts.all("connect-to") {
        let mut rest = value;
        let mut part = || {
            let part = match rest.strip_prefix(b"[") {
                Some(inner) => {
                    let (host, tail) = split(inner, b']');
                    rest = tail.strip_prefix(b":").unwrap_or(tail);
                    host
                }
                None => {
                    let (part, tail) = split(rest, b':');
                    rest = tail;
                    part
                }
            };
            part.to_ascii_lowercase()
        };
        let (from, port, to, new) = (part(), part(), part(), part());
        let number = |text: &[u8]| match text {
            b"" => Ok(url.port),
            _ => std::str::from_utf8(text)
                .ok()
                .and_then(|p| p.parse().ok())
                .ok_or(BAD),
        };
        if (from.is_empty() || from == url.host) && number(&port)? == url.port {
            let host = if to.is_empty() { url.host.clone() } else { to };
            return Ok(Some((host, number(&new)?)));
        }
    }
    Ok(None)
}

/// The protocols that a redirect can lead to without --proto-redir. Whoever
/// writes one is not the user, and most of the others can tell a server on the
/// network of the user to do something.
pub(crate) const REDIRECTS: [&str; 4] = ["ftp", "ftps", "http", "https"];

/// The protocols that a list such as "=https" or "-all,http" leaves of those
/// that are `allowed` without it.
pub(crate) fn listed(list: &[u8], name: &str, mut allowed: bool) -> bool {
    for entry in list.split(|b| *b == b',') {
        let entry = entry.trim_ascii();
        let (sign, word) = match entry.split_first() {
            Some((sign @ (b'+' | b'-' | b'='), word)) => (*sign, word),
            _ => (b'+', entry),
        };
        let hit = word.eq_ignore_ascii_case(name.as_bytes()) || word.eq_ignore_ascii_case(b"all");
        match sign {
            b'=' => allowed = hit,
            b'-' => allowed &= !hit,
            _ => allowed |= hit,
        }
    }
    allowed
}
pub(crate) fn permitted(opts: &Options, name: &str, redirect: bool) -> Result<()> {
    let fits = |key, usual| listed(opts.get(key).unwrap_or_default(), name, usual);
    if fits("proto", true) && (!redirect || fits("proto-redir", REDIRECTS.contains(&name))) {
        return Ok(());
    }
    let place = if redirect { " (in redirect)" } else { "" };
    Err(message(1, format!("Protocol \"{name}\" disabled{place}")))
}

#[test]
fn exemptions() {
    for (list, host, exempt) in [
        ("*", "example.test", true),
        ("foo, .example.test", "example.test", true),
        ("EXAMPLE.test", "www.example.test", true),
        ("ample.test", "example.test", false),
        ("127.0.0.0/8", "127.0.0.1", true),
        ("127.0.0.0/33", "127.0.0.1", false),
        ("127.0.0.1", "127.0.0.2", false),
        ("127.0.0.0/0", "192.0.2.1", true),
        ("2001:db8::/32", "2001:db8::1", true),
        ("[::1]", "::1%lo", true),
        ("::1, 127.0.0.0/8", "::2", false),
        ("", "example.test", false),
        ("other.test 127.0.0.1,x", "127.0.0.1", false),
        ("x, \t127.0.0.1 y", "127.0.0.1", true),
    ] {
        assert_eq!(matches(list.as_bytes(), host.as_bytes()), exempt, "{list}");
    }
}
#[test]
fn protocols() {
    for (list, http, https) in [
        ("=https", false, true),
        ("-http", false, true),
        ("-all,http", true, false),
        ("all, -http", false, true),
        ("=bogus", false, false),
        ("ftp", true, true),
    ] {
        assert_eq!(listed(list.as_bytes(), "http", true), http, "{list}");
        assert_eq!(listed(list.as_bytes(), "https", true), https, "{list}");
    }
}
#[test]
fn proxies() {
    for (raw, way, host, port, login) in [
        ("h", Way::Http, "h", 1080, None),
        ("socks4://h:1", Way::Socks4 { names: false }, "h", 1, None),
        (
            "SOCKS4A://u@h",
            Way::Socks4 { names: true },
            "h",
            1080,
            Some("u:"),
        ),
        (
            "socks5h://a%62:p%3a@[::1]:2",
            Way::Socks5 { names: true },
            "::1",
            2,
            Some("ab:p:"),
        ),
    ] {
        let Ok(proxy) = proxy(raw.as_bytes(), Way::Http, None) else {
            panic!("{raw}")
        };
        assert_eq!((proxy.way, proxy.port), (way, port), "{raw}");
        assert_eq!(proxy.host, host.as_bytes());
        assert_eq!(proxy.login.as_deref(), login.map(str::as_bytes));
    }
    assert!(proxy(b"socks9://h", Way::Http, None).is_err());
    for (raw, port) in [("https://h", 443), ("HTTPS://h:1", 1)] {
        let proxy = proxy(raw.as_bytes(), Way::Http, None).ok().unwrap();
        assert!(proxy.secure && proxy.way == Way::Http && proxy.port == port);
    }
}
#[test]
fn a_proxy_can_read_an_address_of_ftp() {
    let path = |args: &[&str], url: &str, name: &str| {
        let Ok(url) = Url::parse(url.as_bytes()) else {
            panic!("{url}")
        };
        let opts = super::options::sample(&[&["-x", "h"], args].concat());
        let Ok(path) = through(&opts, &url, name) else {
            panic!("{args:?}")
        };
        path.reader().is_some()
    };
    let to = "a.test:21:b.test:21";
    for (args, name, reads) in [
        (&[][..], "ftp", true),
        (&["-p"], "ftp", false),
        (&["--connect-to", to], "ftp", false),
        (&[], "ftps", false),
        (&[], "smtp", false),
    ] {
        assert_eq!(path(args, "ftp://a.test/f", name), reads, "{args:?} {name}");
    }
}
