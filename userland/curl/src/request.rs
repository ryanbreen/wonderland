//! The header of an HTTP request.
use super::connect::VERSIONS;
use super::door::Pass;
use super::{route, split, store, trace, Error, Options, Payload, Result, BAD};
use bu_http::{
    date, h2,
    url::{Scheme, Url},
};
use std::{
    borrow::Cow,
    ffi::OsStr,
    os::unix::ffi::OsStrExt,
    time::{Duration, SystemTime},
};

/// The User-Agent. Servers know a client from a terminal by the name before the slash.
pub(crate) const OWN: &str = concat!("curl/", env!("CARGO_PKG_VERSION"), " (Wonderland)");

pub(crate) fn agent(opts: &Options) -> &[u8] {
    opts.get("user-agent").unwrap_or(OWN.as_bytes())
}

pub(crate) fn field(buf: &mut Vec<u8>, name: &[u8], value: &[u8]) -> Result<()> {
    if !bu_http::token(name) || value.iter().any(|b| b.is_ascii_control() && *b != 9) {
        return Err(BAD);
    }
    buf.extend(name);
    buf.extend(b": ");
    buf.extend(value);
    buf.extend(b"\r\n");
    Ok(())
}

/// The time of -z: fetch what changed after it or, with a "-", before.
#[derive(Clone, Copy)]
pub(crate) struct Since {
    pub(crate) at: i64,
    pub(crate) unmodified: bool,
    /// The field that tells the server.
    pub(crate) field: &'static str,
}
impl Since {
    /// A date in UTC, or else a file whose time counts.
    pub(crate) fn read(opts: &Options) -> Option<Self> {
        let text = opts.get("time-cond")?;
        let (field, text) = match text.split_first() {
            Some((b'-', text)) => ("If-Unmodified-Since", text),
            Some((b'=', text)) => ("Last-Modified", text),
            Some((b'+', text)) => ("If-Modified-Since", text),
            _ => ("If-Modified-Since", text),
        };
        let unmodified = field == "If-Unmodified-Since";
        let seconds = |time: SystemTime| {
            let after = time.duration_since(SystemTime::UNIX_EPOCH).ok()?;
            i64::try_from(after.as_secs()).ok()
        };
        let file = || match std::fs::metadata(OsStr::from_bytes(text)) {
            Ok(meta) => seconds(meta.modified().ok()?),
            Err(error) => {
                let why = super::reason(&error);
                super::console::warn(&format!("Failed to get filetime: {why}"));
                None
            }
        };
        let at = super::date::read(text).or_else(file);
        if at.is_none() {
            super::console::warn("Illegal date format for -z, --time-cond (and not a filename). ");
            super::console::warn(
                "Disabling time condition. See curl_getdate(3) for valid date syntax.",
            );
        }
        at.map(|at| Self {
            at,
            unmodified,
            field,
        })
    }
    /// Whether something that changed at this time is not what the user wants.
    pub(crate) fn excludes(self, modified: i64) -> bool {
        (modified > self.at) == self.unmodified
    }
    /// The same for a file and for a server that takes the date itself. What is as old as the
    /// date is neither newer nor older there. The date does not count for a part of the whole.
    pub(crate) fn passes_over(self, modified: Option<i64>, part: bool) -> bool {
        !part && modified.is_some_and(|m| m == self.at || self.excludes(m))
    }
    /// Whether the reply has nothing that the user wants. A server that
    /// checks If-Unmodified-Since itself answers 412.
    pub(crate) fn unwanted(self, status: u16, modified: Option<i64>, part: bool) -> bool {
        match status {
            304 => true,
            412 => self.unmodified,
            200..300 => self.passes_over(modified, part),
            _ => false,
        }
    }
}

/// One request of a transfer.
pub(crate) struct Ask<'a> {
    pub(crate) url: &'a Url,
    /// Whether this server gets the login, the cookies, and the Host that the
    /// options give: the first one does, and others with --location-trusted.
    pub(crate) trusted: bool,
    /// The same host, now over TLS, which gets the cookies and the Host too.
    pub(crate) near: bool,
    /// The proxy that gets the whole request, which it does for http.
    pub(crate) proxy: Option<&'a route::Proxy>,
    /// A proxy passes this on without reading it, as it does for https.
    pub(crate) tunneled: bool,
    /// Offer to change to HTTP/2 (RFC 7540 section 3.2).
    pub(crate) upgrade: bool,
    /// The connection speaks HTTP/2 or later, whose frames know where a body
    /// ends, and whose servers can stop one that they do not want.
    pub(crate) framed: bool,
    /// Ask for a WebSocket, with this key (RFC 6455 section 4.1).
    pub(crate) socket: Option<&'a [u8]>,
    pub(crate) verb: &'a [u8],
    pub(crate) body: Option<&'a Payload>,
    /// Whether the server may be asked before the body goes out.
    pub(crate) asks: bool,
    /// The start of a transfer that -C goes on with, and the size of the whole
    /// upload.
    pub(crate) offset: u64,
    pub(crate) all: u64,
    pub(crate) cookies: Option<Vec<u8>>,
    pub(crate) since: Option<Since>,
    /// What --etag-compare sends.
    pub(crate) tag: Option<&'a [u8]>,
    pub(crate) referer: Option<&'a [u8]>,
    /// The place of --alt-svc that gets the request.
    pub(crate) used: Option<Vec<u8>>,
    /// Whether the body waits for the next request, and this one says that it
    /// has none, whatever length the user gives.
    pub(crate) withheld: bool,
    /// The logins for the server and for the proxy that gets the request.
    pub(crate) login: Pass,
    pub(crate) entry: Pass,
}

/// The size of a body from which on the server is asked first, as the
/// reference does it.
const LARGE: usize = 1 << 20;

/// The host of a URL, with its port unless the scheme says it already.
pub(crate) fn host(url: &Url) -> &[u8] {
    let port: &[u8] = match url.scheme {
        Scheme::Https => b":443",
        Scheme::Http => b":80",
        Scheme::Ftp | Scheme::Ftps => b":21",
    };
    url.authority.strip_suffix(port).unwrap_or(&url.authority)
}

/// Whether a server gets this field of -H. The name is in small letters.
pub(crate) fn goes(name: &[u8], (trusted, near): (bool, bool), tunneled: bool) -> bool {
    match name {
        b"host" => trusted || near,
        // This is a secret of the proxy, and the server would get it.
        b"proxy-authorization" => trusted && !tunneled,
        b"authorization" | b"cookie" => trusted,
        _ => true,
    }
}

/// The header, and whether the body goes out in chunks.
pub(crate) fn build(opts: &Options, ask: &Ask) -> Result<(Vec<u8>, bool)> {
    let Ask {
        url, verb, body, ..
    } = *ask;
    let wrong = |text: &[u8]| text.iter().any(u8::is_ascii_control);
    if wrong(verb) {
        return Err(BAD);
    }
    let old = opts.last(&VERSIONS);
    let web = url.scheme != Scheme::Ftp;
    let old = old == Some("http1.0") && ask.socket.is_none() && web;
    let mut buf = [verb, b" "].concat();
    match opts.get("request-target") {
        Some(target) if wrong(target) => return Err(BAD),
        Some(target) => buf.extend(target),
        None => {
            if ask.proxy.is_some() {
                let word = match ask.socket {
                    Some(_) => "ws",
                    None => super::address::word(url.scheme),
                };
                buf.extend([word.as_bytes(), b"://"].concat());
                if let Some(login) = url.login.as_ref().filter(|_| !web) {
                    buf.extend([login, &b"@"[..]].concat());
                }
                buf.extend(host(url));
            }
            buf.extend(&url.target);
        }
    }
    buf.extend(if old {
        b" HTTP/1.0\r\n"
    } else {
        b" HTTP/1.1\r\n"
    });
    // The fields of -H follow the ones that curl makes, except for Host.
    let (mut custom, mut given) = (Vec::new(), Vec::new());
    let mut wants = false;
    // The type of a form in the words of the user.
    let mut typed = None;
    let own = ask.proxy.filter(|_| web).map(|_| &opts.proxy_headers);
    for row in opts.headers.iter().chain(own.into_iter().flatten()) {
        let empty = !row.contains(&b':');
        let (key, value) = if empty {
            let Some(name) = row.strip_suffix(b";") else {
                continue;
            };
            (name, b"".as_slice())
        } else {
            split(row, b':')
        };
        // A row that names no field says nothing.
        if key.is_empty() {
            continue;
        }
        let name = key.to_ascii_lowercase();
        if !bu_http::token(&name) || value.iter().any(|b| b.is_ascii_control() && *b != 9) {
            return Err(BAD);
        }
        if ask.withheld && name == b"content-length"
            || !goes(&name, (ask.trusted, ask.near), ask.tunneled)
        {
            continue;
        }
        // A server refuses a request with two of these (RFC 9112 section 3.2).
        if name == b"host" && custom.contains(&name) {
            continue;
        }
        if empty {
            given.extend(key);
            given.extend(b":\r\n");
        } else if !value.trim_ascii().is_empty() {
            // The value goes out as the user gives it, blanks included.
            let mut value = value.to_vec();
            if let Some(kind) = body
                .and_then(|b| b.kind.as_deref())
                .filter(|k| name == b"content-type" && k.starts_with(b"multipart/"))
            {
                // A form's own type needs the boundary to make sense.
                value.extend([b";", split(kind, b';').1].concat());
                typed = Some(value);
                custom.push(name);
                continue;
            }
            let chunked = |coding: &[u8]| coding.trim_ascii().eq_ignore_ascii_case(b"chunked");
            if name == b"transfer-encoding" {
                wants |= value.split(|b| *b == b',').any(chunked);
                // RFC 9113 section 8.2.2 and RFC 9114 section 4.2.
                if ask.framed {
                    continue;
                }
            }
            let host = name == b"host";
            let to = if host { &mut buf } else { &mut given };
            to.extend([if host { b"Host" } else { key }, b":", &value, b"\r\n"].concat());
        }
        custom.push(name);
    }
    if let Some(tag) = ask.tag {
        field(&mut given, b"If-None-Match", tag)?;
    }
    let own = |buf: &mut Vec<u8>, name: &[u8], value: &[u8]| {
        if !custom.iter().any(|s| s.eq_ignore_ascii_case(name)) {
            field(buf, name, value)?
        }
        Ok::<(), Error>(())
    };
    match web {
        true => own(&mut buf, b"Host", host(url))?,
        // A server of HTTP has another usual port.
        false => {
            let mut place = host(url).to_vec();
            if url.port == 21 {
                place.extend(b":21");
            }
            own(&mut buf, b"Host", &place)?
        }
    }
    let given_too = |buf: &mut Vec<u8>, name: &[u8], pass: &Pass| match &pass.field {
        Some(login) if pass.firm => field(buf, name, login),
        Some(login) => own(buf, name, login),
        None => Ok(()),
    };
    if let Some(proxy) = ask.proxy {
        match proxy.field() {
            Some(login) => own(&mut buf, b"Proxy-Authorization", &login)?,
            None => given_too(&mut buf, b"Proxy-Authorization", &ask.entry)?,
        }
    }
    if opts.has("aws-sigv4") {
        given_too(&mut buf, b"Authorization", &ask.login)?;
        for (name, value) in &ask.login.more {
            field(&mut buf, name, value)?
        }
    } else {
        given_too(&mut buf, b"Authorization", &ask.login)?
    }
    let form = |kind: &[u8]| kind.starts_with(b"multipart/");
    if body.is_some_and(|body| body.kind.as_deref().is_some_and(form)) {
        // The reference has no range for a form.
    } else if body.is_some() {
        // A part of a file that goes up (RFC 9110 section 14.4).
        // The reference counts a size it does not know as -1.
        let whole = match body {
            Some(body) if !body.sized => ask.offset as i64 - 1,
            _ => ask.all as i64,
        };
        if let Some(range) = opts.get("range") {
            let text = [b"bytes ", range, format!("/{whole}").as_bytes()].concat();
            own(&mut buf, b"Content-Range", &text)?
        } else if ask.offset > 0 || opts.get("continue-at") == Some(b"-") {
            let text = format!("bytes {}-{}/{whole}", ask.offset, whole - 1);
            own(&mut buf, b"Content-Range", text.as_bytes())?
        }
    } else if ask.offset > 0 {
        let text = format!("bytes={}-", ask.offset);
        own(&mut buf, b"Range", text.as_bytes())?
    } else if let Some(range) = opts.get("range") {
        own(&mut buf, b"Range", &[b"bytes=".as_slice(), range].concat())?
    }
    if !agent(opts).is_empty() {
        own(&mut buf, b"User-Agent", agent(opts))?;
    }
    let json = opts.has("json");
    if !json {
        own(&mut buf, b"Accept", b"*/*")?
    }
    let coded = opts.has("tr-encoding") && ask.socket.is_none();
    if coded && !ask.upgrade {
        own(&mut buf, b"Connection", b"TE")?
    }
    if coded {
        own(&mut buf, b"TE", b"gzip")?
    }
    if opts.has("compressed") && ask.socket.is_none() && web {
        own(&mut buf, b"Accept-Encoding", b"deflate, gzip, br, zstd")?
    }
    if let Some(value) = ask.referer {
        own(&mut buf, b"Referer", value)?
    }
    if ask.proxy.is_some() {
        own(&mut buf, b"Proxy-Connection", b"Keep-Alive")?
    }
    // Whoever gives the field decides on the chunks, with HTTP/1.0 too.
    let decided = custom.iter().any(|name| name == b"transfer-encoding");
    let chunked = body.is_some_and(|body| match ask.framed {
        true => !body.sized,
        false => wants || !(body.sized || decided || old),
    });
    if ask.framed && wants {
        trace::info(
            "suppressing chunked transfer encoding on connection using HTTP version 2 or higher",
        );
    } else if chunked && !wants && !ask.framed {
        own(&mut buf, b"Transfer-Encoding", b"chunked")?;
    }
    if ask.upgrade {
        let words: &[u8] = if coded {
            b"Upgrade, HTTP2-Settings, TE"
        } else {
            b"Upgrade, HTTP2-Settings"
        };
        own(&mut buf, b"Connection", words)?;
        own(&mut buf, b"Upgrade", b"h2c")?;
        own(&mut buf, b"HTTP2-Settings", h2::upgrade_field().as_bytes())?
    }
    if let Some(key) = ask.socket {
        own(&mut buf, b"Upgrade", b"websocket")?;
        own(&mut buf, b"Connection", b"Upgrade")?;
        own(&mut buf, b"Sec-WebSocket-Version", b"13")?;
        own(&mut buf, b"Sec-WebSocket-Key", key)?
    }
    if let Some(place) = &ask.used {
        own(&mut buf, b"Alt-Used", place)?
    }
    let mut cookies = ask.cookies.clone().unwrap_or_default();
    // As in the reference, a Cookie of -H replaces the ones of -b, but not those of a file.
    let replaced = custom.iter().any(|name| name == b"cookie");
    if replaced && !cookies.is_empty() {
        field(&mut buf, b"Cookie", &std::mem::take(&mut cookies))?
    }
    if (ask.trusted || ask.near) && ask.socket.is_none() && web {
        let own: Vec<_> = opts.all("cookie").filter(|c| c.contains(&b'=')).collect();
        if !own.is_empty() {
            if !cookies.is_empty() {
                cookies.extend(b"; ");
            }
            cookies.extend(own.join(&b";"[..]));
        }
    }
    if !cookies.is_empty() {
        own(&mut buf, b"Cookie", &cookies)?
    }
    if let Some(since) = ask.since {
        let name = since.field.as_bytes();
        own(&mut buf, name, date::format(since.at).as_bytes())?
    }
    let kind = body.and_then(|body| body.kind.as_deref());
    buf.extend(&given);
    // --json stands for two fields of -H.
    if json {
        own(&mut buf, b"Content-Type", b"application/json")?;
        own(&mut buf, b"Accept", b"application/json")?
    }
    if let Some(body) = body {
        if !chunked {
            let given = custom.iter().any(|name| name == b"content-length");
            let length = if given { 0 } else { body.bytes.measured()? };
            let length = length.to_string();
            own(&mut buf, b"Content-Length", length.as_bytes())?;
        }
        if let Some(kind) = &typed {
            field(&mut buf, b"Content-Type", kind.trim_ascii())?;
        } else if let Some(kind) = kind.filter(|_| !json) {
            own(&mut buf, b"Content-Type", kind)?;
        }
        let changes = ask.upgrade || ask.socket.is_some();
        let large = body.asks || body.bytes.len() > LARGE as u64;
        if ask.asks && large && !old && !changes && !ask.framed {
            own(&mut buf, b"Expect", b"100-continue")?;
        }
    }
    buf.extend(b"\r\n");
    // As much as the original sends. A shared connection has room for that, and a request that
    // did not fit would end it for the other transfers too.
    if buf.len() >= 1 << 20 {
        return Err((100, "HTTP request too large"));
    }
    Ok((buf, chunked))
}

/// The bytes of a body, if a login covers them. No other needs them, and those
/// of a flow all have to come first.
pub(crate) fn hashed(body: Option<&Payload>, covers: bool) -> Result<Cow<'_, [u8]>> {
    body.filter(|_| covers)
        .map_or(Ok(Default::default()), |body| body.bytes.whole())
}

/// Whether a header asks the server to agree to the body first.
pub(crate) fn expects(header: &[u8]) -> bool {
    header.split(|b| *b == b'\n').any(|line| {
        let (name, value) = split(line, b':');
        name.eq_ignore_ascii_case(b"expect")
            && value.trim_ascii().eq_ignore_ascii_case(b"100-continue")
    })
}
pub(crate) fn patience(opts: &Options) -> Duration {
    let given = super::transfer::duration(opts.get("expect100-timeout"));
    given.ok().flatten().unwrap_or(Duration::from_secs(1))
}
/// The tag of --etag-compare, read once for a transfer.
pub(crate) fn tag(opts: &Options) -> Option<Vec<u8>> {
    store::tag(opts)
}

#[test]
fn a_tunnel_keeps_the_secret_of_the_proxy() {
    let opts = super::options::sample(&[
        "-H",
        "Proxy-Authorization: Basic eDp5",
        "-H",
        "X-Plain: yes",
    ]);
    let url = Url::parse(b"https://example.test/").unwrap();
    for (tunneled, sent) in [(false, true), (true, false)] {
        let ask = Ask {
            url: &url,
            trusted: true,
            near: true,
            proxy: None,
            tunneled,
            used: None,
            upgrade: false,
            framed: false,
            socket: None,
            verb: b"GET",
            body: None,
            asks: true,
            offset: 0,
            all: 0,
            cookies: None,
            since: None,
            tag: None,
            referer: None,
            withheld: false,
            login: Pass::default(),
            entry: Pass::default(),
        };
        let (text, _) = build(&opts, &ask).unwrap();
        let text = String::from_utf8(text).unwrap();
        assert_eq!(text.contains("Proxy-Authorization"), sent);
        assert!(text.contains("X-Plain: yes"));
    }
}
