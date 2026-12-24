//! Requests and replies over HTTP/2 (RFC 9113), one after the other. The
//! caller writes the request of HTTP/1.1 and reads a reply that looks like one
//! of HTTP/1.1, so the rest of a client needs only one form. Everything that a server sizes
//! or repeats has a limit here.
pub mod hpack;
#[cfg(test)]
mod tests;

use crate::{Pace, Response};
use hpack::Decoder;
use std::{
    borrow::Cow,
    cell::Cell,
    fmt,
    io::{self, BufReader, Read, Write},
    rc::Rc,
};

/// What a client sends first (section 3.4).
pub const PREFACE: &[u8] = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n";
/// The largest payload of a frame, which neither side can raise here.
const FRAME: usize = 16384;
/// What the server may send ahead of the reader.
const WINDOW: i64 = 10 << 20;
/// The window that each side starts with (section 6.9.2).
const FIRST_WINDOW: i64 = 65535;
/// The most bytes of interim replies before the reply.
const INTERIM: usize = 65536;
/// Frames in a row that do not move the reply along, such as pings.
const IDLE: usize = 1000;

pub const DATA: u8 = 0;
pub const HEADERS: u8 = 1;
const PRIORITY: u8 = 2;
pub const RST_STREAM: u8 = 3;
pub const SETTINGS: u8 = 4;
const PUSH_PROMISE: u8 = 5;
const PING: u8 = 6;
const GOAWAY: u8 = 7;
pub const WINDOW_UPDATE: u8 = 8;
const CONTINUATION: u8 = 9;

/// The flag that ends a stream, and the same bit as an acknowledgment.
pub const END: u8 = 1;
pub const END_HEADERS: u8 = 4;
const PADDED: u8 = 8;
const PRIORITIZED: u8 = 32;

/// What is wrong with a server whose first bytes are no HTTP/2.
pub const FOREIGN: &str = "the server did not start with its settings";

/// Why an exchange failed. It is inside the `io::Error`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    /// The server ended this stream with this code (section 7).
    Stream(u32, u32),
    /// The server says that it did nothing with this stream, so the request can
    /// go out again (section 8.7).
    Refused(u32),
    /// The server broke a rule or one of the limits.
    Protocol(&'static str),
}
impl Fault {
    /// Whether the server wants the request over HTTP/1.1.
    pub fn older(self) -> bool {
        matches!(self, Self::Stream(_, 13))
    }
    /// The fault behind an error, if one of these caused it.
    pub fn of(error: &io::Error) -> Option<Self> {
        error.get_ref()?.downcast_ref().copied()
    }
    /// The name of an error code.
    pub fn name(code: u32) -> &'static str {
        const NAMES: [&str; 14] = [
            "NO_ERROR",
            "PROTOCOL_ERROR",
            "INTERNAL_ERROR",
            "FLOW_CONTROL_ERROR",
            "SETTINGS_TIMEOUT",
            "STREAM_CLOSED",
            "FRAME_SIZE_ERROR",
            "REFUSED_STREAM",
            "CANCEL",
            "COMPRESSION_ERROR",
            "CONNECT_ERROR",
            "ENHANCE_YOUR_CALM",
            "INADEQUATE_SECURITY",
            "HTTP_1_1_REQUIRED",
        ];
        NAMES.get(code as usize).copied().unwrap_or("unknown")
    }
}
impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Stream(id, code) => write!(
                f,
                "HTTP/2 stream {id} was not closed cleanly: {} (err {code})",
                Self::name(*code)
            ),
            Self::Refused(id) => write!(f, "HTTP/2 stream {id} was refused"),
            Self::Protocol(reason) => write!(f, "HTTP/2: {reason}"),
        }
    }
}
impl std::error::Error for Fault {}
impl From<Fault> for io::Error {
    fn from(fault: Fault) -> Self {
        Self::new(io::ErrorKind::InvalidData, fault)
    }
}
fn ensure(ok: bool, reason: &'static str) -> Result<(), Fault> {
    if ok {
        Ok(())
    } else {
        Err(Fault::Protocol(reason))
    }
}

/// Append a frame, whose payload has at most FRAME bytes.
pub fn frame(out: &mut Vec<u8>, kind: u8, flags: u8, stream: u32, payload: &[u8]) {
    out.extend(&(payload.len() as u32).to_be_bytes()[1..]);
    out.extend([kind, flags]);
    out.extend(stream.to_be_bytes());
    out.extend(payload);
}
/// Append a header block as one HEADERS frame and what does not fit there.
pub fn headers(out: &mut Vec<u8>, stream: u32, block: &[u8], end: bool) {
    let mut parts = block.chunks(FRAME).peekable();
    let mut kind = HEADERS;
    while let Some(part) = parts.next() {
        let last = if parts.peek().is_none() {
            END_HEADERS
        } else {
            0
        };
        let end = u8::from(end && kind == HEADERS) * END;
        frame(out, kind, last | end, stream, part);
        kind = CONTINUATION;
    }
}

/// A frame as it arrived.
pub struct Frame {
    pub kind: u8,
    pub flags: u8,
    pub stream: u32,
    pub payload: Vec<u8>,
}
impl Frame {
    pub fn read(input: &mut impl Read) -> io::Result<Self> {
        let mut head = [0; 9];
        input.read_exact(&mut head)?;
        let size = u32::from_be_bytes([0, head[0], head[1], head[2]]) as usize;
        ensure(size <= FRAME, "frame too large")?;
        let mut payload = vec![0; size];
        input.read_exact(&mut payload)?;
        Ok(Self {
            kind: head[3],
            flags: head[4],
            stream: u32::from_be_bytes([head[5] & 127, head[6], head[7], head[8]]),
            payload,
        })
    }
    /// The payload of DATA or HEADERS without its padding and priority.
    pub fn content(&self) -> Result<&[u8], Fault> {
        let mut rest = &self.payload[..];
        let bad = Fault::Protocol("invalid padding");
        let mut padding = 0;
        if self.flags & PADDED != 0 {
            let (&size, tail) = rest.split_first().ok_or(bad)?;
            padding = usize::from(size);
            rest = tail;
        }
        if self.kind == HEADERS && self.flags & PRIORITIZED != 0 {
            rest = rest.get(5..).ok_or(bad)?;
        }
        let end = rest.len().checked_sub(padding).ok_or(bad)?;
        Ok(&rest[..end])
    }
}
/// The rest of a header block after its HEADERS frame.
pub fn block(input: &mut impl Read, first: &Frame) -> io::Result<Vec<u8>> {
    let mut block = first.content()?.to_vec();
    let mut last = first.flags & END_HEADERS != 0;
    let mut frames = 0;
    while !last {
        let next = Frame::read(input)?;
        frames += 1;
        let fits = block.len() + next.payload.len() <= hpack::LIST && frames <= IDLE;
        ensure(fits, "header fields too large")?;
        let follows = next.kind == CONTINUATION && next.stream == first.stream;
        ensure(follows, "a header block was interrupted")?;
        block.extend(&next.payload);
        last = next.flags & END_HEADERS != 0;
    }
    Ok(block)
}

/// This client's settings: no pushed replies, its window, and its limit for
/// the fields of a reply.
fn settings() -> Vec<u8> {
    [(2u16, 0u32), (4, WINDOW as u32), (6, hpack::LIST as u32)]
        .iter()
        .flat_map(|(id, value)| [&id.to_be_bytes()[..], &value.to_be_bytes()].concat())
        .collect()
}
/// The HTTP2-Settings field that asks a server to change to HTTP/2 with an
/// Upgrade (RFC 7540 section 3.2.1).
pub fn upgrade_field() -> String {
    let text = crate::auth::base64(&settings());
    let text = String::from_utf8_lossy(&text).replace('+', "-");
    text.replace('/', "_").trim_end_matches('=').to_owned()
}
/// The first bytes of a client, with the window of the connection too.
fn opening() -> Vec<u8> {
    let mut out = PREFACE.to_vec();
    frame(&mut out, SETTINGS, 0, 0, &settings());
    let more = (WINDOW - FIRST_WINDOW) as u32;
    frame(&mut out, WINDOW_UPDATE, 0, 0, &more.to_be_bytes());
    out
}

/// The scheme, the server, and the path with the query of a request's target. A
/// target for a proxy has them all, and other ones are a path alone.
pub fn parts(target: &[u8]) -> (Option<[&[u8]; 2]>, Cow<'_, [u8]>) {
    let mark = target.windows(3).position(|part| part == b"://");
    let whole = mark.filter(|at| target[..*at].iter().all(u8::is_ascii_alphanumeric));
    let Some(at) = whole else {
        return (None, target.into());
    };
    let rest = crate::url::split(&target[at + 3..], b'#').0;
    let end = rest.iter().position(|b| b"/?".contains(b));
    let (server, path) = rest.split_at(end.unwrap_or(rest.len()));
    // A path is never empty (RFC 9113 section 8.3.1).
    let path = match path.first() {
        Some(b'/') => path.into(),
        _ => [b"/", path].concat().into(),
    };
    (Some([&target[..at], server]), path)
}

/// Whether a field is about one connection of HTTP/1.1, so a request over HTTP/2
/// goes without it (section 8.2.2). The name is in small letters.
pub fn stays(name: &[u8], value: &[u8]) -> bool {
    match name {
        b"connection" | b"keep-alive" | b"proxy-connection" | b"transfer-encoding" | b"upgrade"
        | b"http2-settings" => true,
        b"te" => value != b"trailers",
        _ => false,
    }
}

/// The fields of HTTP/2 for a request with the header of HTTP/1.1. A request for
/// a tunnel has only the server's name (section 8.5).
pub fn fields(request: &[u8], secure: bool) -> Option<Vec<hpack::Field>> {
    let mut lines = request.split(|b| *b == b'\n').map(<[u8]>::trim_ascii_end);
    let mut words = lines.next()?.split(|b| *b == b' ');
    let (verb, target) = (words.next()?, words.next()?);
    let mut others = Vec::new();
    let mut host = None;
    for line in lines.take_while(|line| !line.is_empty()) {
        let (name, value) = crate::url::split(line, b':');
        let (name, value) = (name.to_ascii_lowercase(), value.trim_ascii());
        if name == b"host" {
            host = Some(value);
        } else if !stays(&name, value) {
            others.push((name, value.to_vec()));
        }
    }
    let own = |name: &str, value: &[u8]| (name.as_bytes().to_vec(), value.to_vec());
    let mut all = vec![own(":method", verb)];
    if verb == b"CONNECT" {
        all.push(own(":authority", target));
    } else {
        let (place, path) = parts(target);
        let scheme: &[u8] = if secure { b"https" } else { b"http" };
        all.push(own(":scheme", place.map_or(scheme, |[scheme, _]| scheme)));
        // The server of a target goes before Host (RFC 9112 section 3.2.2).
        let server = place.map(|[_, server]| server).or(host);
        all.extend(server.map(|server| own(":authority", server)));
        all.push(own(":path", &path));
    }
    all.extend(others);
    Some(all)
}
fn translate(request: &[u8], secure: bool) -> Option<Vec<u8>> {
    let mut block = Vec::new();
    for (name, value) in fields(request, secure)? {
        hpack::encode(&mut block, &name, &value);
    }
    Some(block)
}

/// When a read of a stream that reads and writes at once has nothing to give.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Wait {
    /// Never. It waits.
    #[default]
    Data,
    /// With nothing to read and nothing left to write.
    Idle,
    /// With nothing left to write, whatever there is to read.
    Written,
}

/// What is left of a body when the reply begins.
struct Rest {
    body: Vec<u8>,
    at: usize,
    pace: Pace,
}

/// Ask, send the body, then read the reply. After that, the connection takes
/// another request.
///
/// An upload needs a stream that reads and writes at once, or each side can
/// wait for the other to read. A write on such a stream takes what it gets and
/// does not wait, and each read goes on with what is left to write. It fails
/// with WouldBlock when `wait` says so.
pub struct Exchange<S: Read> {
    io: BufReader<S>,
    wait: Rc<Cell<Wait>>,
    /// A frame arrived since the last part of the body, whose turn it is.
    turn: bool,
    /// What arrived of the next frame.
    raw: Vec<u8>,
    hpack: Decoder,
    /// The number of the stream.
    id: u32,
    /// The server takes no more streams.
    leaving: bool,
    /// What this side may still send on the stream and on the connection, and
    /// the window that the server gives to a new stream.
    stream: i64,
    connection: i64,
    initial: i64,
    /// What the server may still send on the connection and on the stream, and
    /// what the reader has used up of each.
    credit: [i64; 2],
    used: [i64; 2],
    settled: bool,
    /// Each side is done with the stream.
    sent: bool,
    ended: bool,
    replied: bool,
    rest: Option<Rest>,
    /// The reply has no body, whatever length it gives.
    bare: bool,
    /// The request is for a tunnel, so success has no length.
    tunnel: bool,
    /// The bytes that content-length still promises.
    expected: Option<u64>,
    idle: usize,
    out: Vec<u8>,
    at: usize,
}
impl<S: Read + Write> Exchange<S> {
    /// Start a connection, which takes a request with `ask`.
    pub fn new(io: S, wait: Rc<Cell<Wait>>) -> Self {
        Self {
            sent: true,
            ended: true,
            out: Vec::new(),
            ..Self::with(BufReader::new(io), wait, false)
        }
    }
    /// Whether another request can follow: the reply was read to its end, and
    /// the server still takes requests.
    pub fn idle(&self) -> bool {
        self.sent && self.ended && !self.leaving && self.at == self.out.len()
    }
    /// Send the header of a request on a connection that is idle. `body` tells
    /// whether a body follows.
    pub fn ask(&mut self, request: &[u8], secure: bool, body: bool) -> io::Result<()> {
        if !self.idle() || self.id > u32::MAX / 4 {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let bad = || io::Error::from(io::ErrorKind::InvalidInput);
        let block = translate(request, secure).ok_or_else(bad)?;
        let mut out = if self.id == 0 { opening() } else { Vec::new() };
        // The numbers of a client are odd.
        self.id = (self.id + 1) | 1;
        self.stream = self.initial;
        self.credit[1] = WINDOW;
        self.used[1] = 0;
        self.ended = false;
        self.replied = false;
        self.rest = None;
        self.expected = None;
        self.idle = 0;
        headers(&mut out, self.id, &block, !body);
        self.bare = request.starts_with(b"HEAD ");
        self.tunnel = request.starts_with(b"CONNECT ");
        self.sent = !body;
        self.push(&out)
    }
    /// Go on after the server agreed to an Upgrade. It has the request, which
    /// becomes the first stream.
    pub fn upgraded(io: BufReader<S>, wait: Rc<Cell<Wait>>, head: bool) -> io::Result<Self> {
        let mut new = Self::with(io, wait, head);
        new.id = 1;
        new.sent = true;
        new.push(&opening())?;
        Ok(new)
    }
    fn with(io: BufReader<S>, wait: Rc<Cell<Wait>>, head: bool) -> Self {
        Self {
            io,
            wait,
            turn: false,
            raw: Vec::new(),
            hpack: Decoder::default(),
            id: 0,
            leaving: false,
            stream: FIRST_WINDOW,
            connection: FIRST_WINDOW,
            initial: FIRST_WINDOW,
            credit: [WINDOW; 2],
            used: [0; 2],
            settled: false,
            sent: false,
            ended: false,
            replied: false,
            rest: None,
            bare: head,
            tunnel: false,
            expected: None,
            idle: 0,
            out: Vec::new(),
            at: 0,
        }
    }
    fn push(&mut self, bytes: &[u8]) -> io::Result<()> {
        let stream = self.io.get_mut();
        stream.write_all(bytes)?;
        stream.flush()
    }
    /// Send the body, up to its end or to the start of the reply. A server can
    /// want to send a part of the reply before it takes more of the body, so
    /// what is left goes out as the reply is read. A body that cannot go out is
    /// no failure yet, because the server can still have replied.
    pub fn send(&mut self, body: &[u8], mut pace: Pace) -> io::Result<()> {
        let mut left = body;
        while !(left.is_empty() || self.replied) {
            if self.step(self.room() > 0)? {
                continue;
            }
            let Ok(n) = pace.write(left, |data| self.part(data)) else {
                return Ok(());
            };
            left = &left[n..];
        }
        if left.is_empty() {
            return self.finish();
        }
        // After the end of the reply, the rest is of no use to the server. The
        // stream stays half open, so the connection is not idle.
        if !self.ended {
            let body = left.to_vec();
            self.rest = Some(Rest { body, at: 0, pace });
        }
        Ok(())
    }
    /// How much of the body the server has room for, in one frame.
    fn room(&self) -> usize {
        self.stream.min(self.connection).clamp(0, FRAME as i64) as usize
    }
    fn part(&mut self, data: &[u8]) -> io::Result<usize> {
        let size = data.len().min(self.room());
        let mut out = Vec::with_capacity(size + 9);
        frame(&mut out, DATA, 0, self.id, &data[..size]);
        self.push(&out)?;
        self.idle = 0;
        self.stream -= size as i64;
        self.connection -= size as i64;
        Ok(size)
    }
    /// End the body.
    fn finish(&mut self) -> io::Result<()> {
        if !self.sent {
            let mut out = Vec::new();
            frame(&mut out, DATA, END, self.id, &[]);
            match self.push(&out) {
                // The reply is here, so only the connection is of no more use.
                Err(_) if self.ended => {}
                result => {
                    result?;
                    self.sent = true;
                }
            }
        }
        Ok(())
    }
    /// Send some of what is left of the body.
    fn feed(&mut self) {
        let Some(mut rest) = self.rest.take() else {
            return;
        };
        let data = &rest.body[rest.at..];
        // A server that takes no more of the body can still reply, and
        // without a reply, reading fails too.
        let Ok(n) = rest.pace.write(data, |data| self.part(data)) else {
            return;
        };
        rest.at += n;
        if rest.at < rest.body.len() {
            self.rest = Some(rest);
        } else {
            let _ = self.finish();
        }
    }

    /// Read up to the end of the next frame. After WouldBlock, another call
    /// goes on from there.
    fn arrive(&mut self) -> io::Result<Frame> {
        loop {
            let size = match self.raw[..] {
                [high, middle, low, ..] => u32::from_be_bytes([0, high, middle, low]) as usize,
                _ => 0,
            };
            let reason = if self.settled {
                "frame too large"
            } else {
                FOREIGN
            };
            ensure(size <= FRAME, reason)?;
            let whole = if self.raw.len() < 9 { 9 } else { 9 + size };
            let left = whole - self.raw.len();
            if left == 0 {
                return Frame::read(&mut &std::mem::take(&mut self.raw)[..]);
            }
            let mut part = Read::by_ref(&mut self.io).take(left as u64);
            if part.read_to_end(&mut self.raw)? < left {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
        }
    }
    /// Handle the next frame, or tell the server why this is the end. With
    /// `body`, a part of the body can go out. The result is false when it is
    /// the time for that: when nothing arrived, or when something did before
    /// and the stream took all it got. So a server that always has more to
    /// send still gets the body.
    fn step(&mut self, body: bool) -> io::Result<bool> {
        self.wait.set(match (body, self.turn) {
            (false, _) => Wait::Data,
            (true, false) => Wait::Idle,
            (true, true) => Wait::Written,
        });
        let next = self.arrive();
        self.wait.set(Wait::Data);
        self.turn = next.is_ok();
        let result = match next {
            Err(e) if body && e.kind() == io::ErrorKind::WouldBlock => return Ok(false),
            next => next.and_then(|next| self.receive(&next)),
        };
        if let Some(Fault::Protocol(reason)) = result.as_ref().err().and_then(Fault::of) {
            let mut out = Vec::new();
            let mut payload = vec![0; 7];
            payload.push(1);
            payload.extend(reason.as_bytes());
            frame(&mut out, GOAWAY, 0, 0, &payload);
            let _ = self.push(&out);
        }
        result.map(|()| true)
    }
    fn receive(&mut self, next: &Frame) -> io::Result<()> {
        let first = std::mem::replace(&mut self.settled, true);
        let settles = next.kind == SETTINGS && next.flags & END == 0;
        ensure(first || settles, FOREIGN)?;
        self.idle += 1;
        ensure(self.idle <= IDLE, "too many frames without a reply")?;
        // An earlier stream has ended, and what still comes for it means
        // nothing, except that its data and fields have to come before.
        let past = next.stream < self.id && next.stream % 2 == 1;
        if past && matches!(next.kind, RST_STREAM | WINDOW_UPDATE) {
            return Ok(());
        }
        let own = next.stream == self.id;
        let ours = own || !matches!(next.kind, DATA | HEADERS | RST_STREAM);
        ensure(ours, "a frame for an unknown stream")?;
        match next.kind {
            DATA => self.data(next)?,
            HEADERS => {
                let block = block(&mut self.io, next)?;
                let fields = self.hpack.decode(&block)?;
                self.fields(&fields, next.flags & END != 0)?;
            }
            RST_STREAM => {
                let code = <[u8; 4]>::try_from(&next.payload[..]);
                let code = code.map_err(|_| Fault::Protocol("invalid reset"))?;
                // Without a length, only the end of the stream shows that a body
                // is complete (section 8.1).
                let whole = self.replied && (self.bare || self.expected == Some(0));
                match u32::from_be_bytes(code) {
                    // The server wants no more of the body.
                    0 if whole => {
                        self.rest = None;
                        self.sent = true;
                        self.ended = true;
                    }
                    0 if self.expected.is_some() => return Err(io::ErrorKind::UnexpectedEof.into()),
                    7 if !self.replied => return Err(Fault::Refused(self.id).into()),
                    code => return Err(Fault::Stream(self.id, code).into()),
                }
            }
            SETTINGS => self.settings(next)?,
            PUSH_PROMISE => ensure(false, "a pushed reply")?,
            PING => {
                ensure(next.payload.len() == 8 && next.stream == 0, "invalid ping")?;
                if next.flags & END == 0 {
                    let mut out = Vec::new();
                    frame(&mut out, PING, END, 0, &next.payload);
                    self.push(&out)?;
                }
            }
            GOAWAY => {
                ensure(
                    next.payload.len() >= 8 && next.stream == 0,
                    "invalid goodbye",
                )?;
                let number = |at: usize| {
                    let bytes = &next.payload[at..at + 4];
                    bytes.iter().fold(0, |n, b| n << 8 | u32::from(*b))
                };
                // An open stream goes on, unless the server says otherwise.
                self.leaving = true;
                let fault = Fault::Stream(self.id, number(4));
                if number(0) & 0x7fff_ffff < self.id && !self.replied && !fault.older() {
                    return Err(Fault::Refused(self.id).into());
                }
                if number(0) & 0x7fff_ffff < self.id || number(4) != 0 {
                    return Err(fault.into());
                }
            }
            WINDOW_UPDATE => {
                let more = <[u8; 4]>::try_from(&next.payload[..]);
                let more = more.map_err(|_| Fault::Protocol("invalid window"))?;
                let more = i64::from(u32::from_be_bytes(more) & 0x7fff_ffff);
                let window = match next.stream {
                    0 => &mut self.connection,
                    id if id == self.id => &mut self.stream,
                    _ => return Err(Fault::Protocol("a frame for an unknown stream").into()),
                };
                *window += more;
                ensure(more > 0 && *window < 1 << 31, "invalid window")?;
            }
            CONTINUATION => ensure(false, "a stray header block")?,
            PRIORITY => ensure(next.payload.len() == 5, "invalid priority")?,
            // Section 4.1: unknown kinds mean nothing.
            _ => {}
        }
        Ok(())
    }
    fn data(&mut self, next: &Frame) -> Result<(), Fault> {
        ensure(self.replied && !self.ended, "a body out of place")?;
        let size = next.payload.len() as i64;
        self.credit = self.credit.map(|credit| credit - size);
        self.used = self.used.map(|used| used + size);
        let fits = self.credit.iter().all(|credit| *credit >= 0);
        ensure(fits, "the server exceeded the window")?;
        let content = next.content()?;
        if let Some(left) = &mut self.expected {
            let rest = left.checked_sub(content.len() as u64);
            *left = rest.ok_or(Fault::Protocol("a body of another length"))?;
        }
        if !content.is_empty() {
            self.idle = 0;
        }
        self.out.extend(content);
        self.end(next.flags & END != 0)
    }
    fn end(&mut self, ended: bool) -> Result<(), Fault> {
        self.ended = ended;
        let whole = self.expected.is_none_or(|left| left == 0);
        ensure(!ended || whole, "a body of another length")
    }
    fn settings(&mut self, next: &Frame) -> io::Result<()> {
        let bad = "invalid settings";
        ensure(next.stream == 0, bad)?;
        if next.flags & END != 0 {
            return Ok(ensure(next.payload.is_empty(), bad)?);
        }
        ensure(next.payload.len() % 6 == 0, bad)?;
        for entry in next.payload.chunks_exact(6) {
            let value = entry[2..].iter().fold(0, |n, b| n << 8 | i64::from(*b));
            match entry[1] {
                _ if entry[0] != 0 => {}
                2 => ensure(value == 0, bad)?,
                4 => {
                    // The change counts for the open stream too, which can
                    // leave it below zero (section 6.9.2).
                    self.stream += value - self.initial;
                    self.initial = value;
                    ensure(value < 1 << 31 && self.stream < 1 << 31, bad)?;
                }
                5 => ensure((1 << 14..1 << 24).contains(&value), bad)?,
                _ => {}
            }
        }
        let mut out = Vec::new();
        frame(&mut out, SETTINGS, END, 0, &[]);
        self.push(&out)
    }
    /// The fields of a reply, of an interim one, or of a trailer.
    fn fields(&mut self, fields: &[hpack::Field], ended: bool) -> Result<(), Fault> {
        ensure(!self.ended, "a header out of place")?;
        let legal = |(name, value): &hpack::Field| {
            crate::token(name)
                && !name.iter().any(u8::is_ascii_uppercase)
                && !value.iter().any(|b| b.is_ascii_control() && *b != 9)
        };
        if self.replied {
            // A trailer has nothing that a client here needs.
            ensure(ended && fields.iter().all(legal), "invalid trailer")?;
            return self.end(true);
        }
        let bad = "invalid header";
        let ((name, status), rest) = fields.split_first().ok_or(Fault::Protocol(bad))?;
        let digits = status.len() == 3 && status.iter().all(u8::is_ascii_digit);
        let real = matches!(status[..], [b'1'..=b'5', ..]) && status != b"101";
        ensure(name == b":status" && digits && real, bad)?;
        ensure(rest.iter().all(legal), bad)?;
        self.out.extend(b"HTTP/2 ");
        self.out.extend(status);
        self.out.extend(b" \r\n");
        let mut length = None;
        for (name, value) in rest {
            let value = value.trim_ascii();
            // These belong to HTTP/1.1 (section 8.2.2).
            ensure(name != b"transfer-encoding" && name != b"connection", bad)?;
            if name == b"content-length" {
                let number = std::str::from_utf8(value).ok().and_then(|n| n.parse().ok());
                ensure(value.iter().all(u8::is_ascii_digit), bad)?;
                ensure(
                    number.is_some() && length.is_none_or(|n| Some(n) == number),
                    bad,
                )?;
                length = number;
            }
            for part in [&name[..], b": ", value, b"\r\n"] {
                self.out.extend(part);
            }
        }
        self.out.extend(b"\r\n");
        if status.starts_with(b"1") {
            // No one reads these while the body goes out.
            ensure(self.out.len() <= INTERIM, "too many interim replies")?;
            return ensure(!ended, bad);
        }
        self.idle = 0;
        self.replied = true;
        self.bare |= status == b"304" || status == b"204";
        if !(self.bare || self.tunnel && status.starts_with(b"2")) {
            self.expected = length;
        }
        self.end(ended)
    }
}
impl<S: Read + Write> Read for Exchange<S> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        while self.at == self.out.len() && !buf.is_empty() {
            self.out.clear();
            self.at = 0;
            if self.ended {
                return Ok(0);
            }
            let mut out = Vec::new();
            for (at, stream) in [0, self.id].into_iter().enumerate() {
                if self.used[at] >= WINDOW / 2 {
                    let used = std::mem::take(&mut self.used[at]);
                    frame(
                        &mut out,
                        WINDOW_UPDATE,
                        0,
                        stream,
                        &(used as u32).to_be_bytes(),
                    );
                    self.credit[at] += used;
                }
            }
            if !out.is_empty() {
                self.push(&out)?;
            }
            // The reply and the body take turns, as a server can stop reading
            // until someone takes its reply.
            if !self.step(self.rest.is_some() && self.room() > 0)? {
                self.feed();
            }
        }
        let n = (&self.out[self.at..]).read(buf)?;
        self.at += n;
        Ok(n)
    }
}

/// A tunnel through a proxy that speaks HTTP/2: the two sides of one stream
/// (section 8.5).
pub struct Tunnel<S: Read> {
    input: BufReader<Exchange<S>>,
    /// Why no more can go out. A server can reply before it has all, so what
    /// arrived is still there to read, and the error comes after it.
    lost: Option<io::Error>,
}
impl<S: Read + Write> Tunnel<S> {
    /// Ask for a tunnel with a CONNECT request of HTTP/1.1. The header of the
    /// reply goes to `head`, and the tunnel is open if its status is a success.
    pub fn open(stream: S, request: &[u8], head: &mut Vec<u8>) -> io::Result<(Self, Response)> {
        let mut exchange = Exchange::new(stream, Rc::default());
        exchange.ask(request, true, true)?;
        let mut input = BufReader::new(exchange);
        let reply = Response::read_two(&mut input, true, head)?;
        Ok((Self { input, lost: None }, reply))
    }
    fn pass(&mut self, data: &[u8]) -> io::Result<usize> {
        let exchange = self.input.get_mut();
        while !data.is_empty() && !exchange.ended && exchange.room() == 0 {
            exchange.step(false)?;
        }
        if exchange.ended {
            return Ok(data.len());
        }
        exchange.part(data)
    }
}
impl<S: Read + Write> Read for Tunnel<S> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let exchange = self.input.get_ref();
        let empty = self.input.buffer().is_empty() && exchange.at == exchange.out.len();
        match self.lost.take_if(|_| empty) {
            Some(error) => Err(error),
            None => self.input.read(buf),
        }
    }
}
impl<S: Read + Write> Write for Tunnel<S> {
    /// Bytes that the other side does not take any more go nowhere, and the
    /// next read tells why.
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if self.lost.is_some() {
            return Ok(data.len());
        }
        self.pass(data).or_else(|error| {
            self.lost = Some(error);
            Ok(data.len())
        })
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
