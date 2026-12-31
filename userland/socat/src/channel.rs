//! The two ends of a transfer: where each reads and writes, what happens to
//! the data on the way, and how each hears that the other has finished.
use super::{
    any::Sieve, log::*, options::Options, readline::{Other, Typing}, secure::Secure, socket::Guard,
};
use bu_inet::Cidr;
use bu_sys::{
    any_socket::{self, Place},
    posix_ipc::Queue,
};
use std::{
    cell::RefCell,
    fs::File,
    io::{self, IsTerminal, Read, Write},
    net::{IpAddr, Shutdown, SocketAddr, TcpStream, UdpSocket},
    os::{
        fd::{AsFd, BorrowedFd, OwnedFd},
        unix::{fs::FileTypeExt, net::UnixDatagram},
    },
    rc::Rc,
    time::Duration,
};

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Peer {
    Udp(SocketAddr),
    /// The path of a UNIX socket.
    Unix(super::socket::Local),
    Any(Place),
}
pub(super) enum Datagram {
    Udp(UdpSocket),
    Unix(UnixDatagram),
    /// A raw socket, whose packets come with their header under IPv4.
    Raw(UdpSocket),
    /// A socket of another family, and whether a VLAN tag goes back into the packet.
    Any { fd: OwnedFd, tagged: bool },
}
/// Take the header of IPv4 (RFC 791, section 3.1) out of a packet.
pub(super) fn beheaded(buf: &mut [u8], size: usize) -> usize {
    let head = buf.first().map_or(0, |b| usize::from(b & 15) * 4);
    let head = head.clamp(20, 60).min(size);
    buf.copy_within(head..size, 0);
    size - head
}
/// Put a VLAN tag behind the two addresses of a frame.
fn tag(buf: &mut [u8], size: usize, tag: [u8; 4]) -> usize {
    if size < 12 || size + 4 > buf.len() {
        return size;
    }
    buf.copy_within(12..size, 16);
    buf[12..16].copy_from_slice(&tag);
    size + 4
}
impl Datagram {
    pub fn fd(&self) -> BorrowedFd<'_> {
        match self {
            Self::Udp(s) => s.as_fd(),
            Self::Unix(s) => s.as_fd(),
            Self::Raw(s) => s.as_fd(),
            Self::Any { fd, .. } => fd.as_fd(),
        }
    }
    pub fn receive(&self, buf: &mut [u8]) -> io::Result<(usize, Option<Peer>)> {
        match self {
            Self::Udp(s) => s.recv_from(buf).map(|(n, from)| (n, Some(Peer::Udp(from)))),
            Self::Unix(s) => s
                .recv_from(buf)
                .map(|(n, from)| (n, super::socket::Local::of(&from).map(Peer::Unix))),
            Self::Raw(s) => {
                // The room is for the data, and the header of IPv4 comes ahead of them.
                let mut whole = vec![0; buf.len() + 60];
                let (size, from) = s.recv_from(&mut whole)?;
                let size = if from.is_ipv4() { beheaded(&mut whole, size) } else { size };
                let size = size.min(buf.len());
                buf[..size].copy_from_slice(&whole[..size]);
                Ok((size, Some(Peer::Udp(from))))
            }
            Self::Any { fd, tagged } => {
                let (size, from, vlan) = any_socket::receive(fd.as_fd(), buf)?;
                let size = match vlan.filter(|_| *tagged) {
                    Some(vlan) => tag(buf, size, vlan),
                    None => size,
                };
                Ok((size, Some(Peer::Any(from))))
            }
        }
    }
    fn send(&self, data: &[u8], to: Option<&Peer>) -> io::Result<usize> {
        match (self, to) {
            (Self::Udp(s) | Self::Raw(s), Some(Peer::Udp(to))) => s.send_to(data, to),
            (Self::Udp(s) | Self::Raw(s), _) => s.send(data),
            (Self::Any { fd, .. }, Some(Peer::Any(to))) => {
                any_socket::send(fd.as_fd(), data, Some(to))
            }
            (Self::Any { fd, .. }, _) => any_socket::send(fd.as_fd(), data, None),
            (Self::Unix(s), Some(Peer::Unix(to))) => s.send_to_addr(data, &to.address()?),
            (Self::Unix(s), _) => s.send(data),
        }
    }
}

/// The peers whose packets count.
#[derive(Clone, Debug)]
pub(super) enum Filter {
    Any,
    Only(SocketAddr),
    Guard(Guard),
    Place(Place),
    Sieve(Sieve),
    /// Everyone's but this machine's own, on an interface.
    Arriving,
}
/// Whether ADDRESS is in RANGE. An IPv6 socket shows an IPv4 peer as a mapped
/// address, which counts as the IPv4 one.
pub(super) fn within(range: Cidr, address: IpAddr) -> bool {
    Cidr::new(address.to_canonical(), range.prefix_len())
        .is_some_and(|peer| peer.network() == range.network())
}

pub(super) enum Way {
    Stream(File),
    Packets {
        socket: Rc<Datagram>,
        to: Option<Peer>,
        from: Filter,
    },
    /// TLS, with its socket to wait for.
    Secure(OwnedFd, Rc<RefCell<Secure>>),
    /// A message queue, and the priority of what goes there.
    Queue(Rc<Queue>, u32),
    /// A terminal where someone types lines.
    Typed(File, Rc<RefCell<Typing>>),
}
impl Way {
    pub fn fd(&self) -> BorrowedFd<'_> {
        match self {
            Self::Stream(file) => file.as_fd(),
            Self::Packets { socket, .. } => socket.fd(),
            Self::Secure(socket, _) => socket.as_fd(),
            Self::Queue(queue, _) => queue.as_fd(),
            Self::Typed(file, _) => file.as_fd(),
        }
    }
    /// End TLS as `Secure::end` does, also on an endpoint that is only read.
    pub fn leave(&self, ordinary: bool) {
        if let Self::Secure(_, own) = self {
            own.borrow_mut().hang_up(ordinary);
        }
    }
    /// Do what is left after that.
    pub fn linger(&self) {
        if let Self::Secure(_, own) = self {
            own.borrow_mut().linger();
        }
    }
    /// Whether both are one connection with TLS.
    fn is_same(&self, other: &Self) -> bool {
        matches!((self, other), (Self::Secure(_, a), Self::Secure(_, b)) if Rc::ptr_eq(a, b))
    }
}

/// How one side ends its lines, and the other takes them.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Line {
    Nl,
    Cr,
    CrNl,
}
impl Line {
    fn of(o: &Options) -> Self {
        o.order()
            .filter_map(|name| match name {
                "cr" => Some(Self::Cr),
                "crnl" => Some(Self::CrNl),
                _ => None,
            })
            .last()
            .unwrap_or(Self::Nl)
    }
    /// DATA with the line ends of TO in place of the ones of SELF.
    pub fn convert(self, to: Self, data: &[u8]) -> Vec<u8> {
        if self == to && self != Self::CrNl {
            return data.to_vec();
        }
        let end: &[u8] = match to {
            Self::Nl => b"\n",
            Self::Cr => b"\r",
            Self::CrNl => b"\r\n",
        };
        let mark = if self == Self::Cr { b'\r' } else { b'\n' };
        let mut out = Vec::with_capacity(data.len());
        for &b in data {
            if b == mark {
                out.extend(end);
            } else if b != b'\r' || self != Self::CrNl {
                out.push(b);
            }
        }
        out
    }
}

pub(super) struct Reader {
    pub way: Way,
    pub line: Line,
    /// Wait for more at the end of the data.
    pub follow: bool,
    pub escape: Option<u8>,
    pub left: Option<u64>,
    pub null_eof: bool,
    /// A packet that came before the transfer.
    pub first: Option<Vec<u8>>,
    /// That packet is all there is.
    pub once: bool,
    /// How much of the last message readbytes did not let through.
    pub dropped: usize,
    terminal: bool,
}
pub(super) enum Input {
    Data(usize),
    End,
    /// Nothing for this transfer.
    Nothing,
    /// A packet that an option turns away: who sent it, and the option.
    Refused(String, &'static str),
}
impl Reader {
    pub fn new(way: Way) -> Self {
        let terminal = matches!(&way, Way::Stream(file) if file.is_terminal());
        Self {
            way,
            terminal,
            line: Line::Nl,
            follow: false,
            escape: None,
            left: None,
            null_eof: false,
            first: None,
            once: false,
            dropped: 0,
        }
    }
    pub fn apply(&mut self, o: &Options) -> Result<()> {
        self.line = Line::of(o);
        self.follow = o.on("ignoreeof");
        self.null_eof = o.on("null-eof");
        self.left = o.number("readbytes").filter(|&n| n > 0).map(|n| n as u64);
        self.escape = match o.number("escape") {
            Some(n) => Some(u8::try_from(n).map_err(|_| fail("escape character out of range"))?),
            None => None,
        };
        Ok(())
    }
    /// Read once into BUF. The data ends at the escape character, and with
    /// readbytes at that many bytes.
    pub fn read(&mut self, buf: &mut [u8]) -> io::Result<Input> {
        let most = self
            .left
            .map_or(buf.len(), |n| n.min(buf.len() as u64) as usize);
        if most == 0 {
            return Ok(Input::End);
        }
        let (whole, buf) = match &self.way {
            // A block has to have room for the longest message of the queue, whatever is still
            // wanted. The system refuses a smaller one, and the message stays in the queue.
            Way::Queue(queue, _) if self.first.is_none() && !self.once => {
                (Some(queue.receive(buf)?), &mut buf[..most])
            }
            _ => (None, &mut buf[..most]),
        };
        let mut n = match &mut self.way {
            _ if self.first.is_some() => {
                let packet = self.first.take().unwrap_or_default();
                let n = packet.len().min(buf.len());
                buf[..n].copy_from_slice(&packet[..n]);
                if let Way::Queue(..) = self.way {
                    self.dropped = packet.len() - n;
                }
                if n == 0 {
                    return Ok(Input::Nothing);
                }
                n
            }
            _ if self.once => 0,
            Way::Stream(file) => match file.read(buf) {
                // EIO: the other side of a terminal has closed. Anywhere else
                // it is a real failure.
                Err(e) if self.terminal && e.raw_os_error() == Some(5) => 0,
                result => result?,
            },
            Way::Secure(_, own) => own.borrow_mut().read(buf)?,
            // An empty message is the end.
            Way::Queue(..) => {
                let size = whole.unwrap_or(0);
                self.dropped = size.saturating_sub(most);
                size.min(most)
            }
            Way::Typed(_, own) => own.borrow_mut().read(buf)?,
            Way::Packets { socket, from, .. } => {
                let (n, peer) = socket.receive(buf)?;
                match (from, &peer) {
                    (Filter::Any, _) => {}
                    (Filter::Only(a), Some(Peer::Udp(b))) if a == b => {}
                    (Filter::Guard(guard), Some(Peer::Udp(peer))) => {
                        if let Some(option) = guard.refusal(*peer) {
                            return Ok(Input::Refused(super::socket::shown(*peer), option));
                        }
                    }
                    (Filter::Place(a), Some(Peer::Any(b))) if a == b => {}
                    (Filter::Arriving, Some(Peer::Any(from))) if !super::any::is_outgoing(from) => {
                    }
                    (Filter::Sieve(sieve), Some(Peer::Any(peer))) => {
                        if let Some(option) = sieve.refusal(peer) {
                            return Ok(Input::Refused(super::any::shown(peer), option));
                        }
                    }
                    _ => return Ok(Input::Nothing),
                }
                if n == 0 && !self.null_eof {
                    return Ok(Input::Nothing);
                }
                n
            }
        };
        if n == 0 {
            return Ok(Input::End);
        }
        if let Some(at) = self
            .escape
            .and_then(|c| buf[..n].iter().position(|&b| b == c))
        {
            // The next read ends the data.
            self.left = Some(0);
            n = at;
        } else if let Some(left) = &mut self.left {
            *left -= n as u64;
        }
        Ok(if n == 0 { Input::End } else { Input::Data(n) })
    }
    /// Do what `Typing::look` does.
    pub fn look(&self) -> Option<Duration> {
        match &self.way {
            Way::Typed(_, own) => own.borrow_mut().look(),
            _ => None,
        }
    }
    /// Let whoever types here hear what OTHER says.
    pub fn watch(&self, other: Option<&Self>) {
        if let Way::Typed(_, own) = &self.way {
            own.borrow_mut().watch(other.and_then(|other| {
                Some(Other {
                    fd: other.way.fd().try_clone_to_owned().ok()?,
                    is_ready: other.ready(),
                })
            }));
        }
    }
    /// Whether what the other side says decides how this is read.
    pub fn listens(&self) -> bool {
        matches!(&self.way, Way::Typed(_, own) if own.borrow().hides())
    }
    /// Whether the next read needs no input.
    pub fn ready(&self) -> bool {
        let more = match &self.way {
            Way::Secure(_, own) => own.borrow().is_ready(),
            Way::Typed(_, own) => own.borrow_mut().is_ready(),
            _ => false,
        };
        more || self.first.is_some() || self.once || self.left == Some(0)
    }
}

/// What tells the reader of an endpoint that the data has ended.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Shut {
    Nothing,
    /// Shut down the sending side of a socket.
    Down,
    /// Close the descriptor, and the standard one it is a copy of.
    Close(Option<i32>),
    /// Send an empty packet.
    Null,
}
pub(super) struct Writer {
    /// Nothing once it has closed.
    pub way: Option<Way>,
    pub line: Line,
    pub shut: Shut,
    /// The most that one write takes without holding up the other way, once
    /// poll(2) has said that there is room. None never has to wait.
    pub chunk: Option<usize>,
    /// The program that only takes this data.
    pub program: Option<i32>,
    /// An empty message for the end still has to go into a queue.
    last: bool,
}
impl Writer {
    pub fn new(way: Way, shut: Shut) -> Self {
        let chunk = match &way {
            Way::Stream(file) => {
                let linux = cfg!(any(target_os = "linux", target_os = "breenix"));
                match file.metadata().map(|m| m.file_type()) {
                    Ok(kind) if kind.is_file() => None,
                    // PIPE_BUF, and the low-water mark of a socket.
                    Ok(kind) if kind.is_fifo() && !linux => Some(512),
                    _ if !linux => Some(2048),
                    _ => Some(4096),
                }
            }
            Way::Packets { .. } | Way::Secure(..) | Way::Queue(..) => Some(usize::MAX),
            Way::Typed(..) => Some(512),
        };
        Self {
            way: Some(way),
            line: Line::Nl,
            shut,
            chunk,
            program: None,
            last: false,
        }
    }
    pub fn apply(&mut self, o: &Options) {
        self.line = Line::of(o);
        for name in o.order() {
            self.shut = match name {
                "shut-none" => Shut::Nothing,
                "shut-down" => Shut::Down,
                "shut-close" => Shut::Close(None),
                "shut-null" => Shut::Null,
                _ => continue,
            };
        }
    }
    /// Whether something still has to go out that the other side does not have to give again.
    pub fn is_waiting(&self) -> bool {
        self.last || matches!(&self.way, Some(Way::Secure(_, own)) if own.borrow().is_waiting())
    }
    /// Whether READER reads what this writes to, as only TLS has to know.
    pub fn is_read_by(&self, reader: &Reader) -> bool {
        self.way.as_ref().is_some_and(|way| way.is_same(&reader.way))
    }
    /// Do what `Secure::tend` does.
    pub fn tend(&self, alone: bool) -> Option<Duration> {
        match &self.way {
            Some(Way::Secure(_, own)) => own.borrow_mut().tend(alone),
            _ => None,
        }
    }
    pub fn attend(&self) -> io::Result<()> {
        match &self.way {
            Some(Way::Secure(_, own)) => own.borrow_mut().attend(),
            _ => Ok(()),
        }
    }
    pub fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        match &mut self.way {
            Some(Way::Secure(_, own)) => own.borrow_mut().write(data),
            Some(Way::Stream(file)) => {
                file.write(&data[..data.len().min(self.chunk.unwrap_or(usize::MAX))])
            }
            Some(Way::Packets { socket, to, .. }) => {
                socket.send(data, to.as_ref())?;
                Ok(data.len())
            }
            Some(Way::Queue(queue, priority)) => {
                queue.send(data, *priority)?;
                self.last = false;
                Ok(data.len())
            }
            Some(Way::Typed(file, own)) => {
                own.borrow_mut().hear();
                let size = file.write(&data[..data.len().min(512)])?;
                own.borrow_mut().show(&data[..size]);
                Ok(size)
            }
            None => Err(io::ErrorKind::BrokenPipe.into()),
        }
    }

    /// End a connection in both directions before it closes. A peer then
    /// sees the end of the data where a close alone could reset it.
    pub fn hang_up(&self) {
        if let (Shut::Down, Some(way)) = (self.shut, &self.way) {
            if matches!(way, Way::Secure(_, own) if own.borrow_mut().is_over_datagrams()) {
                return;
            }
            if let Ok(copy) = way.fd().try_clone_to_owned() {
                let _ = TcpStream::from(copy).shutdown(Shutdown::Both);
            }
        }
    }
    /// The data has ended, in an ORDINARY way or where someone may have cut the rest off.
    pub fn finish(&mut self, ordinary: bool) {
        if let Some(Way::Secure(_, own)) = &self.way {
            // An option can keep the end back until the transfer is over, but nothing makes a cut
            // look whole.
            if !ordinary || matches!(self.shut, Shut::Down | Shut::Close(_)) {
                own.borrow_mut().end(ordinary);
            }
            return;
        }
        match self.shut {
            Shut::Nothing => {}
            Shut::Down => {
                // Std's shutdown works on any socket. A peer that has gone
                // needs no word.
                if let Some(copy) = self
                    .way
                    .as_ref()
                    .and_then(|w| w.fd().try_clone_to_owned().ok())
                {
                    let _ = TcpStream::from(copy).shutdown(Shutdown::Write);
                }
            }
            Shut::Close(standard) => {
                self.way = None;
                if let Some(fd) = standard {
                    bu_sys::shell::close(fd);
                }
            }
            Shut::Null => {
                if let Some(Way::Packets { socket, to, .. }) = &self.way {
                    let _ = socket.send(b"", to.as_ref());
                } else if let Some(Way::Queue(..)) = &self.way {
                    // It waits for room as the data did, and goes out once.
                    (self.last, self.shut) = (true, Shut::Nothing);
                } else if let Some(copy) = self
                    .way
                    .as_ref()
                    .and_then(|w| w.fd().try_clone_to_owned().ok())
                {
                    let _ = UdpSocket::from(copy).send(b"");
                }
            }
        }
    }
}

#[derive(Default)]
pub(super) struct End {
    pub reader: Option<Reader>,
    pub writer: Option<Writer>,
    /// Descriptors that only have to stay open, such as the terminal side of
    /// a PTY, whose master would otherwise report an end.
    pub keep: Vec<File>,
}
impl End {
    /// An endpoint that reads one descriptor and writes the other.
    pub fn halves(input: OwnedFd, output: OwnedFd, shut: Shut, way: super::address::Use) -> Self {
        let mut end = Self::default();
        if way.reading {
            end.reader = Some(Reader::new(Way::Stream(input.into())));
        }
        if way.writing {
            end.writer = Some(Writer::new(Way::Stream(output.into()), shut));
        }
        end
    }
    /// An endpoint that reads and writes one descriptor.
    pub fn both(fd: OwnedFd, shut: Shut, way: super::address::Use) -> io::Result<Self> {
        Ok(Self::halves(fd.try_clone()?, fd, shut, way))
    }
    /// An endpoint with TLS.
    pub fn secure(mut own: Secure, way: super::address::Use) -> io::Result<Self> {
        let (one, two) = (own.socket()?, own.socket()?);
        let own = Rc::new(RefCell::new(own));
        let mut end = Self::default();
        if way.reading {
            end.reader = Some(Reader::new(Way::Secure(one, Rc::clone(&own))));
        }
        if way.writing {
            end.writer = Some(Writer::new(Way::Secure(two, own), Shut::Down));
        }
        Ok(end)
    }
    /// Take the writing half of another endpoint.
    pub fn join(&mut self, other: Self) {
        self.writer = other.writer;
        self.keep.extend(other.keep);
    }
}

#[cfg(test)]
mod tests {
    use super::{beheaded, tag, within, Line};
    use bu_inet::Cidr;

    // The bytes that socat 1.8.0.3 writes for these.
    #[test]
    fn line_ends_convert_both_ways() {
        assert_eq!(Line::Nl.convert(Line::CrNl, b"a\nb"), b"a\r\nb");
        assert_eq!(Line::CrNl.convert(Line::Nl, b"a\r\nb\rc\n"), b"a\nbc\n");
        assert_eq!(Line::Nl.convert(Line::Cr, b"a\nb\rc\r\n"), b"a\rb\rc\r\r");
        assert_eq!(Line::Cr.convert(Line::Nl, b"a\rb\nc"), b"a\nb\nc");
        assert_eq!(
            Line::Cr.convert(Line::CrNl, b"a\rb\nc\r\nd"),
            b"a\r\nb\nc\r\n\nd"
        );
    }

    #[test]
    fn headers_and_tags_of_packets() {
        let mut packet = [0u8; 30];
        packet[0] = 0x46;
        packet[24..27].copy_from_slice(b"abc");
        assert_eq!((beheaded(&mut packet, 27), &packet[..3]), (3, &b"abc"[..]));
        // What the first byte says cannot be more than there is.
        packet[0] = 0x4f;
        assert_eq!((beheaded(&mut packet, 21), beheaded(&mut packet, 0)), (0, 0));
        let mut frame = *b"receiversendertype....";
        assert_eq!(tag(&mut frame, 18, *b"VLAN"), 22);
        assert_eq!(&frame, b"receiversendVLANertype");
        assert_eq!(tag(&mut frame, 20, *b"VLAN"), 20);
    }

    #[test]
    fn a_range_holds_mapped_addresses() {
        let range = Cidr::parse(b"10.0.0.0/8").unwrap();
        assert!(within(range, "10.9.8.7".parse().unwrap()));
        assert!(within(range, "::ffff:10.9.8.7".parse().unwrap()));
        assert!(!within(range, "11.0.0.1".parse().unwrap()));
        assert!(!within(range, "::1".parse().unwrap()));
    }
}
