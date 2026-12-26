//! The control connection: RFC 959 §§4.1.3 and 5.2, RFC 1123 §4.1.2.12. A
//! partial command cannot block a data transfer.
use std::{
    collections::VecDeque,
    io::{self, Read, Write},
    net::TcpStream,
    os::fd::AsFd,
    time::{Duration, Instant},
};

const IAC: u8 = 255;
/// The longest command, with its line end.
const LONGEST: usize = 4096;
/// How much of what a client sent during a transfer is kept for later.
const AHEAD: usize = 8192;

/// The time that is left, and an error when none is. No deadline is forever.
fn remaining(deadline: Option<Instant>) -> io::Result<Option<Duration>> {
    let Some(deadline) = deadline else {
        return Ok(None);
    };
    match deadline.checked_duration_since(Instant::now()) {
        Some(left) if !left.is_zero() => Ok(Some(left)),
        _ => Err(io::ErrorKind::TimedOut.into()),
    }
}
/// The moment when a wait that starts now is over.
pub(crate) fn deadline(limit: Duration) -> Option<Instant> {
    (!limit.is_zero()).then(|| Instant::now() + limit)
}

#[derive(Default)]
enum Telnet {
    #[default]
    Text,
    Command,
    Option(u8),
    Sub,
    SubCommand,
}

/// One line from the client. `None` stands for one that no command can be: too
/// long, or with a NUL or a bare carriage return in it.
pub(crate) type Line = Option<Vec<u8>>;

#[derive(Default)]
struct Decoder {
    state: Telnet,
    line: Vec<u8>,
    spoiled: bool,
    interrupted: bool,
}

impl Decoder {
    fn feed(&mut self, b: u8, mut stream: &TcpStream) -> io::Result<Option<Line>> {
        use Telnet::*;
        match std::mem::take(&mut self.state) {
            Text if b == IAC => self.state = Command,
            // Some peers send the second IAC itself as the urgent byte.
            Text if self.interrupted && b == 242 => self.interrupted = false,
            Command if (251..=254).contains(&b) => self.state = Option(b),
            Option(253) => stream.write_all(&[IAC, 252, b])?,
            Option(251) => stream.write_all(&[IAC, 254, b])?,
            Option(_) => (),
            Command if b == 250 => self.state = Sub,
            Sub if b == IAC => self.state = SubCommand,
            Sub => self.state = Sub,
            SubCommand if b != 240 => self.state = Sub,
            SubCommand => (),
            Command if b == 244 => {
                self.line.clear();
                self.spoiled = false;
                self.interrupted = true;
            }
            Command if (236..IAC).contains(&b) => self.interrupted = false,
            state => {
                // TCP can deliver DM out of band after IP. Keep the first
                // command byte in that case. IAC IAC encodes a literal IAC.
                if matches!(state, Command) && b != IAC && !self.interrupted {
                    self.line.push(IAC);
                }
                self.interrupted = false;
                if b != b'\n' {
                    self.line.push(b);
                    if self.line.len() >= LONGEST {
                        self.spoiled = true;
                        self.line.clear();
                    }
                    return Ok(None);
                }
                let mut line = std::mem::take(&mut self.line);
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
                let spoiled = std::mem::take(&mut self.spoiled);
                let odd = line.iter().any(|b| matches!(b, 0 | b'\r'));
                return Ok(Some((!spoiled && !odd).then_some(line)));
            }
        }
        Ok(None)
    }
}

pub(crate) struct Control {
    pub stream: TcpStream,
    decoder: Decoder,
    lines: VecDeque<Line>,
    /// How many of the lines the transfer that runs has looked at.
    looked: usize,
    /// Whether the client has closed the connection.
    ended: bool,
    pub failed: bool,
}

impl Control {
    pub fn new(stream: TcpStream) -> Self {
        Self {
            stream,
            decoder: Decoder::default(),
            lines: VecDeque::new(),
            looked: 0,
            ended: false,
            failed: false,
        }
    }

    /// Take what has arrived.
    fn read(&mut self) -> io::Result<()> {
        let mut bytes = [0; 4096];
        let count = match self.stream.read(&mut bytes) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => return Ok(()),
            result => result?,
        };
        self.ended |= count == 0;
        for &b in &bytes[..count] {
            if let Some(line) = self.decoder.feed(b, &self.stream)? {
                self.lines.push_back(line);
            }
        }
        Ok(())
    }

    /// The next line, or nothing when the client has closed the connection.
    pub fn next(&mut self, deadline: Option<Instant>) -> io::Result<Option<Line>> {
        loop {
            let left = remaining(deadline)?;
            if let Some(line) = self.lines.pop_front() {
                self.looked = 0;
                return Ok(Some(line));
            }
            if self.ended {
                return Ok(None);
            }
            if bu_inet::ready(&self.stream, false, left)?.0 {
                self.read()?;
            }
        }
    }

    /// What another process needs to go on with the conversation, from the
    /// line that this one could not serve.
    pub fn rest(&self, line: &[u8]) -> Vec<u8> {
        let mut rest = [line, b"\n"].concat();
        for line in &self.lines {
            rest.extend(line.as_deref().unwrap_or(b"\0"));
            rest.push(b'\n');
        }
        rest.extend(&self.decoder.line);
        rest
    }
    /// Go on from what `rest` gave.
    pub fn resume(&mut self, rest: &[u8]) {
        self.lines.clear();
        self.looked = 0;
        self.decoder = Decoder::default();
        let mut parts = rest.split(|&b| b == b'\n').peekable();
        while let Some(part) = parts.next() {
            if parts.peek().is_none() {
                self.decoder.line = part.to_vec();
            } else {
                self.lines.push_back((part != b"\0").then(|| part.to_vec()));
            }
        }
    }

    pub fn reply(&self, bytes: &[u8]) -> io::Result<()> {
        // RFC 3659 §2.2. Quote IAC on the control connection only.
        let mut quoted = Vec::with_capacity(bytes.len());
        for &b in bytes {
            quoted.push(b);
            if b == IAC {
                quoted.push(b);
            }
        }
        (&self.stream).write_all(&quoted)
    }

    /// Whether some lines came together with the command of this transfer.
    fn unseen(&self) -> bool {
        self.looked < self.lines.len()
    }

    /// Serve the commands that a client may give while a file moves, and keep
    /// the others for later, as RFC 959 §4.1.1 has it.
    /// The result is whether the client asked to stop.
    fn during(&mut self, status: impl Fn() -> String) -> io::Result<bool> {
        if !self.unseen() {
            self.read()?;
            if self.ended {
                return Err(io::ErrorKind::UnexpectedEof.into());
            }
        }
        // An empty line takes room too.
        let size = |line: &Line| 1 + line.as_ref().map_or(0, Vec::len);
        let mut stop = false;
        let new = self.lines.split_off(self.looked);
        let mut held = self.lines.iter().map(size).sum::<usize>();
        for line in new {
            let is = |name: &[u8]| {
                line.as_ref()
                    .is_some_and(|line| line.eq_ignore_ascii_case(name))
            };
            if stop {
                self.lines.push_back(line);
            } else if is(b"ABOR") {
                stop = true;
            } else if is(b"STAT") {
                self.reply(format!("213 Status: {}\r\n", status()).as_bytes())?;
            } else if held < AHEAD {
                held += size(&line);
                self.lines.push_back(line);
            } else {
                self.reply(b"503 A transfer is in progress.\r\n")?;
            }
        }
        self.looked = self.lines.len();
        Ok(stop)
    }

    /// Wait until a listener has a connection. The result is whether it has: the
    /// client can also ask to stop.
    pub fn wait_for(&mut self, listener: &impl AsFd, limit: Duration) -> io::Result<bool> {
        let deadline = deadline(limit);
        loop {
            let left = remaining(deadline)?;
            let (ready, asked) = if self.unseen() {
                (false, true)
            } else {
                bu_inet::ready_either(listener, Some(self.stream.as_fd()), left)?
            };
            if asked && self.during(|| "waiting for the data connection".into())? {
                return Ok(false);
            }
            if ready {
                return Ok(true);
            }
        }
    }
}

/// A data connection that keeps an eye on the control connection.
pub(crate) struct Data<'a> {
    pub socket: TcpStream,
    pub control: &'a mut Control,
    pub aborted: bool,
    pub count: u64,
    /// The size of the whole file, when it is known.
    pub size: Option<u64>,
    /// How long the peer can do nothing.
    pub limit: Duration,
}

impl Data<'_> {
    fn perform(
        &mut self,
        writing: bool,
        mut op: impl FnMut(&mut TcpStream) -> io::Result<usize>,
    ) -> io::Result<usize> {
        let deadline = deadline(self.limit);
        loop {
            if self.aborted || self.control.failed {
                return Err(io::ErrorKind::ConnectionAborted.into());
            }
            let left = remaining(deadline)?;
            if self.control.unseen()
                || bu_inet::ready(&self.control.stream, false, Some(Duration::ZERO))?.0
            {
                let (count, size) = (self.count, self.size);
                let asked = self.control.during(|| match size {
                    Some(size) => format!("{count} of {size} bytes transferred"),
                    None => format!("{count} bytes transferred"),
                });
                match asked {
                    Ok(stop) => self.aborted = stop,
                    Err(e) => {
                        self.control.failed = true;
                        return Err(e);
                    }
                }
                continue;
            }
            match op(&mut self.socket) {
                Ok(n) => {
                    self.count += n as u64;
                    return Ok(n);
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => (),
                Err(e) => return Err(e),
            }
            wait(&self.socket, &self.control.stream, writing, left)?;
        }
    }
}

/// Wait until the data connection can move, or the client says something.
fn wait(
    data: &TcpStream,
    control: &TcpStream,
    writing: bool,
    left: Option<Duration>,
) -> io::Result<()> {
    #[cfg(not(target_os = "breenix"))]
    {
        let (read, write, asked) = bu_sys::terminal::poll_terminal(
            data.as_fd(),
            Some(control.as_fd()),
            writing,
            left.map_or(-1, |left| {
                left.as_millis().min(i32::MAX as u128 - 1) as i32 + 1
            }),
        )?;
        if writing && read && !write && !asked {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
    }
    #[cfg(target_os = "breenix")]
    {
        use libbreenix::{
            error::Error,
            io::{
                poll_events::{POLLIN, POLLOUT},
                poll_ns, PollFd,
            },
            Fd,
        };
        use std::os::fd::AsRawFd;
        let fd = |s: &TcpStream| Fd::from_raw(s.as_fd().as_raw_fd() as u64);
        let mut fds = [
            PollFd::new(fd(data), if writing { POLLOUT } else { POLLIN }),
            PollFd::new(fd(control), POLLIN),
        ];
        poll_ns(&mut fds, left.map(|left| left.as_nanos() as u64))
            .map_err(|Error::Os(e)| io::Error::from_raw_os_error(e as i32))?;
    }
    Ok(())
}

impl Read for Data<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        self.perform(false, |s| s.read(buf))
    }
}
impl Write for Data<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.perform(true, |s| s.write(buf))
    }
    fn flush(&mut self) -> io::Result<()> {
        self.socket.flush()
    }
}
