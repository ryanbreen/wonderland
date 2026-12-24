//! RFC 1350. Stop-and-wait transfers use one block of storage. Without the
//! options of RFC 2347, a DATA payload has 512 bytes, and the final one fewer.
#![forbid(unsafe_code)]
use std::{
    io::{self, Read, Write},
    net::{SocketAddr, UdpSocket},
    time::{Duration, Instant},
};
/// How long to wait for a packet before sending the last one again.
const WAIT: Duration = Duration::from_secs(5);
fn invalid() -> io::Error {
    io::Error::other("unexpected TFTP packet")
}
/// An ERROR packet from the server (RFC 1350 section 5): its code and its
/// message, the bytes before the terminating NUL, which need not be UTF-8.
#[derive(Debug)]
pub struct Refused {
    pub code: u16,
    pub message: Vec<u8>,
}
impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Error code {}: {}",
            self.code,
            self.message.escape_ascii()
        )
    }
}
impl std::error::Error for Refused {}
/// The server answers with blocks of this size, larger than those asked for.
#[derive(Debug)]
pub struct Larger(pub u64);
impl std::fmt::Display for Larger {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "server requested blksize larger than allocated ({})",
            self.0
        )
    }
}
impl std::error::Error for Larger {}
/// The options to ask for (RFC 2347). A server can grant a smaller block, or
/// know nothing of options, and then the blocks have 512 bytes.
#[derive(Clone, Copy)]
pub struct Terms<'a> {
    /// The bytes of a block (RFC 2348), from 8 to 65464.
    pub block: u16,
    /// How many seconds the server waits for a packet (RFC 2349).
    pub wait: u64,
    /// The size of the file that goes to the server (RFC 2349).
    pub size: u64,
    /// Hears the size of the file that the server sends, if it says so.
    pub known: &'a dyn Fn(u64),
}
impl Terms<'_> {
    fn ask(&self, packet: &mut Vec<u8>) -> io::Result<()> {
        let values = [
            ("tsize", self.size),
            ("blksize", self.block.into()),
            ("timeout", self.wait),
        ];
        for (name, value) in values {
            packet.extend(format!("{name}\0{value}\0").bytes());
        }
        // A request fits into one packet of the plain protocol.
        if packet.len() > BLOCK {
            return Err(invalid());
        }
        Ok(())
    }
    /// Take the server's answer, and return the size of a block.
    fn agree(&self, answer: &[u8]) -> io::Result<usize> {
        let mut block = BLOCK;
        let mut words = answer.split(|b| *b == 0);
        while let (Some(name), Some(value)) = (words.next(), words.next()) {
            let value = std::str::from_utf8(value)
                .ok()
                .and_then(|v| v.parse::<u64>().ok());
            if name.eq_ignore_ascii_case(b"blksize") {
                block = match value {
                    Some(n) if n > self.block.into() => return Err(io::Error::other(Larger(n))),
                    Some(n @ 8..) => n as usize,
                    _ => return Err(invalid()),
                };
            } else if name.eq_ignore_ascii_case(b"tsize") {
                (self.known)(value.ok_or_else(invalid)?);
            }
        }
        Ok(block)
    }
}
/// The bytes of a block without options.
const BLOCK: usize = 512;
pub fn request(put: bool, name: &[u8], binary: bool) -> io::Result<Vec<u8>> {
    let mode: &[u8] = if binary { b"octet" } else { b"netascii" };
    if name.is_empty() || name.contains(&0) || name.len() + mode.len() + 4 > 512 {
        return Err(invalid());
    }
    Ok([&[0, 1 + put as u8], name, &[0], mode, &[0]].concat())
}
pub fn encode(bytes: &[u8]) -> Vec<u8> {
    let mut v = Vec::new();
    for &b in bytes {
        match b {
            13 => v.extend([13, 0]),
            10 => v.extend([13, 10]),
            _ => v.push(b),
        }
    }
    v
}
pub fn decode(bytes: &[u8], cr: &mut bool) -> Vec<u8> {
    let mut v = Vec::new();
    for &b in bytes {
        if *cr {
            *cr = false;
            if b == 10 {
                v.push(10);
                continue;
            }
            v.push(13);
            if b == 0 {
                continue;
            }
        }
        if b == 13 {
            *cr = true
        } else {
            v.push(b)
        }
    }
    v
}
struct Transfer {
    socket: UdpSocket,
    addr: SocketAddr,
    locked: bool,
    /// The bytes of a block.
    block: usize,
    /// Whether the request has options, and then the server's answer to them.
    asks: bool,
    answer: Option<Vec<u8>>,
    /// When the whole transfer has to end.
    deadline: Option<Instant>,
}
impl Transfer {
    fn start(addr: SocketAddr, asks: bool, deadline: Option<Instant>) -> io::Result<Self> {
        let timeout = Some(WAIT);
        let socket = if addr.ip().is_loopback() {
            // A transfer changes the remote port. Keep the unconnected
            // receive socket local when the request stays on loopback.
            let s = UdpSocket::bind(SocketAddr::new(addr.ip(), 0))?;
            s.set_read_timeout(timeout)?;
            s.set_write_timeout(timeout)?;
            s
        } else {
            bu_inet::udp(addr, timeout)?
        };
        Ok(Self {
            socket,
            addr,
            locked: false,
            block: BLOCK,
            asks,
            answer: None,
            deadline,
        })
    }
    fn begin(
        addresses: &[SocketAddr],
        packet: &[u8],
        (opcode, block): (u8, u16),
        terms: Option<Terms>,
        deadline: Option<Instant>,
    ) -> io::Result<(Self, Vec<u8>)> {
        let mut last = io::Error::other("no address");
        // Only the original request may move between addresses.
        for (index, &addr) in addresses.iter().take(5).enumerate() {
            let attempts = if index + 1 == addresses.len() {
                5 - index
            } else {
                1
            };
            let mut t = match Self::start(addr, terms.is_some(), deadline) {
                Ok(t) => t,
                Err(e) => {
                    last = e;
                    continue;
                }
            };
            match t.next(packet, opcode, block, attempts) {
                Ok(data) => {
                    if let (Some(terms), Some(answer)) = (terms, &t.answer) {
                        t.block = terms.agree(answer).inspect_err(|_| {
                            // The code is for options that do not suit (RFC 2347).
                            let _ = t.socket.send_to(b"\0\x05\0\x08\0", t.addr);
                        })?;
                    }
                    return Ok((t, data));
                }
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::TimedOut
                            | io::ErrorKind::ConnectionRefused
                            | io::ErrorKind::NetworkUnreachable
                            | io::ErrorKind::HostUnreachable
                    ) =>
                {
                    last = e
                }
                Err(e) => return Err(e),
            }
        }
        Err(last)
    }
    fn next(
        &mut self,
        packet: &[u8],
        opcode: u8,
        block: u16,
        attempts: usize,
    ) -> io::Result<Vec<u8>> {
        let mut buf = vec![0; 5 + self.block];
        let mut send = true;
        for _ in 0..attempts {
            if let Some(end) = self.deadline {
                let left = end.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    return Err(io::ErrorKind::TimedOut.into());
                }
                self.socket.set_read_timeout(Some(left.min(WAIT)))?;
            }
            if send {
                self.socket.send_to(packet, self.addr)?;
            }
            let (n, peer) = match self.socket.recv_from(&mut buf) {
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                    ) =>
                {
                    send = true;
                    continue;
                }
                other => other?,
            };
            if !(4..=4 + self.block).contains(&n)
                || peer.ip() != self.addr.ip()
                || self.locked && peer != self.addr
            {
                return Err(invalid());
            }
            if buf[..2] == [0, 5] {
                let text = &buf[4..n];
                let end = text.iter().position(|&b| b == 0).unwrap_or(text.len());
                return Err(io::Error::other(Refused {
                    code: u16::from_be_bytes([buf[2], buf[3]]),
                    message: text[..end].to_vec(),
                }));
            }
            // The answer to the options comes instead of the first block.
            if buf[..2] == [0, 6] && self.asks {
                if self.answer.is_none() && !self.locked {
                    self.addr = peer;
                    self.locked = true;
                    self.answer = Some(buf[2..n].to_vec());
                    return Ok(Vec::new());
                }
                if self.answer.is_some() && block == 1 {
                    send = opcode == 3;
                    continue;
                }
            }
            if self.locked
                && buf[..2] == [0, opcode]
                && buf[2..4] == block.wrapping_sub(1).to_be_bytes()
            {
                // Repeat an ACK for duplicate DATA. Only a timeout retransmits DATA.
                send = opcode == 3;
                continue;
            }
            if buf[..2] != [0, opcode] || buf[2..4] != block.to_be_bytes() || opcode == 4 && n != 4
            {
                return Err(invalid());
            }
            self.addr = peer;
            self.locked = true;
            return Ok(buf[4..n].to_vec());
        }
        Err(io::ErrorKind::TimedOut.into())
    }
}
/// Read a file from a server, by the deadline if there is one. A server can send
/// blocks without an end.
pub fn get(
    addresses: &[SocketAddr],
    name: &[u8],
    binary: bool,
    mut output: impl Write,
    terms: Option<Terms>,
    deadline: Option<Instant>,
) -> io::Result<()> {
    let mut first = request(false, name, binary)?;
    terms.map_or(Ok(()), |terms| terms.ask(&mut first))?;
    let (mut t, mut data) = Transfer::begin(addresses, &first, (3, 1), terms, deadline)?;
    if t.answer.is_some() {
        data = t.next(&[0, 4, 0, 0], 3, 1, 5)?;
    }
    let mut cr = false;
    let mut block = 1u16;
    loop {
        if binary {
            output.write_all(&data)?
        } else {
            output.write_all(&decode(&data, &mut cr))?
        }
        let last = data.len() < t.block;
        if last {
            if cr {
                output.write_all(b"\r")?
            }
            output.flush()?
        }
        let mut packet = vec![0, 4];
        packet.extend(block.to_be_bytes());
        if last {
            t.socket.send_to(&packet, t.addr)?;
            return Ok(());
        }
        block = block.wrapping_add(1);
        data = t.next(&packet, 3, block, 5)?;
    }
}
/// Write a file to a server, by the deadline if there is one.
pub fn put(
    addresses: &[SocketAddr],
    name: &[u8],
    binary: bool,
    mut input: impl Read,
    terms: Option<Terms>,
    deadline: Option<Instant>,
) -> io::Result<()> {
    let mut first = request(true, name, binary)?;
    terms.map_or(Ok(()), |terms| terms.ask(&mut first))?;
    let (mut t, _) = Transfer::begin(addresses, &first, (4, 0), terms, deadline)?;
    let mut block = 0u16;
    let mut pending = Vec::new();
    let mut buf = [0; 512];
    loop {
        while pending.len() < t.block {
            let n = input.read(&mut buf)?;
            if n == 0 {
                break;
            }
            if binary {
                pending.extend(&buf[..n])
            } else {
                pending.extend(encode(&buf[..n]))
            }
        }
        block = block.wrapping_add(1);
        let n = pending.len().min(t.block);
        let mut packet = vec![0, 3];
        packet.extend(block.to_be_bytes());
        packet.extend(&pending[..n]);
        t.next(&packet, 4, block, 5)?;
        if n < t.block {
            return Ok(());
        }
        pending.drain(..n);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, thread};

    /// A server for one transfer. It expects each packet of the client and gives
    /// the reply beside it.
    fn serve(script: Vec<(Vec<u8>, Vec<u8>)>) -> (SocketAddr, thread::JoinHandle<()>) {
        let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
        socket.set_read_timeout(Some(WAIT)).unwrap();
        let address = socket.local_addr().unwrap();
        let run = move || {
            let mut packet = [0; 2000];
            for (expected, reply) in script {
                let (n, client) = socket.recv_from(&mut packet).unwrap();
                assert_eq!(
                    packet[..n].escape_ascii().to_string(),
                    expected.escape_ascii().to_string()
                );
                if !reply.is_empty() {
                    socket.send_to(&reply, client).unwrap();
                }
            }
        };
        (address, thread::spawn(run))
    }
    fn block(number: u8, data: &[u8]) -> Vec<u8> {
        [&[0, 3, 0, number], data].concat()
    }
    fn ack(number: u8) -> Vec<u8> {
        vec![0, 4, 0, number]
    }
    const READ: &[u8] = b"\0\x01f\0octet\0tsize\x000\0blksize\x001000\0timeout\x002\0";
    const WRITE: &[u8] = b"\0\x02f\0octet\0tsize\x001200\0blksize\x001000\0timeout\x002\0";

    #[test]
    fn options_of_a_read() {
        let known = Cell::new(None);
        let terms = Terms {
            block: 1000,
            wait: 2,
            size: 0,
            known: &|n| known.set(Some(n)),
        };
        let file: Vec<u8> = (0..1200u32).map(|n| n as u8).collect();
        let mut read = |script| {
            let (address, server) = serve(script);
            let mut out = Vec::new();
            known.set(None);
            let result = get(&[address], b"f", true, &mut out, Some(terms), None);
            server.join().unwrap();
            (result.map_err(|e| e.to_string()), out, known.get())
        };
        // The server grants all, repeats its answer, and says the size.
        let answer = b"\0\x06tsize\x001200\0BLKSIZE\x001000\0".to_vec();
        let got = read(vec![
            (READ.into(), answer.clone()),
            (ack(0), answer),
            (ack(0), block(1, &file[..1000])),
            (ack(1), block(2, &file[1000..])),
            (ack(2), vec![]),
        ]);
        assert_eq!(got, (Ok(()), file.clone(), Some(1200)));
        // It wants smaller blocks.
        let got = read(vec![
            (READ.into(), b"\0\x06blksize\x00800\0".into()),
            (ack(0), block(1, &file[..800])),
            (ack(1), block(2, &file[800..])),
            (ack(2), vec![]),
        ]);
        assert_eq!(got, (Ok(()), file.clone(), None));
        // It knows nothing of options.
        let got = read(vec![
            (READ.into(), block(1, &file[..512])),
            (ack(1), block(2, &file[512..1024])),
            (ack(2), block(3, &file[1024..])),
            (ack(3), vec![]),
        ]);
        assert_eq!(got, (Ok(()), file.clone(), None));
        // It asks for more than it may, or for nothing.
        for (answer, error) in [
            (
                &b"\0\x06blksize\x001001\0"[..],
                "larger than allocated (1001)",
            ),
            (b"\0\x06blksize\x000\0", "unexpected"),
            (b"\0\x06blksize\0x\0", "unexpected"),
        ] {
            let (result, out, _) = read(vec![
                (READ.into(), answer.into()),
                (b"\0\x05\0\x08\0".into(), vec![]),
            ]);
            assert!(result.unwrap_err().contains(error) && out.is_empty());
        }
    }

    #[test]
    fn options_of_a_write() {
        let terms = Terms {
            block: 1000,
            wait: 2,
            size: 1200,
            known: &|_| (),
        };
        let file = [b'w'; 1200];
        for (answer, size) in [
            (&b"\0\x06blksize\x001000\0"[..], 1000),
            (b"\0\x04\0\0", 512),
        ] {
            let mut script = vec![(WRITE.to_vec(), answer.to_vec())];
            for (i, part) in file.chunks(size).enumerate() {
                script.push((block(i as u8 + 1, part), ack(i as u8 + 1)));
            }
            let (address, server) = serve(script);
            put(&[address], b"f", true, &file[..], Some(terms), None).unwrap();
            server.join().unwrap();
        }
    }
}
