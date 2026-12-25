//! The socket of a connection. It waits only where SSH has to: until the login, and while both
//! sides agree on new keys.
use bu_sys::accounts::session::{wait_ready, Ready};
use std::{
    cell::Cell,
    io::{self, ErrorKind, Read, Write},
    net::TcpStream,
    os::fd::{AsFd, BorrowedFd},
    time::Instant,
};

pub struct Line {
    socket: TcpStream,
    /// When a wait is too long.
    end: Cell<Option<Instant>>,
}
impl Line {
    pub fn new(socket: TcpStream, end: Option<Instant>) -> io::Result<Self> {
        socket.set_nonblocking(true)?;
        Ok(Self {
            socket,
            end: Cell::new(end),
        })
    }
    pub fn no_end(&self) {
        self.end.set(None);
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
        match wait_ready(&mut ready, left) {
            Err(e) if e.kind() != ErrorKind::Interrupted => Err(e),
            _ => Ok(()),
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
