//! What proxy_pass and its directives say, the request that goes to the other server, and the
//! head of its answer as the client gets it.
use crate::{
    caching::{is_of_part, is_ours, Caching},
    conf::*,
    listen::Address,
    outward::{self, Own, Safety},
    request::{encode, host_name, Escaped, Length},
    resolver::Resolver,
    serve::{Exchange, Location, Reply},
    units,
    upstream::{Group, Peer, Way, Ways},
    value::{Part, Pattern, Value},
};
use std::{ffi::OsStr, os::unix::ffi::OsStrExt, path::PathBuf, rc::Rc};

/// The words of proxy_next_upstream, and those of proxy_ignore_headers.
pub mod next {
    pub const ERROR: u16 = 1;
    pub const TIMEOUT: u16 = 2;
    pub const INVALID: u16 = 4;
    pub const NOT_IDEMPOTENT: u16 = 8;
    pub const NOT_FOUND: u16 = 0x200;
    pub const CODES: [(u16, u16); 7] = [
        (500, 0x10),
        (502, 0x20),
        (503, 0x40),
        (504, 0x80),
        (403, 0x100),
        (404, NOT_FOUND),
        (429, 0x400),
    ];
}
pub mod ignored {
    pub const REDIRECT: u16 = 1;
    pub const LIMIT_RATE: u16 = 2;
    pub const BUFFERING: u16 = 4;
    pub const CHARSET: u16 = 8;
    // Only a cache looks at these.
    pub const ACCEL_EXPIRES: u16 = 0x10;
    pub const EXPIRES: u16 = 0x20;
    pub const CACHE_CONTROL: u16 = 0x40;
    pub const SET_COOKIE: u16 = 0x80;
    pub const VARY: u16 = 0x100;
}

/// Where proxy_pass goes.
pub enum To {
    /// To the group of this number, with the host and the port of the variables.
    Group(usize, Vec<u8>, Vec<u8>),
    /// To what the variables in it say, scheme and all.
    Open(Value),
}
pub struct Pass {
    pub to: To,
    pub protocol: Protocol,
    /// Whether it begins with `https://`. One with variables tells only then.
    pub is_safe: bool,
    /// The word of the directive.
    pub url: Vec<u8>,
    /// What stands for the name of the location, whose size is behind it.
    pub uri: Option<Vec<u8>>,
    pub prefix: usize,
    /// The name of the location, for "proxy_redirect default".
    pub location: Vec<u8>,
    /// $memcached_key, for memcached.
    pub key: Option<Value>,
}

/// An address behind `http://` or `https://`.
#[derive(Debug, PartialEq)]
pub struct Url {
    pub host: Vec<u8>,
    pub port: Option<u16>,
    pub uri: Option<Vec<u8>>,
    /// Whether it is that of `https://`.
    pub is_safe: bool,
}
impl Url {
    /// Read an address whose scheme is known.
    pub fn behind(word: &[u8], is_safe: bool) -> Result<Self, String> {
        let url = Self::parse(&word[7 + usize::from(is_safe)..])?;
        Ok(Self { is_safe, ..url })
    }
    /// A path of a socket, with a URI behind it. The error is what is wrong with it.
    fn local(path: &[u8], uri: &[u8]) -> Result<Self, &'static str> {
        if path.is_empty() {
            return Err("no path in the unix domain socket");
        }
        if path.len() > 107 {
            return Err("too long path in the unix domain socket");
        }
        Ok(Self {
            host: [b"unix:", path].concat(),
            port: None,
            uri: Some(uri.to_vec()).filter(|uri| !uri.is_empty()),
            is_safe: false,
        })
    }
    /// The port, or that of the scheme.
    pub fn port(&self) -> u16 {
        self.port.unwrap_or(if self.is_safe { 443 } else { 80 })
    }
    /// Read HOST, HOST:PORT, or unix:PATH, with a URI behind it.
    pub fn parse(word: &[u8]) -> Result<Self, String> {
        let shown = String::from_utf8_lossy(word);
        let fail = |what: &str| Err(format!("{what} in upstream \"{shown}\""));
        if let Some(rest) = word.strip_prefix(b"unix:") {
            let end = rest.iter().position(|byte| *byte == b':');
            let (path, uri) = match end {
                Some(end) => (&rest[..end], &rest[end + 1..]),
                None => (rest, &b""[..]),
            };
            return Self::local(path, uri).or_else(fail);
        }
        let end = word.iter().position(|byte| b"/?#".contains(byte));
        let (authority, uri) = word.split_at(end.unwrap_or(word.len()));
        let size = match authority.first() {
            Some(b'[') => match authority.iter().position(|byte| *byte == b']') {
                Some(end) => end + 1,
                None => return fail("invalid host"),
            },
            _ => {
                let colon = authority.iter().position(|byte| *byte == b':');
                colon.unwrap_or(authority.len())
            }
        };
        let (host, port) = authority.split_at(size);
        if host.is_empty() {
            return fail("no host");
        }
        let port = match port.split_first() {
            None => None,
            Some((b':', port)) => {
                let port = units::number(port).filter(|port| (1..=65535).contains(port));
                let Some(port) = port else {
                    return fail("invalid port");
                };
                Some(port as u16)
            }
            Some(_) => return fail("invalid host"),
        };
        Ok(Self {
            host: host.into(),
            port,
            uri: match uri.first() {
                None => None,
                Some(b'/') => Some(uri.into()),
                Some(_) => Some([b"/", uri].concat()),
            },
            is_safe: false,
        })
    }
    pub fn is_local(&self) -> bool {
        self.host.starts_with(b"unix:")
    }
    /// The addresses, or nothing for a name that has none. Only a name asks the system.
    pub fn addresses(&self, may_ask: bool) -> Option<Vec<Address>> {
        if let Some(path) = self.host.strip_prefix(b"unix:") {
            return Some(vec![Address::Local(PathBuf::from(OsStr::from_bytes(path)))]);
        }
        let port = self.port();
        let host = std::str::from_utf8(&self.host).ok()?;
        let plain = host
            .strip_prefix('[')
            .and_then(|host| host.strip_suffix(']'));
        if let Ok(address) = plain.unwrap_or(host).parse::<std::net::IpAddr>() {
            let is_right = plain.is_some() == address.is_ipv6();
            return is_right.then(|| vec![Address::Net((address, port).into())]);
        }
        if !may_ask || host_name(&self.host).is_none() {
            return None;
        }
        let mut list: Vec<Address> = Vec::new();
        let found = bu_inet::endpoints(host.as_bytes(), port).ok()?;
        for address in found.into_iter().map(Address::Net) {
            if !list.contains(&address) {
                list.push(address);
            }
        }
        (!list.is_empty()).then_some(list)
    }
    /// Read the address of an application, which has a port and no URI, or is a path, colons
    /// and all. The port of a name can miss, since it can be that of a group.
    pub fn of_program(word: &[u8]) -> Result<Self, String> {
        let fail = |what: &str| {
            let shown = String::from_utf8_lossy(word);
            Err(format!("{what} in upstream \"{shown}\""))
        };
        match word.strip_prefix(b"unix:") {
            Some(path) => Self::local(path, b"").or_else(fail),
            None if word.contains(&b'/') => fail("invalid host"),
            None => Self::parse(word),
        }
    }
    /// The values of $proxy_host and $proxy_port.
    pub fn names(&self) -> (Vec<u8>, Vec<u8>) {
        if self.is_local() {
            return (b"localhost".into(), Vec::new());
        }
        let port = self.port.map(|port| port.to_string().into_bytes());
        match port {
            Some(port) => ([&self.host[..], b":", &port].concat(), port),
            None => (self.host.clone(), self.port().to_string().into()),
        }
    }
}

/// A change of an address or of a part of a cookie.
pub enum Swap {
    /// What proxy_pass and the location say.
    Default,
    Text(Value, Value),
    Like(Rc<Pattern>, Value),
}
pub enum Named {
    Text(Value),
    Like(Rc<Pattern>),
}
pub struct Flags {
    pub cookie: Named,
    pub flags: Vec<Value>,
}

/// Where one request goes.
pub struct Target {
    pub group: Rc<Group>,
    pub uri: Vec<u8>,
    /// The value of $proxy_host.
    pub host: Vec<u8>,
    pub is_safe: bool,
    pub protocol: Protocol,
    /// Who knows the addresses that the group does not have yet.
    pub unknown: Option<(Rc<Resolver>, Url)>,
}
impl Target {
    pub fn scheme(&self) -> &'static [u8] {
        let (plain, safe) = self.protocol.schemes();
        safe.filter(|_| self.is_safe).unwrap_or(plain).as_bytes()
    }
}

/// The head of an answer.
#[derive(Debug, Default, PartialEq)]
pub struct Head {
    pub status: u16,
    pub reason: Vec<u8>,
    pub fields: Vec<(Vec<u8>, Vec<u8>)>,
    pub length: Option<u64>,
    pub is_chunked: bool,
    /// Whether a program wrote it, which has no status line.
    pub is_of_program: bool,
    /// Whether the server closes the connection behind this answer.
    pub closes: bool,
    /// What the log says of fields that came again.
    pub again: Vec<String>,
}
/// What is wrong with a head.
pub type Wrong = String;

impl Head {
    pub fn field(&self, name: &str) -> Option<&[u8]> {
        let fits = |(known, _): &&(Vec<u8>, Vec<u8>)| known.eq_ignore_ascii_case(name.as_bytes());
        self.fields.iter().find(fits).map(|(_, value)| &value[..])
    }
    /// Read a head, if all of it is there, and say how many bytes it has. RFC 9112 lets a
    /// recipient take a line feed for the end of a line.
    pub fn read(input: &[u8]) -> Result<Option<(Self, usize)>, Wrong> {
        let mut head = Self::default();
        let mut at = 0;
        loop {
            let Some(size) = input[at..].iter().position(|byte| *byte == b'\n') else {
                // A first line that cannot be one shows itself early.
                let is_other = at == 0 && !b"HTTP/".starts_with(&input[..input.len().min(5)]);
                return match is_other {
                    true => Err("upstream sent no valid HTTP/1.0 header".into()),
                    false => Ok(None),
                };
            };
            let line = &input[at..at + size];
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            let is_first = at == 0;
            at += size + 1;
            if is_first {
                head.first(line)
                    .ok_or("upstream sent no valid HTTP/1.0 header")?;
            } else if line.is_empty() {
                if head.length.is_some() && head.is_chunked {
                    let text =
                        "upstream sent \"Content-Length\" and \"Transfer-Encoding\" headers \
                                at the same time";
                    return Err(text.into());
                }
                return Ok(Some((head, at)));
            } else {
                head.line(line)?;
            }
        }
    }
    /// The status and the reason of a line that holds.
    pub fn of_line(line: &[u8]) -> Option<(u16, Vec<u8>)> {
        let mut head = Self::default();
        head.first(line)?;
        Some((head.status, head.reason))
    }
    fn first(&mut self, line: &[u8]) -> Option<()> {
        let rest = line.strip_prefix(b"HTTP/")?;
        let space = rest.iter().position(|byte| *byte == b' ')?;
        let (version, rest) = rest.split_at(space);
        let [major @ b'0'..=b'9', b'.', minor] = *version else {
            return None;
        };
        self.closes = (major, minor) < (b'1', b'1');
        let rest = rest.trim_ascii_start();
        let (code, reason) = rest.split_at_checked(3)?;
        self.status = u16::try_from(units::number(code)?).ok()?;
        if !matches!(reason.first(), None | Some(b' ')) || self.status < 100 {
            return None;
        }
        self.reason = reason.strip_prefix(b" ").unwrap_or(reason).into();
        let is_bad = |byte: &u8| b"\0\r".contains(byte);
        (!self.reason.iter().any(is_bad)).then_some(())
    }
    pub fn line(&mut self, line: &[u8]) -> Result<(), Wrong> {
        let size = line.iter().take_while(|byte| **byte != b':').count();
        let bad = |byte: &u8| *byte <= b' ' || *byte == 0x7f;
        let wrong = match line[..size].iter().position(bad) {
            Some(place) => Some(place),
            None if size == 0 || size == line.len() => Some(size.min(line.len() - 1)),
            None => line.iter().position(|byte| b"\0\r".contains(byte)),
        };
        if let Some(place) = wrong {
            let (shown, byte) = (crate::log::shown(&line[..place]), line[place]);
            return Err(format!(
                "upstream sent invalid header: \"{shown}\\x{byte:02x}...\""
            ));
        }
        let (name, value) = (&line[..size], line[size + 1..].trim_ascii());
        let shown = |name: &[u8], value: &[u8]| {
            let (name, value) = (crate::log::shown(name), crate::log::shown(value));
            format!("\"{name}: {value}\"")
        };
        let lower = name.to_ascii_lowercase();
        let before = self
            .fields
            .iter()
            .find(|(known, _)| known.eq_ignore_ascii_case(name));
        match &lower[..] {
            b"content-length" | b"transfer-encoding" => {
                if let Some((known, old)) = before {
                    let (new, old) = (shown(name, value), shown(known, old));
                    return Err(format!(
                        "upstream sent duplicate header line: {new}, previous value: {old}"
                    ));
                }
                if lower == b"content-length" {
                    let length = units::number(value).filter(|n| i64::try_from(*n).is_ok());
                    self.length = Some(length.ok_or_else(|| {
                        let shown = shown(name, value);
                        format!("upstream sent invalid \"Content-Length\" header: {shown}")
                    })?);
                } else if value.eq_ignore_ascii_case(b"chunked") {
                    self.is_chunked = true;
                } else {
                    let value = crate::log::shown(value);
                    return Err(format!(
                        "upstream sent unknown \"Transfer-Encoding\": \"{value}\""
                    ));
                }
            }
            b"content-type" | b"etag" | b"location" | b"last-modified" | b"status"
                if lower != b"status" || self.is_of_program =>
            {
                if let Some((known, old)) = before {
                    let (new, old) = (shown(name, value), shown(known, old));
                    self.again.push(format!(
                        "upstream sent duplicate header line: {new}, previous value: {old}, ignored"
                    ));
                    return Ok(());
                }
            }
            b"connection" => {
                for word in value.split(|byte| *byte == b',').map(<[u8]>::trim_ascii) {
                    if word.eq_ignore_ascii_case(b"close") {
                        self.closes = true;
                    } else if word.eq_ignore_ascii_case(b"keep-alive") {
                        self.closes = false;
                    }
                }
            }
            _ => (),
        }
        self.fields.push((name.into(), value.into()));
        Ok(())
    }
}

/// How the body of a request goes to the server.
#[derive(Clone, Copy, PartialEq)]
pub enum Framing {
    None,
    Length(u64),
    Chunked,
    /// In records of FastCGI, or in frames of HTTP/2.
    Records,
}

/// A value whose bytes cannot end the line that it is on.
fn on_one_line(value: Vec<u8>) -> Vec<u8> {
    let clean = |byte: u8| {
        if b"\r\n\0".contains(&byte) {
            b' '
        } else {
            byte
        }
    };
    value.into_iter().map(clean).collect()
}

impl Exchange {
    /// Find out where a request goes. The error is the code of the answer to one that goes
    /// nowhere.
    pub fn target(&mut self, pass: &Pass) -> Result<Target, u16> {
        let is_http = pass.protocol == Protocol::Http;
        let is_as_it_came = self.path == self.request.path && self.args == self.request.args;
        let args = self.args.clone().filter(|args| !args.is_empty());
        let behind = |mut path: Vec<u8>| {
            if let Some(args) = &args {
                path.push(b'?');
                path.extend(args);
            }
            path
        };
        let own = match is_as_it_came {
            // A fragment had no part in the choice of the location, and one without a path is
            // for the root.
            true => {
                let target = self.request.target();
                let end = target.iter().position(|byte| *byte == b'#');
                let target = &target[..end.unwrap_or(target.len())];
                let slash = if target.starts_with(b"/") { "" } else { "/" };
                [slash.as_bytes(), target].concat()
            }
            false => behind(encode(&self.path, Escaped::Path)),
        };
        let mut is_safe = pass.is_safe;
        let mut unknown = None;
        let (group, host, port, uri) = match &pass.to {
            To::Group(number, host, port) => {
                let uri = match pass.uri.as_ref().filter(|_| !self.is_rewritten) {
                    Some(uri) => {
                        let rest = self.path.get(pass.prefix..).unwrap_or_default();
                        behind([&uri[..], &encode(rest, Escaped::Path)].concat())
                    }
                    None => own,
                };
                let group = Rc::clone(&self.config.groups[*number]);
                (group, host.clone(), port.clone(), uri)
            }
            To::Open(value) => {
                let text = self.expand(value);
                let (address, own_safe) = pass.protocol.without_scheme(&text);
                is_safe = own_safe;
                if is_http && address.len() == text.len() {
                    let text = crate::log::shown(&text);
                    self.log(Level::Error, &format!("invalid URL prefix in \"{text}\""));
                    return Err(500);
                }
                let url = match is_http {
                    true => Url::behind(&text, is_safe),
                    false => Url::of_program(address),
                };
                let url = match url {
                    Ok(url) => url,
                    Err(text) => {
                        self.log(Level::Error, &text);
                        return Err(500);
                    }
                };
                let mut resolver = None;
                let known = self.config.groups.iter().find(|group| group.is(&url));
                if !is_http && known.is_none() && url.port.is_none() && !url.is_local() {
                    let text = crate::log::shown(&text);
                    self.log(Level::Error, &format!("no port in upstream \"{text}\""));
                    return Err(500);
                }
                let group = match (known, url.addresses(false)) {
                    (Some(group), _) => Rc::clone(group),
                    (None, Some(addresses)) => Rc::new(Group::of(
                        &url,
                        addresses.into_iter().map(Peer::new).collect(),
                    )),
                    (None, None) if self.settings().resolver.is_some() => {
                        // A name server can know any name, and this one goes into the head of
                        // the request.
                        if only_plain(url.host.clone()) != url.host {
                            let host = crate::log::shown(&url.host);
                            let text = format!("invalid host \"{host}\" in upstream");
                            self.log(Level::Error, &text);
                            return Err(502);
                        }
                        resolver = self.settings().resolver.clone();
                        Rc::new(Group::of(&url, Vec::new()))
                    }
                    (None, None) => {
                        let host = crate::log::shown(&url.host);
                        let text = format!("no resolver defined to resolve {host}");
                        self.log(Level::Error, &text);
                        if is_http {
                            (self.proxy_host, self.proxy_port) = named(&url);
                        }
                        return Err(502);
                    }
                };
                let (host, port) = url.names();
                let uri = url.uri.clone().unwrap_or(own);
                unknown = resolver.map(|resolver| (resolver, url));
                (group, host, port, uri)
            }
        };
        let uri = match pass.protocol {
            Protocol::Http | Protocol::Grpc => only_plain(uri),
            // The parameters say what is asked for.
            Protocol::FastCgi | Protocol::Uwsgi | Protocol::Scgi => Vec::new(),
            Protocol::Memcached => self.memcached_key(pass)?,
        };
        if is_http {
            (self.proxy_host, self.proxy_port) = (Some(host.clone()), Some(port));
        }
        Ok(Target {
            group,
            uri,
            host,
            is_safe,
            protocol: pass.protocol,
            unknown,
        })
    }
    /// What the server of a request is chosen by.
    pub fn choice_key(&mut self, way: &Way) -> Vec<u8> {
        match way {
            Way::Address => crate::upstream::neighborhood(self.address()),
            Way::Key(value, _) => self.expand(value),
            _ => Vec::new(),
        }
    }
    /// How a connection to a server begins.
    pub fn ways(&mut self, onward: &Onward, target: &Target) -> Result<Ways, String> {
        let from = match &onward.bind {
            Some((value, is_transparent)) => {
                let text = self.expand(value);
                match text.is_empty() {
                    true => None,
                    false => {
                        let address = crate::directives::local_address(&text)?;
                        Some((address, *is_transparent))
                    }
                }
            }
            None => None,
        };
        Ok(Ways {
            protocol: target.protocol,
            from,
            keeps_alive: onward.socket_keepalive,
            is_datagram: false,
            safety: match target.is_safe {
                true => Some(self.safety(onward, &target.host)?),
                false => None,
            },
        })
    }
    fn safety(&mut self, onward: &Onward, host: &[u8]) -> Result<Safety, String> {
        let outward = onward.tls.as_ref().ok_or("no settings for TLS")?;
        let mut name = Vec::new();
        if outward.trusted.is_some() || outward.says_name {
            name = match &onward.ssl_name {
                Some(value) => self.expand(value),
                None => host.into(),
            };
            name = outward::host(&name).into();
        }
        let files = match &outward.own {
            Own::Named(values, _) => {
                let files = [&values[0], &values[1]].map(|value| value.found(self));
                Some(files).filter(|[certificate, _]| !certificate.is_empty())
            }
            _ => None,
        };
        Ok(Safety {
            outward: Rc::clone(outward),
            name,
            files,
        })
    }
    /// The head of the request for the server, and whether it asks for another protocol, as one
    /// with a WebSocket does.
    pub fn request_head(
        &mut self,
        settings: &Settings,
        method: &[u8],
        target: &Target,
        framing: Framing,
        cache: Option<&Caching>,
    ) -> (Vec<u8>, bool) {
        let version = match settings.proxy_http_version {
            10 => "1.0",
            _ => "1.1",
        };
        let mut head = Vec::with_capacity(512);
        for part in [
            method,
            b" ",
            &target.uri,
            b" HTTP/",
            version.as_bytes(),
            b"\r\n",
        ] {
            head.extend(part);
        }
        let mut own: Vec<(&[u8], Vec<u8>, bool)> = vec![
            (b"Host", target.host.clone(), false),
            (b"Connection", b"close".into(), false),
        ];
        match framing {
            Framing::Length(size) => {
                own.push((b"Content-Length", size.to_string().into(), size > 0));
            }
            Framing::Chunked => own.push((b"Transfer-Encoding", b"chunked".into(), true)),
            _ => (),
        }
        let mut upgrades = false;
        self.send_fields(&settings.proxy, cache, &own, true, &mut |name, value| {
            for part in [name, b": ", value, b"\r\n"] {
                head.extend(part);
            }
            // That of the client stays here, so this one is from proxy_set_header.
            upgrades |= name.eq_ignore_ascii_case(b"upgrade");
        });
        head.extend(b"\r\n");
        (head, upgrades)
    }
    /// Give each field of a request for another server to `line`: those of the directives, those
    /// of this side, unless a directive has them and they are not needed all the same, and those
    /// of the client. `is_framed` tells whether they say how long the body is.
    pub fn send_fields(
        &mut self,
        onward: &Onward,
        cache: Option<&Caching>,
        own: &[(&[u8], Vec<u8>, bool)],
        is_framed: bool,
        line: &mut dyn FnMut(&[u8], &[u8]),
    ) {
        let mut set: Vec<&[u8]> = Vec::new();
        for (name, value) in onward.set_header.iter() {
            set.push(name);
            let is_frame = is_framed
                && [&b"content-length"[..], b"transfer-encoding"]
                    .iter()
                    .any(|known| name.eq_ignore_ascii_case(known));
            let value = on_one_line(self.expand(value));
            if !value.is_empty() && !name.is_empty() && !is_frame {
                line(name, &value);
            }
        }
        let is_set = |name: &[u8]| set.iter().any(|known| known.eq_ignore_ascii_case(name));
        for (name, value, is_needed) in own {
            if *is_needed || !is_set(name) {
                line(name, value);
            }
        }
        for (name, value) in cache.map(|own| own.questions(self)).unwrap_or_default() {
            if !is_set(name) {
                line(name, value);
            }
        }
        if !onward.pass_request_headers {
            return;
        }
        // HTTP/2 lets a client cut its cookies up, and before HTTP/2 there is one field of
        // them: RFC 9113 section 8.2.3.
        let mut cookies: Vec<&[u8]> = Vec::new();
        let needs_whole = self.needs_whole();
        for (name, lower, value) in self.request.raw_fields() {
            const OURS: [&[u8]; 9] = [
                b"host",
                b"connection",
                b"keep-alive",
                b"te",
                b"transfer-encoding",
                b"upgrade",
                b"expect",
                b"content-length",
                b"http2-settings",
            ];
            if OURS.contains(&lower)
                || is_set(lower)
                || cache.is_some() && is_ours(lower)
                || needs_whole && is_of_part(lower)
            {
                continue;
            }
            match lower == b"cookie" && self.request.is_framed() {
                true => cookies.push(value),
                false => line(name, value),
            }
        }
        if !cookies.is_empty() {
            line(b"cookie", &cookies.join(&b"; "[..]));
        }
    }
    pub fn upstream_method(&mut self, settings: &Settings, protocol: Protocol) -> Vec<u8> {
        let method = settings.proxy_method.as_ref();
        let method = method.filter(|_| protocol == Protocol::Http);
        let method = method.map(|method| self.expand(method));
        let is_right = |method: &Vec<u8>| bu_http::token(method);
        method
            .filter(is_right)
            .unwrap_or_else(|| self.method.clone())
    }

    /// Whether the client asked for a part of an answer, as GET and HEAD can, and the other server
    /// did not hear of it, since something here needs the whole. Where the configuration speaks for
    /// the client, that counts.
    pub fn kept_range(&self, onward: &Onward) -> bool {
        let mut names = onward.set_header.iter().map(|(name, _)| &name[..]);
        let is_said = names.any(|name| name.eq_ignore_ascii_case(b"range"))
            || onward.param.iter().any(|own| own.name == b"HTTP_RANGE");
        self.needs_whole()
            && matches!(&self.method[..], b"GET" | b"HEAD")
            && onward.pass_request_headers
            && !is_said
            && self.request.field("range").is_some()
    }
    /// Turn the head of an answer into what the client gets of it.
    pub fn reply_of(&mut self, head: &Head, pass: &Pass, settings: &Settings) -> Reply {
        let mut reply = Reply {
            status: head.status,
            length: head.length,
            ..Reply::default()
        };
        let onward = settings.onward(pass.protocol);
        let is_http = pass.protocol == Protocol::Http;
        let is_server = is_http || pass.protocol == Protocol::Grpc;
        let mut fields = Vec::with_capacity(head.fields.len());
        for (name, value) in &head.fields {
            let lower = name.to_ascii_lowercase();
            let shows = |list: &[Vec<u8>]| list.iter().any(|own| own.eq_ignore_ascii_case(name));
            let is_hidden = matches!(
                &lower[..],
                b"x-accel-expires"
                    | b"x-accel-redirect"
                    | b"x-accel-limit-rate"
                    | b"x-accel-buffering"
                    | b"x-accel-charset"
            ) || match is_server {
                true => matches!(&lower[..], b"date" | b"server") || is_http && lower == b"x-pad",
                false => lower == b"status" && pass.protocol != Protocol::Uwsgi,
            };
            if is_hidden && !shows(&onward.pass_header) || shows(&onward.hide_header) {
                continue;
            }
            match &lower[..] {
                b"connection" | b"keep-alive" | b"transfer-encoding" | b"content-length" => {
                    continue
                }
                b"content-type" => {
                    reply.kind = Some(value.clone());
                    continue;
                }
                b"content-encoding" => reply.is_packed = !value.is_empty(),
                b"last-modified" => reply.modified = bu_http::date::parse(value),
                b"etag" => reply.etag = String::from_utf8(value.clone()).ok(),
                b"accept-ranges" if onward.force_ranges => continue,
                b"location" if is_http => {
                    if let Some(to) = self.redirected(value, pass, settings) {
                        // A path that came of a change names this server, as one of its own does.
                        if to.starts_with(b"/") && settings.absolute_redirect {
                            self.location = Some(Location::new(to));
                        } else {
                            fields.push((name.clone(), to));
                        }
                        continue;
                    }
                }
                b"refresh" if is_http => {
                    let place = value
                        .windows(4)
                        .position(|part| part.eq_ignore_ascii_case(b"url="));
                    if let Some(place) = place.map(|place| place + 4) {
                        if let Some(to) = self.redirected(&value[place..], pass, settings) {
                            fields.push((name.clone(), [&value[..place], &to].concat()));
                            continue;
                        }
                    }
                }
                b"set-cookie" if is_http => {
                    fields.push((name.clone(), self.cookie(value, settings)));
                    continue;
                }
                _ => (),
            }
            fields.push((name.clone(), value.clone()));
        }
        reply.theirs = Some(Theirs {
            reason: head.reason.clone(),
            fields,
        });
        reply
    }

    /// What proxy_redirect makes of an address, if any of its rules fits.
    fn redirected(&mut self, value: &[u8], pass: &Pass, settings: &Settings) -> Option<Vec<u8>> {
        for swap in settings.proxy_redirect.iter() {
            let (from, to) = match swap {
                Swap::Default => {
                    if matches!(pass.to, To::Open(_)) {
                        continue;
                    }
                    match pass.uri.is_some() {
                        true => (pass.url.clone(), Value::text(&pass.location)),
                        false => ([&pass.url[..], b"/"].concat(), Value::text(b"/")),
                    }
                }
                Swap::Text(from, to) => (self.expand(from), to.clone()),
                Swap::Like(pattern, to) => {
                    let Some(groups) = pattern.captures(value) else {
                        continue;
                    };
                    self.matched(pattern, value.into(), groups);
                    return Some(on_one_line(self.expand(to)));
                }
            };
            if let Some(rest) = value.strip_prefix(&from[..]) {
                return Some(on_one_line([&self.expand(&to)[..], rest].concat()));
            }
        }
        None
    }

    /// A cookie with what proxy_cookie_domain, _path, and _flags make of it.
    fn cookie(&mut self, value: &[u8], settings: &Settings) -> Vec<u8> {
        let (domains, paths) = (&settings.proxy_cookie_domain, &settings.proxy_cookie_path);
        if domains.is_empty() && paths.is_empty() && settings.proxy_cookie_flags.is_empty() {
            return value.into();
        }
        let mut has_changed = false;
        let mut parts: Vec<(Vec<u8>, Option<Vec<u8>>)> = Vec::new();
        for part in value.split(|byte| *byte == b';').map(<[u8]>::trim_ascii) {
            let end = part.iter().position(|byte| *byte == b'=');
            let (name, value) = match end {
                Some(end) => (&part[..end], Some(part[end + 1..].to_vec())),
                None => (part, None),
            };
            let (name, mut value) = (name.trim_ascii_end().to_vec(), value);
            if let Some(old) = value.as_ref().filter(|_| !parts.is_empty()) {
                let swapped = match () {
                    () if name.eq_ignore_ascii_case(b"domain") => self.swapped(old, domains, true),
                    () if name.eq_ignore_ascii_case(b"path") => self.swapped(old, paths, false),
                    () => None,
                };
                if let Some(new) = swapped {
                    (value, has_changed) = (Some(new), true);
                }
            }
            parts.push((name, value));
        }
        let cookie = parts[0].0.clone();
        for flags in settings.proxy_cookie_flags.iter() {
            let fits = match &flags.cookie {
                Named::Text(name) => self.expand(name).eq_ignore_ascii_case(&cookie),
                Named::Like(pattern) => {
                    let groups = pattern.captures(&cookie);
                    let fits = groups.is_some();
                    if let Some(groups) = groups {
                        self.matched(pattern, cookie.clone(), groups);
                    }
                    fits
                }
            };
            if !fits {
                continue;
            }
            for flag in &flags.flags {
                let flag = self.expand(flag);
                let (is_off, word) = match flag.strip_prefix(b"no") {
                    Some(word) => (true, word),
                    None => (false, &flag[..]),
                };
                let (name, value): (&[u8], _) = match (word, is_off) {
                    (b"secure", _) => (b"Secure", None),
                    (b"httponly", _) => (b"HttpOnly", None),
                    (b"samesite", _) => (b"SameSite", None),
                    (b"samesite=strict", false) => (b"SameSite", Some(b"Strict".to_vec())),
                    (b"samesite=lax", false) => (b"SameSite", Some(b"Lax".to_vec())),
                    (b"samesite=none", false) => (b"SameSite", Some(b"None".to_vec())),
                    _ => {
                        let flag = crate::log::shown(&flag);
                        let text = format!("invalid proxy_cookie_flags flag \"{flag}\"");
                        self.log(Level::Error, &text);
                        continue;
                    }
                };
                has_changed = true;
                let is_it = |known: &[u8]| known.eq_ignore_ascii_case(name);
                let place = parts.iter().skip(1).position(|(known, _)| is_it(known));
                match (place, is_off) {
                    (Some(place), true) => drop(parts.remove(place + 1)),
                    (Some(place), false) => parts[place + 1].1 = value,
                    (None, true) => (),
                    (None, false) => parts.push((name.into(), value)),
                }
            }
            break;
        }
        if !has_changed {
            return value.into();
        }
        let shown = |(name, value): &(Vec<u8>, Option<Vec<u8>>)| match value {
            Some(value) => [name, &b"="[..], value].concat(),
            None => name.clone(),
        };
        on_one_line(parts.iter().map(shown).collect::<Vec<_>>().join(&b"; "[..]))
    }
    fn swapped(&mut self, value: &[u8], swaps: &[Swap], is_domain: bool) -> Option<Vec<u8>> {
        for swap in swaps {
            match swap {
                Swap::Default => (),
                Swap::Text(from, to) if is_domain => {
                    let from = self.expand(from);
                    let plain = |name: &[u8]| name.strip_prefix(b".").unwrap_or(name).to_vec();
                    if plain(&from).eq_ignore_ascii_case(&plain(value)) {
                        // The dot of the cookie stays, and no other one counts.
                        let dot = &value[..value.len() - plain(value).len()];
                        return Some([dot, &plain(&self.expand(to))].concat());
                    }
                }
                Swap::Text(from, to) => {
                    let from = self.expand(from);
                    if let Some(rest) = value.strip_prefix(&from[..]) {
                        return Some([&self.expand(to)[..], rest].concat());
                    }
                }
                Swap::Like(pattern, to) => {
                    if let Some(groups) = pattern.captures(value) {
                        self.matched(pattern, value.into(), groups);
                        return Some(self.expand(to));
                    }
                }
            }
        }
        None
    }
}
fn named(url: &Url) -> (Option<Vec<u8>>, Option<Vec<u8>>) {
    let (host, port) = url.names();
    (Some(host), Some(port))
}
/// A URI whose bytes cannot end the line or its part of it, whatever variables put there.
fn only_plain(uri: Vec<u8>) -> Vec<u8> {
    let mut out = Vec::with_capacity(uri.len());
    for byte in uri {
        match byte {
            0..=b' ' | 0x7f => out.extend(format!("%{byte:02X}").as_bytes()),
            byte => out.push(byte),
        }
    }
    out
}

/// What an answer has that came from another server.
#[derive(Default)]
pub struct Theirs {
    pub reason: Vec<u8>,
    pub fields: Vec<(Vec<u8>, Vec<u8>)>,
}
impl Theirs {
    fn is(name: &[u8], other: &str) -> bool {
        name.eq_ignore_ascii_case(other.as_bytes())
    }
    pub fn has(&self, name: &str) -> bool {
        self.fields.iter().any(|(known, _)| Self::is(known, name))
    }
    /// The value of a field that is there once.
    pub fn only(&self, name: &str) -> Option<&[u8]> {
        let mut all = self
            .fields
            .iter()
            .filter(|(known, _)| Self::is(known, name));
        all.next()
            .filter(|_| all.next().is_none())
            .map(|(_, value)| &value[..])
    }
    pub fn remove(&mut self, name: &str) {
        self.fields.retain(|(known, _)| !Self::is(known, name));
    }
    /// Give a field that is there another value. False means that it is not.
    pub fn replace(&mut self, name: &str, value: &[u8]) -> bool {
        let Some(place) = self
            .fields
            .iter()
            .position(|(known, _)| Self::is(known, name))
        else {
            return false;
        };
        let (known, _) = self.fields.remove(place);
        self.remove(name);
        self.fields.insert(place, (known, value.into()));
        true
    }
}

/// Whether a value has a variable whose value a part of the text could be.
pub fn has_variables(value: &Value) -> bool {
    value
        .0
        .iter()
        .any(|part| matches!(part, Part::Var(_) | Part::Group(_)))
}
/// The body that a request has: none, one of a known size, or chunks.
pub fn framing(length: Length, size: u64, is_whole: bool) -> Framing {
    match length {
        Length::Nothing => Framing::None,
        Length::Bytes(length) => Framing::Length(length),
        Length::Chunked if is_whole => Framing::Length(size),
        Length::Chunked => Framing::Chunked,
    }
}

#[test]
fn heads_of_answers() {
    let read = |text: &str| Head::read(text.as_bytes());
    let text =
        "HTTP/1.1 200 All right\r\nContent-Length: 3\nA:b\r\nConnection: x, Close\r\n\r\nabc";
    let (head, size) = read(text).unwrap().unwrap();
    assert_eq!(
        (size, head.status, head.length),
        (text.len() - 3, 200, Some(3))
    );
    assert_eq!((&head.reason[..], head.closes), (&b"All right"[..], true));
    assert_eq!(head.field("a"), Some(&b"b"[..]));
    assert_eq!(read(&text[..size - 1]), Ok(None));
    let (head, _) = read("HTTP/1.0 204\r\nConnection: keep-alive\r\n\r\n")
        .unwrap()
        .unwrap();
    assert_eq!((head.status, head.closes), (204, false));
    // Whatever could make two readers see two answers is none.
    for bad in [
        "<html>",
        "HTTP/1.1 20\r\n",
        "HTTP/1.1 2000 a\r\n",
        "HTTP/1.1 200 a\rB: c\r\n",
        "HTTP/1.1 200\r\nA b: c\r\n",
        "HTTP/1.1 200\r\nA : c\r\n",
        "HTTP/1.1 200\r\nA: b\r\n c\r\n",
        "HTTP/1.1 200\r\nA\r\n",
        "HTTP/1.1 200\r\nA: \0\r\n",
        "HTTP/1.1 200\r\nContent-Length: +1\r\n",
        "HTTP/1.1 200\r\nContent-Length: 1\r\nContent-Length: 1\r\n",
        "HTTP/1.1 200\r\nTransfer-Encoding: gzip, chunked\r\n",
        "HTTP/1.1 200\r\nContent-Length: 1\r\nTransfer-Encoding: chunked\r\n\r\n",
    ] {
        assert!(read(bad).is_err(), "{bad:?}");
    }
}
#[test]
fn addresses_of_servers() {
    let parse = |word: &str| Url::parse(word.as_bytes());
    let url = |host: &str, port, uri: Option<&str>| {
        Ok(Url {
            host: host.into(),
            port,
            uri: uri.map(Into::into),
            is_safe: false,
        })
    };
    assert_eq!(parse("a:1/b?c"), url("a", Some(1), Some("/b?c")));
    assert_eq!(parse("[::1]"), url("[::1]", None, None));
    assert_eq!(parse("unix:/a:/b"), url("unix:/a", None, Some("/b")));
    assert_eq!(parse("unix:/a:"), url("unix:/a", None, None));
    assert_eq!(parse("a?b"), url("a", None, Some("/?b")));
    for bad in ["", "a:", "a:0", "a:65536", "[::1", "[::1]x", "unix:", ":1"] {
        assert!(parse(bad).is_err(), "{bad}");
    }
    let program = |word: &str| Url::of_program(word.as_bytes());
    assert_eq!(program("unix:/a:8.4"), url("unix:/a:8.4", None, None));
    assert_eq!(program("a:1"), url("a", Some(1), None));
    for bad in ["a:1/b", "unix:"] {
        assert!(program(bad).is_err(), "{bad}");
    }
}
