//! The head of an answer, and the filters that its body goes through: ranges, gzip, and
//! chunks.
use crate::{
    conf::*,
    content::has_tag,
    log::since_epoch,
    pages,
    serve::{Body, Exchange, Outcome, Piece, Reply},
};
use bu_flate::GzipPacker;
use std::{
    fs::File,
    io,
    os::unix::fs::FileExt,
    sync::atomic::{AtomicU64, Ordering},
};

/// Whether the client takes gzip, and the configuration lets it have some.
pub fn takes_gzip(x: &Exchange, settings: &Settings) -> bool {
    let request = &x.request;
    if request.version < settings.gzip_http_version {
        return false;
    }
    let field = request.field("accept-encoding").unwrap_or_default();
    let accepts = field.split(|byte| *byte == b',').any(|coding| {
        let mut parts = coding.split(|byte| *byte == b';').map(<[u8]>::trim_ascii);
        let is_gzip = parts
            .next()
            .is_some_and(|name| name.eq_ignore_ascii_case(b"gzip"));
        // A weight of zero is a refusal: RFC 9110 section 12.4.2.
        is_gzip
            && !parts.any(|part| {
                let weight = part
                    .strip_prefix(b"q=")
                    .or_else(|| part.strip_prefix(b"Q="));
                weight.is_some_and(|weight| weight.iter().all(|byte| b"0.".contains(byte)))
            })
    });
    if !accepts {
        return false;
    }
    let agent = request.field("user-agent").unwrap_or_default();
    let has = |name: &[u8]| agent.windows(name.len()).any(|part| part == name);
    let is_disabled = settings.gzip_disable.iter().any(|browser| match browser {
        Browsers::Msie6 => is_old_msie(agent) && !has(b"SV1"),
        Browsers::Like(pattern) => pattern.matches(agent),
    });
    !is_disabled
}
/// Internet Explorer 4 to 6.
fn is_old_msie(agent: &[u8]) -> bool {
    let place = agent.windows(5).position(|part| part == b"MSIE ");
    place.is_some_and(|place| matches!(agent.get(place + 5..place + 7), Some([b'4'..=b'6', b'.'])))
}
/// Whether an answer may be packed for a proxy, by its fields.
fn suits_proxy(x: &Exchange, settings: &Settings, fields: &Fields, reply: &Reply) -> bool {
    if x.request.field("via").is_none() {
        return true;
    }
    let set = settings.gzip_proxied;
    let has = |bit: u16| set & bit != 0;
    let control = |word: &[u8]| {
        fields.list.iter().any(|(name, value)| {
            name.eq_ignore_ascii_case("cache-control")
                && value
                    .to_ascii_lowercase()
                    .windows(word.len())
                    .any(|part| part == word)
        })
    };
    let is_expired = fields.list.iter().any(|(name, value)| {
        let date = bu_http::date::parse(value);
        name == "Expires" && date.is_some_and(|date| date <= since_epoch().as_secs() as i64)
    });
    has(proxied::ANY)
        || has(proxied::AUTH) && x.request.field("authorization").is_some()
        || has(proxied::EXPIRED) && is_expired
        || has(proxied::NO_CACHE) && control(b"no-cache")
        || has(proxied::NO_STORE) && control(b"no-store")
        || has(proxied::PRIVATE) && control(b"private")
        || has(proxied::NO_LAST_MODIFIED) && reply.modified.is_none()
        || has(proxied::NO_ETAG) && reply.etag.is_none()
}

/// The parts of a file that a Range field asks for: RFC 9110 section 14.
#[derive(Debug, PartialEq)]
enum Ranges {
    /// The field says nothing that counts here.
    None,
    Parts(Vec<(u64, u64)>),
    Unsatisfied,
}
fn ranges(field: &[u8], size: u64, most: usize) -> Ranges {
    let Some(rest) = field
        .split_at_checked(6)
        .filter(|(unit, _)| unit.eq_ignore_ascii_case(b"bytes="))
    else {
        return Ranges::None;
    };
    let mut parts = Vec::new();
    let mut count = 0;
    for part in rest.1.split(|byte| *byte == b',').map(<[u8]>::trim_ascii) {
        count += 1;
        if count > most {
            return Ranges::None;
        }
        let Some(dash) = part.iter().position(|byte| *byte == b'-') else {
            return Ranges::Unsatisfied;
        };
        let (first, last) = (part[..dash].trim_ascii(), part[dash + 1..].trim_ascii());
        let number = |text: &[u8]| crate::units::number(text).filter(|n| i64::try_from(*n).is_ok());
        let (start, end) = match (number(first), number(last)) {
            (Some(start), None) if last.is_empty() => (start, size),
            (Some(start), Some(last)) if start <= last => (start, size.min(last + 1)),
            (None, Some(count)) if first.is_empty() => (size.saturating_sub(count), size),
            _ => return Ranges::Unsatisfied,
        };
        if start < end {
            parts.push((start, end));
        }
    }
    let total: u64 = parts.iter().map(|(start, end)| end - start).sum();
    match parts.is_empty() {
        true => Ranges::Unsatisfied,
        // Whoever asks for more than all of it gets it once.
        false if total > size => Ranges::None,
        false => Ranges::Parts(parts),
    }
}

/// The fields of a head that come behind those that every answer has.
#[derive(Default)]
struct Fields {
    list: Vec<(String, Vec<u8>)>,
}
impl Fields {
    fn add(&mut self, name: &str, value: impl Into<Vec<u8>>) {
        self.list.push((name.into(), value.into()));
    }
}

/// An answer on its way.
pub struct Output {
    /// The bytes that are ready, and how many of them went out.
    pub ready: Vec<u8>,
    pub at: usize,
    pub body: Body,
    is_chunked: bool,
    pub has_trailer: bool,
    packer: Option<GzipPacker>,
    block: usize,
    has_ended: bool,
    pub keeps: bool,
    pub uses_sendfile: bool,
}
/// What to do next for an answer.
pub enum Turn {
    /// Send the bytes that are ready.
    Bytes,
    /// Send this part of the file.
    File(u64, u64),
    End,
}

/// Put the counter of a multipart answer between its parts.
static BOUNDARY: AtomicU64 = AtomicU64::new(0);

/// Whether add_header without `always` is for this code, and expires.
fn is_usual(status: u16) -> bool {
    matches!(
        status,
        200 | 201 | 204 | 206 | 301 | 302 | 303 | 304 | 307 | 308
    )
}

/// Whether the connection can go on behind this answer.
fn keeps(x: &Exchange, settings: &Settings, is_ending: bool) -> bool {
    let agent = x.request.field("user-agent").unwrap_or_default();
    let has = |name: &[u8]| agent.windows(name.len()).any(|part| part == name);
    let (msie, safari) = settings.keepalive_disable;
    let is_barred = msie && x.request.method() == b"POST" && is_old_msie(agent)
        || safari && has(b"Safari/") && has(b"Mac OS X") && !has(b"Chrome/");
    // A connection with many requests at once has other ways to say that it ends.
    x.request.version != 20
        && x.request.keeps
        && !x.closes
        && !is_ending
        && !is_barred
        && !settings.keepalive_timeout.0.is_zero()
        && x.link.requests.get() < settings.keepalive_requests
        && x.link.started.elapsed() < settings.keepalive_time
}

/// Turn an answer into the bytes that go out.
pub fn finish(x: &mut Exchange, mut reply: Reply, is_ending: bool) -> Output {
    let settings = x.settings();
    let mut status = x.final_status(reply.status);
    if status != 200 && reply.status == 200 {
        // The page of an error is no copy of a file for a cache.
        (reply.modified, reply.has_ranges) = (None, false);
    }
    x.status = status;
    let mut fields = Fields::default();
    let mut packs = false;
    let mut vary = settings.gzip_vary && x.varies;
    let is_packable = settings.gzip
        && !reply.is_packed
        && matches!(status, 200 | 403 | 404)
        && reply
            .kind
            .as_ref()
            .is_some_and(|kind| settings.gzip_types.has(kind))
        && reply
            .length
            .is_none_or(|length| length >= settings.gzip_min_length);

    // expires and add_header speak of the answer as it is before it is packed, and can ask
    // for each field that is there so far, those of the lines before them among them.
    let mut more = Fields::default();
    let can_chunk = x.request.version >= 11 && settings.chunked_transfer_encoding;
    let has_end = reply.length.is_some() || can_chunk || matches!(status, 204 | 304);
    let is_asked = matches!(settings.expires, Expires::Variable(_))
        || settings
            .add_header
            .iter()
            .any(|added| added.value.plain().is_none());
    x.head = match is_asked {
        true => first_fields(
            x,
            &settings,
            &reply,
            has_end && keeps(x, &settings, is_ending),
        ),
        false => Vec::new(),
    };
    if is_usual(status) {
        expires(x, &settings, &reply, &mut more);
        for (name, value) in &more.list {
            x.head
                .extend([name.as_bytes(), b": ", value, b"\r\n"].concat());
        }
    }
    let mut etag = reply.etag.clone().map(String::into_bytes);
    let mut modified = reply.modified.map(bu_http::date::format);
    for added in settings.add_header.iter() {
        if !added.always && !is_usual(status) {
            continue;
        }
        let value = x.expand(&added.value);
        if added.name.eq_ignore_ascii_case("last-modified") {
            modified = None;
        } else if added.name.eq_ignore_ascii_case("etag") {
            etag = Some(value).filter(|value| !value.is_empty());
            continue;
        }
        if !value.is_empty() {
            x.head
                .extend([added.name.as_bytes(), b": ", &value, b"\r\n"].concat());
            more.add(&added.name, value);
        }
    }
    if is_packable {
        vary = settings.gzip_vary;
        packs = takes_gzip(x, &settings) && suits_proxy(x, &settings, &more, &reply);
    }

    let size = reply.length;
    let mut content_range = None;
    if packs {
        (reply.length, reply.has_ranges) = (None, false);
        etag = etag.map(|etag| match etag.starts_with(b"\"") {
            true => [b"W/", &etag[..]].concat(),
            false => etag,
        });
    } else if reply.has_ranges && settings.max_ranges != 0 && status == 200 {
        let field = x.request.field("range").filter(|_| suits_range(x, &reply));
        let size = size.unwrap_or(0);
        match field
            .filter(|_| size != 0)
            .map(|field| ranges(field, size, settings.max_ranges))
        {
            Some(Ranges::Unsatisfied) => {
                return match x.fail_range(size) {
                    Some(page) => finish(x, page, is_ending),
                    None => silent(),
                };
            }
            Some(Ranges::Parts(parts)) => {
                (status, reply.has_ranges) = (206, false);
                content_range = cut(&mut reply, &parts, size, x);
            }
            _ => (),
        }
    }
    x.status = status;
    if x.unsatisfied.is_some() && status == 416 {
        content_range = x.unsatisfied.take().map(|size| format!("bytes */{size}"));
    }

    let has_no_body = matches!(status, 204 | 304) || x.is_head();
    let has_trailer = x.request.version >= 11
        && !has_no_body
        && settings
            .add_trailer
            .iter()
            .any(|added| added.always || is_usual(status));
    let has_frames = x.request.version == 20;
    if has_trailer && !has_frames {
        reply.length = None;
    }
    let is_chunked = reply.length.is_none() && !has_no_body && can_chunk && !has_frames;
    // HTTP/0.9 has a body alone.
    let has_head = x.request.version != 9;
    let keeps = has_head
        && keeps(x, &settings, is_ending)
        && (reply.length.is_some() || can_chunk || matches!(status, 204 | 304));
    x.closes |= !keeps;

    // The fields in the order in which the original has them.
    let mut head = Vec::with_capacity(400);
    let mut line = |name: &str, value: &[u8]| {
        head.extend(name.as_bytes());
        head.extend(b": ");
        // No value begins a line of its own.
        head.extend(value.iter().map(|byte| {
            if b"\r\n\0".contains(byte) {
                b' '
            } else {
                *byte
            }
        }));
        head.extend(b"\r\n");
    };
    line("Server", pages::server(settings.server_tokens).as_bytes());
    line("Date", x.clock.now().header.as_bytes());
    if let Some(kind) = reply.kind.as_ref().filter(|_| status != 204) {
        let mut kind = kind.clone();
        if let Some(charset) = &settings.charset {
            let has_none = !kind
                .windows(8)
                .any(|part| part.eq_ignore_ascii_case(b"charset="));
            if has_none && settings.charset_types.has(&kind) {
                let charset = x.expand(charset);
                if !charset.is_empty() {
                    kind.extend([b"; charset=", &charset[..]].concat());
                }
            }
        }
        line("Content-Type", &kind);
    }
    if let Some(length) = reply.length.filter(|_| status != 204) {
        line("Content-Length", length.to_string().as_bytes());
    }
    let location = x.location.take();
    if let Some(location) = location {
        let to = encoded_lines(&location.to);
        if location.is_here && settings.absolute_redirect {
            line("Location", &[&base(x, &settings)[..], &to].concat());
        } else {
            fields.add("Location", to);
        }
    }
    if let Some(date) = modified {
        line("Last-Modified", date.as_bytes());
    }
    if is_chunked {
        line("Transfer-Encoding", b"chunked");
    }
    line("Connection", if keeps { b"keep-alive" } else { b"close" });
    if let Some(seconds) = settings.keepalive_timeout.1.filter(|_| keeps) {
        line("Keep-Alive", format!("timeout={seconds}").as_bytes());
    }
    if vary {
        line("Vary", b"Accept-Encoding");
    }
    if let Some(etag) = etag {
        line("ETag", &etag);
    }
    if reply.is_packed {
        fields.add("Content-Encoding", "gzip");
    }
    if let Some(realm) = x.realm.take().filter(|_| status == 401) {
        fields.add(
            "WWW-Authenticate",
            [b"Basic realm=\"", &realm[..], b"\""].concat(),
        );
    }
    fields.list.extend(more.list);
    if packs {
        fields.add("Content-Encoding", "gzip");
    }
    if let Some(range) = content_range {
        fields.add("Content-Range", range);
    } else if reply.has_ranges && status == 200 && settings.max_ranges != 0 {
        fields.add("Accept-Ranges", "bytes");
    }
    for (name, value) in &fields.list {
        line(name, value);
    }
    head.extend(b"\r\n");
    let first = format!("HTTP/1.1 {status:03} {}\r\n", pages::reason(status));
    x.head = match has_head {
        true => [first.as_bytes(), &head].concat(),
        false => Vec::new(),
    };
    x.around = x.head.len() as u64;

    if has_no_body {
        reply.body = Body::default();
    }
    let (count, buffer) = settings.gzip_buffers;
    let packer = (packs && !has_no_body).then(|| GzipPacker::new(settings.gzip_comp_level));
    if packs {
        x.packed = Some((0, 0));
    }
    Output {
        // A client with frames gets the head in one of them.
        ready: match has_frames {
            true => Vec::new(),
            false => x.head.clone(),
        },
        at: 0,
        body: reply.body,
        is_chunked,
        has_trailer,
        block: match packer {
            Some(_) => count.saturating_mul(buffer).clamp(4096, 1 << 20),
            None => 1 << 16,
        },
        packer,
        has_ended: false,
        keeps,
        uses_sendfile: settings.sendfile && !is_chunked && !has_frames && !x.link.has_tls(),
    }
}
fn silent() -> Output {
    Output {
        ready: Vec::new(),
        at: 0,
        body: Body::default(),
        is_chunked: false,
        has_trailer: false,
        packer: None,
        block: 0,
        has_ended: true,
        keeps: false,
        uses_sendfile: false,
    }
}

/// An address whose bytes cannot end the line that it is on.
fn encoded_lines(to: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(to.len());
    for &byte in to {
        match byte {
            b'\r' | b'\n' | 0 => out.extend(format!("%{byte:02X}").as_bytes()),
            byte => out.push(byte),
        }
    }
    out
}
/// The scheme, the name, and the port of this server, for a redirect.
fn base(x: &mut Exchange, settings: &Settings) -> Vec<u8> {
    let host = match (&x.request.host, settings.server_name_in_redirect) {
        (Some(host), false) => host.clone(),
        (_, true) => x.server_name().to_vec(),
        (None, false) => {
            let address = x.value(&crate::value::Var::ServerAddr).unwrap_or_default();
            match address.contains(&b':') && !address.starts_with(b"unix") {
                true => [b"[", &address[..], b"]"].concat(),
                false => address,
            }
        }
    };
    let port = x.value(&crate::value::Var::ServerPort).unwrap_or_default();
    let mut base = [x.link.scheme(), b"://", &host[..]].concat();
    let usual = if x.link.has_tls() { b"443" } else { &b"80"[..] };
    if settings.port_in_redirect && port != usual && !port.is_empty() {
        base.push(b':');
        base.extend(port);
    }
    base
}

/// What $sent_http_... has while the head is made.
fn first_fields(x: &Exchange, settings: &Settings, reply: &Reply, keeps: bool) -> Vec<u8> {
    let mut head = b"\n".to_vec();
    let mut line = |name: &str, value: &[u8]| {
        head.extend([name.as_bytes(), b": ", value, b"\r\n"].concat());
    };
    if let Some(kind) = &reply.kind {
        line("Content-Type", kind);
    }
    if let Some(length) = reply.length {
        line("Content-Length", length.to_string().as_bytes());
    }
    if let Some(date) = reply.modified {
        line("Last-Modified", bu_http::date::format(date).as_bytes());
    }
    if let Some(etag) = &reply.etag {
        line("ETag", etag.as_bytes());
    }
    if let Some(location) = &x.location {
        line("Location", &location.to);
    }
    if let Some(realm) = &x.realm {
        line(
            "WWW-Authenticate",
            &[b"Basic realm=\"", &realm[..], b"\""].concat(),
        );
    }
    line("Connection", if keeps { b"keep-alive" } else { b"close" });
    if let Some(seconds) = settings.keepalive_timeout.1.filter(|_| keeps) {
        line("Keep-Alive", format!("timeout={seconds}").as_bytes());
    }
    head
}
fn expires(x: &mut Exchange, settings: &Settings, reply: &Reply, fields: &mut Fields) {
    let mut expires = settings.expires.clone();
    if let Expires::Variable(value) = &expires {
        let word = x.expand(value);
        expires = crate::directives::expiry(&word, false).unwrap_or(Expires::Off);
    }
    let now = since_epoch().as_secs() as i64;
    let until = match expires {
        Expires::Off | Expires::Variable(_) => return,
        Expires::Epoch => {
            fields.add("Expires", "Thu, 01 Jan 1970 00:00:01 GMT");
            fields.add("Cache-Control", "no-cache");
            return;
        }
        Expires::Max => {
            fields.add("Expires", "Thu, 31 Dec 2037 23:55:55 GMT");
            fields.add("Cache-Control", "max-age=315360000");
            return;
        }
        Expires::After(time) => now + time,
        Expires::Modified(time) => match reply.modified {
            Some(modified) => modified + time,
            None => return,
        },
        Expires::Daily(time) => {
            // The next time that the clock of the server shows this time of the day.
            let digits = x.clock.local(now, "%H %M %S");
            let mut parts = digits.split(' ').map(|part| part.parse().unwrap_or(0));
            let mut next = || -> i64 { parts.next().unwrap_or(0) };
            let today = next() * 3600 + next() * 60 + next();
            now + (time - today).rem_euclid(86_400)
        }
    };
    fields.add("Expires", bu_http::date::format(until));
    // What is over already is not to be kept.
    let is_past = until < now || matches!(expires, Expires::After(time) if time < 0);
    fields.add(
        "Cache-Control",
        match is_past {
            true => "no-cache".into(),
            false => format!("max-age={}", until - now),
        },
    );
}

/// Whether the copy of the client is of this file, so that a part of it is any use.
fn suits_range(x: &Exchange, reply: &Reply) -> bool {
    let Some(field) = x.request.field("if-range") else {
        return true;
    };
    match field.first() {
        Some(b'"') => reply.etag.is_some() && has_tag(field, reply.etag.as_deref(), false),
        _ => bu_http::date::parse(field).is_some_and(|date| Some(date) == reply.modified),
    }
}
/// Leave only parts of the file in the body, and give the field for one part.
fn cut(reply: &mut Reply, parts: &[(u64, u64)], size: u64, x: &mut Exchange) -> Option<String> {
    let range = |(start, end): (u64, u64)| format!("bytes {start}-{}/{size}", end - 1);
    if let [(start, end)] = *parts {
        reply.length = Some(end - start);
        reply.body.pieces = [Piece::File(start, end)].into();
        return Some(range((start, end)));
    }
    let boundary = format!("{:020}", BOUNDARY.fetch_add(1, Ordering::Relaxed) + 1);
    let kind = reply.kind.take().unwrap_or_default();
    let mut length = 0;
    reply.body.pieces.clear();
    for &(start, end) in parts {
        let mut text = format!("\r\n--{boundary}\r\n").into_bytes();
        if !kind.is_empty() {
            let mut kind = kind.clone();
            let settings = x.settings();
            if let Some(charset) = settings
                .charset
                .as_ref()
                .filter(|_| settings.charset_types.has(&kind))
            {
                kind.extend([b"; charset=", &x.expand(charset)[..]].concat());
            }
            text.extend([b"Content-Type: ", &kind[..], b"\r\n"].concat());
        }
        text.extend(format!("Content-Range: {}\r\n\r\n", range((start, end))).as_bytes());
        length += text.len() as u64 + end - start;
        reply.body.pieces.push_back(Piece::Bytes(text));
        reply.body.pieces.push_back(Piece::File(start, end));
    }
    let end = format!("\r\n--{boundary}--\r\n").into_bytes();
    length += end.len() as u64;
    reply.body.pieces.push_back(Piece::Bytes(end));
    reply.length = Some(length);
    reply.kind = Some(format!("multipart/byteranges; boundary={boundary}").into());
    None
}
impl Exchange {
    /// The page for a range that the file does not have.
    fn fail_range(&mut self, size: u64) -> Option<Reply> {
        self.unsatisfied = Some(size);
        // A request that got as far as this does not wait again.
        let reply = self.finish(Outcome::Status(416)).ok()?;
        (!reply.is_silent).then_some(reply)
    }
}

/// Read up to COUNT bytes of a file behind what is in `out`. Fewer mean that it got shorter.
fn read(file: &File, at: u64, count: usize, out: &mut Vec<u8>) -> io::Result<()> {
    let start = out.len();
    out.resize(start + count, 0);
    file.read_exact_at(&mut out[start..], at)
}

impl Output {
    /// Whether nothing follows the head.
    pub fn is_empty(&self) -> bool {
        let is_empty = |piece: &Piece| match piece {
            Piece::Bytes(bytes) => bytes.is_empty(),
            Piece::File(start, end) => start == end,
        };
        self.packer.is_none() && self.body.pieces.iter().all(is_empty)
    }
    /// The fields behind the body, for a client that gets them in a frame of their own.
    pub fn trailer(&self, x: &mut Exchange) -> Vec<u8> {
        x.trailer = trailer(x);
        x.trailer.clone()
    }
    /// Append at most so many bytes of a body without any frames of its own. True means that
    /// it is over with them.
    pub fn fill(&mut self, x: &mut Exchange, out: &mut Vec<u8>, most: usize) -> io::Result<bool> {
        if self.is_empty() {
            return Ok(true);
        }
        if self.packer.is_none() {
            self.block = most;
            self.gather(out)?;
            return Ok(self.body.pieces.is_empty());
        }
        if self.at == self.ready.len() {
            self.advance(x)?;
        }
        let end = self.ready.len().min(self.at + most);
        out.extend(&self.ready[self.at..end]);
        self.at = end;
        Ok(self.has_ended && self.at == self.ready.len())
    }
    /// Go on with the answer, once all that was ready is out.
    pub fn advance(&mut self, x: &mut Exchange) -> io::Result<Turn> {
        if self.has_ended {
            return Ok(Turn::End);
        }
        self.ready.clear();
        self.at = 0;
        if self.packer.is_none() && !self.is_chunked {
            return self.plain();
        }
        loop {
            let mut block = Vec::new();
            self.gather(&mut block)?;
            let is_last = self.body.pieces.is_empty();
            if let Some(packer) = &mut self.packer {
                let size = block.len() as u64;
                block = packer.pack(&block, is_last)?;
                if let Some((whole, packed)) = &mut x.packed {
                    *whole += size;
                    *packed += block.len() as u64;
                }
            }
            if !self.is_chunked {
                self.ready = block;
            } else if !block.is_empty() {
                self.ready
                    .extend(format!("{:x}\r\n", block.len()).as_bytes());
                self.ready.extend(block);
                self.ready.extend(b"\r\n");
            }
            if is_last {
                self.has_ended = true;
                if self.is_chunked {
                    self.ready.extend(b"0\r\n");
                    if self.has_trailer {
                        x.trailer = trailer(x);
                        self.ready.extend(&x.trailer);
                    }
                    self.ready.extend(b"\r\n");
                }
            }
            if self.ready.is_empty() && !is_last {
                continue;
            }
            return Ok(match self.ready.is_empty() {
                true => Turn::End,
                false => Turn::Bytes,
            });
        }
    }
    /// Put a small body behind the head, so that one packet can hold both. They go into a
    /// buffer that an earlier answer had: it costs more to get one than to fill it.
    pub fn join_small(&mut self, spare: &mut Vec<u8>) -> io::Result<()> {
        if self.packer.is_some() || self.is_chunked || self.has_ended {
            return Ok(());
        }
        let size = |piece: &Piece| match piece {
            Piece::Bytes(bytes) => bytes.len() as u64,
            Piece::File(start, end) => end - start,
        };
        // Above that, sendfile(2) costs less than to copy a file twice.
        let small = if self.uses_sendfile {
            8 << 10
        } else {
            32 << 10
        };
        if self.body.pieces.iter().map(size).sum::<u64>() > small {
            return Ok(());
        }
        self.block = small as usize;
        let mut ready = std::mem::take(spare);
        ready.clear();
        ready.append(&mut self.ready);
        let result = self.gather(&mut ready);
        self.ready = ready;
        self.has_ended = true;
        self.body.file = None;
        result
    }
    fn plain(&mut self) -> io::Result<Turn> {
        if self.uses_sendfile {
            if let Some(Piece::File(start, end)) = self.body.pieces.front() {
                return Ok(Turn::File(*start, *end));
            }
        }
        let mut ready = std::mem::take(&mut self.ready);
        self.gather(&mut ready)?;
        self.ready = ready;
        if self.ready.is_empty() {
            self.has_ended = true;
            return Ok(Turn::End);
        }
        Ok(Turn::Bytes)
    }
    /// The part of the file ahead went out up to here.
    pub fn moved(&mut self, to: u64) {
        if let Some(Piece::File(start, end)) = self.body.pieces.front_mut() {
            *start = to;
            if start == end {
                self.body.pieces.pop_front();
            }
        }
    }
    /// Take about a block from the front of the body.
    fn gather(&mut self, out: &mut Vec<u8>) -> io::Result<()> {
        let mut room = self.block;
        while room > 0 {
            match self.body.pieces.front_mut() {
                None => break,
                Some(Piece::Bytes(bytes)) => {
                    let count = bytes.len().min(room);
                    if count == bytes.len() {
                        out.append(bytes);
                        self.body.pieces.pop_front();
                    } else {
                        out.extend(bytes.drain(..count));
                    }
                    room -= count;
                }
                Some(Piece::File(start, end)) => {
                    let count = usize::try_from(*end - *start)
                        .unwrap_or(usize::MAX)
                        .min(room);
                    if let Some(file) = self.body.file.as_ref().filter(|_| count > 0) {
                        read(file, *start, count, out)?;
                    }
                    *start += count as u64;
                    if start == end {
                        self.body.pieces.pop_front();
                    }
                    room -= count;
                }
            }
        }
        Ok(())
    }
}
fn trailer(x: &mut Exchange) -> Vec<u8> {
    let settings = x.settings();
    let mut out = Vec::new();
    for added in settings.add_trailer.iter() {
        if added.always || is_usual(x.status) {
            let value = x.expand(&added.value);
            if !value.is_empty() {
                let value: Vec<u8> = value
                    .iter()
                    .map(|byte| {
                        if b"\r\n\0".contains(byte) {
                            b' '
                        } else {
                            *byte
                        }
                    })
                    .collect();
                out.extend([added.name.as_bytes(), b": ", &value, b"\r\n"].concat());
            }
        }
    }
    out
}

#[test]
fn ranges_of_a_file() {
    let of = |field: &str| ranges(field.as_bytes(), 37, 5);
    let parts = |list: &[(u64, u64)]| Ranges::Parts(list.to_vec());
    assert_eq!(of("bytes=0-4"), parts(&[(0, 5)]));
    assert_eq!(of("Bytes= 0 - 1, -3"), parts(&[(0, 2), (34, 37)]));
    assert_eq!(of("bytes=30-99999, 40-"), parts(&[(30, 37)]));
    assert_eq!(of("bytes=0-,0-"), Ranges::None);
    assert_eq!(of("lines=0-4"), Ranges::None);
    assert_eq!(of("bytes=0-0,1-1,2-2,3-3,4-4,5-5"), Ranges::None);
    for field in [
        "bytes=",
        "bytes=37-",
        "bytes=-0",
        "bytes=5-2",
        "bytes=a-b",
        "bytes=0-4,",
        "bytes=0-99999999999999999999",
        "bytes=9223372036854775807-9223372036854775807",
    ] {
        assert_eq!(of(field), Ranges::Unsatisfied, "{field}");
    }
}
