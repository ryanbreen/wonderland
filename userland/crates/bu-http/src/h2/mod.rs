//! Requests and replies over HTTP/2 (RFC 9113), many at a time over one
//! connection. The caller writes the request of HTTP/1.1 and reads a reply that
//! looks like one of HTTP/1.1, so the rest of a client needs only one form.
//! Everything that a server sizes or repeats has a limit here.
pub mod hpack;
pub mod parting;
pub mod server;
#[cfg(test)]
mod tests;

use crate::Response;
use hpack::Decoder;
use std::{
    borrow::Cow,
    collections::BTreeMap,
    fmt,
    io::{self, BufReader, Read, Write},
};

/// What a client sends first (section 3.4).
pub const PREFACE: &[u8] = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n";
/// The largest payload of a frame, which neither side can raise here.
pub const FRAME: usize = 16384;
/// What the server may send ahead of the reader of a stream, and what may be on
/// its way for all of them.
const WINDOW: i64 = 10 << 20;
/// The window that each side starts with (section 6.9.2).
pub const FIRST_WINDOW: i64 = 65535;
/// The most bytes of interim replies before the reply.
const INTERIM: usize = 65536;
/// Frames in a row that do not move the reply along, such as pings.
const IDLE: usize = 1000;

pub const DATA: u8 = 0;
pub const HEADERS: u8 = 1;
const PRIORITY: u8 = 2;
pub const RST_STREAM: u8 = 3;
pub const SETTINGS: u8 = 4;
pub const PUSH_PROMISE: u8 = 5;
pub const PING: u8 = 6;
pub const GOAWAY: u8 = 7;
pub const WINDOW_UPDATE: u8 = 8;
pub const CONTINUATION: u8 = 9;
/// RFC 9218 section 7.1.
pub const PRIORITY_UPDATE: u8 = 16;

/// The flag that ends a stream, and the same bit as an acknowledgment.
pub const END: u8 = 1;
pub const END_HEADERS: u8 = 4;
pub const PADDED: u8 = 8;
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
        content(self.kind, self.flags, &self.payload)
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

/// What a stream has for its reader.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Got {
    /// Some bytes, which are now in the buffer.
    Bytes,
    /// Nothing yet.
    Nothing,
    End,
}

/// The most streams at a time, if the server allows as many.
pub const STREAMS: u32 = 100;

/// A request and its reply.
struct Stream {
    /// What this side may still send.
    room: i64,
    /// What the server may still send, and what arrived since it last heard of
    /// that.
    credit: i64,
    used: i64,
    /// Each side is done with the stream.
    sent: bool,
    ended: bool,
    /// Some of the reply arrived, and its header did.
    begun: bool,
    replied: bool,
    /// The reply has no body, whatever length it gives.
    bare: bool,
    /// The request is for a tunnel, so success has no length.
    tunnel: bool,
    /// The bytes that content-length still promises.
    expected: Option<u64>,
    /// The bytes of interim replies.
    interim: usize,
    /// The reply, as far as no one took it. It looks like one of HTTP/1.1.
    out: Vec<u8>,
    trailer: Vec<u8>,
    fault: Option<Lost>,
}
/// Why a stream is over before its end.
#[derive(Clone, Copy)]
enum Lost {
    Fault(Fault),
    /// The body has less than its header promised.
    Cut,
}
impl From<Lost> for io::Error {
    fn from(lost: Lost) -> Self {
        match lost {
            Lost::Fault(fault) => fault.into(),
            Lost::Cut => io::ErrorKind::UnexpectedEof.into(),
        }
    }
}
impl Stream {
    fn new(room: i64, sent: bool) -> Self {
        Self {
            room,
            credit: WINDOW,
            used: 0,
            sent,
            ended: false,
            begun: false,
            replied: false,
            bare: false,
            tunnel: false,
            expected: None,
            interim: 0,
            out: Vec::new(),
            trailer: Vec::new(),
            fault: None,
        }
    }
    fn over(&self) -> bool {
        self.ended || self.fault.is_some()
    }
    fn data(&mut self, content: &[u8], ended: bool) -> Result<(), Fault> {
        ensure(self.replied, "a body out of place")?;
        if let Some(left) = &mut self.expected {
            let rest = left.checked_sub(content.len() as u64);
            *left = rest.ok_or(Fault::Protocol("a body of another length"))?;
        }
        self.out.extend(content);
        self.end(ended)
    }
    fn end(&mut self, ended: bool) -> Result<(), Fault> {
        let whole = self.expected.is_none_or(|left| left == 0);
        ensure(!ended || whole, "a body of another length")?;
        self.ended = ended;
        Ok(())
    }
    /// The fields of a reply, of an interim one, or of a trailer.
    fn fields(&mut self, fields: &[hpack::Field], ended: bool) -> Result<(), Fault> {
        if self.replied {
            let trailer = crate::fields::trailer(fields).filter(|_| ended);
            self.trailer = trailer.ok_or(Fault::Protocol("invalid trailer"))?;
            return self.end(true);
        }
        let bad = "invalid header";
        let before = self.out.len();
        let head = crate::fields::reply(&mut self.out, "2", fields);
        let head = head.ok_or(Fault::Protocol(bad))?;
        if head.interim() {
            // No one reads these while the body goes out.
            self.interim += self.out.len() - before;
            ensure(self.interim <= INTERIM, "too many interim replies")?;
            return ensure(!ended, bad);
        }
        self.replied = true;
        self.bare |= head.bare();
        if !(self.bare || self.tunnel && head.status.starts_with(b"2")) {
            self.expected = head.length;
        }
        self.end(ended)
    }
    /// The server ends the stream with this code.
    fn reset(&mut self, id: u32, code: u32) {
        // Without a length, only the end of the stream shows that a body is
        // complete (section 8.1).
        let whole = self.replied && (self.bare || self.expected == Some(0));
        self.sent = true;
        self.fault = Some(match code {
            // The server wants no more of the body.
            0 if whole => {
                self.ended = true;
                return;
            }
            0 if self.expected.is_some() => Lost::Cut,
            7 if !self.replied => Lost::Fault(Fault::Refused(id)),
            code => Lost::Fault(Fault::Stream(id, code)),
        });
    }
}

/// The payload of DATA or HEADERS without its padding and priority.
fn content(kind: u8, flags: u8, mut rest: &[u8]) -> Result<&[u8], Fault> {
    let bad = Fault::Protocol("invalid padding");
    let mut padding = 0;
    if flags & PADDED != 0 {
        let (&size, tail) = rest.split_first().ok_or(bad)?;
        padding = usize::from(size);
        rest = tail;
    }
    if kind == HEADERS && flags & PRIORITIZED != 0 {
        rest = rest.get(5..).ok_or(bad)?;
    }
    let end = rest.len().checked_sub(padding).ok_or(bad)?;
    Ok(&rest[..end])
}

/// The head of a frame.
#[derive(Clone, Copy)]
struct Head {
    size: usize,
    kind: u8,
    flags: u8,
    stream: u32,
}
/// A header block whose end is still to come.
struct Block {
    stream: u32,
    end: bool,
    bytes: Vec<u8>,
    frames: usize,
}

/// A connection that carries many requests at a time, each with a stream of its
/// own. Nothing here waits, unless the stream below does: `turn` takes what
/// arrived, and `flush` sends what this side has to say.
///
/// A fault of one reply ends that stream alone, and one of the connection is
/// the error of `turn`. The replies that arrived before it are still there.
pub struct Mux<S> {
    io: S,
    /// What arrived, from `at` to `end`.
    input: Vec<u8>,
    at: usize,
    end: usize,
    /// Something is there that no turn told about.
    fresh: bool,
    /// The frames that wait for the next flush.
    out: Vec<u8>,
    hpack: Decoder,
    block: Option<Block>,
    streams: BTreeMap<u32, Stream>,
    /// The number of the last stream.
    last: u32,
    /// What this side may still send on the connection, and the window that
    /// the server gives to a new stream.
    room: i64,
    initial: i64,
    /// What the server may still send on the connection, and what arrived since
    /// it last heard of that.
    credit: i64,
    used: i64,
    settled: bool,
    /// The most streams that the server allows at a time.
    most: u32,
    /// The server takes no more streams.
    leaving: bool,
    /// Some frames could not go out, so no later ones can either.
    broken: Option<io::ErrorKind>,
    /// Frames in a row that moved no reply along.
    idle: usize,
}
impl<S: Read + Write> Mux<S> {
    /// Start a connection, which takes requests with `ask`.
    pub fn new(io: S) -> Self {
        Self {
            io,
            input: Vec::new(),
            at: 0,
            end: 0,
            fresh: false,
            out: opening(),
            hpack: Decoder::default(),
            block: None,
            streams: BTreeMap::new(),
            last: 0,
            room: FIRST_WINDOW,
            initial: FIRST_WINDOW,
            credit: WINDOW,
            used: 0,
            settled: false,
            most: STREAMS,
            leaving: false,
            broken: None,
            idle: 0,
        }
    }
    /// Go on after the server agreed to an Upgrade, with what arrived since
    /// then. It has the request, which is the first stream.
    pub fn upgraded(io: S, input: &[u8], head: bool) -> Self {
        let mut new = Self::new(io);
        new.input = input.to_vec();
        new.input.resize(INPUT.max(input.len()), 0);
        (new.end, new.fresh) = (input.len(), true);
        new.last = 1;
        let mut first = Stream::new(new.initial, true);
        first.bare = head;
        new.streams.insert(1, first);
        new
    }
    /// What carries the bytes.
    pub fn below(&mut self) -> &mut S {
        &mut self.io
    }
    /// Whether the server said how many streams it takes.
    pub fn settled(&self) -> bool {
        self.settled
    }
    /// Whether the server takes more requests, now or later.
    pub fn lasts(&self) -> bool {
        !self.leaving && self.broken.is_none() && self.last < u32::MAX / 4
    }
    /// Whether another request can go out now.
    pub fn open(&self) -> bool {
        self.lasts() && self.streams.len() < self.most()
    }
    /// The most streams at a time.
    pub fn most(&self) -> usize {
        self.most.min(STREAMS) as usize
    }
    /// Open no more streams, as this side has a reason not to.
    pub fn retire(&mut self) {
        self.leaving = true;
    }
    /// Begin a stream with the header of a request. `body` tells whether a body
    /// follows, and `tell` hears the number of the stream.
    pub fn ask(
        &mut self,
        request: &[u8],
        secure: bool,
        body: bool,
        tell: impl FnOnce(u32),
    ) -> io::Result<u32> {
        let bad = || io::Error::from(io::ErrorKind::InvalidInput);
        if !self.open() {
            return Err(bad());
        }
        let block = translate(request, secure).ok_or_else(bad)?;
        // The numbers of a client are odd.
        let id = (self.last + 1) | 1;
        self.last = id;
        tell(id);
        headers(&mut self.out, id, &block, !body);
        let mut stream = Stream::new(self.initial, !body);
        stream.bare = request.starts_with(b"HEAD ");
        stream.tunnel = request.starts_with(b"CONNECT ");
        self.streams.insert(id, stream);
        self.idle = 0;
        Ok(id)
    }
    /// How much of its body a stream can send now. None says that the server
    /// wants no more of it.
    pub fn room(&self, id: u32) -> Option<usize> {
        let stream = self.streams.get(&id).filter(|stream| !stream.sent)?;
        Some(stream.room.min(self.room).max(0) as usize)
    }
    /// Send a part of a body, which has room.
    pub fn part(&mut self, id: u32, data: &[u8]) {
        let Some(stream) = self.streams.get_mut(&id) else {
            return;
        };
        stream.room -= data.len() as i64;
        self.room -= data.len() as i64;
        self.idle = 0;
        self.out.reserve(data.len() + 9 * (data.len() / FRAME + 1));
        for part in data.chunks(FRAME) {
            frame(&mut self.out, DATA, 0, id, part);
        }
    }
    /// End a body.
    pub fn finish(&mut self, id: u32) {
        let open = self.streams.get_mut(&id).filter(|stream| !stream.sent);
        if let Some(stream) = open {
            stream.sent = true;
            frame(&mut self.out, DATA, END, id, &[]);
        }
    }
    /// Send all that waits. A failure is the end of the connection, which `turn`
    /// tells too, once it took what the server said before.
    pub fn flush(&mut self) -> io::Result<()> {
        if self.out.is_empty() {
            return Ok(());
        }
        let result = match self.broken {
            Some(kind) => Err(kind.into()),
            None => self.io.write_all(&self.out).and_then(|()| self.io.flush()),
        };
        self.out.clear();
        self.broken = result.as_ref().err().map(io::Error::kind);
        result
    }

    /// Whether `read` has something to tell about a stream.
    pub fn ready(&self, id: u32) -> bool {
        let stream = self.streams.get(&id);
        stream.is_none_or(|stream| !stream.out.is_empty() || stream.over())
    }
    /// Whether a reply is complete, and all of it was read.
    pub fn done(&self, id: u32) -> bool {
        let stream = self.streams.get(&id);
        stream.is_none_or(|s| s.ended && s.fault.is_none() && s.out.is_empty())
    }
    /// Whether some of the reply arrived, and whether its header is complete.
    pub fn heard(&self, id: u32) -> (bool, bool) {
        let stream = self.streams.get(&id);
        stream.map_or((true, true), |stream| (stream.begun, stream.replied))
    }
    /// Take the reply of a stream as far as it is there. `out` is empty, and
    /// its memory is for the next part.
    pub fn read(&mut self, id: u32, out: &mut Vec<u8>) -> io::Result<Got> {
        let Some(stream) = self.streams.get_mut(&id) else {
            return Ok(Got::End);
        };
        if stream.out.is_empty() {
            return match stream.fault {
                Some(lost) => Err(lost.into()),
                None if stream.ended => Ok(Got::End),
                None => Ok(Got::Nothing),
            };
        }
        std::mem::swap(out, &mut stream.out);
        // Let more come when half of the window was read.
        if stream.used >= WINDOW / 2 && !stream.over() {
            let used = std::mem::take(&mut stream.used);
            stream.credit += used;
            grant(&mut self.out, id, used);
        }
        Ok(Got::Bytes)
    }
    /// How many bytes of all replies wait for `read`.
    pub fn unread(&self) -> usize {
        self.streams.values().map(|stream| stream.out.len()).sum()
    }
    /// The fields after the body of a reply, each with its line end.
    pub fn trailer(&mut self, id: u32) -> Vec<u8> {
        let stream = self.streams.get_mut(&id);
        stream.map_or_else(Vec::new, |stream| std::mem::take(&mut stream.trailer))
    }
    /// Forget a stream. A server that is not done with it hears about that.
    pub fn leave(&mut self, id: u32) {
        let Some(stream) = self.streams.remove(&id) else {
            return;
        };
        if !(stream.sent && stream.over()) {
            const CANCEL: [u8; 4] = [0, 0, 0, 8];
            frame(&mut self.out, RST_STREAM, 0, id, &CANCEL);
        }
    }

    /// Read once from the stream below, and take every frame that is complete.
    /// The result tells whether anything arrived.
    pub fn turn(&mut self) -> io::Result<bool> {
        // An answer to the server goes out before its next word is there.
        if self.broken.is_none() {
            self.flush()?;
        }
        let result = self.arrive().and_then(|more| {
            self.frames()?;
            match self.broken {
                Some(kind) if !more => Err(kind.into()),
                _ => Ok(more),
            }
        });
        if let Some(Fault::Protocol(reason)) = result.as_ref().err().and_then(Fault::of) {
            let mut payload = vec![0; 7];
            payload.push(1);
            payload.extend(reason.as_bytes());
            frame(&mut self.out, GOAWAY, 0, 0, &payload);
        }
        // What the server said before counts, whatever becomes of this.
        let _ = self.flush();
        result
    }
    fn arrive(&mut self) -> io::Result<bool> {
        if std::mem::take(&mut self.fresh) {
            return Ok(true);
        }
        if self.input.is_empty() {
            self.input.resize(INPUT, 0);
        }
        if self.at == self.end {
            (self.at, self.end) = (0, 0);
        } else if self.input.len() - self.end < FRAME + 9 {
            self.input.copy_within(self.at..self.end, 0);
            (self.at, self.end) = (0, self.end - self.at);
        }
        match self.io.read(&mut self.input[self.end..]) {
            Ok(0) => Err(io::ErrorKind::UnexpectedEof.into()),
            Ok(count) => {
                self.end += count;
                Ok(true)
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(false),
            Err(e) => Err(e),
        }
    }
    fn frames(&mut self) -> io::Result<()> {
        let input = std::mem::take(&mut self.input);
        let mut result = Ok(());
        while result.is_ok() {
            let next = match self.next(&input[self.at..self.end]) {
                Ok(Some(next)) => next,
                Ok(None) => break,
                Err(fault) => {
                    result = Err(fault.into());
                    break;
                }
            };
            let from = self.at + 9;
            self.at = from + next.size;
            result = self.receive(next, &input[from..self.at]);
        }
        self.input = input;
        result
    }
    /// The head of the next frame, if all of the frame is there.
    fn next(&self, input: &[u8]) -> Result<Option<Head>, Fault> {
        let &[high, middle, low, kind, ref rest @ ..] = input else {
            return Ok(None);
        };
        let size = u32::from_be_bytes([0, high, middle, low]) as usize;
        let reason = if self.settled {
            "frame too large"
        } else {
            FOREIGN
        };
        ensure(size <= FRAME, reason)?;
        let &[flags, a, b, c, d, ref rest @ ..] = rest else {
            return Ok(None);
        };
        Ok((rest.len() >= size).then_some(Head {
            size,
            kind,
            flags,
            stream: u32::from_be_bytes([a & 127, b, c, d]),
        }))
    }
    fn receive(&mut self, next: Head, payload: &[u8]) -> io::Result<()> {
        let Head {
            kind,
            flags,
            stream: id,
            ..
        } = next;
        let first = !std::mem::replace(&mut self.settled, true);
        let settles = kind == SETTINGS && flags & END == 0;
        ensure(!first || settles, FOREIGN)?;
        self.idle += 1;
        ensure(self.idle <= IDLE, "too many frames without a reply")?;
        if let Some(block) = &mut self.block {
            let follows = kind == CONTINUATION && id == block.stream;
            ensure(follows, "a header block was interrupted")?;
            block.frames += 1;
            let size = block.bytes.len() + payload.len();
            let fits = size <= hpack::LIST && block.frames <= IDLE;
            ensure(fits, "header fields too large")?;
            block.bytes.extend(payload);
            if flags & END_HEADERS != 0 {
                return self.header();
            }
            return Ok(());
        }
        // An earlier stream has ended, and what still comes for it means
        // nothing, except that its data and fields count for the connection.
        let known = id <= self.last && id % 2 == 1;
        let ours = known || !matches!(kind, DATA | HEADERS | RST_STREAM);
        ensure(ours, "a frame for an unknown stream")?;
        match kind {
            DATA => self.data(id, flags, payload)?,
            HEADERS => {
                self.block = Some(Block {
                    stream: id,
                    end: flags & END != 0,
                    bytes: content(kind, flags, payload)?.to_vec(),
                    frames: 0,
                });
                if let Some(stream) = self.streams.get_mut(&id) {
                    stream.begun = true;
                }
                if flags & END_HEADERS != 0 {
                    return self.header();
                }
            }
            RST_STREAM => {
                let code = <[u8; 4]>::try_from(payload);
                let code = code.map_err(|_| Fault::Protocol("invalid reset"))?;
                let code = u32::from_be_bytes(code);
                if let Some(stream) = self.streams.get_mut(&id) {
                    if !stream.over() {
                        stream.reset(id, code);
                    } else if !stream.sent {
                        // The reply is there, but the body does not arrive.
                        stream.sent = true;
                        let failed = code != 0 && stream.fault.is_none();
                        if failed {
                            stream.fault = Some(Lost::Fault(Fault::Stream(id, code)));
                        }
                    }
                }
            }
            SETTINGS => self.settings(id, flags, payload)?,
            PUSH_PROMISE => ensure(false, "a pushed reply")?,
            PING => {
                ensure(payload.len() == 8 && id == 0, "invalid ping")?;
                if flags & END == 0 {
                    frame(&mut self.out, PING, END, 0, payload);
                }
            }
            GOAWAY => {
                ensure(payload.len() >= 8 && id == 0, "invalid goodbye")?;
                let number = |at: usize| {
                    let bytes = &payload[at..at + 4];
                    bytes.iter().fold(0, |n, b| n << 8 | u32::from(*b))
                };
                self.leaving = true;
                self.goodbye(number(0) & 0x7fff_ffff, number(4));
            }
            WINDOW_UPDATE => {
                let more = <[u8; 4]>::try_from(payload);
                let more = more.map_err(|_| Fault::Protocol("invalid window"))?;
                let more = i64::from(u32::from_be_bytes(more) & 0x7fff_ffff);
                let bad = "invalid window";
                if id == 0 {
                    self.room += more;
                    ensure(more > 0 && self.room < 1 << 31, bad)?;
                    return Ok(());
                }
                ensure(known, "a frame for an unknown stream")?;
                if let Some(stream) = self.streams.get_mut(&id) {
                    stream.room += more;
                    let good = ensure(more > 0 && stream.room < 1 << 31, bad);
                    self.judge(id, good);
                }
            }
            CONTINUATION => ensure(false, "a stray header block")?,
            PRIORITY => ensure(payload.len() == 5, "invalid priority")?,
            // Section 4.1: unknown kinds mean nothing.
            _ => {}
        }
        Ok(())
    }
    /// End a stream whose reply breaks a rule, and tell the server.
    fn judge(&mut self, id: u32, result: Result<(), Fault>) {
        let (Err(fault), Some(stream)) = (result, self.streams.get_mut(&id)) else {
            return;
        };
        if !stream.over() {
            stream.sent = true;
            stream.fault = Some(Lost::Fault(fault));
            const PROTOCOL: [u8; 4] = [0, 0, 0, 1];
            frame(&mut self.out, RST_STREAM, 0, id, &PROTOCOL);
        }
    }
    /// The server leaves, after the stream with this number.
    fn goodbye(&mut self, last: u32, code: u32) {
        // The streams up to that one go on, whatever the code is: the server may
        // have done what they ask, so no other try can take their place (section
        // 6.8).
        let later = self.streams.range_mut(last.saturating_add(1)..);
        for (&id, stream) in later.filter(|(_, s)| !s.over()) {
            let fault = Fault::Stream(id, code);
            let refused = !stream.replied && !fault.older();
            let fault = if refused { Fault::Refused(id) } else { fault };
            (stream.sent, stream.fault) = (true, Some(Lost::Fault(fault)));
        }
    }
    fn data(&mut self, id: u32, flags: u8, payload: &[u8]) -> Result<(), Fault> {
        let size = payload.len() as i64;
        self.credit -= size;
        self.used += size;
        ensure(self.credit >= 0, "the server exceeded the window")?;
        // The connection's window is for what is on its way. What waits for a
        // reader has the window of its stream.
        if self.used >= WINDOW / 2 {
            let used = std::mem::take(&mut self.used);
            self.credit += used;
            grant(&mut self.out, 0, used);
        }
        let content = content(DATA, flags, payload)?;
        if !content.is_empty() {
            self.idle = 0;
        }
        let Some(stream) = self.streams.get_mut(&id).filter(|s| s.fault.is_none()) else {
            return Ok(());
        };
        stream.credit -= size;
        stream.used += size;
        let good = ensure(stream.credit >= 0, "the server exceeded the window")
            .and_then(|()| ensure(!stream.ended, "a body out of place"))
            .and_then(|()| stream.data(content, flags & END != 0));
        self.judge(id, good);
        Ok(())
    }
    /// Take a header block that is complete.
    fn header(&mut self) -> io::Result<()> {
        let Some(block) = self.block.take() else {
            return Ok(());
        };
        let fields = self.hpack.decode(&block.bytes)?;
        let id = block.stream;
        let Some(stream) = self.streams.get_mut(&id).filter(|s| s.fault.is_none()) else {
            return Ok(());
        };
        let before = stream.replied;
        let good = ensure(!stream.ended, "a header out of place")
            .and_then(|()| stream.fields(&fields, block.end));
        if stream.replied && !before {
            self.idle = 0;
        }
        self.judge(id, good);
        Ok(())
    }
    fn settings(&mut self, id: u32, flags: u8, payload: &[u8]) -> Result<(), Fault> {
        let bad = "invalid settings";
        ensure(id == 0, bad)?;
        if flags & END != 0 {
            return ensure(payload.is_empty(), bad);
        }
        ensure(payload.len() % 6 == 0, bad)?;
        for entry in payload.chunks_exact(6) {
            let value = entry[2..].iter().fold(0, |n, b| n << 8 | i64::from(*b));
            match entry[1] {
                _ if entry[0] != 0 => {}
                2 => ensure(value == 0, bad)?,
                3 => self.most = value as u32,
                4 => {
                    ensure(value < 1 << 31, bad)?;
                    // The change counts for the open streams too, which can
                    // leave them below zero (section 6.9.2).
                    for stream in self.streams.values_mut() {
                        stream.room += value - self.initial;
                        ensure(stream.room < 1 << 31, bad)?;
                    }
                    self.initial = value;
                }
                5 => ensure((1 << 14..1 << 24).contains(&value), bad)?,
                _ => {}
            }
        }
        frame(&mut self.out, SETTINGS, END, 0, &[]);
        Ok(())
    }
}
/// Room for some frames, so that a server which sends many at once needs few
/// reads.
const INPUT: usize = 8 * (FRAME + 9);
fn grant(out: &mut Vec<u8>, id: u32, more: i64) {
    frame(out, WINDOW_UPDATE, 0, id, &(more as u32).to_be_bytes());
}

/// A tunnel through a proxy that speaks HTTP/2: the two sides of one stream
/// (section 8.5).
pub struct Tunnel<S> {
    mux: Mux<S>,
    id: u32,
    input: Vec<u8>,
    at: usize,
    /// What waits for the proxy's window, when the stream below does not wait, or when something
    /// arrived that the user of the tunnel has to see first.
    queue: Vec<u8>,
    /// Why no more can go out. A server can reply before it has all, so what
    /// arrived is still there to read, and the error comes after it.
    lost: Option<io::Error>,
}
impl<S: Read + Write> Tunnel<S> {
    /// Ask for a tunnel with a CONNECT request of HTTP/1.1. The header of the
    /// reply goes to `head`, and the tunnel is open if its status is a success.
    pub fn open(stream: S, request: &[u8], head: &mut Vec<u8>) -> io::Result<(Self, Response)> {
        let mut mux = Mux::new(stream);
        let id = mux.ask(request, true, true, |_| ())?;
        let mut new = Self {
            mux,
            id,
            input: Vec::new(),
            at: 0,
            queue: Vec::new(),
            lost: None,
        };
        let mut input = BufReader::new(&mut new);
        let reply = Response::read_two(&mut input, true, head)?;
        // What follows the header is for whoever uses the tunnel.
        let rest = input.buffer().to_vec();
        new.at -= rest.len();
        Ok((new, reply))
    }
    /// What carries the bytes.
    pub fn below(&mut self) -> &mut S {
        self.mux.below()
    }
    /// Whether something arrived that no one has read.
    pub fn holds(&self) -> bool {
        self.at < self.input.len() || self.mux.ready(self.id)
    }
    /// Send what waits, as far as there is room, and tell whether some still
    /// does.
    pub fn waits(&mut self) -> bool {
        let room = self.mux.room(self.id);
        // Bytes that the other side does not take any more go nowhere.
        let size = room.map_or(self.queue.len(), |room| room.min(self.queue.len()));
        if size > 0 {
            if room.is_some() {
                self.mux.part(self.id, &self.queue[..size]);
            }
            self.queue.drain(..size);
            if let Err(error) = self.mux.flush() {
                self.lost.get_or_insert(error);
                self.queue.clear();
            }
        }
        !self.queue.is_empty()
    }
}
impl<S: Read + Write> Read for Tunnel<S> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        while self.at == self.input.len() && !buf.is_empty() {
            self.at = 0;
            self.input.clear();
            match self.mux.read(self.id, &mut self.input)? {
                Got::Bytes => break,
                Got::End => return Ok(0),
                Got::Nothing => {}
            }
            if let Some(error) = self.lost.take() {
                return Err(error);
            }
            self.waits();
            if !self.mux.turn()? && !self.mux.ready(self.id) {
                return Err(io::ErrorKind::WouldBlock.into());
            }
        }
        let n = (&self.input[self.at..]).read(buf)?;
        self.at += n;
        Ok(n)
    }
}
impl<S: Read + Write> Write for Tunnel<S> {
    /// Bytes that the other side does not take any more go nowhere, and the
    /// next read tells why.
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        while !data.is_empty() && self.lost.is_none() {
            let waits = self.waits();
            let room = match self.mux.room(self.id) {
                Some(room) if !waits => room,
                Some(_) => 0,
                None => break,
            };
            if room > 0 {
                let size = room.min(data.len());
                self.mux.part(self.id, &data[..size]);
                self.lost = self.mux.flush().err();
                return Ok(if self.lost.is_some() {
                    data.len()
                } else {
                    size
                });
            }
            // The proxy can wait for the reader of what it sent. More than this would only pile up.
            const MOST: usize = 1 << 17;
            if self.holds() && self.queue.len() < MOST {
                self.queue.extend(data);
                break;
            }
            match self.mux.turn() {
                Ok(true) => {}
                Ok(false) => {
                    self.queue.extend(data);
                    break;
                }
                Err(error) => self.lost = Some(error),
            }
        }
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
