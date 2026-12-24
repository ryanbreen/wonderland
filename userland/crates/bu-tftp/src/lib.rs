//! RFC 1350. Stop-and-wait transfers use one block of storage.
//! No option request means a 512-byte DATA payload and a short final block.
#![forbid(unsafe_code)]
use std::{
    io::{self, Read, Write},
    net::{SocketAddr, UdpSocket},
    time::{Duration, Instant},
};
/// How long to wait for a packet before sending the last one again.
const WAIT: Duration = Duration::from_secs(5);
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
    /// When the whole transfer has to end.
    deadline: Option<Instant>,
}
impl Transfer {
    fn start(addr: SocketAddr, deadline: Option<Instant>) -> io::Result<Self> {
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
            deadline,
        })
    }
    fn begin(
        addresses: &[SocketAddr],
        packet: &[u8],
        opcode: u8,
        block: u16,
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
            let mut t = match Self::start(addr, deadline) {
                Ok(t) => t,
                Err(e) => {
                    last = e;
                    continue;
                }
            };
            match t.next(packet, opcode, block, attempts) {
                Ok(data) => return Ok((t, data)),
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
        for _ in 0..attempts {
            let start = Instant::now();
            let end = self.deadline.map_or(start + WAIT, |d| d.min(start + WAIT));
            if end <= start {
                break;
            }
            self.socket.send_to(packet, self.addr)?;
            if let Some(data) = self.answer(packet, opcode, block, end)? {
                return Ok(data);
            }
        }
        Err(io::ErrorKind::TimedOut.into())
    }
    /// The answer to a packet, or none by `end`.
    fn answer(
        &mut self,
        packet: &[u8],
        opcode: u8,
        block: u16,
        end: Instant,
    ) -> io::Result<Option<Vec<u8>>> {
        let mut buf = [0; 517];
        loop {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(None);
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
                    continue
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
            if !(4..=516).contains(&n) {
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
            if self.locked
                && buf[..2] == [0, opcode]
                && buf[2..4] == block.wrapping_sub(1).to_be_bytes()
            {
                // Repeat an ACK for duplicate DATA. Only a timeout retransmits DATA.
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
            return Ok(Some(buf[4..n].to_vec()));
        }
    }
}
/// Read a file from a server, by the deadline if there is one. A server can send
/// blocks without an end.
pub fn get(
    addresses: &[SocketAddr],
    name: &[u8],
    binary: bool,
    mut output: impl Write,
    deadline: Option<Instant>,
) -> io::Result<()> {
    let first = request(false, name, binary)?;
    let (mut t, mut data) = Transfer::begin(addresses, &first, 3, 1, deadline)?;
    let mut cr = false;
    let mut block = 1u16;
    loop {
        if binary {
            output.write_all(&data)?
        } else {
            output.write_all(&decode(&data, &mut cr))?
        }
        if data.len() < 512 {
            if cr {
                output.write_all(b"\r")?
            }
            output.flush()?
        }
        let mut packet = vec![0, 4];
        packet.extend(block.to_be_bytes());
        if data.len() < 512 {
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
    deadline: Option<Instant>,
) -> io::Result<()> {
    let first = request(true, name, binary)?;
    let (mut t, _) = Transfer::begin(addresses, &first, 4, 0, deadline)?;
    let mut block = 0u16;
    let mut pending = Vec::new();
    let mut buf = [0; 512];
    loop {
        while pending.len() < 512 {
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
        let n = pending.len().min(512);
        let mut packet = vec![0, 3];
        packet.extend(block.to_be_bytes());
        packet.extend(&pending[..n]);
        t.next(&packet, 4, block, 5)?;
        if n < 512 {
            return Ok(());
        }
        pending.drain(..n);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{net::Ipv4Addr, thread};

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
        get(&[to], b"f", true, &mut got, None).unwrap();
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
        put(&[to], b"f", true, &b"data"[..], None).unwrap();
        worker.join().unwrap();
    }
}
