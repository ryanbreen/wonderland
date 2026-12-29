//! A client as the server hears it and speaks to it.
use crate::{
    direct::{Direct, Partings, Typed},
    wire::{self, Fields, Frames, Kind},
};
use bu_sys::{events::{Interest, Poller}, Termios};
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

/// This bit in the token of a client says that the event is one of its terminal.
pub const TERMINAL: u64 = 1 << 32;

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
    /// Its terminal, if the client gave it away.
    direct: Option<Direct>,
    /// What the client is to do once its terminal has shown all.
    later: Vec<u8>,
    /// It was told to end. Nothing comes after that, and its terminal is not taken again.
    ends: bool,
}

/// Give a client what it can take now.
fn push(mut to: &UnixStream, waiting: &mut VecDeque<u8>) -> io::Result<()> {
    while !waiting.is_empty() {
        match to.write(waiting.as_slices().0) {
            Ok(0) => return Err(io::ErrorKind::WriteZero.into()),
            Ok(count) => { waiting.drain(..count); }
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(())
}

impl Peer {
    pub fn new(stream: UnixStream) -> Self { Self { stream, frames: Frames::default(), waiting: VecDeque::new(), writes: false, unshown: 0, written: 0, missed: false, direct: None, later: Vec::new(), ends: false } }

    /// Read once what it says. Before the greeting, a client of the server's own user can give its terminal with that, and
    /// this says how the server wants it.
    pub fn read(&mut self, takes: Option<fn(&mut Termios)>) -> io::Result<usize> {
        let Some(make_raw) = takes else { return self.frames.read(&self.stream) };
        let (count, file) = self.frames.read_with_file(&self.stream)?;
        if let Some(file) = file { self.direct = Direct::new(file, make_raw); }
        Ok(count)
    }

    /// What was typed at a terminal that the server has.
    pub fn typed(&mut self) -> Typed { self.direct.as_mut().map_or(Typed::Nothing, Direct::read) }

    /// The client says how its terminal was before. The server puts it back if the client cannot, and without that it does
    /// not take the terminal. A client that changes the modes itself says to which, and what its last words are is known here.
    pub fn terminal_was(&mut self, before: Option<Termios>, own: Option<(Termios, &'static [u8])>) {
        let Some(before) = before else { return self.direct = None };
        let Some(direct) = &mut self.direct else { return };
        direct.was(before);
        if let Some((modes, last)) = own {
            direct.keep(modes, last);
            self.waiting.extend(wire::frame(Kind::Direct, b""));
        }
    }

    /// The client is there again after a stop or a lock. The answer is whether the server goes on with its terminal: one that
    /// was told to end meanwhile has yet to hear that.
    pub fn is_back(&mut self) -> bool {
        if self.ends { return false; }
        if let Some(direct) = &mut self.direct { direct.take(); }
        true
    }

    /// The client says whether the terminal is as it was.
    pub fn returned(&mut self, body: &[u8]) {
        if let Some(direct) = &mut self.direct { if body.is_empty() { direct.returned(); } else { direct.changed(); } }
    }

    /// The client is gone.
    pub fn close(self, poller: &mut Poller, partings: &mut Partings) {
        let _ = poller.remove(self.stream.as_fd());
        if let Some(direct) = self.direct { direct.close(poller, partings); }
    }

    /// How many bytes wait for it.
    pub fn waiting(&self) -> usize { self.waiting.len() + self.later.len() + self.direct.as_ref().map_or(0, Direct::waiting) }

    pub fn send(&mut self, kind: Kind, body: &[u8]) {
        if self.ends { return; }
        self.ends = matches!(kind, Kind::Exit | Kind::Exec);
        if let Some(direct) = &mut self.direct {
            match kind {
                Kind::Output => {
                    self.written += body.len() as u64;
                    return direct.write(body);
                }
                Kind::Attach if !direct.is_kept() => {
                    // The client knows of it before anything changes, and so can put it right if the server is gone.
                    self.waiting.extend(wire::frame(Kind::Direct, b""));
                    let _ = push(&self.stream, &mut self.waiting);
                    direct.take();
                }
                Kind::Exit | Kind::Stop | Kind::Lock | Kind::Exec => direct.leave(),
                _ => {}
            }
            // The client hears it once the output before it is there.
            return self.later.extend(wire::frame(kind, body));
        }
        self.waiting.extend(wire::frame(kind, body));
        if kind == Kind::Output {
            self.unshown += body.len();
            self.written += body.len() as u64;
        }
    }

    /// Bytes for its terminal that a program sends as often as it likes. A client that is far behind misses them, because
    /// the server neither waits for one nor keeps all of it.
    pub fn offer(&mut self, bytes: &[u8]) {
        if self.waiting() <= MOST { self.send(Kind::Output, bytes); } else { self.missed = true; }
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
    pub fn keeps_up(&self) -> bool { self.direct.as_ref().map_or(self.unshown < AHEAD, |direct| direct.waiting() == 0) }

    /// Its terminal has shown so many bytes more.
    pub fn shown(&mut self, body: &[u8]) {
        let count = <[u8; 4]>::try_from(body).map_or(0, u32::from_le_bytes) as usize;
        self.unshown = self.unshown.saturating_sub(count);
    }

    /// Give it what it can take now. This says whether its terminal has shown all only since then, and so may be drawn on again.
    pub fn flush(&mut self) -> io::Result<bool> {
        let was_behind = !self.keeps_up();
        if let Some(direct) = &mut self.direct {
            direct.flush();
            if direct.waiting() == 0 { self.waiting.extend(std::mem::take(&mut self.later)); }
        }
        push(&self.stream, &mut self.waiting)?;
        Ok(was_behind && self.keeps_up())
    }

    /// Wait until it can take what waits for it here, or `more` that waits elsewhere.
    pub fn watch(&mut self, poller: &mut Poller, token: u64, more: bool) {
        let writes = more || !self.waiting.is_empty();
        if writes != self.writes {
            self.writes = writes;
            let _ = poller.change(self.stream.as_fd(), token, if writes { Interest::Both } else { Interest::Read });
        }
        if let Some(direct) = &mut self.direct { direct.watch(poller, token | TERMINAL); }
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
