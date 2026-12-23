use super::*;
use crate::connect::{failure, Again, Line, Place, Pool, Speech, OLDER, REFUSED};
use bu_http::{
    cookies::{Dialect, Jar},
    date, h2,
    url::Scheme,
    Paced, Response,
};
use std::{
    fs::File,
    os::unix::fs::DirBuilderExt,
    time::{Duration, Instant, SystemTime},
};
pub(crate) const URL: Error = (3, "invalid URL");
const DEFAULT_REDIRECTS: usize = 50;
pub(crate) const TIME: Error = (28, "Operation timed out");
pub(crate) fn duration(opt: Option<&[u8]>) -> Result<Option<Duration>> {
    opt.map(|v| {
        std::str::from_utf8(v)
            .ok()
            .and_then(|s| s.parse().ok())
            .and_then(|s| Duration::try_from_secs_f64(s).ok())
            .ok_or(BAD)
    })
    .transpose()
    .map(|d| d.filter(|v| !v.is_zero()))
}
pub(crate) fn transport(e: io::Error) -> Error {
    match e.kind() {
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock => TIME,
        io::ErrorKind::UnexpectedEof => (18, "partial file"),
        _ if e
            .get_ref()
            .is_some_and(|e| e.is::<bu_http::UnknownCoding>()) =>
        {
            (61, "Unrecognized content encoding type")
        }
        _ => (56, "failure receiving data"),
    }
}
pub(crate) fn sending(e: io::Error) -> Error {
    if transport(e) == TIME {
        TIME
    } else {
        (55, "Failed sending data")
    }
}
pub(crate) fn agent<'a>(opts: &'a Options) -> &'a [u8] {
    opts.get("user-agent")
        .unwrap_or(concat!("curl/", env!("CARGO_PKG_VERSION")).as_bytes())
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
/// One request of a transfer.
struct Ask<'a> {
    url: &'a Url,
    /// Whether this server gets the login, the cookies, and the Host that the
    /// options give: the first one does, and others with --location-trusted.
    trusted: bool,
    /// The proxy that gets the whole request, which it does for http.
    proxy: Option<&'a route::Proxy>,
    /// A proxy passes this on without reading it, as it does for https.
    tunneled: bool,
    /// Offer to change to HTTP/2 (RFC 7540 section 3.2).
    upgrade: bool,
    verb: &'a [u8],
    body: Option<&'a Payload>,
    offset: u64,
    cookies: Option<Vec<u8>>,
    since: Option<Since>,
}
fn request(opts: &Options, ask: &Ask, auth: &mut Auth) -> Result<Vec<u8>> {
    let Ask {
        url, verb, body, ..
    } = *ask;
    if !bu_http::token(verb) {
        return Err(BAD);
    }
    let mut buf = [verb, b" "].concat();
    if ask.proxy.is_some() {
        buf.extend(b"http://");
        buf.extend(url.authority.strip_suffix(b":80").unwrap_or(&url.authority));
    }
    buf.extend([&url.target, &b" HTTP/1.1\r\n"[..]].concat());
    // The fields of -H follow the ones that curl makes, except for Host.
    let (mut custom, mut given) = (Vec::new(), Vec::new());
    for opt in opts.0.options.iter().filter(|o| o.name == "header") {
        let raw = opt.value.unwrap().as_bytes();
        let headers = if let Some(path) = raw.strip_prefix(b"@") {
            read(path)?
        } else {
            if raw.contains(&10) || raw.contains(&13) {
                return Err(BAD);
            }
            raw.to_vec()
        };
        for row in headers.split(|b| *b == 10).filter(|s| !s.is_empty()) {
            let empty = !row.contains(&b':');
            let (key, value) = if empty {
                let Some(name) = row.strip_suffix(b";") else {
                    continue;
                };
                (name, b"".as_slice())
            } else {
                split(row, b':')
            };
            let name = key.to_ascii_lowercase();
            if !bu_http::token(&name)
                || matches!(&name[..], b"transfer-encoding" | b"content-length")
            {
                return Err(BAD);
            }
            if ask.tunneled && name == b"proxy-authorization" {
                // This is a secret of the proxy, and the server would get it.
                continue;
            }
            if !ask.trusted
                && matches!(
                    &name[..],
                    b"authorization" | b"proxy-authorization" | b"cookie" | b"host"
                )
            {
                continue;
            }
            if empty {
                given.extend(key);
                given.extend(b":\r\n");
            } else if !value.trim_ascii().is_empty() {
                let mut value = value.trim_ascii().to_vec();
                if let Some(kind) = body
                    .and_then(|b| b.kind.as_deref())
                    .filter(|k| name == b"content-type" && k.starts_with(b"multipart/"))
                {
                    // A form's own type needs the boundary to make sense.
                    value.extend([b";", split(kind, b';').1].concat());
                }
                let host = name == b"host";
                field(if host { &mut buf } else { &mut given }, key, &value)?
            }
            custom.push(name);
        }
    }
    let own = |buf: &mut Vec<u8>, name: &[u8], value: &[u8]| {
        if !custom.iter().any(|s| s.eq_ignore_ascii_case(name)) {
            field(buf, name, value)?
        }
        Ok(())
    };
    own(&mut buf, b"Host", &url.authority)?;
    if let Some(login) = ask.proxy.and_then(|p| p.field()) {
        own(&mut buf, b"Proxy-Authorization", &login)?
    }
    let bytes = body.map(|b| &b.bytes[..]).unwrap_or_default();
    if let Some(token) = opts.get("oauth2-bearer") {
        if ask.trusted {
            own(&mut buf, b"Authorization", &[b"Bearer ", token].concat())?
        }
    } else if let Some(login) = auth.request_field(url, verb, bytes) {
        own(&mut buf, b"Authorization", &login)?
    }
    if ask.offset > 0 {
        own(
            &mut buf,
            b"Range",
            format!("bytes={}-", ask.offset).as_bytes(),
        )?
    } else if let Some(range) = opts.get("range") {
        own(&mut buf, b"Range", &[b"bytes=".as_slice(), range].concat())?
    }
    own(&mut buf, b"User-Agent", agent(opts))?;
    let json = opts.has("json");
    if !json {
        own(&mut buf, b"Accept", b"*/*")?
    }
    if opts.has("compressed") {
        own(&mut buf, b"Accept-Encoding", b"deflate, gzip")?
    }
    if let Some(value) = opts.get("referer") {
        own(&mut buf, b"Referer", value)?
    }
    if ask.proxy.is_some() {
        own(&mut buf, b"Proxy-Connection", b"Keep-Alive")?
    }
    if ask.upgrade {
        own(&mut buf, b"Connection", b"Upgrade, HTTP2-Settings")?;
        own(&mut buf, b"Upgrade", b"h2c")?;
        own(&mut buf, b"HTTP2-Settings", h2::upgrade_field().as_bytes())?
    }
    let mut cookies: Vec<&[u8]> = ask.cookies.as_deref().into_iter().collect();
    if ask.trusted {
        cookies.extend(opts.all("cookie").filter(|c| c.contains(&b'=')));
    }
    if !cookies.is_empty() {
        own(&mut buf, b"Cookie", &cookies.join(&b"; "[..]))?
    }
    if let Some(since) = ask.since {
        let name: &[u8] = if since.unmodified {
            b"If-Unmodified-Since"
        } else {
            b"If-Modified-Since"
        };
        own(&mut buf, name, date::format(since.at).as_bytes())?
    }
    let kind = body.and_then(|body| body.kind.as_deref());
    buf.extend(&given);
    // --json stands for two fields of -H.
    if json {
        if let Some(kind) = kind {
            own(&mut buf, b"Content-Type", kind)?
        }
        own(&mut buf, b"Accept", b"application/json")?
    }
    if let Some(body) = body {
        own(
            &mut buf,
            b"Content-Length",
            body.bytes.len().to_string().as_bytes(),
        )?;
        if let Some(kind) = kind.filter(|_| !json) {
            own(&mut buf, b"Content-Type", kind)?;
        }
    }
    buf.extend(b"\r\n");
    Ok(buf)
}
/// Standard output without a buffer, for -N.
struct Direct;
impl Write for Direct {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let mut out = io::stdout();
        let n = out.write(data)?;
        out.flush().map(|()| n)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
fn output(opts: &Options, path: Option<&OsStr>) -> Result<Box<dyn Write>> {
    match path {
        Some(p) if p != "-" => Ok(Box::new(File::create(p).map_err(|_| WRITE)?)),
        _ if opts.has("no-buffer") => Ok(Box::new(Direct)),
        _ => Ok(Box::new(io::stdout())),
    }
}
const RANGE: Error = (33, "Cannot resume at the requested offset");

fn resume_offset(opts: &Options, path: Option<&OsStr>) -> Result<u64> {
    let Some(value) = opts.get("continue-at") else {
        return Ok(0);
    };
    if opts.has("range") {
        return Err(BAD);
    }
    if value != b"-" {
        return opts.number("continue-at").map(Option::unwrap_or_default);
    }
    let Some(path) = path else {
        return Ok(0);
    };
    match std::fs::metadata(path) {
        Ok(meta) => Ok(meta.len()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(0),
        Err(_) => Err(WRITE),
    }
}

/// Where a transfer starts. Another try starts where the first one did, so take
/// back what a failed one added to the file.
fn resume(opts: &Options, path: Option<&OsStr>, resumed: &mut Option<(u64, u64)>) -> Result<u64> {
    let meta = path.and_then(|p| std::fs::metadata(p).ok());
    let length = meta.filter(|m| m.is_file()).map_or(0, |m| m.len());
    let Some((offset, first)) = *resumed else {
        let offset = resume_offset(opts, path)?;
        *resumed = Some((offset, length));
        return Ok(offset);
    };
    if let Some(path) = path.filter(|_| opts.has("continue-at") && length > first) {
        let file = File::options().write(true).open(path).map_err(|_| WRITE)?;
        file.set_len(first).map_err(|_| WRITE)?;
    }
    Ok(offset)
}

fn check_range(reply: &Response, offset: u64) -> Result<()> {
    let mut fields = reply.headers(b"Content-Range");
    let (unit, span) = split(fields.next().ok_or(RANGE)?, b' ');
    let (bounds, total) = split(span, b'/');
    let (start, end) = split(bounds, b'-');
    let number = |s: &[u8]| {
        std::str::from_utf8(s)
            .ok()
            .and_then(|s| s.parse::<u64>().ok())
            .ok_or(RANGE)
    };
    if fields.next().is_some() || !unit.eq_ignore_ascii_case(b"bytes") {
        return Err(RANGE);
    }
    if reply.status == 416 && bounds == b"*" && total.iter().all(u8::is_ascii_digit) {
        return (number(total)? == offset).then_some(()).ok_or(RANGE);
    }
    let end = number(end)?;
    if reply.status != 206
        || number(start)? != offset
        || end < offset
        || (total != b"*" && end >= number(total)?)
        || reply.length().is_some_and(|len| len != end - offset + 1)
    {
        return Err(RANGE);
    }
    Ok(())
}

/// Make the directories that a file needs, for --create-dirs.
fn directories(opts: &Options, path: &OsStr) -> Result<()> {
    let parent = std::path::Path::new(path).parent();
    match parent.filter(|_| opts.has("create-dirs")) {
        Some(parent) => std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o750)
            .create(parent)
            .map_err(|_| WRITE),
        None => Ok(()),
    }
}

pub(crate) fn destination(
    opts: &Options,
    path: Option<&OsStr>,
    offset: u64,
) -> Result<Box<dyn Write>> {
    if let Some(p) = path {
        directories(opts, p)?;
        if opts.has("continue-at") {
            let file = File::options()
                .append(true)
                .create(offset == 0 || opts.get("continue-at") != Some(b"-"))
                .open(p)
                .map_err(|_| WRITE)?;
            let own = opts.get("continue-at") == Some(b"-");
            if own && file.metadata().map_err(|_| WRITE)?.len() != offset {
                return Err(RANGE);
            }
            return Ok(Box::new(file));
        }
    }
    output(opts, path)
}
#[derive(Default)]
pub(crate) struct Report {
    elapsed: Duration,
    /// The address of the last server, or the name of a Unix socket.
    pub(crate) remote: Vec<u8>,
    /// How many connections the transfer made.
    pub(crate) connects: usize,
    /// The version of HTTP of the last reply.
    version: &'static str,
    content_type: Vec<u8>,
    exitcode: u8,
    pub(crate) status: u16,
    pub(crate) size: u64,
    hops: usize,
    /// The scheme of %{url_effective}, with its "://".
    scheme: &'static [u8],
    /// The last URL, once there is something to report about it.
    url: Option<Url>,
    /// Seconds that the server asks for before another try.
    wait: Option<u64>,
    /// When the file last changed, in seconds since 1970.
    pub(crate) modified: Option<i64>,
}

fn report(mut format: &[u8], info: &Report) -> Result<()> {
    let Some(url) = &info.url else {
        return Ok(());
    };
    let mut out = Vec::new();
    while let Some((&ch, tail)) = format.split_first() {
        format = tail;
        match (ch, tail.split_first()) {
            (b'%', Some((b'{', s))) if s.contains(&b'}') => {
                let (key, rest) = split(s, b'}');
                format = rest;
                match key {
                    b"http_code" | b"response_code" => {
                        out.extend(format!("{:03}", info.status).bytes())
                    }
                    b"time_total" => {
                        out.extend(format!("{:.6}", info.elapsed.as_secs_f64()).bytes())
                    }
                    b"content_type" => out.extend(&info.content_type),
                    b"remote_ip" => out.extend(&info.remote),
                    b"num_connects" => out.extend(info.connects.to_string().bytes()),
                    b"http_version" => out.extend(match info.version {
                        "" => b"0",
                        version => version.as_bytes(),
                    }),
                    b"exitcode" => out.extend(info.exitcode.to_string().bytes()),
                    b"size_download" => out.extend(info.size.to_string().bytes()),
                    b"num_redirects" => out.extend(info.hops.to_string().bytes()),
                    b"url_effective" => {
                        out.extend(match url.scheme {
                            Scheme::Https => b"https://".as_slice(),
                            Scheme::Http => b"http://",
                            Scheme::Ftp => info.scheme,
                        });
                        out.extend(&url.authority);
                        out.extend(&url.target)
                    }
                    _ => {
                        let _ = io::stderr().write_all(
                            &[b"curl: unknown --write-out variable: '", key, b"'\n"].concat(),
                        );
                    }
                }
            }
            (b'%', Some((b'%', s))) => {
                out.push(b'%');
                format = s
            }
            (b'\\', Some((&c, s))) => {
                format = s;
                out.push(match c {
                    b'n' => 10,
                    b'r' => 13,
                    b't' => 9,
                    _ => c,
                })
            }
            _ => out.push(ch),
        }
    }
    io::stdout().write_all(&out).map_err(|_| WRITE)
}
/// Whether a URL has brackets or braces other than those of an IPv6 address.
fn globs(raw: &[u8]) -> bool {
    let start = raw
        .windows(3)
        .position(|w| w == b"://")
        .map_or(0, |at| at + 3);
    let place = raw[start..].split(|b| b"/?#".contains(b)).next();
    let host = place.and_then(|place| place.rsplit(|b| *b == b'@').next());
    let mut parts = host
        .and_then(|host| host.strip_prefix(b"["))
        .map(|rest| split(rest, b']'));
    let literal = parts.take_if(|(ip, _)| bu_inet::parse_ip(split(ip, b'%').0).is_some());
    let brackets = raw.iter().filter(|b| b"[]{}".contains(b)).count();
    brackets > if literal.is_some() { 2 } else { 0 }
}
#[test]
fn an_address_is_no_glob() {
    for (url, glob) in [
        ("http://h/", false),
        ("http://[::1]/a", false),
        ("[fe80::1%25en0]:80/a", false),
        ("http://u:p@[::1]:81/a", false),
        ("http://[::1]/[1-3]", true),
        ("http://[1-3]/", true),
        ("http://h/{a,b}", true),
        ("http://h/?[::1]", true),
    ] {
        assert_eq!(globs(url.as_bytes()), glob, "{url}");
    }
}
const TFTP: &[u8] = b"tftp://";
/// The URL and its scheme for %{url_effective}. A tftp:// URL is read as an
/// ftp:// one whose port defaults to 69.
fn target(raw: &[u8], braces: bool) -> Result<(&'static [u8], Url)> {
    let scheme = raw
        .windows(3)
        .position(|w| w == b"://")
        .map(|i| raw[..i].to_ascii_lowercase());
    if scheme.as_deref() == Some(b"tftp") {
        let mut url = Url::parse(&[b"ftp", &raw[4..]].concat()).map_err(|_| URL)?;
        let host_port = url
            .authority
            .rsplit(|b| *b == b']')
            .next()
            .unwrap_or_default();
        if !host_port.contains(&b':') {
            url.port = 69;
        }
        return Ok((TFTP, url));
    }
    let url = if braces {
        Url::parse_braces(raw)
    } else {
        Url::parse(raw)
    }
    .map_err(|_| URL)?;
    Ok((
        if url.scheme == Scheme::Ftp {
            b"ftp://"
        } else {
            b""
        },
        url,
    ))
}
/// The time of -z: fetch what changed after it or, with `unmodified`, before.
#[derive(Clone, Copy)]
struct Since {
    at: i64,
    unmodified: bool,
}
impl Since {
    /// A date in UTC, or else a file whose time counts.
    fn read(opts: &Options) -> Option<Self> {
        let text = opts.get("time-cond")?;
        let (text, unmodified) = match text.strip_prefix(b"-") {
            Some(text) => (text, true),
            None => (text, false),
        };
        let midnight = || date::parse(&[text, b" 00:00"].concat());
        let seconds = |time: SystemTime| {
            let after = time.duration_since(SystemTime::UNIX_EPOCH).ok()?;
            i64::try_from(after.as_secs()).ok()
        };
        let file = || {
            let meta = std::fs::metadata(OsStr::from_bytes(text)).ok()?;
            seconds(meta.modified().ok()?)
        };
        let at = date::parse(text).or_else(midnight).or_else(file);
        if at.is_none() {
            opts.warn("Illegal date format for -z, --time-cond (and not a filename). ");
            opts.warn("Disabling time condition. See curl_getdate(3) for valid date syntax.");
        }
        at.map(|at| Self { at, unmodified })
    }
    /// Whether the reply has nothing that the user wants. A server that
    /// checks If-Unmodified-Since itself answers 412.
    fn excludes(self, status: u16, modified: Option<i64>) -> bool {
        match status {
            304 => true,
            412 => self.unmodified,
            200 => modified.is_some_and(|m| (m > self.at) == self.unmodified),
            _ => false,
        }
    }
}
fn now() -> i64 {
    let since = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH);
    since.map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
}

/// What the transfers of one command share.
pub(super) struct Session<'a> {
    opts: &'a Options<'a>,
    body: Option<Payload>,
    dump: Option<Box<dyn Write>>,
    jar: Option<Jar>,
    since: Option<Since>,
    rate: Option<u64>,
    /// The offset that -C gave the first try of a URL, and how long the file
    /// was then.
    resumed: Option<(u64, u64)>,
    /// The file that the last try of a URL wrote, which -J can replace.
    made: Option<OsString>,
    lines: Pool,
}
impl<'a> Session<'a> {
    pub(super) fn new(opts: &'a Options<'a>, body: Option<Payload>) -> Result<Self> {
        // -b names a file unless it holds a cookie. A missing file is an
        // empty jar, as it is before the first run.
        let mut jar = None;
        for name in opts.all("cookie").filter(|c| !c.contains(&b'=')) {
            let text = super::read(name).unwrap_or_default();
            jar.get_or_insert_with(|| Jar::new(Dialect::Curl))
                .load(&text, now());
        }
        if opts.has("cookie-jar") {
            jar.get_or_insert_with(|| Jar::new(Dialect::Curl));
        }
        Ok(Self {
            opts,
            body,
            dump: None,
            jar,
            since: Since::read(opts),
            rate: opts.rate()?,
            resumed: None,
            made: None,
            lines: Pool::default(),
        })
    }

    /// Write the jar that -c names. The transfers are done, so a failure is
    /// only a warning.
    pub(super) fn save_cookies(&self) {
        let (Some(name), Some(jar)) = (self.opts.get("cookie-jar"), &self.jar) else {
            return;
        };
        let mut text = b"# Netscape HTTP Cookie File\n\
              # https://curl.se/docs/http-cookies.html\n\
              # This file was generated by libcurl! Edit at your own risk.\n\n"
            .to_vec();
        text.extend(jar.lines(true, now()));
        let done = if name == b"-" {
            io::stdout().write_all(&text)
        } else {
            std::fs::write(OsStr::from_bytes(name), text)
        };
        if done.is_err() {
            let name = String::from_utf8_lossy(name);
            self.opts.warn(&format!("failed to save cookies in {name}"));
        }
    }

    /// Fetch one URL, trying again as --retry allows.
    pub(super) fn fetch(&mut self, raw: &[u8], dest: Option<Option<&OsStr>>) -> Result<()> {
        let opts = self.opts;
        let mut tries = opts.number("retry")?.unwrap_or(0);
        let fixed = opts.number("retry-delay")?.filter(|n| *n > 0);
        let limit = opts.number("retry-max-time")?.filter(|n| *n > 0);
        let limit = limit.map(Duration::from_secs);
        let start = Instant::now();
        let mut pause = 1;
        let upload = ftp::upload(opts);
        self.resumed = None;
        self.made = None;
        loop {
            let mut info = Report::default();
            let begun = Instant::now();
            let result = self.transfer(raw, dest, &upload, &mut info);
            info.elapsed = begun.elapsed();
            let reason = Some(&result).filter(|_| tries > 0);
            if let Some(reason) = reason.and_then(|result| transient(opts, result, &info)) {
                let seconds = info.wait.or(fixed).unwrap_or(pause);
                let wait = Duration::from_secs(seconds);
                if limit.is_none_or(|limit| start.elapsed().saturating_add(wait) <= limit) {
                    if let Err(error) = result {
                        opts.complain(error);
                    }
                    let plural = if seconds == 1 { "" } else { "s" };
                    let left = if tries == 1 { "retry" } else { "retries" };
                    opts.warn(&format!(
                        "Problem {reason}. Will retry in {seconds} second{plural}. {tries} {left} left."
                    ));
                    std::thread::sleep(wait);
                    // Each pause is twice the last, up to ten minutes.
                    pause = (pause * 2).min(600);
                    tries -= 1;
                    continue;
                }
            }
            let Some(format) = opts.get("write-out") else {
                return result;
            };
            info.exitcode = result.as_ref().err().map_or(0, |e| e.0);
            return result.and(report(format, &info));
        }
    }
}

/// Why another try could go better, or None when it could not.
fn transient(opts: &Options, result: &Result<()>, info: &Report) -> Option<&'static str> {
    let ftp = info.url.as_ref().is_some_and(|u| u.scheme == Scheme::Ftp);
    match (result, info.status) {
        (Err(error), _) if *error == TIME => Some(": timeout"),
        (Err(error), _) if *error == REFUSED && opts.has("retry-connrefused") => {
            Some(": connection refused")
        }
        (_, 408 | 429 | 500 | 502 | 503 | 504 | 522 | 524) if !ftp => Some(": HTTP error"),
        (Err(_), 400..=499) if ftp => Some(": FTP error"),
        (Err(_), _) if opts.has("retry-all-errors") => Some("(retrying all errors)"),
        _ => None,
    }
}

impl Session<'_> {
    fn transfer(
        &mut self,
        raw: &[u8],
        dest: Option<Option<&OsStr>>,
        upload: &Result<Option<Payload>>,
        info: &mut Report,
    ) -> Result<()> {
        let opts = self.opts;
        let deadline = duration(opts.get("max-time"))?
            .map(|d| Instant::now().checked_add(d).ok_or(BAD))
            .transpose()?;
        let literal = opts.has("globoff");
        if !literal && globs(raw) {
            return Err((3, "URL globbing is unsupported"));
        }
        let (scheme, mut origin) = target(raw, literal)?;
        info.scheme = scheme;
        let mut body = self.body.as_ref();
        if opts.has("get") && !opts.has("form") && !opts.has("form-string") {
            if let Some(data) = body.take() {
                let mut query = bu_http::url::encode(&data.bytes);
                lower_escapes(&mut query);
                origin.target.push(if origin.target.contains(&b'?') {
                    b'&'
                } else {
                    b'?'
                });
                origin.target.extend(query);
            }
        }
        // -T to a URL that ends in a slash names the remote file after the local one.
        if let Some(name) = opts.get("upload-file").filter(|n| *n != b"-") {
            let end = origin.path().len();
            if origin.path().ends_with(b"/") {
                let base = name.rsplit(|b| *b == b'/').next().unwrap_or(name);
                let query = origin.target.split_off(end);
                origin.target.extend(bu_http::url::encode(base));
                origin.target.extend(query);
            }
        }
        let own_name = matches!(dest, Some(None));
        let path = match dest {
            // The last name of an ftp:// or tftp:// path names the output,
            // including a directory's, and the reference's default otherwise.
            Some(None) if origin.scheme == Scheme::Ftp => {
                let mut trimmed = origin.path();
                while let Some(rest) = trimmed.strip_suffix(b"/") {
                    trimmed = rest
                }
                let file = trimmed.rsplit(|b| *b == b'/').next().unwrap();
                Some(OsStr::from_bytes(if matches!(file, b"" | b"." | b"..") {
                    b"curl_response"
                } else {
                    file
                }))
            }
            Some(None) => {
                let raw_path = split(split(raw, b'#').0, b'?').0;
                let file = raw_path.rsplit(|b| *b == b'/').next().unwrap();
                if origin.path().ends_with(b"/") || matches!(file, b"" | b"." | b"..") {
                    return Err((23, "Remote file name has no length"));
                }
                Some(OsStr::from_bytes(file))
            }
            _ => dest.flatten(),
        };
        let within = |name: &OsStr| match opts.get("output-dir") {
            Some(dir) => PathBuf::from(OsStr::from_bytes(dir)).join(name).into(),
            None => name.to_owned(),
        };
        let path: Option<OsString> = path.filter(|p| *p != "-").map(within);
        let offset = resume(opts, path.as_deref(), &mut self.resumed)?;
        if self.dump.is_none() {
            if let Some(p) = opts.get("dump-header") {
                self.dump = Some(output(opts, Some(OsStr::from_bytes(p)))?);
            }
        }
        let mut put = matches!(upload, Ok(Some(_)));
        if let Ok(Some(upload)) = upload {
            body = Some(upload);
        }
        info.url = Some(origin.clone());
        let uploaded = upload.as_ref().map_err(|e| *e)?.as_ref();
        let first = match (scheme, origin.scheme) {
            (TFTP, _) => "tftp",
            (_, Scheme::Ftp) => "ftp",
            (_, Scheme::Http) => "http",
            (_, Scheme::Https) => "https",
        };
        route::permitted(opts, first, false)?;
        if origin.scheme == Scheme::Ftp {
            route::path(opts, &origin)?;
            let job = ftp::Job {
                url: &origin,
                path: path.as_deref(),
                offset,
                upload: uploaded.map(|u| &u.bytes[..]),
                rate: self.rate,
                deadline,
            };
            if scheme == TFTP {
                ftp::tftp(opts, &job, info)?;
            } else {
                ftp::ftp(opts, &job, &mut self.dump, info)?;
            }
            return keep_time(opts, path.as_deref(), info);
        }
        let mut url = origin.clone();
        let mut trusted = true;
        let head = opts.has("head");
        let include = head || opts.has("include");
        let mut pending = Vec::new();
        let limit = match opts.get("max-redirs") {
            None => DEFAULT_REDIRECTS,
            Some(b"-1") => usize::MAX,
            Some(n) => std::str::from_utf8(n)
                .ok()
                .and_then(|s| s.parse().ok())
                .ok_or(BAD)?,
        };
        let login = opts.login(&origin)?;
        let mut auth = opts.auth(&origin, login.clone())?;
        let mut answered = false;
        let mut speech = Speech::read(opts);
        let mut refusals = 0;
        loop {
            if url.scheme == Scheme::Ftp {
                return Err((1, "unsupported protocol"));
            }
            info.url = Some(url.clone());
            let verb = opts.get("request").unwrap_or(if head {
                b"HEAD"
            } else if put {
                b"PUT"
            } else if body.is_some() {
                b"POST"
            } else {
                b"GET"
            });
            let tls = url.scheme == Scheme::Https;
            let place = Place::new(opts, &url, route::path(opts, &url)?)?;
            let proxied = place.path.reader().is_some();
            let mut headers = Vec::new();
            let kept = self.lines.take(&place);
            let reused = kept.is_some();
            let mut line = match kept {
                Some(line) => line,
                None => {
                    let (headers, connects) = (&mut headers, &mut info.connects);
                    Line::open(opts, &url, place, speech, deadline, headers, connects)?
                }
            };
            line.settle(deadline);
            info.remote = line.remote().to_vec();
            let ask = Ask {
                url: &url,
                trusted,
                proxy: line.place.path.reader(),
                tunneled: line.place.path.tunneled && !line.place.path.proxies.is_empty(),
                upgrade: speech == Speech::Two && !tls && line.old() && !proxied,
                verb,
                body,
                offset,
                cookies: self.jar.as_ref().and_then(|jar| jar.field(&url, now())),
                since: self.since,
            };
            let req = request(opts, &ask, &mut auth)?;
            if opts.has("verbose") {
                let _ =
                    io::stderr().write_all(&[b"> ".as_slice(), split(&req, 10).0, b"\n"].concat());
            }
            let bytes = body.map(|b| &b.bytes[..]);
            let limits = (self.rate, deadline);
            let reply = match line.exchange(&req, bytes, limits, &mut headers) {
                Ok(reply) => reply,
                // As the reference does it, whatever the request asks for: once
                // when a kept connection ends, and up to five times when an
                // HTTP/2 server did not take the request.
                Err((Again::Silent, error)) if reused && error != TIME => {
                    self.lines.0.clear();
                    continue;
                }
                Err((Again::Refused, _)) => {
                    if refusals == 5 {
                        return Err((56, "Connection died, tried 5 times before giving up"));
                    }
                    refusals += 1;
                    self.lines.0.clear();
                    continue;
                }
                Err((_, (_, text))) if text.ends_with(OLDER) && speech != Speech::One => {
                    speech = Speech::One;
                    self.lines.0.clear();
                    continue;
                }
                Err((_, error)) => return Err(error),
            };
            let lasts = reply.lasts();
            info.version = reply.version;
            let status = reply.status;
            info.status = status;
            info.content_type = reply.header(b"content-type").unwrap_or_default().to_vec();
            info.modified = reply.header(b"last-modified").and_then(date::parse);
            info.wait = reply.header(b"retry-after").and_then(retry_after);
            if let Some(jar) = &mut self.jar {
                jar.store(&url, &reply, now());
            }
            if opts.has("verbose") {
                eprintln!("< HTTP {status}")
            }
            if let Some(file) = &mut self.dump {
                file.write_all(&headers).map_err(|_| WRITE)?
            }
            if status == 401
                && !answered
                && !opts.has("oauth2-bearer")
                && (opts.has("digest") || opts.has("anyauth"))
                && auth.challenge(&url, &reply, 0, opts.has("anyauth")).is_ok()
            {
                answered = true;
                if line.skip(reply)? {
                    self.lines.keep(line);
                }
                continue;
            }
            let follow = opts.has("location") || opts.has("location-trusted");
            if follow && matches!(status, 301 | 302 | 303 | 307 | 308) {
                if let Some(location) = reply.header(b"location") {
                    if include && path.is_none() {
                        io::stdout().write_all(&headers).map_err(|_| WRITE)?;
                    }
                    if info.hops == limit {
                        return Err(message(47, format!("Maximum ({limit}) redirects followed")));
                    }
                    let next = url.resolve(location).map_err(|_| URL)?;
                    let name = match next.scheme {
                        Scheme::Http => "http",
                        Scheme::Https => "https",
                        Scheme::Ftp => "ftp",
                    };
                    route::permitted(opts, name, true)?;
                    if opts.has("location-trusted") && !url.allows(&next, false) {
                        auth = opts.auth(&next, login.clone())?;
                    }
                    url = next;
                    trusted = opts.has("location-trusted") || origin.allows(&url, false);
                    if include && path.is_some() {
                        // Keep -i and -I out of the destination until success.
                        // Even with unlimited hops, retain at most the default
                        // chain's worth of full-size bu-http header blocks.
                        if pending.len() + headers.len() > DEFAULT_REDIRECTS * 65536 {
                            return Err((56, "redirect headers too large"));
                        }
                        pending.extend_from_slice(&headers);
                    }
                    // A POST turns into a GET, and an upload does after a 303.
                    if status == 303 || matches!(status, 301 | 302) && !put {
                        body = None;
                        put = false;
                    }
                    info.hops += 1;
                    answered = false;
                    if line.skip(reply)? {
                        self.lines.keep(line);
                    }
                    continue;
                }
            }

            let http_error = || {
                let text = format!("The requested URL returned error: {status}");
                Err(message(22, text))
            };
            if offset > 0 && status == 416 && check_range(&reply, offset).is_ok() {
                // The requested range starts at EOF. Discard any error body.
                return (resume_offset(opts, path.as_deref())? == offset)
                    .then_some(())
                    .ok_or(RANGE);
            }
            if status >= 400 && opts.has("fail") {
                return http_error();
            }
            let unwanted = self
                .since
                .is_some_and(|since| since.excludes(status, info.modified));
            if unwanted && !include {
                // Leave the file that this one would have replaced.
                return if status >= 400 && opts.has("fail-with-body") {
                    http_error()
                } else {
                    Ok(())
                };
            }
            if offset > 0 {
                check_range(&reply, offset)?;
            }
            // -J takes the name the server gives, but replaces no file for it.
            let given = reply
                .disposition()
                .filter(|_| own_name && opts.has("remote-header-name"));
            let path = match &given {
                Some(name) => Some(within(OsStr::from_bytes(name))),
                None => path,
            };
            let mut sink = if given.is_some() && (path.is_none() || self.made != path) {
                fresh(opts, path.as_deref())?
            } else {
                destination(opts, path.as_deref(), offset)?
            };
            self.made.clone_from(&path);
            if include {
                sink.write_all(&pending).map_err(|_| WRITE)?;
                sink.write_all(&headers).map_err(|_| WRITE)?;
            }
            if !head && !unwanted {
                let mut sink = Paced::new(&mut sink, self.rate, deadline);
                let copied = if opts.has("compressed") {
                    reply.copy_decoded(&mut line, &mut sink)
                } else {
                    reply.copy_body(&mut line, &mut sink)
                };
                info.size = copied.map_err(failure)?;
                if line.finish(lasts)? {
                    self.lines.keep(line);
                }
            }
            sink.flush().map_err(|_| WRITE)?;
            drop(sink);
            keep_time(opts, path.as_deref(), info)?;
            return if status >= 400 && opts.has("fail-with-body") {
                http_error()
            } else {
                Ok(())
            };
        }
    }
}

/// A file that must not exist yet.
fn fresh(opts: &Options, path: Option<&OsStr>) -> Result<Box<dyn Write>> {
    let path = path.ok_or(WRITE)?;
    directories(opts, path)?;
    let file = File::options().write(true).create_new(true).open(path);
    Ok(Box::new(file.map_err(|_| WRITE)?))
}

/// Give a saved file the time that the server gave, for -R.
fn keep_time(opts: &Options, path: Option<&OsStr>, info: &Report) -> Result<()> {
    let time = info
        .modified
        .filter(|_| opts.has("remote-time"))
        .and_then(|at| u64::try_from(at).ok())
        .and_then(|at| SystemTime::UNIX_EPOCH.checked_add(Duration::from_secs(at)));
    if let (Some(path), Some(time)) = (path, time) {
        let kept = File::options().append(true).open(path);
        if kept.and_then(|file| file.set_modified(time)).is_err() {
            opts.warn("Failed to set the filetime on the output");
        }
    }
    Ok(())
}

/// Seconds, or a date (RFC 9110 section 10.2.3).
fn retry_after(value: &[u8]) -> Option<u64> {
    let seconds = std::str::from_utf8(value).ok().and_then(|n| n.parse().ok());
    let until = || u64::try_from(date::parse(value)? - now()).ok();
    seconds.or_else(until).filter(|n| *n > 0)
}

/// The reference writes the escapes of a -G query in small letters.
fn lower_escapes(query: &mut [u8]) {
    for i in 0..query.len().saturating_sub(2) {
        if query[i] == b'%' && query[i + 1..i + 3].iter().all(u8::is_ascii_hexdigit) {
            query[i + 1..i + 3].make_ascii_lowercase();
        }
    }
}

#[test]
fn a_tunnel_keeps_the_secret_of_the_proxy() {
    let args = [
        "-q",
        "-H",
        "Proxy-Authorization: Basic eDp5",
        "-H",
        "X-Plain: yes",
    ];
    let args = args.map(OsString::from);
    let Ok(opts) = parse(&args) else {
        panic!("bad options")
    };
    let url = Url::parse(b"https://example.test/").unwrap();
    for (tunneled, sent) in [(false, true), (true, false)] {
        let ask = Ask {
            url: &url,
            trusted: true,
            proxy: None,
            tunneled,
            upgrade: false,
            verb: b"GET",
            body: None,
            offset: 0,
            cookies: None,
            since: None,
        };
        let text = request(&opts, &ask, &mut Auth::new(url.clone(), None)).unwrap();
        let text = String::from_utf8(text).unwrap();
        assert_eq!(text.contains("Proxy-Authorization"), sent);
        assert!(text.contains("X-Plain: yes"));
    }
}
