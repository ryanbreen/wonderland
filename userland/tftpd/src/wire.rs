//! RFC 1350 packets with RFC 2347, 2348, and 2349 negotiation.
use super::{
    bound,
    map::{rename, Asked},
    Service, INFO, NOTICE,
};
use std::{
    ffi::OsString,
    fs::File,
    io::{self, Read, Write},
    net::{IpAddr, SocketAddr, UdpSocket},
    os::fd::AsFd,
    sync::atomic::{AtomicU8, Ordering},
    time::{Duration, Instant},
};

/// What another request can do to a transfer: it can take the place of one whose client has not
/// confirmed the port yet, or has been quiet for too long.
pub(super) const OPEN: u8 = 0;
const LIVE: u8 = 1;
pub(super) const QUIET: u8 = 2;
pub(super) const TAKEN: u8 = 3;

const ERROR: u8 = 5;
const DATA: u8 = 3;
const ACK: u8 = 4;
const OACK: u8 = 6;

/// Whether a packet asks for a transfer. Only that gets an answer: two servers
/// could otherwise send each other errors without end.
pub(super) fn asks(packet: &[u8]) -> bool {
    matches!(packet, [0, 1 | 2, ..])
}

/// Why a transfer ends early.
#[derive(Debug, PartialEq)]
pub(super) enum Stop {
    /// The client is gone, or knows already.
    Silent,
    /// The client gets this error of RFC 1350, with a text.
    Tell(u8, Vec<u8>),
}

impl Stop {
    pub fn tell(code: u8, text: &str) -> Self {
        Self::Tell(code, text.as_bytes().to_vec())
    }
}

/// A failure of the socket leaves nobody to tell.
fn silent(_: io::Error) -> Stop {
    Stop::Silent
}

/// A failure of the file.
fn storage(e: io::Error) -> Stop {
    let full = matches!(
        e.kind(),
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded
    );
    let code = if full { 3 } else { 0 };
    Stop::Tell(code, bu_diag::file_error(&e).into_bytes())
}

/// The options that --refuse can name.
pub(super) const OPTIONS: [&str; 6] = [
    "blksize", "blksize2", "tsize", "timeout", "utimeout", "rollover",
];

/// What the command line leaves to negotiate.
pub(super) struct Limits {
    pub refused: Vec<OsString>,
    pub largest: usize,
    pub wait: Duration,
}

struct Request<'a> {
    name: &'a [u8],
    write: bool,
    binary: bool,
    block: usize,
    timeout: Duration,
    /// The number of the block after 65535.
    rollover: u16,
    /// The answers, under the names as the client wrote them.
    options: Vec<(&'a [u8], Vec<u8>)>,
}

fn parse<'a>(packet: &'a [u8], limits: &Limits) -> Result<Request<'a>, Stop> {
    let bad = |text| Stop::tell(4, text);
    let refuse = || Stop::tell(8, "Unsupported option(s) requested");
    let [0, op @ (1 | 2), body @ ..] = packet else {
        return Err(bad("Illegal TFTP operation"));
    };
    if packet.len() > 512 {
        return Err(bad("Request too long"));
    }
    let Some(name) = body
        .split(|&x| x == 0)
        .next()
        .filter(|x| !x.is_empty() && x.len() < body.len() - 1)
    else {
        return Err(bad("Missing mode"));
    };
    let Some(body) = body.strip_suffix(b"\0") else {
        return Err(bad("Request not null-terminated"));
    };
    let mut fields = body[name.len() + 1..].split(|&x| x == 0);
    let mode = fields.next().unwrap_or_default();
    let binary = mode.eq_ignore_ascii_case(b"octet");
    if !binary && !mode.eq_ignore_ascii_case(b"netascii") {
        return Err(bad("Unknown mode"));
    }
    let mut req = Request {
        name,
        write: *op == 2,
        binary,
        block: 512,
        timeout: limits.wait,
        rollover: 0,
        options: Vec::new(),
    };
    while let (Some(key), Some(value)) = (fields.next(), fields.next()) {
        // RFC 2347: an option may appear once.
        if req.options.iter().any(|(k, _)| k.eq_ignore_ascii_case(key)) {
            return Err(refuse());
        }
        // An option that the server does not know, or a value that is no number, is left
        // out of the answer.
        let known = OPTIONS
            .iter()
            .find(|o| key.eq_ignore_ascii_case(o.as_bytes()));
        let Some(option) = known.filter(|o| !limits.refused.iter().any(|r| r == **o)) else {
            continue;
        };
        if value.is_empty() || !value.iter().all(u8::is_ascii_digit) {
            continue;
        }
        let number = std::str::from_utf8(value)
            .ok()
            .and_then(|s| s.parse::<u64>().ok());
        let number = number.ok_or_else(refuse)?;
        let answer = match *option {
            "blksize" | "blksize2" => {
                if number < 8 {
                    return Err(refuse());
                }
                let mut size =
                    usize::try_from(number).map_or(limits.largest, |n| n.min(limits.largest));
                if *option == "blksize2" {
                    size = 1 << size.ilog2();
                }
                req.block = size;
                size as u64
            }
            "timeout" | "utimeout" => {
                let wait = if *option == "timeout" {
                    Duration::from_secs(number)
                } else {
                    Duration::from_micros(number)
                };
                if wait < Duration::from_millis(10) || wait > Duration::from_secs(255) {
                    return Err(refuse());
                }
                // Decline the option rather than echoing a different interval.
                if wait > Duration::from_secs(5) {
                    continue;
                }
                req.timeout = wait;
                number
            }
            "tsize" => {
                // The length after a conversion is not known ahead.
                if !binary {
                    continue;
                }
                number
            }
            _ => {
                if number > 1 {
                    return Err(refuse());
                }
                req.rollover = number as u16;
                number
            }
        };
        req.options.push((key, answer.to_string().into_bytes()));
    }
    Ok(req)
}
impl Request<'_> {
    fn after(&self, block: u16) -> u16 {
        block.checked_add(1).unwrap_or(self.rollover)
    }

    fn oack(&self, length: u64) -> Vec<u8> {
        let mut reply = vec![0, OACK];
        for (key, value) in &self.options {
            reply.extend(*key);
            reply.push(0);
            if !self.write && key.eq_ignore_ascii_case(b"tsize") {
                reply.extend(length.to_string().as_bytes());
            } else {
                reply.extend(value);
            }
            reply.push(0);
        }
        reply
    }
}

struct Transfer<'a> {
    state: &'a AtomicU8,
    cancel: io::PipeReader,
    socket: UdpSocket,
    peer: SocketAddr,
    timeout: Duration,
}

fn error(socket: &UdpSocket, peer: SocketAddr, code: u8, text: &[u8]) {
    let _ = socket.send_to(&[&[0, ERROR, 0, code], text, b"\0"].concat(), peer);
}

impl Transfer<'_> {
    fn send(&self, packet: &[u8]) -> io::Result<()> {
        self.socket.send_to(packet, self.peer).map(|_| ())
    }

    // A duplicate DATA can only repeat its ACK. Neither duplicate packets
    // nor packets addressed to an unrelated TID extend the deadline.
    fn next(
        &self,
        packet: &[u8],
        op: u8,
        before: u16,
        block: u16,
        buf: &mut [u8],
    ) -> Result<usize, Stop> {
        self.send(packet).map_err(silent)?;
        let mut interval = self.timeout;
        let mut deadline = Instant::now() + interval;
        loop {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                // Six packets, with the wait doubled after each one.
                if interval >= self.timeout * 32 {
                    return Err(Stop::Silent);
                }
                self.send(packet).map_err(silent)?;
                if interval > self.timeout {
                    // Two packets had no answer. This changes nothing until the places run out.
                    let (old, new) = (Ordering::AcqRel, Ordering::Acquire);
                    let _ = self.state.compare_exchange(LIVE, QUIET, old, new);
                }
                interval *= 2;
                deadline = Instant::now() + interval;
                continue;
            }
            if self.state.load(Ordering::Acquire) != LIVE {
                let ready = bu_sys::terminal::poll_inputs(
                    &[self.socket.as_fd(), self.cancel.as_fd()],
                    left.as_millis() as i32 + 1,
                )
                .map_err(silent)?;
                if ready[1] {
                    return Err(Stop::Silent);
                }
                if !ready[0] {
                    continue;
                }
            }
            self.socket.set_read_timeout(Some(left)).map_err(silent)?;
            let (len, source) = match self.socket.recv_from(buf) {
                Ok(received) => received,
                Err(e)
                    if matches!(
                        e.kind(),
                        io::ErrorKind::TimedOut
                            | io::ErrorKind::WouldBlock
                            | io::ErrorKind::Interrupted
                    ) =>
                {
                    continue
                }
                Err(_) => return Err(Stop::Silent),
            };
            let failed = buf[..len].starts_with(&[0, ERROR]);
            if source != self.peer {
                // RFC 1350 section 5: nothing answers an ERROR.
                if !failed {
                    error(&self.socket, source, 5, b"Unknown transfer ID");
                }
                continue;
            }
            if failed {
                return Err(Stop::Silent);
            }
            if len < 4 || len == buf.len() || buf[..2] != [0, op] || (op == ACK && len != 4) {
                return Err(Stop::tell(4, "Illegal TFTP operation"));
            }
            let n = u16::from_be_bytes([buf[2], buf[3]]);
            if n == block {
                let old = self.state.load(Ordering::Acquire);
                let taken = old != LIVE
                    && self
                        .state
                        .compare_exchange(old, LIVE, Ordering::AcqRel, Ordering::Acquire)
                        .map_or(true, |old| old == TAKEN);
                return if taken { Err(Stop::Silent) } else { Ok(len) };
            }
            if n != before {
                return Err(Stop::tell(4, "Illegal TFTP operation"));
            }
            if op == DATA {
                self.send(packet).map_err(silent)?;
            }
        }
    }

    fn download(&self, req: &Request<'_>, mut file: File) -> Result<(), Stop> {
        // One guard byte distinguishes oversized datagrams from a full block.
        let mut ack = [0; 5];
        if !req.options.is_empty() {
            self.next(
                &req.oack(file.metadata().map_err(storage)?.len()),
                ACK,
                0,
                0,
                &mut ack,
            )?;
        }
        let mut buf = vec![0; req.block];
        let mut pending = Vec::new();
        let mut before = 0;
        let mut number = 1u16;
        loop {
            while pending.len() < req.block {
                let n = file.read(&mut buf).map_err(storage)?;
                if n == 0 {
                    break;
                }
                if req.binary {
                    pending.extend_from_slice(&buf[..n])
                } else {
                    pending.extend(bu_tftp::encode(&buf[..n]))
                }
            }
            let n = req.block.min(pending.len());
            let mut packet = vec![0, DATA];
            packet.extend(number.to_be_bytes());
            packet.extend(pending.drain(..n));
            self.next(&packet, ACK, before, number, &mut ack)?;
            if n < req.block {
                return Ok(());
            }
            (before, number) = (number, req.after(number));
        }
    }
    fn upload(&self, req: &Request<'_>, mut file: File) -> Result<(), Stop> {
        let mut ack = if req.options.is_empty() {
            vec![0, ACK, 0, 0]
        } else {
            req.oack(0)
        };
        let mut buf = vec![0; req.block + 5];
        let mut cr = false;
        let mut before = 0;
        let mut number = 1u16;
        let mut started = false;
        loop {
            let n = self.next(&ack, DATA, before, number, &mut buf)?;
            // A WRQ by itself must not truncate an existing file.
            if !started {
                file.set_len(0).map_err(storage)?;
                started = true;
            }
            let data = &buf[4..n];
            if req.binary {
                file.write_all(data)
            } else {
                file.write_all(&bu_tftp::decode(data, &mut cr))
            }
            .map_err(storage)?;
            ack.clear();
            ack.extend([0, ACK]);
            ack.extend(number.to_be_bytes());
            if data.len() < req.block {
                if cr {
                    file.write_all(b"\r").map_err(storage)?
                }
                file.flush().map_err(storage)?;
                return self.send(&ack).map_err(silent);
            }
            (before, number) = (number, req.after(number));
        }
    }
}

/// A socket for one transfer, from the range of --port-range if there is one.
fn bind(
    mut local: SocketAddr,
    peer: SocketAddr,
    ports: Option<(u16, u16)>,
) -> io::Result<UdpSocket> {
    // A listener from inetd can take IPv4 too.
    let both = matches!(peer.ip(), IpAddr::V6(ip) if ip.to_ipv4_mapped().is_some());
    let Some((low, high)) = ports else {
        local.set_port(0);
        return bound(local, both);
    };
    let mut result = Err(io::ErrorKind::AddrInUse.into());
    for port in low..=high {
        local.set_port(port);
        result = bound(local, both);
        if !matches!(&result, Err(e) if e.kind() == io::ErrorKind::AddrInUse) {
            break;
        }
    }
    result
}

/// The file for a request, whose name the rules may change.
fn file(service: &Service, peer: SocketAddr, req: &Request<'_>) -> Result<File, Stop> {
    let log = &service.log;
    let asked = Asked {
        write: req.write,
        from: peer.ip().to_canonical(),
    };
    let exists = |name: &[u8]| service.exports.open(name, false).is_ok();
    let tell = |what: &str, name: &[u8]| {
        if log.verbose > 2 {
            log.write(INFO, &[b"remap: ", what.as_bytes(), b": ", name].concat());
        }
    };
    let renamed;
    let name = if service.rules.is_empty() {
        req.name
    } else {
        renamed = rename(&service.rules, &asked, req.name, exists, tell)?;
        &renamed
    };
    if log.verbose > 0 {
        let what = if req.write { "WRQ" } else { "RRQ" };
        let from = format!("{what} from {} filename ", asked.from).into_bytes();
        let mut line = [&from, req.name].concat();
        if name != req.name {
            line = [&line, &b" remapped to "[..], name].concat();
        }
        log.write(NOTICE, &line);
    }
    service.exports.open(name, req.write)
}

pub(super) fn serve(
    service: &Service,
    mut local: SocketAddr,
    peer: SocketAddr,
    packet: &[u8],
    cancel: io::PipeReader,
    state: &AtomicU8,
) -> io::Result<()> {
    if local.ip().is_unspecified() && peer.ip().is_loopback() {
        local.set_ip(peer.ip());
    }
    let mut transfer = Transfer {
        state,
        cancel,
        socket: bind(local, peer, service.ports)?,
        peer,
        timeout: service.limits.wait,
    };
    let result = parse(packet, &service.limits).and_then(|req| {
        transfer.timeout = req.timeout;
        let file = file(service, peer, &req)?;
        if req.write {
            transfer.upload(&req, file)
        } else {
            transfer.download(&req, file)
        }
    });
    if let Err(Stop::Tell(code, text)) = result {
        if service.log.verbose > 1 {
            let mut line = format!("sending NAK ({code}, ").into_bytes();
            line.extend(&text);
            line.extend(format!(") to {}", peer.ip().to_canonical()).bytes());
            service.log.write(INFO, &line);
        }
        error(&transfer.socket, peer, code, &text);
    }
    Ok(())
}

#[cfg(test)]
fn limits() -> Limits {
    Limits {
        refused: vec!["utimeout".into()],
        largest: 1000,
        wait: Duration::from_secs(1),
    }
}

/// What in.tftpd of tftp-hpa 5.2 answered with -B 1000 -r utimeout.
#[test]
fn negotiation_as_the_original_has_it() {
    let limits = limits();
    let ask = |options: &str| {
        let packet = [&b"\0\x01a\0octet\0"[..], options.as_bytes()].concat();
        parse(&packet, &limits)
            .map(|req| req.oack(3000)[2..].to_vec())
            .ok()
    };
    for (options, answer) in [
        ("blksize\x001468\0", Some("blksize\x001000\0")),
        ("blksize2\x00600\0", Some("blksize2\x00512\0")),
        ("blksize\0abc\0TSize\x000\0", Some("TSize\x003000\0")),
        ("blksize\0", Some("")),
        (
            "utimeout\x0050000\0rollover\x001\0",
            Some("rollover\x001\0"),
        ),
        ("timeout\x000\0", None),
    ] {
        assert_eq!(
            ask(options).as_deref(),
            answer.map(str::as_bytes),
            "{options:?}"
        );
    }
}

/// Whatever bytes ask for a transfer, there is an answer to them, and its numbers are in their limits.
#[test]
fn any_request_is_taken_or_refused() {
    let limits = limits();
    let good = [
        &b"\0\x01a\0octet\0"[..],
        b"\0\x02a\0NetASCII\0blksize\x00512\0timeout\x002\0",
        b"\0\x01a\0octet\0blksize2\x001468\0tsize\x000\0rollover\x001\0",
        b"\0\x02a\0octet\0tsize\x0018446744073709551615\0timeout\x00255\0",
    ];
    bu_damage::run("TFTP requests", 50_000, 1 << 16, &good.map(<[u8]>::to_vec), |packet| {
        if let Ok(request) = parse(packet, &limits) {
            assert!(asks(packet) && (8..=1000).contains(&request.block));
            assert!(request.timeout <= Duration::from_secs(5));
            assert!(request.oack(u64::MAX).starts_with(&[0, OACK]));
        }
    });
}

#[test]
fn byte_names_and_bad_negotiation() {
    let limits = limits();
    let refused = |packet: &[u8]| matches!(parse(packet, &limits), Err(Stop::Tell(8, _)));
    assert_eq!(
        parse(b"\0\x01a\xff\0octet\0", &limits).unwrap().name,
        b"a\xff"
    );
    assert!(refused(b"\0\x02a\0octet\0blksize\x007\0"));
    assert!(refused(b"\0\x01a\0octet\0timeout\x001\0TIMEOUT\x002\0"));
}

#[test]
fn silent_peer_cannot_reserve_a_long_timeout() {
    let limits = limits();
    let req = parse(b"\0\x01data\0octet\0timeout\x00255\0", &limits).unwrap();
    assert!(req.timeout <= Duration::from_secs(5));
    assert!(req.options.is_empty());
}
