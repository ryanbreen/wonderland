//! What the commands that ask name servers share: the replies over UDP and
//! TCP, the words for what goes wrong, and where a transfer ends.
use crate::wire::{Message, Record, SOA};
use std::{
    io::{self, Read, Write},
    net::{SocketAddr, TcpStream, UdpSocket},
    time::{Duration, Instant},
};

/// Show text at once. A closed pipe is no reason to complain.
pub fn say(text: &str) {
    let mut out = io::stdout().lock();
    let _ = out.write_all(text.as_bytes()).and_then(|()| out.flush());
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
        _ => bu_inet::reason(e).to_lowercase(),
    }
}
/// A server's address with the port, as these commands print it.
pub fn place(to: SocketAddr) -> String {
    format!("{}#{}", bu_inet::presentation(to.ip()), to.port())
}
/// What to say when no question could leave for a server.
pub fn unreachable(to: SocketAddr, tcp: bool, name: &str, e: &io::Error) -> String {
    let what = if tcp {
        "Connection to"
    } else {
        "UDP setup with"
    };
    let ip = bu_inet::presentation(to.ip());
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
pub struct Stream(pub TcpStream);
impl Stream {
    pub fn send(&mut self, message: &[u8]) -> io::Result<()> {
        let whole = [&(message.len() as u16).to_be_bytes()[..], message].concat();
        self.0.write_all(&whole)
    }
    pub fn message(&mut self) -> io::Result<Vec<u8>> {
        let mut len = [0; 2];
        self.0.read_exact(&mut len)?;
        let mut bytes = vec![0; u16::from_be_bytes(len).into()];
        self.0.read_exact(&mut bytes)?;
        Ok(bytes)
    }
}
/// The reply to a query over UDP. Replies to anything else do not count, and
/// without a time limit the wait has no end.
pub fn receive(socket: &UdpSocket, id: u16, limit: Option<Duration>) -> io::Result<Vec<u8>> {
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
        if n < 12 || got.flags & 0x8000 == 0 {
            continue;
        }
        if got.id != id {
            say(&format!(
                ";; Warning: ID mismatch: expected ID {id}, got {}\n",
                got.id
            ));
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
    /// Whether this record is the last. `since` is the serial number after
    /// which the client asked for changes.
    pub fn record(&mut self, since: Option<u32>, r: &Record) -> bool {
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
            // One record says that the client has the newest zone.
            return since.is_some() && serial == since;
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
