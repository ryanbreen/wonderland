//! A connection over HTTP/2 or HTTP/3, with many requests at once. Their answers go in the order
//! that the client wants, or take turns, a frame of each, and none begins to fill the buffer
//! before the client has taken what was in it.
use super::{
    carrier::{Carrier, PART},
    *,
};
use crate::{
    quic::{self, Line},
    request::{Length, Next as Head},
};
use bu_http::{
    fields::Field,
    h2::server::{Event, Limits, NO_ERROR, PROTOCOL_ERROR},
    priority::{self, Priority},
};

/// How much of the body of a request may be on its way to another server.
const UPLOAD: u32 = 1 << 18;
/// The error code for a fault of this side.
const INTERNAL_ERROR: u32 = 2;

pub(super) struct Session {
    carrier: Carrier,
    streams: Vec<Stream>,
    /// Whose turn was the last.
    turn: u32,
    /// When a client that does not take what goes out has to have taken some of it.
    stuck: Option<Instant>,
    /// When the rest of a head has to be here.
    head: Option<Instant>,
    /// When another request has to have begun.
    idle: Option<Instant>,
    /// When a client that has its answers has to have said so.
    unsettled: Option<Instant>,
    /// How long a client may take to close a connection of QUIC on which nothing is left to do.
    /// From when this is set, no other time limit counts, whatever the client still does.
    parting: Option<Instant>,
    /// Whether there is more to do at once, behind the turn of other connections.
    is_busy: bool,
    /// What responders are asked about the client, before its first request counts.
    inquest: Option<Inquest>,
}
struct Stream {
    id: u32,
    /// Its place among the others, as in `Priority::rank`.
    rank: u8,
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
    pub fn over_h2(settings: &Settings, idle: Instant) -> Self {
        let (count, size) = settings.large_client_header_buffers;
        let least = |size: usize| u32::try_from(size).unwrap_or(u32::MAX);
        let limits = Limits {
            streams: least(settings.http2_max_concurrent_streams),
            window: least(settings.http2_body_preread_size),
            field: size,
            fields: size.saturating_mul(count),
        };
        Self::new(Carrier::two(limits), idle)
    }
    /// One whose first request has to have begun by then.
    pub fn new(carrier: Carrier, idle: Instant) -> Self {
        Self {
            carrier,
            streams: Vec::new(),
            turn: 0,
            stuck: None,
            head: None,
            idle: Some(idle),
            unsettled: None,
            parting: None,
            is_busy: false,
            inquest: None,
        }
    }
    pub fn line(&mut self) -> Option<&mut Line> {
        self.carrier.line()
    }
    /// Whether nothing is left to do for the client.
    pub fn is_over(&self) -> bool {
        self.is_idle() && self.carrier.is_settled()
    }
    pub fn is_idle(&self) -> bool {
        self.streams.is_empty()
    }
    pub fn is_in_request(&self) -> bool {
        self.carrier.is_in_request()
    }
    /// Say that no other request gets an answer.
    pub fn leave(&mut self, stream: &mut Channel) {
        self.carrier.leave(NO_ERROR);
        // If it does not go out now, it does along with the rest.
        let _ = self.flush(stream);
    }
    /// Send what waits, as far as there is room for it.
    fn flush(&mut self, stream: &mut Channel) -> io::Result<Flushed> {
        let sent = self.carrier.flush(stream)?;
        let mut index = 0;
        while let Some(stream) = self.streams.get_mut(index) {
            let is_out = stream.is_out(&self.carrier);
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
        let count = self.carrier.trim(sent.is_all);
        for stream in &mut self.streams {
            if let Work::Done(end) = &mut stream.work {
                // One that is out can still wait for its mirrors.
                *end = end.saturating_sub(count);
            }
        }
        Ok(sent)
    }
    /// When to go on even if the client does nothing.
    fn deadline(&self) -> Option<Instant> {
        if self.is_busy {
            return Some(Instant::now());
        }
        if self.parting.is_some() {
            return self.parting.into_iter().chain(self.carrier.wake()).min();
        }
        let times = |stream: &Stream| [stream.until, stream.x.wake()].into_iter().flatten().min();
        let times = self.streams.iter().filter_map(times);
        // The rest of a head has its time also while an answer waits for the client.
        let limit = self.stuck.into_iter().chain(self.head).min();
        times
            .chain(limit.or(self.idle).or(self.unsettled))
            .chain(self.carrier.wake())
            .chain(self.inquest.as_ref().and_then(Inquest::wake))
            .min()
    }
    fn position(&self, id: u32) -> Option<usize> {
        self.streams.iter().position(|stream| stream.id == id)
    }

    /// Put frames of the answers that can go on into the buffer, until it is full. One with a
    /// higher rank has to wait until those before it have nothing for now. False means that there
    /// was none.
    fn fill(&mut self) -> bool {
        let mut has_any = false;
        let answers = self.streams.iter().enumerate();
        let mut order: Vec<_> = answers
            .filter(|(_, stream)| matches!(stream.work, Work::Answer(_)))
            .map(|(index, stream)| {
                // Turns go on behind the last one.
                let had_turn = stream.rank % 2 == 0 && stream.id <= self.turn;
                (stream.rank, had_turn, stream.id, index)
            })
            .collect();
        order.sort_unstable();
        for group in order.chunk_by(|one, other| one.0 == other.0) {
            let rank = group[0].0;
            // How many answers in a row had nothing to send.
            let (mut idle, mut at) = (0, 0);
            while idle < group.len() && !self.carrier.is_full(rank) {
                let (.., id, index) = group[at % group.len()];
                let has_more = self.streams[index].go_on(&mut self.carrier);
                if has_more {
                    (idle, has_any, self.turn) = (0, true, id);
                } else {
                    idle += 1;
                }
                // Where there are no turns, the same one goes on for as long as it can.
                at += usize::from(!has_more || rank % 2 == 0);
            }
        }
        // One that failed is over, and not to be sent.
        for index in (0..self.streams.len()).rev() {
            if matches!(self.streams[index].work, Work::Failed) {
                self.streams.remove(index).end(false);
            }
        }
        has_any
    }
    /// End all requests whose connection breaks.
    pub fn close(&mut self, text: Option<&str>) {
        for mut stream in self.streams.drain(..) {
            if stream.is_out(&self.carrier) {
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
            stream.fetch(&mut self.carrier, net, owner);
            stream.x.go_beside(net, owner);
        }
    }
    /// Take what other servers have while the client has no room for it, or has had its turn. An
    /// answer without a body can have one for a cache.
    fn absorb(&mut self) {
        for stream in &mut self.streams {
            if matches!(stream.work, Work::Answer(_) | Work::Done(_)) {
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
    /// Whether all of the answer went out.
    fn is_out(&self, carrier: &Carrier) -> bool {
        matches!(self.work, Work::Done(end) if carrier.is_out(self.id, end))
    }
    /// Whether there is no answer yet.
    fn has_none(&self) -> bool {
        matches!(self.work, Work::Held | Work::Fetch)
    }
    /// Go on with a request that another server has, and let the client send more of it.
    fn fetch(&mut self, server: &mut Carrier, net: &Rc<Net>, owner: u64) {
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
    fn let_send(&mut self, server: &mut Carrier) -> bool {
        let is_awaited = self.x.takes_body();
        if is_awaited {
            let held = u32::try_from(self.x.upload.held()).unwrap_or(u32::MAX);
            // What is here may fill the memory just so, and goes to a file once more comes.
            server.grant(self.id, UPLOAD.saturating_sub(held).max(PART as u32));
        }
        is_awaited
    }
    /// Begin to send an answer, or wait with it.
    fn answer(&mut self, reply: Result<Reply, Pending>, server: &mut Carrier) {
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
            self.work = Work::Done(server.end());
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
            true => Work::Done(server.end()),
            false => Work::Answer(output),
        };
    }
    /// Send a frame. False means that there is none now.
    fn go_on(&mut self, server: &mut Carrier) -> bool {
        let Work::Answer(output) = &mut self.work else {
            return false;
        };
        let x = &mut self.x;
        let settings = x.settings();
        let now = Instant::now();
        let mut most = server.frame(settings.http2_chunk_size);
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
                x.around += server.around(count) as u64;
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
            self.work = Work::Done(server.end());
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
    /// Whether requests over HTTP/2 are for this server, among those of this address, or over
    /// HTTP/3 if it is for QUIC.
    fn takes_streams(&self, server: usize) -> bool {
        let site = &self.config.listeners[self.place.0].sites[self.place.1];
        let settings = self.config.settings(server);
        match site.is_quic {
            true if self.link.is_plain.get() => settings.http3_hq,
            true => settings.http3,
            false => site.has_h2 || settings.http2,
        }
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
            || !self.takes_streams(self.server)
        {
            return Some(false);
        }
        (count == preface.len()).then_some(true)
    }
    pub(super) fn begin_h2(&mut self) {
        let session = Session::over_h2(&self.settings, self.deadline);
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
            // The end of a line says that nothing more comes either way, and the worker has to
            // know by which names its client called it.
            Next::End | Next::Gone if session.line().is_some() => {
                session.close(None);
                self.state = State::Streams(session);
                None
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
        let is_past = |limit: Option<Instant>| limit.is_some_and(|limit| limit <= Instant::now());
        if is_past(session.parting) {
            return Next::End;
        }
        if is_past(session.stuck) && event.is_none() && session.parting.is_none() {
            session.close(Some(&timed_out()));
            self.stream.break_off();
            return Next::Gone;
        }
        session.is_busy = false;
        if session.line().is_some() {
            if let Err(next) = self.hear_line(session, shared) {
                return next;
            }
        } else if !self.input.is_empty() {
            let input = std::mem::take(&mut self.input);
            if !self.hear(session, &input, shared) {
                return Next::End;
            }
        }
        if is_told && session.line().is_none() {
            let result = self.stream.read(&mut shared.room);
            self.link.is_early.set(self.stream.is_early());
            match result {
                Ok(0) => {
                    self.leave_streams(session, "client prematurely closed connection", shared);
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
                    let text = format!("recv() failed ({})", cause(&error));
                    self.leave_streams(session, &text, shared);
                    return Next::Gone;
                }
            }
        }
        self.look_at_times(session);
        session.head = session.head.filter(|_| session.carrier.is_in_request());
        if session.head.is_some_and(|limit| limit <= Instant::now()) {
            let text = timed_out() + " while reading client request headers" + &self.whom();
            self.tell(shared, &text);
            self.log_none(408, shared);
            session.carrier.leave(PROTOCOL_ERROR);
            let _ = session.flush(&mut self.stream);
            return Next::End;
        }
        session.carrier.tend(Instant::now());
        let mut left = session.carrier.turn();
        loop {
            session.fetch(&shared.net, self.link.token.get());
            let has_any = session.fill();
            // That can have taken a part of a request to another server.
            for stream in &mut session.streams {
                stream.let_send(&mut session.carrier);
            }
            // QUIC has the rest of a body until somebody wants it.
            if session.carrier.has_more() && !self.hear(session, &[], shared) {
                return Next::End;
            }
            let size = match session.flush(&mut self.stream) {
                Ok(Flushed {
                    count,
                    is_all: true,
                }) => {
                    session.stuck = None;
                    count
                }
                Ok(Flushed { count, .. }) => {
                    // There was room, or this did not wait for any yet.
                    let has_room = match session.line() {
                        Some(_) => count > 0,
                        None => event.is_some(),
                    };
                    if has_room || session.stuck.is_none() {
                        session.stuck = Some(Instant::now() + self.settings.send_timeout);
                    }
                    session.absorb();
                    return Next::Wait(Interest::Write);
                }
                Err(error) => {
                    session.close(Some(&format!("send() failed ({})", cause(&error))));
                    return Next::Gone;
                }
            };
            // What went out may have left no room for more until now.
            if !has_any && size == 0 {
                break;
            }
            left = left.saturating_sub(size);
            if left == 0 {
                // Other connections have their turn.
                session.is_busy = session.line().is_some();
                session.absorb();
                return Next::Wait(Interest::Write);
            }
        }
        self.rest_streams(session, shared)
    }

    /// Take what the connection of QUIC got, or do what is due there.
    fn hear_line(&mut self, session: &mut Session, shared: &mut Shared) -> Result<(), Next> {
        let config = Rc::clone(&self.config);
        let link = Rc::clone(&self.link);
        let clock = Rc::clone(&shared.clock);
        let choice = Choice {
            site: &config.listeners[self.place.0].sites[self.place.1],
            config: &config,
            clock: &clock,
            link: &link,
        };
        let Some(line) = session.line() else {
            return Ok(());
        };
        let was_there = line.has_begun();
        let was_over = line.is_over();
        let greeting = line.greet(&choice);
        self.link.is_early.set(line.is_early());
        // Whoever moved is somewhere else for the requests to come.
        self.link.peer.set(Some(line.peer()));
        let text = match (line.fault(), greeting) {
            (_, quic::Greeting::Failed(why)) => format!("SSL_do_handshake() failed (SSL: {why})"),
            (None, _) => String::new(),
            (Some(Fault::Closed { .. }), _) if was_there => {
                "client prematurely closed connection".into()
            }
            (Some(Fault::Closed { .. }), _) => "peer closed connection in SSL handshake".into(),
            (Some(Fault::Idle), _) => timed_out(),
            (Some(fault), _) => format!("client broke the connection: {fault}"),
        };
        if !text.is_empty() {
            match was_there {
                true => self.leave_streams(session, &text, shared),
                false => self.tell_greeting(shared, &text),
            }
            return Err(Next::Gone);
        }
        if !was_there && matches!(greeting, quic::Greeting::Over) {
            let agreed = line.agreed().clone();
            if !was_over {
                self.link.is_plain.set(line.is_plain());
                session.inquest = self.agree(&choice, &agreed);
                // From here on, the time is that of the server that the client named.
                session.idle = Some(Instant::now() + self.settings.client_header_timeout);
            }
            let mut refusal = None;
            if let Some(inquest) = &mut session.inquest {
                let mut said = Vec::new();
                let found = inquest.go(&shared.net, &mut said);
                self.say_all(shared, said);
                match found {
                    Some(found) => refusal = found,
                    // The handshake goes on, and requests wait.
                    None => return Ok(()),
                }
            }
            session.inquest = None;
            self.settle_agreed(agreed, refusal);
            let Some(line) = session.line() else {
                return Ok(());
            };
            // As over HTTP/2, those of the server that the client named count.
            let (count, size) = self.settings.large_client_header_buffers;
            line.server.limits.field = size;
            line.server.limits.fields = size.saturating_mul(count);
            let begun = line.begin();
            session.idle = Some(Instant::now() + self.settings.client_header_timeout);
            if let Err(failure) = begun {
                self.tell_streams(session, shared, &failure.why);
                return Err(Next::Gone);
            }
        }
        match self.hear(session, &[], shared) {
            true => Ok(()),
            false => Err(Next::Gone),
        }
    }
    /// Take what the client sent. False means that the connection is over.
    fn hear(&mut self, session: &mut Session, input: &[u8], shared: &mut Shared) -> bool {
        let was_in_head = session.carrier.is_in_request();
        let (mut has_any, mut input) = (false, input);
        let result = loop {
            self.allow(session);
            let mut events = Vec::new();
            let result = session
                .carrier
                .take(std::mem::take(&mut input), &mut events);
            has_any |= !events.is_empty();
            self.heed(session, events, shared);
            if result.is_err() || !session.carrier.has_more() {
                break result;
            }
        };
        if session.carrier.is_in_request() && (!was_in_head || has_any) {
            session.head = Some(Instant::now() + self.settings.client_header_timeout);
        }
        let Err(failure) = result else {
            return true;
        };
        if failure.in_request {
            self.log_none(0, shared);
        }
        self.tell_streams(session, shared, &failure.why);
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
        session.carrier.allow(left, done + self.link.left.get());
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
                Event::Priority(id, own) => {
                    if let Some(index) = session.position(id) {
                        session.streams[index].rank = own.rank();
                        session.carrier.prioritize(id, own.rank());
                    }
                }
                Event::Refused => {
                    let most = match session.line() {
                        Some(line) => line.server.limits.streams as usize,
                        None => self.settings.http2_max_concurrent_streams,
                    };
                    self.tell_streams(
                        session,
                        shared,
                        &format!("concurrent streams exceeded {most}"),
                    );
                }
            }
        }
    }
    fn tell_streams(&self, session: &Session, shared: &Shared, text: &str) {
        let (name, whom) = (session.carrier.name(), self.whom());
        self.tell(
            shared,
            &format!("{text} while processing {name} connection{whom}"),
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
    fn leave_streams(&mut self, session: &mut Session, text: &str, shared: &Shared) {
        if session.carrier.is_in_request() {
            self.log_none(0, shared);
        }
        if session.is_idle() && (session.carrier.is_in_request() || self.link.requests.get() == 0) {
            self.tell_streams(session, shared, text);
        }
        session.close(Some(text));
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
        let next = self
            .parser
            .take_fields(fields, session.carrier.version(), size, &settings);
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
            _ if !self.takes_streams(x.server) => {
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
        // A field that comes twice is one with a comma.
        let said = fields.iter().filter(|(name, _)| name == b"priority");
        let said: Vec<&[u8]> = said.map(|(_, value)| &value[..]).collect();
        let rank = match said[..] {
            [] => None,
            _ => Priority::read(&said.join(&b","[..])),
        }
        .map_or(priority::SILENT, Priority::rank);
        session.carrier.prioritize(id, rank);
        let mut stream = Stream {
            id,
            rank,
            x,
            work: Work::Held,
            until: None,
            is_paused: false,
            rate: None,
            size: 0,
        };
        stream.answer(reply, &mut session.carrier);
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
                stream.answer(reply, &mut session.carrier);
            } else if matches!(stream.work, Work::Fetch) {
                let mut stream = session.streams.remove(index);
                stream.x.log(Level::Info, &timed_out());
                stream.x.status = 408;
                session.carrier.reset(stream.id, NO_ERROR);
                stream.end(false);
            } else if stream.is_paused || session.carrier.room(stream.id) > 0 {
                (stream.until, stream.is_paused) = (None, false);
            } else {
                let stream = session.streams.remove(index);
                let text = timed_out() + " while sending response to client";
                stream.x.log(Level::Info, &text);
                session.carrier.reset(stream.id, PROTOCOL_ERROR);
                stream.end(false);
            }
        }
    }
    /// What to wait for where nothing can go out.
    fn rest_streams(&mut self, session: &mut Session, shared: &Shared) -> Next {
        let now = Instant::now();
        if session.head.is_some() || session.parting.is_some() {
            return Next::Wait(Interest::Read);
        }
        if !session.is_idle() {
            (session.idle, session.unsettled) = (None, None);
            return Next::Wait(Interest::Read);
        }
        let is_settled = session.carrier.is_settled();
        if session.carrier.is_ending() && is_settled {
            // A browser gives up what it got and did not look at yet once the connection is closed.
            let lingers = !matches!(self.settings.lingering_close, Extent::Off);
            if lingers && session.line().is_some() {
                session.parting = Some(now + self.settings.lingering_timeout);
                return Next::Wait(Interest::Read);
            }
            return Next::End;
        }
        // An answer can still get lost on its way, and nobody could send it again after the end.
        if !is_settled && session.idle.is_none() {
            let limit = now + self.settings.send_timeout;
            if *session.unsettled.get_or_insert(limit) > now {
                return Next::Wait(Interest::Read);
            }
        }
        session.unsettled = None;
        if session.idle.is_some_and(|limit| limit <= now) {
            if session.line().is_some_and(|line| !line.has_begun()) {
                self.tell_greeting(shared, &timed_out());
            }
            session.leave(&mut self.stream);
            return Next::Gone;
        }
        // Frames that ask for nothing do not make the wait any longer.
        if session.idle.is_none() {
            session.idle = Some(now + self.settings.keepalive_timeout.0);
            session.carrier.rest();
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
        if is_wrong && self.carrier.is_open(id) {
            let stream = self.streams.remove(index);
            let text = "client sent a body of another length than its head says";
            stream.x.log(Level::Info, text);
            self.carrier.reset(id, PROTOCOL_ERROR);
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
            stream.answer(reply, &mut self.carrier);
        } else {
            let stream = self.streams.remove(index);
            self.carrier.reset(id, INTERNAL_ERROR);
            stream.end(false);
        }
    }
}

#[test]
fn the_earlier_time_counts() {
    let [early, late] = [1, 2].map(|count| Instant::now() + Duration::from_secs(count));
    let mut session = Session::over_h2(&Said::default().settle(), early);
    assert_eq!(session.deadline(), Some(early));
    // A client in the middle of something is not idle.
    session.stuck = Some(late);
    assert_eq!(session.deadline(), Some(late));
    session.head = Some(early);
    assert_eq!(session.deadline(), Some(early));
    (session.stuck, session.head) = (Some(early), Some(late));
    assert_eq!(session.deadline(), Some(early));
    // The time of parting alone counts once it is set.
    (session.idle, session.unsettled) = (Some(early), Some(early));
    session.parting = Some(late);
    assert_eq!(session.deadline(), Some(late));
}
