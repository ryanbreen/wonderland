//! The head of an answer, and the filters that its body goes through: ranges, gzip, and
//! chunks.
use crate::{
    access::challenge,
    charset::Recoder,
    conf::*,
    content::has_tag,
    log::{shown, since_epoch},
    opened::set_direct,
    pages,
    reads::{Reader, State},
    relay::Pulled,
    serve::{Body, Exchange, Outcome, Pending, Piece, Reply},
    ssi::{Page, Stub},
    sub::Filter,
    value::Value,
};
use bu_flate::{GzipPacker, GzipUnpacker};
use std::{
    cell::RefCell,
    collections::VecDeque,
    fs::File,
    io,
    os::unix::fs::FileExt,
    rc::Rc,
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
    let theirs = reply.theirs.iter().flat_map(|theirs| &theirs.fields);
    let theirs = theirs.map(|(name, value)| (&name[..], &value[..]));
    let own = fields.list.iter();
    let own = own.map(|(name, value)| (name.as_bytes(), &value[..]));
    let all: Vec<_> = theirs.chain(own).collect();
    let control = |word: &[u8]| {
        all.iter().any(|(name, value)| {
            name.eq_ignore_ascii_case(b"cache-control")
                && value
                    .to_ascii_lowercase()
                    .windows(word.len())
                    .any(|part| part == word)
        })
    };
    let is_expired = all.iter().any(|(name, value)| {
        let date = bu_http::date::parse(value);
        name.eq_ignore_ascii_case(b"expires")
            && date.is_some_and(|date| date <= since_epoch().as_secs() as i64)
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
        .filter(|(unit, rest)| unit.eq_ignore_ascii_case(b"bytes=") && !rest.is_empty())
    else {
        return Ranges::None;
    };
    // An empty file has nothing to give, but one that begins at its beginning is right.
    let mut is_all = false;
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
        is_all |= size == 0 && start == 0;
        if start < end {
            parts.push((start, end));
        }
    }
    let total: u64 = parts.iter().map(|(start, end)| end - start).sum();
    match parts.is_empty() {
        true if is_all => Ranges::None,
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
    /// Whether add_trailer has something for this answer, and whether anything behind the body
    /// can reach the client.
    adds_trailer: bool,
    takes_trailer: bool,
    unpacker: Option<Box<Unpacking>>,
    filter: Option<Filter>,
    recoder: Option<Box<Recoder>>,
    page: Option<Page>,
    /// Where the body is among those of add_before_body and add_after_body.
    addition: Option<Side>,
    packer: Option<Box<GzipPacker>>,
    block: usize,
    /// The buffer that the last block had. A new one for each costs more than to fill it.
    room: Vec<u8>,
    has_ended: bool,
    /// Whether the head waits for the first bytes of a page, so that one packet can hold both.
    pub is_head_held: bool,
    /// Whether the packer still has something of what went in.
    is_unflushed: bool,
    pub keeps: bool,
    pub uses_sendfile: bool,
}
/// The body of an answer that is unpacked for the client.
struct Unpacking {
    unpacker: GzipUnpacker,
    /// A block of it, and how much of that the unpacker has.
    packed: Vec<u8>,
    at: usize,
    /// Whether the unpacker has more of that than came out.
    has_more: bool,
    /// How much comes out before it is sent.
    enough: usize,
}
impl Unpacking {
    /// What stays in the processor's cache.
    const STEP: usize = 1 << 14;
    /// Unpack about as much as is enough. A few bytes can become very many.
    fn go(&mut self) -> io::Result<Vec<u8>> {
        let mut out = Vec::with_capacity(self.enough + (self.enough >> 1));
        while !self.is_done() && out.len() < self.enough {
            let step = if self.has_more { 0 } else { Self::STEP };
            let end = self.packed.len().min(self.at + step);
            self.has_more = self
                .unpacker
                .unpack(&self.packed[self.at..end], &mut out, self.enough)
                .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
            self.at = end;
        }
        Ok(out)
    }
    fn is_done(&self) -> bool {
        self.at == self.packed.len() && !self.has_more
    }
}
/// What to do next for an answer.
pub enum Turn {
    /// Send the bytes that are ready.
    Bytes,
    /// Send this part of the file.
    File(u64, u64),
    /// Nothing more is here before the other server sends it.
    Wait,
    /// The other server ended in the middle of it, which a log has already.
    Broken,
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
    !x.request.is_framed()
        && x.request.keeps
        && !x.closes
        && !is_ending
        && !is_barred
        && !settings.keepalive_timeout.0.is_zero()
        && x.link.requests.get() < settings.keepalive_requests
        && x.link.started.elapsed() < settings.keepalive_time
}

/// Turn an answer into the bytes that go out. Nothing means that the connection, or the stream,
/// ends without any. The page for a range that is not there can have to wait, as an answer can.
pub fn finish(
    x: &mut Exchange,
    mut reply: Reply,
    is_ending: bool,
) -> Result<Option<Output>, Pending> {
    if !reply.body.is_open && !x.has_tunnel() {
        x.end_upstream();
    }
    if reply.is_silent {
        x.status = x.final_status(reply.status);
        return Ok(None);
    }
    if x.is_inner {
        // No client gets it, so that no part of it is enough.
        reply.has_ranges = false;
    }
    let has_client = !x.is_inner || x.is_part;
    let settings = x.settings();
    let mut status = x.final_status(reply.status);
    if status != 200 && reply.status == 200 && reply.theirs.is_none() {
        // The page of an error is no copy of a file for a cache.
        (reply.modified, reply.has_ranges) = (None, false);
    }
    x.status = status;
    if status == 200 && reply.theirs.is_none() {
        reply.kind = x.kind.take().or(reply.kind);
    }
    let is_gzip = reply.is_packed
        && match &reply.theirs {
            Some(theirs) => {
                let coding = theirs.only("content-encoding");
                coding.is_some_and(|coding| coding.eq_ignore_ascii_case(b"gzip"))
            }
            None => true,
        };
    // A part of a packed body cannot be unpacked without the parts ahead of it. A 304 speaks of the
    // body that the client has, and has the same fields as that.
    // A text of add_before_body or add_after_body goes into a body that is not packed.
    let may_unpack = (settings.gunzip || x.is_part)
        && is_gzip
        && has_client
        && (reply.length != Some(0) || status == 304)
        && !matches!(reply.status, 206)
        && !matches!(status, 101 | 204);
    let unpacks = may_unpack
        && (x.is_part
            || !(takes_gzip(x, &settings)
                && suits_proxy(x, &settings, &Fields::default(), &reply)));
    // A 304 has no body, but it says the same of the page as an answer that has it.
    let page = match (status, reply.length) {
        (101, _) | (_, Some(0)) => None,
        _ if !has_client => None,
        // What is packed goes on as it is.
        _ if reply.is_packed && !unpacks => None,
        _ if reply.status == 206 && reply.theirs.is_some() => None,
        _ => {
            let kind = reply.kind.as_deref().unwrap_or_default();
            let is_page = settings.ssi && settings.ssi_types.has(kind);
            is_page.then(|| Page::new(Rc::clone(&settings)))
        }
    };
    let filter = match (status, reply.length) {
        (101, _) | (_, Some(0)) => None,
        _ if !has_client => None,
        // The other server says which bytes of its page these are, and other bytes would be wrong.
        // That stays so where error_page gives them another code.
        _ if reply.status == 206 && reply.theirs.is_some() => None,
        _ => Filter::new(x, &settings, reply.kind.as_deref().unwrap_or_default()),
    };
    let mut fields = Fields::default();
    let mut packs = false;
    let mut vary = settings.gzip_vary && (x.varies || may_unpack);

    // expires and add_header speak of the answer as it is before its body changes, and can ask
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
        if let Some(theirs) = &mut reply.theirs {
            more.list
                .retain(|(name, value)| !theirs.replace(name, value));
        }
        for (name, value) in &more.list {
            x.head
                .extend([name.as_bytes(), b": ", value, b"\r\n"].concat());
        }
    }
    // The fields of another server stay in their places.
    let is_own = reply.theirs.is_none();
    let mut etag = reply
        .etag
        .clone()
        .map(String::into_bytes)
        .filter(|_| is_own);
    let mut modified = reply.modified.map(bu_http::date::format).filter(|_| is_own);
    for added in settings.add_header.iter() {
        if !added.always && !is_usual(status) {
            continue;
        }
        let value = x.expand(&added.value);
        if added.name.eq_ignore_ascii_case("last-modified") {
            modified = None;
            reply
                .theirs
                .iter_mut()
                .for_each(|theirs| theirs.remove("last-modified"));
        } else if added.name.eq_ignore_ascii_case("etag") {
            etag = Some(value).filter(|value| !value.is_empty());
            reply
                .theirs
                .iter_mut()
                .for_each(|theirs| theirs.remove("etag"));
            continue;
        }
        if !value.is_empty() {
            x.head
                .extend([added.name.as_bytes(), b": ", &value, b"\r\n"].concat());
            more.add(&added.name, value);
        }
    }
    for (name, value) in x.id_fields() {
        if !value.is_empty() {
            x.head
                .extend([name.as_bytes(), b": ", &value, b"\r\n"].concat());
            more.add(name, value);
        }
    }
    if unpacks {
        x.become_another(&mut reply, &mut etag);
        if let Some(theirs) = &mut reply.theirs {
            theirs.remove("content-encoding");
        }
        reply.is_packed = false;
    }
    if filter.is_some() || page.is_some() {
        x.become_another(&mut reply, &mut etag);
        if filter.is_some() && !settings.sub_filter_last_modified
            || page.is_some() && !settings.ssi_last_modified
        {
            (etag, modified, reply.etag, reply.modified) = (None, None, None, None);
            if let Some(theirs) = &mut reply.theirs {
                theirs.remove("last-modified");
                theirs.remove("etag");
            }
            more.list
                .retain(|(name, _)| !name.eq_ignore_ascii_case("last-modified"));
        }
    }
    let mut addition = None;
    let (before, after) = (&settings.add_before_body, &settings.add_after_body);
    if status == 200
        && !x.is_inner
        && !reply.is_packed
        && !(before.is_empty() && after.is_empty())
        && settings
            .addition_types
            .has(reply.kind.as_deref().unwrap_or_default())
    {
        x.become_another(&mut reply, &mut etag);
        addition = Some(match before.is_empty() {
            true => Side::Own,
            false => Side::Before,
        });
    }
    let mut recoder = None;
    if let Some(kind) = reply.kind.take() {
        // Text without anything but ASCII is the same in all of them.
        let is_same = |piece: &Piece| matches!(piece, Piece::Bytes(bytes) if bytes.is_ascii());
        let is_same = !has_client || !reply.body.is_open && reply.body.pieces.iter().all(is_same);
        // The other server says which bytes of its page a 206 has.
        let is_fixed = reply.is_packed || reply.status == 206;
        let (kind, own) = x.recoded(&kind, is_fixed, is_same);
        (reply.kind, recoder) = (Some(kind), own);
        if recoder.as_ref().is_some_and(|own| !own.keeps_size()) {
            // It is the same text, and keeps its tag.
            x.lose_size(&mut reply);
        }
    }
    let is_packable = settings.gzip
        && !x.is_inner
        && !reply.is_packed
        && matches!(status, 200 | 403 | 404)
        && settings
            .gzip_types
            .has(reply.kind.as_deref().unwrap_or_default())
        && reply
            .length
            .is_none_or(|length| length >= settings.gzip_min_length);
    if is_packable {
        vary = settings.gzip_vary;
        packs = takes_gzip(x, &settings) && suits_proxy(x, &settings, &more, &reply);
    }

    let size = reply.length;
    let mut content_range = None;
    if packs {
        x.become_another(&mut reply, &mut etag);
    } else if reply.has_ranges && settings.max_ranges != 0 && status == 200 {
        let field = x.request.field("range").filter(|_| suits_range(x, &reply));
        let field = field.zip(size);
        let size = size.unwrap_or(0);
        match field.map(|(field, size)| ranges(field, size, settings.max_ranges)) {
            Some(Ranges::Unsatisfied) => {
                x.unsatisfied = Some(size);
                let page = x.finish(Outcome::Status(416))?;
                return finish(x, page, is_ending);
            }
            // A body that comes by can lose its ends, and nothing more. Nor is there memory for
            // copies of a picture.
            Some(Ranges::Parts(parts))
                if parts.len() == 1 || !reply.body.is_open && reply.body.place.is_none() =>
            {
                (status, reply.has_ranges) = (206, false);
                content_range = cut(&mut reply, &parts, size);
            }
            _ => (),
        }
    }
    x.status = status;
    if x.unsatisfied.is_some() && status == 416 {
        content_range = x.unsatisfied.take().map(|size| format!("bytes */{size}"));
    }

    let has_no_body = matches!(status, 101 | 204 | 304) || x.is_head();
    // Nor does a part of the body of another answer have any around it.
    let has_frames = x.request.is_framed() || x.is_part;
    let takes_trailer = x.request.version >= 11 && !has_no_body && !x.is_part;
    let adds_trailer = takes_trailer
        && settings
            .add_trailer
            .iter()
            .any(|added| added.always || is_usual(status));
    // Only behind chunks is there a place for them: RFC 9112 section 7.1.2.
    let may_have_trailer = takes_trailer && reply.may_have_trailer && can_chunk;
    if (adds_trailer || may_have_trailer) && !has_frames {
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
    let has = |name| reply.theirs.as_ref().is_some_and(|theirs| theirs.has(name));
    if !has("server") {
        line("Server", pages::server(settings.server_tokens).as_bytes());
    }
    if !has("date") {
        line("Date", x.clock.now().header.as_bytes());
    }
    // Only another server gives an answer without a body a type.
    let has_kind = status != 204 || reply.theirs.is_some();
    if let Some(kind) = reply.kind.as_ref().filter(|_| has_kind) {
        line("Content-Type", kind);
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
    let connection: &[u8] = match keeps {
        _ if status == 101 => b"upgrade",
        true => b"keep-alive",
        false => b"close",
    };
    line("Connection", connection);
    if let Some(seconds) = settings.keepalive_timeout.1.filter(|_| keeps) {
        line("Keep-Alive", format!("timeout={seconds}").as_bytes());
    }
    if vary {
        line("Vary", b"Accept-Encoding");
    }
    if let Some(etag) = etag {
        line("ETag", &etag);
    }
    let theirs = reply.theirs.take();
    for (name, value) in theirs.iter().flat_map(|theirs| &theirs.fields) {
        fields.add(&String::from_utf8_lossy(name), value.clone());
    }
    if reply.is_packed && is_own {
        fields.add("Content-Encoding", "gzip");
    }
    let asks = x.realm.take().filter(|_| status == 401);
    let asks = asks.map(|realm| challenge(&realm));
    for (name, value) in asks.into_iter().chain(std::mem::take(&mut x.carried)) {
        fields.add(&String::from_utf8_lossy(&name), value);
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
    let first = match theirs.filter(|_| status == reply.status) {
        Some(theirs) => theirs.reason,
        None => pages::reason(status).into(),
    };
    x.head = match has_head {
        true => [
            format!("HTTP/1.1 {status:03} ").as_bytes(),
            &first,
            b"\r\n",
            &head,
        ]
        .concat(),
        false => Vec::new(),
    };
    x.around = x.head.len() as u64;

    if has_no_body {
        reply.body = Body::default();
        if !x.has_tunnel() {
            x.end_upstream();
        }
    }
    let addition = addition.filter(|_| !has_no_body);
    if let Some(Side::Before) = addition {
        x.begin_part(&settings.add_before_body);
    }
    match &mut reply.body.slices {
        Some(slices) => slices.settle(x),
        None => reply.body.is_open &= !x.is_drained(),
    }
    let (count, buffer) = settings.gzip_buffers;
    let (parts, part) = settings.gunzip_buffers;
    let recoder = recoder.filter(|_| !has_no_body);
    let is_made = filter.is_some()
        || recoder.is_some()
        || page.is_some()
        || unpacks
        || addition.is_some()
        || reply.body.slices.is_some();
    let is_direct = reply.body.align > 0;
    reply.body.reader = match &settings.aio {
        Some(pool) if reply.body.file.is_some() => match x.reader(pool) {
            Some(reader) => Some(reader),
            None => return Ok(None),
        },
        _ => None,
    };
    let has_file = reply.body.file.is_some();
    let packer =
        (packs && !has_no_body).then(|| Box::new(GzipPacker::new(settings.gzip_comp_level)));
    if packs {
        x.packed = Some((0, 0));
    }
    Ok(Some(Output {
        // A client with frames gets the head in one of them.
        ready: match has_frames {
            true => Vec::new(),
            false => x.head.clone(),
        },
        at: 0,
        body: reply.body,
        is_chunked,
        adds_trailer,
        takes_trailer,
        room: Vec::new(),
        block: match packer {
            None if page.is_some() => 1 << 15,
            None if has_file => {
                let (count, size) = settings.output_buffers;
                count.saturating_mul(size).clamp(512, 1 << 24)
            }
            Some(_) => count.saturating_mul(buffer).clamp(4096, 1 << 20),
            None => 1 << 16,
        },
        unpacker: (unpacks && !has_no_body).then(|| {
            Box::new(Unpacking {
                unpacker: GzipUnpacker::new(),
                packed: Vec::new(),
                at: 0,
                has_more: false,
                enough: parts.saturating_mul(part).clamp(4096, 1 << 20),
            })
        }),
        filter: filter.filter(|_| !has_no_body),
        recoder: recoder.map(Box::new),
        page: page.filter(|_| !has_no_body),
        addition,
        packer,
        has_ended: false,
        is_head_held: false,
        is_unflushed: false,
        keeps,
        uses_sendfile: settings.sendfile
            && !is_made
            && !is_direct
            && !is_chunked
            && !has_frames
            && !x.link.has_tls(),
    }))
}

impl Exchange {
    /// The threads of a pool. Without it there is no answer.
    pub fn reader(&mut self, pool: &Value) -> Option<Reader> {
        let name = self.expand(pool);
        let pools = &self.config.main.pools;
        let Some(pool) = pools.iter().find(|own| own.name == name) else {
            let text = format!("thread pool \"{}\" not found", shown(&name));
            self.log(Level::Error, &(text + " while sending response to client"));
            return None;
        };
        Some(Reader {
            crews: Rc::clone(&self.link.crews),
            pool: Rc::clone(pool),
            token: self.link.token.get(),
        })
    }
    /// Why a body ended before its end.
    pub fn log_broken(&self, error: &io::Error) {
        match error.kind() {
            io::ErrorKind::InvalidData => {
                let text = format!("the packed body cannot be unpacked ({error})");
                self.log(Level::Error, &text);
            }
            _ => {
                let text = format!("a file got shorter while it was read ({error})");
                self.log(Level::Alert, &text);
            }
        }
    }
    /// The answer gets another body, whose size nobody knows, and whose parts no client can
    /// ask for. Its tag is weak: RFC 9110 section 8.8.1.
    pub fn become_another(&mut self, reply: &mut Reply, etag: &mut Option<Vec<u8>>) {
        let weaken = |etag: &mut Vec<u8>| {
            if etag.starts_with(b"\"") {
                etag.splice(..0, *b"W/");
            }
        };
        self.lose_size(reply);
        etag.iter_mut().for_each(weaken);
        if let Some(theirs) = &mut reply.theirs {
            let tags = theirs.fields.iter_mut();
            tags.filter(|(name, _)| name.eq_ignore_ascii_case(b"etag"))
                .for_each(|(_, etag)| weaken(etag));
        }
    }
    /// The answer has a size that nobody knows, and no parts that a client can ask for.
    fn lose_size(&mut self, reply: &mut Reply) {
        (reply.length, reply.has_ranges) = (None, false);
        // X-Accel-Redirect can have brought the ranges of another body.
        self.carried
            .retain(|(name, _)| !name.eq_ignore_ascii_case(b"accept-ranges"));
        if let Some(theirs) = &mut reply.theirs {
            theirs.remove("accept-ranges");
        }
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
    if let Some(date) = reply.modified.filter(|_| reply.theirs.is_none()) {
        line("Last-Modified", bu_http::date::format(date).as_bytes());
    }
    if let Some(etag) = reply.etag.as_ref().filter(|_| reply.theirs.is_none()) {
        line("ETag", etag.as_bytes());
    }
    if let Some(location) = &x.location {
        line("Location", &location.to);
    }
    if let Some(realm) = &x.realm {
        line("WWW-Authenticate", &challenge(realm).1);
    }
    for (name, value) in &x.carried {
        line(&String::from_utf8_lossy(name), value);
    }
    line("Connection", if keeps { b"keep-alive" } else { b"close" });
    if let Some(seconds) = settings.keepalive_timeout.1.filter(|_| keeps) {
        line("Keep-Alive", format!("timeout={seconds}").as_bytes());
    }
    for (name, value) in reply.theirs.iter().flat_map(|theirs| &theirs.fields) {
        line(&String::from_utf8_lossy(name), value);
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
/// The pieces of a body from one place to another.
fn part(pieces: &VecDeque<Piece>, start: u64, end: u64) -> impl Iterator<Item = Piece> + '_ {
    let mut at = 0;
    pieces.iter().filter_map(move |piece| {
        let size = piece.size();
        let (from, to) = (start.saturating_sub(at), end.saturating_sub(at).min(size));
        at += size;
        (from < to).then(|| match piece {
            Piece::Bytes(bytes) => Piece::Bytes(bytes[from as usize..to as usize].into()),
            Piece::File(base, _) => Piece::File(base + from, base + to),
        })
    })
}
/// Leave only parts of the file in the body, and give the field for one part.
fn cut(reply: &mut Reply, parts: &[(u64, u64)], size: u64) -> Option<String> {
    let range = |(start, end): (u64, u64)| format!("bytes {start}-{}/{size}", end - 1);
    if let [(start, end)] = *parts {
        reply.length = Some(end - start);
        if let Some(slices) = &mut reply.body.slices {
            slices.cut(start, end);
            return Some(range((start, end)));
        }
        if reply.body.is_open {
            reply.body.window = Some((start, end - start));
            return Some(range((start, end)));
        }
        if let [Piece::Bytes(bytes)] = reply.body.pieces.make_contiguous() {
            bytes.truncate(end as usize);
            bytes.drain(..bytes.len().min(start as usize));
            return Some(range((start, end)));
        }
        reply.body.pieces = part(&reply.body.pieces, start, end).collect();
        return Some(range((start, end)));
    }
    let boundary = format!("{:020}", BOUNDARY.fetch_add(1, Ordering::Relaxed) + 1);
    let kind = reply.kind.take().unwrap_or_default();
    let mut length = 0;
    let whole = std::mem::take(&mut reply.body.pieces);
    for &(start, end) in parts {
        let mut text = format!("\r\n--{boundary}\r\n").into_bytes();
        if !kind.is_empty() {
            text.extend([b"Content-Type: ", &kind[..], b"\r\n"].concat());
        }
        text.extend(format!("Content-Range: {}\r\n\r\n", range((start, end))).as_bytes());
        length += text.len() as u64 + end - start;
        reply.body.pieces.push_back(Piece::Bytes(text));
        reply.body.pieces.extend(part(&whole, start, end));
    }
    let end = format!("\r\n--{boundary}--\r\n").into_bytes();
    length += end.len() as u64;
    reply.body.pieces.push_back(Piece::Bytes(end));
    reply.length = Some(length);
    reply.kind = Some(format!("multipart/byteranges; boundary={boundary}").into());
    None
}

/// Read up to COUNT bytes of a file behind what is in `out`. Fewer mean that it got shorter. A file
/// that is read past the memory of the system gives whole blocks of the size ALIGN.
pub fn read(file: &File, at: u64, count: usize, align: usize, out: &mut Vec<u8>) -> io::Result<()> {
    if align > 0 {
        let from = at - at % align as u64;
        let ahead = (at - from) as usize;
        let size = (ahead + count).next_multiple_of(align);
        let mut room = vec![0; size + align];
        let shift = room.as_ptr().align_offset(align).min(align);
        let (room, mut filled) = (&mut room[shift..][..size], 0);
        while filled < ahead + count {
            match file.read_at(&mut room[filled..], from + filled as u64) {
                Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
                Ok(count) => filled += count,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => (),
                // The file system has blocks of another size, or no such way to read.
                Err(error) if error.kind() == io::ErrorKind::InvalidInput => {
                    set_direct(file, false)?;
                    return read(file, at, count, 0, out);
                }
                Err(error) => return Err(error),
            }
        }
        out.extend(&room[ahead..][..count]);
        return Ok(());
    }
    let start = out.len();
    out.resize(start + count, 0);
    file.read_exact_at(&mut out[start..], at)
}

/// Where a body is that others go ahead of and behind.
enum Side {
    Before,
    Own,
    After,
}
/// What comes next of a body.
enum Next {
    /// These bytes, and whether they are the last.
    Bytes(Vec<u8>, bool),
    Wait,
    Broken,
}

/// How much of a file a thread brings into the memory of the system at a time.
const WARM: usize = 1 << 20;

impl Body {
    /// Append what is here of the answer of another server.
    fn draw(&mut self, x: &mut Exchange, out: &mut Vec<u8>, most: usize) -> io::Result<Pulled> {
        if let Some(slices) = &mut self.slices {
            let pulled = slices.read(x, out, most)?;
            self.is_open = !slices.is_over();
            return Ok(pulled);
        }
        loop {
            let pulled = x.pull();
            if !matches!(pulled, Pulled::Some) {
                self.is_open &= !matches!(pulled, Pulled::End);
                return Ok(pulled);
            }
            let start = out.len();
            let Some(upstream) = &mut x.upstream else {
                return Ok(Pulled::End);
            };
            let spool = &mut upstream.spool;
            let fits = out.is_empty() && spool.held() <= most;
            if !(fits && spool.swap(out)) {
                spool.read(out, most)?;
            }
            if let Some((ahead, left)) = &mut self.window {
                let count = usize::try_from(*ahead).unwrap_or(usize::MAX);
                let count = count.min(out.len() - start);
                out.drain(start..start + count);
                *ahead -= count as u64;
                let size = usize::try_from(*left).unwrap_or(usize::MAX);
                out.truncate(start + size.min(out.len() - start));
                *left -= (out.len() - start) as u64;
                if *left == 0 {
                    x.end_upstream();
                } else if out.len() == start {
                    continue;
                }
            }
            self.is_open = !x.is_drained();
            return Ok(Pulled::Some);
        }
    }
    /// Take so many bytes from the front, or all that there are.
    fn gather(&mut self, out: &mut Vec<u8>, mut room: usize) -> io::Result<()> {
        while room > 0 {
            match self.pieces.front_mut() {
                None => break,
                Some(Piece::Bytes(bytes)) => {
                    let count = bytes.len().min(room);
                    if count == bytes.len() {
                        out.append(bytes);
                        self.pieces.pop_front();
                    } else {
                        out.extend(bytes.drain(..count));
                    }
                    room -= count;
                }
                Some(Piece::File(start, end)) => {
                    let mut count = usize::try_from(*end - *start)
                        .unwrap_or(usize::MAX)
                        .min(room);
                    let state = self.ahead.as_mut().map(|own| own.state(*start, false));
                    if let (Some(State::Here(here)), Some(ahead)) =
                        (state.transpose()?, &mut self.ahead)
                    {
                        count = count.min(here);
                        ahead.take(*start, count, out);
                    } else if self.reader.is_some() && !out.is_empty() {
                        // A thread has its turn first.
                        break;
                    } else if let Some(file) = self.file.as_ref().filter(|_| count > 0) {
                        read(file, *start, count, self.align, out)?;
                    }
                    *start += count as u64;
                    if start == end {
                        self.pieces.pop_front();
                    }
                    room -= count;
                }
            }
        }
        Ok(())
    }
    /// Have a thread read what comes next, if that is in a file. True means that it is not here
    /// yet.
    fn waits(&mut self, most: usize, is_warming: bool) -> io::Result<bool> {
        let (Some(reader), Some(file)) = (&self.reader, &self.file) else {
            return Ok(false);
        };
        let Some(&Piece::File(start, end)) = self.pieces.front() else {
            return Ok(false);
        };
        let ahead = self.ahead.as_mut().map(|own| own.state(start, is_warming));
        match ahead.transpose()? {
            Some(State::Here(_)) => return Ok(false),
            Some(State::Waits) => return Ok(true),
            Some(State::Nowhere) | None => (),
        }
        let size = usize::try_from(end - start).unwrap_or(usize::MAX).min(most);
        self.ahead = match size {
            0 => None,
            size => reader.begin(file, (start, size), self.align, is_warming),
        };
        Ok(self.ahead.is_some())
    }
    /// Append what is here of it, wherever it comes from.
    pub fn read(&mut self, x: &mut Exchange, out: &mut Vec<u8>, most: usize) -> io::Result<Pulled> {
        if self.is_open {
            return self.draw(x, out, most);
        }
        let start = out.len();
        self.gather(out, most)?;
        Ok(match out.len() == start {
            true => Pulled::End,
            false => Pulled::Some,
        })
    }
}

thread_local! {
    /// Buffers that answers had for the parts of their bodies. It costs more to get a new one from
    /// the system than to fill it.
    static ROOMS: RefCell<Vec<Vec<u8>>> = const { RefCell::new(Vec::new()) };
}
/// Leave a buffer to the answers behind this one, unless there are many, or its size is one that
/// the allocator has at hand, or a rare one.
pub fn leave_room(mut room: Vec<u8>) {
    ROOMS.with_borrow_mut(|rooms| {
        if (1 << 10..=1 << 16).contains(&room.capacity()) && rooms.len() < 8 {
            room.clear();
            rooms.push(room);
        }
    });
}
impl Drop for Output {
    fn drop(&mut self) {
        leave_room(std::mem::take(&mut self.room));
    }
}
impl Output {
    fn take_room(&mut self) -> Vec<u8> {
        let room = std::mem::take(&mut self.room);
        match room.capacity() {
            0 => ROOMS.with_borrow_mut(Vec::pop).unwrap_or_default(),
            _ => room,
        }
    }
    /// The text of a block in a page, in place of an answer within that.
    pub fn of_stub(stub: Stub) -> Self {
        Self {
            ready: Vec::new(),
            at: 0,
            body: Body::text(stub.text.to_vec()),
            is_chunked: false,
            adds_trailer: false,
            takes_trailer: false,
            unpacker: None,
            filter: None,
            recoder: None,
            page: Some(Page::new(stub.settings)),
            addition: None,
            packer: None,
            block: 1 << 15,
            room: Vec::new(),
            has_ended: false,
            is_head_held: false,
            is_unflushed: false,
            keeps: true,
            uses_sendfile: false,
        }
    }
    /// Have the requests of a page begin before the client gets to them.
    pub fn read_ahead(&mut self, x: &mut Exchange) {
        if self.addition.is_none() && !self.has_ended {
            if let Some(mut page) = self.page.take() {
                // What goes wrong shows once the client gets there.
                let _ = self.feed(x, &mut page);
                self.page = Some(page);
            }
        }
    }
    /// Whether the body is another one than that which is there.
    fn is_made(&self) -> bool {
        self.packer.is_some()
            || self.page.is_some()
            || self.filter.is_some()
            || self.recoder.is_some()
            || self.unpacker.is_some()
            || self.addition.is_some()
            || self.body.slices.is_some()
    }
    /// Append at most so many bytes of what is here, for the body of another answer.
    pub fn give(&mut self, x: &mut Exchange, out: &mut Vec<u8>, most: usize) -> io::Result<Pulled> {
        match self.look(x)? {
            Turn::Wait => return Ok(Pulled::Dry),
            Turn::Broken => return Ok(Pulled::Broken),
            _ => (),
        }
        let start = out.len();
        let is_over = self.fill(x, out, most)?;
        Ok(match out.len() == start {
            true if is_over => Pulled::End,
            true => Pulled::Dry,
            false => Pulled::Some,
        })
    }
    /// Whether nothing follows the head.
    pub fn is_empty(&self) -> bool {
        let is_empty = |piece: &Piece| piece.size() == 0;
        !self.is_made() && !self.body.is_open && self.body.pieces.iter().all(is_empty)
    }
    /// Look whether there is something for `fill`, where another server has it.
    pub fn look(&mut self, x: &mut Exchange) -> io::Result<Turn> {
        if self.at < self.ready.len()
            || !self.body.is_open
                && self.addition.is_none()
                && self.page.is_none()
                && self.body.reader.is_none()
        {
            return Ok(Turn::Bytes);
        }
        if self.is_made() {
            return self.advance(x);
        }
        if !self.body.is_open {
            return Ok(match self.body.waits(self.block, false)? {
                true => Turn::Wait,
                false => Turn::Bytes,
            });
        }
        Ok(match x.pull() {
            Pulled::Dry => Turn::Wait,
            Pulled::Broken => Turn::Broken,
            Pulled::Some | Pulled::End => Turn::Bytes,
        })
    }
    /// Whether only the end of it did not go out.
    pub fn is_drained(&self, x: &Exchange) -> bool {
        !self.is_made() && self.body.is_open && x.is_drained()
    }
    /// Whether fields come behind the body. Those of another server are known once the body is
    /// over.
    pub fn has_trailer(&self, x: &Exchange) -> bool {
        self.adds_trailer || self.takes_trailer && !x.upstream_trailer.is_empty()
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
        if !self.is_made() {
            if self.body.is_open {
                self.body.draw(x, out, most)?;
                return Ok(!self.body.is_open);
            }
            self.body.gather(out, most)?;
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
        if self.is_head_held {
            let turn = self.more(x);
            self.is_head_held = matches!(turn, Ok(Turn::Wait));
            return turn;
        }
        self.ready.clear();
        self.at = 0;
        self.more(x)
    }
    /// Put the next part of the answer behind what is ready.
    fn more(&mut self, x: &mut Exchange) -> io::Result<Turn> {
        if !self.is_made() && !self.is_chunked {
            return self.plain(x);
        }
        loop {
            let (mut block, is_last) = match self.next(x)? {
                Next::Bytes(block, is_last) => (block, is_last),
                Next::Broken => return Ok(Turn::Broken),
                Next::Wait => {
                    // Without buffers the client gets at once what the server sent.
                    let packer = self.packer.as_mut();
                    let Some(packer) = packer.filter(|_| self.is_unflushed && !x.is_buffered())
                    else {
                        return Ok(Turn::Wait);
                    };
                    let block = packer.flush();
                    self.is_unflushed = false;
                    if let Some((_, packed)) = &mut x.packed {
                        *packed += block.len() as u64;
                    }
                    self.put(&block);
                    return Ok(Turn::Bytes);
                }
            };
            if let Some(packer) = &mut self.packer {
                let size = block.len() as u64;
                self.is_unflushed = true;
                block = packer.pack(&block, is_last)?;
                if let Some((whole, packed)) = &mut x.packed {
                    *whole += size;
                    *packed += block.len() as u64;
                }
            }
            self.put(&block);
            self.room = block;
            if is_last {
                self.has_ended = true;
                if self.is_chunked {
                    self.ready.extend(b"0\r\n");
                    if self.has_trailer(x) {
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
    /// The next bytes of the body, and of those that go around it.
    fn next(&mut self, x: &mut Exchange) -> io::Result<Next> {
        loop {
            if let None | Some(Side::Own) = self.addition {
                let next = self.next_own(x)?;
                let (Next::Bytes(block, true), Some(_)) = (&next, &self.addition) else {
                    return Ok(next);
                };
                let path = Rc::clone(&x.settings().add_after_body);
                if path.is_empty() {
                    return Ok(next);
                }
                x.begin_part(&path);
                self.addition = Some(Side::After);
                if !block.is_empty() {
                    let Next::Bytes(block, _) = next else {
                        return Ok(next);
                    };
                    return Ok(Next::Bytes(block, false));
                }
                continue;
            }
            let mut block = self.take_room();
            block.clear();
            match x.read_part(&mut block, self.block) {
                Ok(Pulled::Some) => return Ok(Next::Bytes(block, false)),
                Ok(Pulled::Dry) => {
                    self.room = block;
                    // What comes of the body meanwhile would be news without an end, and its time
                    // goes on.
                    x.absorb_own();
                    return Ok(Next::Wait);
                }
                // One that breaks off is no fault of the others.
                Ok(Pulled::End | Pulled::Broken) => (),
                Err(error) => x.log_broken(&error),
            }
            if let Some(Side::After) = self.addition {
                return Ok(Next::Bytes(Vec::new(), true));
            }
            self.addition = Some(Side::Own);
        }
    }
    /// Give a page as much of the body as it takes. False means that no more is here now.
    fn feed(&mut self, x: &mut Exchange, page: &mut Page) -> io::Result<Pulled> {
        while page.wants_more() {
            match self.next_piece(x)? {
                Next::Bytes(block, is_last) => page.take(x, block, is_last),
                Next::Wait => return Ok(Pulled::Dry),
                Next::Broken => return Ok(Pulled::Broken),
            }
        }
        Ok(Pulled::Some)
    }
    fn next_own(&mut self, x: &mut Exchange) -> io::Result<Next> {
        let Some(mut page) = self.page.take() else {
            return self.next_piece(x);
        };
        let next = self.next_of_page(x, &mut page);
        self.page = Some(page);
        next
    }
    fn next_of_page(&mut self, x: &mut Exchange, page: &mut Page) -> io::Result<Next> {
        loop {
            let fed = self.feed(x, page)?;
            let mut block = self.take_room();
            block.clear();
            let given = page.give(x, &mut block, self.block)?;
            if !matches!(given, Pulled::Broken) && (!block.is_empty() || page.is_over()) {
                return Ok(Next::Bytes(block, page.is_over()));
            }
            self.room = block;
            return Ok(match (given, fed) {
                (Pulled::Broken, _) | (_, Pulled::Broken) => Next::Broken,
                (_, Pulled::Some) if page.wants_more() => continue,
                _ => {
                    // Servers go on while the client waits for the one that is next.
                    x.absorb_own();
                    x.absorb_included(1);
                    Next::Wait
                }
            });
        }
    }
    fn next_piece(&mut self, x: &mut Exchange) -> io::Result<Next> {
        let mut block = self.take_room();
        block.clear();
        match self.body.is_open {
            _ if self.unpacker.as_ref().is_some_and(|own| !own.is_done()) => (),
            true => match self.body.draw(x, &mut block, self.block)? {
                Pulled::Broken => return Ok(Next::Broken),
                Pulled::Dry => {
                    self.room = block;
                    return Ok(Next::Wait);
                }
                Pulled::Some | Pulled::End => (),
            },
            false => {
                if self.body.waits(self.block, false)? {
                    self.room = block;
                    return Ok(Next::Wait);
                }
                self.body.gather(&mut block, self.block)?;
            }
        }
        let mut is_last = self.body.pieces.is_empty() && !self.body.is_open;
        if let Some(unpacking) = &mut self.unpacker {
            if !block.is_empty() {
                (unpacking.packed, unpacking.at) = (block, 0);
            }
            block = unpacking.go()?;
            is_last &= unpacking.is_done();
            if is_last && !unpacking.unpacker.is_whole() {
                let text = "it ends too early";
                return Err(io::Error::new(io::ErrorKind::InvalidData, text));
            }
        }
        if let Some(filter) = &mut self.filter {
            block = filter.go(x, block, is_last);
        }
        if let Some(recoder) = &mut self.recoder {
            block = recoder.go(block, is_last);
        }
        Ok(Next::Bytes(block, is_last))
    }
    /// Make a part of the body ready, in a chunk if it is to be one.
    fn put(&mut self, block: &[u8]) {
        if self.is_chunked && !block.is_empty() {
            // The size of the chunk, and what comes behind the last one.
            self.ready.reserve_exact(block.len() + 32);
            self.ready
                .extend(format!("{:x}\r\n", block.len()).as_bytes());
            self.ready.extend(block);
            self.ready.extend(b"\r\n");
        } else {
            self.ready.extend(block);
        }
    }
    /// Put a small body behind the head, so that one packet can hold both. They go into a
    /// buffer that an earlier answer had: it costs more to get one than to fill it.
    pub fn join_small(&mut self, x: &mut Exchange, spare: &mut Vec<u8>) -> io::Result<()> {
        if self.page.is_some() {
            self.is_head_held = !self.ready.is_empty();
            return Ok(());
        }
        if self.body.is_open {
            // Whatever is here already goes along, the end of the answer too.
            let mut ready = std::mem::take(spare);
            ready.clear();
            ready.append(&mut self.ready);
            self.ready = ready;
            let block = std::mem::replace(&mut self.block, 32 << 10);
            let result = self.more(x);
            self.block = block;
            // The head waits as the bytes behind it do.
            let waits = x.is_buffered() && x.settings().postpone_output > 0;
            self.is_head_held = matches!(result, Ok(Turn::Wait)) && waits;
            return result.map(drop);
        }
        if self.is_made() || self.is_chunked || self.has_ended {
            return Ok(());
        }
        // Above that, sendfile(2) costs less than to copy a file twice.
        let small = if self.uses_sendfile {
            8 << 10
        } else {
            32 << 10
        };
        if self.body.pieces.iter().map(Piece::size).sum::<u64>() > small {
            return Ok(());
        }
        if self.body.reader.is_some() {
            // The head waits for the thread that has the file.
            (self.is_head_held, self.uses_sendfile) = (true, false);
            return Ok(());
        }
        let mut ready = std::mem::take(spare);
        ready.clear();
        ready.append(&mut self.ready);
        let result = self.body.gather(&mut ready, small as usize);
        self.ready = ready;
        self.has_ended = true;
        self.body.file = None;
        result
    }
    fn plain(&mut self, x: &mut Exchange) -> io::Result<Turn> {
        let may_have_part = self.body.pieces.is_empty() && self.body.window.is_none();
        if self.uses_sendfile && self.body.is_open && may_have_part {
            // What a cache has already goes out from there, without another copy.
            if let Some((file, from, to)) = x.kept_part() {
                self.body.file = Some(file);
                self.body.pieces.push_back(Piece::File(from, to));
            }
        }
        if self.uses_sendfile {
            if self.body.waits(WARM, true)? {
                return Ok(Turn::Wait);
            }
            if let Some(&Piece::File(start, end)) = self.body.pieces.front() {
                let ahead = self.body.ahead.as_mut().map(|own| own.state(start, true));
                return Ok(match ahead.transpose()? {
                    Some(State::Here(count)) => Turn::File(start, start + count as u64),
                    _ => Turn::File(start, end),
                });
            }
        }
        if self.body.is_open && self.body.pieces.is_empty() {
            let mut ready = std::mem::take(&mut self.ready);
            let pulled = self.body.draw(x, &mut ready, self.block);
            self.ready = ready;
            let pulled = pulled?;
            self.has_ended = !self.body.is_open;
            return Ok(match pulled {
                Pulled::Dry => Turn::Wait,
                Pulled::Broken => Turn::Broken,
                Pulled::End if self.ready.is_empty() => Turn::End,
                Pulled::Some | Pulled::End => Turn::Bytes,
            });
        }
        if self.body.waits(self.block, false)? {
            return Ok(Turn::Wait);
        }
        let mut ready = std::mem::take(&mut self.ready);
        self.body.gather(&mut ready, self.block)?;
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
}
fn trailer(x: &mut Exchange) -> Vec<u8> {
    let settings = x.settings();
    let mut out = Vec::new();
    for (name, value) in &x.upstream_trailer {
        out.extend([name, &b": "[..], value, b"\r\n"].concat());
    }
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
    assert_eq!(of("bytes="), Ranges::None);
    assert_eq!(of("bytes=0-0,1-1,2-2,3-3,4-4,5-5"), Ranges::None);
    for field in [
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
    // Of an empty file, only what begins at its beginning is there.
    for (field, want) in [
        ("bytes=0-", Ranges::None),
        ("bytes=0-0", Ranges::None),
        ("bytes=-5", Ranges::None),
        ("bytes=5-9,0-", Ranges::None),
        ("bytes=5-99", Ranges::Unsatisfied),
        ("bytes=5-2", Ranges::Unsatisfied),
    ] {
        assert_eq!(ranges(field.as_bytes(), 0, 5), want, "{field}");
    }
}
