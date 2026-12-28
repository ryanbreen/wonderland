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
/// How much of the body of a request may be on its way to another server.
const UPLOAD: u32 = 1 << 18;
/// The error code for a fault of this side.
const INTERNAL_ERROR: u32 = 2;

pub(super) struct Session {
    server: Server,
    /// How many bytes that wait there were written, and how many of those are out. The others are
    /// in a record that waits.
    gone: usize,
    out: usize,
    streams: Vec<Stream>,
    /// Whose turn is next.
    turn: usize,
    /// When a client that does not take what goes out has to have taken some of it.
    stuck: Option<Instant>,
    /// When the rest of a head has to be here.
    head: Option<Instant>,
    /// When another request has to have begun.
    idle: Option<Instant>,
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
    /// Another server has it, and its answer did not begin.
    Fetch,
    Answer(Output),
    /// All that the client gets is in the buffer, and ends there.
    Done(usize),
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
            out: 0,
            streams: Vec::new(),
            turn: 0,
            stuck: None,
            head: None,
            idle: None,
        }
    }
    pub fn is_idle(&self) -> bool {
        self.streams.is_empty()
    }
    pub fn is_in_request(&self) -> bool {
        self.server.is_in_request()
    }
    /// Say that no other request gets an answer.
    pub fn leave(&mut self, stream: &mut Channel) {
        self.server.leave(NO_ERROR);
        // If it does not go out now, it does along with the rest.
        let _ = self.flush(stream);
    }
    /// Send what waits. False means that the system has no room for all of it.
    fn flush(&mut self, stream: &mut Channel) -> io::Result<bool> {
        let mut is_all = true;
        while is_all && self.gone < self.server.out.len() {
            match stream.write(&self.server.out[self.gone..]) {
                Ok(count) => self.gone += count,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => (),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => is_all = false,
                Err(error) => return Err(error),
            }
        }
        is_all = is_all && stream.flush()?;
        self.out = self.gone - stream.waiting();
        let mut index = 0;
        while let Some(stream) = self.streams.get_mut(index) {
            let is_out = stream.is_out(self.out);
            if is_out {
                // What is left of the answer is for a cache.
                stream.x.end_upstream();
            }
            if is_out && !stream.x.has_beside() {
                let stream = self.streams.remove(index);
                let is_complete = !stream.x.head.is_empty();
                stream.end(is_complete);
            } else {
                index += 1;
            }
        }
        // A client that never takes all of it is no reason to keep what it has.
        if is_all || self.out >= PART.max(self.server.out.len() / 2) {
            self.server.out.drain(..self.out);
            for stream in &mut self.streams {
                if let Work::Done(end) = &mut stream.work {
                    // One that is out can still wait for its mirrors.
                    *end = end.saturating_sub(self.out);
                }
            }
            self.gone -= self.out;
            self.out = 0;
        }
        Ok(is_all)
    }
    /// When to go on even if the client does nothing.
    fn deadline(&self) -> Option<Instant> {
        let times = |stream: &Stream| [stream.until, stream.x.wake()].into_iter().flatten().min();
        let times = self.streams.iter().filter_map(times);
        // The rest of a head has its time also while an answer waits for the client.
        let limit = self.stuck.into_iter().chain(self.head).min();
        times.chain(limit.or(self.idle)).min()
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
            if stream.is_out(self.out) {
                stream.end(true);
                continue;
            }
            if let Some(text) = text {
                let doing = match stream.work {
                    Work::Held => "",
                    Work::Fetch => stream.x.doing(),
                    _ => " while sending response to client",
                };
                stream.x.log(Level::Info, &format!("{text}{doing}"));
            }
            if stream.has_none() {
                stream.x.status = 499;
            }
            stream.end(false);
        }
    }
    /// Go on with the requests that other servers have.
    fn fetch(&mut self, net: &Rc<Net>, owner: u64) {
        for stream in &mut self.streams {
            stream.fetch(&mut self.server, net, owner);
            stream.x.go_beside(net, owner);
        }
    }
    /// Take what other servers have while the client has no room for it.
    fn absorb(&mut self) {
        for stream in &mut self.streams {
            if matches!(stream.work, Work::Answer(_)) {
                stream.x.absorb();
            }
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
    /// Whether the client has all of the answer, where so much of the buffer is out.
    fn is_out(&self, out: usize) -> bool {
        matches!(self.work, Work::Done(end) if end <= out)
    }
    /// Whether there is no answer yet.
    fn has_none(&self) -> bool {
        matches!(self.work, Work::Held | Work::Fetch)
    }
    /// Go on with a request that another server has, and let the client send more of it.
    fn fetch(&mut self, server: &mut Server, net: &Rc<Net>, owner: u64) {
        while matches!(self.work, Work::Fetch) {
            let Some(outcome) = self.x.fetch(net, owner) else {
                break;
            };
            let reply = self.x.finish(outcome);
            self.answer(reply, server);
        }
        let is_awaited = self.let_send(server);
        if matches!(self.work, Work::Fetch) {
            let limit = Instant::now() + self.x.settings().client_body_timeout;
            self.until = is_awaited.then(|| self.until.unwrap_or(limit));
        }
    }
    /// Let the client send more of the request, if there is room for that.
    fn let_send(&mut self, server: &mut Server) -> bool {
        let is_awaited = self.x.takes_body();
        if is_awaited {
            let held = u32::try_from(self.x.upload.held()).unwrap_or(u32::MAX);
            // What is here may fill the memory just so, and goes to a file once more comes.
            server.grant(self.id, UPLOAD.saturating_sub(held).max(PART as u32));
        }
        is_awaited
    }
    /// Begin to send an answer, or wait with it.
    fn answer(&mut self, reply: Result<Reply, Pending>, server: &mut Server) {
        let x = &mut self.x;
        let output = match reply.and_then(|reply| reply::finish(x, reply, true)) {
            Ok(output) => output,
            Err(Pending::Time(pause)) => {
                (self.until, self.work) = (Some(Instant::now() + pause), Work::Held);
                return;
            }
            Err(Pending::Upstream) => {
                (self.until, self.work) = (None, Work::Fetch);
                return;
            }
        };
        self.until = None;
        let Some(output) = output else {
            server.reset(self.id, PROTOCOL_ERROR);
            self.work = Work::Done(server.out.len());
            return;
        };
        let is_last = output.is_empty() && !output.has_trailer(x);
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
            true => Work::Done(server.out.len()),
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
                    x.absorb();
                    (self.until, self.is_paused) = (Some(now + pause), true);
                    return false;
                }
            }
        }
        // The fields behind a body need no room, and neither does its end.
        if server.room(self.id) == 0 && !output.is_empty() {
            x.absorb();
            if !output.is_drained(x) {
                self.until.get_or_insert(now + settings.send_timeout);
                return false;
            }
        }
        match output.look(x) {
            Ok(Turn::Wait) => {
                // Where no server has a time, a thread is reading a file.
                let is_alone = x.wake().is_none();
                self.until = is_alone.then(|| now + settings.send_timeout);
                self.is_paused = false;
                return false;
            }
            Ok(Turn::Broken) => {
                server.reset(self.id, INTERNAL_ERROR);
                self.work = Work::Failed;
                return true;
            }
            // What went wrong shows again below.
            _ => (),
        }
        let mut is_over = false;
        let sent = server.send(self.id, most, |out, most| {
            is_over = output.fill(x, out, most)?;
            Ok(is_over && !output.has_trailer(x))
        });
        (self.until, self.is_paused) = (None, false);
        match sent {
            Ok(count) => {
                x.sent += count as u64;
                x.around += count.min(9) as u64;
            }
            Err(error) => {
                x.log_broken(&error);
                server.reset(self.id, INTERNAL_ERROR);
                self.work = Work::Failed;
                return true;
            }
        }
        if is_over {
            if output.has_trailer(x) {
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
            self.work = Work::Done(server.out.len());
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
        session.idle = Some(self.deadline);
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
                let far = Duration::from_secs(1 << 20);
                self.deadline = session.deadline().unwrap_or_else(|| Instant::now() + far);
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
        let is_told = event.is_some_and(|is_readable| is_readable || session.stuck.is_some())
            || self.stream.is_over();
        let is_late = session.stuck.is_some_and(|limit| limit <= Instant::now());
        if is_late && event.is_none() {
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
        session.head = session.head.filter(|_| session.server.is_in_request());
        if session.head.is_some_and(|limit| limit <= Instant::now()) {
            let text = timed_out() + " while reading client request headers" + &self.whom();
            self.tell(shared, &text);
            self.log_none(408, shared);
            session.server.leave(PROTOCOL_ERROR);
            let _ = session.flush(&mut self.stream);
            return Next::End;
        }
        let mut left = TURN;
        loop {
            session.fetch(&shared.net, self.token);
            let has_any = session.fill();
            // That can have taken a part of a request to another server.
            for stream in &mut session.streams {
                stream.let_send(&mut session.server);
            }
            let size = session.server.out.len() - session.gone;
            match session.flush(&mut self.stream) {
                Ok(true) => session.stuck = None,
                Ok(false) => {
                    // There was room, or this did not wait for any yet.
                    if event.is_some() || session.stuck.is_none() {
                        session.stuck = Some(Instant::now() + self.settings.send_timeout);
                    }
                    session.absorb();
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
        self.rest_h2(session)
    }

    /// Take what the client sent. False means that the connection is over.
    fn hear(&mut self, session: &mut Session, input: &[u8], shared: &mut Shared) -> bool {
        let was_in_head = session.server.is_in_request();
        let (mut has_any, mut input) = (false, input);
        let result = loop {
            self.allow(session);
            let mut events = Vec::new();
            let result = session.server.take(std::mem::take(&mut input), &mut events);
            has_any |= !events.is_empty();
            self.heed(session, events, shared);
            if result.is_err() || !session.server.has_more() {
                break result;
            }
        };
        if session.server.is_in_request() && (!was_in_head || has_any) {
            session.head = Some(Instant::now() + self.settings.client_header_timeout);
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
    /// Say how many requests may still come, and how many streams count that the client is done
    /// with.
    fn allow(&self, session: &mut Session) {
        let settings = &self.settings;
        let is_last = self.is_last
            || settings.keepalive_timeout.0.is_zero()
            || self.link.started.elapsed() >= settings.keepalive_time;
        let left = match is_last {
            true => 1,
            false => settings
                .keepalive_requests
                .saturating_sub(self.link.requests.get())
                .max(1),
        };
        // Those that are over for the client count for as long as this server has work with them.
        let is_done = |stream: &&Stream| matches!(stream.work, Work::Done(_));
        let done = session.streams.iter().filter(is_done).count();
        session.server.allow(left, done + self.link.left.get());
    }
    fn heed(&mut self, session: &mut Session, events: Vec<Event>, shared: &mut Shared) {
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
                    bytes,
                    has_ended,
                } => session.receive(stream, &bytes, has_ended),
                Event::Reset(id, why) => {
                    let Some(index) = session.position(id) else {
                        continue;
                    };
                    let mut stream = session.streams.remove(index);
                    let doing = match stream.work {
                        Work::Fetch => stream.x.doing(),
                        _ => " while sending response to client",
                    };
                    let text = match why {
                        None => format!("client canceled stream {id}{doing}"),
                        Some(why) => format!("client {why}{doing}"),
                    };
                    stream.x.log(Level::Info, &text);
                    if stream.has_none() {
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
        self.count(shared);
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
        self.count(shared);
        session.idle = None;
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
            Rc::make_mut(&mut x.request).body = Length::Chunked;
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
            _ => match self.admit(&mut x) {
                Err(reply) => reply,
                Ok(()) => {
                    x.is_uploaded = has_ended;
                    x.answer()
                }
            },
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
            } else if matches!(stream.work, Work::Fetch) {
                let mut stream = session.streams.remove(index);
                stream.x.log(Level::Info, &timed_out());
                stream.x.status = 408;
                session.server.reset(stream.id, NO_ERROR);
                stream.end(false);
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
    fn rest_h2(&mut self, session: &mut Session) -> Next {
        let now = Instant::now();
        if session.head.is_some() {
            return Next::Wait(Interest::Read);
        }
        if !session.is_idle() {
            session.idle = None;
            return Next::Wait(Interest::Read);
        }
        if session.server.is_ending() {
            return Next::End;
        }
        if session.idle.is_some_and(|limit| limit <= now) {
            session.leave(&mut self.stream);
            return Next::Gone;
        }
        // Frames that ask for nothing do not make the wait any longer.
        if session.idle.is_none() {
            session.idle = Some(now + self.settings.keepalive_timeout.0);
            session.rest();
            self.stream.rest();
        }
        Next::Wait(Interest::Read)
    }
}

impl Session {
    /// Take a part of the body of a request, which has to be as long as the head says.
    fn receive(&mut self, id: u32, bytes: &[u8], has_ended: bool) {
        let Some(index) = self.position(id) else {
            return;
        };
        let stream = &mut self.streams[index];
        stream.size += bytes.len() as u64;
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
            return;
        }
        // Only another server has any use for it.
        if !stream.has_none() && !stream.x.needs_body() {
            return;
        }
        let Err(code) = stream.x.take_body(bytes, has_ended) else {
            if matches!(stream.work, Work::Fetch) {
                stream.until = None;
            }
            return;
        };
        if stream.has_none() {
            let outcome = stream.x.lose_body(code);
            let reply = stream.x.finish(outcome);
            stream.answer(reply, &mut self.server);
        } else {
            let stream = self.streams.remove(index);
            self.server.reset(id, INTERNAL_ERROR);
            stream.end(false);
        }
    }
}

#[test]
fn the_earlier_time_counts() {
    let mut session = Session::new(&Said::default().settle());
    let [early, late] = [1, 2].map(|count| Instant::now() + Duration::from_secs(count));
    session.idle = Some(early);
    assert_eq!(session.deadline(), Some(early));
    // A client in the middle of something is not idle.
    session.stuck = Some(late);
    assert_eq!(session.deadline(), Some(late));
    session.head = Some(early);
    assert_eq!(session.deadline(), Some(early));
    (session.stuck, session.head) = (Some(early), Some(late));
    assert_eq!(session.deadline(), Some(early));
}
