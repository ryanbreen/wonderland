//! The socket of a connection, or what stands for one. It waits only where SSH has to: until the
//! login, and while both sides agree on new keys.
use bu_sys::accounts::session::{wait_ready, Ready};
use std::{
    cell::{Cell, RefCell},
    fs::File,
    io::{self, ErrorKind, Read, Write},
    os::fd::{AsFd, BorrowedFd, OwnedFd},
    time::{Duration, Instant},
};

/// How often a long wait looks whether it is still wanted.
const LOOK: Duration = Duration::from_millis(250);

pub struct Line {
    socket: File,
    /// When it is too late for anything, and how long nothing may come or go in one wait.
    end: Cell<Option<Instant>>,
    patience: Cell<Option<Duration>>,
    /// Whether the user has had enough of a wait.
    enough: RefCell<Option<Box<dyn FnMut() -> bool>>>,
    /// How many bytes went out and came in.
    moved: [u64; 2],
}
impl Line {
    pub fn new(socket: OwnedFd, end: Option<Instant>) -> io::Result<Self> {
        bu_sys::nonblocking(socket.as_fd())?;
        Ok(Self {
            socket: socket.into(),
            end: Cell::new(end),
            patience: Cell::new(None),
            enough: RefCell::new(None),
            moved: [0; 2],
        })
    }
    /// The time for a login has no meaning any more, but a peer that does not go on in an exchange
    /// of keys can still take too long.
    pub fn be_patient(&self, patience: Option<Duration>) {
        self.end.set(None);
        self.patience.set(patience);
    }
    /// When all of it has to be over, however patient each wait is: a peer can always send something
    /// that is of no use.
    pub fn end_at(&self, end: Instant) {
        self.end.set(Some(end));
    }
    /// Ask this during each wait, and after each signal that comes in one. A yes ends the wait with
    /// `ConnectionAborted`.
    pub fn watch(&self, enough: impl FnMut() -> bool + 'static) {
        *self.enough.borrow_mut() = Some(Box::new(enough));
    }
    /// How many bytes went out, and how many came in.
    pub fn moved(&self) -> (u64, u64) {
        (self.moved[0], self.moved[1])
    }
    fn wait(&self, read: bool, write: bool) -> io::Result<()> {
        let mut ready = [Ready::new(self.socket.as_fd(), read, write)];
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
        let mut enough = self.enough.borrow_mut();
        loop {
            if enough.as_mut().is_some_and(|enough| enough()) {
                return Err(ErrorKind::ConnectionAborted.into());
            }
            let left = least.map(|least| least.saturating_sub(since.elapsed()));
            let look = enough.as_ref().map(|_| LOOK);
            let next = [left, look].into_iter().flatten().min();
            match wait_ready(&mut ready, next) {
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
                Ok(0) if next != left => {}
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
    /// Go on with `call` until it has done something. A peer that always has more is no reason
    /// to go on after the end.
    fn insist(&self, read: bool, mut call: impl FnMut() -> io::Result<usize>) -> io::Result<usize> {
        loop {
            if self.end.get().is_some_and(|end| end <= Instant::now()) {
                return Err(ErrorKind::TimedOut.into());
            }
            match call() {
                Err(e) if e.kind() == ErrorKind::WouldBlock => self.wait(read, !read)?,
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                done => return done,
            }
        }
    }
}
impl From<Line> for OwnedFd {
    fn from(line: Line) -> Self {
        line.socket.into()
    }
}
impl AsFd for Line {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.socket.as_fd()
    }
}
impl Read for Line {
    fn read(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        let count = self.insist(true, || (&self.socket).read(bytes))?;
        self.moved[1] += count as u64;
        Ok(count)
    }
}
impl Write for Line {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let count = self.insist(false, || (&self.socket).write(bytes))?;
        self.moved[0] += count as u64;
        Ok(count)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
impl crate::Stream for Line {
    fn read_now(&mut self, bytes: &mut [u8]) -> io::Result<usize> {
        let count = self.socket.read(bytes)?;
        self.moved[1] += count as u64;
        Ok(count)
    }
    fn write_now(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let count = self.socket.write(bytes)?;
        self.moved[0] += count as u64;
        Ok(count)
    }
    fn either(&mut self, read: bool) -> io::Result<()> {
        self.wait(read, true)
    }
}
