//! The messages above the transport, which come and go without waiting once a user is logged in,
//! at either end of a connection.
use super::{
    login::Bond,
    transport::{
        number::{PING, UNIMPLEMENTED},
        Transport,
    },
    wire::Put,
    Error, Result,
};
use std::io::{self, Read, Write};

/// The numbers of the messages above the transport.
pub mod number {
    pub use crate::{
        channel::{
            ASK, CLOSE, DATA, EOF, GLOBAL, GLOBAL_NO, GLOBAL_YES, MORE_DATA, NO, OPEN, OPENED,
            OPEN_NO, WINDOW, YES,
        },
        transport::number::{DISCONNECT, SERVICE_ACCEPT, SERVICE_REQUEST},
    };
}

/// A connection that can also be read and written without waiting. `Read` and `Write` wait.
pub trait Stream: Read + Write {
    /// These two fail with `WouldBlock` where the others wait.
    fn read_now(&mut self, bytes: &mut [u8]) -> io::Result<usize>;
    fn write_now(&mut self, bytes: &[u8]) -> io::Result<usize>;
    /// Write what the stream has taken and still keeps, if it does that: one that puts bytes into
    /// records of its own cannot take a part of a record back. `WouldBlock` says that some is left.
    fn rest_now(&mut self) -> io::Result<()> {
        Ok(())
    }
    /// Wait until some of what is left can go out, or there is something to read.
    fn either(&mut self) -> io::Result<()>;
}

/// A connection with the other side.
pub struct Link<S>(pub(crate) Transport<S>);
impl<S: Stream> Link<S> {
    pub fn stream(&self) -> &S {
        &self.0.stream
    }
    /// The key that the server showed, or a certificate for it.
    pub fn host(&self) -> &[u8] {
        &self.0.host
    }
    /// What tells an agent that this connection leads to the server.
    pub fn bond(&self) -> Bond {
        Bond::of(&self.0)
    }
    /// The hash that names this session, which a login signs.
    pub fn session(&self) -> &[u8] {
        &self.0.session
    }

    /// Wait for the next message, after what is to go out is out.
    pub fn recv(&mut self) -> Result<Vec<u8>> {
        self.0.recv()
    }
    /// Read once what there is. The answer is whether there was something.
    pub fn fill(&mut self) -> Result<bool> {
        self.0.glance()
    }
    /// The next message of those that have come. Only an exchange of keys waits.
    pub fn come(&mut self) -> Result<Option<Vec<u8>>> {
        self.0.come()
    }
    /// Take back a message that is done, for the memory of the next one.
    pub fn done(&mut self, message: Vec<u8>) {
        self.0.spare = message;
    }
    /// Put a message behind those that are to go out.
    pub fn say(&mut self, message: &[u8]) -> Result<()> {
        self.0.say(message)
    }
    /// Send a message that looks like one with a key that was typed, if the other side knows such a
    /// message. Its answer looks like one with the letter that comes back.
    pub fn ping(&mut self) -> Result<bool> {
        // As long as the one byte of a key in a message with the number of its channel.
        let message = [&[PING, 0, 0, 0, 5], &b"PING!"[..]].concat();
        if self.0.pings {
            self.0.say(&message)?;
        }
        Ok(self.0.pings)
    }
    /// Tell the client that its last message means nothing here.
    pub fn unknown(&mut self) -> Result<()> {
        let mut message = vec![UNIMPLEMENTED];
        message.number(self.0.last());
        self.0.say(&message)
    }
    /// The bytes that are to go out.
    pub fn waiting(&self) -> usize {
        self.0.out.len() - self.0.gone
    }
    /// Write as much of them as the connection takes now.
    pub fn push(&mut self) -> Result<()> {
        while self.waiting() > 0 {
            match self.0.stream.write_now(&self.0.out[self.0.gone..]) {
                Ok(0) => return Err(Error::Cut),
                Ok(n) => self.0.gone += n,
                Err(e) if later(&e) => break,
                Err(e) => return Err(e.into()),
            }
        }
        // What is out makes room when that is not much work.
        if self.0.gone >= self.waiting() {
            self.0.out.drain(..self.0.gone);
            self.0.gone = 0;
        }
        Ok(())
    }
    /// Write all of them.
    pub fn flush(&mut self) -> Result<()> {
        self.0.flush()
    }
    /// New keys are due after so many bytes.
    pub fn limit(&mut self, bytes: u64) {
        self.0.offer.limit = bytes;
    }
    /// Whether new keys are due.
    pub fn due(&self) -> bool {
        self.0.due()
    }
    /// Agree on new keys now.
    pub fn renew(&mut self) -> Result<()> {
        self.0.exchange(None)
    }
}
pub(crate) fn later(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
    )
}
