//! A connection together with its socket, its clock, and its handshake.
use crate::Connection;
use bu_tls::quic::{code, Event, Side};
use std::io;
use std::time::{Duration, Instant};

/// What carries the datagrams.
pub trait Wire {
    /// Send a datagram. One that the network refuses for now can get lost, as
    /// any can.
    fn send(&mut self, datagram: &[u8]) -> io::Result<()>;
    /// Wait this long for a datagram, and return its size.
    fn receive(&mut self, buffer: &mut [u8], wait: Duration) -> io::Result<Option<usize>>;
}

pub struct Endpoint<W, S> {
    pub wire: W,
    pub tls: S,
    pub connection: Connection,
    input: Vec<u8>,
    output: Vec<u8>,
    /// The last call of `pump` did not come to an end.
    busy: bool,
}
impl<W: Wire, S: Side> Endpoint<W, S> {
    /// Begin with what the handshake wants first.
    pub fn new(wire: W, tls: S, connection: Connection, events: Vec<Event>) -> Self {
        let mut new = Self {
            wire,
            tls,
            connection,
            // The largest datagram there is.
            input: vec![0; 65535],
            output: Vec::new(),
            busy: false,
        };
        let now = Instant::now();
        for event in events {
            new.connection.apply(now, event);
        }
        new
    }
    /// Go on until the handshake is complete.
    pub fn meet(&mut self) -> io::Result<()> {
        // The wire knows how long to wait.
        const LONG: Duration = Duration::from_secs(3600);
        while !self.connection.complete() {
            self.pump(LONG)?;
        }
        Ok(())
    }
    /// Go on with another wire and another handler of handshake messages.
    pub fn with<V: Wire, T: Side>(
        self,
        wire: impl FnOnce(W) -> V,
        tls: impl FnOnce(S) -> T,
    ) -> Endpoint<V, T> {
        Endpoint {
            wire: wire(self.wire),
            tls: tls(self.tls),
            connection: self.connection,
            input: self.input,
            output: self.output,
            busy: self.busy,
        }
    }
    /// Take a datagram that someone else received.
    pub fn take(&mut self, datagram: &mut [u8]) -> io::Result<()> {
        self.connection.receive(Instant::now(), datagram);
        self.shake()
    }
    /// Send what is due, wait up to this long for an answer, and take what
    /// arrived. After an error, the streams can have more to read, as the other
    /// side can end the connection right after its last word.
    pub fn pump(&mut self, wait: Duration) -> io::Result<()> {
        // More datagrams than this in one go let the others wait too long.
        const ONCE: usize = 64;
        let now = Instant::now();
        if now >= self.connection.idle() {
            // This side was away for so long. What waits here shows that the
            // other one was not.
            self.gather(Duration::ZERO, ONCE)?;
        }
        self.busy = false;
        self.connection.tick(now);
        let sent = self.flush(now, ONCE);
        self.check()?;
        let wake = self.connection.wake();
        let rest = wake.map_or(wait, |time| time.saturating_duration_since(now));
        let wait = match sent {
            Ok(false) => rest.min(wait),
            _ => Duration::ZERO,
        };
        let more = self.gather(wait, ONCE)?;
        self.check()?;
        // The other side may be gone, but not before what it sent.
        sent?;
        self.busy = self.flush(Instant::now(), ONCE)? || more;
        self.check()
    }
    /// Send what is due, without a look at what arrived.
    pub fn push(&mut self) -> io::Result<()> {
        const ONCE: usize = 64;
        self.busy |= self.flush(Instant::now(), ONCE)?;
        self.check()
    }
    /// Whether `pump` has more to do at once.
    pub fn busy(&self) -> bool {
        self.busy
    }
    /// Take up to `count` datagrams, waiting for up to this long for the first.
    /// The result tells whether there may be more.
    fn gather(&mut self, mut wait: Duration, count: usize) -> io::Result<bool> {
        for _ in 0..count {
            let Some(count) = self.wire.receive(&mut self.input, wait)? else {
                return Ok(false);
            };
            wait = Duration::ZERO;
            self.connection
                .receive(Instant::now(), &mut self.input[..count]);
            self.shake()?;
        }
        Ok(true)
    }
    /// Send up to `count` datagrams, and return whether there may be more.
    fn flush(&mut self, now: Instant, count: usize) -> io::Result<bool> {
        for _ in 0..count {
            if !self.connection.send(now, &mut self.output) {
                return Ok(false);
            }
            self.wire.send(&self.output)?;
        }
        Ok(true)
    }
    /// Pass the messages of the handshake on, both ways.
    fn shake(&mut self) -> io::Result<()> {
        while let Some((level, data)) = self.connection.crypto() {
            match self.tls.read(level, &data) {
                Ok(events) => {
                    let now = Instant::now();
                    for event in events {
                        self.connection.apply(now, event);
                    }
                }
                Err(error) => {
                    self.connection.refuse(code(&error));
                    self.flush(Instant::now(), 1)?;
                    return Err(error);
                }
            }
        }
        Ok(())
    }
    fn check(&self) -> io::Result<()> {
        self.connection
            .fault()
            .map_or(Ok(()), |fault| Err(fault.into()))
    }
    /// End the connection, and tell the other side.
    pub fn close(&mut self, code: u64, application: bool) {
        self.connection.close(code, application);
        // Nothing depends on whether this arrives.
        _ = self.flush(Instant::now(), 1);
    }
}
