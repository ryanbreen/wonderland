//! The connection to a client, with or without TLS.
use crate::{listen::Stream, tls::Choice};
use bu_sys::events::Interest;
use bu_tls::server::{Agreed, Server, Site, Sites};
use std::{io, os::fd::BorrowedFd, rc::Rc};

pub struct Channel {
    stream: Stream,
    tls: Option<Box<Tls>>,
}
struct Tls {
    server: Server,
    /// How much of a record holds data.
    size: usize,
    /// How much of what goes out did.
    gone: usize,
    /// Whether the system has no room for the rest.
    is_stuck: bool,
    /// Whether anything came yet.
    has_begun: bool,
    /// Whether it ends in the middle of an answer, which the client has to see.
    is_broken: bool,
    /// Whether this side has said that nothing more comes.
    has_ended: bool,
}

/// How far the handshake is.
pub enum Greeting {
    Over,
    Wait(Interest),
    /// The client does not speak TLS. So many bytes came.
    Plain(usize),
    /// The client left.
    Gone,
    Broken(io::Error),
    Failed(&'static str),
}

/// How much goes into records at once.
const PART: usize = 1 << 16;
/// The largest buffer that stays while nothing goes out.
const IDLE: usize = 1 << 12;

/// A handshake that is over needs no site.
struct Nowhere;
impl Sites for Nowhere {
    fn site(&self, _: Option<&[u8]>) -> Option<Rc<Site>> {
        None
    }
}

impl Tls {
    /// Send what waits. False means that not all of it went.
    fn flush(&mut self, stream: &mut Stream) -> io::Result<bool> {
        while self.gone < self.server.out.len() {
            match stream.write(&self.server.out[self.gone..]) {
                Ok(count) => self.gone += count,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => (),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    self.is_stuck = true;
                    return Ok(false);
                }
                Err(error) => return Err(error),
            }
        }
        (self.gone, self.is_stuck) = (0, false);
        self.server.out.clear();
        Ok(true)
    }
}

impl Channel {
    /// A connection, whose client has to begin with a handshake if it is one with TLS.
    pub fn new(stream: Stream, has_tls: bool) -> Self {
        let tls = || {
            Box::new(Tls {
                server: Server::default(),
                size: 16384,
                gone: 0,
                is_stuck: false,
                has_begun: false,
                is_broken: false,
                has_ended: false,
            })
        };
        Self {
            stream,
            tls: has_tls.then(tls),
        }
    }
    /// Put so much of an answer into a record, once it is known which server the client wants.
    pub fn set_size(&mut self, size: usize) {
        if let Some(tls) = self.tls.as_mut().filter(|_| size > 0) {
            tls.size = size;
        }
    }
    pub fn fd(&self) -> BorrowedFd<'_> {
        self.stream.fd()
    }
    pub fn is_net(&self) -> bool {
        matches!(self.stream, Stream::Net(_))
    }
    pub fn has_tls(&self) -> bool {
        self.tls.is_some()
    }
    pub fn agreed(&self) -> Option<&Agreed> {
        self.tls.as_ref().map(|tls| &tls.server.agreed)
    }

    /// Go on with the handshake.
    pub fn greet(&mut self, is_readable: bool, room: &mut [u8], choice: &Choice<'_>) -> Greeting {
        let Some(tls) = &mut self.tls else {
            return Greeting::Over;
        };
        if is_readable {
            let half = room.len() / 2;
            let count = match self.stream.read(&mut room[..half]) {
                Ok(0) => return Greeting::Gone,
                Ok(count) => count,
                Err(error) if crate::conn::is_early(&error) => 0,
                Err(error) => return Greeting::Broken(error),
            };
            // A record of a handshake begins with 22, and the oldest form with a set bit.
            if count > 0 && !tls.has_begun && room[0] != 22 && room[0] < 128 {
                self.tls = None;
                return Greeting::Plain(count);
            }
            tls.has_begun |= count > 0;
            if let Err(failure) = tls.server.take(&room[..count], choice) {
                let _ = tls.flush(&mut self.stream);
                return Greeting::Failed(failure.1);
            }
        }
        // What goes out along with an answer saves a packet.
        if tls.server.is_open() && !tls.server.plain.is_empty() {
            return Greeting::Over;
        }
        match tls.flush(&mut self.stream) {
            Err(error) => Greeting::Broken(error),
            Ok(false) => Greeting::Wait(Interest::Write),
            Ok(true) if tls.server.is_open() => Greeting::Over,
            Ok(true) if tls.server.is_over() => Greeting::Gone,
            Ok(true) => Greeting::Wait(Interest::Read),
        }
    }

    /// Whether the client said that nothing more comes, and all before that was taken. The
    /// system does not tell of it again.
    pub fn is_over(&self) -> bool {
        let tls = self.tls.as_ref().filter(|tls| !tls.has_ended);
        tls.is_some_and(|tls| tls.server.is_over() && tls.server.plain.is_empty())
    }
    /// Take what the client sent. All that is here fits into the room, so that nothing waits
    /// which the system no longer tells of. Behind the end of this side it is of no use, and
    /// stays as it came.
    pub fn read(&mut self, room: &mut [u8]) -> io::Result<usize> {
        let Some(tls) = self.tls.as_mut().filter(|tls| !tls.has_ended) else {
            return self.stream.read(room);
        };
        let server = &mut tls.server;
        if server.plain.is_empty() && !server.is_over() {
            let half = room.len() / 2;
            let count = self.stream.read(&mut room[..half])?;
            if count == 0 {
                return Ok(0);
            }
            let result = server.take(&room[..count], &Nowhere);
            if !server.out.is_empty() {
                let _ = tls.flush(&mut self.stream);
            }
            result.map_err(|failure| io::Error::other(failure.1))?;
            if tls.server.plain.is_empty() && !tls.server.is_over() {
                return Err(io::ErrorKind::WouldBlock.into());
            }
        }
        let plain = &mut tls.server.plain;
        let size = plain.len().min(room.len());
        room[..size].copy_from_slice(&plain[..size]);
        plain.drain(..size);
        plain.shrink_to(IDLE);
        Ok(size)
    }
    /// Send data. Less than all of it counts only where there is no more room.
    pub fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let Some(tls) = &mut self.tls else {
            return self.stream.write(bytes);
        };
        if tls.is_stuck && !tls.flush(&mut self.stream)? {
            return Err(io::ErrorKind::WouldBlock.into());
        }
        let mut count = 0;
        for part in bytes.chunks(PART) {
            tls.server.send(part, tls.size)?;
            count += part.len();
            if !tls.flush(&mut self.stream)? {
                break;
            }
        }
        Ok(count)
    }
    /// Whether a part of what was written waits here.
    pub fn is_stuck(&self) -> bool {
        self.tls.as_ref().is_some_and(|tls| tls.is_stuck)
    }
    /// Whether nothing waits to go out any more.
    pub fn flush(&mut self) -> io::Result<bool> {
        match &mut self.tls {
            Some(tls) => tls.flush(&mut self.stream),
            None => Ok(true),
        }
    }
    /// Give up what only an answer needs.
    pub fn rest(&mut self) {
        if let Some(tls) = &mut self.tls {
            tls.server.out.shrink_to(IDLE);
        }
    }
    /// Say that nothing more comes, while the client may still send.
    pub fn end(&mut self) {
        self.close();
        if let Some(tls) = &mut self.tls {
            tls.has_ended = true;
        }
        self.stream.end();
    }
    /// Let the client see that the answer is not all of it.
    pub fn break_off(&mut self) {
        if let Some(tls) = &mut self.tls {
            tls.is_broken = true;
        }
    }
    fn close(&mut self) {
        if let Some(tls) = self.tls.as_mut().filter(|tls| !tls.is_broken) {
            // Behind a part of a record it would only be another part.
            if tls.flush(&mut self.stream).is_ok_and(|is_all| is_all) {
                tls.server.close();
                let _ = tls.flush(&mut self.stream);
            }
        }
    }
}
impl Drop for Channel {
    fn drop(&mut self) {
        self.close();
    }
}
