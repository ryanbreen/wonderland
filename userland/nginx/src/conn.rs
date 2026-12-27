//! One connection: its requests, one after the other, and their answers.
mod h2;

use crate::{
    body::Intake,
    channel::{Channel, Greeting},
    conf::*,
    listen::Stream,
    log::{cause, report, shown, Clock},
    names::Match,
    reply::{self, Output, Turn},
    request::{Next, Parser},
    serve::{Exchange, Link, Reply},
    tls::Choice,
    units,
    vars::is_wanted,
};
use bu_sys::{
    events::{send_file, Interest},
    socket::{self, Setting},
};
use std::{
    io,
    rc::Rc,
    time::{Duration, Instant},
};

/// What the connections of a worker share.
pub struct Shared {
    pub clock: Rc<Clock>,
    /// Where input goes first.
    pub room: Vec<u8>,
    /// A buffer that no answer uses at present.
    pub spare: Vec<u8>,
}

enum State {
    /// In the handshake of TLS.
    Greeting,
    /// Between two requests, or ahead of the first one.
    Idle,
    Head,
    Answer(Box<Exchange>, Output),
    /// limit_req lets the request wait.
    Held(Box<Exchange>),
    /// The answer is out, and the rest of the body of the request is not here yet.
    Rest(Box<Exchange>),
    /// The answer said that the connection ends, and the client may still be sending.
    Linger,
    /// Requests over HTTP/2.
    Streams(Box<h2::Session>),
}

pub struct Connection {
    pub stream: Channel,
    pub link: Rc<Link>,
    config: Rc<Config>,
    /// The listener and its site.
    place: (usize, usize),
    /// The server that answers where no host is known yet, and its settings.
    server: usize,
    settings: Rc<Settings>,
    /// Whether the client does not know that this address has TLS.
    is_astray: bool,
    parser: Parser,
    input: Vec<u8>,
    /// Whether there is input that the parser has not seen.
    is_fresh: bool,
    intake: Intake,
    state: State,
    /// When the present request began.
    began: Instant,
    /// The bytes for each second, and how many go out ahead of that.
    rate: Option<(u64, u64)>,
    is_paused: bool,
    has_no_delay: bool,
    is_corked: bool,
    /// When reading what nobody wants ends.
    until: Instant,
    /// When something has to have happened.
    pub deadline: Instant,
    /// What the poller watches it for, and when the worker looks at the deadline next.
    pub interest: Interest,
    pub alarm: Option<Instant>,
    /// Whether it ends behind the present answer: the worker ends, or has other settings now.
    pub is_last: bool,
}

/// How much of an answer goes out before other connections have their turn.
const TURN: usize = 2 << 20;
/// ETIMEDOUT.
const TIMED_OUT: i32 = if cfg!(target_os = "macos") { 60 } else { 110 };

/// How sending ends for now.
enum Sent {
    All,
    Wait(Interest),
    Broken,
}

impl Connection {
    pub fn new(stream: Stream, link: Link, config: Rc<Config>, place: (usize, usize)) -> Self {
        let site = &config.listeners[place.0].sites[place.1];
        let server = site.default_server();
        let stream = Channel::new(stream, site.tls.is_some());
        let settings = config.settings(server);
        let began = link.started;
        // The parts of a handshake are small, and none may wait for the next.
        let has_no_delay = stream.has_tls() && stream.is_net() && settings.tcp_nodelay;
        if has_no_delay {
            let _ = socket::set(stream.fd(), Setting::NoDelay, 1);
        }
        let state = match stream.has_tls() {
            true => State::Greeting,
            false => State::Idle,
        };
        Self {
            stream,
            server,
            is_astray: false,
            link: Rc::new(link),
            config,
            place,
            deadline: began + settings.client_header_timeout,
            settings,
            parser: Parser::default(),
            input: Vec::new(),
            is_fresh: false,
            intake: Intake::default(),
            state,
            began,
            rate: None,
            is_paused: false,
            has_no_delay,
            is_corked: false,
            until: began,
            interest: Interest::Read,
            alarm: None,
            is_last: false,
        }
    }
    /// Whether it had requests, and waits for another.
    pub fn is_kept(&self) -> bool {
        let is_idle = match &self.state {
            State::Streams(session) => session.is_idle() && !session.is_in_request(),
            _ => self.is_idle(),
        };
        is_idle && self.link.requests.get() != 0
    }
    /// End behind the requests that are here. True means that there are none.
    pub fn leave(&mut self) -> bool {
        self.is_last = true;
        if let State::Streams(session) = &mut self.state {
            session.leave(&mut self.stream);
            return session.is_idle();
        }
        self.is_kept()
    }
    /// Whether it waits for a request of which nothing is here.
    fn is_idle(&self) -> bool {
        matches!(self.state, State::Idle)
    }

    /// Go on as far as it goes. Nothing means that the connection is over.
    pub fn go(&mut self, mut is_readable: bool, shared: &mut Shared) -> Option<Interest> {
        loop {
            match &mut self.state {
                State::Greeting => {
                    if let Some(interest) = self.greet(std::mem::take(&mut is_readable), shared)? {
                        return Some(interest);
                    }
                    // What came along with the end of the handshake is no news to the system.
                    is_readable = !self.is_fresh;
                }
                State::Idle | State::Head => {
                    if self.is_fresh {
                        self.is_fresh = false;
                        match self.begins_h2() {
                            Some(false) => self.head(shared)?,
                            Some(true) => self.begin_h2(),
                            None => (),
                        }
                    } else if !self.may_read(&mut is_readable) || !self.receive(shared)? {
                        return Some(Interest::Read);
                    }
                }
                State::Answer(..) => match self.send() {
                    Sent::Wait(interest) => return Some(interest),
                    Sent::All => self.sent(shared)?,
                    Sent::Broken => {
                        self.close_exchange();
                        return None;
                    }
                },
                State::Rest(_) => {
                    if !self.may_read(&mut is_readable) || !self.receive(shared)? {
                        return Some(Interest::Read);
                    }
                    if self.intake.take(&mut self.input).is_err() {
                        self.close_exchange();
                        return None;
                    }
                    self.wait_for_rest();
                    if self.intake.is_done() {
                        self.next()?;
                    }
                }
                State::Held(_) => {
                    if !self.may_read(&mut is_readable) || !self.receive(shared)? {
                        return Some(self.held());
                    }
                    if self.intake.take(&mut self.input).is_err() {
                        self.close_exchange();
                        return None;
                    }
                    return Some(self.held());
                }
                State::Streams(_) => return self.converse(Some(is_readable), shared),
                State::Linger => {
                    if !std::mem::take(&mut is_readable) || !self.receive(shared)? {
                        return Some(Interest::Read);
                    }
                    self.input.clear();
                    self.wait_for_rest();
                }
            }
        }
    }

    /// What to wait for while a request does: news of the client, unless it has sent so much
    /// already that only its end is of any interest.
    fn held(&self) -> Interest {
        match self.input.len() < 1 << 16 {
            true => Interest::Read,
            false => Interest::Nothing,
        }
    }
    /// Go on with the handshake. The answer is what to wait for, or nothing once it is over.
    fn greet(&mut self, is_readable: bool, shared: &mut Shared) -> Option<Option<Interest>> {
        let config = Rc::clone(&self.config);
        let choice = Choice(&config.listeners[self.place.0].sites[self.place.1]);
        let text = match self.stream.greet(is_readable, &mut shared.room, &choice) {
            Greeting::Wait(interest) => return Some(Some(interest)),
            Greeting::Over => {
                if let Some(agreed) = self.stream.agreed() {
                    self.server = choice.server(agreed.name.as_deref());
                    self.settings = config.settings(self.server);
                    let _ = self.link.agreed.set(agreed.clone());
                    self.stream.set_size(self.settings.ssl_buffer_size);
                }
                self.begin_requests();
                let agreed = self.link.agreed.get();
                if agreed.is_some_and(|agreed| agreed.protocol.as_deref() == Some(b"h2")) {
                    self.begin_h2();
                }
                return Some(None);
            }
            Greeting::Plain(count) => {
                self.is_astray = true;
                self.input.extend(&shared.room[..count]);
                self.is_fresh = true;
                self.begin_requests();
                return Some(None);
            }
            Greeting::Gone => "peer closed connection in SSL handshake".into(),
            Greeting::Broken(error) => format!("SSL_do_handshake() failed ({})", cause(&error)),
            Greeting::Failed(why) => format!("SSL_do_handshake() failed (SSL: {why})"),
        };
        self.tell(
            shared,
            &format!("{text} while SSL handshaking{}", self.whom()),
        );
        None
    }
    fn begin_requests(&mut self) {
        self.state = State::Idle;
        self.deadline = Instant::now() + self.settings.client_header_timeout;
    }

    /// Whether there is something to read, the end included.
    fn may_read(&self, is_readable: &mut bool) -> bool {
        std::mem::take(is_readable) || self.stream.is_over()
    }
    /// Take input. False means that there is none yet.
    fn receive(&mut self, shared: &mut Shared) -> Option<bool> {
        match self.stream.read(&mut shared.room) {
            Ok(0) => {
                self.left(None, shared);
                None
            }
            Ok(count) => {
                self.input.extend(&shared.room[..count]);
                self.is_fresh = true;
                Some(true)
            }
            Err(error) if is_early(&error) => Some(false),
            Err(error) => {
                self.left(Some(error), shared);
                None
            }
        }
    }
    /// The client went away.
    fn left(&mut self, error: Option<io::Error>, shared: &Shared) {
        let part = match self.parser.has_line() {
            true => "headers",
            false => "line",
        };
        let failed = |error: &io::Error| match error.raw_os_error() {
            Some(_) => format!("recv() failed ({})", cause(error)),
            None => format!("SSL_read() failed (SSL: {error})"),
        };
        match &self.state {
            State::Idle => {
                let (client, is_first) = (self.link.client(), self.link.requests.get() == 0);
                let text = match (&error, is_first) {
                    (Some(error), true) => failed(error) + " while waiting for request",
                    (Some(error), false) => failed(error) + " while waiting for the next request",
                    (None, true) => "client closed connection while waiting for request".into(),
                    (None, false) => {
                        self.tell(
                            shared,
                            &format!("client {client} closed keepalive connection"),
                        );
                        return;
                    }
                };
                self.tell(shared, &(text + &self.whom()));
            }
            State::Head => {
                let text = match &error {
                    Some(error) => failed(error),
                    None => "client prematurely closed connection".into(),
                };
                self.give_up(
                    400,
                    &format!("{text} while reading client request {part}"),
                    shared,
                );
            }
            State::Held(x) => {
                let text = match &error {
                    Some(error) => failed(error),
                    None => "client prematurely closed connection".into(),
                };
                x.log(Level::Info, &text);
                self.close_exchange();
            }
            State::Rest(_) => self.close_exchange(),
            _ => (),
        }
    }
    /// Who the client is, and where it came to, for a message without a request.
    fn whom(&self) -> String {
        format!(
            ", client: {}, server: {}",
            self.link.client(),
            self.link.address
        )
    }
    fn tell(&self, shared: &Shared, text: &str) {
        let logs = &self.settings.error_log;
        let number = Some(self.link.number);
        report(
            &self.config.logs,
            &shared.clock,
            logs,
            Level::Info,
            number,
            text,
        );
    }

    /// Nothing happened in time. The answer is what `go` gives.
    pub fn expire(&mut self, shared: &mut Shared) -> Option<Interest> {
        if std::mem::take(&mut self.is_paused) {
            return self.go(false, shared);
        }
        if matches!(self.state, State::Streams(_)) {
            return self.converse(None, shared);
        }
        match std::mem::replace(&mut self.state, State::Linger) {
            State::Held(mut x) => {
                let reply = x.go_on();
                self.reply(x, reply, shared)?;
                return self.go(false, shared);
            }
            state => self.state = state,
        }
        let timed = timed_out();
        let settings = match &self.state {
            State::Answer(x, _) => x.settings(),
            _ => Rc::clone(&self.settings),
        };
        match &self.state {
            State::Greeting => {
                let text = format!("{timed} while SSL handshaking{}", self.whom());
                self.tell(shared, &text);
            }
            State::Idle if self.link.requests.get() == 0 => {
                self.tell(
                    shared,
                    &format!("{timed} while waiting for request{}", self.whom()),
                );
            }
            State::Head => {
                let part = if self.parser.has_line() {
                    "headers"
                } else {
                    "line"
                };
                self.give_up(
                    408,
                    &format!("{timed} while reading client request {part}"),
                    shared,
                );
            }
            State::Answer(x, _) => {
                x.log(
                    Level::Info,
                    &format!("{timed} while sending response to client"),
                );
                self.close_exchange();
            }
            State::Rest(_) => self.close_exchange(),
            _ => (),
        }
        let is_waited_for = matches!(self.state, State::Head | State::Answer(..));
        if settings.reset_timedout_connection && is_waited_for {
            self.stream.break_off();
            let _ = socket::reset_on_close(self.stream.fd());
        }
        None
    }

    /// The request as far as it is here, with the server that its host names.
    fn exchange(&mut self, shared: &Shared) -> Box<Exchange> {
        let request = std::mem::take(&mut self.parser.request);
        let site = &self.config.listeners[self.place.0].sites[self.place.1];
        // One without a host has the name "".
        let host = request
            .host
            .as_deref()
            .or((request.version == 10).then_some(b""));
        let found = host.and_then(|host| site.names.find(host, host));
        let (server, groups) = match found {
            Some(Match { value, by }) => (
                *value,
                by.map(|(pattern, groups)| (Rc::clone(pattern), groups)),
            ),
            // A head that does not hold is for the server that the handshake named.
            None if host.is_none() => (self.server, None),
            None => (site.default_server(), None),
        };
        let host = request.host.clone().unwrap_or_default();
        let (config, link) = (Rc::clone(&self.config), Rc::clone(&self.link));
        let mut x = Exchange::new(config, Rc::clone(&shared.clock), link, request, server);
        x.started = self.began;
        if let Some((pattern, groups)) = groups {
            x.matched(&pattern, host, groups);
        }
        Box::new(x)
    }
    /// End a request that did not come whole, without an answer.
    fn give_up(&mut self, status: u16, text: &str, shared: &Shared) {
        let mut x = self.exchange(shared);
        x.log(Level::Info, text);
        x.status = status;
        write_logs(&mut x);
    }

    /// Read on in the head, and make the answer once it is whole.
    fn head(&mut self, shared: &mut Shared) -> Option<()> {
        if self.is_idle() {
            self.state = State::Head;
            self.began = Instant::now();
            self.deadline = self.began + self.settings.client_header_timeout;
            self.link.requests.set(self.link.requests.get() + 1);
            self.parser.start(&self.settings);
        }
        let bad = match self.parser.read(&self.input, &self.settings) {
            Next::More => return Some(()),
            Next::Done => None,
            Next::Bad(code, text) => Some((code, text)),
        };
        self.input.drain(..self.parser.taken());
        let ignored = std::mem::take(&mut self.parser.ignored);
        let mut x = self.exchange(shared);
        for text in ignored {
            x.log(Level::Info, &text);
        }
        self.intake = Intake::new(x.request.body);
        let reply = if let Some((code, text)) = bad {
            // What follows belongs to a request that nobody can tell the end of.
            self.intake = Intake::endless();
            if x.request.version == 0 {
                x.request.size = 0;
            }
            x.log(Level::Info, &text);
            x.refuse(code)
        } else if self.intake.take(&mut self.input).is_err() {
            self.intake = Intake::endless();
            x.log(Level::Error, "client sent invalid chunked body");
            x.refuse(400)
        } else if self.is_astray {
            self.intake = Intake::endless();
            x.log(Level::Info, "client sent plain HTTP request to HTTPS port");
            x.refuse(497)
        } else {
            x.answer()
        };
        self.reply(x, reply, shared)
    }
    /// Begin to send an answer, or wait with it.
    fn reply(
        &mut self,
        mut x: Box<Exchange>,
        reply: Result<Reply, Duration>,
        shared: &mut Shared,
    ) -> Option<()> {
        let is_awaited = x.request.version > 10 && self.intake.is_awaited();
        let must_ask = x.request.expects && is_awaited && !x.closes;
        let output = reply.and_then(|reply| reply::finish(&mut x, reply, self.is_last));
        let mut output = match output {
            Ok(Some(output)) => output,
            Ok(None) => {
                x.length = x.request.size + self.intake.size;
                write_logs(&mut x);
                return None;
            }
            Err(pause) => {
                self.deadline = Instant::now() + pause;
                self.state = State::Held(x);
                return Some(());
            }
        };
        if must_ask {
            // So few bytes fit into a buffer that nothing waits in.
            let _ = self.stream.write(b"HTTP/1.1 100 Continue\r\n\r\n");
        }
        if let Err(error) = output.join_small(&mut shared.spare) {
            x.log(
                Level::Alert,
                &format!("a file got shorter while it was read ({error})"),
            );
            write_logs(&mut x);
            return None;
        }
        self.prepare(&mut x, &output);
        self.state = State::Answer(x, output);
        Some(())
    }
    /// Set up the connection for an answer.
    fn prepare(&mut self, x: &mut Exchange, output: &Output) {
        let settings = x.settings();
        let is_net = self.stream.is_net();
        if settings.tcp_nodelay && is_net && !std::mem::replace(&mut self.has_no_delay, true) {
            let _ = socket::set(self.stream.fd(), Setting::NoDelay, 1);
        }
        if settings.tcp_nopush && output.uses_sendfile && output.body.file.is_some() && is_net {
            self.cork(true);
        }
        self.rate = pace(x);
    }
    /// Keep the end of the data back until there is more, or let it go: TCP_CORK of tcp(7).
    fn cork(&mut self, is_on: bool) {
        if cfg!(target_os = "linux") {
            let on = i32::from(is_on).to_ne_bytes();
            let _ = socket::set_bytes(self.stream.fd(), 6, 3, &on);
            self.is_corked = is_on;
        }
    }

    fn send(&mut self) -> Sent {
        let State::Answer(x, output) = &mut self.state else {
            return Sent::Broken;
        };
        let settings = x.settings();
        let mut left = match (output.uses_sendfile, settings.sendfile_max_chunk) {
            (false, _) | (_, 0) => TURN,
            (true, most) => most,
        };
        let timeout = settings.send_timeout;
        let wait = |deadline: &mut Instant, interest| {
            *deadline = Instant::now() + timeout;
            Sent::Wait(interest)
        };
        loop {
            let mut most = left;
            if let Some((rate, after)) = self.rate {
                match allowance(rate, after, x.sent, x.started.elapsed()) {
                    Ok(count) => most = most.min(count),
                    Err(pause) => {
                        self.is_paused = true;
                        self.deadline = Instant::now() + pause;
                        return Sent::Wait(Interest::Nothing);
                    }
                }
            }
            if most == 0 {
                return wait(&mut self.deadline, Interest::Write);
            }
            let asked;
            let result = if output.at < output.ready.len() {
                let bytes = &output.ready[output.at..];
                asked = bytes.len().min(most);
                let result = self.stream.write(&bytes[..asked]);
                output.at += result.as_ref().map_or(0, |count| *count);
                result
            } else {
                match output.advance(x) {
                    Ok(Turn::End) => match self.stream.flush() {
                        Ok(true) => return Sent::All,
                        Ok(false) => return wait(&mut self.deadline, Interest::Write),
                        Err(error) => {
                            asked = 0;
                            Err(error)
                        }
                    },
                    Ok(Turn::Bytes) => continue,
                    Ok(Turn::File(from, to)) => {
                        let Some(file) = &output.body.file else {
                            return Sent::Broken;
                        };
                        let mut at = from;
                        asked = usize::try_from(to - from).unwrap_or(usize::MAX).min(most);
                        let result = send_file(self.stream.fd(), file, &mut at, asked);
                        output.moved(at);
                        match result {
                            Ok(0) => {
                                x.log(Level::Alert, "a file got shorter while it was sent");
                                return Sent::Broken;
                            }
                            // Without such a call the bytes go through this process.
                            Err(error) if is_missing(&error) => {
                                output.uses_sendfile = false;
                                continue;
                            }
                            result => result,
                        }
                    }
                    Err(error) => {
                        x.log(
                            Level::Alert,
                            &format!("a file got shorter while it was sent ({error})"),
                        );
                        return Sent::Broken;
                    }
                }
            };
            match result {
                Ok(count) => {
                    x.sent += count as u64;
                    left -= count;
                    // The system took what it had room for.
                    if count < asked {
                        return wait(&mut self.deadline, Interest::Write);
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => (),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    return wait(&mut self.deadline, Interest::Write);
                }
                Err(error) => {
                    let text = format!(
                        "send() failed ({}) while sending response to client",
                        cause(&error)
                    );
                    x.log(Level::Info, &text);
                    return Sent::Broken;
                }
            }
        }
    }
    /// The whole answer is out.
    fn sent(&mut self, shared: &mut Shared) -> Option<()> {
        if self.is_corked {
            self.cork(false);
        }
        let State::Answer(mut x, mut output) = std::mem::replace(&mut self.state, State::Linger)
        else {
            return None;
        };
        x.is_complete = true;
        if output.ready.capacity() > shared.spare.capacity() {
            shared.spare = std::mem::take(&mut output.ready);
        }
        let settings = x.settings();
        if output.keeps {
            self.state = State::Rest(x);
            if self.intake.is_done() {
                return self.next();
            }
            self.until = Instant::now() + settings.lingering_time;
            self.wait_for_rest();
            return Some(());
        }
        let may_send = !self.intake.is_done() || !self.input.is_empty();
        x.length = x.request.size + self.intake.size;
        write_logs(&mut x);
        self.part(&settings, may_send)
    }
    /// Say that nothing more comes, and wait for the client to see it.
    fn part(&mut self, settings: &Settings, may_send: bool) -> Option<()> {
        let lingers = match settings.lingering_close {
            Extent::Off => false,
            Extent::On => may_send,
            Extent::Always => true,
        };
        if !lingers {
            return None;
        }
        // Closing now would make the system throw away what the client has not read yet.
        self.stream.end();
        self.input.clear();
        self.until = Instant::now() + settings.lingering_time;
        self.wait_for_rest();
        Some(())
    }
    fn wait_for_rest(&mut self) {
        self.deadline = self
            .until
            .min(Instant::now() + self.settings.lingering_timeout);
    }
    /// The request is over, and the next one may come.
    fn next(&mut self) -> Option<()> {
        let State::Rest(mut x) = std::mem::replace(&mut self.state, State::Idle) else {
            return None;
        };
        x.length = x.request.size + self.intake.size;
        write_logs(&mut x);
        self.deadline = Instant::now() + x.settings().keepalive_timeout.0;
        // Its buffers serve the next request.
        self.parser.request = x.request;
        self.is_fresh = !self.input.is_empty();
        self.link.pipelined.set(self.is_fresh);
        if !self.is_fresh {
            self.input = Vec::new();
            self.stream.rest();
        }
        (self.is_fresh || !self.is_last).then_some(())
    }
    /// Log a request whose connection breaks, or is broken off.
    pub fn close_exchange(&mut self) {
        let mut state = std::mem::replace(&mut self.state, State::Linger);
        match &mut state {
            State::Answer(..) => self.stream.break_off(),
            State::Held(x) => x.status = 499,
            State::Streams(session) if !session.is_idle() => {
                self.stream.break_off();
                session.close(None);
            }
            _ => (),
        }
        if let State::Answer(mut x, _) | State::Held(mut x) | State::Rest(mut x) = state {
            x.length = x.request.size + self.intake.size;
            write_logs(&mut x);
        }
    }
}

fn timed_out() -> String {
    let error = io::Error::from_raw_os_error(TIMED_OUT);
    format!("client timed out ({})", cause(&error))
}
/// What limit_rate says of an answer: the bytes for each second, and how many go out ahead.
fn pace(x: &mut Exchange) -> Option<(u64, u64)> {
    let settings = x.settings();
    let mut size = |value: &crate::value::Value| units::size(&x.expand(value)).unwrap_or(0);
    let (rate, after) = (size(&settings.limit_rate), size(&settings.limit_rate_after));
    let rate = x.rate.unwrap_or(rate);
    (rate != 0).then_some((rate, after))
}
pub fn is_early(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
    )
}
/// Whether the system, or the kind of file, has no sendfile(2).
fn is_missing(error: &io::Error) -> bool {
    use io::ErrorKind::{InvalidInput, Unsupported};
    matches!(error.kind(), InvalidInput | Unsupported)
}
/// How much of an answer may go out now, or how long nothing may.
fn allowance(rate: u64, after: u64, sent: u64, since: Duration) -> Result<usize, Duration> {
    // One buffer goes out at once.
    let allowed = u128::from(after)
        + u128::from(rate.min(32768))
        + u128::from(rate) * since.as_millis() / 1000;
    let sent = u128::from(sent);
    if sent < allowed {
        return Ok(usize::try_from(allowed - sent).unwrap_or(usize::MAX));
    }
    let pause = (sent - allowed) * 1000 / u128::from(rate) + 1;
    // Fewer and larger parts cost less, and the client sees the same speed.
    Err(Duration::from_millis(pause.clamp(100, 60_000) as u64))
}

/// Write a request to its access logs.
fn write_logs(x: &mut Exchange) {
    x.is_over = true;
    let settings = x.settings();
    for log in settings.access_log.iter() {
        if let Some(only) = &log.only {
            if !is_wanted(&x.expand(only)) {
                continue;
            }
        }
        let line = x.log_line(&log.format);
        match &log.file {
            LogTarget::File(file) => x.config.logs.append(*file, &line, log.buffer, log.flush),
            LogTarget::Named(value) => {
                let path = x.expand(value);
                let leads_out = x.leads_out(&path, value, b"");
                let write = || {
                    if leads_out {
                        return Err(io::ErrorKind::InvalidFilename.into());
                    }
                    io::Write::write_all(&mut crate::log::open(&path)?, &line)
                };
                if let Err(error) = write() {
                    let path = shown(&path);
                    x.log(
                        Level::Crit,
                        &format!(
                            "open() \"{path}\" failed ({}) while logging request",
                            cause(&error)
                        ),
                    );
                }
            }
        }
    }
}

#[test]
fn the_pace_of_an_answer() {
    let after = |millis| Duration::from_millis(millis);
    assert_eq!(allowance(1000, 500, 0, after(0)), Ok(1500));
    assert_eq!(allowance(1000, 500, 1500, after(0)), Err(after(100)));
    assert_eq!(allowance(1000, 500, 1500, after(250)), Ok(250));
    assert_eq!(allowance(1000, 0, 4000, after(1000)), Err(after(2001)));
}
