//! The side of a server (RFC 9113), which reads and writes nothing itself: the bytes of a client
//! go in, and what they mean and the bytes for the client come out. Whatever a client can repeat
//! or make large has a limit, so that a connection costs no more than its answers are worth.
use super::{
    content, frame, grant, headers, hpack, parting::Parting, Block, Decoder, CONTINUATION, DATA,
    END, END_HEADERS, FIRST_WINDOW, FRAME, GOAWAY, HEADERS, PING, PREFACE, PRIORITY,
    PRIORITY_UPDATE, PUSH_PROMISE, RST_STREAM, SETTINGS, WINDOW_UPDATE,
};
use crate::{fields::Field, priority::Priority};
use std::{
    collections::{BTreeMap, VecDeque},
    io,
    time::Instant,
};

/// Error codes (section 7).
pub const NO_ERROR: u32 = 0;
pub const PROTOCOL_ERROR: u32 = 1;
const FLOW_CONTROL_ERROR: u32 = 3;
const STREAM_CLOSED: u32 = 5;
const FRAME_SIZE_ERROR: u32 = 6;
const REFUSED_STREAM: u32 = 7;
const COMPRESSION_ERROR: u32 = 9;
const ENHANCE_YOUR_CALM: u32 = 11;

/// The largest window (section 6.9.1).
const WIDEST: i64 = (1 << 31) - 1;
/// How many frames may come that ask for no answer and give none room, beyond those that the
/// answers so far make up for. A client that cancels what it asked for is dearer.
const IDLE: u32 = 1000;
const CANCELED: u32 = 4;
const EARNED: u32 = 4;
/// How many streams that ended here first are remembered, since the client may not know yet.
const CUT: usize = 64;
/// What a PING carries that finds out whether the client knows that the connection ends.
const KNOWS: &[u8; 8] = b"the end?";

/// What a client may do.
#[derive(Clone, Copy)]
pub struct Limits {
    /// The streams at a time.
    pub streams: u32,
    /// The bytes of a body that come before the caller asks for more of them.
    pub window: u32,
    /// The bytes of a name or of a value, and those of all fields of a request.
    pub field: usize,
    pub fields: usize,
}

/// What a client wants.
#[derive(Debug, PartialEq)]
pub enum Event {
    Request {
        stream: u32,
        fields: Vec<Field>,
        /// The bytes of its header block.
        size: usize,
        /// Whether no body follows.
        has_ended: bool,
    },
    /// A part of a body, or the fields behind it, as no bytes.
    Data {
        stream: u32,
        bytes: Vec<u8>,
        has_ended: bool,
    },
    /// The stream is over, because the client says so, or for what it did.
    Reset(u32, Option<&'static str>),
    /// There were too many streams for another one.
    Refused,
    /// The client has another place in mind for an answer than its request said.
    Priority(u32, Priority),
}

/// Why a connection is over.
#[derive(Debug, PartialEq)]
pub struct Failure {
    pub code: u32,
    pub why: String,
    /// Whether it came in the fields of a request.
    pub in_request: bool,
}
fn fail<T>(code: u32, why: impl Into<String>) -> Result<T, Failure> {
    Err(Failure {
        code,
        why: format!("client {}", why.into()),
        in_request: false,
    })
}

struct Stream {
    /// What may go to the client, and what it may still send.
    room: i64,
    credit: i64,
    has_ended: bool,
}

pub struct Server {
    limits: Limits,
    /// What waits to go to the client.
    pub out: Vec<u8>,
    /// The part of a frame that is here, and whether there are whole ones, behind a stream that is
    /// over.
    input: Vec<u8>,
    has_more: bool,
    has_begun: bool,
    decoder: Decoder,
    block: Option<Block>,
    streams: BTreeMap<u32, Stream>,
    /// The answers whose end is among what waits to go out, which the client still counts.
    unsent: usize,
    /// How many requests may still come.
    left: usize,
    cut: VecDeque<u32>,
    /// What came about streams that are not open yet.
    ahead: BTreeMap<u32, Priority>,
    /// The last stream of the client, and the last one that gets an answer, once no other will.
    last: u32,
    end: Option<u32>,
    /// How many requests may still come that the client sent before it knew that the connection
    /// ends, once this side said so.
    late: Option<usize>,
    parting: Parting,
    /// What may go to the client in all, and what came from it since it last got more room.
    room: i64,
    used: i64,
    /// The client's settings: the window of a new stream, and the largest frame.
    first: i64,
    frame: usize,
    /// Whether the client wants a smaller table than the one that no answer uses.
    shrinks: bool,
    idle: u32,
    is_over: bool,
}

impl Server {
    pub fn new(limits: Limits) -> Self {
        let mut out = Vec::new();
        // The last one says that the ranks of RFC 7540 do not count here (RFC 9218 section 2.1).
        let settings = [(3u16, limits.streams), (4, limits.window), (9, 1)]
            .map(|(id, value)| [&id.to_be_bytes()[..], &value.to_be_bytes()].concat())
            .concat();
        frame(&mut out, SETTINGS, 0, 0, &settings);
        grant(&mut out, 0, WIDEST - FIRST_WINDOW);
        Self {
            limits,
            out,
            input: Vec::new(),
            has_more: false,
            has_begun: false,
            decoder: Decoder::default(),
            block: None,
            streams: BTreeMap::new(),
            unsent: 0,
            left: usize::MAX,
            cut: VecDeque::new(),
            ahead: BTreeMap::new(),
            last: 0,
            end: None,
            late: None,
            parting: Parting::default(),
            room: FIRST_WINDOW,
            used: 0,
            first: FIRST_WINDOW,
            frame: FRAME,
            shrinks: false,
            idle: 0,
            is_over: false,
        }
    }
    /// Say before the next input how many requests may still come, of which the last one ends the
    /// connection, and how many streams are over for the client or here while there is still work
    /// with them. Those count as open, so that a client that does not read, or that cancels what it
    /// asked for, cannot begin any number of them.
    pub fn allow(&mut self, left: usize, unsent: usize) {
        (self.left, self.unsent) = (left, unsent);
    }
    /// Whether a request has begun, and the rest of its fields is not here.
    pub fn is_in_request(&self) -> bool {
        let begins = self.has_begun && self.end.is_none();
        self.block.is_some() || begins && self.input.len() >= 9 && self.input[3] == HEADERS
    }
    /// Whether an answer can still go to this stream.
    pub fn is_open(&self, stream: u32) -> bool {
        self.streams.contains_key(&stream)
    }
    /// Let the client send more of a body, so that so many bytes may come.
    pub fn grant(&mut self, id: u32, room: u32) {
        let Some(stream) = self.streams.get_mut(&id).filter(|own| !own.has_ended) else {
            return;
        };
        let more = i64::from(room).min(WIDEST) - stream.credit;
        // Many small steps would cost more frames than they carry bytes.
        if more > i64::from(room) / 2 {
            stream.credit += more;
            grant(&mut self.out, id, more);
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
    /// Whether none of the client's requests can be on their way any more.
    pub fn is_settled(&self) -> bool {
        self.late.is_none() || self.end.is_some()
    }

    /// Take what the client sent, up to a stream that is over ahead of its answer. What the caller
    /// still has to do for that one can count against the next, so that the rest waits for `allow`,
    /// and for a call without input. After a failure the client knows why, and nothing else counts.
    pub fn take(&mut self, input: &[u8], events: &mut Vec<Event>) -> Result<(), Failure> {
        if self.is_over {
            return Ok(());
        }
        let result = self.parse(input, events);
        if let Err(failure) = &result {
            self.leave(failure.code);
            self.is_over = true;
            self.streams.clear();
            self.input = Vec::new();
            self.has_more = false;
        }
        result
    }
    /// Whether some of the input waits for another call.
    pub fn has_more(&self) -> bool {
        self.has_more
    }
    fn parse(&mut self, input: &[u8], events: &mut Vec<Event>) -> Result<(), Failure> {
        self.has_more = false;
        let start = events.len();
        let mut input = match self.input.is_empty() {
            true => input.to_vec(),
            false => {
                self.input.extend(input);
                std::mem::take(&mut self.input)
            }
        };
        let mut at = 0;
        if !self.has_begun {
            let count = input.len().min(PREFACE.len());
            if input[..count] != PREFACE[..count] {
                return Err(Failure {
                    code: PROTOCOL_ERROR,
                    why: "invalid connection preface".into(),
                    in_request: false,
                });
            }
            if count == PREFACE.len() {
                (self.has_begun, at) = (true, count);
            }
        }
        while let Some(&[a, b, c, kind, flags, d, e, f, g]) =
            input[at..].first_chunk::<9>().filter(|_| self.has_begun)
        {
            let size = u32::from_be_bytes([0, a, b, c]) as usize;
            if size > FRAME {
                return fail(
                    FRAME_SIZE_ERROR,
                    format!("sent too large frame with length {size}"),
                );
            }
            let Some(payload) = input.get(at + 9..at + 9 + size) else {
                break;
            };
            let stream = u32::from_be_bytes([d & 127, e, f, g]);
            self.receive(kind, flags, stream, payload, events)?;
            at += 9 + size;
            let is_reset = |event: &Event| matches!(event, Event::Reset(..));
            if events[start..].last().is_some_and(is_reset) {
                self.has_more = at < input.len();
                break;
            }
        }
        if at < input.len() {
            input.drain(..at);
            self.input = input;
        }
        Ok(())
    }

    /// Count a frame that brings no answer closer.
    fn spend(&mut self, cost: u32) -> Result<(), Failure> {
        self.idle += cost;
        match self.idle > IDLE {
            true => fail(
                ENHANCE_YOUR_CALM,
                "sent too many frames: http2 flood detected",
            ),
            false => Ok(()),
        }
    }
    fn receive(
        &mut self,
        kind: u8,
        flags: u8,
        id: u32,
        payload: &[u8],
        events: &mut Vec<Event>,
    ) -> Result<(), Failure> {
        const NAMES: [&str; 9] = [
            "DATA",
            "HEADERS",
            "PRIORITY",
            "RST_STREAM",
            "SETTINGS",
            "PUSH_PROMISE",
            "PING",
            "GOAWAY",
            "WINDOW_UPDATE",
        ];
        if let Some(block) = &self.block {
            if kind != CONTINUATION {
                return fail(
                    PROTOCOL_ERROR,
                    "sent inappropriate frame while CONTINUATION was expected",
                );
            }
            if id != block.stream {
                return fail(
                    PROTOCOL_ERROR,
                    "sent CONTINUATION frame with incorrect identifier",
                );
            }
        }
        let name = match kind {
            PRIORITY_UPDATE => "PRIORITY_UPDATE",
            _ => NAMES.get(usize::from(kind)).copied().unwrap_or_default(),
        };
        // These are about the connection, and the others about a stream.
        let is_misplaced = match kind {
            SETTINGS | PING | GOAWAY | PRIORITY_UPDATE => id != 0,
            DATA | PRIORITY | RST_STREAM => id == 0,
            _ => false,
        };
        // Nothing but a request, or a word about its rank, comes for a stream that is not open
        // yet (section 5.1).
        let is_early = id > self.last || id != 0 && id % 2 == 0;
        if is_misplaced || is_early && matches!(kind, DATA | RST_STREAM | WINDOW_UPDATE) {
            return fail(
                PROTOCOL_ERROR,
                format!("sent {name} frame with incorrect identifier"),
            );
        }
        let is_right = match kind {
            PRIORITY => payload.len() == 5,
            RST_STREAM | WINDOW_UPDATE => payload.len() == 4,
            PING => payload.len() == 8,
            GOAWAY => payload.len() >= 8,
            PRIORITY_UPDATE => payload.len() >= 4,
            SETTINGS if flags & END != 0 => payload.is_empty(),
            SETTINGS => payload.len() % 6 == 0,
            _ => true,
        };
        if !is_right {
            let size = payload.len();
            return fail(
                FRAME_SIZE_ERROR,
                format!("sent {name} frame with incorrect length {size}"),
            );
        }
        match kind {
            DATA => self.data(flags, id, payload, events),
            HEADERS => self.header(flags, id, payload, events),
            CONTINUATION => {
                self.spend(1)?;
                let Some(mut block) = self.block.take() else {
                    return fail(PROTOCOL_ERROR, "sent unexpected CONTINUATION frame");
                };
                block.bytes.extend(payload);
                self.go_on(block, flags, events)
            }
            RST_STREAM if self.streams.remove(&id).is_some() => {
                self.parting.go(self.streams.len(), Instant::now());
                events.push(Event::Reset(id, None));
                self.spend(CANCELED)
            }
            SETTINGS if flags & END == 0 => {
                self.settings(payload, events)?;
                self.spend(1)
            }
            PUSH_PROMISE => fail(PROTOCOL_ERROR, "sent PUSH_PROMISE frame"),
            PING if flags & END != 0 && self.late.is_some() && payload == KNOWS => {
                self.leave(NO_ERROR);
                Ok(())
            }
            PING if flags & END == 0 => {
                frame(&mut self.out, PING, END, 0, payload);
                self.spend(1)
            }
            WINDOW_UPDATE => {
                self.widen(id, payload, events)?;
                self.spend(1)
            }
            PRIORITY_UPDATE => {
                self.rank(payload, events)?;
                self.spend(1)
            }
            // Ranks have no part in the present protocol, and those of extensions mean nothing.
            _ => self.spend(1),
        }
    }

    /// Take the place that an answer is to have, which can come ahead of the request.
    fn rank(&mut self, payload: &[u8], events: &mut Vec<Event>) -> Result<(), Failure> {
        let Some((&[a, b, c, d], value)) = payload.split_first_chunk() else {
            return Ok(());
        };
        let id = u32::from_be_bytes([a & 127, b, c, d]);
        // Streams with an even number are pushed ones, of which there are none.
        if id % 2 == 0 {
            return fail(
                PROTOCOL_ERROR,
                "sent PRIORITY_UPDATE frame for an incorrect stream",
            );
        }
        let Some(own) = Priority::read(value) else {
            return Ok(());
        };
        let has_room = self.ahead.len() < self.limits.streams as usize;
        if self.streams.contains_key(&id) {
            events.push(Event::Priority(id, own));
        } else if id > self.last && (has_room || self.ahead.contains_key(&id)) {
            self.ahead.insert(id, own);
        }
        Ok(())
    }

    /// End a stream for what its client did, without harm to the others.
    fn punish(&mut self, id: u32, code: u32, why: &'static str, events: &mut Vec<Event>) {
        self.reset(id, code);
        events.push(Event::Reset(id, Some(why)));
    }
    fn data(
        &mut self,
        flags: u8,
        id: u32,
        payload: &[u8],
        events: &mut Vec<Event>,
    ) -> Result<(), Failure> {
        let size = payload.len() as i64;
        let has_ended = flags & END != 0;
        // What the window of the connection loses it gets back, whoever the bytes were for.
        self.used += size;
        if self.used > WIDEST / 2 {
            grant(&mut self.out, 0, self.used);
            self.used = 0;
        }
        let Ok(content) = content(DATA, flags, payload) else {
            return fail(
                PROTOCOL_ERROR,
                format!("sent padded DATA frame with incorrect length: {size}"),
            );
        };
        if content.is_empty() && !has_ended {
            self.spend(1)?;
        }
        let Some(stream) = self.streams.get_mut(&id) else {
            return Ok(());
        };
        stream.credit -= size;
        if stream.has_ended {
            self.punish(id, STREAM_CLOSED, "sent a body behind its end", events);
        } else if stream.credit < 0 {
            self.punish(id, FLOW_CONTROL_ERROR, "violated flow control", events);
        } else {
            stream.has_ended = has_ended;
            events.push(Event::Data {
                stream: id,
                bytes: content.to_vec(),
                has_ended,
            });
        }
        Ok(())
    }

    fn header(
        &mut self,
        flags: u8,
        id: u32,
        payload: &[u8],
        events: &mut Vec<Event>,
    ) -> Result<(), Failure> {
        let Ok(content) = content(HEADERS, flags, payload) else {
            let size = payload.len();
            return fail(
                PROTOCOL_ERROR,
                format!("sent HEADERS frame with incorrect length {size}"),
            );
        };
        // Behind a body there can be more fields.
        let is_known = match self.streams.get(&id) {
            Some(stream) => !stream.has_ended,
            None => self.cut.contains(&id),
        };
        if !is_known && (id % 2 == 0 || id <= self.last) {
            let last = self.last;
            return fail(
                PROTOCOL_ERROR,
                format!("sent HEADERS frame with incorrect identifier {id}, the last was {last}"),
            );
        }
        let block = Block {
            stream: id,
            end: flags & END != 0,
            bytes: content.to_vec(),
            frames: 0,
        };
        self.go_on(block, flags, events)
    }
    /// Go on with the fields of a stream, as far as they are here.
    fn go_on(&mut self, block: Block, flags: u8, events: &mut Vec<Event>) -> Result<(), Failure> {
        let limits = self.limits;
        let id = block.stream;
        let known = self.last;
        // A request that is refused counts as one that was seen: a client may send the others
        // again by itself (section 6.8), and this one would only fail in the same way.
        self.last = known.max(id);
        let fail_here = |code, why: &str| {
            Err(Failure {
                code,
                why: format!("client sent {why}"),
                in_request: true,
            })
        };
        if block.bytes.len() > limits.fields {
            return fail_here(ENHANCE_YOUR_CALM, "too large header");
        }
        if flags & END_HEADERS == 0 {
            self.last = known;
            self.block = Some(block);
            return Ok(());
        }
        // Even fields that nobody wants change the table.
        let fields = match self.decoder.decode_within(&block.bytes, limits.fields) {
            Ok(fields) => fields,
            Err(hpack::TOO_LARGE) => return fail_here(ENHANCE_YOUR_CALM, "too large header"),
            Err(fault) => {
                let why = format!("invalid header block ({fault})");
                return fail_here(COMPRESSION_ERROR, &why);
            }
        };
        let is_large = |(name, value): &Field| name.len().max(value.len()) > limits.field;
        if fields.iter().any(is_large) {
            return fail_here(ENHANCE_YOUR_CALM, "too large header field");
        }
        let has_ended = block.end;
        if id <= known {
            let Some(stream) = self.streams.get_mut(&id) else {
                return self.spend(1);
            };
            // Nothing can follow them (section 8.1).
            if !has_ended {
                self.punish(id, PROTOCOL_ERROR, "sent a header inside of a body", events);
                return Ok(());
            }
            stream.has_ended = true;
            events.push(Event::Data {
                stream: id,
                bytes: Vec::new(),
                has_ended,
            });
            return Ok(());
        }
        // The client learns, or knows already, that this one gets no answer.
        if self.end.is_some() {
            return self.spend(1);
        }
        if self.streams.len() + self.unsent >= self.limits.streams as usize {
            self.reset(id, REFUSED_STREAM);
            events.push(Event::Refused);
            return self.spend(CANCELED);
        }
        // A client that does not know the window yet has the usual one.
        let credit = i64::from(limits.window).max(FIRST_WINDOW);
        self.streams.insert(
            id,
            Stream {
                room: self.first,
                credit,
                has_ended,
            },
        );
        events.push(Event::Request {
            stream: id,
            fields,
            size: block.bytes.len(),
            has_ended,
        });
        // Streams with a lower number cannot open any more.
        let later = self.ahead.split_off(&(id + 1));
        let own = std::mem::replace(&mut self.ahead, later).remove(&id);
        events.extend(own.map(|own| Event::Priority(id, own)));
        self.left = self.left.saturating_sub(1);
        self.parting.come(self.streams.len());
        if let Some(late) = &mut self.late {
            *late = late.saturating_sub(1);
            if *late == 0 {
                self.leave(NO_ERROR);
            }
        } else if self.left == 0 && self.parting.is_last(Instant::now()) {
            self.warn();
        }
        Ok(())
    }

    fn settings(&mut self, payload: &[u8], events: &mut Vec<Event>) -> Result<(), Failure> {
        for part in payload.chunks_exact(6) {
            let id = u16::from_be_bytes([part[0], part[1]]);
            let value = u32::from_be_bytes([part[2], part[3], part[4], part[5]]);
            let bad = |code, name: &str| {
                let text = format!("sent SETTINGS frame with incorrect {name} value {value}");
                fail(code, text)
            };
            match id {
                1 => self.shrinks |= value < 4096,
                2 if value > 1 => return bad(PROTOCOL_ERROR, "ENABLE_PUSH"),
                4 if i64::from(value) > WIDEST => {
                    return bad(FLOW_CONTROL_ERROR, "INITIAL_WINDOW_SIZE");
                }
                4 => {
                    // It counts for the streams that are open too (section 6.9.2).
                    let more = i64::from(value) - self.first;
                    self.first = i64::from(value);
                    let mut wide = Vec::new();
                    for (id, stream) in &mut self.streams {
                        stream.room += more;
                        if stream.room > WIDEST {
                            wide.push(*id);
                        }
                    }
                    for id in wide {
                        self.punish(id, FLOW_CONTROL_ERROR, "violated flow control", events);
                    }
                }
                5 if !(1 << 14..1 << 24).contains(&value) => {
                    return bad(PROTOCOL_ERROR, "MAX_FRAME_SIZE");
                }
                5 => self.frame = value as usize,
                9 if value > 1 => return bad(PROTOCOL_ERROR, "NO_RFC7540_PRIORITIES"),
                _ => (),
            }
        }
        frame(&mut self.out, SETTINGS, END, 0, &[]);
        Ok(())
    }
    fn widen(&mut self, id: u32, payload: &[u8], events: &mut Vec<Event>) -> Result<(), Failure> {
        let more = payload
            .iter()
            .fold(0, |sum, byte| sum << 8 | i64::from(*byte))
            & WIDEST;
        if more == 0 {
            return fail(
                PROTOCOL_ERROR,
                "sent WINDOW_UPDATE frame with incorrect window increment 0",
            );
        }
        if id == 0 {
            if self.room + more > WIDEST {
                return fail(
                    FLOW_CONTROL_ERROR,
                    format!("violated connection flow control: window increment {more}"),
                );
            }
            self.room += more;
        } else if let Some(stream) = self.streams.get_mut(&id) {
            stream.room += more;
            if stream.room > WIDEST {
                self.punish(id, FLOW_CONTROL_ERROR, "violated flow control", events);
            }
        }
        Ok(())
    }

    /// Say that the connection ends, but not yet which request is the last one. Others can be on
    /// their way, and a client cannot always send those again. Once it has answered the PING, all
    /// that it sent before it knew are here (section 6.8).
    fn warn(&mut self) {
        self.late = Some(self.limits.streams as usize);
        let payload = [(WIDEST as u32).to_be_bytes(), NO_ERROR.to_be_bytes()].concat();
        frame(&mut self.out, GOAWAY, 0, 0, &payload);
        frame(&mut self.out, PING, 0, 0, KNOWS);
    }
    /// Say that no request behind those that are here gets an answer.
    pub fn leave(&mut self, code: u32) {
        if self.is_over || self.end.is_some() && code == NO_ERROR {
            return;
        }
        let last = *self.end.get_or_insert(self.last);
        let payload = [last.to_be_bytes(), code.to_be_bytes()].concat();
        frame(&mut self.out, GOAWAY, 0, 0, &payload);
    }
    /// End a stream before its answer does.
    pub fn reset(&mut self, id: u32, code: u32) {
        frame(&mut self.out, RST_STREAM, 0, id, &code.to_be_bytes());
        self.streams.remove(&id);
        self.parting.go(self.streams.len(), Instant::now());
        self.cut.push_back(id);
        if self.cut.len() > CUT {
            self.cut.pop_front();
        }
    }
    /// The last frame of an answer is there.
    fn end(&mut self, id: u32) {
        match self.streams.get(&id) {
            // The client need not send the rest of a body that nobody wants.
            Some(stream) if !stream.has_ended => self.reset(id, NO_ERROR),
            _ => drop(self.streams.remove(&id)),
        }
        self.parting.go(self.streams.len(), Instant::now());
    }
    /// Send the fields of an answer, or those behind its body. The answer is how many bytes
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
        let mut block = Vec::new();
        if std::mem::take(&mut self.shrinks) {
            // The table is empty, and stays so (RFC 7541 section 4.2).
            block.push(0x20);
        }
        for (name, value) in fields {
            hpack::encode_short(&mut block, name, value);
        }
        let start = self.out.len();
        headers(&mut self.out, id, &block, is_last);
        let size = self.out.len() - start;
        if is_last {
            self.idle = self.idle.saturating_sub(EARNED);
            self.end(id);
        }
        size
    }
    /// How many bytes of a body may go to a stream.
    pub fn room(&self, id: u32) -> usize {
        let room = self.streams.get(&id).map_or(0, |stream| stream.room);
        usize::try_from(room.min(self.room)).unwrap_or(0)
    }
    /// Send at most `most` bytes of a body, and no more than there is room for, in one frame.
    /// `fill` appends no more than it is told, and says whether that was the end. The answer is
    /// how many bytes the frame has. Nothing of a part that fails goes out.
    pub fn send(
        &mut self,
        id: u32,
        most: usize,
        fill: impl FnOnce(&mut Vec<u8>, usize) -> io::Result<bool>,
    ) -> io::Result<usize> {
        let start = self.out.len();
        let most = most.min(self.room(id)).min(self.frame);
        frame(&mut self.out, DATA, 0, id, &[]);
        let result = fill(&mut self.out, most);
        let size = self.out.len() - start - 9;
        let is_last = matches!(result, Ok(true));
        if result.is_err() || size > most || size == 0 && !is_last {
            self.out.truncate(start);
            return result.map(|_| 0);
        }
        self.out[start..start + 3].copy_from_slice(&(size as u32).to_be_bytes()[1..]);
        self.out[start + 4] = if is_last { END } else { 0 };
        self.room -= size as i64;
        if let Some(stream) = self.streams.get_mut(&id) {
            stream.room -= size as i64;
        }
        self.idle = self.idle.saturating_sub(EARNED);
        if is_last {
            self.end(id);
        }
        Ok(size + 9)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LIMITS: Limits = Limits {
        streams: 3,
        window: 100,
        field: 1000,
        fields: 3000,
    };
    fn block(fields: &[(&str, &str)]) -> Vec<u8> {
        let mut out = Vec::new();
        for (name, value) in fields {
            hpack::encode(&mut out, name.as_bytes(), value.as_bytes());
        }
        out
    }
    fn get() -> Vec<u8> {
        block(&[(":method", "GET"), (":path", "/a")])
    }
    fn begun() -> Server {
        let mut server = Server::new(LIMITS);
        server.take(PREFACE, &mut Vec::new()).unwrap();
        server.out.clear();
        server
    }
    /// The kind, the flags, the stream, and the payload of each frame.
    fn frames(mut bytes: &[u8]) -> Vec<(u8, u8, u32, Vec<u8>)> {
        let mut all = Vec::new();
        while !bytes.is_empty() {
            let next = super::super::Frame::read(&mut bytes).unwrap();
            all.push((next.kind, next.flags, next.stream, next.payload));
        }
        all
    }
    fn code(server: &mut Server, kind: u8, flags: u8, id: u32, payload: &[u8]) -> Option<u32> {
        let mut input = Vec::new();
        frame(&mut input, kind, flags, id, payload);
        let failure = server.take(&input, &mut Vec::new()).err()?;
        let last = frames(&server.out).pop().unwrap();
        assert_eq!(
            (last.0, &last.3[4..]),
            (GOAWAY, &failure.code.to_be_bytes()[..])
        );
        Some(failure.code)
    }

    /// An answer takes turns with another one, as each has room, and one byte after the other
    /// of the client is as good as all of them at once.
    #[test]
    fn requests_and_answers() {
        let mut input = PREFACE.to_vec();
        frame(
            &mut input,
            SETTINGS,
            0,
            0,
            &[0, 4, 0, 0, 0, 5, 0, 1, 0, 0, 0, 0],
        );
        frame(&mut input, HEADERS, END, 1, &get()[..1]);
        frame(&mut input, CONTINUATION, END_HEADERS, 1, &get()[1..]);
        frame(&mut input, HEADERS, END_HEADERS, 3, &get());
        frame(&mut input, DATA, 0, 3, b"abc");
        frame(
            &mut input,
            HEADERS,
            END | END_HEADERS,
            3,
            &block(&[("x", "y")]),
        );
        for step in [1, input.len()] {
            let mut server = Server::new(LIMITS);
            let mut events = Vec::new();
            for part in input.chunks(step) {
                server.take(part, &mut events).unwrap();
            }
            let request = |stream, has_ended| Event::Request {
                stream,
                fields: vec![
                    (b":method".to_vec(), b"GET".to_vec()),
                    (b":path".to_vec(), b"/a".to_vec()),
                ],
                size: get().len(),
                has_ended,
            };
            let data = |bytes: &[u8], has_ended| Event::Data {
                stream: 3,
                bytes: bytes.to_vec(),
                has_ended,
            };
            let all = [
                request(1, true),
                request(3, false),
                data(b"abc", false),
                data(b"", true),
            ];
            assert_eq!(events, all);
            server.out.clear();
            server.respond(1, [(&b":status"[..], &b"200"[..])], false);
            let fill = |out: &mut Vec<u8>, most: usize| {
                out.extend(&b"hello"[..most.min(5)]);
                Ok(false)
            };
            assert_eq!(server.send(1, 3, fill).unwrap(), 12);
            assert_eq!(server.send(1, 9, fill).unwrap(), 11);
            assert_eq!((server.room(1), server.room(3)), (0, 5));
            assert_eq!(server.send(3, 9, |_, _| Ok(true)).unwrap(), 9);
            assert_eq!((server.is_open(1), server.is_open(3)), (true, false));
            let want = [
                (HEADERS, END_HEADERS, 1, b"\x20\x88".to_vec()),
                (DATA, 0, 1, b"hel".to_vec()),
                (DATA, 0, 1, b"he".to_vec()),
                (DATA, END, 3, Vec::new()),
            ];
            assert_eq!(frames(&server.out), want);
        }
    }

    /// A client gets more room for a body once that is worth a frame.
    #[test]
    fn room_for_a_body() {
        let mut input = PREFACE.to_vec();
        frame(&mut input, HEADERS, END_HEADERS, 1, &get());
        frame(&mut input, DATA, 0, 1, &[0; 1000]);
        let mut server = Server::new(LIMITS);
        server.take(&input, &mut Vec::new()).unwrap();
        server.out.clear();
        server.grant(1, 65535);
        assert!(server.out.is_empty());
        server.grant(1, 1 << 20);
        let more = ((1u32 << 20) - 64535).to_be_bytes().to_vec();
        assert_eq!(frames(&server.out), [(WINDOW_UPDATE, 0, 1, more)]);
    }

    #[test]
    fn what_ends_a_connection() {
        for (kind, flags, id, payload, want) in [
            (DATA, 0, 1, &b"x"[..], PROTOCOL_ERROR),
            (HEADERS, 5, 2, b"\x82", PROTOCOL_ERROR),
            (HEADERS, 5, 1, b"\x80", COMPRESSION_ERROR),
            (HEADERS, 13, 1, b"\xff\x82", PROTOCOL_ERROR),
            (PRIORITY, 0, 1, b"1234", FRAME_SIZE_ERROR),
            (RST_STREAM, 0, 1, b"\0\0\0\x08", PROTOCOL_ERROR),
            (SETTINGS, 1, 0, b"123456", FRAME_SIZE_ERROR),
            (SETTINGS, 0, 0, b"\0\x02\0\0\0\x02", PROTOCOL_ERROR),
            (SETTINGS, 0, 0, b"\0\x04\x80\0\0\0", FLOW_CONTROL_ERROR),
            (SETTINGS, 0, 0, b"\0\x05\0\0\0\x01", PROTOCOL_ERROR),
            (PUSH_PROMISE, 4, 1, b"\0\0\0\x02", PROTOCOL_ERROR),
            (PING, 0, 1, b"12345678", PROTOCOL_ERROR),
            (WINDOW_UPDATE, 0, 0, b"\0\0\0\0", PROTOCOL_ERROR),
            (WINDOW_UPDATE, 0, 0, b"\x7f\xff\xff\xff", FLOW_CONTROL_ERROR),
            (CONTINUATION, 4, 1, b"", PROTOCOL_ERROR),
        ] {
            let got = code(&mut begun(), kind, flags, id, payload);
            assert_eq!(got, Some(want), "{kind} {payload:?}");
        }
        let mut server = begun();
        assert_eq!(code(&mut server, HEADERS, END, 1, &get()), None);
        assert_eq!(code(&mut server, PING, 0, 0, b"12345678"), Some(1));
        let failure = Server::new(LIMITS).take(b"GET / HTTP/1.1", &mut Vec::new());
        assert_eq!(failure.unwrap_err().code, PROTOCOL_ERROR);
    }

    /// A client may repeat each of these for ever, and make its fields as large as it likes.
    #[test]
    fn what_a_client_can_repeat() {
        let once = |kind, flags, id, payload: &[u8]| {
            let mut out = Vec::new();
            frame(&mut out, kind, flags, id, payload);
            out
        };
        let ask = |id| once(HEADERS, END | END_HEADERS, id, &get());
        type Part<'a> = &'a dyn Fn(u32) -> Vec<u8>;
        let parts: [(&str, Part<'_>); 9] = [
            ("pings", &|_| once(PING, 0, 0, b"12345678")),
            ("settings", &|_| once(SETTINGS, 0, 0, &[])),
            ("ranks", &|_| once(PRIORITY, 0, 1, &[0; 5])),
            ("windows", &|_| once(WINDOW_UPDATE, 0, 0, &[0, 0, 0, 1])),
            ("unknown", &|_| once(99, 0, 0, &[])),
            ("canceled", &|i| match i % 2 {
                0 => ask(i + 1),
                _ => once(RST_STREAM, 0, i, &[0; 4]),
            }),
            ("refused", &|i| ask(2 * i + 1)),
            ("no data", &|i| match i {
                0 => once(HEADERS, END_HEADERS, 1, &get()),
                _ => once(DATA, 0, 1, &[]),
            }),
            ("no fields", &|i| match i {
                0 => once(HEADERS, 0, 1, &get()),
                _ => once(CONTINUATION, 0, 1, &[]),
            }),
        ];
        for (what, part) in parts {
            let mut server = begun();
            let mut is_over = false;
            for i in 0..5000 {
                let mut events = Vec::new();
                if server.take(&part(i), &mut events).is_err() {
                    is_over = true;
                    break;
                }
                // An answer that has only begun makes up for nothing.
                for event in events {
                    if let Event::Request { stream, .. } = event {
                        server.respond(stream, [(&b":status"[..], &b"200"[..])], false);
                    }
                }
            }
            assert!(is_over, "{what}");
            assert!(server.out.len() < 20_000 && server.streams.is_empty());
            let last = frames(&server.out).pop().unwrap();
            assert_eq!(last.3[4..], ENHANCE_YOUR_CALM.to_be_bytes(), "{what}");
        }
        for fields in [&[("x", 1001)][..], &[("x", 990), ("y", 990), ("z", 990)]] {
            let texts: Vec<_> = fields
                .iter()
                .map(|(n, size)| (*n, "v".repeat(*size)))
                .collect();
            let texts: Vec<_> = texts.iter().map(|(n, v)| (*n, &v[..])).collect();
            let mut server = begun();
            let got = code(&mut server, HEADERS, 5, 1, &block(&texts));
            assert_eq!(got, Some(ENHANCE_YOUR_CALM));
            // The stream is named, or the client sends the same again over a new connection.
            let goodbye = frames(&server.out).pop().unwrap();
            assert_eq!(goodbye.3[..4], 1u32.to_be_bytes());
        }
    }

    /// What ends one stream leaves the others alone, and what still comes for it does no harm.
    #[test]
    fn what_ends_a_stream() {
        let mut server = begun();
        let mut input = Vec::new();
        for id in [1, 3, 5, 7] {
            frame(&mut input, HEADERS, END_HEADERS, id, &get());
        }
        frame(&mut input, WINDOW_UPDATE, 0, 1, &[0x7f, 255, 255, 255]);
        frame(&mut input, DATA, END, 3, b"a");
        frame(&mut input, DATA, 0, 3, b"b");
        frame(&mut input, DATA, 0, 1, b"c");
        frame(&mut input, HEADERS, END | END_HEADERS, 1, &get());
        let mut events = Vec::new();
        server.take(&input, &mut events).unwrap();
        while server.has_more() {
            server.take(&[], &mut events).unwrap();
        }
        let reset = |id: u32, code: u32| (RST_STREAM, 0, id, code.to_be_bytes().to_vec());
        let want = [
            reset(7, REFUSED_STREAM),
            reset(1, FLOW_CONTROL_ERROR),
            reset(3, STREAM_CLOSED),
        ];
        assert_eq!(frames(&server.out), want);
        assert_eq!(server.streams.len(), 1);
        // An answer that is over before the body is ends both.
        server.out.clear();
        server.respond(5, [(&b":status"[..], &b"404"[..])], true);
        assert_eq!(frames(&server.out).last(), Some(&reset(5, NO_ERROR)));
        // Behind a goodbye nothing begins, and the table of the client goes on.
        server.leave(NO_ERROR);
        server.out.clear();
        events.clear();
        let mut input = Vec::new();
        frame(&mut input, HEADERS, END | END_HEADERS, 9, &get());
        server.take(&input, &mut events).unwrap();
        assert!(events.is_empty() && server.out.is_empty() && server.streams.is_empty());
    }

    /// What the client sent before it knew that the connection ends still gets an answer, and no
    /// other does. With several requests at once, all of that waits for a quiet moment.
    #[test]
    fn how_many_requests() {
        let ask = |ids: &[u32]| {
            let mut input = Vec::new();
            for id in ids {
                frame(&mut input, HEADERS, END | END_HEADERS, *id, &get());
            }
            input
        };
        let mut server = begun();
        let mut events = Vec::new();
        let goodbye = |last: u32| {
            let payload = [last, NO_ERROR].map(u32::to_be_bytes).concat();
            (GOAWAY, 0, 0, payload)
        };
        let warning = [goodbye(WIDEST as u32), (PING, 0, 0, KNOWS.to_vec())];
        server.allow(1, 0);
        server.take(&ask(&[1]), &mut events).unwrap();
        assert_eq!(frames(&server.out), warning);
        assert!(server.is_ending() && !server.is_settled());
        server.out.clear();
        server.take(&ask(&[3]), &mut events).unwrap();
        assert!(server.out.is_empty());
        let mut input = Vec::new();
        frame(&mut input, PING, END, 0, KNOWS);
        input.extend(ask(&[5]));
        server.take(&input, &mut events).unwrap();
        assert_eq!(frames(&server.out), [goodbye(3)]);
        assert!(events.len() == 2 && server.is_settled());
        let mut server = begun();
        events.clear();
        server.allow(2, 0);
        server.take(&ask(&[1, 3, 5]), &mut events).unwrap();
        assert!(events.len() == 3 && server.out.is_empty());
        let latest = server.wake().unwrap();
        for id in [1, 3, 5] {
            server.reset(id, CANCELED);
        }
        server.out.clear();
        let time = server.wake().unwrap();
        assert!(time < latest);
        server.tend(time);
        assert_eq!(frames(&server.out), warning);
        // An answer that is not out yet is no room for another.
        let mut server = begun();
        events.clear();
        server.allow(9, 2);
        server.take(&ask(&[1, 3]), &mut events).unwrap();
        assert!(matches!(
            events[..],
            [Event::Request { .. }, Event::Refused]
        ));
        // What the caller has to do for one that the client canceled can count against the next.
        for unsent in [2, 3] {
            let mut server = begun();
            events.clear();
            let mut input = ask(&[1]);
            frame(&mut input, RST_STREAM, 0, 1, &[0, 0, 0, 8]);
            input.extend(ask(&[3]));
            server.take(&input, &mut events).unwrap();
            assert!(matches!(
                events[..],
                [Event::Request { .. }, Event::Reset(1, None)]
            ));
            assert!(server.has_more());
            server.allow(9, unsent);
            server.take(&[], &mut events).unwrap();
            assert!(!server.has_more());
            assert_eq!(events[2] == Event::Refused, unsent == 3);
        }
    }
    /// The place of an answer can come ahead of its request, and change later. What makes no sense
    /// in such a frame ends the connection, and a value that is none does nothing.
    #[test]
    fn places_of_answers() {
        let update = |id: u32, value: &[u8]| [&id.to_be_bytes()[..], value].concat();
        let mut server = begun();
        let mut input = Vec::new();
        frame(&mut input, PRIORITY_UPDATE, 0, 0, &update(3, b"u=1"));
        frame(&mut input, PRIORITY_UPDATE, 0, 0, &update(3, b"u=0, i"));
        frame(&mut input, PRIORITY_UPDATE, 0, 0, &update(1, b"u=9;"));
        for id in [1, 3] {
            frame(&mut input, HEADERS, END | END_HEADERS, id, &get());
        }
        frame(&mut input, PRIORITY_UPDATE, 0, 0, &update(1, b"u=6"));
        frame(&mut input, PRIORITY_UPDATE, 0, 0, &update(1, b"="));
        let mut events = Vec::new();
        server.take(&input, &mut events).unwrap();
        let ranks = events.iter().filter_map(|event| match event {
            Event::Priority(id, own) => Some((*id, own.rank())),
            _ => None,
        });
        assert_eq!(ranks.collect::<Vec<_>>(), [(1, 7), (3, 2), (1, 13)]);
        for (id, payload, want) in [
            (1, update(1, b""), PROTOCOL_ERROR),
            (0, update(2, b""), PROTOCOL_ERROR),
            (0, vec![0; 3], FRAME_SIZE_ERROR),
        ] {
            let got = code(&mut begun(), PRIORITY_UPDATE, 0, id, &payload);
            assert_eq!(got, Some(want));
        }
    }
    /// A file that got shorter leaves zeros where its bytes would be.
    #[test]
    fn a_part_that_fails() {
        let mut server = begun();
        let mut input = Vec::new();
        frame(&mut input, HEADERS, END | END_HEADERS, 1, &get());
        server.take(&input, &mut Vec::new()).unwrap();
        let room = server.room(1);
        let sent = server.send(1, 100, |out, most| {
            out.extend(vec![0; most]);
            Err(io::ErrorKind::UnexpectedEof.into())
        });
        assert!(sent.is_err() && server.out.is_empty() && server.room(1) == room);
    }
    /// A request begins with the first part of its frame, and nothing else does.
    #[test]
    fn a_request_in_parts() {
        let mut server = begun();
        for (kind, begins) in [(PRIORITY, false), (HEADERS, true)] {
            let mut input = Vec::new();
            let payload = if begins { get() } else { vec![0; 5] };
            frame(&mut input, kind, END | END_HEADERS, 1, &payload);
            let (first, rest) = input.split_at(10);
            server.take(first, &mut Vec::new()).unwrap();
            assert_eq!(server.is_in_request(), begins);
            server.take(rest, &mut Vec::new()).unwrap();
            assert!(!server.is_in_request());
        }
    }

    #[test]
    fn damaged_requests() {
        let mut good = PREFACE.to_vec();
        frame(
            &mut good,
            SETTINGS,
            0,
            0,
            &[0, 4, 0, 0, 1, 0, 0, 5, 0, 0, 64, 1],
        );
        frame(&mut good, HEADERS, 0, 1, &get()[..1]);
        frame(&mut good, CONTINUATION, END_HEADERS, 1, &get()[1..]);
        frame(&mut good, DATA, 8, 1, b"\x02ab\0\0");
        frame(&mut good, WINDOW_UPDATE, 0, 1, &[0, 0, 0, 9]);
        frame(
            &mut good,
            HEADERS,
            5 | 32,
            3,
            &[&[0, 0, 0, 1, 9][..], &get()].concat(),
        );
        frame(&mut good, RST_STREAM, 0, 3, &[0, 0, 0, 8]);
        frame(&mut good, PING, 0, 0, b"12345678");
        frame(&mut good, DATA, END, 1, &[]);
        bu_damage::run("requests", 20_000, 1 << 20, &[good], |bytes| {
            let mut server = Server::new(LIMITS);
            for part in bytes.chunks(50) {
                let mut events = Vec::new();
                if server.take(part, &mut events).is_err() {
                    break;
                }
                for event in events {
                    let Event::Request { stream, .. } = event else {
                        continue;
                    };
                    server.respond(stream, [(&b":status"[..], &b"200"[..])], false);
                    let fill = |out: &mut Vec<u8>, most: usize| {
                        out.extend(vec![7; most.min(300)]);
                        Ok(most > 300)
                    };
                    server.send(stream, 1000, fill).unwrap();
                }
                assert!(server.streams.len() <= 3);
            }
            frames(&server.out);
        });
    }
}
