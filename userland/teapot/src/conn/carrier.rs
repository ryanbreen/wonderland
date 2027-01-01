//! What carries the requests of a session: HTTP/2 over a stream of bytes, or HTTP/3 over QUIC.
//! Both have the same requests and answers, so that nothing outside of here has to know which
//! one it is.
use crate::{channel::Channel, quic::Line};
use bu_http::h2::server::{Event, Failure, Limits, Server};
use std::{io, time::Instant};

/// How many bytes of answers are made before they go out.
pub(super) const PART: usize = 1 << 16;

pub(super) enum Carrier {
    Two(Two),
    Three(Box<Line>),
}
pub(super) struct Two {
    server: Server,
    /// How many bytes that wait there were written, and how many of those are out. The others are
    /// in a record that waits.
    gone: usize,
    out: usize,
}
/// What went out.
pub(super) struct Flushed {
    pub count: usize,
    /// Whether nothing waits any more.
    pub is_all: bool,
}
/// The code of HTTP/3 for one of HTTP/2 (RFC 9114 section 8.1).
fn code(two: u32) -> u64 {
    match two {
        0 => 0x100,
        2 => 0x102,
        7 => 0x10b,
        _ => 0x101,
    }
}

impl Carrier {
    pub fn two(limits: Limits) -> Self {
        Self::Two(Two {
            server: Server::new(limits),
            gone: 0,
            out: 0,
        })
    }
    pub fn line(&mut self) -> Option<&mut Line> {
        match self {
            Self::Two(_) => None,
            Self::Three(line) => Some(line),
        }
    }
    /// What the requests say of their protocol.
    pub fn version(&self) -> &'static [u8] {
        match self {
            Self::Two(_) => b"HTTP/2.0",
            Self::Three(line) if line.is_plain() => b"",
            Self::Three(_) => b"HTTP/3.0",
        }
    }
    /// How messages call it.
    pub fn name(&self) -> &'static str {
        match self {
            Self::Two(_) => "HTTP/2",
            Self::Three(_) => "HTTP/3",
        }
    }
    /// The most bytes of a frame, where a location says SIZE of HTTP/2.
    pub fn frame(&self, size: usize) -> usize {
        match self {
            Self::Two(_) => size.min(PART),
            Self::Three(_) => PART,
        }
    }
    /// How many bytes go out before other connections have their turn.
    pub fn turn(&self) -> usize {
        match self {
            Self::Two(_) => super::TURN,
            Self::Three(_) => 1 << 19,
        }
    }
    pub fn allow(&mut self, left: usize, unsent: usize) {
        match self {
            Self::Two(two) => two.server.allow(left, unsent),
            Self::Three(line) => line.server.allow(left, unsent),
        }
    }
    pub fn is_in_request(&self) -> bool {
        match self {
            Self::Two(two) => two.server.is_in_request(),
            Self::Three(line) => line.server.is_in_request(),
        }
    }
    pub fn is_open(&self, id: u32) -> bool {
        match self {
            Self::Two(two) => two.server.is_open(id),
            Self::Three(line) => line.server.is_open(id),
        }
    }
    pub fn grant(&mut self, id: u32, room: u32) {
        match self {
            Self::Two(two) => two.server.grant(id, room),
            Self::Three(line) => line.server.grant(id, room),
        }
    }
    pub fn is_ending(&self) -> bool {
        match self {
            Self::Two(two) => two.server.is_ending(),
            Self::Three(line) => line.server.is_ending(),
        }
    }
    pub fn has_more(&self) -> bool {
        match self {
            Self::Two(two) => two.server.has_more(),
            Self::Three(line) => line.server.has_more(),
        }
    }
    /// Take what the client sent, which QUIC has itself.
    pub fn take(&mut self, input: &[u8], events: &mut Vec<Event>) -> Result<(), Failure> {
        match self {
            Self::Two(two) => two.server.take(input, events),
            Self::Three(line) => line.take(events),
        }
    }
    pub fn leave(&mut self, two: u32) {
        match self {
            Self::Two(own) => own.server.leave(two),
            Self::Three(line) => line.server.leave(code(two)),
        }
    }
    pub fn reset(&mut self, id: u32, two: u32) {
        match self {
            Self::Two(own) => own.server.reset(id, two),
            Self::Three(line) => line.server.reset(id, code(two)),
        }
    }
    pub fn respond<'a>(
        &mut self,
        id: u32,
        fields: impl IntoIterator<Item = (&'a [u8], &'a [u8])>,
        is_last: bool,
    ) -> usize {
        match self {
            Self::Two(two) => two.server.respond(id, fields, is_last),
            Self::Three(line) => line.server.respond(id, fields, is_last),
        }
    }
    pub fn room(&self, id: u32) -> usize {
        match self {
            Self::Two(two) => two.server.room(id),
            Self::Three(line) => line.server.room(id),
        }
    }
    pub fn send(
        &mut self,
        id: u32,
        most: usize,
        fill: impl FnOnce(&mut Vec<u8>, usize) -> io::Result<bool>,
    ) -> io::Result<usize> {
        match self {
            Self::Two(two) => two.server.send(id, most, fill),
            Self::Three(line) => line.server.send(id, most, fill),
        }
    }

    /// How many of the bytes of a part are not of the body.
    pub fn around(&self, count: usize) -> usize {
        match self {
            Self::Two(_) => count.min(9),
            Self::Three(line) if line.is_plain() => 0,
            Self::Three(_) => count.min(bu_http3::server::HEAD),
        }
    }
    /// The end of what waits to go out, for an answer that ends there.
    pub fn end(&self) -> usize {
        match self {
            Self::Two(two) => two.server.out.len(),
            Self::Three(_) => 0,
        }
    }
    /// Whether an answer that ends there went out to its end.
    pub fn is_out(&self, id: u32, end: usize) -> bool {
        match self {
            Self::Two(two) => end <= two.out,
            Self::Three(line) => line.server.connection.is_out(id.into()),
        }
    }
    /// Whether so much waits that nothing is to come to it for an answer with this rank. Over
    /// HTTP/2, all of it goes out in the order in which it came.
    pub fn is_full(&self, rank: u8) -> bool {
        match self {
            Self::Two(two) => two.server.out.len() >= PART,
            Self::Three(line) => line.server.connection.waiting(rank) >= PART,
        }
    }
    /// Say where the answer of a stream has its place.
    pub fn prioritize(&mut self, id: u32, rank: u8) {
        if let Self::Three(line) = self {
            line.server.connection.prioritize(id.into(), rank);
        }
    }
    /// Whether the client has all that it is to get, or can have it once this side has closed the
    /// connection.
    pub fn is_settled(&self) -> bool {
        match self {
            Self::Two(two) => two.server.is_settled(),
            Self::Three(line) => line.is_settled(),
        }
    }
    /// When to go on even if the client says nothing.
    pub fn wake(&self) -> Option<Instant> {
        match self {
            Self::Two(two) => two.server.wake(),
            Self::Three(line) => line.wake().into_iter().chain(line.server.wake()).min(),
        }
    }
    /// Say that the connection ends, if it is time for that.
    pub fn tend(&mut self, now: Instant) {
        match self {
            Self::Two(two) => two.server.tend(now),
            Self::Three(line) => line.server.tend(now),
        }
    }
    /// Send what waits, as far as there is room.
    pub fn flush(&mut self, stream: &mut Channel) -> io::Result<Flushed> {
        let two = match self {
            Self::Two(two) => two,
            Self::Three(line) => {
                let before = line.server.connection.sent();
                let is_all = line.flush();
                let count = (line.server.connection.sent() - before) as usize;
                return Ok(Flushed { count, is_all });
            }
        };
        let (mut is_all, before) = (true, two.gone);
        while is_all && two.gone < two.server.out.len() {
            match stream.write(&two.server.out[two.gone..]) {
                Ok(count) => two.gone += count,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => (),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => is_all = false,
                Err(error) => return Err(error),
            }
        }
        is_all = is_all && stream.flush()?;
        two.out = two.gone - stream.waiting();
        let count = two.gone - before;
        Ok(Flushed { count, is_all })
    }
    /// Give up what is out. The answer is by how much the ends of answers move.
    pub fn trim(&mut self, is_all: bool) -> usize {
        let Self::Two(two) = self else {
            return 0;
        };
        // A client that never takes all of it is no reason to keep what it has.
        if !is_all && two.out < PART.max(two.server.out.len() / 2) {
            return 0;
        }
        let out = std::mem::take(&mut two.out);
        two.server.out.drain(..out);
        two.gone -= out;
        out
    }
    /// Give up what a client that sends nothing does not need.
    pub fn rest(&mut self) {
        if let Self::Two(two) = self {
            two.server.out.shrink_to(1 << 12);
        }
    }
}
