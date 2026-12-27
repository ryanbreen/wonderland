//! Cookies (RFC 6265), and the tab-separated file that curl, wget, and
//! browsers exchange them in. A Domain attribute needs an inner dot, and cannot
//! be a suffix that unrelated sites share, such as co.uk.
use crate::{
    date, suffixes,
    url::{split, Scheme, Url},
    Response,
};
use std::net::IpAddr;

/// Enough for any site, and a bound on one that keeps inventing names.
const LIMIT: usize = 3000;
/// The bound of RFC 6265 section 6.1 on one cookie.
const SIZE: usize = 4096;

/// Where the two commands' files and headers differ.
#[derive(Clone, Copy, PartialEq)]
pub enum Dialect {
    /// Longer names go first among equal paths, `#HttpOnly_` marks a cookie
    /// that scripts cannot read, and no cookie outlives 400 days.
    Curl,
    /// A host carries a port that is not its scheme's own, unless the cookie is
    /// for a domain.
    Wget,
}

#[derive(Clone, Debug, PartialEq)]
struct Cookie {
    host: Vec<u8>,
    port: Option<u16>,
    /// Hosts below this one get the cookie too.
    subdomains: bool,
    /// As the server or the file has it.
    path: Vec<u8>,
    /// Where the path sends it.
    scope: Vec<u8>,
    secure: bool,
    http_only: bool,
    /// Seconds since 1970, or None for a session cookie.
    expires: Option<i64>,
    name: Vec<u8>,
    value: Vec<u8>,
}

/// The cookies, oldest first.
pub struct Jar {
    dialect: Dialect,
    cookies: Vec<Cookie>,
}

fn address(host: &[u8]) -> Option<IpAddr> {
    std::str::from_utf8(host).ok()?.parse().ok()
}
/// Nothing sent to this host leaves the machine, so it counts as secure.
fn local(host: &[u8]) -> bool {
    host == b"localhost" || address(host).is_some_and(|ip| ip.is_loopback())
}
fn secure(url: &Url) -> bool {
    url.scheme == Scheme::Https || local(&url.host)
}
/// RFC 6265 section 5.1.3, without the case of equal names.
fn below(host: &[u8], domain: &[u8]) -> bool {
    address(host).is_none()
        && host
            .strip_suffix(domain)
            .is_some_and(|rest| rest.ends_with(b"."))
}
/// Whether unrelated sites share this domain. RFC 6265 section 5.3 calls it a public suffix.
fn shared(domain: &[u8]) -> bool {
    !local(domain) && suffixes::shared(domain)
}
/// RFC 6265 section 5.1.4.
fn covers(scope: &[u8], path: &[u8]) -> bool {
    path.strip_prefix(scope)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with(b"/") || scope.ends_with(b"/"))
}

/// Where a path sends a cookie. In curl, one for /a/ goes to /a too, and one that does not
/// start with a slash goes everywhere.
fn scope(path: &[u8], dialect: Dialect) -> Vec<u8> {
    if dialect == Dialect::Wget {
        return path.to_vec();
    }
    let path = path.strip_prefix(b"\"").unwrap_or(path);
    let path = path.strip_suffix(b"\"").unwrap_or(path);
    let path = path.strip_suffix(b"/").unwrap_or(path);
    match path.starts_with(b"/") {
        true => path.to_vec(),
        false => b"/".to_vec(),
    }
}

impl Cookie {
    /// RFC 6265 sections 5.2 and 5.3. None for one that has to be ignored. One without the
    /// URL of a reply comes from a file, and only its own domain tells where it goes.
    fn read(
        field: &[u8],
        url: Option<&Url>,
        now: i64,
        dialect: Dialect,
        mut alien: impl FnMut(&[u8]),
    ) -> Option<Self> {
        let (pair, mut attributes) = split(field, b';');
        if !pair.contains(&b'=') {
            return None;
        }
        let (name, value) = split(pair, b'=');
        let (name, value) = (name.trim_ascii(), value.trim_ascii());
        if name.is_empty() && dialect == Dialect::Wget
            || name.len() + value.len() > SIZE
            || pair.trim_ascii().iter().any(u8::is_ascii_control)
        {
            return None;
        }
        let own = match url.map(|url| url.scheme) {
            Some(Scheme::Http) => 80,
            Some(Scheme::Https) => 443,
            Some(Scheme::Ftp | Scheme::Ftps) => return None,
            None => 0,
        };
        let port = url.map(|url| url.port);
        let mut cookie = Self {
            host: url.map_or(Vec::new(), |url| url.host.clone()),
            port: port.filter(|p| dialect == Dialect::Wget && *p != own),
            subdomains: false,
            // The default is the directory of the request.
            path: url.map_or(&b"/"[..], Url::dir).to_vec(),
            scope: Vec::new(),
            secure: false,
            http_only: false,
            expires: None,
            name: name.to_vec(),
            value: value.to_vec(),
        };
        let mut age = None;
        let mut domain = false;
        while !attributes.is_empty() {
            let (one, rest) = split(attributes, b';');
            attributes = rest;
            let (key, value) = split(one, b'=');
            let value = value.trim_ascii();
            match key.trim_ascii().to_ascii_lowercase().as_slice() {
                b"secure" => cookie.secure = true,
                b"httponly" => cookie.http_only = true,
                b"path" if !value.iter().any(u8::is_ascii_control) => {
                    let quoted = value.strip_prefix(b"\"");
                    let bare = quoted.and_then(|v| v.strip_suffix(b"\"")).unwrap_or(value);
                    match dialect {
                        Dialect::Curl if value.is_empty() => cookie.path = b"/".to_vec(),
                        Dialect::Curl => cookie.path = value.to_vec(),
                        Dialect::Wget if bare.starts_with(b"/") => cookie.path = bare.to_vec(),
                        Dialect::Wget => {}
                    }
                }
                b"expires" => cookie.expires = date::parse(value).or(cookie.expires),
                b"max-age" => {
                    let number = std::str::from_utf8(value).ok().and_then(|v| v.parse().ok());
                    age = number.map(|n: i64| now.saturating_add(n)).or(age)
                }
                b"domain" => {
                    let name = value
                        .strip_prefix(b".")
                        .unwrap_or(value)
                        .to_ascii_lowercase();
                    if name.is_empty() {
                        continue;
                    }
                    domain = true;
                    // One for a whole domain is for all of its ports.
                    cookie.port = None;
                    if url.is_none_or(|url| name == url.host) {
                        cookie.subdomains = address(&name).is_none() && !shared(&name);
                        cookie.host = name;
                    } else if below(&cookie.host, &name) && name.contains(&b'.') && !shared(&name) {
                        cookie.subdomains = true;
                        cookie.host = name;
                    } else {
                        alien(value.strip_prefix(b".").unwrap_or(value));
                        return None;
                    }
                }
                _ => {}
            }
        }
        // Max-Age wins over Expires.
        cookie.expires = age.or(cookie.expires);
        if dialect == Dialect::Curl {
            // What is over the bound ends at a whole minute.
            let end = now.saturating_add(400 * 86400);
            let full = end.saturating_add(30) / 60 * 60;
            cookie.expires = cookie.expires.map(|at| if at > end { full } else { at });
        }
        cookie.scope = scope(&cookie.path, dialect);
        // A plain connection cannot set, or replace, what only a secure one
        // may send. The two name prefixes promise more (RFC 6265bis), also when a server
        // that ignores the first equals sign would see them in the value.
        let name = if name.is_empty() { value } else { name };
        let prefix = |p: &[u8]| name.len() >= p.len() && name[..p.len()].eq_ignore_ascii_case(p);
        let refused = cookie.secure && !url.is_none_or(secure)
            || cookie.host.is_empty()
            || prefix(b"__Secure-") && !cookie.secure
            || prefix(b"__Host-") && (!cookie.secure || domain || cookie.path != b"/");
        (!refused).then_some(cookie)
    }

    /// One line of a cookie file, or of the header of a reply in a file.
    fn parse(line: &[u8], now: i64, dialect: Dialect) -> Option<Self> {
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        let (key, field) = split(line, b':');
        if dialect == Dialect::Curl && key.eq_ignore_ascii_case(b"set-cookie") {
            return Self::read(field, None, now, dialect, |_| {});
        }
        let marked = Some(line)
            .filter(|_| dialect == Dialect::Curl)
            .and_then(|l| l.strip_prefix(b"#HttpOnly_"));
        let http_only = marked.is_some();
        let line = marked.unwrap_or(line);
        if line.starts_with(b"#") {
            return None;
        }
        let fields: Vec<&[u8]> = line.split(|b| *b == b'\t').collect();
        // A cookie with an empty value can lose the last field.
        let &[host, subdomains, path, secure, expires, name, ref value @ ..] = &fields[..] else {
            return None;
        };
        let value = match value {
            [] => b"".as_slice(),
            [value] => value,
            _ => return None,
        };
        let (host, port) = match address(host) {
            Some(_) => (host, None),
            None => split_port(host)?,
        };
        let host = host.strip_prefix(b".").unwrap_or(host).to_ascii_lowercase();
        let expires: i64 = std::str::from_utf8(expires).ok()?.parse().ok()?;
        let fits = |field: &[u8]| !field.iter().any(|b| b.is_ascii_control() || *b == b';');
        let nameless = name.is_empty() && dialect == Dialect::Wget;
        if host.is_empty() || nameless || !fits(name) || !fits(value) || !fits(path) {
            return None;
        }
        let path = match path {
            b"" => b"/",
            path if dialect == Dialect::Wget && !path.starts_with(b"/") => b"/",
            path => path,
        };
        Some(Self {
            subdomains: subdomains.eq_ignore_ascii_case(b"TRUE")
                && address(&host).is_none()
                && !shared(&host),
            host,
            port,
            path: path.to_vec(),
            scope: scope(path, dialect),
            secure: secure.eq_ignore_ascii_case(b"TRUE"),
            http_only,
            expires: (expires > 0).then_some(expires),
            name: name.to_vec(),
            value: value.to_vec(),
        })
    }

    /// Whether one of the two takes the place of the other.
    fn same(&self, other: &Self) -> bool {
        self.name == other.name
            && self.scope == other.scope
            && self.host == other.host
            && self.port == other.port
    }
    fn live(&self, now: i64) -> bool {
        self.expires.is_none_or(|at| at > now)
    }
    fn applies(&self, url: &Url) -> bool {
        (self.host == url.host || self.subdomains && below(&url.host, &self.host))
            && self.port.is_none_or(|port| port == url.port)
            && covers(&self.scope, url.path())
            && (!self.secure || secure(url))
    }
}
fn split_port(host: &[u8]) -> Option<(&[u8], Option<u16>)> {
    if !host.contains(&b':') {
        return Some((host, None));
    }
    let (host, port) = split(host, b':');
    Some((host, Some(std::str::from_utf8(port).ok()?.parse().ok()?)))
}

impl Jar {
    pub fn new(dialect: Dialect) -> Self {
        Self {
            dialect,
            cookies: Vec::new(),
        }
    }
    fn insert(&mut self, cookie: Cookie, now: i64) {
        if let Some(at) = self.cookies.iter().position(|old| old.same(&cookie)) {
            // In curl, the new one keeps the place of the old one.
            if self.dialect == Dialect::Curl && cookie.live(now) {
                self.cookies[at] = cookie;
                return;
            }
            self.cookies.remove(at);
        }
        // An expired cookie only removes the one it names.
        if cookie.live(now) {
            if self.cookies.len() == LIMIT {
                self.cookies.remove(0);
            }
            self.cookies.push(cookie);
        }
    }
    /// Whether a line of a file of curl has a cookie that ends with the session.
    pub fn ends(line: &[u8]) -> bool {
        let line = line.strip_suffix(b"\n").unwrap_or(line);
        Cookie::parse(line, 0, Dialect::Curl).is_some_and(|cookie| cookie.expires.is_none())
    }
    /// Add the cookies of a file. Lines that hold none are skipped.
    pub fn load(&mut self, text: &[u8], now: i64) {
        for line in text.split(|b| *b == b'\n') {
            if let Some(cookie) = Cookie::parse(line, now, self.dialect) {
                self.insert(cookie, now);
            }
        }
    }
    /// The same for the cookies that the jar does not have yet.
    pub fn add(&mut self, text: &[u8], now: i64) {
        for line in text.split(|b| *b == b'\n') {
            let new = Cookie::parse(line, now, self.dialect);
            let new = new.filter(|new| self.cookies.iter().all(|old| !old.same(new)));
            if let Some(cookie) = new {
                self.insert(cookie, now);
            }
        }
    }
    /// Take the cookies that a reply from `url` sets. `alien` hears of a domain that
    /// the server does not speak for.
    pub fn store(&mut self, url: &Url, reply: &Response, now: i64, mut alien: impl FnMut(&[u8])) {
        for field in reply.headers(b"Set-Cookie") {
            if let Some(cookie) = Cookie::read(field, Some(url), now, self.dialect, &mut alien) {
                self.insert(cookie, now);
            }
        }
    }
    /// The Cookie field for a request, or None when no cookie applies.
    pub fn field(&self, url: &Url, now: i64) -> Option<Vec<u8>> {
        let curl = self.dialect == Dialect::Curl;
        let mut sent: Vec<&Cookie> = self
            .cookies
            .iter()
            .rev()
            .filter(|c| c.live(now) && c.applies(url))
            // Wget sends a Secure one over HTTPS only.
            .filter(|c| curl || !c.secure || url.scheme == Scheme::Https)
            .collect();
        // The longest path first, as RFC 6265 section 5.4 asks. The order
        // within a path is each reference's own.
        if !curl {
            sent.sort_by(|a, b| a.name.cmp(&b.name));
        }
        sent.sort_by_key(|c| {
            std::cmp::Reverse((
                c.path.len(),
                c.port.is_some(),
                if curl { c.host.len() } else { 0 },
                if curl { c.name.len() } else { 0 },
            ))
        });
        let pairs: Vec<Vec<u8>> = sent
            .iter()
            .map(|c| [&c.name[..], b"=", &c.value].concat())
            .collect();
        (!pairs.is_empty()).then(|| pairs.join(&b"; "[..]))
    }
    /// The lines of a cookie file, newest first.
    pub fn lines(&self, session: bool, now: i64) -> Vec<u8> {
        let mut out = Vec::new();
        for c in self.cookies.iter().rev() {
            if !c.live(now) || c.expires.is_none() && !session {
                continue;
            }
            if c.http_only && self.dialect == Dialect::Curl {
                out.extend(b"#HttpOnly_");
            }
            if c.subdomains {
                out.push(b'.');
            }
            out.extend(&c.host);
            if let Some(port) = c.port {
                out.extend(format!(":{port}").bytes());
            }
            let flag = |on: bool| if on { "TRUE" } else { "FALSE" };
            out.extend(format!("\t{}\t", flag(c.subdomains)).bytes());
            out.extend(&c.path);
            let expires = c.expires.unwrap_or(0);
            out.extend(format!("\t{}\t{expires}\t", flag(c.secure)).bytes());
            out.extend(&c.name);
            out.push(b'\t');
            out.extend(&c.value);
            out.push(b'\n');
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(text: &str) -> Url {
        Url::parse(text.as_bytes()).unwrap()
    }
    fn jar(from: &str, fields: &[&str], dialect: Dialect) -> Jar {
        let mut text = b"HTTP/1.1 200 OK\r\n".to_vec();
        for field in fields {
            text.extend(format!("Set-Cookie: {field}\r\n").bytes());
        }
        text.extend(b"\r\n");
        let reply = Response::read(&mut &text[..], false, std::io::sink()).unwrap();
        let mut jar = Jar::new(dialect);
        jar.store(&url(from), &reply, 1000, |_| {});
        jar
    }
    fn sent(jar: &Jar, to: &str) -> String {
        String::from_utf8(jar.field(&url(to), 1000).unwrap_or_default()).unwrap()
    }

    #[test]
    fn scope() {
        let fields = [
            "own=1",
            "wide=2; Domain=.example.test; Path=/",
            "deep=3; Path=/a/b",
            "safe=4; Secure; Path=/",
            "tld=5; Domain=test",
            "alien=6; Domain=other.test",
            "__Host-x=7; Secure; Path=/a",
            "old=8; Max-Age=0",
            "older=9; Expires=Thu, 01 Jan 1970 00:00:01 GMT",
        ];
        let jar = jar("https://www.example.test/a/page", &fields, Dialect::Curl);
        for (to, cookies) in [
            (
                "https://www.example.test/a/b/c",
                "deep=3; own=1; safe=4; wide=2",
            ),
            ("http://www.example.test/a/x", "own=1; wide=2"),
            ("http://www.example.test/ab", "wide=2"),
            ("http://api.example.test/a/", "wide=2"),
            ("http://notexample.test/", ""),
            ("http://example.test/", "wide=2"),
        ] {
            assert_eq!(sent(&jar, to), cookies, "{to}");
        }
    }

    #[test]
    fn paths_with_a_slash_at_the_end() {
        let fields = [
            "a=1; Path=/x/",
            "a=2; Path=/x",
            "b=3",
            "c=4; Path=\"/x/\"",
            "d=5; Path=y",
        ];
        let curl = jar("http://shop.test/x/page", &fields, Dialect::Curl);
        assert_eq!(sent(&curl, "http://shop.test/x"), "c=4; b=3; a=2; d=5");
        assert_eq!(sent(&curl, "http://shop.test/xy"), "d=5");
        assert_eq!(
            String::from_utf8(curl.lines(true, 1000)).unwrap(),
            "shop.test\tFALSE\ty\tFALSE\t0\td\t5\n\
             shop.test\tFALSE\t\"/x/\"\tFALSE\t0\tc\t4\n\
             shop.test\tFALSE\t/x/\tFALSE\t0\tb\t3\n\
             shop.test\tFALSE\t/x\tFALSE\t0\ta\t2\n"
        );
        let wget = jar("http://shop.test/x/page", &fields, Dialect::Wget);
        assert_eq!(sent(&wget, "http://shop.test/x"), "a=2");
        assert_eq!(
            sent(&wget, "http://shop.test/x/"),
            "a=1; b=3; c=4; d=5; a=2"
        );
    }

    #[test]
    fn wget_sends_the_deepest_path_first_and_then_goes_by_name() {
        let names = ["z", "a", "q", "B", "aa", "Z"];
        let mut fields = Vec::from(names.map(|name| format!("{name}=1; Path=/")));
        fields.push("m=2; Path=/a".to_string());
        let fields: Vec<&str> = fields.iter().map(String::as_str).collect();
        let jar = jar("http://shop.test/a/", &fields, Dialect::Wget);
        assert_eq!(
            sent(&jar, "http://shop.test/a/x"),
            "m=2; B=1; Z=1; a=1; aa=1; q=1; z=1"
        );
    }

    #[test]
    fn a_domain_of_somebody_else_is_told() {
        let text = b"HTTP/1.1 200 OK\r\nSet-Cookie: a=1; Domain=.Other.TEST\r\n\
            Set-Cookie: b=2; Domain=shop.test\r\n\r\n";
        let reply = Response::read(&mut &text[..], false, std::io::sink()).unwrap();
        let (mut jar, mut told) = (Jar::new(Dialect::Wget), Vec::new());
        jar.store(&url("http://www.shop.test/"), &reply, 1000, |domain| {
            told.push(domain.to_vec());
        });
        assert_eq!(told, [b"Other.TEST"]);
        assert_eq!(sent(&jar, "http://shop.test/"), "b=2");
    }

    #[test]
    fn no_cookie_for_a_public_suffix() {
        let fields = ["a=1; Domain=co.uk; Path=/", "b=2; Domain=site.co.uk"];
        let mut jar = jar("http://www.site.co.uk/", &fields, Dialect::Curl);
        jar.load(b".co.uk\tTRUE\t/\tFALSE\t0\tc\t3\n", 1000);
        assert_eq!(sent(&jar, "http://site.co.uk/"), "b=2");
        assert_eq!(sent(&jar, "http://other.co.uk/"), "");
        jar.load(b".test\tTRUE\t/\tFALSE\t0\td\t4\n", 1000);
        assert_eq!(sent(&jar, "http://a.test/"), "");
    }

    #[test]
    fn plain_connections_cannot_set_secure_cookies() {
        let fields = ["a=1; Secure", "b=2"];
        let plain = jar("http://example.test/", &fields, Dialect::Curl);
        assert_eq!(sent(&plain, "https://example.test/"), "b=2");
        // Loopback traffic stays on the machine.
        let own = jar("http://localhost/", &fields, Dialect::Curl);
        assert_eq!(sent(&own, "http://localhost/"), "b=2; a=1");
        let own = jar("http://localhost/", &fields, Dialect::Wget);
        assert_eq!(sent(&own, "http://localhost/"), "b=2");
    }

    #[test]
    fn files() {
        let fields = [
            "s=1",
            "k=2; Max-Age=50; HttpOnly",
            "far=3; Max-Age=99999999",
        ];
        let from = "http://example.test:8080/";
        let curl = jar(from, &fields, Dialect::Curl);
        let text = curl.lines(true, 1000);
        assert_eq!(
            String::from_utf8(text.clone()).unwrap(),
            "example.test\tFALSE\t/\tFALSE\t34561020\tfar\t3\n\
             #HttpOnly_example.test\tFALSE\t/\tFALSE\t1050\tk\t2\n\
             example.test\tFALSE\t/\tFALSE\t0\ts\t1\n"
        );
        let mut again = Jar::new(Dialect::Curl);
        again.load(&text, 1050);
        assert_eq!(again.field(&url(from), 1050).unwrap(), b"far=3; s=1");
        let wide = "w=4; Max-Age=60; Domain=example.test";
        let wget = jar(from, &[&fields[..], &[wide]].concat(), Dialect::Wget);
        assert_eq!(
            String::from_utf8(wget.lines(false, 1000)).unwrap(),
            ".example.test\tTRUE\t/\tFALSE\t1060\tw\t4\n\
             example.test:8080\tFALSE\t/\tFALSE\t100000999\tfar\t3\n\
             example.test:8080\tFALSE\t/\tFALSE\t1050\tk\t2\n"
        );
        assert_eq!(sent(&wget, "http://example.test/"), "w=4");
    }

    #[test]
    fn headers_in_a_file() {
        let text = b"HTTP/1.1 200 OK\r\nset-cookie: a=1; Domain=.Example.test; Secure\r\n\
            Set-Cookie: b=2\r\nSet-Cookie: c=3; domain=example.test; path=/x\n\
            Set-Cookie: d=4; domain=example.test; max-age=0\nSet-Cookie: =5; domain=::1\n";
        let mut own = Jar::new(Dialect::Curl);
        own.load(text, 1000);
        assert_eq!(sent(&own, "https://www.example.test/x/y"), "c=3; a=1");
        assert_eq!(sent(&own, "http://example.test/"), "");
        assert_eq!(sent(&own, "http://[::1]/"), "=5");
        let mut other = Jar::new(Dialect::Wget);
        other.load(text, 1000);
        assert_eq!(other.lines(true, 1000), b"");
        let fields = ["=__Host-a=1", "=b"];
        let own = jar("http://a.test/", &fields, Dialect::Curl);
        assert_eq!(sent(&own, "http://a.test/"), "=b");
    }

    #[test]
    fn replies_cannot_add_lines_or_fields() {
        let jar = jar(
            "http://a.test/",
            &["a=b\tc", "d=e; Path=/\tx", "noise"],
            Dialect::Wget,
        );
        assert_eq!(jar.lines(true, 1000), b"a.test\tFALSE\t/\tFALSE\t0\td\te\n");
    }
}
