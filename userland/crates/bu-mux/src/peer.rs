//! A client as the server hears it and speaks to it.
use crate::wire::{self, Fields, Frames, Kind};
use bu_sys::events::{Interest, Poller};
use std::{
    collections::VecDeque,
    io::{self, Write},
    os::{fd::AsFd, unix::net::UnixStream},
};

/// The server goes on until so many bytes were not shown, and the client reports no less. So the echo of a key needs no
/// report.
pub const AHEAD: usize = 1024;

/// With so much waiting for it, a client gets nothing more that can be left out.
const MOST: usize = 1 << 24;

pub struct Peer {
    pub stream: UnixStream,
    pub frames: Frames,
    /// What waits for the client to read it.
    waiting: VecDeque<u8>,
    writes: bool,
    /// So many bytes went to its terminal that it has not shown yet.
    unshown: usize,
    pub written: u64,
    /// Something was left out that its terminal should have got.
    missed: bool,
}

impl Peer {
    pub fn new(stream: UnixStream) -> Self { Self { stream, frames: Frames::default(), waiting: VecDeque::new(), writes: false, unshown: 0, written: 0, missed: false } }

    /// How many bytes wait for it.
    pub fn waiting(&self) -> usize { self.waiting.len() }

    pub fn send(&mut self, kind: Kind, body: &[u8]) {
        self.waiting.extend(wire::frame(kind, body));
        if kind == Kind::Output {
            self.unshown += body.len();
            self.written += body.len() as u64;
        }
    }

    /// Bytes for its terminal that a program sends as often as it likes. A client that is far behind misses them, because
    /// the server neither waits for one nor keeps all of it.
    pub fn offer(&mut self, bytes: &[u8]) {
        if self.waiting.len() <= MOST { self.send(Kind::Output, bytes); } else { self.missed = true; }
    }

    /// Whether something was left out since the last time, and its terminal has caught up.
    pub fn has_missed(&mut self) -> bool { self.keeps_up() && std::mem::take(&mut self.missed) }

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
            match (&self.stream).write(self.waiting.as_slices().0) {
                Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
                Ok(count) => { self.waiting.drain(..count); }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error),
            }
        }
        Ok(())
    }

    /// Wait until it can take what waits for it here, or `more` that waits elsewhere.
    pub fn watch(&mut self, poller: &mut Poller, token: u64, more: bool) {
        let writes = more || !self.waiting.is_empty();
        if writes != self.writes {
            self.writes = writes;
            let _ = poller.change(self.stream.as_fd(), token, if writes { Interest::Both } else { Interest::Read });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_client_that_does_not_read_costs_no_more_than_the_limit() {
        let (ours, theirs) = UnixStream::pair().unwrap();
        ours.set_nonblocking(true).unwrap();
        let mut peer = Peer::new(ours);
        let part = [b'x'; 1 << 16];
        for _ in 0..1024 { peer.offer(&part); peer.flush().unwrap(); }
        assert!(peer.waiting() <= MOST + part.len() + 16);
        assert!(!peer.has_missed());
        // What is no part of the flood still comes.
        peer.exit(0, b"");
        let reader = std::thread::spawn(move || io::Read::read_to_end(&mut &theirs, &mut Vec::new()).unwrap());
        while peer.waiting() > 0 { peer.flush().unwrap(); }
        peer.shown(&u32::MAX.to_le_bytes());
        assert!(peer.has_missed() && !peer.has_missed());
        drop(peer);
        assert!(reader.join().unwrap() > MOST);
    }
}
