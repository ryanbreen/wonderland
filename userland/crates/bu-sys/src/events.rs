//! Many descriptors at once for one thread, for a server: epoll(7) on Linux and Breenix, and
//! poll(2) elsewhere, or where the caller asks for it. Both tell of what is there, and not of
//! what changed, so what a caller leaves unread comes back with the next wait.
use crate::signal::SignalSet;
use std::{
    fs::File,
    io,
    os::fd::{AsRawFd, BorrowedFd},
    time::Duration,
};

/// What a descriptor waits for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Interest {
    Read,
    Write,
    Both,
    /// Input, of which only one of the processes that wait for it needs to hear.
    Accept,
    /// Only an error, or the end of the connection.
    Nothing,
}

/// What a descriptor has. An error and a connection that is over count as both, since the
/// next read or write says what it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Event {
    pub token: u64,
    pub readable: bool,
    pub writable: bool,
}

pub struct Poller(Way);
enum Way {
    #[cfg(any(target_os = "linux", target_os = "breenix"))]
    Epoll(epoll::Set),
    #[cfg(not(target_os = "breenix"))]
    Poll(poll::Set),
}

/// How long a wait lasts at most where no call can let signals in and wait in one step.
#[cfg(not(any(target_os = "linux", target_os = "breenix")))]
const TURN: Duration = Duration::from_millis(100);

impl Poller {
    /// The best that the system has. A program run later does not get it.
    pub fn new() -> io::Result<Self> {
        #[cfg(any(target_os = "linux", target_os = "breenix"))]
        return epoll::Set::new().map(|set| Self(Way::Epoll(set)));
        #[cfg(not(any(target_os = "linux", target_os = "breenix")))]
        Self::with_poll()
    }
    /// One that uses poll(2).
    pub fn with_poll() -> io::Result<Self> {
        #[cfg(not(target_os = "breenix"))]
        return Ok(Self(Way::Poll(poll::Set::default())));
        #[cfg(target_os = "breenix")]
        Err(io::ErrorKind::Unsupported.into())
    }
    /// The name of the call that waits.
    pub fn method(&self) -> &'static str {
        match self.0 {
            #[cfg(any(target_os = "linux", target_os = "breenix"))]
            Way::Epoll(_) => "epoll",
            #[cfg(not(target_os = "breenix"))]
            Way::Poll(_) => "poll",
        }
    }
    /// Begin to watch a descriptor. Its events carry TOKEN.
    pub fn add(&mut self, fd: BorrowedFd<'_>, token: u64, interest: Interest) -> io::Result<()> {
        match &mut self.0 {
            #[cfg(any(target_os = "linux", target_os = "breenix"))]
            Way::Epoll(set) => set.control(epoll::ADD, fd, token, interest),
            #[cfg(not(target_os = "breenix"))]
            Way::Poll(set) => {
                set.put(fd, token, interest);
                Ok(())
            }
        }
    }
    /// Watch it for something else.
    pub fn change(&mut self, fd: BorrowedFd<'_>, token: u64, interest: Interest) -> io::Result<()> {
        match &mut self.0 {
            #[cfg(any(target_os = "linux", target_os = "breenix"))]
            Way::Epoll(set) => set.control(epoll::MOD, fd, token, interest),
            #[cfg(not(target_os = "breenix"))]
            Way::Poll(set) => {
                set.put(fd, token, interest);
                Ok(())
            }
        }
    }
    /// Stop watching it. This comes before the descriptor is closed.
    pub fn remove(&mut self, fd: BorrowedFd<'_>) -> io::Result<()> {
        match &mut self.0 {
            #[cfg(any(target_os = "linux", target_os = "breenix"))]
            Way::Epoll(set) => set.control(epoll::DEL, fd, 0, Interest::Nothing),
            #[cfg(not(target_os = "breenix"))]
            Way::Poll(set) => {
                set.take(fd);
                Ok(())
            }
        }
    }
    /// Wait for events, or for a signal, or for a time, and put the events in `events`. The
    /// signals of `welcome`, which the caller has blocked, can arrive only during the wait. A
    /// signal that did so ends it without an error, and it can also end early for no reason.
    pub fn wait(
        &mut self,
        events: &mut Vec<Event>,
        limit: Option<Duration>,
        welcome: SignalSet,
    ) -> io::Result<()> {
        events.clear();
        let result = match &mut self.0 {
            #[cfg(any(target_os = "linux", target_os = "breenix"))]
            Way::Epoll(set) => set.wait(events, milliseconds(limit), welcome),
            #[cfg(not(target_os = "breenix"))]
            Way::Poll(set) => set.wait(events, limit, welcome),
        };
        match result {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => Ok(()),
            result => result,
        }
    }
}

/// Rounded up, so that a wait does not end just ahead of its time. -1 is a wait without end.
fn milliseconds(limit: Option<Duration>) -> i32 {
    limit.map_or(-1, |limit| {
        i32::try_from(limit.as_micros().div_ceil(1000)).unwrap_or(i32::MAX)
    })
}

#[cfg(any(target_os = "linux", target_os = "breenix"))]
mod epoll {
    use super::*;
    use crate::calls::{call, number};
    use std::{
        os::fd::{FromRawFd, OwnedFd},
        ptr::from_ref,
    };

    pub const ADD: usize = 1;
    pub const DEL: usize = 2;
    pub const MOD: usize = 3;
    const CLOEXEC: usize = 0x80000;
    const IN: u32 = 1;
    const OUT: u32 = 4;
    const ERR: u32 = 8;
    const HUP: u32 = 0x10;
    const EXCLUSIVE: u32 = 1 << 28;
    const EINVAL: i32 = 22;

    /// struct epoll_event of epoll_event(3type), which has no padding on x86-64 alone.
    #[derive(Clone, Copy, Default)]
    #[cfg_attr(target_arch = "x86_64", repr(C, packed))]
    #[cfg_attr(not(target_arch = "x86_64"), repr(C))]
    struct EpollEvent {
        events: u32,
        data: u64,
    }

    pub struct Set {
        fd: OwnedFd,
        records: Vec<EpollEvent>,
    }
    impl Set {
        pub fn new() -> io::Result<Self> {
            // SAFETY: epoll_create1(2) takes flags alone.
            let fd = unsafe { call(number::EPOLL_CREATE1, [CLOEXEC, 0, 0, 0, 0, 0]) }?;
            Ok(Self {
                // SAFETY: the descriptor is new, so nothing else owns it.
                fd: unsafe { OwnedFd::from_raw_fd(fd as i32) },
                records: vec![EpollEvent::default(); 512],
            })
        }
        pub fn control(
            &self,
            operation: usize,
            fd: BorrowedFd<'_>,
            token: u64,
            interest: Interest,
        ) -> io::Result<()> {
            let events = match interest {
                Interest::Read => IN,
                Interest::Write => OUT,
                Interest::Both => IN | OUT,
                Interest::Accept => IN | EXCLUSIVE,
                Interest::Nothing => 0,
            };
            let ask = |events| {
                let record = EpollEvent {
                    events,
                    data: token,
                };
                let set = self.fd.as_raw_fd() as usize;
                let fd = fd.as_raw_fd() as usize;
                let record = from_ref(&record) as usize;
                // SAFETY: epoll_ctl(2) reads one live record, and both descriptors are live.
                unsafe { call(number::EPOLL_CTL, [set, operation, fd, record, 0, 0]) }.map(drop)
            };
            match ask(events) {
                // A kernel that cannot wake one process alone wakes them all.
                Err(error) if events & EXCLUSIVE != 0 && error.raw_os_error() == Some(EINVAL) => {
                    ask(IN)
                }
                result => result,
            }
        }
        pub fn wait(
            &mut self,
            events: &mut Vec<Event>,
            limit: i32,
            welcome: SignalSet,
        ) -> io::Result<()> {
            let mask = SignalSet::current()?.0 & !welcome.0;
            let arguments = [
                self.fd.as_raw_fd() as usize,
                self.records.as_mut_ptr() as usize,
                self.records.len(),
                limit as usize,
                from_ref(&mask) as usize,
                size_of::<u64>(),
            ];
            // SAFETY: epoll_pwait(2) writes at most `records.len()` records to the exclusive
            // vector, and reads one live signal set of the eight bytes that the kernel has.
            let count = unsafe { call(number::EPOLL_PWAIT, arguments) }?;
            events.extend(self.records[..count].iter().map(|record| {
                let (found, token) = (record.events, record.data);
                Event {
                    token,
                    readable: found & (IN | ERR | HUP) != 0,
                    writable: found & (OUT | ERR | HUP) != 0,
                }
            }));
            Ok(())
        }
    }
}

#[cfg(not(target_os = "breenix"))]
mod poll {
    use super::*;

    const IN: i16 = 1;
    const OUT: i16 = 4;
    const FAILED: i16 = 0x38;

    /// struct pollfd of poll(2).
    #[repr(C)]
    struct PollFd {
        fd: i32,
        events: i16,
        revents: i16,
    }

    #[derive(Default)]
    pub struct Set {
        records: Vec<PollFd>,
        tokens: Vec<u64>,
        places: std::collections::HashMap<i32, usize>,
    }
    impl Set {
        pub fn put(&mut self, fd: BorrowedFd<'_>, token: u64, interest: Interest) {
            let fd = fd.as_raw_fd();
            let events = match interest {
                Interest::Read | Interest::Accept => IN,
                Interest::Write => OUT,
                Interest::Both => IN | OUT,
                Interest::Nothing => 0,
            };
            let record = PollFd {
                fd,
                events,
                revents: 0,
            };
            if let Some(&place) = self.places.get(&fd) {
                (self.records[place], self.tokens[place]) = (record, token);
            } else {
                self.places.insert(fd, self.records.len());
                self.records.push(record);
                self.tokens.push(token);
            }
        }
        pub fn take(&mut self, fd: BorrowedFd<'_>) {
            let Some(place) = self.places.remove(&fd.as_raw_fd()) else {
                return;
            };
            self.records.swap_remove(place);
            self.tokens.swap_remove(place);
            if let Some(moved) = self.records.get(place) {
                self.places.insert(moved.fd, place);
            }
        }
        pub fn wait(
            &mut self,
            events: &mut Vec<Event>,
            limit: Option<Duration>,
            welcome: SignalSet,
        ) -> io::Result<()> {
            let blocked = SignalSet::current()?;
            #[cfg(target_os = "linux")]
            let result = self.wait_with(milliseconds(limit), blocked, welcome);
            #[cfg(not(target_os = "linux"))]
            let result = {
                let limit = limit.unwrap_or(TURN).min(TURN);
                self.wait_with(milliseconds(Some(limit)), blocked, welcome)
            };
            if result? == 0 {
                return Ok(());
            }
            for (record, &token) in self.records.iter().zip(&self.tokens) {
                if record.revents != 0 {
                    events.push(Event {
                        token,
                        readable: record.revents & (IN | FAILED) != 0,
                        writable: record.revents & (OUT | FAILED) != 0,
                    });
                }
            }
            Ok(())
        }
        #[cfg(target_os = "linux")]
        fn wait_with(&mut self, limit: i32, all: SignalSet, welcome: SignalSet) -> io::Result<i32> {
            use std::ptr::{from_ref, null};
            // The kernel's own set, in the first bytes of the larger one of the C library.
            let mut mask = [0u64; 16];
            mask[0] = all.0 & !welcome.0;
            let time = [i64::from(limit) / 1000, i64::from(limit) % 1000 * 1_000_000];
            let time = if limit < 0 { null() } else { from_ref(&time) };
            // SAFETY: the signature follows ppoll(2), with a timespec of two 64-bit words and a
            // signal set of 128 bytes.
            unsafe extern "C" {
                fn ppoll(
                    fds: *mut PollFd,
                    count: usize,
                    time: *const [i64; 2],
                    mask: *const [u64; 16],
                ) -> i32;
            }
            // SAFETY: ppoll(2) reads and updates the records of the exclusive vector, whose
            // number it gets, and reads the live time and the live set.
            let count =
                unsafe { ppoll(self.records.as_mut_ptr(), self.records.len(), time, &mask) };
            if count < 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(count)
        }
        /// The signals come in ahead of the wait, or during it, and one that comes in between
        /// has to wait for the end of a turn.
        #[cfg(not(target_os = "linux"))]
        fn wait_with(&mut self, limit: i32, all: SignalSet, welcome: SignalSet) -> io::Result<i32> {
            // SAFETY: the signature follows poll(2), whose count is an unsigned int here.
            unsafe extern "C" {
                fn poll(fds: *mut PollFd, count: u32, timeout: i32) -> i32;
            }
            SignalSet(all.0 & !welcome.0).restore()?;
            // SAFETY: poll(2) reads and updates the records of the exclusive vector, whose
            // number it gets.
            let count =
                unsafe { poll(self.records.as_mut_ptr(), self.records.len() as u32, limit) };
            let error = (count < 0).then(io::Error::last_os_error);
            all.restore()?;
            error.map_or(Ok(count), Err)
        }
    }
}

/// Send at most COUNT bytes of a file on a stream, from the offset `at`, which moves past what
/// went out: sendfile(2). Zero is the end of the file. A system without the call answers
/// ENOSYS, and one whose call takes other arguments is not asked.
pub fn send_file(to: BorrowedFd<'_>, from: &File, at: &mut u64, count: usize) -> io::Result<usize> {
    use crate::calls::{call, number};
    let mut offset = i64::try_from(*at).map_err(|_| io::ErrorKind::InvalidInput)?;
    let (to, from) = (to.as_raw_fd() as usize, from.as_raw_fd() as usize);
    let place = &raw mut offset as usize;
    // SAFETY: both descriptors are live, and sendfile(2) reads and writes one 64-bit offset,
    // which is this function's own.
    let sent = unsafe { call(number::SENDFILE, [to, from, place, count, 0, 0]) }?;
    *at += sent as u64;
    Ok(sent)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{io::Write, os::fd::AsFd, os::unix::net::UnixStream};

    #[test]
    fn events_of_a_stream() {
        let mut ways = vec![Poller::new().unwrap()];
        ways.push(Poller::with_poll().unwrap());
        for mut poller in ways {
            let (mut a, b) = UnixStream::pair().unwrap();
            let (c, _d) = UnixStream::pair().unwrap();
            let mut events = Vec::new();
            let mut wait = |poller: &mut Poller, limit| {
                let limit = Some(Duration::from_millis(limit));
                poller
                    .wait(&mut events, limit, SignalSet::default())
                    .unwrap();
                events.clone()
            };
            poller.add(c.as_fd(), 6, Interest::Read).unwrap();
            poller.add(b.as_fd(), 7, Interest::Read).unwrap();
            assert_eq!(wait(&mut poller, 1), []);
            a.write_all(b"x").unwrap();
            let read = Event {
                token: 7,
                readable: true,
                writable: false,
            };
            // It stays until somebody reads it.
            assert_eq!(wait(&mut poller, 9000), [read]);
            assert_eq!(wait(&mut poller, 9000), [read]);
            poller.change(b.as_fd(), 8, Interest::Write).unwrap();
            let found = wait(&mut poller, 9000);
            assert_eq!((found[0].token, found[0].writable), (8, true));
            poller.change(b.as_fd(), 8, Interest::Nothing).unwrap();
            assert_eq!(wait(&mut poller, 1), []);
            poller.remove(c.as_fd()).unwrap();
            poller.change(b.as_fd(), 9, Interest::Read).unwrap();
            assert_eq!(wait(&mut poller, 9000)[0].token, 9);
            poller.remove(b.as_fd()).unwrap();
            assert_eq!(wait(&mut poller, 1), []);
        }
    }
}
