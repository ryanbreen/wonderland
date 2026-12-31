//! Text with variables in it, and patterns that set variables.
use crate::{callers::Detail, conf::World, proxied, tally::Doing, tls::Fact};
use bu_pcre::{Captures, Options, Regex};
use std::{collections::HashMap, rc::Rc};

/// A variable that the server has a value for.
#[derive(Clone, Debug, PartialEq)]
pub enum Var {
    Args,
    BinaryRemoteAddr,
    /// Whether the browser is modern, or that it is not.
    Browser(bool),
    BodyBytesSent,
    BytesSent,
    CacheEtag,
    CacheModified,
    CacheStatus,
    Connection,
    ConnectionRequests,
    ConnectionTime,
    ContentLength,
    ContentType,
    /// The time, of the server or of Greenwich, as a page has it.
    Date(bool),
    DocumentRoot,
    ForwardedFor,
    GzipRatio,
    Host,
    Hostname,
    Http2,
    Http3,
    IsArgs,
    LimitConnStatus,
    LimitRate,
    LimitReqStatus,
    Msec,
    NginxVersion,
    Pid,
    Pipe,
    /// The address and the port of the connection, whatever a field says of the client.
    RealipAddr,
    RealipPort,
    /// The connections of all workers that do this, or all.
    Connections(Option<Doing>),
    InvalidReferer,
    Msie,
    RealpathRoot,
    RemoteAddr,
    RemotePort,
    RemoteUser,
    Request,
    RequestCompletion,
    RequestFilename,
    RequestId,
    RequestLength,
    RequestMethod,
    RequestTime,
    RequestUri,
    Scheme,
    SecureLink,
    /// Whether the request came as early data, and the handshake is not over.
    Early,
    SecureLinkExpires,
    SliceRange,
    ServerAddr,
    ServerName,
    ServerPort,
    ServerProtocol,
    Status,
    TimeIso,
    TimeLocal,
    UidGot,
    UidSet,
    Uri,
    /// "on" with TLS.
    Https,
    /// One that has a value only with TLS.
    Tls(Fact),
    /// An address or a port of the PROXY protocol: that of the server, or of the client.
    OriginAddr(bool),
    OriginPort(bool),
    /// What else that says, by its name.
    OriginFact(Result<proxied::Fact, (&'static str, String)>),

    /// The body of the request, where another server gets it and it is in memory.
    Body,
    BodyFile,
    FastcgiScriptName,
    FastcgiPathInfo,
    ProxyHost,
    ProxyPort,
    /// What there is to say of the servers that had the request.
    Upstream(Tell),
    /// TCP or UDP.
    Transport,
    /// What the beginning of the client says of its TLS: the newest version, the name of the
    /// server, or the protocols that it speaks within.
    Preread(Hint),
    /// One that is empty without HTTP/2 and HTTP/3.
    Empty,
    /// The first argument of this name.
    Argument(Vec<u8>),
    Cookie(Vec<u8>),
    /// A header field, with underscores for its dashes.
    Field(Vec<u8>),
    SentField(Vec<u8>),
    /// A field, or a cookie, of the answer of another server.
    UpstreamField(Vec<u8>),
    UpstreamTrailer(Vec<u8>),
    UpstreamCookie(Vec<u8>),
    SentTrailer(Vec<u8>),
    /// One that the configuration makes, by its number.
    Own(usize),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Hint {
    Version,
    Name,
    Protocols,
}
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Tell {
    Address,
    Status,
    Sent,
    Received,
    Length,
    Connected,
    Answered,
    Ended,
}

const FIXED: &[(&str, Var)] = &[
    ("ancient_browser", Var::Browser(false)),
    ("args", Var::Args),
    ("binary_remote_addr", Var::BinaryRemoteAddr),
    ("body_bytes_sent", Var::BodyBytesSent),
    ("bytes_sent", Var::BytesSent),
    ("connection", Var::Connection),
    ("connections_active", Var::Connections(None)),
    ("connections_reading", Var::Connections(Some(Doing::Reads))),
    ("connections_waiting", Var::Connections(Some(Doing::Waits))),
    ("connections_writing", Var::Connections(Some(Doing::Writes))),
    ("connection_requests", Var::ConnectionRequests),
    ("connection_time", Var::ConnectionTime),
    ("content_length", Var::ContentLength),
    ("content_type", Var::ContentType),
    ("date_gmt", Var::Date(false)),
    ("date_local", Var::Date(true)),
    ("document_root", Var::DocumentRoot),
    ("document_uri", Var::Uri),
    ("fastcgi_path_info", Var::FastcgiPathInfo),
    ("fastcgi_script_name", Var::FastcgiScriptName),
    ("gzip_ratio", Var::GzipRatio),
    ("host", Var::Host),
    ("hostname", Var::Hostname),
    ("http2", Var::Http2),
    ("http3", Var::Http3),
    ("https", Var::Https),
    ("invalid_referer", Var::InvalidReferer),
    ("is_args", Var::IsArgs),
    ("limit_conn_status", Var::LimitConnStatus),
    ("limit_rate", Var::LimitRate),
    ("limit_req_status", Var::LimitReqStatus),
    ("modern_browser", Var::Browser(true)),
    ("msec", Var::Msec),
    ("msie", Var::Msie),
    ("nginx_version", Var::NginxVersion),
    ("pid", Var::Pid),
    ("pipe", Var::Pipe),
    ("proxy_add_x_forwarded_for", Var::ForwardedFor),
    ("proxy_host", Var::ProxyHost),
    ("proxy_port", Var::ProxyPort),
    ("proxy_protocol_addr", Var::OriginAddr(false)),
    ("proxy_protocol_port", Var::OriginPort(false)),
    ("proxy_protocol_server_addr", Var::OriginAddr(true)),
    ("proxy_protocol_server_port", Var::OriginPort(true)),
    ("query_string", Var::Args),
    ("realip_remote_addr", Var::RealipAddr),
    ("realip_remote_port", Var::RealipPort),
    ("realpath_root", Var::RealpathRoot),
    ("remote_addr", Var::RemoteAddr),
    ("remote_port", Var::RemotePort),
    ("remote_user", Var::RemoteUser),
    ("request", Var::Request),
    ("request_body", Var::Body),
    ("request_body_file", Var::BodyFile),
    ("request_completion", Var::RequestCompletion),
    ("request_filename", Var::RequestFilename),
    ("request_id", Var::RequestId),
    ("request_length", Var::RequestLength),
    ("request_method", Var::RequestMethod),
    ("request_time", Var::RequestTime),
    ("request_uri", Var::RequestUri),
    ("scheme", Var::Scheme),
    ("secure_link", Var::SecureLink),
    ("secure_link_expires", Var::SecureLinkExpires),
    ("slice_range", Var::SliceRange),
    ("server_addr", Var::ServerAddr),
    ("server_name", Var::ServerName),
    ("server_port", Var::ServerPort),
    ("server_protocol", Var::ServerProtocol),
    ("status", Var::Status),
    ("time_iso8601", Var::TimeIso),
    ("time_local", Var::TimeLocal),
    ("uid_got", Var::UidGot),
    ("uid_set", Var::UidSet),
    ("uri", Var::Uri),
    ("ssl_alpn_protocol", Var::Tls(Fact::Chosen)),
    ("ssl_cipher", Var::Tls(Fact::Cipher)),
    ("ssl_ciphers", Var::Tls(Fact::Ciphers)),
    (
        "ssl_client_cert",
        Var::Tls(Fact::Client(Detail::Certificate)),
    ),
    (
        "ssl_client_escaped_cert",
        Var::Tls(Fact::Client(Detail::Escaped)),
    ),
    (
        "ssl_client_fingerprint",
        Var::Tls(Fact::Client(Detail::Fingerprint)),
    ),
    ("ssl_client_i_dn", Var::Tls(Fact::Client(Detail::Issuer))),
    (
        "ssl_client_i_dn_legacy",
        Var::Tls(Fact::Client(Detail::OldIssuer)),
    ),
    ("ssl_client_raw_cert", Var::Tls(Fact::Client(Detail::Raw))),
    ("ssl_client_s_dn", Var::Tls(Fact::Client(Detail::Subject))),
    (
        "ssl_client_s_dn_legacy",
        Var::Tls(Fact::Client(Detail::OldSubject)),
    ),
    ("ssl_client_serial", Var::Tls(Fact::Client(Detail::Serial))),
    ("ssl_client_v_end", Var::Tls(Fact::Client(Detail::End))),
    (
        "ssl_client_v_remain",
        Var::Tls(Fact::Client(Detail::Remain)),
    ),
    ("ssl_client_v_start", Var::Tls(Fact::Client(Detail::Start))),
    (
        "ssl_client_verify",
        Var::Tls(Fact::Client(Detail::Verified)),
    ),
    ("ssl_curve", Var::Tls(Fact::Curve)),
    ("ssl_curves", Var::Tls(Fact::Curves)),
    ("ssl_early_data", Var::Early),
    ("ssl_protocol", Var::Tls(Fact::Protocol)),
    ("ssl_server_name", Var::Tls(Fact::ServerName)),
    ("ssl_session_id", Var::Tls(Fact::Session)),
    ("ssl_session_reused", Var::Tls(Fact::Reused)),
    ("upstream_addr", Var::Upstream(Tell::Address)),
    ("upstream_bytes_received", Var::Upstream(Tell::Received)),
    ("upstream_bytes_sent", Var::Upstream(Tell::Sent)),
    ("upstream_cache_etag", Var::CacheEtag),
    ("upstream_cache_last_modified", Var::CacheModified),
    ("upstream_cache_status", Var::CacheStatus),
    ("upstream_connect_time", Var::Upstream(Tell::Connected)),
    ("upstream_header_time", Var::Upstream(Tell::Answered)),
    ("upstream_response_length", Var::Upstream(Tell::Length)),
    ("upstream_response_time", Var::Upstream(Tell::Ended)),
    ("upstream_status", Var::Upstream(Tell::Status)),
];

/// The variables of a stream block that http does not have, or has for something else.
const OF_STREAMS: &[(&str, Var)] = &[
    ("bytes_received", Var::RequestLength),
    ("protocol", Var::Transport),
    ("session_time", Var::ConnectionTime),
    ("ssl_preread_alpn_protocols", Var::Preread(Hint::Protocols)),
    ("ssl_preread_protocol", Var::Preread(Hint::Version)),
    ("ssl_preread_server_name", Var::Preread(Hint::Name)),
    ("upstream_first_byte_time", Var::Upstream(Tell::Answered)),
    ("upstream_session_time", Var::Upstream(Tell::Ended)),
];
/// Those that mean the same in both.
fn is_of_both(name: &str) -> bool {
    matches!(
        name,
        "binary_remote_addr"
            | "bytes_sent"
            | "connection"
            | "hostname"
            | "limit_conn_status"
            | "msec"
            | "nginx_version"
            | "pid"
            | "proxy_protocol_addr"
            | "proxy_protocol_port"
            | "proxy_protocol_server_addr"
            | "proxy_protocol_server_port"
            | "realip_remote_addr"
            | "realip_remote_port"
            | "remote_addr"
            | "remote_port"
            | "server_addr"
            | "server_port"
            | "status"
            | "time_iso8601"
            | "time_local"
            | "upstream_addr"
            | "upstream_bytes_received"
            | "upstream_bytes_sent"
            | "upstream_connect_time"
    ) || name.starts_with("ssl_") && name != "ssl_early_data"
}
/// The variable of a name that the server has a value for in one of the blocks.
fn fixed(world: World, name: &str) -> Option<Var> {
    let find = |table: &[(&str, Var)]| {
        let found = table.iter().find(|(known, _)| *known == name);
        found.map(|(_, var)| var.clone())
    };
    match world {
        World::Http => find(FIXED),
        World::Stream => find(OF_STREAMS).or_else(|| find(FIXED).filter(|_| is_of_both(name))),
        World::Mail => None,
    }
}

fn origin_fact(name: Vec<u8>) -> Var {
    let name = String::from_utf8_lossy(&name).into_owned();
    Var::OriginFact(proxied::Fact::named(&name).map_err(|what| (what, name)))
}
fn by_prefix(world: World, name: &str) -> Option<Var> {
    if world != World::Http {
        let rest = name.strip_prefix("proxy_protocol_tlv_")?;
        return (world == World::Stream && !rest.is_empty()).then(|| origin_fact(rest.into()));
    }
    // One that the configuration may give a value, and need not.
    if name == "uid_reset" {
        return Some(Var::Empty);
    }
    let kinds: [(&str, fn(Vec<u8>) -> Var); 9] = [
        ("arg_", Var::Argument),
        ("cookie_", Var::Cookie),
        ("http_", Var::Field),
        ("proxy_protocol_tlv_", origin_fact),
        ("sent_http_", Var::SentField),
        ("sent_trailer_", Var::SentTrailer),
        ("upstream_http_", Var::UpstreamField),
        ("upstream_cookie_", Var::UpstreamCookie),
        ("upstream_trailer_", Var::UpstreamTrailer),
    ];
    kinds.iter().find_map(|(prefix, make)| {
        let rest = name.strip_prefix(prefix).filter(|rest| !rest.is_empty())?;
        Some(make(rest.as_bytes().to_ascii_lowercase()))
    })
}

/// How a variable of the configuration gets its value.
#[derive(Clone, Debug, PartialEq, PartialOrd, Eq, Ord)]
pub enum Source {
    /// From nowhere so far.
    Unknown,
    /// From a group of a pattern.
    Group,
    /// From set.
    Given,
    /// From the map of this number.
    Map(usize),
}

/// The variables that a configuration speaks of.
#[derive(Default)]
pub struct Names {
    world: World,
    pub names: Vec<String>,
    pub sources: Vec<Source>,
    numbers: HashMap<String, usize>,
}
impl Names {
    pub fn new(world: World) -> Self {
        Self {
            world,
            ..Self::default()
        }
    }
    fn number(&mut self, name: &str) -> usize {
        *self.numbers.entry(name.into()).or_insert_with(|| {
            self.names.push(name.into());
            self.sources.push(Source::Unknown);
            self.names.len() - 1
        })
    }
    fn find(&mut self, name: &[u8]) -> Var {
        let name = String::from_utf8_lossy(name).to_ascii_lowercase();
        match fixed(self.world, &name) {
            Some(var) => var,
            None => Var::Own(self.number(&name)),
        }
    }
    /// The variable of a name in small letters that comes with a request, if there is one.
    pub fn known(&self, name: &[u8]) -> Option<Var> {
        let name = std::str::from_utf8(name).ok()?;
        let own = || self.numbers.get(name).map(|number| Var::Own(*number));
        fixed(self.world, name)
            .or_else(own)
            .or_else(|| by_prefix(self.world, name))
    }
    /// Give a variable a source. The error is for one whose value is the server's own.
    pub fn define(&mut self, name: &[u8], source: Source) -> Result<Var, String> {
        match self.find(name) {
            Var::Own(number) => {
                let before = &mut self.sources[number];
                *before = source.max(before.clone());
                Ok(Var::Own(number))
            }
            _ => Err(format!(
                "the duplicate \"{}\" variable",
                String::from_utf8_lossy(name)
            )),
        }
    }
    /// The first name that nothing gives a value to.
    pub fn unknown(&self) -> Option<&str> {
        let number = (0..self.names.len()).find(|&n| {
            self.sources[n] == Source::Unknown && by_prefix(self.world, &self.names[n]).is_none()
        })?;
        Some(&self.names[number])
    }
    /// What each variable stands for as long as nothing gives it a value: one by a prefix.
    pub fn stands(&self) -> Vec<Option<Var>> {
        let own = self.names.iter();
        own.map(|name| by_prefix(self.world, name)).collect()
    }
}

/// The variable that set changes.
pub fn target(name: &[u8], names: &mut Names) -> Result<Var, String> {
    match names.find(name) {
        var @ (Var::Args | Var::LimitRate) if names.world == World::Http => Ok(var),
        _ => names.define(name, Source::Given),
    }
}

/// The name behind a dollar sign, for a word that has to be one variable.
pub fn variable_name(word: &[u8]) -> Result<&[u8], String> {
    let name = word.strip_prefix(b"$").filter(|name| !name.is_empty());
    name.ok_or_else(|| {
        format!(
            "invalid variable name \"{}\"",
            String::from_utf8_lossy(word)
        )
    })
}

#[derive(Clone, Debug)]
pub enum Part {
    Text(Vec<u8>),
    /// A group of the last pattern that matched.
    Group(usize),
    Var(Var),
}

#[derive(Clone, Debug)]
pub struct Value(pub Rc<[Part]>);
impl Default for Value {
    fn default() -> Self {
        Self(Rc::new([]))
    }
}
impl Value {
    pub fn text(text: &[u8]) -> Self {
        Self([Part::Text(text.into())].into())
    }
    pub fn parse(word: &[u8], names: &mut Names) -> Result<Self, String> {
        let mut parts = Vec::new();
        let mut text = Vec::new();
        let mut rest = word;
        while let Some((&byte, after)) = rest.split_first() {
            rest = after;
            if byte != b'$' {
                text.push(byte);
                continue;
            }
            let (name, after) = match rest.strip_prefix(b"{") {
                Some(inner) => {
                    let is_name = |byte: &u8| byte.is_ascii_alphanumeric() || *byte == b'_';
                    let size = inner.iter().take_while(|byte| is_name(byte)).count();
                    let (name, after) = inner.split_at(size);
                    let Some(after) = after.strip_prefix(b"}") else {
                        return Err(format!(
                            "the closing bracket in \"{}\" variable is missing",
                            String::from_utf8_lossy(name)
                        ));
                    };
                    (name, after)
                }
                None => {
                    // $1 is a group, whatever digits or letters follow the first digit.
                    let is_group = rest.first().is_some_and(u8::is_ascii_digit);
                    let is_name = |byte: &u8| byte.is_ascii_alphanumeric() || *byte == b'_';
                    let size = match is_group {
                        true => 1,
                        false => rest.iter().take_while(|byte| is_name(byte)).count(),
                    };
                    rest.split_at(size)
                }
            };
            if name.is_empty() {
                return Err("invalid variable name".into());
            }
            rest = after;
            if !text.is_empty() {
                parts.push(Part::Text(std::mem::take(&mut text)));
            }
            parts.push(match name {
                [digit @ b'1'..=b'9'] => Part::Group(usize::from(digit - b'0')),
                _ => Part::Var(names.find(name)),
            });
        }
        if !text.is_empty() {
            parts.push(Part::Text(text));
        }
        Ok(Self(parts.into()))
    }
    /// The text, if there is no variable in it.
    pub fn plain(&self) -> Option<&[u8]> {
        match &*self.0 {
            [] => Some(b""),
            [Part::Text(text)] => Some(text),
            _ => None,
        }
    }
}

/// A pattern, with the variables that its named groups set.
pub struct Pattern {
    pub text: Vec<u8>,
    regex: Regex,
    pub groups: Vec<(usize, usize)>,
}
impl Pattern {
    pub fn new(text: &[u8], icase: bool, names: &mut Names) -> Result<Rc<Self>, String> {
        let options = Options {
            charset: bu_bytes::Charset::Bytes,
            icase,
            whole: false,
        };
        let regex = Regex::with_options(text, options).map_err(|error| {
            format!(
                "pcre2_compile() failed: {error} in \"{}\"",
                String::from_utf8_lossy(text)
            )
        })?;
        let mut groups = Vec::new();
        for (group, name) in regex.named_groups() {
            if let Var::Own(number) = names.define(name.as_bytes(), Source::Group)? {
                groups.push((*group, number));
            }
        }
        Ok(Rc::new(Self {
            text: text.into(),
            regex,
            groups,
        }))
    }
    /// A pattern that runs into the matcher's limit does not match.
    pub fn captures(&self, text: &[u8]) -> Option<Captures> {
        self.regex.captures_bytes(text).ok().flatten()
    }
    /// How many groups it has.
    pub fn count(&self) -> usize {
        self.regex.group_count()
    }
    pub fn matches(&self, text: &[u8]) -> bool {
        self.regex.is_match_bytes(text).unwrap_or(false)
    }
}
