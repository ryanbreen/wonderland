//! Requests and replies over HTTP/3 (RFC 9114), many at a time over one
//! connection. As with HTTP/2 in bu-http, the caller of a client writes the
//! request of HTTP/1.1 and reads a reply that looks like one of HTTP/1.1.
//! Everything that the other side sizes or repeats has a limit here.
mod control;
#[cfg(any(test, feature = "fixture"))]
pub mod fixture;
mod frames;
mod qpack;
pub mod server;
#[cfg(test)]
mod tests;

use bu_http::fields::{self, Field, LIST};
use bu_http::h2::Got;
use bu_quic::{put, Endpoint, Input, Read as Part, Wire};
use bu_tls::quic::Settled;
use control::Control;
use frames::{Frames, Piece};
use std::collections::BTreeMap;
use std::io;
use std::time::{Duration, Instant};

/// The protocol's name in a TLS handshake.
pub const NAME: &[u8] = b"h3";

/// The codes of section 8.1, and of RFC 9204 section 6.
pub mod code {
    pub const NO_ERROR: u64 = 0x100;
    pub const GENERAL: u64 = 0x101;
    pub const INTERNAL: u64 = 0x102;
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
    pub const INCOMPLETE: u64 = 0x10d;
    pub const MESSAGE: u64 = 0x10e;
    pub const VERSION_FALLBACK: u64 = 0x110;
    pub const QPACK_DECOMPRESSION: u64 = 0x200;
    pub const QPACK_ENCODER: u64 = 0x201;
    pub const QPACK_DECODER: u64 = 0x202;
}
/// The kinds of frames of section 7.2, and of streams of section 6.2.
const DATA: u64 = 0;
const HEADERS: u64 = 1;
const CANCEL_PUSH: u64 = 3;
const SETTINGS: u64 = 4;
const PUSH_PROMISE: u64 = 5;
const GOAWAY: u64 = 7;
const MAX_PUSH_ID: u64 = 13;
/// RFC 9218 section 7.2: for a request, and for a push.
const PRIORITY_UPDATE: [u64; 2] = [0xf_0700, 0xf_0701];
const CONTROL: u64 = 0;
const PUSH: u64 = 1;
const ENCODER: u64 = 2;
const DECODER: u64 = 3;

/// The most bytes of interim replies before the reply.
const INTERIM: usize = 65536;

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

fn pairs(fields: &[Field]) -> impl Iterator<Item = (&[u8], &[u8])> {
    fields.iter().map(|(name, value)| (&name[..], &value[..]))
}
/// Append a frame.
pub fn frame(out: &mut Vec<u8>, kind: u64, payload: &[u8]) {
    put(out, kind);
    put(out, payload.len() as u64);
    out.extend(payload);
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

/// A request and its reply.
#[derive(Default)]
struct Stream {
    frames: Frames,
    /// Each side is done with the stream.
    sent: bool,
    ended: bool,
    /// The reply has no body, whatever length it gives.
    bare: bool,
    /// The bytes that content-length still promises.
    expected: Option<u64>,
    /// The bytes of interim replies.
    interim: usize,
    /// The reply, as far as no one took it. It looks like one of HTTP/1.1.
    out: Vec<u8>,
    trailer: Vec<u8>,
    fault: Option<Fault>,
}
impl Stream {
    fn over(&self) -> bool {
        self.ended || self.fault.is_some()
    }
    /// Take what arrived. With `after`, the stream ended so.
    fn take(
        &mut self,
        id: u64,
        qpack: &mut qpack::Decoder,
        after: Option<Part>,
    ) -> Result<(), Fault> {
        while let Some(piece) = self.frames.next(id, qpack, LIST as u64)? {
            match piece {
                Piece::Fields(fields) => self.fields(&fields)?,
                Piece::Data(data) => {
                    if let Some(expected) = &mut self.expected {
                        let rest = expected.checked_sub(data.len() as u64);
                        let bad = Fault::Protocol(code::MESSAGE, "a body of another length");
                        *expected = rest.ok_or(bad)?;
                    }
                    self.out.extend(data);
                }
            }
        }
        match after {
            None | Some(Part::Data | Part::Wait) => Ok(()),
            Some(Part::Reset(code::REJECTED)) => Err(Fault::Refused(id)),
            Some(Part::Reset(code)) => {
                // Without a length, only the end of the stream shows that a body
                // is complete.
                qpack.cancel(id);
                Err(Fault::Stream(id, code))
            }
            Some(Part::End) if self.frames.waits() => Ok(()),
            Some(Part::End) => {
                let whole = self.frames.is_whole();
                ensure(whole, code::FRAME, "a frame that is cut off")?;
                ensure(
                    self.frames.headed,
                    code::MESSAGE,
                    "a stream without a reply",
                )?;
                if self.expected.is_some_and(|left| left > 0) {
                    return Err(Fault::Cut);
                }
                self.ended = true;
                Ok(())
            }
        }
    }
    /// The fields of a reply, of an interim one, or of a trailer.
    fn fields(&mut self, fields: &[Field]) -> Result<(), Fault> {
        if self.frames.headed {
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
        self.frames.moves();
        self.frames.headed = true;
        self.bare |= head.bare();
        if !self.bare {
            self.expected = head.length;
        }
        Ok(())
    }
}

/// The most streams at a time, if the server allows as many.
pub const STREAMS: usize = 100;

/// A connection that carries many requests at a time, each with a stream of its
/// own. `turn` takes what arrived, and `flush` sends what this side has to say.
///
/// A fault of one reply ends that stream alone, and one of the connection is
/// the error of `turn`. What arrived before it is still there to read.
pub struct Mux<W: Wire> {
    end: Endpoint<W, Settled>,
    control: Control,
    /// The server takes no more requests.
    leaving: bool,
    /// Why this side ended the connection.
    broken: Option<Fault>,
    streams: BTreeMap<u64, Stream>,
}
impl<W: Wire> Mux<W> {
    /// Go on after the handshake of QUIC.
    pub fn new(mut end: Endpoint<W, Settled>) -> io::Result<Self> {
        let control = Control::open(&mut end.connection, false, LIST as u64)?;
        Ok(Self {
            end,
            control,
            leaving: false,
            broken: None,
            streams: BTreeMap::new(),
        })
    }
    /// Whether the server takes more requests, now or later.
    pub fn lasts(&self) -> bool {
        !self.leaving && self.broken.is_none()
    }
    /// Whether another request can go out now.
    pub fn open(&self) -> bool {
        self.lasts() && self.streams.len() < self.most()
    }
    /// The most streams at a time, as far as the server allows them by now.
    pub fn most(&self) -> usize {
        let more = self.end.connection.may_open(true).min(STREAMS as u64);
        STREAMS.min(self.streams.len() + more as usize)
    }
    /// Open no more streams, as this side has a reason not to.
    pub fn retire(&mut self) {
        self.leaving = true;
    }
    /// Whether the server can still know the connection, however long nothing
    /// came over it.
    pub fn fresh(&self) -> bool {
        Instant::now() < self.end.connection.idle()
    }
    /// When `turn` has something to do that no datagram tells.
    pub fn wake(&self) -> Option<Instant> {
        match self.broken {
            // The fault, which only the reader that met it knows.
            Some(_) => Some(Instant::now()),
            None => self.end.connection.wake(),
        }
    }
    /// Begin a stream with the header of a request. `body` tells whether a body
    /// follows, and `tell` hears the number of the stream.
    pub fn ask(&mut self, request: &[u8], body: bool, tell: impl FnOnce(u64)) -> io::Result<u64> {
        let bad = || io::Error::from(io::ErrorKind::InvalidInput);
        let fields = bu_http::h2::fields(request, true).ok_or_else(bad)?;
        let id = if self.open() {
            self.end.connection.open_stream(true)
        } else {
            None
        };
        let id = id.ok_or_else(bad)?;
        tell(id);
        let mut out = Vec::new();
        frame(&mut out, HEADERS, &qpack::encode(pairs(&fields)));
        self.end.connection.write(id, &out);
        if !body {
            self.end.connection.finish(id);
        }
        let stream = Stream {
            bare: request.starts_with(b"HEAD "),
            sent: !body,
            ..Stream::default()
        };
        self.streams.insert(id, stream);
        Ok(id)
    }
    /// How much of its body a stream takes now. None says that the server wants
    /// no more of it.
    pub fn room(&self, id: u64) -> Option<usize> {
        let stream = self.streams.get(&id).filter(|stream| !stream.sent)?;
        // Without a word from the server, it wants the rest even after the end
        // of its reply (section 4.1).
        let wanted = stream.fault.is_none() && self.end.connection.refused(id).is_none();
        wanted.then(|| self.end.connection.room(id))
    }
    /// Send a part of a body, which has room.
    pub fn part(&mut self, id: u64, data: &[u8]) {
        let mut head = Vec::new();
        put(&mut head, DATA);
        put(&mut head, data.len() as u64);
        self.end.connection.write(id, &head);
        self.end.connection.write(id, data);
        if let Some(stream) = self.streams.get_mut(&id) {
            stream.frames.moves();
        }
    }
    /// End a body.
    pub fn finish(&mut self, id: u64) {
        if let Some(stream) = self.streams.get_mut(&id).filter(|s| !s.sent) {
            stream.sent = true;
            self.end.connection.finish(id);
        }
    }
    /// Send what waits, as far as the network takes it now.
    pub fn flush(&mut self) -> io::Result<()> {
        self.control.answer(&mut self.end.connection);
        self.end.push()
    }

    /// Whether `read` has something to tell about a stream.
    pub fn ready(&self, id: u64) -> bool {
        let stream = self.streams.get(&id);
        stream.is_none_or(|stream| !stream.out.is_empty() || stream.over())
    }
    /// Whether a reply is complete, and all of it was read.
    pub fn done(&self, id: u64) -> bool {
        let stream = self.streams.get(&id);
        stream.is_none_or(|s| s.ended && s.out.is_empty())
    }
    /// Whether some of the reply arrived, and whether its header is complete.
    pub fn heard(&self, id: u64) -> (bool, bool) {
        let stream = self.streams.get(&id);
        stream.map_or((true, true), |stream| {
            (self.end.connection.begun(id), stream.frames.headed)
        })
    }
    /// Take the reply of a stream as far as it is there. `out` is empty, and
    /// its memory is for the next part.
    pub fn read(&mut self, id: u64, out: &mut Vec<u8>) -> io::Result<Got> {
        self.take(id)?;
        let Some(stream) = self.streams.get_mut(&id) else {
            return Ok(Got::End);
        };
        if stream.out.is_empty() {
            return match stream.fault {
                Some(fault) => Err(fault.into()),
                None if stream.ended => Ok(Got::End),
                None => Ok(Got::Nothing),
            };
        }
        std::mem::swap(out, &mut stream.out);
        Ok(Got::Bytes)
    }
    /// The fields after the body of a reply, each with its line end.
    pub fn trailer(&mut self, id: u64) -> Vec<u8> {
        let stream = self.streams.get_mut(&id);
        stream.map_or_else(Vec::new, |stream| std::mem::take(&mut stream.trailer))
    }
    /// Forget a stream. A server that is not done with it hears about that.
    pub fn leave(&mut self, id: u64) {
        let Some(stream) = self.streams.remove(&id) else {
            return;
        };
        if !stream.sent {
            // After a whole reply, the rest of the body is of no use.
            let code = if stream.ended {
                code::NO_ERROR
            } else {
                code::CANCELED
            };
            self.end.connection.reset_stream(id, code);
        }
        if !stream.over() {
            self.control.qpack.cancel(id);
        }
        if !stream.ended {
            self.end.connection.stop_stream(id, code::CANCELED);
        }
    }

    /// Let datagrams go both ways, waiting for up to this long for the first
    /// one, and take what arrived. The result tells whether there is more to do
    /// at once.
    pub fn turn(&mut self, wait: Duration) -> io::Result<bool> {
        if let Some(fault) = self.broken {
            return Err(fault.into());
        }
        self.control.answer(&mut self.end.connection);
        let result = self.end.pump(wait);
        let others = self.others();
        self.say(others)?;
        let ids: Vec<u64> = self.streams.keys().copied().collect();
        for id in ids {
            self.take(id)?;
        }
        // The end of a connection does not undo what arrived before it.
        result?;
        self.flush()?;
        Ok(self.end.busy())
    }
    /// Tell the server why this is the end, if it is.
    fn say<T>(&mut self, result: Result<T, Fault>) -> io::Result<T> {
        if let Err(fault @ Fault::Protocol(code, _)) = result {
            self.end.close(code, true);
            self.broken = Some(fault);
        }
        Ok(result?)
    }
    /// Take what arrived on a stream, unless its reader has some already.
    fn take(&mut self, id: u64) -> io::Result<()> {
        let Some(stream) = self.streams.get_mut(&id) else {
            return Ok(());
        };
        while !stream.over() && stream.out.is_empty() {
            let connection = &mut self.end.connection;
            // What follows a header that waits for the table stays with the
            // connection, whose limits then hold the server back.
            let waits = stream.frames.waits() && !connection.failed(id);
            let part = if waits {
                None
            } else {
                Some(connection.read(id, stream.frames.input.room()))
            };
            let result = stream.take(id, &mut self.control.qpack, part);
            match result {
                Ok(()) => {}
                // These are about one reply (section 4.1.2).
                Err(Fault::Protocol(code::MESSAGE, _)) => {
                    (stream.sent, stream.fault) = (true, result.err());
                    connection.reset_stream(id, code::MESSAGE);
                    connection.stop_stream(id, code::MESSAGE);
                }
                Err(fault @ Fault::Protocol(..)) => {
                    stream.fault = Some(fault);
                    return self.say(result);
                }
                Err(fault) => stream.fault = Some(fault),
            }
            let more = match part {
                None => !stream.frames.waits(),
                part => part == Some(Part::Data),
            };
            if !more {
                break;
            }
        }
        Ok(())
    }

    /// Take what arrived on the streams that the server opened (section 6.2).
    fn others(&mut self) -> Result<(), Fault> {
        while let Some(id) = self.end.connection.accept() {
            self.control.meet(id);
        }
        self.control.take(&mut self.end.connection)?;
        if let Some(last) = self.control.goodbye.take() {
            self.leaving = true;
            // An open stream goes on, unless the server says otherwise.
            for (&id, stream) in self.streams.range_mut(last..) {
                if !stream.over() && !stream.frames.headed {
                    (stream.sent, stream.fault) = (true, Some(Fault::Refused(id)));
                }
            }
        }
        Ok(())
    }
}
impl<W: Wire> Drop for Mux<W> {
    /// Section 5.2: a client can leave at any time.
    fn drop(&mut self) {
        self.end.close(code::NO_ERROR, true);
    }
}
