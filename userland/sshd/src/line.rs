//! The socket of a connection. It waits only where SSH has to: until the login, and while both
//! sides agree on new keys.
use bu_sys::accounts::session::{wait_ready, Ready};
use std::{
    cell::Cell,
    io::{self, ErrorKind, Read, Write},
    net::TcpStream,
    os::fd::{AsFd, BorrowedFd},
    time::{Duration, Instant},
};

pub struct Line {
    socket: TcpStream,
    /// When it is too late for anything, and how long nothing may come or go in one wait.
    end: Cell<Option<Instant>>,
    patience: Cell<Option<Duration>>,
}
impl Line {
    pub fn new(socket: TcpStream, end: Option<Instant>) -> io::Result<Self> {
        socket.set_nonblocking(true)?;
        Ok(Self {
            socket,
            end: Cell::new(end),
            patience: Cell::new(None),
        })
    }
    /// The user is logged in: the time for that has no meaning any more, but a client that does
    /// not go on in an exchange of keys can still take too long.
    pub fn be_patient(&self, patience: Option<Duration>) {
        self.end.set(None);
        self.patience.set(patience);
    }
    fn wait(&self, read: bool) -> io::Result<()> {
        let mut ready = [Ready::new(self.socket.as_fd(), read, !read)];
        let left = match self.end.get() {
            None => None,
            Some(end) => match end.checked_duration_since(Instant::now()) {
                None => return Err(ErrorKind::TimedOut.into()),
                left => left,
            },
        };
        let patience = self.patience.get();
        let least = [left, patience].into_iter().flatten().min();
        // The signal of a program that ends does not begin the time anew.
        let since = Instant::now();
        loop {
            let left = least.map(|least| least.saturating_sub(since.elapsed()));
            match wait_ready(&mut ready, left) {
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
                Ok(_) => {
                    let late = patience.is_some_and(|most| since.elapsed() >= most);
                    return match late && !ready[0].ready {
                        true => Err(ErrorKind::TimedOut.into()),
                        false => Ok(()),
                    };
                }
            }
        }
    }
    /// Go on with `call` until it has done something. A client that always has more is no reason
    /// to go on after the end.
    fn insist(&self, read: bool, mut call: impl FnMut() -> io::Result<usize>) -> io::Result<usize> {
        loop {
            if self.end.get().is_some_and(|end| end <= Instant::now()) {
                return Err(ErrorKind::TimedOut.into());
            }
            match call() {
                Err(e) if e.kind() == ErrorKind::WouldBlock => self.wait(read)?,
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                done => return done,
            }
        }
    }
}
impl AsFd for Line {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.socket.as_fd()
    }
}
impl Read for Line {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.insist(true, || (&self.socket).read(bytes))
    }
}
impl Write for Line {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.insist(false, || (&self.socket).write(bytes))
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
impl bu_ssh::serve::Stream for Line {
    fn read_now(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        self.socket.read(bytes)
    }
    fn write_now(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.socket.write(bytes)
    }
}
