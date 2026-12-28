//! Where the messages go: the system's log socket, or a server (RFC 5426 and RFC 6587).
use crate::failed;
use std::{
    ffi::OsStr,
    io::{self, Read, Write},
    net::{SocketAddr, TcpStream, UdpSocket},
    os::unix::{
        ffi::OsStrExt,
        net::{UnixDatagram, UnixStream},
    },
    path::{Path, PathBuf},
};

/// What -d and -T ask for.
#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Datagrams,
    Stream,
}

pub enum Place {
    /// syslog(3), on a system whose log has no socket.
    Native,
    Socket(PathBuf),
    /// A host, and a port if one is given.
    Server(Vec<u8>, Option<Vec<u8>>),
}

enum Open {
    Local(UnixDatagram),
    LocalStream(UnixStream),
    Udp(UdpSocket),
    Tcp(TcpStream),
}

pub struct Target {
    pub place: Place,
    pub kind: Option<Kind>,
    /// Stop when the socket cannot be opened. Otherwise the message is lost.
    pub strict: bool,
    /// The bytes that end a message on a stream, unless a count is before it.
    pub counted: bool,
    open: Option<Open>,
    was_open: bool,
    /// A message was lost after others had arrived.
    pub lost: bool,
}

/// The reason without the words that the standard library puts before it.
fn reason(error: &io::Error) -> String {
    let text = bu_diag::file_error(error);
    let start = "failed to lookup address information: ";
    text.strip_prefix(start).unwrap_or(&text).to_string()
}

fn server(host: &[u8], port: Option<&[u8]>, kind: Kind) -> io::Result<Open> {
    let show = |bytes: &[u8]| String::from_utf8_lossy(bytes).escape_debug().to_string();
    // The numbers of RFC 5426 and RFC 6587 for a system that does not list them.
    let (protocol, service, usual) = match kind {
        Kind::Datagrams => ("udp", "syslog", 514),
        Kind::Stream => ("tcp", "syslog-conn", 601),
    };
    let known = bu_inet::service(port.unwrap_or(service.as_bytes()), protocol.as_bytes());
    let shown = port.map_or(service.to_string(), show);
    let number = match known {
        Err(_) if port.is_none() => usual,
        known => known.map_err(|_| {
            let what = "Servname not supported for ai_socktype";
            let host = show(host);
            failed(format!(
                "failed to resolve name {host} port {shown}: {what}"
            ))
        })?,
    };
    let found = match host {
        b"" => Err(io::Error::other("Name or service not known")),
        host => bu_inet::endpoints(host, number),
    };
    let found = found.map_err(|e| {
        let (host, why) = (show(host), reason(&e));
        failed(format!("failed to resolve name {host} port {shown}: {why}"))
    })?;
    let open = |address: SocketAddr| match kind {
        Kind::Datagrams => {
            let socket = bu_inet::udp(address, None)?;
            socket.connect(address)?;
            Ok(Open::Udp(socket))
        }
        Kind::Stream => Ok(Open::Tcp(bu_inet::connect(address, None)?)),
    };
    bu_inet::try_addresses(&found, open).map_err(|e| {
        let host = show(host);
        let why = reason(&e);
        let text = format!("failed to connect to {host} port {shown}: {why}");
        io::Error::new(io::ErrorKind::NotConnected, text)
    })
}

fn socket(path: &Path, kind: Option<Kind>) -> io::Result<Open> {
    let datagrams = || {
        let socket = UnixDatagram::unbound()?;
        socket.connect(path)?;
        Ok(Open::Local(socket))
    };
    let stream = || UnixStream::connect(path).map(Open::LocalStream);
    match kind {
        Some(Kind::Datagrams) => datagrams(),
        Some(Kind::Stream) => stream(),
        // The error of the first is the one that tells why there is no log.
        None => datagrams().or_else(|e| stream().map_err(|_| e)),
    }
}

/// Whether the server has closed the connection. A message would still go into it without an
/// error, and arrive nowhere.
fn gone(stream: &mut TcpStream) -> io::Result<bool> {
    stream.set_nonblocking(true)?;
    let mut said = [0; 4096];
    let gone = loop {
        match stream.read(&mut said) {
            Ok(0) => break true,
            // A server has nothing to say here.
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => break e.kind() != io::ErrorKind::WouldBlock,
        }
    };
    stream.set_nonblocking(false)?;
    Ok(gone)
}

impl Target {
    pub fn new(place: Place, kind: Option<Kind>, strict: bool, counted: bool) -> io::Result<Self> {
        let mut target = Self {
            place,
            kind,
            strict,
            counted,
            open: None,
            was_open: false,
            lost: false,
        };
        target.connect()?;
        Ok(target)
    }

    /// Open the socket. Without one there is an error only if that is wanted, or if
    /// there was one before.
    fn connect(&mut self) -> io::Result<()> {
        let open = match &self.place {
            Place::Native => return Ok(()),
            Place::Server(host, port) => {
                let port = port.as_deref();
                Some(match self.kind {
                    Some(kind) => server(host, port, kind)?,
                    None => server(host, port, Kind::Datagrams).or_else(|e| match e.kind() {
                        io::ErrorKind::NotConnected => server(host, port, Kind::Stream),
                        // The name does not lead anywhere with TCP either.
                        _ => Err(e),
                    })?,
                })
            }
            Place::Socket(path) => match socket(path, self.kind) {
                Ok(open) => Some(open),
                Err(e) if self.strict => {
                    let text = [b"socket ", path.as_os_str().as_bytes(), b": "].concat();
                    let why = reason(&e).into_bytes();
                    return Err(crate::exact([text, why].concat()));
                }
                Err(e) if self.was_open => return Err(e),
                Err(_) => None,
            },
        };
        self.was_open |= open.is_some();
        self.open = open;
        Ok(())
    }

    fn write(&mut self, message: &[u8]) -> io::Result<()> {
        // A line end inside a message would start another one there, with a header that
        // whoever wrote the text can choose.
        let line = || {
            let mut line = message.to_vec();
            if !self.counted {
                line.iter_mut()
                    .filter(|b| **b == b'\n')
                    .for_each(|b| *b = b' ');
                line.push(b'\n');
            }
            line
        };
        match &mut self.open {
            None => Ok(()),
            Some(Open::Local(socket)) => socket.send(message).map(drop),
            // An earlier datagram may have come back, which says nothing about this one.
            Some(Open::Udp(socket)) => match socket.send(message) {
                Err(e) if e.kind() == io::ErrorKind::ConnectionRefused => {
                    match socket.send(message) {
                        Err(e) if e.kind() != io::ErrorKind::ConnectionRefused => Err(e),
                        _ => Ok(()),
                    }
                }
                sent => sent.map(drop),
            },
            Some(Open::LocalStream(stream)) => stream.write_all(&line()),
            Some(Open::Tcp(stream)) => {
                if gone(stream)? {
                    return Err(io::ErrorKind::BrokenPipe.into());
                }
                stream.write_all(&line())
            }
        }
    }

    /// Send a message. A log that was started again gets it too.
    pub fn send(&mut self, message: &[u8]) -> io::Result<()> {
        if self.open.is_none() {
            // It did not listen before.
            if let Err(e) = self.connect() {
                return self.lose(e);
            }
        }
        if self.write(message).is_ok() {
            return Ok(());
        }
        self.open = None;
        match self.connect().and_then(|()| self.write(message)) {
            Ok(()) => Ok(()),
            Err(e) => self.lose(e),
        }
    }

    /// The messages after this one may arrive, so it does not end the program.
    fn lose(&mut self, error: io::Error) -> io::Result<()> {
        if self.strict {
            return Err(error);
        }
        self.lost = true;
        bu_sys::eprintln!("logger: send message failed: {}", reason(&error));
        Ok(())
    }

    pub fn native(&self) -> bool {
        matches!(self.place, Place::Native)
    }
}

/// The usual socket of the system, or syslog(3) where the log has none.
pub fn usual() -> Place {
    if cfg!(target_os = "macos") {
        Place::Native
    } else {
        Place::Socket(Path::new(OsStr::new(bu_syslog::SOCKET)).to_path_buf())
    }
}
