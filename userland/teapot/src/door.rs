//! What a worker has for each client, whatever that speaks, and how the clients of a stream block
//! and of a mail block come in.
use crate::{
    callers::{admit, Refusal},
    channel::{Channel, Greeting},
    conf::*,
    conn::{is_early, timed_out, Shared},
    log::{cause, Clock},
    proxied::{self, Start},
    quic::Line,
    serve::Link,
    tally::Doing,
    tls::Choice,
};
use bu_sys::{
    events::Interest,
    socket::{self, Setting},
};
use std::{rc::Rc, time::Instant};

/// A client of a worker. Where a method gives what to wait for, nothing means that the connection
/// is over.
pub trait Client {
    fn stream(&mut self) -> &mut Channel;
    fn link(&self) -> &Link;
    /// The line of a connection over QUIC.
    fn line(&mut self) -> Option<&mut Line> {
        None
    }
    fn doing(&self) -> Doing;
    /// Whether it had requests, and waits for another.
    fn is_kept(&self) -> bool {
        false
    }
    /// End behind the requests that are here. True means that there are none.
    fn leave(&mut self) -> bool {
        false
    }
    /// Whether nothing more comes from the client, and its request goes on without it.
    fn is_gone(&self) -> bool {
        false
    }
    /// When something has to have happened.
    fn deadline(&self) -> Instant;
    /// Do what comes ahead of the first word of the client.
    fn begin(&mut self, _: &mut Shared) -> Option<Interest> {
        Some(Interest::Read)
    }
    fn go(&mut self, is_readable: bool, shared: &mut Shared) -> Option<Interest>;
    /// There is news of the server that has a request of this client.
    fn hear_upstream(&mut self, shared: &mut Shared) -> Option<Interest> {
        self.go(false, shared)
    }
    /// Nothing happened in time.
    fn expire(&mut self, shared: &mut Shared) -> Option<Interest>;
    /// End what it does now, and write its logs.
    fn close_exchange(&mut self);
    /// Take a datagram. False means that it is for a session of its own.
    fn receive(&mut self, _: &[u8]) -> bool {
        false
    }
    /// The number of the listener that has this client from now on, once this one is done.
    fn heir(&self) -> Option<usize> {
        None
    }
    /// What that one gets of it.
    fn into_door(self: Box<Self>) -> Option<Door> {
        None
    }
}

/// A client on its way in.
pub struct Door {
    pub stream: Channel,
    pub link: Rc<Link>,
    pub config: Rc<Config>,
    /// The listener and its site.
    pub place: (usize, usize),
    /// What came and has no reader yet.
    pub input: Vec<u8>,
}
/// Why a client does not come in, and the code for its log.
pub struct Closed {
    pub status: u16,
    pub level: Level,
    /// Nothing means that nobody hears of it.
    pub text: String,
}
impl Closed {
    fn new(status: u16, level: Level, text: impl Into<String>) -> Self {
        Self {
            status,
            level,
            text: text.into(),
        }
    }
}

const READS_ORIGIN: &str = " while reading PROXY protocol";
pub const GREETS: &str = " while SSL handshaking";

impl Door {
    pub fn site(&self) -> &crate::listen::Site {
        &self.config.listeners[self.place.0].sites[self.place.1]
    }
    /// Send small parts at once.
    pub fn hurry(&self) {
        if self.stream.is_net() {
            let _ = socket::set(self.stream.fd(), Setting::NoDelay, 1);
        }
    }
    /// Read whose connection it is. False means that not all of that is here.
    pub fn read_origin(&mut self, shared: &mut Shared) -> Result<bool, Closed> {
        let fail = |text: &str| {
            let text = text.to_owned() + READS_ORIGIN;
            Err(Closed::new(400, Level::Error, text))
        };
        let more = self.stream.read_ahead(&mut shared.room);
        let more = match more {
            // Another listener can have passed on some of it.
            Err(error) if is_early(&error) && !self.input.is_empty() => Ok(None),
            more => more.map(Some),
        };
        match more {
            Ok(count) => {
                self.input.extend(&shared.room[..count.unwrap_or(0)]);
                match proxied::read(&self.input) {
                    Start::Part if count == Some(0) => {
                        let part = String::from_utf8_lossy(&self.input);
                        fail(&format!("broken header: \"{part}\""))
                    }
                    Start::Part => Ok(false),
                    Start::Whole(size, origin) => {
                        self.input.drain(..size);
                        if let Some(origin) = origin {
                            let _ = self.link.origin.set(Box::new(origin));
                        }
                        Ok(true)
                    }
                    Start::Broken(text) => fail(&text),
                }
            }
            Err(error) if is_early(&error) => Ok(false),
            Err(error) => fail(&format!("recv() failed ({})", cause(&error))),
        }
    }
    pub fn late_origin() -> Closed {
        Closed::new(200, Level::Info, timed_out() + READS_ORIGIN)
    }
    /// Go on with the handshake. The answer is what to wait for, or the server that the client
    /// asked for once it is over.
    pub fn greet(
        &mut self,
        is_readable: bool,
        shared: &mut Shared,
    ) -> Result<Result<usize, Interest>, Closed> {
        let choice = Choice {
            site: &self.config.listeners[self.place.0].sites[self.place.1],
            config: &self.config,
            clock: &shared.clock,
            link: &self.link,
        };
        // What came along with the end of the header of the PROXY protocol.
        if !self.input.is_empty() {
            self.stream.put_back(&mut self.input);
        }
        let fail = |text: String| Err(Closed::new(500, Level::Info, text + GREETS));
        let greeting = self.stream.greet(is_readable, &mut shared.room, &choice);
        match greeting {
            Greeting::Wait(interest) => Ok(Err(interest)),
            Greeting::Over => {
                let mut server = choice.site.default_server();
                if let Some(agreed) = self.stream.agreed().cloned() {
                    server = choice.server(agreed.name.as_deref());
                    let _ = self.link.agreed.set(agreed);
                }
                Ok(Ok(server))
            }
            Greeting::Plain(_) => fail("client sent no TLS".into()),
            Greeting::Gone => fail("peer closed connection in SSL handshake".into()),
            Greeting::Broken(error) => {
                fail(format!("SSL_do_handshake() failed ({})", cause(&error)))
            }
            Greeting::Failed(why) => fail(format!("SSL_do_handshake() failed (SSL: {why})")),
        }
    }
    /// Whether a server lets the client in with the certificate that it showed or not, as far as
    /// there was a handshake. A client that comes by `pass` showed it to another listener, or none.
    pub fn admit(&self, server: usize, clock: &Rc<Clock>) -> Result<(), Refusal> {
        let choice = Choice {
            site: self.site(),
            config: &self.config,
            clock,
            link: &self.link,
        };
        let passed = self.link.elsewhere.as_ref();
        let passed = passed.map(|agreed| choice.take_over(server, agreed));
        let passed = passed
            .transpose()
            .map_err(|text| Refusal(400, text.into()))?;
        if let Some(agreed) = &passed {
            // What the default server makes of it is what the variables have.
            let _ = self.link.agreed.set(agreed.clone());
        }
        let demand = self.config.settings(server).ssl_verify_client;
        let agreed = passed.as_ref().or(self.link.agreed.get());
        agreed.map_or(Ok(()), |agreed| admit(agreed, demand, None))
    }
}
