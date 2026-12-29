//! A client as the server hears it and speaks to it.
use crate::wire::{self, Fields, Frames, Kind};
use bu_sys::events::{Interest, Poller};
use std::{
    io::{self, Write},
    os::{fd::AsFd, unix::net::UnixStream},
};

/// The server goes on until so many bytes were not shown, and the client reports no less. So the echo of a key needs no
/// report.
pub const AHEAD: usize = 1024;

pub struct Peer {
    pub stream: UnixStream,
    pub frames: Frames,
    /// What waits for the client to read it.
    waiting: Vec<u8>,
    writes: bool,
    /// So many bytes went to its terminal that it has not shown yet.
    unshown: usize,
    pub written: u64,
}

impl Peer {
    pub fn new(stream: UnixStream) -> Self { Self { stream, frames: Frames::default(), waiting: Vec::new(), writes: false, unshown: 0, written: 0 } }

    /// How many bytes wait for it.
    pub fn waiting(&self) -> usize { self.waiting.len() }

    pub fn send(&mut self, kind: Kind, body: &[u8]) {
        self.waiting.extend_from_slice(&wire::frame(kind, body));
        if kind == Kind::Output {
            self.unshown += body.len();
            self.written += body.len() as u64;
        }
    }

    /// Text for its standard output.
    pub fn print(&mut self, text: &[u8]) {
        for part in text.chunks(1 << 20) { self.send(Kind::Print, part); }
    }

    /// Say that it is to end, with a status and a last message.
    pub fn exit(&mut self, status: u32, message: &[u8]) {
        let mut body = Fields::default();
        body.number(status);
        body.put(message);
        self.send(Kind::Exit, &body.0);
    }

    /// Whether its terminal has shown nearly all that it got.
    pub fn keeps_up(&self) -> bool { self.unshown < AHEAD }

    /// Its terminal has shown so many bytes more.
    pub fn shown(&mut self, body: &[u8]) {
        let count = <[u8; 4]>::try_from(body).map_or(0, u32::from_le_bytes) as usize;
        self.unshown = self.unshown.saturating_sub(count);
    }

    /// Give it what it can take now.
    pub fn flush(&mut self) -> io::Result<()> {
        while !self.waiting.is_empty() {
            match (&self.stream).write(&self.waiting) {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(count) => { self.waiting.drain(..count); }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    /// Whether it waits for more or less than before.
    pub fn watch(&mut self, poller: &mut Poller, token: u64) {
        let writes = !self.waiting.is_empty();
        if writes != self.writes {
            self.writes = writes;
            let _ = poller.change(self.stream.as_fd(), token, if writes { Interest::Both } else { Interest::Read });
        }
    }
}
