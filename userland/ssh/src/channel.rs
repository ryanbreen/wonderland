//! One channel: what is at this end of it, and how much can go each way now.
use crate::{
    forward::{writable, Caller, Dial, Terms},
    place::Place,
    x11::{Guard, Judged},
};
use bu_ssh::{tunnel::Tunnel, wire::Put};
use std::{
    collections::VecDeque,
    fs::File,
    io::{self, ErrorKind, Read, Write},
    net::{Shutdown, TcpStream},
    os::fd::{AsFd, OwnedFd},
    time::{Duration, Instant},
};

/// What the far side can send before this side has used any of it, and what one message can have.
pub const ROOM: u32 = 2 << 20;
pub const PIECE: usize = 32 << 10;
/// How long a socket can take none of what is left for it in a closed channel.
pub const SLOW: Duration = Duration::from_secs(600);
/// What a pipe that is ready takes without waiting (PIPE_BUF).
const SMALL: usize = if cfg!(any(target_os = "macos", target_os = "freebsd")) {
    512
} else {
    4096
};

/// Where the data of the far side goes. A standard stream belongs to other programs too, so that
/// it cannot be made one whose writes never wait: it gets no more at once than what it has room
/// for.
#[derive(Default)]
pub struct Sink {
    pub file: Option<File>,
    shared: bool,
    /// The most for one write.
    most: usize,
    pub waiting: VecDeque<u8>,
    /// Why it takes no more.
    pub broken: Option<io::Error>,
}
impl Sink {
    pub fn own(file: File) -> Self {
        Self {
            file: Some(file),
            most: usize::MAX,
            ..Self::default()
        }
    }
    pub fn shared(stream: impl AsFd) -> io::Result<Self> {
        let file = File::from(stream.as_fd().try_clone_to_owned()?);
        let plain = file.metadata().is_ok_and(|status| status.is_file());
        Ok(Self {
            file: Some(file),
            shared: !plain,
            most: if plain { usize::MAX } else { SMALL },
            ..Self::default()
        })
    }
    /// Write as much as goes now. The answer is how much that was.
    fn write(&mut self, bytes: &[u8]) -> usize {
        let mut done = 0;
        while done < bytes.len() {
            // Nobody reads it: it counts as used, so that the far side can go on.
            let Some(mut file) = self.file.as_ref() else {
                return bytes.len();
            };
            let rest = &bytes[done..];
            let at_once = self.shared.then(|| bu_sys::write_at_once(file, rest));
            let wrote = at_once.flatten().unwrap_or_else(|| {
                if self.shared && !writable(file.as_fd()) {
                    return Err(ErrorKind::WouldBlock.into());
                }
                file.write(&rest[..rest.len().min(self.most)])
            });
            match wrote {
                Ok(0) => break,
                Ok(n) => done += n,
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(e) => {
                    self.file = None;
                    self.broken = Some(e);
                }
            }
        }
        done
    }
    /// Hand on what is here, and then `new`. The answer is how much of it all went.
    pub fn give(&mut self, new: &[u8]) -> u32 {
        let mut used = 0;
        while !self.waiting.is_empty() {
            let mut waiting = std::mem::take(&mut self.waiting);
            let done = self.write(waiting.as_slices().0);
            waiting.drain(..done);
            self.waiting = waiting;
            used += done;
            if done == 0 {
                break;
            }
        }
        let mut done = 0;
        if self.waiting.is_empty() {
            done = self.write(new);
        }
        self.waiting.extend(&new[done..]);
        (used + done) as u32
    }
}
/// Where the data for the far side comes from.
pub struct Source {
    pub file: File,
    /// One read after each wait is all that is certain not to wait.
    pub shared: bool,
}
impl Source {
    pub fn shared(stream: impl AsFd) -> io::Result<Self> {
        let file = File::from(stream.as_fd().try_clone_to_owned()?);
        let plain = file.metadata().is_ok_and(|status| status.is_file());
        Ok(Self {
            file,
            shared: !plain,
        })
    }
    pub fn read(&self, bytes: &mut [u8]) -> io::Result<usize> {
        (&self.file).read(bytes)
    }
}

pub enum State {
    /// A program of SOCKS says where it wants to go: one here, or one on the far side. The flag
    /// tells whether it knows that it needs no login.
    Asking {
        here: bool,
        greeted: bool,
    },
    /// The connection here is on its way.
    Dialing(Option<Dial>),
    /// The far side has yet to say yes.
    Asked,
    Open,
}
pub struct Channel {
    /// The number that the far side has for it.
    pub theirs: u32,
    /// What -v and ~# call it.
    pub name: String,
    pub state: State,
    /// What the far side can take now, and in one message.
    pub room: u32,
    pub most: usize,
    /// What it can send now, and what it does not know is used.
    pub left: u32,
    pub used: u32,
    /// Where its data goes, and where what it calls errors.
    pub sinks: [Sink; 2],
    pub source: Option<Source>,
    /// The device of a tunnel, in place of these.
    pub tunnel: Option<Tunnel>,
    /// The same socket as both, for a connection.
    socket: Option<TcpStream>,
    /// What came from SOCKS, or for a connection that is not there yet.
    pub said: Vec<u8>,
    /// What a program of SOCKS gets to hear once its connection is there.
    pub answer: Vec<u8>,
    /// Where the connection goes, and who made one here that has yet to say so.
    pub to: Option<Place>,
    pub caller: Option<Caller>,
    /// What a program of the far side that says so can reach.
    pub terms: Option<Terms>,
    /// What looks at the first bytes for the display here.
    pub guard: Option<Guard>,
    /// Whether the far side knows that the channel is open.
    pub answered: bool,
    /// Whether the far side sends no more, and whether it closed the channel.
    pub ended: bool,
    pub left_alone: bool,
    /// The same for this side.
    pub quiet: bool,
    pub closed: bool,
    /// It was silent for too long, and nothing waits for the far side to close it.
    pub expired: bool,
    /// The far side was told that nobody reads what it sends.
    pub deaf: bool,
    /// When something last came or went, and how long nothing may.
    pub at: Instant,
    pub limit: Option<Duration>,
}
impl Channel {
    pub fn new(state: State, name: String) -> Self {
        Self {
            theirs: 0,
            name,
            state,
            room: 0,
            most: 0,
            left: ROOM,
            used: 0,
            sinks: Default::default(),
            source: None,
            tunnel: None,
            socket: None,
            said: Vec::new(),
            answer: Vec::new(),
            to: None,
            caller: None,
            terms: None,
            guard: None,
            answered: false,
            ended: false,
            left_alone: false,
            quiet: false,
            closed: false,
            expired: false,
            deaf: false,
            at: Instant::now(),
            limit: None,
        }
    }
    /// Take the number of the far side, and what it lets this side send.
    pub fn agree(&mut self, theirs: u32, room: u32, most: u32) {
        (self.theirs, self.room) = (theirs, room);
        self.most = (most as usize).min(PIECE);
    }
    /// The start of a message about it.
    pub fn message(&self, number: u8) -> Vec<u8> {
        let mut message = vec![number];
        message.number(self.theirs);
        message
    }
    /// Take a socket for both directions.
    pub fn connect(&mut self, socket: OwnedFd) -> io::Result<()> {
        let socket = TcpStream::from(socket);
        let half = || socket.try_clone().map(|s| File::from(OwnedFd::from(s)));
        self.sinks[0] = Sink::own(half()?);
        self.source = Some(Source {
            file: half()?,
            shared: false,
        });
        self.socket = Some(socket);
        Ok(())
    }
    /// Hand on what the far side sent for the socket here. The answer is how much of it went, or
    /// None if the display is not to have any of it, and then nobody gets what follows.
    pub fn give(&mut self, bytes: &[u8]) -> Option<u32> {
        let Some(guard) = &mut self.guard else {
            return Some(self.sinks[0].give(bytes));
        };
        match guard.hear(bytes) {
            Judged::More => return Some(0),
            Judged::Good(all) => {
                self.guard = None;
                return Some(self.sinks[0].give(&all));
            }
            Judged::Wrong => {}
        }
        (self.guard, self.sinks[0].file) = (None, None);
        None
    }
    pub fn is_open(&self) -> bool {
        matches!(self.state, State::Open)
    }
    /// Whether something of this side can go to the far side now.
    pub fn speaks(&self) -> bool {
        let open = self.is_open() && !self.closed && self.said.is_empty();
        // An escape that turns out to be none adds a byte to those that are read.
        open && self.source.is_some() && self.room > 1 && self.most > 1
    }
    /// Whether the far side can take a packet of any length.
    pub fn carries(&self) -> bool {
        let open = self.is_open() && !self.closed && self.tunnel.is_some();
        open && self.room as usize >= self.most && self.most > 0
    }
    pub fn hears(&self) -> bool {
        self.sinks.iter().any(|sink| !sink.waiting.is_empty())
    }
    /// Whether it has nothing left for a socket that is still read. A program that shows the output
    /// of the session can take as long as it likes.
    pub fn done(&self) -> bool {
        !self.hears() || self.socket.is_some() && self.at.elapsed() >= SLOW
    }
    /// The far side sends no more, and all of that is handed on.
    pub fn finish(&mut self) {
        let socket = self.socket.is_some();
        if self.sinks[0].file.take().is_some() && !socket {
            // The program that reads the standard output learns that it is over. What cannot be
            // closed now is when this program ends.
            if let Ok(null) = File::options().write(true).open("/dev/null") {
                let _ = bu_sys::launch::redirect(&null, 1);
            }
        }
        if let Some(socket) = &self.socket {
            let _ = socket.shutdown(Shutdown::Write);
        }
    }
    /// Let go of all that brings something to the far side.
    pub fn stop(&mut self) {
        (self.source, self.tunnel) = (None, None);
        self.said.clear();
    }
}

#[test]
fn a_sink_keeps_what_does_not_go() {
    let (reader, writer) = io::pipe().unwrap();
    let mut sink = Sink::shared(&writer).unwrap();
    let all: Vec<u8> = (0..1_000_000).map(|n| (n / 7) as u8).collect();
    let mut used = sink.give(&all[..400_000]) as usize;
    // It gives up before a write would wait.
    assert!(used > 0 && used < 400_000);
    used += sink.give(&all[400_000..]) as usize;
    drop(writer);
    let reading = std::thread::spawn(move || {
        let mut got = Vec::new();
        (&reader).read_to_end(&mut got).unwrap();
        got
    });
    while !sink.waiting.is_empty() {
        used += sink.give(b"") as usize;
        std::thread::yield_now();
    }
    drop(sink);
    assert_eq!(used, all.len());
    assert!(reading.join().unwrap() == all);
}
