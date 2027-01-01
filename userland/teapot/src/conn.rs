//! One connection: its requests, one after the other, and their answers.
mod carrier;
mod streams;
mod tunnel;

use crate::{
    body::Intake,
    callers::{admit, Refusal},
    channel::{Channel, Greeting},
    conf::*,
    door::{Client, Door},
    log::{cause, report, shown, Clock},
    names::Match,
    proxied::{self, Start},
    quic::Line,
    reply::{self, Output, Turn},
    request::{Next, Parser},
    serve::{Exchange, Link, Pending, Reply},
    status::{Inquest, Notes},
    tally::{Counter, Doing},
    tls::Choice,
    units,
    upstream::Net,
    vars::is_wanted,
};
use bu_quic::Fault;
use bu_sys::{
    events::{send_file, Interest},
    socket::{self, Setting},
};
use bu_tls::server::Agreed;
use carrier::{Carrier, Flushed};
use std::{
    io,
    rc::Rc,
    time::{Duration, Instant},
};
use tunnel::{Held, Side, Tunnel};

/// What the connections of a worker share.
pub struct Shared {
    pub clock: Rc<Clock>,
    /// Where input goes first.
    pub room: Vec<u8>,
    /// A buffer that no answer uses at present.
    pub spare: Vec<u8>,
    pub net: Rc<Net>,
    pub counter: Counter,
}

enum State {
    /// Ahead of the end of the header that says whose connection it is.
    Preface,
    /// In the handshake of TLS.
    Greeting,
    /// Behind it, while responders are asked about the certificate of the client.
    Asking(Box<Inquest>),
    /// Between two requests, or ahead of the first one.
    Idle,
    Head,
    Answer(Box<Exchange>, Output),
    /// limit_req lets the request wait.
    Held(Box<Exchange>),
    /// Another server has the request, and its answer did not begin.
    Fetch(Box<Exchange>),
    /// The client and another server speak a protocol of their own.
    Tunnel(Box<Exchange>),
    /// The answer is out, and the rest of the body of the request is not here yet.
    Rest(Box<Exchange>),
    /// The answer said that the connection ends, and the client may still be sending.
    Linger,
    /// Requests over HTTP/2 or HTTP/3.
    Streams(Box<streams::Session>),
}

pub struct Connection {
    stream: Channel,
    link: Rc<Link>,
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
    deadline: Instant,
    /// When the client has to have taken something of the answer, or sent more of its body.
    stuck: Option<Instant>,
    /// Whether nothing more comes from the client, and its request goes on without it.
    is_gone: bool,
    /// Whether it ends behind the present answer: the worker ends, or has other settings now.
    is_last: bool,
    /// Whether the client heard that no other request gets an answer.
    is_ending: bool,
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

impl Client for Connection {
    fn stream(&mut self) -> &mut Channel {
        &mut self.stream
    }
    fn link(&self) -> &Link {
        &self.link
    }
    /// The line of a connection over QUIC.
    fn line(&mut self) -> Option<&mut Line> {
        match &mut self.state {
            State::Streams(session) => session.line(),
            _ => None,
        }
    }
    fn doing(&self) -> Doing {
        match &self.state {
            State::Preface | State::Greeting | State::Asking(_) | State::Idle => Doing::Waits,
            State::Head => Doing::Reads,
            State::Streams(session) if session.is_idle() => Doing::Waits,
            _ => Doing::Writes,
        }
    }
    fn is_kept(&self) -> bool {
        let is_idle = match &self.state {
            State::Streams(session) => session.is_over() && !session.is_in_request(),
            _ => self.is_idle(),
        };
        is_idle && self.link.requests.get() != 0
    }
    fn leave(&mut self) -> bool {
        self.is_last = true;
        if let State::Streams(session) = &mut self.state {
            session.leave(&mut self.stream);
            return session.is_over();
        }
        self.is_kept()
    }
    fn is_gone(&self) -> bool {
        self.is_gone
    }
    fn deadline(&self) -> Instant {
        self.deadline
    }
    fn go(&mut self, is_readable: bool, shared: &mut Shared) -> Option<Interest> {
        self.advance(is_readable, shared)
    }
    fn hear_upstream(&mut self, shared: &mut Shared) -> Option<Interest> {
        match self.state {
            State::Streams(_) => self.converse(None, shared),
            _ => self.go(false, shared),
        }
    }
    fn expire(&mut self, shared: &mut Shared) -> Option<Interest> {
        self.run_out(shared)
    }
    fn close_exchange(&mut self) {
        self.close_exchange_as(None);
    }
}

impl Connection {
    /// One for a client that just came in, or for a line, which comes with a stream that has no
    /// bytes.
    pub fn new(door: Door, line: Option<Box<Line>>) -> Self {
        let Door {
            stream,
            link,
            config,
            place,
            input,
        } = door;
        let site = &config.listeners[place.0].sites[place.1];
        let server = site.default_server();
        let settings = config.settings(server);
        let began = link.started;
        // The parts of a handshake are small, and none may wait for the next.
        let has_no_delay = stream.has_tls() && stream.is_net() && settings.tcp_nodelay;
        if has_no_delay {
            let _ = socket::set(stream.fd(), Setting::NoDelay, 1);
        }
        let deadline = began + settings.client_header_timeout;
        // Where another listener saw to TLS, what came of that has to hold for this one.
        let state = match (line, site.is_proxied, stream.has_tls()) {
            (Some(line), ..) => State::Streams(Box::new(streams::Session::new(
                Carrier::Three(line),
                deadline,
            ))),
            (None, true, _) => State::Preface,
            (None, false, true) => State::Greeting,
            (None, false, false) => State::Idle,
        };
        Self {
            stream,
            server,
            is_astray: false,
            link,
            config,
            place,
            deadline,
            settings,
            parser: Parser::default(),
            is_fresh: !input.is_empty(),
            input,
            intake: Intake::default(),
            state,
            began,
            rate: None,
            is_paused: false,
            has_no_delay,
            is_corked: false,
            until: began,
            stuck: None,
            is_gone: false,
            is_last: false,
            is_ending: false,
        }
    }
    /// Whether it waits for a request of which nothing is here.
    fn is_idle(&self) -> bool {
        matches!(self.state, State::Idle)
    }

    /// Go on as far as it goes. Nothing means that the connection is over.
    fn advance(&mut self, mut is_readable: bool, shared: &mut Shared) -> Option<Interest> {
        loop {
            if let State::Answer(x, _) | State::Rest(x) | State::Held(x) | State::Tunnel(x) =
                &mut self.state
            {
                x.go_beside(&shared.net, self.link.token.get());
            }
            match &mut self.state {
                State::Preface => {
                    if !std::mem::take(&mut is_readable) && !self.stream.has_news() {
                        return Some(Interest::Read);
                    }
                    if !self.preface(shared)? {
                        continue;
                    }
                    let is_next = matches!(self.state, State::Greeting);
                    is_readable = is_next && self.is_fresh && self.link.elsewhere.is_none();
                    self.is_fresh &= !is_readable;
                }
                State::Greeting => {
                    if let Some(interest) = self.greet(std::mem::take(&mut is_readable), shared)? {
                        return Some(interest);
                    }
                    // What came along with the end of the handshake is no news to the system.
                    is_readable = !self.is_fresh;
                }
                State::Asking(inquest) => {
                    let mut said = Vec::new();
                    let found = inquest.go(&shared.net, &mut said);
                    let wake = inquest.wake();
                    self.say_all(shared, said);
                    let Some(refusal) = found else {
                        // Only its end is of interest now.
                        self.deadline = wake.map_or(self.until, |wake| wake.min(self.until));
                        return Some(Interest::Nothing);
                    };
                    if let Ok(Some(agreed)) = self.made(&shared.clock) {
                        self.settle_agreed(agreed, refusal);
                    }
                    self.begin_requests();
                    self.take_ahead(shared)?;
                    is_readable = true;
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
                State::Fetch(_) => {
                    if let Some(interest) = self.fetch(std::mem::take(&mut is_readable), shared)? {
                        return Some(interest);
                    }
                }
                State::Tunnel(_) => return self.pass_on(is_readable, shared),
                // The other server hears that the client is gone, or gets more of its request.
                State::Answer(x, _) if is_readable && x.is_relaying() => {
                    is_readable = false;
                    if let Err(code) = self.receive_part(shared)? {
                        self.break_exchange(code);
                        return None;
                    }
                }
                State::Answer(..) => match self.send() {
                    Sent::Wait(interest) => {
                        // What went to the other server meanwhile made room for more.
                        let State::Answer(x, _) = &self.state else {
                            return Some(interest);
                        };
                        if self.input.is_empty() || self.intake.is_done() || !x.takes_body() {
                            return Some(interest);
                        }
                        if let Err(code) = self.collect(shared) {
                            self.break_exchange(code);
                            return None;
                        }
                    }
                    Sent::All => self.sent(shared)?,
                    Sent::Broken => {
                        self.close_exchange();
                        return None;
                    }
                },
                State::Rest(x) if self.is_ending || self.intake.is_done() => {
                    if x.has_beside() {
                        let is_readable = std::mem::take(&mut is_readable);
                        return self.wait_beside(is_readable, shared);
                    }
                    match self.is_ending {
                        true => self.end_request()?,
                        false => self.next()?,
                    }
                }
                State::Rest(_) => {
                    if !self.may_read(&mut is_readable) || !self.receive(shared)? {
                        self.wait_with_copies();
                        return Some(Interest::Read);
                    }
                    if self.intake.take(&mut self.input).is_err() {
                        self.close_exchange();
                        return None;
                    }
                    self.wait_for_rest();
                }
                State::Held(x) => {
                    // What it has beside it can have to go on before.
                    self.deadline = x.wake().map_or(self.until, |wake| wake.min(self.until));
                    // The body waits in the input, since another server may get it.
                    if self.may_read(&mut is_readable) {
                        self.receive(shared)?;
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

    /// What to wait for while a request does: news of the client, unless it is gone, or has sent
    /// so much already that only its end is of any interest.
    fn held(&self) -> Interest {
        match !self.is_gone && self.input.len() < 1 << 16 {
            true => Interest::Read,
            false => Interest::Nothing,
        }
    }
    /// Read whose connection it is. False means that not all of that is here.
    fn preface(&mut self, shared: &mut Shared) -> Option<bool> {
        let more = self.stream.read_ahead(&mut shared.room);
        let more = match more {
            Err(error) if is_early(&error) && std::mem::take(&mut self.is_fresh) => Ok(None),
            more => more.map(Some),
        };
        let text = match more {
            Ok(Some(0)) => {
                self.break_preface("client closed connection", shared);
                return None;
            }
            Ok(count) => {
                self.input.extend(&shared.room[..count.unwrap_or(0)]);
                match proxied::read(&self.input) {
                    Start::Part => return Some(false),
                    Start::Whole(size, origin) => {
                        self.input.drain(..size);
                        if let Some(origin) = origin {
                            let _ = self.link.origin.set(Box::new(origin));
                        }
                        self.is_fresh = !self.input.is_empty();
                        self.begin_requests();
                        // What came behind it is no part of a handshake if there was one already.
                        let is_open = self.link.elsewhere.is_some();
                        if is_open || self.stream.put_back(&mut self.input) {
                            self.state = State::Greeting;
                        }
                        return Some(true);
                    }
                    Start::Broken(text) => text,
                }
            }
            Err(error) if is_early(&error) => return Some(false),
            Err(error) => {
                self.break_preface(&format!("recv() failed ({})", cause(&error)), shared);
                return None;
            }
        };
        let text = format!("{text} while reading PROXY protocol{}", self.whom());
        self.say(shared, Level::Error, &text);
        None
    }
    /// Nothing more comes of the header. What is here of it says more than the reason.
    fn break_preface(&mut self, why: &str, shared: &Shared) {
        let (level, why) = match self.input.is_empty() {
            true => (Level::Info, why.into()),
            false => {
                let size = self.input.len().min(100);
                let end = self.input[..size].iter().position(|byte| *byte == b'\r');
                let part = String::from_utf8_lossy(&self.input[..end.unwrap_or(size)]);
                (
                    Level::Error,
                    format!("{why} behind a part of a header: \"{part}\""),
                )
            }
        };
        let text = format!("{why} while reading PROXY protocol{}", self.whom());
        self.say(shared, level, &text);
    }
    /// Go on with the handshake. The answer is what to wait for, or nothing once it is over.
    fn greet(&mut self, is_readable: bool, shared: &mut Shared) -> Option<Option<Interest>> {
        let config = Rc::clone(&self.config);
        let link = Rc::clone(&self.link);
        let clock = Rc::clone(&shared.clock);
        let choice = Choice {
            site: &config.listeners[self.place.0].sites[self.place.1],
            config: &config,
            clock: &clock,
            link: &link,
        };
        let greeting = match &link.elsewhere {
            Some(_) => Greeting::Over,
            None => self.stream.greet(is_readable, &mut shared.room, &choice),
        };
        if let (Greeting::Over, Some(own)) = (&greeting, &link.elsewhere) {
            self.server = choice.server(own.name.as_deref());
        }
        let made = match greeting {
            Greeting::Over => self.made(&clock),
            _ => Ok(None),
        };
        let text = match greeting {
            Greeting::Wait(interest) => return Some(Some(interest)),
            Greeting::Over if made.is_err() => made.err().unwrap_or_default().into(),
            Greeting::Over => {
                self.link.is_early.set(self.stream.is_early());
                if let Ok(Some(agreed)) = made {
                    let inquest = self.agree(&choice, &agreed);
                    self.stream.set_size(self.settings.ssl_buffer_size);
                    if let Some(inquest) = inquest {
                        self.state = State::Asking(Box::new(inquest));
                        self.until = Instant::now() + self.settings.client_header_timeout;
                        return Some(None);
                    }
                    self.settle_agreed(agreed, None);
                }
                self.begin_requests();
                self.take_ahead(shared)?;
                return Some(None);
            }
            Greeting::Plain(count) => {
                self.is_astray = true;
                self.input.extend(&shared.room[..count]);
                self.is_fresh = true;
                self.begin_requests();
                self.take_ahead(shared)?;
                return Some(None);
            }
            Greeting::Gone => "peer closed connection in SSL handshake".into(),
            Greeting::Broken(error) => format!("SSL_do_handshake() failed ({})", cause(&error)),
            Greeting::Failed(why) => format!("SSL_do_handshake() failed (SSL: {why})"),
        };
        self.tell_greeting(shared, &text);
        None
    }
    /// What came of the handshake here, or of the one with another listener for the server that the
    /// client named there.
    fn made(&self, clock: &Rc<Clock>) -> Result<Option<Agreed>, &'static str> {
        let Some(agreed) = &self.link.elsewhere else {
            return Ok(self.stream.agreed().cloned());
        };
        let choice = Choice {
            site: &self.config.listeners[self.place.0].sites[self.place.1],
            config: &self.config,
            clock,
            link: &self.link,
        };
        choice.take_over(self.server, agreed).map(Some)
    }
    fn tell_greeting(&self, shared: &Shared, text: &str) {
        self.tell(
            shared,
            &format!("{text} while SSL handshaking{}", self.whom()),
        );
    }
    /// Go on with the server that the handshake named. The answer is what it has to ask about the
    /// client first.
    fn agree(&mut self, choice: &Choice<'_>, agreed: &Agreed) -> Option<Inquest> {
        self.server = choice.server(agreed.name.as_deref());
        self.settings = self.config.settings(self.server);
        let caller = agreed.caller.as_ref()?;
        Inquest::new(choice.checks(self.server)?, caller, self.link.token.get())
    }
    /// Take what the handshake came to, with what a responder has against the client.
    fn settle_agreed(&mut self, mut agreed: Agreed, refusal: Option<&'static str>) {
        if let Some(caller) = agreed.caller.as_mut().filter(|_| refusal.is_some()) {
            Rc::make_mut(caller).refusal = refusal;
        }
        let _ = self.link.agreed.set(agreed);
    }
    fn begin_requests(&mut self) {
        self.state = State::Idle;
        self.deadline = Instant::now() + self.settings.client_header_timeout;
        let agreed = self.link.agreed.get();
        if agreed.is_some_and(|agreed| agreed.protocol.as_deref() == Some(b"h2")) {
            self.begin_h2();
        }
    }

    /// Take the rest of what came ahead of everything else, of which the system does not tell.
    fn take_ahead(&mut self, shared: &mut Shared) -> Option<()> {
        while self.stream.has_ahead() && !self.stream.is_over() {
            self.receive(shared)?;
        }
        Some(())
    }
    /// Whether there is something to read, the end included.
    fn may_read(&self, is_readable: &mut bool) -> bool {
        std::mem::take(is_readable) || self.stream.is_over()
    }
    /// Take input. False means that there is none yet.
    fn receive(&mut self, shared: &mut Shared) -> Option<bool> {
        let count = self.read_on(shared)?;
        self.input.extend(&shared.room[..count]);
        Some(count > 0)
    }
    /// Read as many bytes as there are now, up to the size of the buffer.
    fn read_on(&mut self, shared: &mut Shared) -> Option<usize> {
        let result = self.stream.read(&mut shared.room);
        self.link.is_early.set(self.stream.is_early());
        match result {
            Ok(0) => {
                self.left(None, shared);
                None
            }
            Ok(count) => {
                self.is_fresh = true;
                Some(count)
            }
            Err(error) if is_early(&error) => Some(0),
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
            State::Fetch(x) if x.is_in_body() => {
                let text = match &error {
                    Some(error) => failed(error),
                    None => "client prematurely closed connection".into(),
                };
                x.log(Level::Info, &(text + x.doing()));
                self.break_exchange(400);
            }
            State::Fetch(x) | State::Answer(x, _) if x.is_relaying() || x.is_asking() => {
                if x.goes_on_alone() {
                    self.is_gone = true;
                    return;
                }
                let text = match &error {
                    Some(error) => failed(error),
                    None if x.doing().is_empty() || x.is_storing() => {
                        "client prematurely closed connection".into()
                    }
                    None => "client prematurely closed connection, so upstream connection is \
                             closed too"
                        .into(),
                };
                x.log(Level::Info, &(text + x.doing()));
                let code = if x.has_whole_item() { x.status } else { 499 };
                self.break_exchange(code);
            }
            State::Held(x) => {
                let text = match &error {
                    Some(error) => failed(error),
                    None => "client prematurely closed connection".into(),
                };
                x.log(Level::Info, &text);
                self.close_exchange();
            }
            // Its mirrors go on without the client.
            State::Rest(x) if x.has_beside() => self.is_gone = true,
            State::Rest(_) => self.close_exchange(),
            _ => (),
        }
    }
    /// Who the client is, and where it came to, for a message without a request.
    fn whom(&self) -> String {
        self.link.whom()
    }
    fn say_all(&self, shared: &Shared, said: Notes) {
        for (level, text) in said {
            self.say(shared, level, &text);
        }
    }
    fn tell(&self, shared: &Shared, text: &str) {
        self.say(shared, Level::Info, text);
    }
    fn say(&self, shared: &Shared, level: Level, text: &str) {
        let logs = &self.link.logs(&self.settings.error_log);
        let number = Some(self.link.number);
        report(&self.config.logs, &shared.clock, logs, level, number, text);
    }

    /// Nothing happened in time. The answer is what `go` gives.
    fn run_out(&mut self, shared: &mut Shared) -> Option<Interest> {
        if std::mem::take(&mut self.is_paused) {
            return self.go(false, shared);
        }
        if matches!(self.state, State::Streams(_)) {
            return self.converse(None, shared);
        }
        match std::mem::replace(&mut self.state, State::Linger) {
            State::Held(mut x) if self.until <= Instant::now() => {
                let reply = x.go_on();
                let reply = self.pass_over_body(&mut x, reply);
                self.reply(x, reply, shared)?;
                return self.go(false, shared);
            }
            state => self.state = state,
        }
        let is_late = match &self.state {
            State::Fetch(x) | State::Answer(x, _) | State::Rest(x) | State::Tunnel(x) => {
                // The time of the client can have passed as well, and that comes first if it did.
                x.wake().is_some_and(|wake| wake <= self.deadline)
            }
            State::Held(_) => true,
            State::Asking(_) => self.until > Instant::now(),
            _ => false,
        };
        if is_late {
            return self.go(false, shared);
        }
        let timed = timed_out();
        let settings = match &self.state {
            State::Answer(x, _) => x.settings(),
            _ => Rc::clone(&self.settings),
        };
        match &self.state {
            State::Preface => self.break_preface(&timed, shared),
            State::Greeting | State::Asking(_) => {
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
            State::Fetch(x) => {
                x.log(Level::Info, &format!("{timed}{}", x.doing()));
                self.break_exchange(408);
            }
            State::Tunnel(x) => {
                let text = "upstream timed out".to_owned() + &timed["client timed out".len()..];
                x.log(
                    Level::Info,
                    &format!("{text} while proxying upgraded connection"),
                );
                self.close_exchange();
            }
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
        let mut x = Exchange::new(
            config,
            Rc::clone(&shared.clock),
            link,
            Rc::new(request),
            server,
        );
        x.started = self.began;
        if let Some((pattern, groups)) = groups {
            x.matched(&pattern, host, groups);
        }
        Box::new(x)
    }
    /// Count one more request.
    fn count(&self, shared: &Shared) {
        self.link.requests.set(self.link.requests.get() + 1);
        shared.counter.request();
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
            self.count(shared);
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
                Rc::make_mut(&mut x.request).size = 0;
            }
            x.log(Level::Info, &text);
            x.refuse(code)
        } else if self.is_astray {
            self.intake = Intake::endless();
            x.log(Level::Info, "client sent plain HTTP request to HTTPS port");
            x.refuse(497)
        } else if let Err(reply) = self.admit(&mut x) {
            self.intake = Intake::endless();
            reply
        } else {
            x.is_uploaded = self.intake.is_done();
            x.answer()
        };
        let reply = self.pass_over_body(&mut x, reply);
        self.reply(x, reply, shared)
    }
    /// Let a client in, or tell it what is wrong with the certificate that it showed or not, or that
    /// it is too early for this server (RFC 8470 section 5.2), or that its TLS is too old for it.
    fn admit(&self, x: &mut Exchange) -> Result<(), Result<Reply, Pending>> {
        let Some(agreed) = self.link.agreed.get() else {
            return Ok(());
        };
        // That of the connection is still the one that the handshake was about.
        let [own, first] =
            [x.server, self.server].map(|number| self.config.settings(number).ssl_verify_client);
        let other = (x.server != self.server).then_some(first);
        if self.link.is_early.get() && !self.config.settings(x.server).ssl_early_data {
            let text = "client sent early data to a server that takes none";
            x.log(
                Level::Info,
                &format!("{text} while reading client request headers"),
            );
            return Err(x.refuse(425));
        }
        let choice = Choice {
            site: &self.config.listeners[self.place.0].sites[self.place.1],
            config: &self.config,
            clock: &x.clock,
            link: &self.link,
        };
        let is_old = |version| !choice.takes_version(x.server, version);
        if x.server != self.server && agreed.version.is_some_and(is_old) {
            let text = "client requested a server that does not take the negotiated version of TLS";
            x.log(
                Level::Info,
                &format!("{text} while reading client request headers"),
            );
            return Err(x.refuse(421));
        }
        admit(agreed, own, other).map_err(|Refusal(code, text)| {
            x.log(
                Level::Info,
                &format!("{text} while reading client request headers"),
            );
            x.refuse(code)
        })
    }
    /// Take away what is here of a body, where the answer is made: only another server has any
    /// use for it. A page that comes in place of the answer goes without it.
    fn pass_over_body(
        &mut self,
        x: &mut Exchange,
        reply: Result<Reply, Pending>,
    ) -> Result<Reply, Pending> {
        if reply.is_err() {
            return reply;
        }
        x.drop_body();
        if self.intake.take(&mut self.input).is_ok() {
            return reply;
        }
        self.intake = Intake::endless();
        x.log(Level::Error, "client sent invalid chunked body");
        x.refuse(400)
    }
    /// Begin to send an answer, or wait with it.
    fn reply(
        &mut self,
        mut x: Box<Exchange>,
        reply: Result<Reply, Pending>,
        shared: &mut Shared,
    ) -> Option<()> {
        let is_awaited =
            x.request.version > 10 && self.intake.is_awaited() && self.input.is_empty();
        let must_ask = x.request.expects && is_awaited && !x.closes && !x.is_asking();
        let output = reply.and_then(|reply| reply::finish(&mut x, reply, self.is_last));
        let mut output = match output {
            Ok(Some(output)) => output,
            Ok(None) => {
                x.length = x.request.size + self.intake.size;
                write_logs(&mut x);
                return None;
            }
            Err(Pending::Time(pause)) => {
                self.until = Instant::now() + pause;
                self.state = State::Held(x);
                return Some(());
            }
            Err(Pending::Upstream) => {
                if must_ask {
                    let _ = self.stream.write(b"HTTP/1.1 100 Continue\r\n\r\n");
                    Rc::make_mut(&mut x.request).expects = false;
                }
                self.until = Instant::now() + x.settings().client_body_timeout;
                self.state = State::Fetch(x);
                return Some(());
            }
        };
        if must_ask {
            // So few bytes fit into a buffer that nothing waits in.
            let _ = self.stream.write(b"HTTP/1.1 100 Continue\r\n\r\n");
        }
        if let Err(error) = output.join_small(&mut x, &mut shared.spare) {
            x.log_broken(&error);
            write_logs(&mut x);
            return None;
        }
        self.prepare(&mut x, &output);
        self.stuck = None;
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
        if cfg!(any(target_os = "linux", target_os = "breenix")) {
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
        let start = x.sent;
        let mut left = match (output.uses_sendfile, settings.sendfile_max_chunk) {
            (false, _) | (_, 0) => TURN,
            (true, most) => most,
        };
        let timeout = settings.send_timeout;
        let stuck = &mut self.stuck;
        let mut wait = |deadline: &mut Instant, x: &mut Exchange| {
            // News of another server gives the client no more time.
            if x.sent > start || stuck.is_none() {
                *stuck = Some(Instant::now() + timeout);
            }
            x.absorb();
            *deadline = stuck
                .iter()
                .copied()
                .chain(x.wake())
                .min()
                .unwrap_or(*deadline);
            Sent::Wait(Interest::Write)
        };
        loop {
            let mut most = left;
            if let Some((rate, after)) = self.rate {
                match allowance(rate, after, x.sent, x.started.elapsed()) {
                    Ok(count) => most = most.min(count),
                    Err(pause) => {
                        // The client has taken all that it got, and has its time again after that.
                        (self.is_paused, self.stuck) = (true, None);
                        x.absorb();
                        let until = Instant::now() + pause;
                        self.deadline = x.wake().map_or(until, |wake| wake.min(until));
                        return Sent::Wait(Interest::Nothing);
                    }
                }
            }
            if most == 0 {
                return wait(&mut self.deadline, x);
            }
            let asked;
            let result = if output.at < output.ready.len() && !output.is_head_held {
                let bytes = &output.ready[output.at..];
                asked = bytes.len().min(most);
                let result = self.stream.write(&bytes[..asked]);
                output.at += result.as_ref().map_or(0, |count| *count);
                result
            } else {
                match output.advance(x) {
                    Ok(Turn::End) => match self.stream.flush() {
                        Ok(true) => return Sent::All,
                        Ok(false) => return wait(&mut self.deadline, x),
                        Err(error) => {
                            asked = 0;
                            Err(error)
                        }
                    },
                    Ok(Turn::Bytes) => continue,
                    Ok(Turn::Wait) => {
                        self.stuck = None;
                        // Where no server has a time, a thread is reading a file.
                        self.deadline = x.wake().unwrap_or_else(|| Instant::now() + timeout);
                        return Sent::Wait(self.held());
                    }
                    Ok(Turn::Broken) => return Sent::Broken,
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
                        x.log_broken(&error);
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
                        return wait(&mut self.deadline, x);
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => (),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    return wait(&mut self.deadline, x);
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
        if x.has_tunnel() {
            self.state = State::Tunnel(x);
            self.deadline = Instant::now();
            return Some(());
        }
        x.is_complete = true;
        x.end_upstream();
        if output.ready.capacity() > shared.spare.capacity() {
            shared.spare = std::mem::take(&mut output.ready);
        }
        let settings = x.settings();
        if output.keeps {
            self.state = State::Rest(x);
            if self.intake.take(&mut self.input).is_err() {
                self.close_exchange();
                return None;
            }
            if self.intake.is_done() {
                return Some(());
            }
            self.until = Instant::now() + settings.lingering_time;
            self.wait_for_rest();
            return Some(());
        }
        (self.state, self.is_ending) = (State::Rest(x), true);
        Some(())
    }
    /// The last request is over, and so is the connection.
    fn end_request(&mut self) -> Option<()> {
        let State::Rest(mut x) = std::mem::replace(&mut self.state, State::Linger) else {
            return None;
        };
        let may_send = !self.intake.is_done() || !self.input.is_empty();
        x.length = x.request.size + self.intake.size;
        write_logs(&mut x);
        self.part(&x.settings(), may_send)
    }
    /// What to wait for while the answer is out and mirrors of the request are not over.
    fn wait_beside(&mut self, is_readable: bool, shared: &mut Shared) -> Option<Interest> {
        if is_readable && !self.is_gone && self.input.len() < 1 << 16 {
            match self.read_on(shared) {
                None if self.is_gone => (),
                count => {
                    let count = count?;
                    self.input.extend(&shared.room[..count]);
                }
            }
        }
        if let State::Rest(x) = &self.state {
            let far = || Instant::now() + Duration::from_secs(1 << 20);
            self.deadline = x.wake().unwrap_or_else(far);
        }
        Some(self.held())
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
        self.stuck = Some(self.deadline);
    }
    /// The same time while the rest of a body comes in, unless a copy of the request, which has
    /// times of its own, has to go on before.
    fn wait_with_copies(&mut self) {
        if let State::Rest(x) = &self.state {
            let times = [self.stuck, x.wake()].into_iter().flatten();
            self.deadline = times.min().unwrap_or(self.deadline);
        }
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
        self.parser.request = Rc::try_unwrap(x.request).unwrap_or_default();
        self.is_fresh = !self.input.is_empty();
        self.link.pipelined.set(self.is_fresh);
        if !self.is_fresh {
            self.input = Vec::new();
            self.stream.rest();
        }
        (self.is_fresh || !self.is_last && !self.is_gone).then_some(())
    }
    /// Log a request whose connection breaks, or is broken off.
    fn close_exchange_as(&mut self, code: Option<u16>) {
        let mut state = std::mem::replace(&mut self.state, State::Linger);
        match &mut state {
            State::Answer(..) => self.stream.break_off(),
            State::Held(x) => x.status = 499,
            State::Fetch(x) => x.status = 499,
            State::Streams(session) if !session.is_idle() => {
                self.stream.break_off();
                session.close(None);
            }
            _ => (),
        }
        if let State::Answer(mut x, _)
        | State::Held(mut x)
        | State::Fetch(mut x)
        | State::Tunnel(mut x)
        | State::Rest(mut x) = state
        {
            x.status = code.unwrap_or(x.status);
            x.length = x.request.size + self.intake.size;
            write_logs(&mut x);
        }
    }
    /// The same, with a code for the log.
    fn break_exchange(&mut self, code: u16) {
        self.close_exchange_as(Some(code));
    }

    /// Take input while another server has the request, or notice that the client is gone. The
    /// error is a code.
    fn receive_part(&mut self, shared: &mut Shared) -> Option<Result<(), u16>> {
        if self.is_gone || self.input.len() >= 1 << 16 {
            return Some(self.collect(shared));
        }
        let count = match self.read_on(shared) {
            None if self.is_gone => 0,
            count => count?,
        };
        if count > 0 {
            if let State::Fetch(x) = &self.state {
                self.until = Instant::now() + x.settings().client_body_timeout;
            }
        }
        let bytes = &shared.room[..count];
        if let State::Fetch(x) | State::Answer(x, _) = &mut self.state {
            // Most bodies need no other buffer.
            let left = self.intake.left().filter(|_| self.input.is_empty());
            if left.is_some_and(|left| count as u64 <= left) && x.takes_body() {
                self.intake.skip(count as u64);
                return Some(x.take_body(bytes, self.intake.is_done()));
            }
        }
        self.input.extend(bytes);
        Some(self.collect(shared))
    }
    /// Give what is here of the body of the request to the exchange. The error is a code.
    fn collect(&mut self, shared: &mut Shared) -> Result<(), u16> {
        let (State::Fetch(x) | State::Answer(x, _)) = &mut self.state else {
            return Ok(());
        };
        if !x.takes_body() {
            return Ok(());
        }
        let mut part = std::mem::take(&mut shared.spare);
        part.clear();
        let result = match self.intake.pass(&mut self.input, Some(&mut part)) {
            Ok(()) => x.take_body(&part, self.intake.is_done()),
            Err(()) => {
                x.log(Level::Error, "client sent invalid chunked body");
                Err(400)
            }
        };
        shared.spare = part;
        result
    }
    /// Go on with a request at another server. The answer is what to wait for, or nothing once
    /// there is something to send.
    fn fetch(&mut self, is_readable: bool, shared: &mut Shared) -> Option<Option<Interest>> {
        let mut collected = match is_readable || self.stream.is_over() {
            true => self.receive_part(shared)?,
            false => self.collect(shared),
        };
        loop {
            let State::Fetch(x) = &mut self.state else {
                return None;
            };
            // The client left while auth_request had its say, or before an error. What it sent
            // until then is here, and may be all of the request.
            let lacks_body = x.needs_body() && self.input.is_empty();
            let ends = lacks_body || x.is_relaying() && !x.goes_on_alone();
            if self.is_gone && collected.is_ok() && !x.is_asking() && ends {
                x.log(Level::Info, "client prematurely closed connection");
                self.break_exchange(if lacks_body { 400 } else { 499 });
                return None;
            }
            let outcome = match collected {
                Ok(()) => x.fetch(&shared.net, self.link.token.get()),
                Err(code) => {
                    self.intake = Intake::endless();
                    x.closes = true;
                    Some(x.lose_body(code))
                }
            };
            if let Some(outcome) = outcome {
                let State::Fetch(mut x) = std::mem::replace(&mut self.state, State::Linger) else {
                    return None;
                };
                let reply = x.finish(outcome);
                self.reply(x, reply, shared)?;
                return Some(None);
            }
            // What went out made room for more.
            if x.takes_body() && !self.input.is_empty() && !self.intake.is_done() {
                collected = self.collect(shared);
                continue;
            }
            x.go_beside(&shared.net, self.link.token.get());
            let is_awaited = x.takes_body();
            let far = Instant::now() + Duration::from_secs(1 << 20);
            let until = if is_awaited { self.until } else { far };
            self.deadline = x.wake().map_or(until, |wake| wake.min(until));
            return Some(Some(match is_awaited {
                true => Interest::Read,
                false => self.held(),
            }));
        }
    }
    /// Pass on what a client and another server say to each other. Nothing means that one of
    /// them ended it.
    fn pass_on(&mut self, is_readable: bool, shared: &mut Shared) -> Option<Interest> {
        let result = self.tunnel(is_readable, shared);
        let State::Tunnel(x) = &self.state else {
            return None;
        };
        let interest = match result {
            Ok(Some(interest)) => {
                // Copies of the request have times of their own.
                self.deadline = x
                    .wake()
                    .map_or(self.deadline, |wake| wake.min(self.deadline));
                return Some(interest);
            }
            Ok(None) => None,
            Err((call, error)) => {
                let text = format!("{call} failed ({})", cause(&error));
                x.log(
                    Level::Info,
                    &format!("{text} while proxying upgraded connection"),
                );
                None
            }
        };
        self.close_exchange();
        interest
    }
    fn tunnel(
        &mut self,
        mut is_readable: bool,
        shared: &mut Shared,
    ) -> Result<Option<Interest>, (&'static str, io::Error)> {
        let State::Tunnel(x) = &mut self.state else {
            return Ok(None);
        };
        let Some(mut upstream) = x.upstream.take() else {
            return Ok(None);
        };
        let was_over = self.is_gone || upstream.has_ended;
        let mut has_moved = false;
        // Whether the server has all that TLS sealed for it.
        let mut is_flushed = true;
        let mut left = TURN;
        let result = loop {
            let mut moved = 0;
            // The answers first, whose client may wait for them.
            if !upstream.input.is_empty() {
                match done(self.stream.write(&upstream.input)) {
                    Ok(count) => {
                        upstream.input.drain(..count);
                        (moved, x.sent) = (moved + count, x.sent + count as u64);
                    }
                    // The server still gets the last words of a client that hears nothing more.
                    Err(_) if self.is_gone => upstream.input.clear(),
                    Err(error) => break Err(("send()", error)),
                }
            }
            let back = &mut upstream.input;
            let mut back = std::mem::take(back);
            let mut has_ended = upstream.has_ended;
            let mut failed = None;
            if let Some(socket) = upstream.tunnel_socket().filter(|_| !has_ended) {
                if back.is_empty() && socket.has_input() {
                    match socket.read(&mut back, 1 << 16) {
                        Ok(0) => has_ended = true,
                        Ok(count) => {
                            x.attempts
                                .last_mut()
                                .into_iter()
                                .for_each(|own| own.received += count as u64);
                            moved += count;
                        }
                        Err(error) if is_early(&error) => (),
                        Err(error) => failed = Some(("recv()", error)),
                    }
                }
                if !self.input.is_empty() {
                    match done(socket.write(&self.input)) {
                        Ok(count) => {
                            self.input.drain(..count);
                            x.attempts
                                .last_mut()
                                .into_iter()
                                .for_each(|own| own.sent += count as u64);
                            moved += count;
                        }
                        Err(error) => failed = Some(("send()", error)),
                    }
                }
                match socket.flush() {
                    Ok(is_done) => is_flushed = is_done,
                    Err(error) => failed = Some(("send()", error)),
                }
            }
            (upstream.input, upstream.has_ended) = (back, has_ended);
            if has_ended {
                (failed, is_flushed) = (None, true);
            }
            if let Some(failed) = failed {
                break Err(failed);
            }
            if is_readable && !self.is_gone && self.input.len() < 1 << 16 {
                let result = self.stream.read(&mut shared.room);
                self.link.is_early.set(self.stream.is_early());
                match result {
                    Ok(0) => self.is_gone = true,
                    Ok(count) => {
                        self.input.extend(&shared.room[..count]);
                        moved += count;
                    }
                    Err(error) if is_early(&error) => is_readable = false,
                    Err(error) => break Err(("recv()", error)),
                }
            }
            // The end of TLS can come along with the last words, and is no news after that.
            self.is_gone |= self.stream.is_over();
            if has_ended {
                // Nobody waits for what the client says now, and the client still gets the rest.
                self.input.clear();
            }
            has_moved |= moved > 0;
            left = left.saturating_sub(moved);
            if moved == 0 || left == 0 {
                // What TLS has here of the server, when the turn ends, is no news later.
                let is_unread = moved > 0
                    && !has_ended
                    && upstream.tunnel_socket().is_some_and(|own| own.has_input());
                let is_stuck = !self.stream.flush().unwrap_or(true);
                break Ok(Tunnel {
                    client: Side {
                        is_open: !self.is_gone,
                        held: Held::new(
                            self.input.len() >= 1 << 16,
                            !self.input.is_empty() || !is_flushed,
                        ),
                    },
                    server: Side {
                        is_open: !has_ended,
                        held: Held::new(!upstream.input.is_empty(), is_stuck || is_unread),
                    },
                });
            }
        };
        // What is left behind an end gets this time once.
        let is_over = self.is_gone || upstream.has_ended;
        if self.stuck.is_none() || !was_over && (has_moved || is_over) {
            self.stuck = Some(Instant::now() + upstream.tunnel_time());
        }
        self.deadline = self.stuck.unwrap_or(self.deadline);
        let result = result.map(|tunnel| {
            let [client, server] = tunnel.interests();
            if let Some(socket) = upstream.tunnel_socket() {
                let _ = socket.watch(server);
            }
            (!tunnel.is_over()).then_some(client)
        });
        x.upstream = Some(upstream);
        result
    }
}

/// How much of a write was done, where none is no error.
pub fn done(result: io::Result<usize>) -> io::Result<usize> {
    match result {
        Err(error) if is_early(&error) => Ok(0),
        result => result,
    }
}
pub fn timed_out() -> String {
    let error = io::Error::from_raw_os_error(TIMED_OUT);
    format!("client timed out ({})", cause(&error))
}
/// What limit_rate says of an answer: the bytes for each second, and how many go out ahead.
fn pace(x: &mut Exchange) -> Option<(u64, u64)> {
    let (settings, own) = (x.settings(), x.rate);
    let mut size = |value: &crate::value::Value| {
        let word = x.expand(value);
        units::size(&word).unwrap_or_else(|| {
            let text = format!("invalid size \"{}\"", shown(&word));
            x.log(Level::Error, &(text + " while sending response to client"));
            0
        })
    };
    let rate = match own {
        Some(rate) => rate,
        None => size(&settings.limit_rate),
    };
    (rate != 0).then(|| (rate, size(&settings.limit_rate_after)))
}
pub fn is_early(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
    )
}
/// Whether the system, or the kind of file, has no sendfile(2).
pub fn is_missing(error: &io::Error) -> bool {
    use io::ErrorKind::{InvalidInput, Unsupported};
    matches!(error.kind(), InvalidInput | Unsupported)
}
/// How much of an answer may go out now, or how long nothing may.
pub fn allowance(rate: u64, after: u64, sent: u64, since: Duration) -> Result<usize, Duration> {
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
pub fn write_logs(x: &mut Exchange) {
    x.is_over = true;
    x.end_upstream();
    x.let_go();
    let settings = x.settings();
    for log in settings.access_log.iter() {
        if let Some(only) = &log.only {
            if !is_wanted(&x.expand(only)) {
                continue;
            }
        }
        let line = x.log_line(&log.format);
        match &log.file {
            LogTarget::File(file) => x.config.logs.append(&x.clock, *file, None, &line),
            LogTarget::Named(value) => {
                let path = x.expand(value);
                let leads_out = x.leads_out(&path, value, b"");
                let root = x.look_at_root();
                let write = || {
                    if leads_out {
                        return Err(io::ErrorKind::InvalidFilename.into());
                    }
                    match &settings.open_log_file_cache {
                        Some(cache) => cache.append(&path, &line, x.config.logs.turn.get()),
                        None => io::Write::write_all(&mut crate::log::open(&path)?, &line),
                    }
                };
                // Whoever puts the root of a request into the path gets no log for a site that
                // is not there.
                if !leads_out {
                    if let Err((root, error)) = root {
                        let text = format!("testing \"{}\" existence", shown(&root));
                        let text =
                            format!("{text} failed ({}) while logging request", cause(&error));
                        x.log(Level::Error, &text);
                        continue;
                    }
                }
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
    if let Some(logs) = &x.config.main.error_log {
        x.config.logs.say(&x.clock, logs);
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
