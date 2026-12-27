//! What the commands that ask name servers share: the replies over UDP and
//! TCP, the words for what goes wrong, and where a transfer ends.
use crate::text::opcode_name;
use crate::wire::{class_name, name_text, type_name, Message, Record, SOA};
use std::{
    cell::{Cell, RefCell},
    io::{self, Read, Write},
    net::{SocketAddr, TcpStream, UdpSocket},
    process::ExitCode,
    rc::Rc,
    time::{Duration, Instant},
};

thread_local! {
    /// Why some output was lost. Nothing is written after that.
    static LOST: RefCell<Option<io::Error>> = const { RefCell::new(None) };
    /// Whether another program reads the output, which has no room for remarks.
    static STRICT: Cell<bool> = const { Cell::new(false) };
}
/// Show text at once.
pub fn say(text: &str) {
    LOST.with_borrow_mut(|lost| {
        if lost.is_none() {
            *lost = bu_diag::stdout(|out| out.write_all(text.as_bytes())).err();
        }
    })
}
/// Leave out what `note` has to say, or not.
pub fn strict(on: bool) {
    STRICT.set(on)
}
/// Show a remark on what goes on, for a person.
pub fn note(text: &str) {
    if !STRICT.get() {
        say(text)
    }
}
/// The exit status of a command that said all it had to: `status`, or
/// `failure` when that did not arrive. A closed pipe is no reason to complain.
pub fn finish(command: &str, status: ExitCode, failure: u8) -> ExitCode {
    match LOST.take() {
        Some(e) if e.kind() != io::ErrorKind::BrokenPipe => {
            bu_diag::Diagnostics(command).error(e, failure)
        }
        _ => status,
    }
}
/// What an error on a socket is called here.
pub fn reason(e: &io::Error) -> String {
    use io::ErrorKind::*;
    match e.kind() {
        WouldBlock | TimedOut => "timed out".into(),
        UnexpectedEof => "end of file".into(),
        ConnectionReset => "connection reset".into(),
        AddrNotAvailable => "address not available".into(),
        HostUnreachable => "host unreachable".into(),
        NetworkUnreachable => "network unreachable".into(),
        // What these commands call EINVAL, which a link-local address without
        // its interface brings.
        InvalidInput => "invalid file".into(),
        Other if e.get_ref().is_some() => e.to_string(),
        _ => bu_inet::reason(e).to_lowercase(),
    }
}
/// A server's address as these commands print it, with the number of the
/// interface that a link-local one needs (RFC 4007).
pub fn address(to: SocketAddr) -> String {
    let ip = bu_inet::presentation(to.ip());
    match to {
        SocketAddr::V6(to) if to.scope_id() != 0 => format!("{ip}%{}", to.scope_id()),
        _ => ip,
    }
}
/// The same with the port.
pub fn place(to: SocketAddr) -> String {
    format!("{}#{}", address(to), to.port())
}
/// What to say when no question could leave for a server.
pub fn unreachable(to: SocketAddr, tcp: bool, name: &str, e: &io::Error) -> String {
    let what = if tcp {
        "Connection to"
    } else {
        "UDP setup with"
    };
    let ip = address(to);
    format!(
        ";; {what} {}({ip}) for {name} failed: {}.\n",
        place(to),
        reason(e)
    )
}
pub fn trouble(to: SocketAddr, e: &io::Error) -> String {
    format!(";; communications error to {}: {}\n", place(to), reason(e))
}
/// A message on TCP follows its length.
pub struct Stream<S = TcpStream>(pub S);
impl<S: Read + Write> Stream<S> {
    pub fn send(&mut self, message: &[u8]) -> io::Result<()> {
        let whole = [&(message.len() as u16).to_be_bytes()[..], message].concat();
        self.0.write_all(&whole)?;
        self.0.flush()
    }
    pub fn message(&mut self) -> io::Result<Vec<u8>> {
        let mut len = [0; 2];
        self.0.read_exact(&mut len)?;
        let mut bytes = vec![0; u16::from_be_bytes(len).into()];
        self.0.read_exact(&mut bytes)?;
        match bytes.is_empty() {
            true => Err(io::Error::other("out of range")),
            false => Ok(bytes),
        }
    }
}
/// When a wait ends, for all the reads and writes that it takes. Without a
/// limit it has no end.
#[derive(Clone, Default)]
pub struct Clock(Rc<Cell<Option<Instant>>>);
impl Clock {
    /// Begin a wait of this length.
    pub fn start(&self, limit: Option<Duration>) {
        self.0.set(limit.map(|limit| Instant::now() + limit))
    }
    fn left(&self) -> io::Result<Option<Duration>> {
        let Some(end) = self.0.get() else {
            return Ok(None);
        };
        match end.saturating_duration_since(Instant::now()) {
            Duration::ZERO => Err(io::ErrorKind::WouldBlock.into()),
            left => Ok(Some(left)),
        }
    }
}
/// A connection that a clock limits. A limit on each read alone would let a
/// server that sends a little at a time, or something else first, hold a client
/// for as long as it likes.
pub struct Timed(pub TcpStream, pub Clock);
impl Read for Timed {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        self.0.set_read_timeout(self.1.left()?)?;
        self.0.read(out)
    }
}
impl Write for Timed {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.0.set_write_timeout(self.1.left()?)?;
        self.0.write(data)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}
/// What a reply has to repeat: the name, the type, and the class that were
/// asked for, or nothing after a query without a question.
#[derive(Clone, Copy)]
pub struct Asked<'a>(pub Option<(&'a [u8], u16, u16)>);
impl Asked<'_> {
    /// Whether a reply is about what was asked. One about something else comes
    /// from somebody who guesses, or from a server that mixes up its clients.
    pub fn answered(self, m: &Message) -> bool {
        let same = |q: &&crate::wire::Question| {
            self.0.is_some_and(|(name, ty, class)| {
                q.name.eq_ignore_ascii_case(name) && (q.ty, q.class) == (ty, class)
            })
        };
        if let Some(q) = m.questions.iter().find(|q| !same(q)) {
            let (ty, class) = (type_name(q.ty), class_name(q.class));
            let name = name_text(&q.name);
            let name = crate::wire::undotted(&name);
            note(&format!(
                ";; ;; Question section mismatch: got {name}/{ty}/{class}\n"
            ));
            return false;
        }
        if m.questions.is_empty() && self.0.is_some() && m.broken.is_none() {
            note(";; missing question section\n");
        }
        true
    }
}
/// Whether a reply is to a query of this kind.
pub fn same_opcode(m: &Message, code: u16) -> bool {
    let same = m.opcode() == code;
    if !same {
        note(&format!(
            ";; Warning: Opcode mismatch: expected {}, got {}\n",
            opcode_name(code),
            opcode_name(m.opcode())
        ));
    }
    same
}
/// Whether a message on a stream replies to the query with this number. There,
/// nobody else can have sent another one, so the server is at fault.
pub fn replies(id: u16, bytes: &[u8]) -> bool {
    let got = Message::read(bytes);
    if got.id != id && bytes.len() >= 2 {
        note(&format!(
            ";; ERROR: ID mismatch: expected ID {id}, got {}\n",
            got.id
        ));
        return false;
    }
    marked(&got);
    true
}
/// Tell about a reply that does not say that it is one.
fn marked(m: &Message) {
    if m.flags & 0x8000 == 0 {
        note(";; Warning: query response not set\n");
    }
}
/// The reply to a query over UDP. Replies to anything else do not count, and
/// neither does one that `fits` turns down. Without a time limit the wait has no
/// end.
pub fn receive(
    socket: &UdpSocket,
    id: u16,
    limit: Option<Duration>,
    fits: impl Fn(&Message) -> bool,
) -> io::Result<Vec<u8>> {
    let end = limit.map(|limit| Instant::now() + limit);
    let mut packet = vec![0; 65535];
    loop {
        let left = end.map(|end| end.saturating_duration_since(Instant::now()));
        if left.is_some_and(|left| left.is_zero()) {
            return Err(io::ErrorKind::TimedOut.into());
        }
        socket.set_read_timeout(left)?;
        let n = socket.recv(&mut packet)?;
        let got = Message::read(&packet[..n]);
        if n < 12 {
            note(";; Warning: short (< header size) message received\n");
            continue;
        }
        if got.id != id {
            note(&format!(
                ";; Warning: ID mismatch: expected ID {id}, got {}\n",
                got.id
            ));
        }
        marked(&got);
        if got.id != id {
            continue;
        }
        if !fits(&got) {
            continue;
        }
        packet.truncate(n);
        return Ok(packet);
    }
}
/// Where a transfer is: a zone stands between two copies of its SOA record,
/// and changes to it (RFC 1995) are pairs of parts that each start with one.
#[derive(Default)]
pub struct End {
    pub serial: Option<u32>,
    seen: usize,
    changes: bool,
    adding: bool,
}
impl End {
    /// Whether the records of the next message end the transfer. `since` is the
    /// serial number after which the client asked for changes.
    pub fn message(&mut self, since: Option<u32>, records: &[Record]) -> bool {
        let started = self.serial.is_some();
        let over = records.iter().any(|r| self.record(since, r));
        // One record alone says that the client has the newest zone, and a
        // number from the later half of all (RFC 1982) counts as a newer one.
        let new = |since: u32| {
            self.serial
                .is_some_and(|last| since.wrapping_sub(last) < 1 << 31)
        };
        over || !started && records.len() == 1 && since.is_some_and(new)
    }
    fn record(&mut self, since: Option<u32>, r: &Record) -> bool {
        let serial = (r.ty == SOA).then(|| {
            let end = r.data.len().saturating_sub(20);
            r.data[end..]
                .iter()
                .take(4)
                .fold(0, |n, b| n << 8 | u32::from(*b))
        });
        self.seen += 1;
        let Some(first) = self.serial else {
            self.serial = serial.filter(|_| self.seen == 1);
            return false;
        };
        let Some(serial) = serial else {
            return false;
        };
        if self.seen == 2 && since.is_some() {
            self.changes = true;
            return false;
        }
        if !self.changes {
            return true;
        }
        let over = self.adding && serial == first;
        self.adding = !self.adding;
        over
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_server_that_sends_a_little_at_a_time_has_one_limit() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let stream = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let (mut server, _) = listener.accept().unwrap();
        // Until the client has gone.
        let worker = std::thread::spawn(move || {
            while server.write_all(&[1]).is_ok() {
                std::thread::sleep(Duration::from_millis(50));
            }
        });
        let clock = Clock::default();
        let mut stream = Stream(Timed(stream, clock.clone()));
        for _ in 0..2 {
            clock.start(Some(Duration::from_millis(200)));
            let why = stream.message().unwrap_err();
            assert_eq!(reason(&why), "timed out");
        }
        drop(stream);
        worker.join().unwrap();
    }
}
