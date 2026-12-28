//! What goes to a gRPC server and what comes back: frames of HTTP/2 (RFC 9113, whose sections are
//! named here), as "gRPC over HTTP2" in the documentation of gRPC uses them. Each connection has
//! one request at a time, and those behind it take the next streams.
use crate::{
    caching::Caching,
    conf::Onward,
    log::shown,
    proxy::{Head, Target, Wrong},
    request::Length,
    serve::Exchange,
    units,
};
use bu_http::h2::{
    self,
    hpack::{self, Decoder, Field},
    Frame, CONTINUATION, DATA, END, END_HEADERS, FIRST_WINDOW, FRAME, GOAWAY, HEADERS, PADDED,
    PING, PREFACE, PUSH_PROMISE, RST_STREAM, SETTINGS, WINDOW_UPDATE,
};

/// The bytes ahead of the payload of a frame: section 4.1.
const HEADER: usize = 9;
/// The largest window: section 6.9.1. The server may send as much, since the socket makes it wait
/// for a client that is slower.
const WINDOW: i64 = 0x7fff_ffff;
/// How much may wait for a server that wants answers and does not read them.
const MOST_ANSWERS: usize = 1 << 20;
/// The settings that count here: section 6.5.2.
const ENABLE_PUSH: u16 = 2;
const INITIAL_WINDOW_SIZE: u16 = 4;
/// The code of a stream that the server did not look at: section 7.
const REFUSED_STREAM: u32 = 7;

/// What the server has said of the present stream.
#[derive(Clone, Copy, Default, PartialEq)]
enum Stage {
    /// Nothing, or only interim answers.
    #[default]
    Head,
    Body,
    Over,
}
/// The fields of a frame, and of those that go on with it.
struct Block {
    ends: bool,
    bytes: Vec<u8>,
}
/// The frame of a body that is on its way.
#[derive(Default)]
struct Data {
    left: usize,
    padding: usize,
    ends: bool,
}

/// This side of a connection.
pub struct Link {
    /// The bytes that came, up to the beginning of a frame or of a part of a body.
    input: Vec<u8>,
    /// What the server gets of its own accord.
    out: Vec<u8>,
    decoder: Decoder,
    /// The number of the present stream, or 0 ahead of the first one.
    id: u32,
    stage: Stage,
    /// Whether all of the request went out.
    is_sent: bool,
    /// What this side may still send: on the connection, on the stream, and on each new stream.
    room: i64,
    own_room: i64,
    first_room: i64,
    /// What came since the server last heard that it may send more: on the connection, and on the
    /// stream.
    used: i64,
    own_used: i64,
    data: Option<Data>,
    block: Option<Block>,
    /// How many bytes the fields of a head may have.
    most: usize,
    head: Option<Head>,
    /// Whether the answer ends with it.
    has_only_head: bool,
    /// How many bytes of the present answer came, up to the end of its head.
    count: u64,
    head_size: u64,
    pub trailer: Vec<Field>,
    /// Whether the server takes no more streams.
    is_leaving: bool,
    /// Whether it says that it did nothing with the present one.
    is_refused: bool,
    /// What is wrong. Nothing behind it counts.
    fault: Option<String>,
}
impl Default for Link {
    fn default() -> Self {
        Self {
            input: Vec::new(),
            out: Vec::new(),
            decoder: Decoder::default(),
            id: 0,
            stage: Stage::Over,
            is_sent: true,
            room: FIRST_WINDOW,
            own_room: FIRST_WINDOW,
            first_room: FIRST_WINDOW,
            used: 0,
            own_used: 0,
            data: None,
            block: None,
            most: 0,
            head: None,
            has_only_head: false,
            count: 0,
            head_size: 0,
            trailer: Vec::new(),
            is_leaving: false,
            is_refused: false,
            fault: None,
        }
    }
}
impl Link {
    /// Begin a request with these fields, whose answer has a head of at most so many bytes.
    pub fn begin(&mut self, out: &mut Vec<u8>, fields: &[u8], has_body: bool, most: usize) {
        let is_first = self.id == 0;
        if is_first {
            out.extend(PREFACE);
            let mut settings = Vec::new();
            for (id, value) in [(ENABLE_PUSH, 0), (INITIAL_WINDOW_SIZE, WINDOW as u32)] {
                settings.extend(id.to_be_bytes());
                settings.extend(value.to_be_bytes());
            }
            h2::frame(out, SETTINGS, 0, 0, &settings);
            let more = (WINDOW - FIRST_WINDOW) as u32;
            h2::frame(out, WINDOW_UPDATE, 0, 0, &more.to_be_bytes());
        }
        self.id = if is_first { 1 } else { self.id + 2 };
        // Nothing here ever refers to a field of an earlier request, and the first block says so
        // to a server that wants a smaller table than usual: RFC 7541 section 4.2.
        let no_table: &[u8] = if is_first { &[0x20] } else { &[] };
        h2::headers(out, self.id, &[no_table, fields].concat(), !has_body);
        (self.stage, self.is_sent) = (Stage::Head, !has_body);
        (self.own_room, self.own_used) = (self.first_room, 0);
        (self.count, self.head_size, self.most) = (0, 0, most);
        (self.head, self.has_only_head, self.is_refused) = (None, false, false);
        self.trailer.clear();
    }
    /// How much of the body the server has room for.
    pub fn room(&self) -> usize {
        usize::try_from(self.room.min(self.own_room)).unwrap_or(0)
    }
    /// Put a part of the body into frames. It is no longer than there is room. An empty one says
    /// something only at the end.
    pub fn send(&mut self, out: &mut Vec<u8>, body: &[u8], ends: bool) {
        self.room -= body.len() as i64;
        self.own_room -= body.len() as i64;
        self.is_sent = ends;
        let mut parts = body.chunks(FRAME).peekable();
        if parts.peek().is_none() && ends {
            h2::frame(out, DATA, END, self.id, b"");
        }
        while let Some(part) = parts.next() {
            let is_last = ends && parts.peek().is_none();
            h2::frame(out, DATA, u8::from(is_last) * END, self.id, part);
        }
    }
    /// Where more bytes of the connection go.
    pub fn end(&mut self) -> &mut Vec<u8> {
        &mut self.input
    }
    /// Take what came apart. The bytes of the body go to `body`, and what the server has to hear
    /// goes to `out`.
    pub fn take(&mut self, body: &mut Vec<u8>, out: &mut Vec<u8>) {
        let input = std::mem::take(&mut self.input);
        let mut at = 0;
        while self.fault.is_none() {
            let rest = &input[at..];
            let count = match &mut self.data {
                Some(data) => {
                    let count = data.left.min(rest.len());
                    body.extend(&rest[..count]);
                    data.left -= count;
                    let padding = data.padding.min(rest.len() - count);
                    data.padding -= padding;
                    if data.left + data.padding == 0 {
                        if data.ends {
                            self.stage = Stage::Over;
                        }
                        self.data = None;
                    } else if count + padding == 0 {
                        break;
                    }
                    count + padding
                }
                None => match self.next(rest) {
                    Ok(Some(count)) => count,
                    Ok(None) => break,
                    Err(text) => {
                        self.fault = Some(text);
                        break;
                    }
                },
            };
            self.count += count as u64;
            at += count;
            if self.stage != Stage::Head && self.head_size == 0 {
                self.head_size = self.count;
            }
        }
        self.input = input;
        self.input.drain(..at);
        self.grant();
        out.append(&mut self.out);
        if out.len() > MOST_ANSWERS && self.fault.is_none() {
            self.fault = Some("upstream sent too many http2 frames that need an answer".into());
        }
    }
    /// Let the server send more before what it may send is used up.
    fn grant(&mut self) {
        let is_open = self.stage != Stage::Over;
        for (id, used) in [(0, &mut self.used), (self.id, &mut self.own_used)] {
            if *used > WINDOW / 2 && (id == 0 || is_open) {
                let more = std::mem::take(used) as u32;
                h2::frame(&mut self.out, WINDOW_UPDATE, 0, id, &more.to_be_bytes());
            }
        }
    }
    /// Look at the next frame. The answer is how many bytes of it are done with, or nothing if it
    /// is not all here.
    fn next(&mut self, rest: &[u8]) -> Result<Option<usize>, Wrong> {
        let Some((header, rest)) = rest.split_first_chunk::<HEADER>() else {
            return Ok(None);
        };
        let [high, middle, low, kind, flags, id @ ..] = *header;
        let size = u32::from_be_bytes([0, high, middle, low]) as usize;
        let id = u32::from_be_bytes(id) & 0x7fff_ffff;
        if size > FRAME {
            return Err(format!("upstream sent too large http2 frame: {size}"));
        }
        // Nothing comes in between the frames of one list of fields: section 6.10.
        if self.block.is_some() != (kind == CONTINUATION) {
            return Err(format!("upstream sent unexpected http2 frame: {kind}"));
        }
        if kind == DATA {
            let is_padded = flags & PADDED != 0;
            if is_padded && rest.is_empty() {
                return Ok(None);
            }
            self.begin_data(id, flags, size, rest.first().filter(|_| is_padded))?;
            return Ok(Some(HEADER + usize::from(is_padded)));
        }
        let Some(payload) = rest.get(..size) else {
            return Ok(None);
        };
        self.heed(kind, flags, id, payload)?;
        Ok(Some(HEADER + size))
    }
    fn begin_data(
        &mut self,
        id: u32,
        flags: u8,
        size: usize,
        padding: Option<&u8>,
    ) -> Result<(), Wrong> {
        if id != self.id {
            return Err(format!("upstream sent data frame for unknown stream {id}"));
        }
        if self.stage != Stage::Body {
            return Err(format!("upstream sent unexpected http2 frame: {DATA}"));
        }
        // Padding counts as well: section 6.9.1.
        self.used += size as i64;
        self.own_used += size as i64;
        let around = padding.map_or(0, |size| 1 + usize::from(*size));
        let left = size.checked_sub(around);
        self.data = Some(Data {
            left: left.ok_or("upstream sent http2 data frame with incorrect padding length")?,
            padding: around.saturating_sub(1),
            ends: flags & END != 0,
        });
        Ok(())
    }
    /// Look at any other frame.
    fn heed(&mut self, kind: u8, flags: u8, id: u32, payload: &[u8]) -> Result<(), Wrong> {
        let number = |payload: &[u8]| {
            let payload = payload.first_chunk();
            payload.map_or(0, |bytes| u32::from_be_bytes(*bytes))
        };
        let is_size = |is_right: bool, name: &str| match is_right {
            true => Ok(()),
            false => {
                let size = payload.len();
                Err(format!(
                    "upstream sent {name} frame with invalid length: {size}"
                ))
            }
        };
        match kind {
            HEADERS => {
                if id != self.id {
                    let text = format!("upstream sent headers frame for unknown stream {id}");
                    return Err(text);
                }
                if self.stage == Stage::Over {
                    return Err(format!("upstream sent unexpected http2 frame: {kind}"));
                }
                let frame = Frame {
                    kind,
                    flags,
                    stream: id,
                    payload: payload.into(),
                };
                let bytes = frame.content().map_err(|_| {
                    "upstream sent http2 headers frame with incorrect padding length"
                })?;
                self.block = Some(Block {
                    ends: flags & END != 0,
                    bytes: bytes.into(),
                });
                self.go_on(flags)?;
            }
            CONTINUATION => {
                if let Some(block) = self.block.as_mut().filter(|_| id == self.id) {
                    block.bytes.extend(payload);
                    return self.go_on(flags);
                }
                return Err(format!(
                    "upstream sent headers frame for unknown stream {id}"
                ));
            }
            RST_STREAM => {
                is_size(payload.len() == 4, "rst stream")?;
                // Behind the end it only says that the rest of the request is of no use.
                if id == self.id && self.stage != Stage::Over {
                    let code = number(payload);
                    self.is_refused = code == REFUSED_STREAM;
                    let text = format!("upstream rejected request with error {code}");
                    return Err(text);
                }
            }
            SETTINGS if flags & END == 0 => {
                if id != 0 {
                    return Err(format!(
                        "upstream sent settings frame with non-zero stream id: {id}"
                    ));
                }
                is_size(payload.len() % 6 == 0, "settings")?;
                for setting in payload.chunks_exact(6) {
                    let (name, value) = setting.split_at(2);
                    if name == INITIAL_WINDOW_SIZE.to_be_bytes() {
                        let first = i64::from(number(value));
                        // The change is for the present stream as well: section 6.9.2.
                        self.own_room += first - self.first_room;
                        self.first_room = first;
                        if first.max(self.own_room) > WINDOW {
                            return Err("upstream sent settings frame with too large \
                                        initial window size"
                                .into());
                        }
                    }
                }
                h2::frame(&mut self.out, SETTINGS, END, 0, b"");
            }
            PING if flags & END == 0 => {
                is_size(payload.len() == 8, "ping")?;
                h2::frame(&mut self.out, PING, END, 0, payload);
            }
            GOAWAY => {
                is_size(payload.len() >= 8, "goaway")?;
                self.is_leaving = true;
                let last = number(payload) & 0x7fff_ffff;
                if last < self.id && self.stage != Stage::Over {
                    self.is_refused = true;
                    let code = number(&payload[4..]);
                    return Err(format!("upstream sent goaway with error {code}"));
                }
            }
            WINDOW_UPDATE => {
                is_size(payload.len() == 4, "window update")?;
                let more = i64::from(number(payload) & 0x7fff_ffff);
                let room = match id {
                    0 => &mut self.room,
                    id if id == self.id => &mut self.own_room,
                    _ => return Ok(()),
                };
                *room += more;
                if more == 0 || *room > WINDOW {
                    return Err(format!(
                        "upstream sent window update frame with a wrong size: {more}"
                    ));
                }
            }
            PUSH_PROMISE => return Err("upstream sent unexpected push promise frame".into()),
            // Anything else asks for nothing: section 5.5.
            _ => (),
        }
        Ok(())
    }
    /// Read the fields of a list once all of it is here.
    fn go_on(&mut self, flags: u8) -> Result<(), Wrong> {
        let most = match self.stage {
            Stage::Head => self.most,
            _ => hpack::LIST,
        };
        if self
            .block
            .as_ref()
            .is_some_and(|own| own.bytes.len() > most)
        {
            return Err("upstream sent too big header".into());
        }
        let Some(block) = self.block.take_if(|_| flags & END_HEADERS != 0) else {
            return Ok(());
        };
        let fields = self.decoder.decode(&block.bytes);
        let fields = fields.map_err(|_| "upstream sent invalid header")?;
        if self.stage == Stage::Body {
            if !block.ends {
                return Err("upstream sent trailer without end stream flag".into());
            }
            self.trailer = trailer(fields)?;
            self.stage = Stage::Over;
            return Ok(());
        }
        let head = Head::of_fields(&fields)?;
        if head.status < 200 {
            // An interim answer says nothing that this side could not know.
            return match block.ends {
                true => Err("upstream sent an interim answer that is the last one".into()),
                false => Ok(()),
            };
        }
        (self.head, self.has_only_head) = (Some(head), block.ends);
        self.stage = match block.ends {
            true => Stage::Over,
            false => Stage::Body,
        };
        Ok(())
    }
    /// The head of the answer, if it is here, and how many bytes came up to its end.
    pub fn take_head(&mut self) -> Option<(Head, u64)> {
        self.head.take().map(|head| (head, self.head_size))
    }
    pub fn has_only_head(&self) -> bool {
        self.has_only_head
    }
    /// Whether the server has said all.
    pub fn is_over(&self) -> bool {
        self.stage == Stage::Over
    }
    /// Whether another request can have the connection.
    pub fn is_free(&self) -> bool {
        self.is_over()
            && self.is_sent
            && self.fault.is_none()
            && !self.is_leaving
            && self.input.is_empty()
            // The numbers of streams end somewhere: section 5.1.1.
            && self.id < 1 << 30
    }
    /// Whether the server did nothing with the request, so that it can go out again: section 8.7.
    pub fn is_refused(&self) -> bool {
        self.is_refused
    }
    pub fn fault(&self) -> Option<&str> {
        self.fault.as_deref()
    }
}

/// Whether a field may stand in HTTP/2: section 8.2.1.
fn is_sound((name, value): &Field) -> bool {
    let is_bad = |byte: &u8| byte.is_ascii_control() && *byte != b'\t';
    bu_http::token(name) && !name.iter().any(u8::is_ascii_uppercase) && !value.iter().any(is_bad)
}
fn as_text((name, value): &Field) -> String {
    format!("\"{}: {}\"", shown(name), shown(value))
}
/// The fields behind a body. Those that frame a message have no place there: RFC 9110 section 6.5.1.
fn trailer(mut fields: Vec<Field>) -> Result<Vec<Field>, Wrong> {
    if let Some(field) = fields.iter().find(|field| !is_sound(field)) {
        return Err(format!("upstream sent invalid trailer {}", as_text(field)));
    }
    fields.retain(|(name, value)| name != b"content-length" && !h2::stays(name, value));
    Ok(fields)
}
impl Head {
    /// The head of an answer from its fields: section 8.3.2.
    fn of_fields(fields: &[Field]) -> Result<Self, Wrong> {
        let mut head = Self::default();
        let mut fields = fields;
        if let Some(((name, status), rest)) = fields.split_first() {
            if name == b":status" {
                let code = units::number(status).filter(|_| status.len() == 3);
                let code = code.filter(|code| (100..=999).contains(code) && *code != 101);
                let wrong = || format!("upstream sent invalid :status \"{}\"", shown(status));
                (head.status, fields) = (code.ok_or_else(wrong)? as u16, rest);
            }
        }
        for field in fields {
            if !is_sound(field) {
                return Err(format!("upstream sent invalid header: {}", as_text(field)));
            }
            let (name, value) = field;
            if !h2::stays(name, value) {
                head.line(&[name, &b": "[..], value].concat())?;
            }
        }
        if head.status == 0 {
            return Err("upstream sent no :status header".into());
        }
        head.reason = crate::pages::reason(head.status).into();
        Ok(head)
    }
}

impl Exchange {
    /// The fields of the request for a server of gRPC.
    pub fn grpc_head(
        &mut self,
        onward: &Onward,
        method: &[u8],
        target: &Target,
        cache: Option<&Caching>,
    ) -> Vec<u8> {
        let mut block = Vec::with_capacity(512);
        let scheme: &[u8] = if target.is_safe { b"https" } else { b"http" };
        hpack::encode(&mut block, b":method", method);
        hpack::encode(&mut block, b":scheme", scheme);
        hpack::encode(&mut block, b":path", &target.uri);
        let mut names = onward.set_header.iter().map(|(name, _)| name);
        if !names.any(|name| name.eq_ignore_ascii_case(b"host")) {
            hpack::encode(&mut block, b":authority", &target.host);
        }
        let mut own: Vec<(&[u8], Vec<u8>, bool)> = Vec::new();
        if let Length::Bytes(size) = self.request.body {
            own.push((b"content-length", size.to_string().into(), false));
        }
        let takes_trailers = self.request.field("te").is_some_and(|list| {
            let mut words = list.split(|byte| *byte == b',').map(<[u8]>::trim_ascii);
            words.any(|word| word.eq_ignore_ascii_case(b"trailers"))
        });
        if takes_trailers {
            own.push((b"te", b"trailers".into(), false));
        }
        self.send_fields(onward, cache, &own, false, &mut |name, value| {
            let name = name.to_ascii_lowercase();
            if !h2::stays(&name, value) {
                hpack::encode(&mut block, &name, value);
            }
        });
        block
    }
}

#[cfg(test)]
fn block(fields: &[(&str, &str)]) -> Vec<u8> {
    let mut out = Vec::new();
    for (name, value) in fields {
        hpack::encode(&mut out, name.as_bytes(), value.as_bytes());
    }
    out
}
#[test]
fn frames_of_an_answer() {
    let mut answer = Vec::new();
    h2::frame(&mut answer, SETTINGS, 0, 0, b"\0\x04\0\0\0\x05");
    h2::headers(
        &mut answer,
        1,
        &block(&[(":status", "103"), ("a", "b")]),
        false,
    );
    let head = block(&[(":status", "404"), ("grpc-encoding", "gzip")]);
    // A list of fields in two frames.
    h2::frame(&mut answer, HEADERS, 0, 1, &head[..3]);
    h2::frame(&mut answer, CONTINUATION, END_HEADERS, 1, &head[3..]);
    let in_head = answer.len() as u64;
    h2::frame(&mut answer, DATA, PADDED, 1, b"\x02ab\0\0");
    h2::frame(&mut answer, PING, 0, 0, b"12345678");
    h2::frame(&mut answer, WINDOW_UPDATE, 0, 1, &[0, 0, 0, 7]);
    h2::frame(&mut answer, 77, 0, 1, b"nobody knows it");
    h2::frame(&mut answer, DATA, 0, 1, b"c");
    h2::headers(&mut answer, 1, &block(&[("grpc-status", "0")]), true);
    // Whole, and one byte after the other.
    for step in [answer.len(), 1] {
        let (mut link, mut out, mut body) = (Link::default(), Vec::new(), Vec::new());
        link.begin(&mut out, &block(&[(":method", "POST")]), true, 4096);
        assert!(out.starts_with(PREFACE) && link.room() == 65535);
        link.send(&mut out, b"abcd", false);
        out.clear();
        for part in answer.chunks(step) {
            assert!(!link.is_over());
            link.end().extend(part);
            link.take(&mut body, &mut out);
        }
        assert_eq!((&body[..], link.fault()), (&b"abc"[..], None));
        assert_eq!(link.trailer, [(b"grpc-status".to_vec(), b"0".to_vec())]);
        let (head, size) = link.take_head().unwrap();
        assert_eq!((head.status, size), (404, in_head));
        assert_eq!(head.field("grpc-encoding"), Some(&b"gzip"[..]));
        // The server hears that both of its frames came, and nothing else.
        let mut heard = Vec::new();
        h2::frame(&mut heard, SETTINGS, END, 0, b"");
        h2::frame(&mut heard, PING, END, 0, b"12345678");
        assert_eq!(out, heard);
        // Five bytes at first, of which four are gone, and seven more.
        assert_eq!(link.room(), 8);
        assert!(link.is_over() && !link.is_free());
        link.send(&mut out, b"", true);
        assert!(link.is_free());
        // The next request has a new stream and a new window, and the old one is of no interest.
        out.clear();
        link.begin(&mut out, b"\x82", false, 4096);
        assert_eq!(
            (&out[..], link.room()),
            (&b"\0\0\x01\x01\x05\0\0\0\x03\x82"[..], 5)
        );
    }
}
#[test]
fn answers_that_do_not_hold() {
    let status = block(&[(":status", "200")]);
    let fault = |frames: &[(u8, u8, u32, &[u8])], most: usize| {
        let (mut link, mut out) = (Link::default(), Vec::new());
        link.begin(&mut out, &[], true, most);
        for (kind, flags, id, payload) in frames {
            h2::frame(link.end(), *kind, *flags, *id, payload);
        }
        link.take(&mut Vec::new(), &mut out);
        assert!(!link.is_free());
        (
            link.fault().unwrap_or("nothing").to_owned(),
            link.is_refused(),
        )
    };
    let head = (HEADERS, END_HEADERS, 1, &status[..]);
    let upper = block(&[(":status", "200"), ("A", "b")]);
    let line = block(&[(":status", "200"), ("a", "b\r\nc: d")]);
    let long = block(&[(":status", "200"), ("a", &"b".repeat(4096))]);
    let late = block(&[("a", "b"), (":status", "200")]);
    for (frames, text) in [
        (&[(DATA, 0, 1, &b"a"[..])][..], "unexpected http2 frame: 0"),
        (&[head, (DATA, 0, 3, b"a")], "for unknown stream 3"),
        (&[head, (DATA, PADDED, 1, b"\x05a")], "incorrect padding"),
        (
            &[head, (HEADERS, END_HEADERS, 1, b"")],
            "without end stream",
        ),
        (
            &[(HEADERS, 0, 1, b""), (PING, 0, 0, b"12345678")],
            "unexpected http2 frame: 6",
        ),
        (
            &[(HEADERS, END_HEADERS, 1, &upper)],
            "invalid header: \"A: b\"",
        ),
        (
            &[(HEADERS, END_HEADERS, 1, &line)],
            "invalid header: \"a: b",
        ),
        (
            &[(HEADERS, END_HEADERS, 1, &late)],
            "invalid header: \":status: 200\"",
        ),
        (&[(HEADERS, END_HEADERS, 1, &long)], "too big header"),
        (
            &[(HEADERS, 0, 1, &long), (CONTINUATION, 0, 1, &long)],
            "too big header",
        ),
        (
            &[(WINDOW_UPDATE, 0, 1, &[0x7f, 255, 255, 255])],
            "wrong size",
        ),
        (
            &[(SETTINGS, 0, 0, b"\0\x04\xff\xff\xff\xff")],
            "too large initial",
        ),
        (&[(PUSH_PROMISE, 0, 1, b"")], "push promise"),
        (&[(GOAWAY, 0, 0, &[0, 0, 0, 1, 0, 0, 0, 0])], "nothing"),
    ] {
        let (fault, is_refused) = fault(frames, 1024);
        assert!(fault.contains(text) && !is_refused, "{fault}, not {text}");
    }
    // The server did nothing with these, so that they can go out again.
    for frame in [
        (GOAWAY, 0, 0, &[0; 8][..]),
        (RST_STREAM, 0, 1, &[0, 0, 0, 7]),
    ] {
        assert!(fault(&[frame], 1024).1);
    }
    // A server that wants an answer to everything, and reads none.
    let pings = [(PING, 0, 0, &b"12345678"[..]); 70_000];
    assert!(fault(&pings, 1024).0.contains("too many"));
}
