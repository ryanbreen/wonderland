//! The connection to a client, with or without TLS.
use crate::{
    listen::{Pair, Stream},
    tls::Choice,
};
use bu_sys::events::Interest;
use bu_tls::server::{Agreed, Server, Site, Sites};
use std::{io, os::fd::BorrowedFd, rc::Rc};

pub struct Channel {
    stream: Stream,
    /// What came already, and goes ahead of all that the system has: it came along with the header
    /// of the PROXY protocol, or another listener has read it. It can be more than fits into a
    /// room, so only `take_in` takes from it.
    ahead: Vec<u8>,
    tls: Option<Box<Tls>>,
}
struct Tls {
    server: Server,
    /// How much of a record holds data.
    size: usize,
    /// How much of what goes out did.
    gone: usize,
    /// Where each record with data ends there, and how much data it has.
    records: Vec<(usize, usize)>,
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

/// Move as much from the front of some bytes as there is room for. The rest stays.
fn move_part(from: &mut Vec<u8>, room: &mut [u8]) -> usize {
    let size = from.len().min(room.len());
    room[..size].copy_from_slice(&from[..size]);
    from.drain(..size);
    size
}
/// Take what the client sent, as it came: first what is here already, and then what the system has.
fn take_in(ahead: &mut Vec<u8>, stream: &mut Stream, room: &mut [u8]) -> io::Result<usize> {
    if ahead.is_empty() {
        return stream.read(room);
    }
    let size = move_part(ahead, room);
    if ahead.is_empty() {
        *ahead = Vec::new();
    }
    Ok(size)
}
/// How much of a room goes to bytes as they came, so that it has room for all that they and the
/// part of a record that is here already can hold.
fn half(room: &[u8]) -> usize {
    (room.len() / 2).max(1)
}

/// A handshake that is over needs no site.
struct Nowhere;
impl Sites for Nowhere {
    fn site(&self, _: Option<&[u8]>) -> Option<Rc<Site>> {
        None
    }
}

impl Default for Tls {
    fn default() -> Self {
        Self {
            server: Server::default(),
            size: 16384,
            gone: 0,
            records: Vec::new(),
            is_stuck: false,
            has_begun: false,
            is_broken: false,
            has_ended: false,
        }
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
        self.records.clear();
        Ok(true)
    }
}

impl Channel {
    /// A connection, whose client has to begin with a handshake if it is one with TLS.
    pub fn new(stream: Stream, has_tls: bool) -> Self {
        Self {
            stream,
            ahead: Vec::new(),
            tls: has_tls.then(Box::default),
        }
    }
    /// Have the client begin with TLS from now on. What is here of it already counts.
    pub fn begin_tls(&mut self, ahead: Vec<u8>) {
        if self.tls.is_none() {
            self.tls = Some(Box::default());
        }
        self.ahead = ahead;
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
    /// Whether it has a socket of its own. One for a line has not, nor has one for datagrams.
    pub fn has_socket(&self) -> bool {
        !matches!(self.stream, Stream::Quic(_) | Stream::Datagram(..))
    }
    /// Whose the datagrams are: the address that they come to, and who sends them.
    pub fn pair(&self) -> Option<Pair> {
        match &self.stream {
            Stream::Datagram(socket, peer, local) => {
                Some((socket.local_addr().ok()?.port(), *local, *peer))
            }
            _ => None,
        }
    }
    pub fn has_tls(&self) -> bool {
        self.tls.is_some()
    }
    /// Whether the client sent data ahead of the handshake, which is not over.
    pub fn is_early(&self) -> bool {
        self.tls.as_ref().is_some_and(|tls| tls.server.is_early())
    }
    pub fn agreed(&self) -> Option<&Agreed> {
        self.tls.as_ref().map(|tls| &tls.server.agreed)
    }

    /// Take what comes ahead of everything else, also of a handshake that has not begun.
    pub fn read_ahead(&mut self, room: &mut [u8]) -> io::Result<usize> {
        match &self.tls {
            Some(tls) if tls.server.is_open() => self.read(room),
            _ => take_in(&mut self.ahead, &mut self.stream, room),
        }
    }
    /// Give back what does not belong there. False means that this has no TLS, and no use for it.
    pub fn put_back(&mut self, bytes: &mut Vec<u8>) -> bool {
        if self.has_tls() {
            self.ahead.splice(..0, std::mem::take(bytes));
        }
        self.has_tls()
    }
    /// Go on with the handshake.
    pub fn greet(&mut self, is_readable: bool, room: &mut [u8], choice: &Choice<'_>) -> Greeting {
        let Some(tls) = &mut self.tls else {
            return Greeting::Over;
        };
        let mut may_read = is_readable || !self.ahead.is_empty();
        loop {
            if may_read {
                let half = half(room);
                let result = take_in(&mut self.ahead, &mut self.stream, &mut room[..half]);
                let count = match result {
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
            // What goes out along with an answer saves a packet. With early data the client still
            // waits for it, and may do so with the rest of its request.
            let server = &tls.server;
            if server.is_open() && !server.is_early() && !server.plain.is_empty() {
                return Greeting::Over;
            }
            match tls.flush(&mut self.stream) {
                Err(error) => return Greeting::Broken(error),
                Ok(false) => return Greeting::Wait(Interest::Write),
                Ok(true) if tls.server.is_open() => return Greeting::Over,
                Ok(true) if tls.server.is_over() => return Greeting::Gone,
                Ok(true) if self.ahead.is_empty() => return Greeting::Wait(Interest::Read),
                // The system does not tell of what is here.
                Ok(true) => may_read = true,
            }
        }
    }
    /// Whether some of what came ahead is still here, of which the system does not tell.
    pub fn has_ahead(&self) -> bool {
        !self.ahead.is_empty()
    }

    /// Whether the client said that nothing more comes, and all before that was taken. The
    /// system does not tell of it again.
    pub fn is_over(&self) -> bool {
        let tls = self.tls.as_ref().filter(|tls| !tls.has_ended);
        tls.is_some_and(|tls| tls.server.is_over() && tls.server.plain.is_empty())
    }
    /// Whether there is something to read of which the system does not tell: it came ahead, or
    /// along with the end of the handshake, or it is the end of what the client says.
    pub fn has_news(&self) -> bool {
        let tls = self.tls.as_ref().filter(|tls| !tls.has_ended);
        self.has_ahead()
            || tls.is_some_and(|tls| tls.server.is_over() || !tls.server.plain.is_empty())
    }
    /// Take what the client sent. All that is here fits into the room, so that nothing waits
    /// which the system no longer tells of. Behind the end of this side it is of no use, and
    /// stays as it came.
    pub fn read(&mut self, room: &mut [u8]) -> io::Result<usize> {
        let Some(tls) = self.tls.as_mut().filter(|tls| !tls.has_ended) else {
            return take_in(&mut self.ahead, &mut self.stream, room);
        };
        while tls.server.plain.is_empty() && !tls.server.is_over() {
            let half = half(room);
            let count = take_in(&mut self.ahead, &mut self.stream, &mut room[..half])?;
            if count == 0 {
                return Ok(0);
            }
            let result = tls.server.take(&room[..count], &Nowhere);
            if !tls.server.out.is_empty() {
                let _ = tls.flush(&mut self.stream);
            }
            result.map_err(|failure| io::Error::other(failure.1))?;
            let is_part = tls.server.plain.is_empty() && !tls.server.is_over();
            if is_part && self.ahead.is_empty() {
                return Err(io::ErrorKind::WouldBlock.into());
            }
        }
        let plain = &mut tls.server.plain;
        let size = move_part(plain, room);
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
            for data in part.chunks(tls.size.min(16384)) {
                tls.server.send(data, data.len())?;
                tls.records.push((tls.server.out.len(), data.len()));
            }
            count += part.len();
            if !tls.flush(&mut self.stream)? {
                break;
            }
        }
        Ok(count)
    }
    /// How many of the last bytes that were written wait here. A client can use none of a record
    /// before it has all of it.
    pub fn waiting(&self) -> usize {
        let Some(tls) = &self.tls else {
            return 0;
        };
        let records = tls.records.iter().filter(|(end, _)| *end > tls.gone);
        records.map(|(_, size)| size).sum()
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
            tls.records.shrink_to(4);
        }
    }
    /// Say that nothing more comes, while the client may still send.
    pub fn end(&mut self) {
        self.close();
        self.ahead = Vec::new();
        if let Some(tls) = &mut self.tls {
            tls.has_ended = true;
        }
        self.stream.end();
    }
    /// Say that nothing more comes, and go on with what the client sends.
    pub fn end_answer(&mut self) {
        self.close();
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

#[test]
fn records_that_wait_for_the_client() {
    use bu_tls::{Client, Identity, Settings, Trust};
    use std::{
        io::{Read, Write},
        os::unix::net::UnixStream,
        sync::mpsc,
    };
    struct One(Rc<Site>);
    impl Sites for One {
        fn site(&self, _: Option<&[u8]>) -> Option<Rc<Site>> {
            Some(Rc::clone(&self.0))
        }
    }
    let certificate = include_bytes!("../../batteries/web-server/input/one.pem");
    let key = include_bytes!("../../batteries/web-server/input/one.key");
    let own = Rc::new(Identity::read(certificate, key).unwrap());
    let site = One(Rc::new(Site::new(vec![(own, None)])));

    let (mut near, far) = UnixStream::pair().unwrap();
    let (ask, asked) = mpsc::channel::<usize>();
    let (tell, told) = mpsc::channel();
    let client = std::thread::spawn(move || {
        let settings = Settings {
            trust: Trust::Anyone,
            ..Settings::default()
        };
        let time = std::time::Duration::from_secs(10);
        far.set_read_timeout(Some(time)).unwrap();
        let mut client = Client::connect(far, b"one.test", &settings).unwrap();
        for size in asked {
            client.read_exact(&mut vec![0; size]).unwrap();
            tell.send(()).unwrap();
        }
    });
    let mut server = Server::default();
    let mut room = [0; 4096];
    while !server.is_open() {
        let count = near.read(&mut room).unwrap();
        assert!(count > 0);
        server.take(&room[..count], &site).unwrap();
        near.write_all(&server.out).unwrap();
        server.out.clear();
    }
    near.set_nonblocking(true).unwrap();
    let mut channel = Channel::new(Stream::Local(near), true);
    channel.tls.as_mut().unwrap().server = server;

    let count = channel.write(&vec![7; 64 * PART]).unwrap();
    let waiting = channel.waiting();
    assert!(count < 64 * PART && (1..=PART).contains(&waiting));
    // The client can have all the others, and those only once they went out.
    ask.send(count - waiting).unwrap();
    told.recv().unwrap();
    assert_eq!(channel.waiting(), waiting);
    ask.send(waiting).unwrap();
    while !channel.flush().unwrap() {
        std::thread::yield_now();
    }
    assert_eq!(channel.waiting(), 0);
    told.recv().unwrap();
    drop(ask);
    client.join().unwrap();
}
