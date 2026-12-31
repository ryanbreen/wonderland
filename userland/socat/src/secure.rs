//! OPENSSL and OPENSSL-LISTEN: a TCP connection with TLS (RFC 8446 and RFC 5246), and the same
//! over UDP with DTLS (RFC 6347).
use super::{
    address::{path, Address, Kind},
    log::*,
    options::Options,
    stopping, Context,
};
use bu_cipher::der::Der;
use bu_sys::accounts::session::{read_password, wait_ready, Ready};
use bu_tls::{
    dtls::{self, Carrier, Link, Stream},
    names,
    server::{Agreed, Callers, Failure as Refusal, Keeps, Server, Site, Sites},
    x509::{self, View},
    Authorities, Client, Fault, Identity, IdentityError, Settings, Trust, Version,
};
use std::{
    cell::Cell,
    fs::File,
    io::{self, ErrorKind, Read, Write},
    net::{Shutdown, SocketAddr, TcpStream, UdpSocket},
    os::fd::{AsFd, BorrowedFd, OwnedFd},
    rc::Rc,
    time::{Duration, Instant},
};

/// The most that waits for a peer that does not read. What TLS itself answers comes to no more
/// than a few bytes for each message, and only a peer that wants to fill the memory gets here.
const ROOM: usize = 1 << 20;
/// How much one read takes from the socket of a client.
const BLOCK: usize = 1 << 16;
/// The most that one record holds.
const RECORD: usize = 16384;
/// How long a handshake over datagrams may take, unless an option says so.
const GREETING: Duration = Duration::from_secs(60);
/// How often the end of the data goes out again over datagrams, and the time between.
const AGAIN: u8 = 2;
const APART: Duration = Duration::from_millis(100);
/// How many authorities may come between a client and one that is trusted.
const DEPTH: usize = 100;

/// Wait until a socket can be read, or written, for as long as the limit says, and tell whether it
/// can. A signal that stops socat ends the wait.
fn wait(socket: BorrowedFd<'_>, read: bool, limit: Option<Duration>) -> io::Result<bool> {
    let end = limit.map(|limit| Instant::now() + limit);
    loop {
        if stopping().is_some() {
            return Err(io::Error::other("a signal came"));
        }
        let left = end.map(|end| end.saturating_duration_since(Instant::now()));
        let step = Duration::from_millis(500);
        let mut fds = [Ready::new(socket, read, !read)];
        match wait_ready(&mut fds, Some(left.map_or(step, |left| left.min(step)))) {
            Err(e) if e.kind() != ErrorKind::Interrupted => return Err(e),
            _ if fds[0].ready => return Ok(true),
            _ if left.is_some_and(|left| left.is_zero()) => return Ok(false),
            _ => {}
        }
    }
}

/// A UDP socket with a peer.
struct Udp {
    socket: UdpSocket,
    peer: SocketAddr,
    /// Whether this side has said its end. The peer may then be gone, which is no error, and what
    /// it sent before that can still wait here.
    is_done: Cell<bool>,
    is_gone: Cell<bool>,
}
impl Udp {
    /// Whether an error only says that the peer is gone.
    fn is_farewell(&self, e: &io::Error) -> bool {
        let is_one = self.is_done.get() && e.kind() == ErrorKind::ConnectionRefused;
        self.is_gone.set(self.is_gone.get() || is_one);
        is_one
    }
}
impl Carrier for Udp {
    fn send(&mut self, datagram: &[u8]) -> io::Result<()> {
        loop {
            match self.socket.send(datagram) {
                Ok(_) => return Ok(()),
                Err(e) if self.is_farewell(&e) => return Ok(()),
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    wait(self.socket.as_fd(), false, None)?;
                }
                Err(e) => return Err(e),
            }
        }
    }
    fn receive(&mut self, buffer: &mut [u8], limit: Option<Duration>) -> io::Result<usize> {
        loop {
            match self.socket.recv_from(buffer) {
                Ok((size, from)) if from == self.peer => return Ok(size),
                // It came before the socket had a peer.
                Ok(_) => {}
                Err(e) if e.kind() == ErrorKind::Interrupted || self.is_farewell(&e) => {}
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    if self.is_gone.get() {
                        return Err(ErrorKind::ConnectionRefused.into());
                    }
                    if limit == Some(Duration::ZERO) || !wait(self.socket.as_fd(), true, limit)? {
                        return Err(e);
                    }
                }
                Err(e) => return Err(e),
            }
        }
    }
}

/// The connection under TLS. The handshake waits for the peer, and nothing after it does.
struct Flow {
    stream: TcpStream,
    /// What is still to go out.
    out: Vec<u8>,
    waits: bool,
    /// Whether nothing more goes out.
    is_mute: bool,
}
impl Flow {
    /// Send what waits, as far as the peer takes it.
    fn push(&mut self) -> io::Result<()> {
        let mut at = 0;
        let result = loop {
            if at == self.out.len() {
                break Ok(());
            }
            match self.stream.write(&self.out[at..]) {
                Ok(size) => at += size,
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) if e.kind() == ErrorKind::WouldBlock => match self.waits {
                    true => drop(wait(self.stream.as_fd(), false, None)?),
                    false => break Ok(()),
                },
                Err(e) => break Err(e),
            }
        };
        match at == self.out.len() {
            true => self.out.clear(),
            false => drop(self.out.drain(..at)),
        }
        result
    }
    /// Take what is to go out, and leave the buffer empty.
    fn put(&mut self, data: &mut Vec<u8>) -> io::Result<()> {
        if self.out.is_empty() {
            std::mem::swap(&mut self.out, data);
            return Ok(());
        }
        self.write_all(data)?;
        data.clear();
        Ok(())
    }
}
impl Drop for Flow {
    /// The alert about a failed handshake still goes out. After the handshake the connection can
    /// belong to another process, which goes on with it.
    fn drop(&mut self) {
        if std::mem::take(&mut self.waits) {
            let _ = self.push();
        }
    }
}
impl Read for Flow {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.waits {
            self.push()?;
        }
        loop {
            match self.stream.read(buffer) {
                Err(e) if e.kind() == ErrorKind::WouldBlock && self.waits => {
                    wait(self.stream.as_fd(), true, None)?;
                }
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                result => return result,
            }
        }
    }
}
impl Write for Flow {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        if self.out.len() > ROOM {
            return Err(io::Error::other("the peer does not read"));
        }
        if !self.is_mute {
            self.out.extend(data);
        }
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// What carries the records of TLS: TCP, or DTLS over UDP, whose datagrams go out at once.
enum Wire {
    Tcp(Flow),
    Datagrams {
        stream: Box<Stream<Udp>>,
        is_mute: bool,
    },
}
impl Wire {
    fn new(stream: TcpStream) -> io::Result<Self> {
        stream.set_nonblocking(true)?;
        Ok(Self::Tcp(Flow {
            stream,
            out: Vec::new(),
            waits: true,
            is_mute: false,
        }))
    }
    fn datagrams(stream: Stream<Udp>) -> Self {
        Self::Datagrams {
            stream: Box::new(stream),
            is_mute: false,
        }
    }
    fn socket(&self) -> io::Result<OwnedFd> {
        match self {
            Self::Tcp(own) => own.stream.as_fd().try_clone_to_owned(),
            Self::Datagrams { stream, .. } => stream.get_ref().socket.as_fd().try_clone_to_owned(),
        }
    }
    fn push(&mut self) -> io::Result<()> {
        match self {
            Self::Tcp(own) => own.push(),
            Self::Datagrams { .. } => Ok(()),
        }
    }
    fn put(&mut self, data: &mut Vec<u8>) -> io::Result<()> {
        if let Self::Tcp(own) = self {
            return own.put(data);
        }
        self.write_all(data)?;
        data.clear();
        self.flush()
    }
    fn is_waiting(&self) -> bool {
        matches!(self, Self::Tcp(own) if !own.out.is_empty())
    }
    /// The handshake is over.
    fn go_on(&mut self) {
        match self {
            Self::Tcp(own) => own.waits = false,
            Self::Datagrams { stream, .. } => stream.go_on(),
        }
    }
    /// Send nothing any more but what waits already.
    fn mute(&mut self) {
        match self {
            Self::Tcp(own) => own.is_mute = true,
            Self::Datagrams { is_mute, .. } => *is_mute = true,
        }
    }
}
impl Read for Wire {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Tcp(own) => own.read(buffer),
            Self::Datagrams { stream, .. } => stream.read(buffer),
        }
    }
}
impl Write for Wire {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        match self {
            Self::Tcp(own) => own.write(data),
            Self::Datagrams { is_mute: true, .. } => Ok(data.len()),
            Self::Datagrams { stream, .. } => stream.write(data),
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Tcp(own) => own.flush(),
            Self::Datagrams { stream, .. } => stream.flush(),
        }
    }
}

/// The one site that a listener has.
struct One(Rc<Site>);
impl Sites for One {
    fn site(&self, _: Option<&[u8]>) -> Option<Rc<Site>> {
        Some(Rc::clone(&self.0))
    }
}
struct Served {
    wire: Wire,
    server: Server,
    site: One,
    /// How much of the plain text has been read.
    read: usize,
    buffer: Vec<u8>,
}
impl Served {
    /// Take once what the client has sent. False at the end of the connection.
    fn take(&mut self) -> io::Result<bool> {
        let size = self.wire.read(&mut self.buffer)?;
        if size == 0 {
            return Ok(false);
        }
        let taken = self.server.take(&self.buffer[..size], &self.site);
        self.wire.put(&mut self.server.out)?;
        if let Err(Refusal(_, why)) = taken {
            let _ = self.wire.push();
            return Err(io::Error::new(ErrorKind::InvalidData, why));
        }
        Ok(true)
    }
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        loop {
            let rest = &self.server.plain[self.read..];
            if !rest.is_empty() {
                let size = rest.len().min(buffer.len());
                buffer[..size].copy_from_slice(&rest[..size]);
                self.read += size;
                if self.read == self.server.plain.len() {
                    self.server.plain.clear();
                    self.read = 0;
                }
                return Ok(size);
            }
            if self.server.is_over() {
                return Ok(0);
            }
            if !self.take()? {
                return Err(Fault::Cut.into());
            }
        }
    }
}

enum Side {
    Client(Box<Client<Wire>>),
    Server(Box<Served>),
}
/// A connection after its handshake, which both ways of an address share.
pub(super) struct Secure {
    side: Side,
    /// The most data in one record.
    size: usize,
    /// Whether the last read got something, so that more can be here that the socket does not
    /// tell of any more.
    more: bool,
    finished: bool,
    /// The peer ended the connection before TLS did.
    broken: bool,
    /// Over datagrams, when the end goes out again, and how often.
    again: Option<(Instant, u8)>,
    /// Whether the peer had not said its end before this side did, and so answers with it.
    asks: bool,
    /// Whether the data ended in an ordinary way.
    ordinary: bool,
}
impl Secure {
    fn wire(&mut self) -> &mut Wire {
        match &mut self.side {
            Side::Client(own) => own.get_mut(),
            Side::Server(own) => &mut own.wire,
        }
    }
    pub fn socket(&mut self) -> io::Result<OwnedFd> {
        self.wire().socket()
    }
    /// Whether something still has to go out.
    pub fn is_waiting(&self) -> bool {
        match &self.side {
            Side::Client(own) => own.get_ref().is_waiting(),
            Side::Server(own) => own.wire.is_waiting(),
        }
    }
    pub fn is_ready(&self) -> bool {
        self.more
    }
    pub fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let result = match &mut self.side {
            Side::Client(own) => own.read(buffer),
            Side::Server(own) => own.read(buffer),
        };
        let result = match result {
            // The peer is gone, and all that it sent has been read.
            Err(e) if self.ordinary && e.kind() == ErrorKind::ConnectionRefused => Ok(0),
            result => result,
        };
        self.more = matches!(result, Ok(1..));
        self.broken |= result.as_ref().is_err_and(|e| e.kind() == ErrorKind::UnexpectedEof);
        // An answer of TLS itself can wait now.
        let _ = self.wire().push();
        result
    }
    /// Send data, or with none what waits.
    pub fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.wire().push()?;
        if self.is_waiting() {
            return Err(ErrorKind::WouldBlock.into());
        }
        let data = &data[..data.len().min(BLOCK)];
        match &mut self.side {
            _ if data.is_empty() => {}
            // A server that did this is gone.
            Side::Client(_) if self.broken => return Err(ErrorKind::BrokenPipe.into()),
            Side::Client(own) => {
                for part in data.chunks(self.size) {
                    own.write_all(part)?;
                }
            }
            Side::Server(own) => {
                own.server.send(data, self.size)?;
                own.wire.put(&mut own.server.out)?;
            }
        }
        self.wire().push()?;
        Ok(data.len())
    }
    /// Say that no more data follows. What the peer still sends can be read after this. If the
    /// data ended in no ORDINARY way, this ends what goes out as a connection ends that someone
    /// cut: without a word of TLS. The first call decides.
    pub fn end(&mut self, ordinary: bool) {
        if std::mem::replace(&mut self.finished, true) {
            return;
        }
        self.ordinary = ordinary;
        match &mut self.side {
            Side::Client(own) => {
                // It would say its end at the latest when it goes, so it always believes that it has.
                if !ordinary {
                    own.get_mut().mute();
                }
                let _ = own.finish();
            }
            Side::Server(_) if !ordinary => {}
            Side::Server(own) => {
                // The server's own way to close would end what comes in, too.
                own.server.farewell();
                let _ = own.wire.put(&mut own.server.out);
            }
        }
        let serves = matches!(self.side, Side::Server(_));
        let wire = self.wire();
        let _ = wire.push();
        match wire {
            Wire::Tcp(own) if !ordinary => drop(own.stream.shutdown(Shutdown::Write)),
            Wire::Datagrams { stream, .. } if ordinary => {
                stream.get_ref().is_done.set(true);
                self.asks = !stream.is_over();
                // Once a server has said its end, its listener can be what gets this, for which it
                // would be from somebody new.
                if serves || self.asks {
                    self.again = Some((Instant::now() + APART, AGAIN));
                }
            }
            _ => {}
        }
    }
    /// Do what a connection over datagrams needs beside its data: say the end again. ALONE says that
    /// nobody reads it. Returns when to come back, or None if there is nothing left to do. Until
    /// then, `attend` takes what comes to somebody alone.
    pub fn tend(&mut self, alone: bool) -> Option<Duration> {
        let (again, asks) = (self.again, self.asks);
        let Wire::Datagrams { stream, .. } = self.wire() else {
            return None;
        };
        let owes = stream.owes().filter(|_| alone);
        let now = Instant::now();
        // The answer to the end is there.
        let mut again = again.filter(|_| !(asks && stream.is_over()));
        if let Some((due, times)) = again.filter(|(due, _)| *due <= now) {
            let _ = stream.end_again();
            again = (times > 1).then(|| (due.max(now) + APART, times - 1));
        }
        if stream.get_ref().is_gone.get() {
            // Whoever reads learns that from an empty socket, which wakes nobody.
            (self.again, self.more) = (None, true);
            return None;
        }
        self.again = again;
        let step = again.map(|(due, _)| due.saturating_duration_since(now));
        [step, owes].into_iter().flatten().min()
    }
    /// Take what came where nobody reads, so that a client gets the end of the handshake again if
    /// it asks for that.
    pub fn attend(&mut self) -> io::Result<()> {
        let is_said = self.finished && self.ordinary;
        if let Wire::Datagrams { stream, .. } = self.wire() {
            match stream.attend() {
                Ok(true) if is_said => self.again = Some((Instant::now(), 1 + AGAIN)),
                Err(e) if !is_said || e.kind() != ErrorKind::ConnectionRefused => return Err(e),
                // A peer that is gone lacks nothing.
                _ => {}
            }
        }
        Ok(())
    }
    pub fn is_over_datagrams(&mut self) -> bool {
        matches!(self.wire(), Wire::Datagrams { .. })
    }
    /// Stay after the end for as long as the peer may still need something, with datagrams.
    pub fn linger(&mut self) {
        while let Some(step) = self.tend(true).filter(|_| self.ordinary) {
            let Ok(socket) = self.socket() else { return };
            match wait(socket.as_fd(), true, Some(step)) {
                Ok(false) => {}
                Ok(true) if self.attend().is_ok() => {}
                // It is gone, or a signal came.
                _ => return,
            }
        }
    }
    /// End the connection. What has come and nobody reads, such as a ticket for a next session,
    /// would make the system take back what the peer has not read yet.
    pub fn hang_up(&mut self, ordinary: bool) {
        self.end(ordinary);
        let Wire::Tcp(own) = self.wire() else { return };
        let mut rest = [0; 4096];
        let mut most = 64;
        while most > 0 && matches!(own.stream.read(&mut rest), Ok(1..)) {
            most -= 1;
        }
    }
}

/// What the options ask for, with the files that they name.
pub(super) struct Terms {
    identity: Option<Rc<Identity>>,
    /// Those that vouch for the peer. None is the system's.
    trusted: Option<Authorities>,
    verifies: bool,
    versions: (Version, Version),
    suites: Vec<u16>,
    site: Option<Rc<Site>>,
    size: usize,
    fragment: Option<u16>,
    /// How long the handshake over datagrams may take.
    limit: Option<Duration>,
}

fn unread(what: &str, name: &[u8], e: &io::Error) -> Failure {
    fail(format!("{what} \"{}\": {}", show(name), bu_inet::reason(e)))
}
fn load(what: &str, name: &[u8]) -> Result<Vec<u8>> {
    std::fs::read(path(name)).map_err(|e| unread(what, name, &e))
}
fn version(text: &[u8], newest: bool, datagrams: bool) -> Result<Version> {
    Ok(match &text.to_ascii_uppercase()[..] {
        // The first DTLS came from TLS 1.1 (RFC 4347), and nothing here speaks it.
        b"DTLS1" | b"DTLS1.0" if datagrams => Version::Tls11,
        b"DTLS1.2" if datagrams => Version::Tls12,
        b"SSL3" | b"SSLV3" if !newest => Version::Tls10,
        b"TLS1" | b"TLS1.0" => Version::Tls10,
        b"TLS1.1" => Version::Tls11,
        b"TLS1.2" => Version::Tls12,
        b"TLS1.3" => Version::Tls13,
        _ => return Err(fail(format!("Unknown SSL/TLS version \"{}\"", show(text)))),
    })
}
/// The password of a private key, from the terminal.
fn phrase() -> Option<Vec<u8>> {
    let terminal = File::options().read(true).write(true).open("/dev/tty");
    let found = read_password(terminal.ok()?.as_fd(), "pass phrase:");
    found.ok().map(|secret| secret.0.clone())
}
fn identity(o: &Options) -> Result<Option<Rc<Identity>>> {
    let Some(name) = o.text("openssl-certificate") else {
        if let Some(name) = o.text("openssl-key") {
            let text = "a key without a certificate";
            return Err(fail(format!("openssl-key \"{}\": {text}", show(name))));
        }
        return Ok(None);
    };
    let chain = load("openssl-certificate", name)?;
    let (what, name, key) = match o.text("openssl-key") {
        Some(key) => ("openssl-key", key, load("openssl-key", key)?),
        None => ("openssl-certificate", name, chain.clone()),
    };
    let found = Identity::open(&chain, &key, &mut phrase);
    let found = found.map_err(|why| {
        let what = match why {
            IdentityError::Certificate => "openssl-certificate",
            _ => what,
        };
        fail(format!("{what} \"{}\": {why}", show(name)))
    })?;
    Ok(Some(Rc::new(found)))
}
/// The certificates of a directory, for a server, which cannot look for a single one.
fn all_in(name: &[u8]) -> Vec<u8> {
    let entries = std::fs::read_dir(path(name)).into_iter().flatten();
    let files = entries.flatten().map(|entry| entry.path());
    let mut out = Vec::new();
    for file in files.filter(|file| file.is_file()) {
        out.extend(std::fs::read(file).unwrap_or_default());
        out.push(b'\n');
    }
    out
}

impl Terms {
    pub fn new(ctx: &mut Context, a: &Address) -> Result<Self> {
        let o = &a.options;
        let serves = matches!(a.kind, Kind::SecureListen | Kind::DatagramListen);
        let datagrams = matches!(a.kind, Kind::Datagram | Kind::DatagramListen);
        let bound = |name: &str, newest| {
            let text = o.text(name);
            text.map(|text| version(text, newest, datagrams))
                .transpose()
        };
        let oldest = bound("openssl-min-proto-version", false)?.unwrap_or(Version::Tls12);
        let newest = bound("openssl-max-proto-version", true)?.unwrap_or(Version::Tls13);
        let too_old = (serves || datagrams) && newest < Version::Tls12;
        if oldest > newest && o.text("openssl-min-proto-version").is_some() || too_old {
            return Err(fail("no version of TLS is left"));
        }
        if datagrams && oldest > Version::Tls12 {
            return Err(fail("no version of DTLS is left"));
        }
        if let Some(text) = o.text("openssl-compress") {
            if !matches!(text, b"none" | b"auto") {
                let text = show(text);
                return Err(fail(format!(
                    "openssl-compress=\"{text}\": unknown compression method"
                )));
            }
        }
        let mut suites = Vec::new();
        if let Some(list) = o.text("openssl-cipherlist") {
            let Some((older, _)) = names::older_suites(list) else {
                return Err(fail(format!(
                    "openssl-cipherlist \"{}\": no cipher match",
                    show(list)
                )));
            };
            // The list says nothing about TLS 1.3 (ciphers(1ssl)).
            suites = [names::usual(Version::Tls13), older].concat();
        }
        let size = match o.number("openssl-maxsendfrag") {
            None => RECORD,
            Some(size @ 512..=16384) => size as usize,
            Some(size) => {
                return Err(fail(format!(
                    "openssl: maxsendfrag {size} out of range 512 - 16384"
                )))
            }
        };
        let fragment = match o.number("openssl-maxfraglen") {
            None => None,
            Some(size @ (512 | 1024 | 2048 | 4096)) => Some(size as u16),
            Some(size) => {
                return Err(fail(format!(
                    "openssl: maxfraglen {size} is not one of 512, 1024, 2048, or 4096"
                )))
            }
        };
        let file = match o.text("openssl-cafile") {
            Some(name) => Some(load("openssl-cafile", name)?),
            None => None,
        };
        let directory = o.text("openssl-capath");
        let trusted = match (&file, directory) {
            (None, None) => None,
            _ => {
                let mut own = Authorities::default();
                if let Some(text) = &file {
                    let read = Authorities::read(text);
                    own = read.ok_or_else(|| {
                        let name = show(o.text("openssl-cafile").unwrap_or_default());
                        fail(format!("openssl-cafile \"{name}\": no certificate"))
                    })?;
                }
                if let Some(name) = directory {
                    own.join(Authorities::hashed(path(name)));
                }
                Some(own)
            }
        };
        let mut own = Self {
            identity: identity(o)?,
            trusted,
            verifies: o.number("openssl-verify") != Some(0),
            // An older version than usual has to be asked for.
            versions: (oldest.min(newest), newest),
            suites,
            site: None,
            size: fragment.map_or(size, |most| size.min(most.into())),
            fragment,
            // Zero is no limit, as with the socket.
            limit: Some(o.time("rcvtimeo").unwrap_or(GREETING)).filter(|limit| !limit.is_zero()),
        };
        if datagrams {
            own.versions = (Version::Tls12, Version::Tls12);
        }
        if serves {
            let shown = [
                file.unwrap_or_default(),
                directory.map(all_in).unwrap_or_default(),
            ]
            .concat();
            own.site = Some(Rc::new(own.site(ctx, o, &shown)?));
        }
        Ok(own)
    }
    fn site(&self, ctx: &mut Context, o: &Options, shown: &[u8]) -> Result<Site> {
        let Some(identity) = &self.identity else {
            // Nothing that this server has goes without one.
            return Err(fail("no certificate given; use option \"cert\""));
        };
        let mut site = Site::new(vec![(Rc::clone(identity), None)]);
        site.versions.retain(|own| {
            let (oldest, newest) = self.versions;
            (oldest..=newest).contains(own)
        });
        if !self.suites.is_empty() {
            site.suites.clone_from(&self.suites);
        }
        if let Some(name) = o.text("openssl-dhparam") {
            match std::fs::read(path(name)) {
                Ok(text) => site.field = bu_tls::server::field(&text),
                Err(e) => {
                    let text = unread("openssl-dhparam", name, &e).text;
                    ctx.log.say(Warning, text);
                }
            }
        }
        if self.verifies {
            let mut more = Vec::new();
            if self.trusted.is_none() {
                for raw in x509::anchors().unwrap_or_default() {
                    more.extend(bu_cipher::pem::encode("CERTIFICATE", &raw).bytes());
                }
            }
            let callers = Callers::new(shown, &more, None, DEPTH, Keeps::Good);
            site.ask(Rc::new(callers.ok_or_else(|| fail("no authority"))?));
        }
        Ok(site)
    }

    /// A socket that has this peer, for DTLS.
    fn carrier(socket: UdpSocket, peer: SocketAddr) -> io::Result<Udp> {
        socket.set_nonblocking(true)?;
        Ok(Udp {
            socket,
            peer,
            is_done: Cell::new(false),
            is_gone: Cell::new(false),
        })
    }
    /// Begin DTLS with HOST.
    pub fn connect_datagrams(
        &self,
        ctx: &mut Context,
        o: &Options,
        (socket, peer): (UdpSocket, SocketAddr),
        place: (&[u8], &[u8]),
    ) -> Result<Secure> {
        let (stream, link) = dtls::client(Self::carrier(socket, peer)?, self.limit);
        self.begin(ctx, o, Wire::datagrams(stream), Some(link), place)
    }
    /// Begin TLS on a connection to HOST.
    pub fn connect(
        &self,
        ctx: &mut Context,
        o: &Options,
        stream: TcpStream,
        place: (&[u8], &[u8]),
    ) -> Result<Secure> {
        self.begin(ctx, o, Wire::new(stream)?, None, place)
    }
    fn begin(
        &self,
        ctx: &mut Context,
        o: &Options,
        wire: Wire,
        link: Option<Link>,
        (host, port): (&[u8], &[u8]),
    ) -> Result<Secure> {
        let bare = host
            .strip_prefix(b"[")
            .and_then(|own| own.strip_suffix(b"]"))
            .unwrap_or(host);
        let wanted = o.text("openssl-commonname").unwrap_or(bare);
        let named = o.text("openssl-snihost").unwrap_or(wanted);
        let trust = match (&self.trusted, self.verifies) {
            (_, false) => Trust::Anyone,
            (Some(own), _) => Trust::Only(own),
            _ => Trust::System,
        };
        let settings = Settings {
            trust,
            identity: self.identity.as_deref(),
            oldest: self.versions.0,
            newest: self.versions.1,
            suites: &self.suites,
            // What is wrong with the name is said below.
            unnamed: true,
            silent: o.on("openssl-no-sni") || named.is_empty(),
            fragment: self.fragment,
            ..Settings::default()
        };
        let made = match link {
            Some(link) => dtls::connect(wire, link, named, &settings),
            None => Client::connect(wire, named, &settings),
        };
        ctx.check()?;
        let mut client = made.map_err(|e| Failure {
            text: format!("SSL_connect(): {}", reason(&e)).into_bytes(),
            status: 255,
        })?;
        let wire = client.get_mut();
        wire.push()
            .map_err(|e| fail(format!("SSL_connect(): {}", bu_inet::reason(&e))))?;
        wire.go_on();
        let certificate = client.certificates().first().cloned();
        if !self.verifies {
            let text = "option openssl-verify disabled, no check of certificate";
            ctx.log.say(Notice, text);
        } else if wanted.is_empty() {
            let text = "trusting certificate, no check of commonName";
            ctx.log.say(Notice, text);
        } else if client.named(wanted).fits() {
            let text = "trusting certificate, commonName matches";
            ctx.log.say(Notice, text);
        } else {
            return Err(unlike(wanted));
        }
        let (suite, ..) = client.agreed();
        tell(ctx, client.version(), suite, certificate.as_deref());
        let place = format!("{}:{}", show(host), show(port));
        let text = format!("successfully connected to SSL server {place}");
        ctx.log.say(Notice, text);
        Ok(Secure::new(Side::Client(Box::new(client)), self.size))
    }
    /// Answer a client.
    pub fn accept(&self, ctx: &mut Context, o: &Options, stream: TcpStream) -> Result<Secure> {
        self.answer(ctx, o, Wire::new(stream)?, Server::default())
    }
    /// Answer one whose first datagram the socket still has, and whose cookie is good.
    pub fn accept_datagrams(
        &self,
        ctx: &mut Context,
        o: &Options,
        (socket, peer): (UdpSocket, SocketAddr),
    ) -> Result<Secure> {
        let (stream, server) = dtls::accept(Self::carrier(socket, peer)?, self.limit);
        self.answer(ctx, o, Wire::datagrams(stream), server)
    }
    fn answer(&self, ctx: &mut Context, o: &Options, wire: Wire, server: Server) -> Result<Secure> {
        let site = self.site.clone().ok_or_else(|| fail("no certificate"))?;
        let mut own = Served {
            wire,
            server,
            site: One(site),
            read: 0,
            buffer: vec![0; BLOCK],
        };
        let failed = |why: String| fail(format!("SSL_accept(): {why}"));
        while !own.server.is_open() {
            let taken = own.take();
            ctx.check()?;
            match taken {
                // The data of the client, and even its end, can come with the last of these.
                Ok(true) if own.server.is_open() || !own.server.is_over() => {}
                Ok(_) => return Err(failed("the client ended the connection".into())),
                Err(e) => return Err(failed(reason(&e))),
            }
        }
        if let Err(e) = own.wire.push() {
            // A client that has said all may be gone, and what it said still counts.
            if own.server.plain.is_empty() {
                return Err(failed(bu_inet::reason(&e)));
            }
            if let Wire::Tcp(own) = &mut own.wire {
                own.out.clear();
            }
        }
        if self.verifies {
            if let Err(why) = judge(&own.server.agreed, o.text("openssl-commonname")) {
                // 116 is certificate_required, and 42 bad_certificate (section 6.2).
                let code = if own.server.agreed.caller.is_none() {
                    116
                } else {
                    42
                };
                own.server.refuse(code);
                let _ = own.wire.put(&mut own.server.out);
                let _ = own.wire.push();
                return Err(failed(why));
            }
            ctx.log.say(
                Notice,
                match o.text("openssl-commonname") {
                    Some(_) => "trusting certificate, commonName matches",
                    None => "trusting certificate, no check of commonName",
                },
            );
        } else {
            ctx.log.say(Notice, "no peer certificate and no check");
        }
        own.wire.go_on();
        let agreed = &own.server.agreed;
        let version = agreed.version.unwrap_or_default();
        let certificate = agreed.caller.as_ref().map(|own| own.certificate.clone());
        let suite = agreed.suite().unwrap_or_default();
        tell(ctx, version, suite, certificate.as_deref());
        Ok(Secure::new(Side::Server(Box::new(own)), self.size))
    }
}
impl Secure {
    fn new(side: Side, size: usize) -> Self {
        Self {
            side,
            size,
            // Data can have come with the end of the handshake.
            more: true,
            finished: false,
            broken: false,
            again: None,
            asks: false,
            ordinary: false,
        }
    }
}

fn reason(e: &io::Error) -> String {
    match e.get_ref() {
        _ if e.kind() == ErrorKind::UnexpectedEof => "the peer ended the connection".into(),
        Some(own) => own.to_string(),
        None => bu_inet::reason(e),
    }
}
fn unlike(name: &[u8]) -> Failure {
    fail(format!(
        "certificate is valid but its commonName does not match hostname \"{}\"",
        show(name)
    ))
}
/// What is wrong with a client that has to have a good certificate.
fn judge(agreed: &Agreed, name: Option<&[u8]>) -> std::result::Result<(), String> {
    let Some(caller) = &agreed.caller else {
        return Err("peer did not return a certificate".into());
    };
    if !caller.is_good() {
        return Err(format!("certificate verify failed: {}", caller.text()));
    }
    match name {
        Some(name) if !bu_tls::named(&caller.certificate, name).fits() => {
            Err(show(&unlike(name).text).into_owned())
        }
        _ => Ok(()),
    }
}

/// Say what the two sides agreed on, and put it into the environment of a program.
fn tell(ctx: &mut Context, version: Version, suite: &str, certificate: Option<&[u8]>) {
    let version = match version {
        Version::Tls10 => "TLSv1",
        Version::Tls11 => "TLSv1.1",
        Version::Tls12 => "TLSv1.2",
        Version::Tls13 => "TLSv1.3",
    };
    ctx.log
        .say(Notice, format!("SSL proto version used: {version}"));
    ctx.log.say(Notice, format!("SSL connection using {suite}"));
    ctx.set("OPENSSL_PROTO_VERSION", version.into());
    ctx.set("OPENSSL_CIPHER", suite.into());
    for (name, value) in certificate.map(described).unwrap_or_default() {
        ctx.set(&format!("OPENSSL_{name}"), value.into());
    }
}
/// The variables for the certificate of a peer, whose text it chose itself.
fn described(certificate: &[u8]) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let Some(view) = View::read(certificate) else {
        return out;
    };
    let clean = |raw: &[u8]| String::from_utf8_lossy(&bu_tls::printable(raw)).into_owned();
    for (name, own) in [("X509_ISSUER", view.issuer), ("X509_SUBJECT", view.subject)] {
        if let Some(line) = x509::line(own) {
            out.push((name.into(), clean(&line)));
        }
    }
    let mut add = |name: String, value: String| {
        // An environment variable of one name holds all the values.
        match out.iter_mut().find(|(own, _)| *own == name) {
            Some((_, all)) => {
                all.push_str(" // ");
                all.push_str(&value);
            }
            None => out.push((name, value)),
        }
    };
    for (name, value) in x509::parts(view.subject).unwrap_or_default() {
        let name = format!("X509_{}", name.to_ascii_uppercase());
        if name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_') {
            add(name, clean(value.as_bytes()));
        }
    }
    // 2.5.29.17, whose names of hosts have the tag 2 (RFC 5280 section 4.2.1.6).
    if let Some(mut names) = view.extension(17).and_then(Der::sequence) {
        while let Some(tag) = names.peek() {
            let Some(value) = names.read(tag) else { break };
            if tag == 0x82 {
                add("X509V3_SUBJECTALTNAME_DNS".into(), clean(value));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_have_the_names_of_the_manual() {
        assert_eq!(version(b"TLS1.3", true, false).unwrap(), Version::Tls13);
        assert_eq!(version(b"SSL3", false, false).unwrap(), Version::Tls10);
        // Nothing is left of what ends with SSL 3.
        assert!(version(b"SSL3", true, false).is_err());
        assert!(version(b"DTLS1.2", false, false).is_err());
        assert_eq!(version(b"DTLS1.2", false, true).unwrap(), Version::Tls12);
        assert!(version(b"DTLS1.3", false, true).is_err());
    }

    /// A peer that is gone after the end takes nothing back that it has sent.
    #[test]
    fn what_a_peer_sent_before_it_left() {
        let far = UdpSocket::bind("127.0.0.1:0").unwrap();
        let near = UdpSocket::bind("127.0.0.1:0").unwrap();
        far.connect(near.local_addr().unwrap()).unwrap();
        near.connect(far.local_addr().unwrap()).unwrap();
        let mut near = Terms::carrier(near, far.local_addr().unwrap()).unwrap();
        for own in [b"one", b"two"] {
            far.send(own).unwrap();
        }
        drop(far);
        near.is_done.set(true);
        // Not every system hands a datagram on before `send` returns.
        let limit = Some(Duration::from_secs(5));
        // The first one brings the error back, which the second one or the next read gets.
        for text in [b"one", b"two"] {
            near.send(b"end").unwrap();
            let mut buffer = [0; 9];
            assert_eq!(near.receive(&mut buffer, limit).unwrap(), 3);
            assert_eq!(&buffer[..3], text);
        }
        let last = near.receive(&mut [0; 9], limit).unwrap_err();
        assert_eq!(last.kind(), ErrorKind::ConnectionRefused);
    }

    /// What a stranger sends in place of TLS ends in an error, and in nothing else.
    #[test]
    fn a_client_without_sense_is_turned_away() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let mut seed = 0x9e37_79b9_u32;
        for round in 0..200 {
            let mut far = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
            let (near, _) = listener.accept().unwrap();
            let mut data = vec![22, 3, 1, 2, 0, 1, 0, 1, 252, 3, 3];
            for _ in 0..600 {
                seed ^= seed << 13;
                seed ^= seed >> 17;
                seed ^= seed << 5;
                data.push(seed as u8);
            }
            data.drain(..round % 11);
            far.write_all(&data).unwrap();
            far.shutdown(std::net::Shutdown::Write).unwrap();
            let mut own = Served {
                wire: Wire::new(near).unwrap(),
                server: Server::default(),
                site: One(Rc::new(Site::new(Vec::new()))),
                read: 0,
                buffer: vec![0; BLOCK],
            };
            assert!(!matches!(own.read(&mut [0; 16]), Ok(1..)));
        }
    }
}
