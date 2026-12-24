//! Requests and replies over HTTP/3 (RFC 9114), one after the other. As with
//! HTTP/2 in bu-http, the caller writes the request of HTTP/1.1 and reads a
//! reply that looks like one of HTTP/1.1. Everything that a server sizes or
//! repeats has a limit here.
mod qpack;
#[cfg(any(test, feature = "fixture"))]
pub mod server;
#[cfg(test)]
mod tests;

use bu_http::fields::{self, Field, LIST};
use bu_http::Pace;
use bu_quic::{put, Endpoint, Input, Read as Part, Wire};
use bu_tls::quic::Settled;
use std::io::{self, Read};
use std::time::{Duration, Instant};

/// The protocol's name in a TLS handshake.
pub const NAME: &[u8] = b"h3";

/// The codes of section 8.1, and of RFC 9204 section 6.
pub mod code {
    pub const NO_ERROR: u64 = 0x100;
    pub const STREAM_CREATION: u64 = 0x103;
    pub const CLOSED_CRITICAL: u64 = 0x104;
    pub const FRAME_UNEXPECTED: u64 = 0x105;
    pub const FRAME: u64 = 0x106;
    pub const EXCESSIVE: u64 = 0x107;
    pub const ID: u64 = 0x108;
    pub const SETTINGS: u64 = 0x109;
    pub const MISSING_SETTINGS: u64 = 0x10a;
    pub const REJECTED: u64 = 0x10b;
    pub const CANCELED: u64 = 0x10c;
    pub const MESSAGE: u64 = 0x10e;
    pub const VERSION_FALLBACK: u64 = 0x110;
    pub const QPACK_DECOMPRESSION: u64 = 0x200;
    pub const QPACK_ENCODER: u64 = 0x201;
}
/// The kinds of frames of section 7.2, and of streams of section 6.2.
const DATA: u64 = 0;
const HEADERS: u64 = 1;
const CANCEL_PUSH: u64 = 3;
const SETTINGS: u64 = 4;
const PUSH_PROMISE: u64 = 5;
const GOAWAY: u64 = 7;
const MAX_PUSH_ID: u64 = 13;
const CONTROL: u64 = 0;
const PUSH: u64 = 1;
const ENCODER: u64 = 2;
const DECODER: u64 = 3;

/// The most bytes of interim replies before the reply.
const INTERIM: usize = 65536;
/// Frames in a row that do not move the reply along.
const IDLE: usize = 1000;

/// Why an exchange failed. It is inside the `io::Error`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fault {
    /// The server ended this stream with this code.
    Stream(u64, u64),
    /// The server says that it did nothing with this stream, so the request can
    /// go out again (section 4.1.1).
    Refused(u64),
    /// The body has less than the server promised.
    Cut,
    /// The server broke a rule or one of the limits, and the code to say so.
    Protocol(u64, &'static str),
}
impl Fault {
    /// Whether the server wants the request over HTTP/1.1.
    pub fn older(self) -> bool {
        matches!(self, Self::Stream(_, code::VERSION_FALLBACK))
    }
    /// The fault behind an error, if one of these caused it.
    pub fn of(error: &io::Error) -> Option<Self> {
        error.get_ref()?.downcast_ref().copied()
    }
}
impl std::fmt::Display for Fault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Stream(id, code) => {
                write!(f, "HTTP/3 stream {id} reset by server (error {code:#x})")
            }
            Self::Refused(id) => write!(f, "HTTP/3 stream {id} was refused"),
            Self::Cut => f.write_str("the reply is not complete"),
            Self::Protocol(_, reason) => write!(f, "HTTP/3: {reason}"),
        }
    }
}
impl std::error::Error for Fault {}
impl From<Fault> for io::Error {
    fn from(fault: Fault) -> Self {
        let kind = match fault {
            Fault::Cut => io::ErrorKind::UnexpectedEof,
            _ => io::ErrorKind::InvalidData,
        };
        Self::new(kind, fault)
    }
}
fn ensure(ok: bool, code: u64, reason: &'static str) -> Result<(), Fault> {
    if ok {
        Ok(())
    } else {
        Err(Fault::Protocol(code, reason))
    }
}

/// Append a frame.
pub fn frame(out: &mut Vec<u8>, kind: u64, payload: &[u8]) {
    put(out, kind);
    put(out, payload.len() as u64);
    out.extend(payload);
}
/// This side's settings (section 7.2.4.1, and RFC 9204 section 5).
fn settings() -> Vec<u8> {
    let mut out = Vec::new();
    for (id, value) in [(1, qpack::CAPACITY), (6, LIST as u64), (7, qpack::BLOCKED)] {
        put(&mut out, id);
        put(&mut out, value);
    }
    out
}

/// Bytes of a stream that no one took yet.
#[derive(Default)]
pub(crate) struct Buffer {
    bytes: Vec<u8>,
    at: usize,
}
impl Buffer {
    fn rest(&self) -> &[u8] {
        &self.bytes[self.at..]
    }
    /// Make room at the end, and return the buffer to fill.
    fn room(&mut self) -> &mut Vec<u8> {
        if self.at == self.bytes.len() {
            self.bytes.clear();
            self.at = 0;
        } else if self.at > 65536 {
            self.bytes.drain(..self.at);
            self.at = 0;
        }
        &mut self.bytes
    }
    /// Take what `read` reads, or nothing if that is not all here.
    fn take<T>(&mut self, read: impl FnOnce(&mut Input) -> Option<T>) -> Option<T> {
        let mut input = Input(self.rest());
        let own = read(&mut input)?;
        self.at = self.bytes.len() - input.0.len();
        Some(own)
    }
    /// Take the start of a frame: its kind and its size.
    fn head(&mut self) -> Option<(u64, u64)> {
        self.take(|input| Some((input.number()?, input.number()?)))
    }
}

/// A stream that the server opened.
struct Peer {
    id: u64,
    kind: Option<u64>,
    input: Buffer,
    /// The bytes to pass over.
    skip: u64,
}

/// What is left of a body when the reply begins.
struct Rest {
    body: Vec<u8>,
    at: usize,
    pace: Pace,
}

/// Ask, send the body, then read the reply. After that, the connection takes
/// another request.
pub struct Exchange<W: Wire> {
    end: Endpoint<W, Settled>,
    qpack: qpack::Decoder,
    /// This side's stream for what the decoder has to say.
    answers: u64,
    peers: Vec<Peer>,
    /// The kinds of control streams that there were, a bit for each.
    kinds: u64,
    settled: bool,
    /// The server takes no more requests.
    leaving: bool,
    id: u64,
    input: Buffer,
    /// The frame that is open, and the bytes that are left of it.
    open: Option<(u64, u64)>,
    /// A header that waits for entries of the table.
    block: Option<Vec<u8>>,
    /// Each side is done with the stream.
    sent: bool,
    ended: bool,
    replied: bool,
    trailed: bool,
    rest: Option<Rest>,
    /// The reply has no body, whatever length it gives.
    bare: bool,
    /// The bytes that content-length still promises.
    expected: Option<u64>,
    idle: usize,
    /// The bytes of interim replies.
    interim: usize,
    out: Vec<u8>,
    at: usize,
    /// The bytes that went out on streams, as far as the wire heard of them.
    told: u64,
    /// The fields after the body of the last reply, each with its line end.
    pub trailer: Vec<u8>,
}
impl<W: Wire> Exchange<W> {
    /// Go on after the handshake of QUIC.
    pub fn new(mut end: Endpoint<W, Settled>) -> io::Result<Self> {
        let mut open = |start: &[u8]| {
            let id = end.connection.open_stream(false);
            let reason = "the server allows no control streams";
            let id = id.ok_or(Fault::Protocol(code::MISSING_SETTINGS, reason))?;
            end.connection.write(id, start);
            Ok::<_, Fault>(id)
        };
        let mut start = vec![CONTROL as u8];
        frame(&mut start, SETTINGS, &settings());
        open(&start)?;
        let answers = open(&[DECODER as u8])?;
        Ok(Self {
            end,
            qpack: qpack::Decoder::new(qpack::CAPACITY),
            answers,
            peers: Vec::new(),
            kinds: 0,
            settled: false,
            leaving: false,
            id: 0,
            input: Buffer::default(),
            open: None,
            block: None,
            sent: true,
            ended: true,
            replied: false,
            trailed: false,
            rest: None,
            bare: false,
            expected: None,
            idle: 0,
            interim: 0,
            out: Vec::new(),
            at: 0,
            told: 0,
            trailer: Vec::new(),
        })
    }
    /// What carries the datagrams.
    pub fn wire(&mut self) -> &mut W {
        &mut self.end.wire
    }
    /// The number of the stream of the last request.
    pub fn stream(&self) -> u64 {
        self.id
    }
    /// Whether another request can follow: the reply was read to its end, and
    /// the server still takes requests.
    pub fn idle(&self) -> bool {
        self.ended && !self.leaving && self.at == self.out.len()
    }
    /// Take what arrived since the last request, and tell whether another one
    /// can follow.
    pub fn alive(&mut self) -> bool {
        // After a pause as long as that, the server can have forgotten.
        let fresh = Instant::now() < self.end.connection.idle();
        // The end of a reply without a body may not be read yet.
        fresh && self.pump(Duration::ZERO).is_ok() && self.take().is_ok() && self.idle()
    }
    /// Answer the server while the reader is busy with what it has. The next
    /// read tells when the connection is over.
    pub fn tend(&mut self) -> io::Result<()> {
        self.swap(Duration::ZERO).map(drop)
    }
    /// Send the header of a request on a connection that is idle. `body` tells
    /// whether a body follows.
    pub fn ask(&mut self, request: &[u8], body: bool) -> io::Result<()> {
        let bad = || io::Error::from(io::ErrorKind::InvalidInput);
        if !self.idle() {
            return Err(bad());
        }
        let fields = bu_http::h2::fields(request, true).ok_or_else(bad)?;
        self.id = loop {
            if let Some(id) = self.end.connection.open_stream(true) {
                break id;
            }
            self.pump(LONG)?;
            self.moved(0)?;
        };
        let mut out = Vec::new();
        frame(&mut out, HEADERS, &qpack::encode(&fields));
        self.end.connection.write(self.id, &out);
        self.input = Buffer::default();
        self.trailer.clear();
        (self.open, self.block, self.rest, self.expected) = (None, None, None, None);
        (self.ended, self.replied, self.trailed) = (false, false, false);
        (self.idle, self.interim) = (0, 0);
        self.bare = request.starts_with(b"HEAD ");
        self.sent = !body;
        if !body {
            self.end.connection.finish(self.id);
        }
        self.step(Duration::ZERO)
    }
    /// Send the body, up to its end or to the start of the reply. What is left
    /// goes out as the reply is read.
    pub fn send(&mut self, body: &[u8], mut pace: Pace) -> io::Result<()> {
        if !body.is_empty() {
            // One frame holds all of it.
            let mut head = Vec::new();
            put(&mut head, DATA);
            put(&mut head, body.len() as u64);
            self.end.connection.write(self.id, &head);
        }
        let mut left = body;
        while !(left.is_empty() || self.replied || self.sent) {
            if self.end.connection.room(self.id) == 0 {
                self.step(LONG)?;
                continue;
            }
            let n = pace.write(left, |data| self.part(data))?;
            left = &left[n..];
        }
        if left.is_empty() {
            self.finish();
        } else if !self.ended && !self.sent {
            let body = left.to_vec();
            self.rest = Some(Rest { body, at: 0, pace });
        }
        Ok(())
    }
    /// Send a part of the body, and see what arrived.
    fn part(&mut self, data: &[u8]) -> io::Result<usize> {
        const PART: usize = 65536;
        let connection = &mut self.end.connection;
        let size = data.len().min(connection.room(self.id)).min(PART);
        connection.write(self.id, &data[..size]);
        self.idle = 0;
        self.step(Duration::ZERO)?;
        Ok(size)
    }
    fn finish(&mut self) {
        self.sent = true;
        self.rest = None;
        self.end.connection.finish(self.id);
    }
    /// Send some of what is left of the body.
    fn feed(&mut self) -> io::Result<()> {
        if self.sent || self.end.connection.room(self.id) == 0 {
            return Ok(());
        }
        let Some(mut rest) = self.rest.take() else {
            return Ok(());
        };
        let data = &rest.body[rest.at..];
        rest.at += rest.pace.write(data, |data| self.part(data))?;
        if rest.at == rest.body.len() {
            self.finish();
        } else if !self.sent {
            self.rest = Some(rest);
        }
        Ok(())
    }

    fn pump(&mut self, wait: Duration) -> io::Result<()> {
        self.swap(wait)?
    }
    /// Let datagrams go both ways. The inner result is that of the connection,
    /// whose end does not undo what arrived before it. The next call has it
    /// again.
    fn swap(&mut self, wait: Duration) -> io::Result<io::Result<()>> {
        let answer = self.qpack.answer();
        self.end.connection.write(self.answers, &answer);
        let result = self.end.pump(wait);
        let others = self.others();
        self.say(others)?;
        Ok(result)
    }
    /// Tell the server why this is the end, if it is.
    fn say<T>(&mut self, result: Result<T, Fault>) -> io::Result<T> {
        if let Err(Fault::Protocol(code, _)) = result {
            self.end.close(code, true);
        }
        Ok(result?)
    }
    /// Take what arrived, or wait for something to arrive.
    fn step(&mut self, wait: Duration) -> io::Result<()> {
        let before = (self.out.len(), self.ended);
        self.take()?;
        if before == (self.out.len(), self.ended) {
            let result = self.swap(wait)?;
            self.take()?;
            if before == (self.out.len(), self.ended) {
                result?;
                self.moved(0)?;
            }
        }
        Ok(())
    }
    /// Tell the wire how many bytes went out since the last time, and how many
    /// the reader took.
    fn moved(&mut self, read: usize) -> io::Result<()> {
        let sent = self.end.connection.sent();
        let more = sent - self.told;
        self.told = sent;
        self.end.wire.moved(more + read as u64)
    }
    fn take(&mut self) -> io::Result<()> {
        while !self.ended {
            let connection = &mut self.end.connection;
            if connection.refused(self.id).is_some() {
                // The server needs no more of the body (section 4.1).
                (self.sent, self.rest) = (true, None);
            }
            // What follows a header that waits for the table stays with the
            // connection, whose limits then hold the server back.
            let waits = self.block.is_some() && !connection.failed(self.id);
            let part = if waits {
                Part::Wait
            } else {
                connection.read(self.id, self.input.room())
            };
            let result = self.request(part);
            self.say(result)?;
            if !waits || self.block.is_some() {
                break;
            }
        }
        Ok(())
    }

    /// Take what arrived on the stream of the request.
    fn request(&mut self, part: Part) -> Result<(), Fault> {
        loop {
            if let Some(block) = &self.block {
                let Some(fields) = self.qpack.decode(self.id, block)? else {
                    break;
                };
                self.block = None;
                self.fields(&fields)?;
            }
            let Some((kind, left)) = self.open else {
                let Some((kind, size)) = self.input.head() else {
                    break;
                };
                self.idle += 1;
                ensure(
                    self.idle <= IDLE,
                    code::EXCESSIVE,
                    "too many frames without a reply",
                )?;
                match kind {
                    DATA => {
                        let fits = self.replied && !self.trailed;
                        ensure(fits, code::FRAME_UNEXPECTED, "a body out of place")?;
                    }
                    HEADERS => {
                        ensure(
                            !self.trailed,
                            code::FRAME_UNEXPECTED,
                            "a header out of place",
                        )?;
                        let fits = size <= LIST as u64;
                        ensure(fits, code::EXCESSIVE, "header fields too large")?;
                    }
                    PUSH_PROMISE => ensure(false, code::ID, "a pushed reply")?,
                    CANCEL_PUSH | SETTINGS | GOAWAY | MAX_PUSH_ID | 2 | 6 | 8 | 9 => {
                        ensure(false, code::FRAME_UNEXPECTED, "a frame in the wrong stream")?;
                    }
                    // Section 9: unknown kinds mean nothing.
                    _ => {}
                }
                self.open = Some((kind, size));
                continue;
            };
            let here = self.input.rest();
            let count = (here.len() as u64).min(left) as usize;
            if kind == HEADERS {
                if (count as u64) < left {
                    break;
                }
                self.block = Some(here[..count].to_vec());
            } else if kind == DATA && count > 0 {
                if let Some(expected) = &mut self.expected {
                    let rest = expected.checked_sub(count as u64);
                    let bad = Fault::Protocol(code::MESSAGE, "a body of another length");
                    *expected = rest.ok_or(bad)?;
                }
                self.idle = 0;
                self.out.extend(&here[..count]);
            }
            self.input.at += count;
            let left = left - count as u64;
            self.open = (left > 0).then_some((kind, left));
            if left > 0 {
                break;
            }
        }
        match part {
            Part::Data | Part::Wait => Ok(()),
            Part::Reset(code::REJECTED) => Err(Fault::Refused(self.id)),
            Part::Reset(code) => {
                // Without a length, only the end of the stream shows that a body
                // is complete.
                self.qpack.cancel(self.id);
                Err(Fault::Stream(self.id, code))
            }
            Part::End if self.block.is_some() => Ok(()),
            Part::End => {
                let whole = self.open.is_none() && self.input.rest().is_empty();
                ensure(whole, code::FRAME, "a frame that is cut off")?;
                ensure(self.replied, code::MESSAGE, "a stream without a reply")?;
                self.ended = true;
                if !self.sent {
                    // The rest of the body is of no use to the server.
                    self.sent = true;
                    self.end.connection.reset_stream(self.id, code::NO_ERROR);
                }
                self.rest = None;
                match self.expected {
                    None | Some(0) => Ok(()),
                    Some(_) => Err(Fault::Cut),
                }
            }
        }
    }
    /// The fields of a reply, of an interim one, or of a trailer.
    fn fields(&mut self, fields: &[Field]) -> Result<(), Fault> {
        if self.replied {
            self.trailed = true;
            let bad = Fault::Protocol(code::MESSAGE, "invalid trailer");
            self.trailer = fields::trailer(fields).ok_or(bad)?;
            return Ok(());
        }
        let before = self.out.len();
        let head = fields::reply(&mut self.out, "3", fields);
        let head = head.ok_or(Fault::Protocol(code::MESSAGE, "invalid header"))?;
        if head.interim() {
            // No one reads these while the body goes out.
            self.interim += self.out.len() - before;
            let few = self.interim <= INTERIM;
            return ensure(few, code::EXCESSIVE, "too many interim replies");
        }
        self.idle = 0;
        self.replied = true;
        self.bare |= head.bare();
        if !self.bare {
            self.expected = head.length;
        }
        Ok(())
    }

    /// Take what arrived on the streams that the server opened (section 6.2).
    fn others(&mut self) -> Result<(), Fault> {
        while let Some(id) = self.end.connection.accept() {
            self.peers.push(Peer {
                id,
                kind: None,
                input: Buffer::default(),
                skip: 0,
            });
        }
        let mut peers = std::mem::take(&mut self.peers);
        let mut kept = Vec::new();
        for mut peer in peers.drain(..) {
            if self.other(&mut peer)? {
                kept.push(peer);
            }
        }
        self.peers = kept;
        Ok(())
    }
    /// Take what arrived on one of them, and tell whether it goes on.
    fn other(&mut self, peer: &mut Peer) -> Result<bool, Fault> {
        let connection = &mut self.end.connection;
        let part = connection.read(peer.id, peer.input.room());
        if peer.kind.is_none() {
            if let Some(kind) = peer.input.take(|input| input.number()) {
                if matches!(kind, CONTROL | ENCODER | DECODER) {
                    let new = self.kinds & 1 << kind == 0;
                    ensure(new, code::STREAM_CREATION, "a second control stream")?;
                } else {
                    ensure(kind != PUSH, code::ID, "a pushed reply")?;
                    connection.stop_stream(peer.id, code::STREAM_CREATION);
                    return Ok(false);
                }
                self.kinds |= 1 << kind;
                peer.kind = Some(kind);
            }
        }
        match peer.kind {
            Some(CONTROL) => self.control(peer)?,
            Some(ENCODER) => {
                self.qpack.instructions(peer.input.rest())?;
                peer.input.at = peer.input.bytes.len();
            }
            // This side's encoder has no table that the server could answer to.
            Some(_) => peer.input.at = peer.input.bytes.len(),
            None => {}
        }
        let over = matches!(part, Part::End | Part::Reset(_));
        let critical = over && peer.kind.is_some();
        ensure(
            !critical,
            code::CLOSED_CRITICAL,
            "a control stream that ends",
        )?;
        Ok(!over)
    }
    fn control(&mut self, peer: &mut Peer) -> Result<(), Fault> {
        // No frame that counts here comes near this size.
        const MOST: u64 = 16384;
        loop {
            let here = peer.input.rest().len() as u64;
            let count = here.min(peer.skip);
            peer.input.at += count as usize;
            peer.skip -= count;
            let start = peer.input.at;
            let Some((kind, size)) = peer.input.head().filter(|_| peer.skip == 0) else {
                return Ok(());
            };
            let first = !self.settled;
            ensure(
                !first || kind == SETTINGS,
                code::MISSING_SETTINGS,
                "the server did not start with its settings",
            )?;
            match kind {
                SETTINGS | GOAWAY => {
                    ensure(size <= MOST, code::EXCESSIVE, "a frame too large")?;
                }
                DATA | HEADERS | PUSH_PROMISE | MAX_PUSH_ID | 2 | 6 | 8 | 9 => {
                    ensure(false, code::FRAME_UNEXPECTED, "a frame in the wrong stream")?;
                }
                CANCEL_PUSH => ensure(false, code::ID, "a push that no one allowed")?,
                _ => {
                    peer.skip = size;
                    continue;
                }
            }
            let Some(payload) = peer.input.rest().get(..size as usize) else {
                peer.input.at = start;
                return Ok(());
            };
            if kind == SETTINGS {
                ensure(first, code::FRAME_UNEXPECTED, "settings that change")?;
                check(payload)?;
                self.settled = true;
            } else {
                let mut input = Input(payload);
                let last = input.number().filter(|_| input.is_empty());
                let last = last.ok_or(Fault::Protocol(code::FRAME, "invalid goodbye"))?;
                ensure(last % 4 == 0, code::ID, "invalid goodbye")?;
                self.leaving = true;
                // An open stream goes on, unless the server says otherwise.
                if !self.ended && self.id >= last && !self.replied {
                    return Err(Fault::Refused(self.id));
                }
            }
            peer.input.at += size as usize;
        }
    }
}
/// The server's settings. None of them changes what this side does, which has
/// a request at a time and no table for its encoder.
fn check(payload: &[u8]) -> Result<(), Fault> {
    let bad = Fault::Protocol(code::SETTINGS, "invalid settings");
    let mut input = Input(payload);
    let mut seen = Vec::new();
    while !input.is_empty() {
        let (Some(id), Some(_)) = (input.number(), input.number()) else {
            return Err(Fault::Protocol(code::FRAME, "invalid settings"));
        };
        // Section 7.2.4.1: these belong to HTTP/2.
        if matches!(id, 0 | 2..=5) || seen.contains(&id) || seen.len() == 64 {
            return Err(bad);
        }
        seen.push(id);
    }
    Ok(())
}
/// The wire knows how long to wait for a server.
const LONG: Duration = Duration::from_secs(3600);

impl<W: Wire> Read for Exchange<W> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        while self.at == self.out.len() && !buf.is_empty() {
            self.out.clear();
            self.at = 0;
            if self.ended {
                return Ok(0);
            }
            self.feed()?;
            if self.ended || !self.out.is_empty() {
                continue;
            }
            // A body that can go on has no need to wait for the reply.
            let more = self.rest.is_some() && self.end.connection.room(self.id) > 0;
            self.step(if more { Duration::ZERO } else { LONG })?;
        }
        let n = (&self.out[self.at..]).read(buf)?;
        self.at += n;
        self.moved(n)?;
        Ok(n)
    }
}
impl<W: Wire> Drop for Exchange<W> {
    /// Section 5.2: a client can leave at any time.
    fn drop(&mut self) {
        self.end.close(code::NO_ERROR, true);
    }
}
