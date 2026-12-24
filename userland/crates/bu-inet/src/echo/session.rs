//! A conversation of ping: requests of three kinds, their replies from any
//! host, and the errors that quote them (RFC 792 and RFC 950).
//!
//! A raw socket sees whole packets. An echo socket, which needs no privilege,
//! sees only replies, and Linux passes on most errors by its error queue.
use super::*;
use bu_sys::socket::set_bytes;

const LINUX: bool = cfg!(any(target_os = "linux", target_os = "breenix"));

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Echo,
    Timestamp,
    Mask,
}
impl Kind {
    /// The types of the request and of the reply.
    fn types(self) -> (u8, u8) {
        match self {
            Kind::Echo => (8, 0),
            Kind::Timestamp => (13, 14),
            Kind::Mask => (17, 18),
        }
    }
}

#[derive(Debug, PartialEq)]
pub enum What {
    /// The data that follow the identifier and the sequence number.
    Reply(Vec<u8>),
    Error {
        kind: u8,
        code: u8,
        /// The second word of the message.
        word: [u8; 4],
        /// The header of the request and the start of its message, where the
        /// system passes them on.
        quote: Option<Vec<u8>>,
    },
}

/// A reply to one of our requests, or an error about one.
pub struct Message {
    pub from: Ipv4Addr,
    pub seq: u16,
    pub ttl: Option<u8>,
    pub time: Option<SystemTime>,
    /// The options of the packet's own header.
    pub options: Vec<u8>,
    /// The length of the ICMP message.
    pub size: usize,
    /// Whether the checksum is right.
    pub intact: bool,
    pub what: What,
}

/// A quoted header as it was sent. See valid_error for macOS.
fn wire(quote: &[u8]) -> Vec<u8> {
    let mut quote = quote.to_vec();
    if cfg!(target_os = "macos") {
        quote[2..4].reverse();
    }
    quote
}

pub struct Session {
    socket: UdpSocket,
    kind: Kind,
    raw: bool,
    id: u16,
    buffer: Vec<u8>,
}

/// The identifier of a process's conversation of this number. The requests of
/// each one start with the same sequence number, so a late reply to an earlier
/// one must differ here. The odd step, 2^16 by the golden ratio, keeps them
/// apart from those of processes that started at the same time.
fn identifier(process: u32, number: usize) -> u16 {
    (process as u16).wrapping_add((number as u16).wrapping_mul(0x9e37))
}

impl Session {
    /// Open a socket that sends with these IP options. Only an echo can do
    /// without privilege. NUMBER counts the conversations of this process.
    pub fn new(kind: Kind, options: &[u8], number: usize) -> io::Result<Self> {
        // Elsewhere than on Linux, an echo socket shows the same packets.
        let raw = match kind {
            Kind::Echo if cfg!(target_os = "linux") => bu_sys::icmp::timestamp_socket(options).ok(),
            Kind::Echo => None,
            _ => Some(bu_sys::icmp::timestamp_socket(options)?),
        };
        let (socket, raw) = match raw {
            Some(socket) => (socket, true),
            None => {
                let (socket, raw) = bu_sys::icmp::open().map_err(refused)?;
                if !options.is_empty() {
                    // IP_OPTIONS of ip(7), and of ip(4) on BSD.
                    set_bytes(socket.as_fd(), 0, if LINUX { 4 } else { 1 }, options)?;
                }
                (socket, raw)
            }
        };
        let mut id = identifier(std::process::id(), number);
        if LINUX {
            // SO_TIMESTAMP, and for a socket that sees no header or error of
            // its own IP_RECVERR, IP_RECVTTL, and IP_RECVOPTS of ip(7).
            let queued: &[(i32, i32)] = &[(1, 29), (0, 11), (0, 12), (0, 6)];
            for &(level, option) in &queued[..if raw { 1 } else { 4 }] {
                match set_bytes(socket.as_fd(), level, option, &1i32.to_ne_bytes()) {
                    // ENOPROTOOPT: Breenix has no IP_RECVOPTS. Only a request
                    // with options of its own needs those of the reply.
                    Err(e)
                        if (level, option) == (0, 6)
                            && options.is_empty()
                            && e.raw_os_error() == Some(92) => {}
                    result => result?,
                }
            }
            if !raw {
                // The kernel chooses the identifier, by our wish if it can.
                for wanted in [id, 0] {
                    let address = SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, wanted);
                    if bu_sys::socket::set_local(socket.as_fd(), address.into()).is_ok() {
                        id = socket.local_addr()?.port();
                        break;
                    }
                }
            }
        } else {
            socket.set_nonblocking(true)?;
        }
        socket.set_broadcast(true)?;
        Ok(Self {
            socket,
            kind,
            raw,
            id,
            buffer: vec![0; 65535],
        })
    }

    /// The identifier that the requests carry.
    pub fn id(&self) -> u16 {
        self.id
    }
    pub fn socket(&self) -> &UdpSocket {
        &self.socket
    }

    /// Send a request with these data.
    pub fn send(&mut self, to: Ipv4Addr, seq: u16, data: &[u8]) -> io::Result<Sent> {
        let mut packet = vec![self.kind.types().0, 0, 0, 0];
        packet.extend(self.id.to_be_bytes());
        packet.extend(seq.to_be_bytes());
        packet.extend(data);
        let check = checksum(&packet);
        packet[2..4].copy_from_slice(&check.to_be_bytes());
        let sent = Sent::now();
        if self.socket.send_to(&packet, (to, 0))? != packet.len() {
            return Err(io::ErrorKind::WriteZero.into());
        }
        if LINUX && !self.raw {
            self.id = self.socket.local_addr()?.port();
        }
        Ok(sent)
    }

    /// The message in a packet, if it is for us. HEADER says whether an IP
    /// header comes first.
    fn decode(&self, from: Ipv4Addr, packet: &[u8]) -> Option<Message> {
        let headed = packet.first().is_some_and(|v| v >> 4 == 4);
        let (icmp, options, ttl) = if headed {
            let icmp = ipv4_body(packet, 1)?;
            let header = usize::from(packet[0] & 15) * 4;
            (icmp, packet[20..header].to_vec(), Some(packet[8]))
        } else {
            (packet, Vec::new(), None)
        };
        if icmp.len() < 8 {
            return None;
        }
        let (asked, answered) = self.kind.types();
        let (seq, what, intact) = match icmp[0] {
            kind if kind == answered => (
                (word(icmp, 4) == self.id).then(|| word(icmp, 6))?,
                What::Reply(icmp[8..].to_vec()),
                checksum(icmp) == 0,
            ),
            // The original shows no errors for the other two kinds.
            3 | 4 | 5 | 11 | 12 if self.kind == Kind::Echo && valid_error(icmp) => {
                let request = ipv4_body(&icmp[8..], 1).filter(|r| r.len() >= 8)?;
                if request[..2] != [asked, 0] || word(request, 4) != self.id {
                    return None;
                }
                let end = icmp.len() - request.len() + 8;
                let what = What::Error {
                    kind: icmp[0],
                    code: icmp[1],
                    word: icmp[4..8].try_into().ok()?,
                    quote: Some(wire(&icmp[8..end])),
                };
                (word(request, 6), what, true)
            }
            _ => return None,
        };
        Some(Message {
            from,
            seq,
            ttl,
            time: None,
            options,
            size: icmp.len(),
            intact,
            what,
        })
    }

    #[cfg(any(target_os = "macos", target_os = "freebsd"))]
    fn read(&mut self) -> io::Result<Option<Message>> {
        let (n, source) = self.socket.recv_from(&mut self.buffer)?;
        let SocketAddr::V4(from) = source else {
            return Ok(None);
        };
        Ok(self.decode(*from.ip(), &self.buffer[..n]))
    }

    /// The next message for us, or nothing at the end of the time.
    pub fn receive(&mut self, until: Instant) -> io::Result<Option<Message>> {
        loop {
            let Some(left) = until.checked_duration_since(Instant::now()) else {
                return Ok(None);
            };
            if !bu_sys::screen::poll_input(Some(self.socket.as_fd()), left)? {
                return Ok(None);
            }
            match self.read() {
                Ok(None) => continue,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => continue,
                result => return result,
            }
        }
    }
}

#[cfg(any(target_os = "linux", target_os = "breenix"))]
impl Session {
    fn read(&mut self) -> io::Result<Option<Message>> {
        use super::queue::controls;
        use bu_sys::icmp::queue;
        if !self.raw {
            match queue::receive(&self.socket, &mut self.buffer, true) {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {}
                Err(e) => return Err(e),
                Ok(msg) => {
                    // The quote comes without its header.
                    let meta = controls(&msg.control)?;
                    let data = &self.buffer[..msg.size];
                    let Some((from, kind, code)) = meta.error else {
                        return Ok(None);
                    };
                    if data.len() < 8 || data[..2] != [8, 0] || word(data, 4) != self.id {
                        return Ok(None);
                    }
                    return Ok(Some(Message {
                        from,
                        seq: word(data, 6),
                        ttl: meta.ttl,
                        time: meta.time,
                        options: Vec::new(),
                        size: data.len() + 28,
                        intact: true,
                        what: What::Error {
                            kind,
                            code,
                            // The kernel gives the pointer of a "Parameter
                            // problem", the first byte of the word.
                            word: [meta.info as u8, 0, 0, 0],
                            quote: None,
                        },
                    }));
                }
            }
        }
        let msg = queue::receive(&self.socket, &mut self.buffer, false)?;
        let meta = controls(&msg.control)?;
        let Some(mut message) = self.decode(*msg.from.ip(), &self.buffer[..msg.size]) else {
            return Ok(None);
        };
        message.time = meta.time;
        message.ttl = message.ttl.or(meta.ttl);
        if !self.raw {
            message.options = meta.options;
        }
        Ok(Some(message))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session() -> Session {
        Session {
            socket: UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap(),
            kind: Kind::Echo,
            raw: true,
            id: 0x0102,
            buffer: Vec::new(),
        }
    }
    /// A packet with options that carries this message.
    fn packet(options: &[u8], icmp: &[u8]) -> Vec<u8> {
        let mut p = vec![0; 20];
        p[0] = 0x45 + options.len() as u8 / 4;
        p[8] = 63;
        p[9] = 1;
        p.extend(options);
        p.extend(icmp);
        let at = p.len() - icmp.len();
        let check = checksum(&p[at..]);
        p[at + 2..at + 4].copy_from_slice(&check.to_be_bytes());
        p
    }

    #[test]
    fn a_reply_to_an_earlier_conversation_is_not_for_this_one() {
        let mut s = session();
        let from = Ipv4Addr::new(192, 0, 2, 9);
        s.id = identifier(0x0001_0102, 0);
        let late = packet(&[], &[0, 0, 0, 0, 1, 2, 0, 0]);
        assert!(s.decode(from, &late).is_some());
        for number in 1..=u16::MAX.into() {
            s.id = identifier(0x0001_0102, number);
            assert!(s.decode(from, &late).is_none(), "{number}");
        }
    }

    #[test]
    fn replies_come_from_any_host_with_their_options() {
        let s = session();
        let from = Ipv4Addr::new(192, 0, 2, 9);
        let mut p = packet(&[1, 7, 3, 4, 0, 0, 0, 0], &[0, 0, 0, 0, 1, 2, 0, 5, 9]);
        let m = s.decode(from, &p).unwrap();
        assert_eq!(
            (m.from, m.seq, m.ttl, m.size, m.intact),
            (from, 5, Some(63), 9, true)
        );
        assert_eq!(m.options, [1, 7, 3, 4, 0, 0, 0, 0]);
        assert_eq!(m.what, What::Reply(vec![9]));
        *p.last_mut().unwrap() ^= 1;
        assert!(!s.decode(from, &p).unwrap().intact);
        assert!(s.decode(from, &p[..32]).is_none());
        let other = packet(&[], &[0, 0, 0, 0, 1, 3, 0, 5]);
        assert!(s.decode(from, &other).is_none());
    }

    #[test]
    fn errors_quote_our_own_requests() {
        let s = session();
        let request = packet(&[1, 1, 1, 0], &[8, 0, 0, 0, 1, 2, 0, 7, 1, 2, 3]);
        let mut error = vec![12, 0, 0, 0, 20, 0, 0, 0];
        error.extend(&request);
        // A length whose two bytes are the same reads alike in either order.
        error[10..12].copy_from_slice(&[1, 1]);
        let m = s.decode(Ipv4Addr::LOCALHOST, &packet(&[], &error)).unwrap();
        assert_eq!((m.seq, m.size), (7, 8 + 24 + 11));
        let What::Error {
            kind, word, quote, ..
        } = m.what
        else {
            panic!("not an error");
        };
        assert_eq!((kind, word), (12, [20, 0, 0, 0]));
        assert_eq!(quote.unwrap(), error[8..40]);
        // The quote of another program's request.
        error[8 + 24 + 5] = 3;
        assert!(s
            .decode(Ipv4Addr::LOCALHOST, &packet(&[], &error))
            .is_none());
        assert!(s
            .decode(Ipv4Addr::LOCALHOST, &packet(&[], &error[..20]))
            .is_none());
    }
}
