//! The values of variables for one request.
use crate::{
    caching::Kept,
    cgi::Script,
    conf::{Level, Lookup},
    listen::Address,
    log::{escape, since_epoch, Format},
    serve::Exchange,
    value::{Part, Source, Tell, Value, Var},
};
use std::{fmt::Write as _, net::SocketAddr, rc::Rc};

/// What else `once` works out, behind the numbers of all variables.
pub const LINK: usize = usize::MAX;
pub const ROOT: usize = usize::MAX - 1;

/// The value of an argument of a query, as it came.
pub fn argument<'a>(args: &'a [u8], name: &[u8]) -> Option<&'a [u8]> {
    args.split(|byte| *byte == b'&').find_map(|pair| {
        let (known, value) = pair.split_at_checked(name.len())?;
        value
            .strip_prefix(b"=")
            .filter(|_| known.eq_ignore_ascii_case(name))
    })
}

fn port(address: Option<SocketAddr>) -> Option<Vec<u8>> {
    address.map(|address| address.port().to_string().into())
}

/// The values of the fields of one name, one after the other. Dashes stand for underscores in
/// names of variables.
fn join<'a>(
    fields: impl Iterator<Item = (&'a [u8], &'a [u8])>,
    name: &[u8],
    by: &[u8],
) -> Option<Vec<u8>> {
    let fits = |known: &[u8]| {
        let letter = |byte: &u8| match byte {
            b'-' => b'_',
            byte => byte.to_ascii_lowercase(),
        };
        known.len() == name.len() && known.iter().map(letter).eq(name.iter().copied())
    };
    let mut joined: Option<Vec<u8>> = None;
    for (_, value) in fields.filter(|(known, _)| fits(known)) {
        match &mut joined {
            Some(joined) => joined.extend([by, value].concat()),
            None => joined = Some(value.into()),
        }
    }
    joined
}
/// The fields of a head or of a trailer that goes out. The first line of a head has no colon.
fn sent(head: &[u8]) -> impl Iterator<Item = (&[u8], &[u8])> {
    head.split(|byte| *byte == b'\n').filter_map(|line| {
        let colon = line.iter().position(|byte| *byte == b':')?;
        Some((&line[..colon], line[colon + 1..].trim_ascii()))
    })
}

/// The fields of the answer of another server, for `join`.
fn upstream_fields(fields: &[(Vec<u8>, Vec<u8>)]) -> impl Iterator<Item = (&[u8], &[u8])> {
    fields.iter().map(|(name, value)| (&name[..], &value[..]))
}

impl Exchange {
    /// The text of a value with its variables filled in.
    pub fn expand(&mut self, value: &Value) -> Vec<u8> {
        let mut out = Vec::new();
        for part in value.0.iter() {
            self.part(part, &mut out);
        }
        out
    }
    pub fn part(&mut self, part: &Part, out: &mut Vec<u8>) {
        match part {
            Part::Text(text) => out.extend(text),
            Part::Group(number) => out.extend(self.group(*number).unwrap_or_default()),
            Part::Var(var) => out.extend(self.value(var).unwrap_or_default()),
        }
    }
    /// A group of the last pattern that matched.
    pub fn group(&self, number: usize) -> Option<&[u8]> {
        let (text, groups) = self.groups.as_deref()?;
        text.get(groups.get(number)?.clone()?)
    }

    /// The value of a variable, or nothing where there is none.
    pub fn value(&mut self, var: &Var) -> Option<Vec<u8>> {
        let request = &self.request;
        let text = |text: String| Some(text.into_bytes());
        match var {
            Var::Args => self.args.clone(),
            Var::BinaryRemoteAddr => match self.address() {
                Some(std::net::IpAddr::V4(address)) => Some(address.octets().into()),
                Some(std::net::IpAddr::V6(address)) => Some(address.octets().into()),
                None => Some(b"unix:".into()),
            },
            Var::BodyBytesSent => text(self.sent.saturating_sub(self.around).to_string()),
            Var::BytesSent => text(self.sent.to_string()),
            Var::Connection => text(self.link.number.to_string()),
            Var::ConnectionRequests => text(self.number.to_string()),
            Var::ConnectionTime => text(seconds(self.link.started.elapsed())),
            Var::ContentLength => match request.field("content-length") {
                Some(length) => Some(length.into()),
                // The size of chunks is known once all of them are here.
                None if self.has_upload && self.is_uploaded && self.uploaded > 0 => {
                    text(self.uploaded.to_string())
                }
                None => None,
            },
            Var::ContentType => request.field("content-type").map(<[u8]>::to_vec),
            Var::Date(is_local) => Some(self.time_as(crate::ssi::FORM, *is_local)),
            Var::DocumentRoot => Some(self.root()),
            Var::ForwardedFor => {
                let mut list =
                    join(request.fields(), b"x_forwarded_for", b", ").unwrap_or_default();
                if !list.is_empty() {
                    list.extend(b", ");
                }
                list.extend(self.client().bytes());
                Some(list)
            }
            Var::GzipRatio => {
                let (whole, packed) = self.packed.filter(|(_, packed)| *packed != 0)?;
                let ratio = whole as u128 * 100 / u128::from(packed);
                text(format!("{}.{:02}", ratio / 100, ratio % 100))
            }
            Var::Host => Some(match &request.host {
                Some(host) => host.clone(),
                None => self.server_name().into(),
            }),
            Var::Hostname => Some(self.config.hostname.clone()),
            Var::IsArgs => Some(match self.args.as_deref() {
                None | Some(b"") => Vec::new(),
                Some(_) => b"?".into(),
            }),
            Var::LimitConnStatus | Var::LimitReqStatus => {
                let limit = match var {
                    Var::LimitConnStatus => self.connection_limit,
                    _ => self.request_limit,
                };
                limit.map(|(verdict, is_dry)| verdict.name(is_dry).into())
            }
            Var::LimitRate => text(self.rate.unwrap_or(0).to_string()),
            Var::Msec => {
                let now = since_epoch();
                text(format!("{}.{:03}", now.as_secs(), now.subsec_millis()))
            }
            Var::NginxVersion => Some(crate::VERSION.into()),
            Var::Pid => text(std::process::id().to_string()),
            Var::Pipe => Some(
                if self.link.pipelined.get() {
                    b"p"
                } else {
                    b"."
                }
                .into(),
            ),
            Var::RealpathRoot => {
                let root = self.root();
                let path = std::path::Path::new(
                    <std::ffi::OsStr as std::os::unix::ffi::OsStrExt>::from_bytes(&root),
                );
                let path = std::fs::canonicalize(path).ok()?;
                Some(std::os::unix::ffi::OsStringExt::into_vec(
                    path.into_os_string(),
                ))
            }
            Var::RemoteAddr => text(self.client()),
            Var::RemotePort => match self.real {
                Some((_, port)) => text(port.map_or(String::new(), |port| port.to_string())),
                None => port(self.link.peer.get()),
            },
            Var::RealipAddr => text(self.link.client()),
            Var::RealipPort => port(self.link.peer.get()),
            Var::Connections(doing) => text(self.connected(*doing).to_string()),
            Var::Browser(is_modern) => {
                let settings = self.settings();
                let value = match is_modern {
                    true => &settings.modern_browser_value,
                    false => &settings.ancient_browser_value,
                };
                Some(if self.is_modern() == *is_modern {
                    value.to_vec()
                } else {
                    Vec::new()
                })
            }
            Var::Msie => Some(if self.is_msie() { "1" } else { "" }.into()),
            Var::InvalidReferer => Some(if self.is_referred() { "" } else { "1" }.into()),
            Var::RemoteUser => {
                crate::access::credentials(request.field("authorization")?).map(|(user, _)| user)
            }
            Var::Request => Some(request.line())
                .filter(|line| !line.is_empty())
                .map(<[u8]>::to_vec),
            Var::RequestCompletion => Some(if self.is_complete { &b"OK"[..] } else { b"" }.into()),
            Var::RequestFilename => {
                let path = self.path.clone();
                Some(self.file_path(&path))
            }
            Var::RequestId => {
                let id = self.id.get_or_insert_with(|| {
                    let mut bytes = [0; 16];
                    let _ = bu_sys::random_bytes(&mut bytes);
                    u128::from_ne_bytes(bytes)
                });
                text(format!("{id:032x}"))
            }
            Var::RequestLength => text(self.length.to_string()),
            Var::RequestMethod if self.is_inner => Some(self.asked_method.clone()),
            Var::RequestMethod => Some(&self.method)
                .filter(|method| !method.is_empty())
                .cloned(),
            Var::RequestTime => text(seconds(self.started.elapsed())),
            Var::RequestUri => Some(request.target())
                .filter(|target| !target.is_empty())
                .map(<[u8]>::to_vec),
            Var::Http2 => Some(match (request.version, self.link.has_tls()) {
                (20, true) => b"h2".into(),
                (20, false) => b"h2c".into(),
                _ => Vec::new(),
            }),
            Var::Http3 => Some(match request.version {
                9 | 30 if self.link.is_plain.get() => b"hq".into(),
                30 => b"h3".into(),
                _ => Vec::new(),
            }),
            Var::Scheme => Some(self.link.scheme().into()),
            Var::Https => Some(if self.link.has_tls() { &b"on"[..] } else { b"" }.into()),
            Var::Transport => self.talk.as_ref().map(|talk| match talk.is_datagram {
                true => b"UDP".into(),
                false => b"TCP".into(),
            }),
            Var::Preread(hint) => self.talk.as_ref()?.hello.value(*hint),
            Var::Tls(fact) => fact.of(self.link.agreed.get()?),
            Var::Early => self.link.is_early.get().then(|| b"1".to_vec()),
            Var::SecureLink => self.secure_link(),
            Var::SecureLinkExpires => self.link_end.clone(),
            Var::SliceRange => self.slice_range(),
            Var::UidGot => self.got_id(),
            Var::UidSet => self.set_id(),
            Var::ServerAddr => Some(match &self.link.address {
                Address::Local(_) => self.link.address.to_string().into(),
                Address::Net(address) => {
                    let address = self.link.local.unwrap_or(*address);
                    address.ip().to_canonical().to_string().into()
                }
            }),
            Var::OriginAddr(is_server) | Var::OriginPort(is_server) => {
                let origin = self.link.origin.get()?;
                let end = match is_server {
                    true => &origin.server,
                    false => &origin.client,
                };
                match (var, end.port) {
                    (Var::OriginAddr(_), _) => text(end.text.clone()),
                    (_, 0) => Some(Vec::new()),
                    (_, port) => text(port.to_string()),
                }
            }
            Var::OriginFact(fact) => {
                let origin = self.link.origin.get()?;
                let error = match fact {
                    Ok(fact) => match origin.fact(*fact) {
                        Ok(value) => return value,
                        Err(()) => "broken PROXY protocol TLV".into(),
                    },
                    Err((what, name)) => format!("{what} PROXY protocol TLV \"{name}\""),
                };
                self.log(Level::Error, &error);
                None
            }
            Var::ServerName => Some(self.server_name().into()),
            Var::ServerPort => match &self.link.address {
                Address::Local(_) => Some(Vec::new()),
                Address::Net(address) => port(self.link.local.or(Some(*address))),
            },
            Var::ServerProtocol => Some(request.protocol())
                .filter(|name| !name.is_empty())
                .map(<[u8]>::to_vec),
            Var::Status => text(format!("{:03}", self.status)),
            Var::TimeIso => Some(self.clock.now().iso.clone().into()),
            Var::TimeLocal => Some(self.clock.now().local.clone().into()),
            Var::Uri => Some(&self.path).filter(|path| !path.is_empty()).cloned(),
            Var::Empty => Some(Vec::new()),

            Var::CacheModified if self.kept == Some(Kept::Expired) => self.known[0].clone(),
            Var::CacheEtag if self.kept == Some(Kept::Expired) => self.known[1].clone(),
            Var::CacheModified | Var::CacheEtag => None,
            Var::CacheStatus => self.kept.map(|kept| kept.name().into()),
            Var::Argument(name) => argument(self.args.as_deref()?, name).map(<[u8]>::to_vec),
            Var::Cookie(name) => request.cookie(name).map(|rest| {
                let end = rest.iter().position(|byte| *byte == b';');
                rest[..end.unwrap_or(rest.len())].trim_ascii_end().into()
            }),
            Var::Field(name) => {
                let by: &[u8] = if name == b"cookie" { b"; " } else { b", " };
                join(request.fields(), name, by)
            }
            Var::SentField(name) => join(sent(&self.head), name, b", "),
            Var::SentTrailer(name) => join(sent(&self.trailer), name, b", "),
            Var::Body => {
                let body = self.upload.whole().filter(|body| !body.is_empty());
                body.filter(|_| self.has_upload).map(<[u8]>::to_vec)
            }
            Var::BodyFile => self.upload.path().map(<[u8]>::to_vec),
            Var::FastcgiScriptName | Var::FastcgiPathInfo => {
                let settings = self.settings();
                let (name, rest) = Script {
                    index: settings.fastcgi_index.as_deref(),
                    split: settings.fastcgi_split_path_info.as_deref(),
                }
                .of(&self.path);
                Some(match var {
                    Var::FastcgiScriptName => name,
                    _ => rest,
                })
            }
            Var::ProxyHost => self.proxy_host.clone(),
            Var::ProxyPort => self.proxy_port.clone(),
            Var::Upstream(tell) => self.attempted(*tell),
            Var::UpstreamField(name) => join(upstream_fields(&self.upstream_fields), name, b", "),
            Var::UpstreamTrailer(name) => {
                join(upstream_fields(&self.upstream_trailer), name, b", ")
            }
            Var::UpstreamCookie(name) => {
                let is_cookie = |(known, _): &(&[u8], _)| known.eq_ignore_ascii_case(b"set-cookie");
                let mut cookies = upstream_fields(&self.upstream_fields).filter(is_cookie);
                cookies.find_map(|(_, cookie)| {
                    let pair = cookie.split(|byte| *byte == b';').next()?;
                    let end = pair.iter().position(|byte| *byte == b'=')?;
                    let fits = pair[..end].eq_ignore_ascii_case(name);
                    fits.then(|| pair[end + 1..].into())
                })
            }
            Var::Own(number) => self.own_value(*number),
        }
    }
    /// One value of each server that had the request, with a colon behind each URI.
    fn attempted(&self, tell: Tell) -> Option<Vec<u8>> {
        let mut out = String::new();
        for (number, attempt) in self.attempts.iter().enumerate() {
            if number > 0 {
                out += if attempt.is_first { " : " } else { ", " };
            }
            let time = |time: Option<_>| time.map_or("-".into(), seconds);
            out += &match tell {
                Tell::Address => attempt.address.clone(),
                Tell::Status => attempt
                    .status
                    .map_or("-".into(), |code| format!("{code:03}")),
                Tell::Sent => attempt.sent.to_string(),
                Tell::Received => attempt.received.to_string(),
                Tell::Length => attempt.length.to_string(),
                Tell::Connected => time(attempt.connected),
                Tell::Answered => time(attempt.answered),
                Tell::Ended => time(attempt.ended),
            };
        }
        (!out.is_empty()).then(|| out.into())
    }
    fn own_value(&mut self, number: usize) -> Option<Vec<u8>> {
        if let Some(Some(value)) = self.own.get(number) {
            return Some(value.clone());
        }
        let config = Rc::clone(&self.config);
        if let Source::Map(number_of_map) = config.names.sources[number] {
            let map = &config.maps[number_of_map];
            let name = &config.names.names[number];
            return self.once(number, name, |x| x.looked_up(number, map));
        }
        if let Some(var) = &config.stands[number] {
            return self.value(var);
        }
        if config.names.sources[number] == Source::Given
            && self.settings().uninitialized_variable_warn
        {
            let text = format!(
                "using uninitialized \"{}\" variable",
                config.names.names[number]
            );
            let text = if self.is_over {
                text + " while logging request"
            } else {
                text
            };
            self.log(Level::Warn, &text);
        }
        Some(Vec::new())
    }
    /// The value that a map, split_clients, or geo has for a variable now.
    fn looked_up(&mut self, number: usize, lookup: &Lookup) -> Vec<u8> {
        let (value, stays) = match lookup {
            Lookup::Map(map) => {
                let key = self.expand(&map.of);
                let value = match map.names.find(&key.to_ascii_lowercase(), &key) {
                    Some(found) => {
                        if let Some((pattern, groups)) = found.by {
                            self.matched(pattern, key, groups);
                        }
                        self.expand(found.value)
                    }
                    None => self.expand(&map.default),
                };
                (value, !map.is_volatile)
            }
            Lookup::Split(of, shares) => (shares.of(&self.expand(of)), true),
            Lookup::Geo(geo) => (self.place_of(geo), true),
        };
        if stays {
            self.set_own(number, value.clone());
        }
        value
    }
    /// Work a value out, unless that is under way already: one that needs itself has none.
    pub fn once<T>(
        &mut self,
        number: usize,
        name: &str,
        work: impl FnOnce(&mut Self) -> T,
    ) -> Option<T> {
        if self.under_way.contains(&number) {
            let text = format!("cycle while evaluating variable \"{name}\"");
            self.log(Level::Error, &text);
            return None;
        }
        self.under_way.push(number);
        let value = work(self);
        self.under_way.pop();
        Some(value)
    }
    pub fn set_own(&mut self, number: usize, value: Vec<u8>) {
        if self.own.len() <= number {
            self.own.resize(self.config.names.names.len(), None);
        }
        self.own[number] = Some(value);
    }
    /// Keep the groups of a match, and give the variables of its named ones their values.
    pub fn matched(
        &mut self,
        pattern: &crate::value::Pattern,
        text: Vec<u8>,
        groups: bu_pcre::Captures,
    ) {
        for (group, number) in &pattern.groups {
            let value = groups
                .get(*group)
                .cloned()
                .flatten()
                .map_or(&b""[..], |span| &text[span]);
            self.set_own(*number, value.into());
        }
        self.groups = Some(Box::new((text, groups)));
    }

    /// Write the line of a log.
    pub fn log_line(&mut self, format: &Format) -> Vec<u8> {
        let mut line = Vec::with_capacity(200);
        for part in format.value.0.iter() {
            match part {
                Part::Text(text) => line.extend(text),
                Part::Group(number) => escape(format.escape, self.group(*number), &mut line),
                Part::Var(var) => {
                    let value = self.value(var);
                    escape(format.escape, value.as_deref(), &mut line);
                }
            }
        }
        line.push(b'\n');
        line
    }
}

/// Seconds with three digits behind the point.
fn seconds(time: std::time::Duration) -> String {
    let mut text = String::new();
    let _ = write!(text, "{}.{:03}", time.as_secs(), time.subsec_millis());
    text
}

/// Say whether a log line has to be written at all.
pub fn is_wanted(value: &[u8]) -> bool {
    !value.is_empty() && value != b"0"
}

#[test]
fn arguments_and_fields() {
    let args = b"a=1&Bc=x%20y&d&e=";
    assert_eq!(argument(args, b"bc"), Some(&b"x%20y"[..]));
    assert_eq!(argument(args, b"d"), None);
    assert_eq!(argument(args, b"e"), Some(&b""[..]));
    let head = b"HTTP/1.1 200 OK\r\nCache-Control: a\r\ncache-control: b\r\n\r\n";
    assert_eq!(
        join(sent(head), b"cache_control", b", "),
        Some(b"a, b".to_vec())
    );
    assert_eq!(join(sent(head), b"cache", b", "), None);
    let trailer = b"X-One: 1\r\nX-Two: 2\r\n";
    assert_eq!(join(sent(trailer), b"x_one", b", "), Some(b"1".to_vec()));
    let mut line = Vec::new();
    escape(crate::log::Escape::Default, Some(b"\"\xe9"), &mut line);
    assert_eq!(line, b"\\x22\\xE9");
}
