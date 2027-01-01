//! RFC 1350. Stop-and-wait transfers use one block of storage. Without the
//! options of RFC 2347, a DATA payload has 512 bytes, and the final one fewer.
#![forbid(unsafe_code)]
use std::{
    io::{self, Read, Write},
    net::{SocketAddr, UdpSocket},
    time::{Duration, Instant},
};
/// How long to wait for a packet before sending the last one again, and how many
/// times to send it, unless the two sides agree on another wait.
const WAIT: Duration = Duration::from_secs(5);
const TIMES: u32 = 5;
/// The answer to a packet that belongs to no transfer of ours.
const STRAY: &[u8] = b"\0\x05\0\x05Unknown transfer ID\0";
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
/// A way of one's own to make a socket for packets to an address.
pub type Opener<'a> = &'a dyn Fn(SocketAddr) -> io::Result<UdpSocket>;
/// Sees each packet, whether it was sent, and the address on the other side. One that came and has
/// no length that the protocol allows is an error, and is not seen.
pub type Watch<'a> = &'a dyn Fn(bool, &[u8], SocketAddr);
/// How long to wait for a server, and with what socket.
#[derive(Clone, Copy)]
pub struct Patience<'a> {
    /// How often the request goes out, and how long each waits for an answer.
    pub times: u32,
    pub wait: Duration,
    /// Whether these two hold for every packet, and not for the request alone.
    pub always: bool,
    /// When the server has to have answered.
    pub answer: Option<Instant>,
    /// When the whole transfer has to end. A server can send blocks without an
    /// end.
    pub end: Option<Instant>,
    pub socket: Option<Opener<'a>>,
    pub watch: Option<Watch<'a>>,
}
impl Default for Patience<'_> {
    fn default() -> Self {
        Self {
            times: TIMES,
            wait: WAIT,
            always: false,
            answer: None,
            end: None,
            socket: None,
            watch: None,
        }
    }
}
/// The options to ask for (RFC 2347). A server can grant a smaller block, or
/// know nothing of options, and then the blocks have 512 bytes.
#[derive(Clone, Copy)]
pub struct Terms<'a> {
    /// The bytes of a block (RFC 2348), from 8 to 65464.
    pub block: u16,
    /// How many seconds each side waits for a packet before it sends its last one
    /// again (RFC 2349).
    pub wait: u64,
    /// The size of the file that goes to the server (RFC 2349), which goes unsaid
    /// if no one knows it. It is 0 to ask for that of a file that comes.
    pub size: Option<u64>,
    /// Hears the size of the file that the server sends, if it says so.
    pub known: &'a dyn Fn(u64),
}
impl Terms<'_> {
    fn ask(&self, packet: &mut Vec<u8>) -> io::Result<()> {
        let values = [
            ("tsize", self.size),
            ("blksize", Some(self.block.into())),
            ("timeout", Some(self.wait)),
        ];
        for (name, value) in values {
            if let Some(value) = value {
                packet.extend(format!("{name}\0{value}\0").bytes());
            }
        }
        // A request fits into one packet of the plain protocol.
        if packet.len() > BLOCK {
            return Err(invalid());
        }
        Ok(())
    }
    /// Take the server's answer, and return the size of a block and the wait.
    fn agree(&self, answer: &[u8]) -> io::Result<(usize, Duration)> {
        let (mut block, mut wait) = (BLOCK, WAIT);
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
            } else if name.eq_ignore_ascii_case(b"timeout") {
                wait = Duration::from_secs(self.wait.max(1));
            }
        }
        Ok((block, wait))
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
struct Transfer<'a> {
    watch: Option<Watch<'a>>,
    socket: UdpSocket,
    addr: SocketAddr,
    locked: bool,
    /// The bytes of a block.
    block: usize,
    wait: Duration,
    /// How often a packet goes out, where that does not depend on the wait.
    times: Option<u32>,
    /// Whether the request has options, and then the server's answer to them.
    asks: bool,
    answer: Option<Vec<u8>>,
    /// When the answer, and then the whole transfer, has to be there.
    deadline: Option<Instant>,
}
impl<'a> Transfer<'a> {
    fn start(addr: SocketAddr, asks: bool, patience: Patience<'a>) -> io::Result<Self> {
        let timeout = Some(WAIT);
        let socket = if let Some(open) = patience.socket {
            let s = open(addr)?;
            s.set_read_timeout(timeout)?;
            s.set_write_timeout(timeout)?;
            s
        } else if addr.ip().is_loopback() {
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
            watch: patience.watch,
            socket,
            addr,
            locked: false,
            block: BLOCK,
            wait: patience.wait,
            times: patience.always.then_some(patience.times),
            asks,
            answer: None,
            deadline: patience.answer.into_iter().chain(patience.end).min(),
        })
    }
    fn begin(
        addresses: &[SocketAddr],
        packet: &[u8],
        (opcode, block): (u8, u16),
        terms: Option<Terms>,
        patience: Patience<'a>,
    ) -> io::Result<(Self, Vec<u8>)> {
        let mut last = io::Error::other("no address");
        // Only the original request may move between addresses.
        for (&addr, index) in addresses.iter().zip(0..patience.times) {
            let attempts = if index as usize + 1 == addresses.len() {
                patience.times - index
            } else {
                1
            };
            let mut t = match Self::start(addr, terms.is_some(), patience) {
                Ok(t) => t,
                Err(e) => {
                    last = e;
                    continue;
                }
            };
            match t.attempt(packet, opcode, block, attempts) {
                Ok(data) => {
                    t.deadline = patience.end;
                    if !patience.always {
                        t.wait = WAIT;
                    }
                    if let (Some(terms), Some(answer)) = (terms, &t.answer) {
                        (t.block, t.wait) = terms.agree(answer).inspect_err(|_| {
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
    fn see(&self, sent: bool, packet: &[u8], peer: SocketAddr) {
        if let Some(watch) = self.watch {
            watch(sent, packet, peer);
        }
    }
    /// Send a packet, and give the data of the one that follows it. A shorter wait
    /// means more attempts, so that a server has as long as ever.
    fn next(&mut self, packet: &[u8], opcode: u8, block: u16) -> io::Result<Vec<u8>> {
        let attempts = self.times.unwrap_or_else(|| {
            let attempts = (TIMES * WAIT).as_secs().div_ceil(self.wait.as_secs());
            TIMES.max(attempts as u32)
        });
        self.attempt(packet, opcode, block, attempts)
    }
    fn attempt(
        &mut self,
        packet: &[u8],
        opcode: u8,
        block: u16,
        attempts: u32,
    ) -> io::Result<Vec<u8>> {
        // An answer to options, or an error, can be longer than a small block.
        let mut buf = vec![0; 5 + self.block.max(BLOCK)];
        let mut sent = 0;
        let mut until = Instant::now();
        loop {
            let left = until.saturating_duration_since(Instant::now());
            if left.is_zero() {
                let left = self.deadline.map_or(self.wait, |end| {
                    end.saturating_duration_since(Instant::now()).min(self.wait)
                });
                if left.is_zero() || sent == attempts {
                    return Err(io::ErrorKind::TimedOut.into());
                }
                self.socket.send_to(packet, self.addr)?;
                self.see(true, packet, self.addr);
                sent += 1;
                until = Instant::now() + left;
                continue;
            }
            self.socket.set_read_timeout(Some(left))?;
            let (n, peer) = match self.socket.recv_from(&mut buf) {
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::WouldBlock
                            | io::ErrorKind::TimedOut
                            | io::ErrorKind::Interrupted
                    ) =>
                {
                    continue;
                }
                other => other?,
            };
            // RFC 1350 section 4: a packet from somewhere else gets an error,
            // and does not disturb the transfer. An error gets no answer.
            if peer.ip() != self.addr.ip() || self.locked && peer != self.addr {
                if !buf[..n].starts_with(&[0, 5]) {
                    let _ = self.socket.send_to(STRAY, peer);
                }
                continue;
            }
            let most = match buf[..2] {
                [0, 3] => self.block,
                _ => self.block.max(BLOCK),
            };
            if !(4..=4 + most).contains(&n) {
                return Err(invalid());
            }
            self.see(false, &buf[..n], peer);
            if buf[..2] == [0, 5] {
                let text = &buf[4..n];
                let end = text.iter().position(|&b| b == 0).unwrap_or(text.len());
                return Err(io::Error::other(Refused {
                    code: u16::from_be_bytes([buf[2], buf[3]]),
                    message: text[..end].to_vec(),
                }));
            }
            // The answer to the options comes instead of the first block.
            let answers = buf[..2] == [0, 6] && self.asks;
            if answers && self.answer.is_none() && !self.locked {
                self.addr = peer;
                self.locked = true;
                self.answer = Some(buf[2..n].to_vec());
                return Ok(Vec::new());
            }
            let repeats =
                buf[..2] == [0, opcode] && buf[2..4] == block.wrapping_sub(1).to_be_bytes();
            if answers && self.answer.is_some() || self.locked && repeats {
                // Repeat an ACK for duplicate DATA. Only a timeout retransmits DATA,
                // and it comes however often the server repeats itself.
                if opcode == 3 {
                    self.socket.send_to(packet, self.addr)?;
                }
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
    }
}
/// Read a file from a server.
pub fn get(
    addresses: &[SocketAddr],
    name: &[u8],
    binary: bool,
    mut output: impl Write,
    terms: Option<Terms>,
    patience: Patience,
) -> io::Result<()> {
    let mut first = request(false, name, binary)?;
    terms.map_or(Ok(()), |terms| terms.ask(&mut first))?;
    let (mut t, mut data) = Transfer::begin(addresses, &first, (3, 1), terms, patience)?;
    if t.answer.is_some() {
        data = t.next(&[0, 4, 0, 0], 3, 1)?;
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
        data = t.next(&packet, 3, block)?;
    }
}
/// Write a file to a server.
pub fn put(
    addresses: &[SocketAddr],
    name: &[u8],
    binary: bool,
    mut input: impl Read,
    terms: Option<Terms>,
    patience: Patience,
) -> io::Result<()> {
    let mut first = request(true, name, binary)?;
    terms.map_or(Ok(()), |terms| terms.ask(&mut first))?;
    let (mut t, _) = Transfer::begin(addresses, &first, (4, 0), terms, patience)?;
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
        t.next(&packet, 4, block)?;
        if n < t.block {
            return Ok(());
        }
        pending.drain(..n);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{cell::Cell, net::Ipv4Addr, thread};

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
    const UNSIZED: &[u8] = b"\0\x02f\0octet\0blksize\x001000\0timeout\x002\0";

    #[test]
    fn options_of_a_read() {
        let known = Cell::new(None);
        let terms = Terms {
            block: 1000,
            wait: 2,
            size: Some(0),
            known: &|n| known.set(Some(n)),
        };
        let file: Vec<u8> = (0..1200u32).map(|n| n as u8).collect();
        let read = |script| {
            let (address, server) = serve(script);
            let mut out = Vec::new();
            known.set(None);
            let result = get(
                &[address],
                b"f",
                true,
                &mut out,
                Some(terms),
                Patience::default(),
            );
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
        // Its answer and its errors are longer than a block, and an ACK is lost.
        let small = Terms { block: 8, ..terms };
        let request = b"\0\x01f\0octet\0tsize\x000\0blksize\x008\0timeout\x002\0";
        let answer = b"\0\x06tsize\x0010\0blksize\x008\0timeout\x002\0";
        for (last, want) in [
            (block(2, b"90"), Ok(())),
            (
                b"\0\x05\0\x02Access violation\0".into(),
                Err("Error code 2"),
            ),
        ] {
            let mut script = vec![
                (request.into(), answer.into()),
                (ack(0), answer.into()),
                (ack(0), block(1, b"12345678")),
                (ack(1), last),
            ];
            script.extend(want.is_ok().then(|| (ack(2), vec![])));
            let (address, server) = serve(script);
            let mut out = Vec::new();
            let got = get(
                &[address],
                b"f",
                true,
                &mut out,
                Some(small),
                Patience::default(),
            );
            server.join().unwrap();
            let got = got.map_err(|e| e.to_string());
            match want {
                Ok(()) => assert_eq!((got, &out[..]), (Ok(()), &b"1234567890"[..])),
                Err(text) => assert!(got.unwrap_err().starts_with(text)),
            }
        }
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
            size: Some(1200),
            known: &|_| (),
        };
        let unsized_terms = Terms {
            size: None,
            ..terms
        };
        let file = [b'w'; 1200];
        for (request, terms, answer, size) in [
            (WRITE, terms, &b"\0\x06blksize\x001000\0"[..], 1000),
            (WRITE, terms, b"\0\x04\0\0", 512),
            (UNSIZED, unsized_terms, b"\0\x06blksize\x001000\0", 1000),
        ] {
            let mut script = vec![(request.to_vec(), answer.to_vec())];
            for (i, part) in file.chunks(size).enumerate() {
                script.push((block(i as u8 + 1, part), ack(i as u8 + 1)));
            }
            let (address, server) = serve(script);
            put(
                &[address],
                b"f",
                true,
                &file[..],
                Some(terms),
                Patience::default(),
            )
            .unwrap();
            server.join().unwrap();
        }
    }
    /// The first block is lost, and the server repeats its answer more often than a
    /// packet goes out.
    #[test]
    fn a_lost_block_goes_out_again() {
        let server = UdpSocket::bind("127.0.0.1:0").unwrap();
        server.set_read_timeout(Some(WAIT)).unwrap();
        let address = server.local_addr().unwrap();
        let run = move || {
            let mut packet = [0; 600];
            let (_, client) = server.recv_from(&mut packet).unwrap();
            for _ in 0..40 {
                let answer = b"\0\x06timeout\x001\0";
                server.send_to(answer, client).unwrap();
            }
            for _ in 0..2 {
                let (n, _) = server.recv_from(&mut packet).unwrap();
                assert_eq!(packet[..n], block(1, b"w"));
            }
            server.send_to(&ack(1), client).unwrap();
        };
        let server = thread::spawn(run);
        let terms = Terms {
            block: 512,
            wait: 1,
            size: Some(1),
            known: &|_| (),
        };
        put(
            &[address],
            b"f",
            true,
            &b"w"[..],
            Some(terms),
            Patience::default(),
        )
        .unwrap();
        server.join().unwrap();
    }

    /// All that the server sends is there when the transfer starts. Who looks on sees no packet of
    /// another length than the protocol has.
    #[test]
    fn damaged_packets() {
        let joined = |packets: &[&[u8]]| -> Vec<u8> {
            let sized = |packet: &&[u8]| [&[packet.len() as u8], *packet].concat();
            packets.iter().flat_map(sized).collect()
        };
        let good = [
            joined(&[
                b"\0\x06tsize\x0015\0blksize\x008\0timeout\x002\0",
                b"\0\x03\0\x01a\r\nb\r\0\r\n",
                b"\0\x03\0\x01a\r\nb\r\0\r\n",
                b"\0\x03\0\x02the end",
            ]),
            joined(&[b"\0\x03\0\x01short\r"]),
            joined(&[b"\0\x05\0\x01File not found\0"]),
        ];
        let server = socket();
        let to = server.local_addr().unwrap();
        bu_damage::run("TFTP packets", 10_000, 1 << 16, &good, |bytes| {
            let open = |_| {
                let client = socket();
                let mut rest = bytes;
                while let Some((size, more)) = rest.split_first() {
                    let (packet, more) = more.split_at(more.len().min(usize::from(*size)));
                    server.send_to(packet, client.local_addr()?)?;
                    rest = more;
                }
                server.send_to(b"\0\x05\0\0the end\0", client.local_addr()?)?;
                Ok(client)
            };
            let terms = Terms {
                block: 16,
                wait: 2,
                size: Some(0),
                known: &|_| (),
            };
            let patience = Patience {
                end: Some(Instant::now() + WAIT),
                socket: Some(&open),
                watch: Some(&|_, packet, _| assert!(packet.len() >= 4, "{packet:?}")),
                ..Patience::default()
            };
            let result = get(&[to], b"f", false, io::sink(), Some(terms), patience);
            let late = |e: &io::Error| e.kind() == io::ErrorKind::TimedOut;
            assert!(!result.is_err_and(|e| late(&e)));
        });
    }

    fn socket() -> UdpSocket {
        let socket = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        socket.set_read_timeout(Some(WAIT)).unwrap();
        socket
    }
    fn packet(socket: &UdpSocket) -> (Vec<u8>, SocketAddr) {
        let mut buf = [0; 600];
        let (n, peer) = socket.recv_from(&mut buf).unwrap();
        (buf[..n].to_vec(), peer)
    }

    /// The request goes out as often as it may, and no answer comes by the end. A
    /// server that answers has as long as ever for the rest.
    #[test]
    fn a_silent_server_gets_little_time() {
        let server = socket();
        let to = server.local_addr().unwrap();
        let start = Instant::now();
        let patience = Patience {
            times: 2,
            wait: Duration::from_millis(80),
            answer: Some(start + Duration::from_secs(1)),
            ..Patience::default()
        };
        let error = get(&[to], b"f", true, io::sink(), None, patience).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        assert!(start.elapsed() >= Duration::from_millis(160));
        for _ in 0..2 {
            packet(&server);
        }
        let worker = thread::spawn(move || {
            let (_, client) = packet(&server);
            let first = [&[0, 3, 0, 1][..], &[b'a'; 512]].concat();
            server.send_to(&first, client).unwrap();
            assert_eq!(packet(&server).0, [0, 4, 0, 1]);
            thread::sleep(Duration::from_millis(600));
            server.send_to(b"\0\x03\0\x02end", client).unwrap();
            assert_eq!(packet(&server).0, [0, 4, 0, 2]);
        });
        let patience = Patience {
            times: 1,
            wait: Duration::from_millis(500),
            answer: Some(Instant::now() + Duration::from_millis(500)),
            ..Patience::default()
        };
        get(&[to], b"f", true, io::sink(), None, patience).unwrap();
        worker.join().unwrap();
    }

    /// The server falls silent after the first block.
    #[test]
    fn every_packet_can_go_out_as_often_as_the_request() {
        let server = socket();
        let to = server.local_addr().unwrap();
        let worker = thread::spawn(move || {
            let (_, client) = packet(&server);
            let first = [&[0, 3, 0, 1][..], &[b'a'; 512]].concat();
            server.send_to(&first, client).unwrap();
            for _ in 0..2 {
                assert_eq!(packet(&server).0, [0, 4, 0, 1]);
            }
            let wait = Some(Duration::from_millis(400));
            server.set_read_timeout(wait).unwrap();
            assert!(server.recv_from(&mut [0; 600]).is_err());
        });
        let patience = Patience {
            times: 2,
            wait: Duration::from_millis(80),
            always: true,
            ..Patience::default()
        };
        let error = get(&[to], b"f", true, io::sink(), None, patience).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::TimedOut);
        worker.join().unwrap();
    }

    /// Packets of any size from another port, in the middle of a transfer.
    fn disturb(client: SocketAddr) {
        let other = socket();
        for stray in [&b"\0\x03\0\x02wrong"[..], b"x", b"\0\x04\0\x01", &[9; 600]] {
            other.send_to(stray, client).unwrap();
            assert_eq!(packet(&other).0, STRAY);
        }
        other.send_to(b"\0\x05\0\0go away\0", client).unwrap();
    }

    #[test]
    fn a_download_goes_on_after_packets_from_elsewhere() {
        let server = socket();
        let to = server.local_addr().unwrap();
        let worker = thread::spawn(move || {
            let (_, client) = packet(&server);
            let transfer = socket();
            let first = [&[0, 3, 0, 1][..], &[b'a'; 512]].concat();
            transfer.send_to(&first, client).unwrap();
            assert_eq!(packet(&transfer).0, [0, 4, 0, 1]);
            disturb(client);
            // The client repeats its ACK for a block that it has.
            for _ in 0..7 {
                transfer.send_to(&first, client).unwrap();
                assert_eq!(packet(&transfer).0, [0, 4, 0, 1]);
            }
            transfer.send_to(b"\0\x03\0\x02end", client).unwrap();
            assert_eq!(packet(&transfer).0, [0, 4, 0, 2]);
        });
        let mut got = Vec::new();
        get(&[to], b"f", true, &mut got, None, Patience::default()).unwrap();
        worker.join().unwrap();
        assert_eq!(got, [&[b'a'; 512][..], b"end"].concat());
    }

    #[test]
    fn an_upload_goes_on_after_packets_from_elsewhere() {
        let server = socket();
        let to = server.local_addr().unwrap();
        let worker = thread::spawn(move || {
            let (_, client) = packet(&server);
            let transfer = socket();
            transfer.send_to(&[0, 4, 0, 0], client).unwrap();
            assert_eq!(packet(&transfer).0, b"\0\x03\0\x01data");
            disturb(client);
            transfer.send_to(&[0, 4, 0, 1], client).unwrap();
        });
        put(&[to], b"f", true, &b"data"[..], None, Patience::default()).unwrap();
        worker.join().unwrap();
    }
}
