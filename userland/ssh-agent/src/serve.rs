//! Whoever knocks at the socket, and what ends the agent.
use crate::store::Store;
use bu_ssh::{door::Door, log};
use bu_sys::{
    accounts::session::{wait_ready, Ready},
    shell::{self, Limit},
    signal::{Signal, SignalSet, SIGHUP, SIGINT, SIGTERM, SIGUSR1},
};
use std::{
    convert::Infallible,
    io::{self, ErrorKind, Read, Write},
    os::{fd::AsFd, unix::net::UnixStream},
    thread,
    time::Duration,
};

/// The longest message.
const MOST: usize = 256 * 1024;
/// How often the agent looks whether the command still runs.
const LOOK: Duration = Duration::from_secs(2);

/// Someone at the socket, who gets an answer to one message after the other.
struct Caller {
    socket: UnixStream,
    size: [u8; 4],
    /// How much of the size, and then of the message, is there.
    got: usize,
    message: Vec<u8>,
    answer: Vec<u8>,
}
impl Drop for Caller {
    fn drop(&mut self) {
        // It can be a part of a key.
        bu_sys::wipe(&mut self.message);
    }
}
impl Caller {
    fn new(socket: UnixStream) -> io::Result<Self> {
        socket.set_nonblocking(true)?;
        Ok(Self {
            socket,
            size: [0; 4],
            got: 0,
            message: Vec::new(),
            answer: Vec::new(),
        })
    }
    /// Go on as far as that needs no waiting, and say whether there can be more.
    fn stays(&mut self, store: &mut Store) -> bool {
        let Err(error) = self.talk(store);
        matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted)
    }
    fn talk(&mut self, store: &mut Store) -> io::Result<Infallible> {
        loop {
            while !self.answer.is_empty() {
                let sent = self.socket.write(&self.answer)?;
                self.answer.drain(..sent);
            }
            let size = self.size.len();
            let part = match self.got.checked_sub(size) {
                None => &mut self.size[self.got..],
                Some(got) => &mut self.message[got..],
            };
            match self.socket.read(part)? {
                0 => return Err(ErrorKind::UnexpectedEof.into()),
                read => self.got += read,
            }
            if self.got == size {
                let size = u32::from_be_bytes(self.size) as usize;
                if !(1..=MOST).contains(&size) {
                    return Err(ErrorKind::InvalidData.into());
                }
                // It has its whole size at once, so that no copy of a key stays behind.
                self.message = vec![0; size];
            } else if self.got == size + self.message.len() && self.got > size {
                let answer = store.answer(&self.message);
                bu_sys::wipe(&mut self.message);
                self.message = Vec::new();
                self.got = 0;
                self.answer = [&(answer.len() as u32).to_be_bytes()[..], &answer].concat();
            }
        }
    }
}

/// Signals come through a socket from here on, one byte for each.
fn bell() -> io::Result<UnixStream> {
    let mut all = SignalSet::default();
    let mut mask = 0;
    for number in [SIGHUP, SIGINT, SIGTERM, SIGUSR1] {
        all.insert(Signal::from_number(number).ok_or(ErrorKind::Unsupported)?);
        mask |= bu_sys::signal::sigmask(number);
    }
    all.block()?;
    let (inside, mut outside) = UnixStream::pair()?;
    inside.set_nonblocking(true)?;
    thread::Builder::new().spawn(move || loop {
        let number = match bu_sys::launch::wait_signal(mask, None) {
            Ok(Some(number)) => number as u8,
            Err(error) if error.kind() != ErrorKind::Interrupted => return,
            _ => continue,
        };
        if outside.write_all(&[number]).is_err() {
            return;
        }
    })?;
    Ok(inside)
}

/// Answer until a signal ends that, or until the process of `parent`, which started this one, is
/// gone. This gives the status of the program.
pub fn serve(door: &Door, store: &mut Store, parent: Option<u32>) -> io::Result<u8> {
    let mut bell = bell()?;
    // Some are left for the program that asks the user, and for others.
    let files = shell::limit(Limit::Files)?[0].unwrap_or(1024);
    let room = files.saturating_sub(24).clamp(1, 1024) as usize;
    let mut callers: Vec<Caller> = Vec::new();
    loop {
        if parent.is_some_and(|parent| shell::parent_id() != parent) {
            return Ok(0);
        }
        let left = store.expire();
        let left = [left, parent.map(|_| LOOK)].into_iter().flatten().min();
        let mut ready = vec![Ready::new(bell.as_fd(), true, false)];
        ready.push(Ready::new(door.as_fd(), callers.len() < room, false));
        ready.extend(callers.iter().map(|caller| {
            let writes = !caller.answer.is_empty();
            Ready::new(caller.socket.as_fd(), !writes, writes)
        }));
        match wait_ready(&mut ready, left) {
            Err(error) if error.kind() == ErrorKind::Interrupted => continue,
            done => done?,
        };
        let ready: Vec<bool> = ready.iter().map(|one| one.ready).collect();
        let mut number = [0];
        while let Ok(read) = bell.read(&mut number) {
            if read == 0 {
                return Err(io::Error::other("signals no longer arrive"));
            }
            let number = number[0];
            if i32::from(number) != SIGUSR1 {
                log::error(&format!("exiting on signal {number}"));
                return Ok(2);
            }
            log::error(&format!("signal {number} received; removing all keys"));
            store.clear();
        }
        let mut at = 1;
        callers.retain_mut(|caller| {
            at += 1;
            !ready[at] || caller.stays(store)
        });
        while ready[1] && callers.len() < room {
            match door.next() {
                Ok(None) => log::error("someone who is another user knocked"),
                Ok(Some(socket)) => callers.extend(Caller::new(socket).ok()),
                Err(_) => break,
            }
        }
    }
}
