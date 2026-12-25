//! A channel (RFC 4254): bytes in both directions to a program on the server, with
//! a window in each that says how many may be on their way.
use super::{
    transport::Transport,
    wire::{Fields, Put},
    Error, Result,
};
use std::io::{Read, Write};

pub(crate) const GLOBAL: u8 = 80;
pub(crate) const GLOBAL_NO: u8 = 82;
pub(crate) const OPEN: u8 = 90;
pub(crate) const OPENED: u8 = 91;
pub(crate) const OPEN_NO: u8 = 92;
pub(crate) const WINDOW: u8 = 93;
pub(crate) const DATA: u8 = 94;
pub(crate) const MORE_DATA: u8 = 95;
pub(crate) const EOF: u8 = 96;
pub(crate) const CLOSE: u8 = 97;
pub(crate) const ASK: u8 = 98;
pub(crate) const YES: u8 = 99;
pub(crate) const NO: u8 = 100;

/// What the other side can send before this one has read any of it, and what one
/// message can have.
const ROOM: u32 = 8 << 20;
const PIECE: u32 = 128 << 10;
/// What is kept of the messages of a program about errors.
const SAID: usize = 4096;

/// A user who is logged in, with one channel at a time.
pub struct Session<S> {
    pub(crate) line: Transport<S>,
    /// The number of the channel on this side, and on the other one.
    own: u32,
    peer: u32,
    /// How much can go out now, and in one message.
    window: u64,
    most: usize,
    /// How much can come in before the other side needs to hear more.
    credit: u32,
    /// What came in, and how much of it is read.
    input: Vec<u8>,
    from: usize,
    /// Whether the other side sends no more, and whether the channel is over.
    ended: bool,
    closed: bool,
    /// Whether this side said so.
    left: bool,
    /// The answer to a request.
    answer: Option<bool>,
    /// What the program said about errors, and how it ended.
    said: Vec<u8>,
    status: Option<u32>,
}

impl<S: Read + Write> Session<S> {
    pub(crate) fn new(line: Transport<S>) -> Self {
        Self {
            line,
            own: 0,
            peer: 0,
            window: 0,
            most: 0,
            credit: 0,
            input: Vec::new(),
            from: 0,
            ended: false,
            closed: true,
            left: true,
            answer: None,
            said: Vec::new(),
            status: None,
        }
    }
    /// The stream below.
    pub fn stream(&self) -> &S {
        &self.line.stream
    }
    /// The name that the server gave itself.
    pub fn server(&self) -> &[u8] {
        self.line.peer()
    }
    /// Start the part of the server with this name (section 6.5).
    pub fn subsystem(&mut self, name: &str) -> Result<()> {
        self.start("subsystem", name.as_bytes())
    }
    /// Start a program, whose command line goes to a shell.
    pub fn exec(&mut self, command: &[u8]) -> Result<()> {
        self.start("exec", command)
    }
    fn reset(&mut self) {
        self.own += 1;
        self.credit = ROOM;
        self.input.clear();
        self.said.clear();
        (self.from, self.status) = (0, None);
        (self.ended, self.closed, self.left) = (false, false, false);
    }
    /// The other side opened a channel with this number, window, and size of a
    /// message. The result is the number and the window of this side.
    #[cfg(any(test, feature = "fixture"))]
    pub(crate) fn opened(&mut self, peer: u32, window: u32, most: u32) -> [u32; 3] {
        self.reset();
        (self.peer, self.window) = (peer, window.into());
        self.most = most.min(PIECE) as usize;
        [self.own, ROOM, PIECE]
    }
    /// Send the status of a program that is over, and end the channel.
    #[cfg(any(test, feature = "fixture"))]
    pub(crate) fn over(&mut self, status: u32) -> Result<()> {
        if self.closed {
            return Ok(());
        }
        let mut message = vec![ASK];
        message.number(self.peer);
        message.string(b"exit-status");
        message.push(0);
        message.number(status);
        self.line.send(&message)?;
        self.finish()?;
        self.close()?;
        self.flush()
    }
    fn start(&mut self, how: &str, what: &[u8]) -> Result<()> {
        self.close()?;
        self.reset();
        let mut message = vec![OPEN];
        message.string(b"session");
        for number in [self.own, ROOM, PIECE] {
            message.number(number);
        }
        self.line.send(&message)?;
        self.answer = None;
        if !self.answered()? {
            (self.closed, self.left) = (true, true);
            return Err(Error::Refused("a channel"));
        }
        let mut message = vec![ASK];
        message.number(self.peer);
        message.string(how.as_bytes());
        message.push(1);
        message.string(what);
        self.line.send(&message)?;
        self.answer = None;
        if !self.answered()? {
            return Err(Error::Refused("to start what this needs"));
        }
        Ok(())
    }
    fn answered(&mut self) -> Result<bool> {
        loop {
            if let Some(answer) = self.answer.take() {
                return Ok(answer);
            }
            if self.closed {
                return Ok(false);
            }
            self.heed()?;
        }
    }
    /// Take the next message.
    fn heed(&mut self) -> Result<()> {
        let message = self.line.recv()?;
        let mut fields = Fields(&message[1..]);
        match message[0] {
            GLOBAL => {
                fields.string()?;
                if fields.flag()? {
                    self.line.send(&[GLOBAL_NO])?;
                }
                return Ok(());
            }
            OPEN => {
                // Nothing here is for the server to open.
                fields.string()?;
                let mut reply = vec![OPEN_NO];
                reply.number(fields.number()?);
                // SSH_OPEN_ADMINISTRATIVELY_PROHIBITED
                reply.number(1);
                reply.string(b"");
                reply.string(b"");
                return self.line.send(&reply);
            }
            OPENED..=NO => {}
            _ => return self.line.unknown(),
        }
        // What is left is about a channel, and may be about one that is over.
        if fields.number()? != self.own || self.closed {
            return Ok(());
        }
        match message[0] {
            OPENED => {
                self.peer = fields.number()?;
                self.window = fields.number()?.into();
                // The size of a message counts what is ahead of the bytes.
                self.most = (fields.number()? as usize).min(PIECE as usize);
                if self.most == 0 {
                    return Err(Error::Wrong("a channel that takes nothing"));
                }
                self.answer = Some(true);
            }
            YES => self.answer = Some(true),
            OPEN_NO | NO => self.answer = Some(false),
            WINDOW => {
                // Section 5.2 has a bound for it.
                let more = u64::from(fields.number()?);
                self.window = (self.window + more).min(u32::MAX.into());
            }
            DATA | MORE_DATA => {
                let kept = message[0] == DATA;
                if !kept {
                    fields.number()?;
                }
                let bytes = fields.string()?;
                let left = self.credit.checked_sub(bytes.len() as u32);
                self.credit = left.ok_or(Error::Wrong("more than its window has room for"))?;
                if kept {
                    if self.from == self.input.len() {
                        self.input.clear();
                        self.from = 0;
                    }
                    self.input.extend(bytes);
                } else {
                    let room = SAID.saturating_sub(self.said.len());
                    self.said.extend(&bytes[..room.min(bytes.len())]);
                }
                self.credit()?;
            }
            EOF => self.ended = true,
            CLOSE => {
                (self.ended, self.closed) = (true, true);
                self.leave()?;
            }
            ASK => {
                let name = fields.string()?;
                let reply = fields.flag()?;
                if name == b"exit-status" {
                    self.status = Some(fields.number()?);
                }
                if reply {
                    let mut message = vec![NO];
                    message.number(self.peer);
                    self.line.send(&message)?;
                }
            }
            _ => return self.line.unknown(),
        }
        Ok(())
    }
    /// Let more come in, once half of the window is used and what came is read.
    fn credit(&mut self) -> Result<()> {
        let waits = (self.input.len() - self.from) as u32;
        let free = ROOM.saturating_sub(waits).saturating_sub(self.credit);
        if free >= ROOM / 2 && !self.closed {
            let mut message = vec![WINDOW];
            message.number(self.peer);
            message.number(free);
            self.line.send(&message)?;
            self.credit += free;
        }
        Ok(())
    }
    /// What came in and is not read, after at least `least` bytes of it are there. It
    /// has fewer only at the end.
    pub(crate) fn wait(&mut self, least: usize) -> Result<&[u8]> {
        while self.input.len() - self.from < least && !self.ended {
            self.heed()?;
        }
        Ok(&self.input[self.from..])
    }
    /// So many bytes are read.
    pub(crate) fn done(&mut self, size: usize) -> Result<()> {
        self.from += size;
        if self.from == self.input.len() {
            self.input.clear();
            self.from = 0;
        } else if self.from > 1 << 20 && self.from > self.input.len() / 2 {
            self.input.drain(..self.from);
            self.from = 0;
        }
        self.credit()
    }
    /// Send bytes, or keep them for `flush` or for the next wait.
    pub(crate) fn write(&mut self, mut bytes: &[u8]) -> Result<()> {
        while !bytes.is_empty() {
            if self.closed {
                return Err(Error::Cut);
            }
            let size = self.most.min(bytes.len());
            let size = size.min(usize::try_from(self.window).unwrap_or(usize::MAX));
            if size == 0 {
                self.heed()?;
                continue;
            }
            let (now, later) = bytes.split_at(size);
            let mut message = Vec::with_capacity(size + 9);
            message.push(DATA);
            message.number(self.peer);
            message.string(now);
            self.line.send(&message)?;
            self.window -= size as u64;
            bytes = later;
        }
        Ok(())
    }
    pub(crate) fn flush(&mut self) -> Result<()> {
        self.line.flush()
    }
    /// Say that nothing more comes from here.
    pub(crate) fn finish(&mut self) -> Result<()> {
        let mut message = vec![EOF];
        message.number(self.peer);
        self.line.send(&message)
    }
    fn leave(&mut self) -> Result<()> {
        if !std::mem::replace(&mut self.left, true) {
            let mut message = vec![CLOSE];
            message.number(self.peer);
            self.line.send(&message)?;
        }
        Ok(())
    }
    /// End the channel, and leave out what still comes.
    pub(crate) fn close(&mut self) -> Result<()> {
        if self.closed {
            return Ok(());
        }
        self.leave()?;
        while !self.closed {
            self.done(self.input.len() - self.from)?;
            self.heed()?;
        }
        Ok(())
    }
    /// What the program said about errors.
    pub fn said(&self) -> &[u8] {
        &self.said
    }
    /// The status of the program, once the channel is over.
    pub fn status(&self) -> Option<u32> {
        self.status
    }
    /// Tell the server that the session is over (RFC 4253 section 11.1). What comes
    /// of it is of no interest.
    pub fn bye(&mut self) {
        let mut message = vec![super::transport::number::DISCONNECT];
        // SSH_DISCONNECT_BY_APPLICATION
        message.number(11);
        message.string(b"");
        message.string(b"");
        let _ = self.line.say(&message).and_then(|()| self.line.flush());
    }
}
