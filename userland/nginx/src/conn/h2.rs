//! A connection over HTTP/2, with many requests at once. Their answers take turns, a frame of
//! each, and none begins to fill the buffer before the client has taken what was in it.
use super::*;
use crate::request::{Length, Next as Head};
use bu_http::{
    fields::Field,
    h2::server::{Event, Limits, Server, NO_ERROR, PROTOCOL_ERROR},
};

/// How many bytes of frames are made before they go out.
const PART: usize = 1 << 16;
/// The error code for a fault of this side.
const INTERNAL_ERROR: u32 = 2;

pub(super) struct Session {
    server: Server,
    /// How many bytes that wait there went out.
    gone: usize,
    streams: Vec<Stream>,
    /// Whose turn is next.
    turn: usize,
    /// When something has to have happened, apart from the answers.
    limit: Option<Instant>,
    /// Whether the limit is for the rest of a head.
    is_in_head: bool,
    /// Whether the client does not take what goes out, and the limit is for that.
    is_stuck: bool,
}
struct Stream {
    id: u32,
    x: Box<Exchange>,
    work: Work,
    /// When a request that waits goes on, or when the client has to have made room.
    until: Option<Instant>,
    /// Whether limit_rate lets the answer wait.
    is_paused: bool,
    rate: Option<(u64, u64)>,
    /// The bytes of the body of the request.
    size: u64,
}
enum Work {
    /// limit_req lets the request wait.
    Held,
    Answer(Output),
    /// All that the client gets is in the buffer.
    Done,
    /// The file is not what it was.
    Failed,
}

/// How a connection goes on.
enum Next {
    Wait(Interest),
    /// Nothing more goes out, and the client may still be sending.
    End,
    Gone,
}

impl Session {
    pub fn new(settings: &Settings) -> Self {
        let (count, size) = settings.large_client_header_buffers;
        let least = |size: usize| u32::try_from(size).unwrap_or(u32::MAX);
        let server = Server::new(Limits {
            streams: least(settings.http2_max_concurrent_streams),
            window: least(settings.http2_body_preread_size),
            field: size,
            fields: size.saturating_mul(count),
        });
        Self {
            server,
            gone: 0,
            streams: Vec::new(),
            turn: 0,
            limit: None,
            is_in_head: false,
            is_stuck: false,
        }
    }
    pub fn is_idle(&self) -> bool {
        self.streams.is_empty()
    }
    /// Say that no other request gets an answer.
    pub fn leave(&mut self, stream: &mut Channel) {
        self.server.leave(NO_ERROR);
        // If it does not go out now, it does along with the rest.
        let _ = self.flush(stream);
    }
    /// Send what waits. False means that the system has no room for all of it.
    fn flush(&mut self, stream: &mut Channel) -> io::Result<bool> {
        while self.gone < self.server.out.len() {
            match stream.write(&self.server.out[self.gone..]) {
                Ok(count) => self.gone += count,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => (),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => return Ok(false),
                Err(error) => return Err(error),
            }
        }
        if !stream.flush()? {
            return Ok(false);
        }
        self.server.out.clear();
        self.gone = 0;
        for index in (0..self.streams.len()).rev() {
            if matches!(self.streams[index].work, Work::Done) {
                let stream = self.streams.remove(index);
                let is_complete = !stream.x.head.is_empty();
                stream.end(is_complete);
            }
        }
        Ok(true)
    }
    fn position(&self, id: u32) -> Option<usize> {
        self.streams.iter().position(|stream| stream.id == id)
    }
    /// Give up what a client that sends nothing does not need.
    fn rest(&mut self) {
        self.server.out.shrink_to(1 << 12);
    }

    /// Put a frame of each answer that can go on into the buffer, until it is full. False means
    /// that there was none.
    fn fill(&mut self) -> bool {
        let mut has_any = false;
        // How many answers in a row had nothing to send.
        let mut idle = 0;
        while idle < self.streams.len() && self.server.out.len() < PART {
            self.turn = (self.turn + 1) % self.streams.len();
            if self.streams[self.turn].go_on(&mut self.server) {
                (idle, has_any) = (0, true);
            } else {
                idle += 1;
            }
            // One that failed is over, and not to be sent.
            if matches!(self.streams[self.turn].work, Work::Failed) {
                self.streams.remove(self.turn).end(false);
            }
        }
        has_any
    }
    /// End all requests whose connection breaks.
    pub fn close(&mut self, text: Option<&str>) {
        for mut stream in self.streams.drain(..) {
            if let Some(text) = text {
                let doing = match stream.work {
                    Work::Held => "",
                    _ => " while sending response to client",
                };
                stream.x.log(Level::Info, &format!("{text}{doing}"));
            }
            if matches!(stream.work, Work::Held) {
                stream.x.status = 499;
            }
            stream.end(false);
        }
    }
}

impl Stream {
    /// Log the request.
    fn end(mut self, is_complete: bool) {
        self.x.is_complete = is_complete;
        self.x.length = self.x.request.size + self.size;
        write_logs(&mut self.x);
    }
    /// Begin to send an answer, or wait with it.
    fn answer(&mut self, reply: Result<Reply, Duration>, server: &mut Server) {
        let reply = match reply {
            Ok(reply) => reply,
            Err(pause) => {
                self.until = Some(Instant::now() + pause);
                return;
            }
        };
        self.until = None;
        let x = &mut self.x;
        if reply.is_silent {
            x.status = reply.status;
            server.reset(self.id, PROTOCOL_ERROR);
            self.work = Work::Done;
            return;
        }
        let output = reply::finish(x, reply, true);
        let has_trailer = output.has_trailer;
        let is_last = output.is_empty() && !has_trailer;
        let head = std::mem::take(&mut x.head);
        let status = x.status.to_string();
        let first = Some((&b":status"[..], status.as_bytes()));
        let names = names(&head);
        let count = server.respond(
            self.id,
            first.into_iter().chain(fields(&head, &names)),
            is_last,
        );
        x.head = head;
        (x.sent, x.around) = (count as u64, count as u64);
        self.rate = pace(x);
        self.work = match is_last {
            true => Work::Done,
            false => Work::Answer(output),
        };
    }
    /// Send a frame. False means that there is none now.
    fn go_on(&mut self, server: &mut Server) -> bool {
        let Work::Answer(output) = &mut self.work else {
            return false;
        };
        let x = &mut self.x;
        let settings = x.settings();
        let now = Instant::now();
        let mut most = settings.http2_chunk_size.min(PART);
        if let Some((rate, after)) = self.rate {
            match allowance(rate, after, x.sent, x.started.elapsed()) {
                Ok(count) => most = most.min(count),
                Err(pause) => {
                    (self.until, self.is_paused) = (Some(now + pause), true);
                    return false;
                }
            }
        }
        // The fields behind a body need no room.
        if server.room(self.id) == 0 && !output.is_empty() {
            self.until.get_or_insert(now + settings.send_timeout);
            return false;
        }
        let has_trailer = output.has_trailer;
        let mut is_over = false;
        let sent = server.send(self.id, most, |out, most| {
            is_over = output.fill(x, out, most)?;
            Ok(is_over && !has_trailer)
        });
        (self.until, self.is_paused) = (None, false);
        match sent {
            Ok(count) => {
                x.sent += count as u64;
                x.around += count.min(9) as u64;
            }
            Err(error) => {
                x.log(
                    Level::Alert,
                    &format!("a file got shorter while it was sent ({error})"),
                );
                server.reset(self.id, INTERNAL_ERROR);
                self.work = Work::Failed;
                return true;
            }
        }
        if is_over {
            if has_trailer {
                let trailer = output.trailer(x);
                let names = names(&trailer);
                let mut fields = fields(&trailer, &names).peekable();
                let count = match fields.peek() {
                    Some(_) => server.respond(self.id, fields, true),
                    None => server.send(self.id, 0, |_, _| Ok(true)).unwrap_or(0),
                } as u64;
                x.sent += count;
                x.around += count;
            }
            self.work = Work::Done;
        }
        true
    }
}

/// The names of the fields of a head, or of a trailer, as HTTP/2 has them.
fn names(head: &[u8]) -> Vec<u8> {
    head.to_ascii_lowercase()
}
/// The fields of a head, whose names are in the second copy, without those that are about a
/// connection of HTTP/1.1.
fn fields<'a>(head: &'a [u8], names: &'a [u8]) -> impl Iterator<Item = (&'a [u8], &'a [u8])> {
    let mut at = 0;
    head.split_inclusive(|byte| *byte == b'\n')
        .filter_map(move |line| {
            let start = at;
            at += line.len();
            let colon = line.windows(2).position(|pair| pair == b": ")?;
            let name = &names[start..start + colon];
            let value = line[colon + 2..].trim_ascii();
            (!bu_http::h2::stays(name, value)).then_some((name, value))
        })
}

impl Connection {
    /// Whether requests over HTTP/2 are for this server, among those of this address.
    fn takes_h2(&self, server: usize) -> bool {
        let site = &self.config.listeners[self.place.0].sites[self.place.1];
        site.has_h2 || self.config.settings(server).http2
    }
    /// Whether the first bytes of a client without TLS say that it speaks HTTP/2. Nothing means
    /// that they could still do so.
    pub(super) fn begins_h2(&self) -> Option<bool> {
        let preface = bu_http::h2::PREFACE;
        let count = self.input.len().min(preface.len());
        if self.stream.has_tls()
            || self.is_astray
            || self.link.requests.get() != 0
            || self.input[..count] != preface[..count]
            || !self.takes_h2(self.server)
        {
            return Some(false);
        }
        (count == preface.len()).then_some(true)
    }
    pub(super) fn begin_h2(&mut self) {
        let mut session = Session::new(&self.settings);
        session.limit = Some(self.deadline);
        self.state = State::Streams(Box::new(session));
        // An answer is in many parts, and none may wait for the next.
        let is_net = self.stream.is_net() && self.settings.tcp_nodelay;
        if is_net && !std::mem::replace(&mut self.has_no_delay, true) {
            let _ = socket::set(self.stream.fd(), Setting::NoDelay, 1);
        }
    }

    /// Go on with all requests as far as they go, since there is news of the client, which may
    /// be something to read, or since a time has come.
    pub(super) fn converse(
        &mut self,
        event: Option<bool>,
        shared: &mut Shared,
    ) -> Option<Interest> {
        let State::Streams(mut session) = std::mem::replace(&mut self.state, State::Linger) else {
            return None;
        };
        match self.go_on(&mut session, event, shared) {
            Next::Wait(interest) => {
                let times = session.streams.iter().filter_map(|stream| stream.until);
                let far = Duration::from_secs(1 << 20);
                let next = times.chain(session.limit).min();
                self.deadline = next.unwrap_or_else(|| Instant::now() + far);
                self.state = State::Streams(session);
                Some(interest)
            }
            Next::End => {
                session.close(None);
                let settings = Rc::clone(&self.settings);
                self.part(&settings, true)?;
                Some(Interest::Read)
            }
            Next::Gone => {
                session.close(None);
                None
            }
        }
    }
    fn go_on(&mut self, session: &mut Session, event: Option<bool>, shared: &mut Shared) -> Next {
        // A client that takes an answer may say something about it all the while.
        let is_told = event.is_some_and(|is_readable| is_readable || session.is_stuck)
            || self.stream.is_over();
        let is_late = session.limit.is_some_and(|limit| limit <= Instant::now());
        if session.is_stuck && is_late && event.is_none() {
            session.close(Some(&timed_out()));
            self.stream.break_off();
            return Next::Gone;
        }
        if !self.input.is_empty() {
            let input = std::mem::take(&mut self.input);
            if !self.hear(session, &input, shared) {
                return Next::End;
            }
        }
        if is_told {
            match self.stream.read(&mut shared.room) {
                Ok(0) => {
                    self.leave_h2(session, None, shared);
                    return Next::Gone;
                }
                Ok(count) => {
                    let room = std::mem::take(&mut shared.room);
                    let holds = self.hear(session, &room[..count], shared);
                    shared.room = room;
                    if !holds {
                        return Next::End;
                    }
                }
                Err(error) if is_early(&error) => (),
                Err(error) => {
                    self.leave_h2(session, Some(&error), shared);
                    return Next::Gone;
                }
            }
        }
        self.look_at_times(session);
        let mut left = TURN;
        loop {
            let has_any = session.fill();
            let size = session.server.out.len() - session.gone;
            match session.flush(&mut self.stream) {
                Ok(true) if session.is_stuck => (session.is_stuck, session.limit) = (false, None),
                Ok(true) => (),
                Ok(false) => {
                    // There was room, or this did not wait for any yet.
                    if event.is_some() || !session.is_stuck {
                        session.limit = Some(Instant::now() + self.settings.send_timeout);
                    }
                    session.is_stuck = true;
                    return Next::Wait(Interest::Write);
                }
                Err(error) => {
                    session.close(Some(&format!("send() failed ({})", cause(&error))));
                    return Next::Gone;
                }
            }
            // What went out may have left no room for more until now.
            if !has_any && size == 0 {
                break;
            }
            left = left.saturating_sub(size);
            if left == 0 {
                // Other connections have their turn.
                return Next::Wait(Interest::Write);
            }
        }
        self.rest_h2(session, shared)
    }

    /// Take what the client sent. False means that the connection is over.
    fn hear(&mut self, session: &mut Session, input: &[u8], shared: &mut Shared) -> bool {
        let mut events = Vec::new();
        let was_in_head = session.server.is_in_request();
        let result = session.server.take(input, &mut events);
        let begins = session.server.is_in_request() && (!was_in_head || !events.is_empty());
        for event in events {
            match event {
                Event::Request {
                    stream,
                    fields,
                    size,
                    has_ended,
                } => self.ask(session, stream, &fields, size, has_ended, shared),
                Event::Data {
                    stream,
                    size,
                    has_ended,
                } => session.receive(stream, size, has_ended),
                Event::Reset(id, why) => {
                    let Some(index) = session.position(id) else {
                        continue;
                    };
                    let mut stream = session.streams.remove(index);
                    let doing = " while sending response to client";
                    let text = match why {
                        None => format!("client canceled stream {id}{doing}"),
                        Some(why) => format!("client {why}{doing}"),
                    };
                    stream.x.log(Level::Info, &text);
                    if matches!(stream.work, Work::Held) {
                        stream.x.status = 499;
                    }
                    stream.end(false);
                }
                Event::Refused => {
                    let most = self.settings.http2_max_concurrent_streams;
                    self.tell_h2(shared, &format!("concurrent streams exceeded {most}"));
                }
            }
        }
        if begins {
            session.limit = Some(Instant::now() + self.settings.client_header_timeout);
            session.is_in_head = true;
        }
        let Err(failure) = result else {
            return true;
        };
        if failure.in_request {
            self.log_none(0, shared);
        }
        self.tell_h2(shared, &failure.why);
        let _ = session.flush(&mut self.stream);
        false
    }
    fn tell_h2(&self, shared: &Shared, text: &str) {
        let whom = self.whom();
        self.tell(
            shared,
            &format!("{text} while processing HTTP/2 connection{whom}"),
        );
    }
    /// Log a request that did not come whole.
    fn log_none(&mut self, status: u16, shared: &Shared) {
        self.link.requests.set(self.link.requests.get() + 1);
        self.parser.start(&self.settings);
        let mut x = self.exchange(shared);
        x.status = status;
        write_logs(&mut x);
    }
    /// The client is gone.
    fn leave_h2(&mut self, session: &mut Session, error: Option<&io::Error>, shared: &Shared) {
        let text = match error {
            Some(error) => format!("recv() failed ({})", cause(error)),
            None => "client prematurely closed connection".into(),
        };
        if session.server.is_in_request() {
            self.log_none(0, shared);
        }
        if session.is_idle() && (session.server.is_in_request() || self.link.requests.get() == 0) {
            self.tell_h2(shared, &text);
        }
        session.close(Some(&text));
    }

    /// Answer a request.
    fn ask(
        &mut self,
        session: &mut Session,
        id: u32,
        fields: &[Field],
        size: usize,
        has_ended: bool,
        shared: &mut Shared,
    ) {
        let settings = Rc::clone(&self.settings);
        let count = self.link.requests.get() + 1;
        self.link.requests.set(count);
        session.limit = None;
        // The client learns early which request is the last one, and takes the others elsewhere.
        if self.is_last
            || count >= settings.keepalive_requests
            || settings.keepalive_timeout.0.is_zero()
            || self.link.started.elapsed() >= settings.keepalive_time
        {
            session.server.leave(NO_ERROR);
        }
        self.began = Instant::now();
        self.parser.start(&settings);
        let next = self.parser.take_fields(fields, size, &settings);
        let ignored = std::mem::take(&mut self.parser.ignored);
        let mut x = self.exchange(shared);
        for text in ignored {
            x.log(Level::Info, &text);
        }
        let is_short = has_ended && matches!(x.request.body, Length::Bytes(1..));
        if !has_ended && x.request.body == Length::Nothing {
            x.request.body = Length::Chunked;
        }
        let reading = "while reading client request headers";
        let reply = match next {
            Head::Bad(code, text) => {
                x.log(Level::Info, &text);
                x.refuse(code)
            }
            _ if is_short => {
                x.log(
                    Level::Info,
                    &format!("client prematurely closed stream {reading}"),
                );
                x.refuse(400)
            }
            _ if !self.takes_h2(x.server) => {
                let text = "client attempted to request the server name for which the \
                            negotiated protocol is disabled";
                x.log(Level::Info, &format!("{text} {reading}"));
                x.refuse(421)
            }
            _ => x.answer(),
        };
        let mut stream = Stream {
            id,
            x,
            work: Work::Held,
            until: None,
            is_paused: false,
            rate: None,
            size: 0,
        };
        stream.answer(reply, &mut session.server);
        session.streams.push(stream);
    }

    /// Go on with the requests that have waited, and end what took too long.
    fn look_at_times(&mut self, session: &mut Session) {
        let now = Instant::now();
        for index in (0..session.streams.len()).rev() {
            let stream = &mut session.streams[index];
            if stream.until.is_none_or(|until| until > now) {
                continue;
            }
            if matches!(stream.work, Work::Held) {
                let reply = stream.x.go_on();
                stream.answer(reply, &mut session.server);
            } else if stream.is_paused || session.server.room(stream.id) > 0 {
                (stream.until, stream.is_paused) = (None, false);
            } else {
                let stream = session.streams.remove(index);
                let text = timed_out() + " while sending response to client";
                stream.x.log(Level::Info, &text);
                session.server.reset(stream.id, PROTOCOL_ERROR);
                stream.end(false);
            }
        }
    }
    /// What to wait for where nothing can go out.
    fn rest_h2(&mut self, session: &mut Session, shared: &mut Shared) -> Next {
        let now = Instant::now();
        let is_late = session.limit.is_some_and(|limit| limit <= now);
        let is_in_head = session.server.is_in_request();
        if is_in_head && session.is_in_head {
            if is_late {
                let text = timed_out() + " while reading client request headers" + &self.whom();
                self.tell(shared, &text);
                self.log_none(408, shared);
                session.server.leave(PROTOCOL_ERROR);
                let _ = session.flush(&mut self.stream);
                return Next::End;
            }
            return Next::Wait(Interest::Read);
        }
        if std::mem::take(&mut session.is_in_head) {
            session.limit = None;
        }
        if !session.is_idle() {
            session.limit = None;
            return Next::Wait(Interest::Read);
        }
        if session.server.is_ending() {
            return Next::End;
        }
        if is_late {
            session.leave(&mut self.stream);
            return Next::Gone;
        }
        // Frames that ask for nothing do not make the wait any longer.
        if session.limit.is_none() {
            session.limit = Some(now + self.settings.keepalive_timeout.0);
            session.rest();
            self.stream.rest();
        }
        Next::Wait(Interest::Read)
    }
}

impl Session {
    /// Count a part of the body of a request, which has to be as long as the head says.
    fn receive(&mut self, id: u32, size: usize, has_ended: bool) {
        let Some(index) = self.position(id) else {
            return;
        };
        let stream = &mut self.streams[index];
        stream.size += size as u64;
        let is_wrong = match stream.x.request.body {
            Length::Bytes(length) => stream.size > length || has_ended && stream.size < length,
            _ => false,
        };
        if is_wrong && self.server.is_open(id) {
            let stream = self.streams.remove(index);
            let text = "client sent a body of another length than its head says";
            stream.x.log(Level::Info, text);
            self.server.reset(id, PROTOCOL_ERROR);
            stream.end(false);
        }
    }
}
