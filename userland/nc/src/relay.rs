//! Copy between standard input and output and a connection.
use super::{name, options::Options, report};
use std::{
    fs::File,
    io::{self, Read, Write},
    net::{Shutdown, SocketAddr, TcpStream, UdpSocket},
    os::{
        fd::{AsFd, BorrowedFd},
        unix::net::{UnixDatagram, UnixStream},
    },
    path::PathBuf,
    time::{Duration, Instant},
};

/// A connection with an end in each direction.
pub trait Stream: AsFd + Read + Write {
    fn finish(&self) -> io::Result<()>;
}
impl Stream for TcpStream {
    fn finish(&self) -> io::Result<()> {
        self.shutdown(Shutdown::Write)
    }
}
impl Stream for UnixStream {
    fn finish(&self) -> io::Result<()> {
        self.shutdown(Shutdown::Write)
    }
}

/// What standard input still has to say.
struct Input {
    file: Option<File>,
    /// With -i, the lines that wait for their turn.
    lines: Vec<u8>,
    interval: Option<Duration>,
    turn: Option<Instant>,
    crlf: bool,
    /// Whether the last byte sent was a carriage return.
    returned: bool,
}
impl Input {
    fn new(file: Option<File>, o: &Options) -> Self {
        Self {
            file: file.filter(|_| !o.detached),
            lines: Vec::new(),
            interval: o.interval,
            turn: None,
            crlf: o.crlf,
            returned: false,
        }
    }
    fn open(&self) -> bool {
        self.file.is_some()
    }
    /// How long until the next line may go. None is at once.
    fn pause(&self) -> Option<Duration> {
        self.turn
            .and_then(|turn| turn.checked_duration_since(Instant::now()))
            .filter(|d| !d.is_zero())
    }
    /// The file to wait for: none while a line waits.
    fn wanted(&self) -> Option<BorrowedFd<'_>> {
        let file = self.file.as_ref().map(AsFd::as_fd);
        file.filter(|_| self.lines.is_empty() && self.pause().is_none())
    }
    /// The next bytes to send. An empty answer is the end of the input.
    fn next(&mut self, most: usize) -> io::Result<Vec<u8>> {
        if self.lines.is_empty() {
            let mut buf = vec![0; most];
            let n = self.file.as_mut().map_or(Ok(0), |f| f.read(&mut buf))?;
            if n == 0 {
                self.file = None;
                return Ok(Vec::new());
            }
            buf.truncate(n);
            self.lines = buf;
        }
        let Some(interval) = self.interval else {
            let whole = std::mem::take(&mut self.lines);
            return Ok(self.ended(whole));
        };
        let end = self.lines.iter().position(|&b| b == b'\n');
        let line = self
            .lines
            .drain(..end.map_or(self.lines.len(), |at| at + 1))
            .collect();
        self.turn = Some(Instant::now() + interval);
        Ok(self.ended(line))
    }
    /// With -C, a carriage return before each line feed that has none.
    fn ended(&mut self, bytes: Vec<u8>) -> Vec<u8> {
        if !self.crlf {
            return bytes;
        }
        let mut out = Vec::with_capacity(bytes.len() + 16);
        for b in bytes {
            if b == b'\n' && !self.returned {
                out.push(b'\r');
            }
            self.returned = b == b'\r';
            out.push(b);
        }
        out
    }
}
/// The shorter of two waits, where None has no end.
fn sooner(a: Option<Duration>, b: Option<Duration>) -> Option<Duration> {
    match (a, b) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (a, b) => a.or(b),
    }
}

/// The answers of -t: refuse each option that the peer offers or asks for.
#[derive(Default)]
struct Telnet(Vec<u8>);
impl Telnet {
    fn answer(&mut self, bytes: &[u8]) -> Vec<u8> {
        const COMMAND: u8 = 255;
        let mut out = Vec::new();
        for &b in bytes {
            self.0.push(b);
            match self.0[..] {
                [COMMAND] | [COMMAND, 251..=254] => {}
                [COMMAND, 251 | 252, option] => {
                    out.extend([COMMAND, 254, option]);
                    self.0.clear();
                }
                [COMMAND, _, option] => {
                    out.extend([COMMAND, 252, option]);
                    self.0.clear();
                }
                _ => self.0.clear(),
            }
        }
        out
    }
}

/// Whether the peer has gone, which ends a transfer without a message.
fn gone(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::BrokenPipe
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::ConnectionAborted
            | io::ErrorKind::ConnectionRefused
            | io::ErrorKind::NotConnected
    )
}

pub fn stream(
    mut socket: impl Stream,
    o: &Options,
    input: Option<File>,
    mut out: impl Write,
) -> io::Result<()> {
    let mut input = Input::new(input, o);
    let mut buf = [0; 16384];
    let mut telnet = Telnet::default();
    let mut reads = 0;
    let mut answers = true;
    loop {
        // A listener is done when its client is. A client goes on sending.
        if !answers && (o.listen || !input.open()) {
            return Ok(());
        }
        let pause = input.pause();
        let (net, keys) = if pause.is_none() && !input.lines.is_empty() {
            (false, true)
        } else if answers {
            bu_inet::ready_either(&socket, input.wanted(), sooner(o.timeout, pause))?
        } else {
            // The peer said its last word, but it may still listen.
            let ready = match &input.file {
                Some(file) if pause.is_none() => bu_inet::ready(file, false, o.timeout)?.0,
                _ => {
                    std::thread::sleep(pause.unwrap_or_default());
                    continue;
                }
            };
            (false, ready)
        };
        if !net && !keys {
            if pause.is_some() && o.timeout.is_none_or(|t| pause < Some(t)) {
                continue;
            }
            return Ok(());
        }
        if net {
            match socket.read(&mut buf) {
                Ok(0) => answers = false,
                Ok(n) => {
                    if o.telnet {
                        socket.write_all(&telnet.answer(&buf[..n]))?;
                    }
                    out.write_all(&buf[..n])?;
                    out.flush()?;
                    reads += 1;
                    if o.packets == Some(reads) {
                        return Ok(());
                    }
                }
                Err(e) if gone(&e) => return Ok(()),
                Err(e) => return Err(e),
            }
        }
        if keys {
            let bytes = input.next(16384)?;
            let sent = if input.open() {
                socket.write_all(&bytes)
            } else if o.shutdown {
                socket.finish()
            } else {
                Ok(())
            };
            match sent {
                Err(e) if gone(&e) && answers => input = Input::new(None, o),
                Err(e) if gone(&e) => return Ok(()),
                other => other?,
            }
        }
    }
}

/// A socket that sends and receives whole packets.
pub enum Packets {
    Udp(UdpSocket),
    /// The path is that of a socket to remove at the end.
    Unix(UnixDatagram, Option<PathBuf>),
}
pub enum Peer {
    Udp(SocketAddr),
    Unix(std::os::unix::net::SocketAddr),
}
impl AsFd for Packets {
    fn as_fd(&self) -> BorrowedFd<'_> {
        match self {
            Self::Udp(s) => s.as_fd(),
            Self::Unix(s, _) => s.as_fd(),
        }
    }
}
impl Drop for Packets {
    fn drop(&mut self) {
        if let Self::Unix(_, Some(path)) = self {
            let _ = std::fs::remove_file(&*path);
            let _ = path.parent().map(std::fs::remove_dir);
        }
    }
}
impl Packets {
    fn receive(&self, buf: &mut [u8]) -> io::Result<(usize, Peer)> {
        Ok(match self {
            Self::Udp(s) => {
                let (n, from) = s.recv_from(buf)?;
                (n, Peer::Udp(from))
            }
            Self::Unix(s, _) => {
                let (n, from) = s.recv_from(buf)?;
                (n, Peer::Unix(from))
            }
        })
    }
    fn send(&self, bytes: &[u8], to: Option<&Peer>) -> io::Result<()> {
        match (self, to) {
            (Self::Udp(s), Some(Peer::Udp(to))) => s.send_to(bytes, to),
            (Self::Unix(s, _), Some(Peer::Unix(to))) => match to.as_pathname() {
                Some(path) => s.send_to(bytes, path),
                None => Err(io::ErrorKind::NotConnected.into()),
            },
            (Self::Udp(s), _) => s.send(bytes),
            (Self::Unix(s, _), _) => s.send(bytes),
        }
        .map(drop)
    }
    /// Take packets of this peer alone from now on.
    fn keep(&self, peer: &Peer) -> io::Result<()> {
        match (self, peer) {
            (Self::Udp(s), Peer::Udp(to)) => s.connect(to),
            // A peer without a name gets no answers.
            (Self::Unix(s, _), Peer::Unix(to)) => to.as_pathname().map_or(Ok(()), |p| s.connect(p)),
            _ => Ok(()),
        }
    }
}

/// Copy packets. A listener learns its peer from the first one, and with -k it
/// takes those of everyone and answers the last sender. PATH names its socket.
pub fn packets(socket: &Packets, o: &Options, file: File, path: &[u8]) -> io::Result<()> {
    let mut input = Input::new(Some(file), o);
    let mut out = io::stdout().lock();
    let mut buf = vec![0; 65535];
    let mut peer = None;
    let mut known = !o.listen;
    let mut reads = 0;
    let mut end = None;
    loop {
        let pause = input.pause().filter(|_| known);
        let left = end.map(|end: Instant| end.saturating_duration_since(Instant::now()));
        if left == Some(Duration::ZERO) {
            return Ok(());
        }
        let idle = o.timeout.filter(|_| known);
        let (net, keys) = if known && pause.is_none() && !input.lines.is_empty() {
            (false, true)
        } else {
            let wait = sooner(sooner(idle, pause), left);
            bu_inet::ready_either(socket, input.wanted().filter(|_| known), wait)?
        };
        if !net && !keys {
            if pause.is_some() && idle.is_none_or(|t| pause < Some(t)) {
                continue;
            }
            return Ok(());
        }
        if net {
            let (n, from) = match socket.receive(&mut buf) {
                Ok(got) => got,
                // Nobody has the port open.
                Err(e) if gone(&e) => return Ok(()),
                Err(e) => return Err(e),
            };
            if o.listen && !known {
                if o.verbose {
                    match &from {
                        Peer::Udp(a) => received(*a, o),
                        Peer::Unix(_) => report(&[b"Connection received on ", path].concat()),
                    }
                }
                if !o.keep {
                    socket.keep(&from)?;
                }
                known = true;
            }
            peer = Some(from).filter(|_| o.keep);
            out.write_all(&buf[..n])?;
            out.flush()?;
            reads += 1;
            if o.packets == Some(reads) {
                return Ok(());
            }
        }
        if keys {
            let bytes = input.next(16384)?;
            if input.open() {
                match socket.send(&bytes, peer.as_ref()) {
                    Err(e) if gone(&e) => return Ok(()),
                    other => other?,
                }
            } else if let Some(quit) = o.quit {
                end = Some(Instant::now() + quit);
            }
        }
    }
}

/// The line of -v for a new peer.
pub fn received(from: SocketAddr, o: &Options) {
    let line = format!(" {}", from.port());
    report(
        &[
            b"Connection received on ",
            &name(from.ip(), o)[..],
            line.as_bytes(),
        ]
        .concat(),
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, TcpListener};

    fn file(name: &str, bytes: &[u8]) -> File {
        let path = std::env::temp_dir().join(format!("nc-{name}-{}", std::process::id()));
        std::fs::write(&path, bytes).unwrap();
        let file = File::open(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        file
    }

    // -N closes the sending side at the end of the input, so a server that
    // answers after reading everything gets to answer (#4350).
    #[test]
    fn half_close_lets_the_server_answer() {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let socket = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let server = std::thread::spawn(move || {
            let (mut s, _) = listener.accept().unwrap();
            let mut got = Vec::new();
            s.read_to_end(&mut got).unwrap();
            s.write_all(b"received\n").unwrap();
            got
        });
        let mut out = Vec::new();
        let o = Options {
            shutdown: true,
            crlf: true,
            ..Options::default()
        };
        stream(socket, &o, Some(file("half", b"a\nb\r\nc")), &mut out).unwrap();
        assert_eq!(out, b"received\n");
        assert_eq!(server.join().unwrap(), b"a\r\nb\r\nc");
    }

    // A server that has nothing more to say still gets the whole input.
    #[test]
    fn a_peer_that_finished_first_still_gets_the_input() {
        let (ours, mut theirs) = UnixStream::pair().unwrap();
        theirs.shutdown(Shutdown::Write).unwrap();
        let input = vec![b'x'; 100_000];
        let sent = file("late", &input);
        let reader = std::thread::spawn(move || {
            let mut got = Vec::new();
            theirs.read_to_end(&mut got).unwrap();
            got
        });
        stream(ours, &Options::default(), Some(sent), io::sink()).unwrap();
        assert!(reader.join().unwrap() == input);
    }

    #[test]
    fn telnet_options_are_refused_across_reads() {
        let mut telnet = Telnet::default();
        assert_eq!(telnet.answer(b"\xff\xfd\x01x\xff\xff\xff"), b"\xff\xfc\x01");
        assert_eq!(telnet.answer(b"\xfb\x03y"), b"\xff\xfe\x03");
    }
}
