//! The side of a server. It has the shape of the one for HTTP/2 in bu-http: what a client sent
//! comes out as the same events, and answers go in the same way, so that a web server has one
//! path for the requests of both. Here QUIC has the streams and their limits, and the bytes of
//! a body stay with it until somebody wants them.
use crate::{code, control::Control, frame, frames::Frames, frames::Piece, Fault, DATA, HEADERS};
use bu_http::h2::parting::Parting;
pub use bu_http::h2::server::{Event, Failure, Limits};
use bu_http::priority::Priority;
use bu_quic::{Connection, Read as Part};
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    time::{Duration, Instant},
};

/// The name of HTTP/0.9 over QUIC, by which implementations test each other.
pub const PLAIN: &[u8] = b"hq-interop";

/// How many requests a client may cancel, and frames without a use it may send, beyond those
/// that the answers so far make up for.
const IDLE: u32 = 1000;
const CANCELED: u32 = 4;
const EARNED: u32 = 4;
/// The start of a DATA frame, with a length of four bytes.
pub const HEAD: usize = 5;

#[derive(Default)]
struct Stream {
    frames: Frames,
    /// How many more bytes of the body somebody wants, and whether some may wait for that.
    credit: i64,
    is_held: bool,
    /// All of it arrived, and the caller knows.
    has_arrived: bool,
    has_ended: bool,
}

pub struct Server {
    pub connection: Connection,
    /// Those of the fields can change until `begin`.
    pub limits: Limits,
    /// How long the rest of a body may come in that nobody wants, once its answer is out.
    pub lingers: Duration,
    /// What goes beside the requests, once the handshake is over. HTTP/0.9 has nothing there.
    control: Option<Control>,
    is_plain: bool,
    streams: BTreeMap<u32, Stream>,
    /// What came about requests that are not here yet.
    ahead: BTreeMap<u32, Priority>,
    /// Those that can go on without news from the client.
    hungry: BTreeSet<u32>,
    /// Streams with a whole answer, on which the client still sends its request, and until when it may.
    unread: Vec<(u64, Option<Instant>)>,
    /// How many requests may still come, and how many streams that are over still count.
    left: usize,
    unsent: usize,
    /// The first stream that the client did not use yet, and the first one that gets no answer.
    next: u64,
    end: Option<u64>,
    /// How many requests may still come that the client sent before it knew that the connection
    /// ends, once this side said so.
    late: Option<usize>,
    parting: Parting,
    idle: u32,
    is_over: bool,
    part: Vec<u8>,
}

impl Server {
    pub fn new(connection: Connection, limits: Limits) -> Self {
        Self {
            connection,
            limits,
            lingers: Duration::ZERO,
            control: None,
            is_plain: false,
            streams: BTreeMap::new(),
            ahead: BTreeMap::new(),
            hungry: BTreeSet::new(),
            unread: Vec::new(),
            left: usize::MAX,
            unsent: 0,
            next: 0,
            end: None,
            late: None,
            parting: Parting::default(),
            idle: 0,
            is_over: false,
            part: Vec::new(),
        }
    }
    /// Go on after the handshake, with HTTP/3 or with HTTP/0.9.
    pub fn begin(&mut self, is_plain: bool) -> Result<(), Failure> {
        self.is_plain = is_plain;
        if !is_plain {
            let most = self.limits.fields as u64;
            let control = Control::open(&mut self.connection, true, most);
            self.control = Some(control.map_err(|fault| self.fail(fault))?);
        }
        Ok(())
    }
    /// Say before the next `take` how many requests may still come, and how many are over for
    /// the client while there is still work with them.
    pub fn allow(&mut self, left: usize, unsent: usize) {
        (self.left, self.unsent) = (left, unsent);
    }
    /// Whether a request has begun, and the rest of its fields is not here.
    pub fn is_in_request(&self) -> bool {
        self.streams.values().any(|stream| !stream.frames.headed)
    }
    /// Whether an answer can still go to this stream.
    pub fn is_open(&self, stream: u32) -> bool {
        self.streams.contains_key(&stream)
    }
    /// Let more of a body come, so that so many bytes are on their way.
    pub fn grant(&mut self, id: u32, room: u32) {
        if let Some(stream) = self.streams.get_mut(&id) {
            stream.credit = stream.credit.max(room.into());
            self.connection.widen(id.into(), room.into());
            if stream.credit > 0 && std::mem::take(&mut stream.is_held) {
                self.hungry.insert(id);
            }
        }
    }
    /// Whether the client takes its next requests elsewhere.
    pub fn is_ending(&self) -> bool {
        self.late.is_some() || self.end.is_some()
    }
    /// Say that the connection ends, if it is time for that.
    pub fn tend(&mut self, now: Instant) {
        if self.wake().is_some_and(|time| time <= now) {
            self.warn();
        }
    }
    /// When that is, as far as it is known.
    pub fn wake(&self) -> Option<Instant> {
        self.parting.wake().filter(|_| !self.is_ending())
    }

    /// Whether the client has all answers, and knows whether another request could follow.
    pub fn is_settled(&self) -> bool {
        let own = self.control.as_ref();
        let knows = own.is_none_or(|control| self.connection.flushed(control.own));
        let is_last = self.late.is_none() || self.end.is_some();
        knows && is_last && self.unread.is_empty() && self.connection.is_settled()
    }

    /// Take what the connection has. After a failure the client knows why, and nothing else
    /// counts.
    pub fn take(&mut self, events: &mut Vec<Event>) -> Result<(), Failure> {
        if self.is_over {
            return Ok(());
        }
        let result = self.look(events);
        // Once the client knows that the connection ends, it opens no more streams.
        let own = self.control.as_ref().filter(|_| self.late.is_some());
        if own.is_some_and(|control| self.connection.flushed(control.own)) {
            self.leave(code::NO_ERROR);
        }
        // The client need not send the rest of a body that nobody wants (section 4.1). A client
        // that hears this before it has the answer can take it for a failure, and a browser can wait
        // for ever to send the rest, and show no answer. So the rest may come for a while.
        let (connection, lingers) = (&mut self.connection, self.lingers);
        self.unread.retain_mut(|(id, until)| {
            if !connection.flushed(*id) {
                return true;
            }
            if connection.discard(*id) {
                return false;
            }
            let now = Instant::now();
            let may_come = *until.get_or_insert(now + lingers) > now;
            if !may_come {
                connection.stop_stream(*id, code::NO_ERROR);
            }
            may_come
        });
        if let Some(control) = &mut self.control {
            control.answer(&mut self.connection);
        }
        result.map_err(|(fault, in_request)| Failure {
            in_request,
            ..self.fail(fault)
        })
    }
    /// Whether another call has more to do at once.
    pub fn has_more(&self) -> bool {
        !self.hungry.is_empty()
    }
    /// End the connection for what the client did.
    fn fail(&mut self, fault: Fault) -> Failure {
        let code = match fault {
            Fault::Protocol(code, _) => code,
            _ => code::NO_ERROR,
        };
        self.connection.close(code, true);
        self.is_over = true;
        self.streams.clear();
        self.hungry.clear();
        Failure {
            code: code as u32,
            why: format!("client broke {fault}"),
            in_request: false,
        }
    }
    fn look(&mut self, events: &mut Vec<Event>) -> Result<(), (Fault, bool)> {
        let connection = |fault| (fault, false);
        while let Some(id) = self.connection.accept() {
            if id & 2 == 0 {
                self.meet(id, events).map_err(connection)?;
            } else if let Some(control) = &mut self.control {
                control.meet(id);
            } else {
                self.connection.stop_stream(id, code::STREAM_CREATION);
            }
        }
        let news = self.connection.news();
        let mut ids = std::mem::take(&mut self.hungry);
        ids.extend(news.iter().filter(|id| *id & 2 == 0).map(|id| *id as u32));
        if let Some(control) = self.control.as_mut().filter(|_| ids.len() < news.len()) {
            control.take(&mut self.connection).map_err(connection)?;
            // The table can have what a header waits for.
            let waits = |(id, stream): (&u32, &Stream)| stream.frames.waits().then_some(*id);
            ids.extend(self.streams.iter().filter_map(waits));
            for (id, own) in std::mem::take(&mut control.ranks) {
                self.spend(1).map_err(connection)?;
                if let Some(own) = own {
                    self.rank(id, own, events);
                }
            }
        }
        for id in ids {
            self.look_at(id, events)?;
        }
        Ok(())
    }
    /// The client opened a stream for a request.
    fn meet(&mut self, id: u64, events: &mut Vec<Event>) -> Result<(), Fault> {
        /// The caller counts in 32 bits, and a client takes later ones elsewhere.
        const LAST: u64 = 1 << 31;
        // Streams whose requests are not here yet use up those that may come.
        let begun = match self.streams.len() + 1 < self.left {
            true => 0,
            false => self
                .streams
                .values()
                .filter(|own| !own.frames.headed)
                .count(),
        };
        self.next = self.next.max(id + 4);
        self.parting.come(self.streams.len() + 1);
        if let Some(late) = &mut self.late {
            *late = late.saturating_sub(1);
        }
        if self.next >= LAST || self.late == Some(0) {
            self.leave(code::NO_ERROR);
        } else if begun + 1 >= self.left && self.parting.is_last(Instant::now()) {
            self.warn();
        }
        let is_full = self.streams.len() + self.unsent >= self.limits.streams as usize;
        if self.end.is_some_and(|end| id >= end) || is_full {
            self.connection.reset_stream(id, code::REJECTED);
            self.connection.stop_stream(id, code::REJECTED);
            if is_full {
                events.push(Event::Refused);
            }
            // Who sends many at once cannot know yet which one is the last.
            return self.spend(if is_full { CANCELED } else { 1 });
        }
        let credit = self.limits.window.into();
        let stream = Stream {
            credit,
            ..Stream::default()
        };
        self.streams.insert(id as u32, stream);
        Ok(())
    }
    /// Take the place that an answer is to have, which can come ahead of the request.
    fn rank(&mut self, id: u64, own: Priority, events: &mut Vec<Event>) {
        let Ok(place) = u32::try_from(id) else {
            return;
        };
        let has_room = self.ahead.len() < self.limits.streams as usize;
        match self.streams.get(&place) {
            Some(stream) if stream.frames.headed => events.push(Event::Priority(place, own)),
            None if id < self.next => (),
            _ if has_room || self.ahead.contains_key(&place) => {
                self.ahead.insert(place, own);
            }
            _ => (),
        }
    }
    /// Count what brings no answer closer.
    fn spend(&mut self, cost: u32) -> Result<(), Fault> {
        self.idle += cost;
        let fits = self.idle <= IDLE;
        crate::ensure(fits, code::EXCESSIVE, "too many canceled requests")
    }
    /// The client does not want an answer.
    fn cancel(&mut self, id: u32, events: &mut Vec<Event>) -> Result<(), (Fault, bool)> {
        self.reset(id, code::CANCELED);
        events.push(Event::Reset(id, None));
        self.spend(CANCELED).map_err(|fault| (fault, false))
    }

    /// Take what a stream has.
    fn look_at(&mut self, id: u32, events: &mut Vec<Event>) -> Result<(), (Fault, bool)> {
        let own = u64::from(id);
        let Some(stream) = self.streams.get_mut(&id) else {
            return Ok(());
        };
        if self.connection.refused(own).is_some() || self.connection.failed(own) {
            return self.cancel(id, events);
        }
        loop {
            if stream.frames.headed && stream.credit <= 0 && !stream.has_ended {
                stream.is_held = true;
                return Ok(());
            }
            let waits = stream.frames.waits();
            while !waits && !stream.has_arrived {
                match self.connection.read(own, stream.frames.input.room()) {
                    Part::Data => (),
                    Part::Wait => break,
                    _ => stream.has_arrived = true,
                }
            }
            if self.is_plain {
                return self.look_at_plain(id, events);
            }
            let Some(control) = &mut self.control else {
                return Ok(());
            };
            let most = self.limits.fields;
            loop {
                let is_first = !stream.frames.headed;
                let piece = stream.frames.next(own, &mut control.qpack, most as u64);
                let in_request = is_first
                    && matches!(piece, Err(Fault::Protocol(code, _))
                    if code == code::EXCESSIVE || code == code::QPACK_DECOMPRESSION);
                let Some(piece) = piece.map_err(|fault| (fault, in_request))? else {
                    break;
                };
                match piece {
                    Piece::Fields(fields) => {
                        let size = |(name, value): &(Vec<u8>, Vec<u8>)| name.len().max(value.len());
                        let all: usize = fields.iter().map(|(n, v)| n.len() + v.len()).sum();
                        if all > most || fields.iter().any(|own| size(own) > self.limits.field) {
                            let fault = Fault::Protocol(code::EXCESSIVE, "too large header");
                            return Err((fault, is_first));
                        }
                        // What follows a body is of no use to anyone here.
                        if !is_first {
                            continue;
                        }
                        stream.frames.headed = true;
                        stream.frames.moves();
                        stream.has_ended = stream.has_arrived && stream.frames.is_whole();
                        events.push(Event::Request {
                            stream: id,
                            fields,
                            size: stream.frames.size,
                            has_ended: stream.has_ended,
                        });
                        let own = self.ahead.remove(&id);
                        events.extend(own.map(|own| Event::Priority(id, own)));
                        self.left = self.left.saturating_sub(1);
                    }
                    Piece::Data(data) => {
                        let bytes = data.to_vec();
                        stream.credit -= bytes.len() as i64;
                        stream.has_ended = stream.has_arrived && stream.frames.is_whole();
                        events.push(Event::Data {
                            stream: id,
                            bytes,
                            has_ended: stream.has_ended,
                        });
                    }
                }
            }
            // What follows a header that had to wait is still with the connection.
            if !waits || stream.frames.waits() {
                break;
            }
        }
        if stream.has_arrived && !stream.has_ended && !stream.frames.waits() {
            if !stream.frames.is_whole() {
                let fault = Fault::Protocol(code::FRAME, "a frame that is cut off");
                return Err((fault, !stream.frames.headed));
            }
            if !stream.frames.headed {
                self.reset(id, code::INCOMPLETE);
                return self.spend(CANCELED).map_err(|fault| (fault, false));
            }
            stream.has_ended = true;
            events.push(Event::Data {
                stream: id,
                bytes: Vec::new(),
                has_ended: true,
            });
        }
        if self.left == 0 && self.parting.is_last(Instant::now()) {
            self.warn();
        }
        Ok(())
    }
    /// The same for HTTP/0.9, whose request is one line.
    fn look_at_plain(&mut self, id: u32, events: &mut Vec<Event>) -> Result<(), (Fault, bool)> {
        let Some(stream) = self.streams.get_mut(&id).filter(|own| !own.has_ended) else {
            return Ok(());
        };
        let here = stream.frames.input.rest();
        let line = here.split(|byte| matches!(byte, b'\r' | b'\n')).next();
        let line = line.unwrap_or_default();
        if line.len() > self.limits.field {
            return Err((Fault::Protocol(code::EXCESSIVE, "too large header"), true));
        }
        if line.len() == here.len() && !stream.has_arrived {
            return Ok(());
        }
        let Some(path) = line.strip_prefix(b"GET ") else {
            self.reset(id, code::INCOMPLETE);
            return self.spend(CANCELED).map_err(|fault| (fault, false));
        };
        let fields = [
            (&b":method"[..], &b"GET"[..]),
            (b":scheme", b"https"),
            (b":path", path),
        ];
        events.push(Event::Request {
            stream: id,
            fields: fields
                .map(|(name, value)| (name.into(), value.into()))
                .into(),
            size: line.len(),
            has_ended: true,
        });
        (stream.has_ended, stream.frames.headed) = (true, true);
        Ok(())
    }

    /// Say that the connection ends, but not yet which request is the last one, as others can be
    /// on their way (section 5.2). HTTP/0.9 has no words for either.
    fn warn(&mut self) {
        /// The largest number of a stream for a request.
        const ANY: u64 = (1 << 62) - 4;
        let Some(control) = &mut self.control else {
            return self.leave(code::NO_ERROR);
        };
        if self.late.is_none() && self.end.is_none() {
            self.late = Some(self.limits.streams as usize);
            control.leave(&mut self.connection, ANY);
        }
    }
    /// Say that no request behind those that are here gets an answer. With another code than
    /// NO_ERROR, the connection ends at once.
    pub fn leave(&mut self, code: u64) {
        if self.is_over {
            return;
        }
        if code != code::NO_ERROR {
            self.connection.close(code, true);
            self.is_over = true;
        }
        if self.end.is_none() {
            self.end = Some(self.next);
            if let Some(control) = &mut self.control {
                control.leave(&mut self.connection, self.next);
            }
        }
    }
    /// End a stream before its answer does.
    pub fn reset(&mut self, id: u32, code: u64) {
        let stream = self.streams.remove(&id);
        self.parting.go(self.streams.len(), Instant::now());
        self.ahead.remove(&id);
        if let Some(control) = &mut self.control {
            if stream.is_some_and(|stream| stream.frames.waits()) {
                control.qpack.cancel(id.into());
            }
        }
        self.connection.reset_stream(id.into(), code);
        self.connection.stop_stream(id.into(), code);
    }
    /// The last frame of an answer is there.
    fn end(&mut self, id: u32) {
        self.connection.finish(id.into());
        if self.streams.remove(&id).is_some_and(|own| !own.has_ended) {
            self.unread.push((id.into(), None));
        }
        self.parting.go(self.streams.len(), Instant::now());
    }
    /// Send the fields of an answer, or those behind its body. The result is how many bytes
    /// they take.
    pub fn respond<'a>(
        &mut self,
        id: u32,
        fields: impl IntoIterator<Item = (&'a [u8], &'a [u8])>,
        is_last: bool,
    ) -> usize {
        if !self.is_open(id) {
            return 0;
        }
        let mut out = Vec::new();
        if let Some(control) = &mut self.control {
            let block = control.encode(&mut self.connection, fields);
            frame(&mut out, HEADERS, &block);
            self.connection.write(id.into(), &out);
        }
        if is_last {
            self.idle = self.idle.saturating_sub(EARNED);
            self.end(id);
        }
        out.len()
    }
    /// How many bytes of a body may go to a stream.
    pub fn room(&self, id: u32) -> usize {
        self.connection.credit(id.into()).saturating_sub(HEAD)
    }
    /// Send at most `most` bytes of a body, and no more than there is room for, in one frame.
    /// `fill` appends no more than it is told, and says whether that was the end. The result is
    /// how many bytes the frame has. Nothing of a part that fails goes out.
    pub fn send(
        &mut self,
        id: u32,
        most: usize,
        fill: impl FnOnce(&mut Vec<u8>, usize) -> io::Result<bool>,
    ) -> io::Result<usize> {
        let most = most.min(self.room(id));
        self.part.clear();
        self.part.resize(HEAD, 0);
        let is_last = fill(&mut self.part, most)?;
        let size = self.part.len() - HEAD;
        if size > most {
            return Ok(0);
        }
        let mut start = HEAD;
        if size > 0 && !self.is_plain {
            // A length of four bytes (RFC 9000 section 16).
            self.part[1..HEAD].copy_from_slice(&(size as u32 | 0x8000_0000).to_be_bytes());
            self.part[0] = DATA as u8;
            start = 0;
        }
        self.connection.write(id.into(), &self.part[start..]);
        self.idle = self.idle.saturating_sub(EARNED);
        if is_last {
            self.end(id);
        }
        Ok(self.part.len() - start)
    }
}
