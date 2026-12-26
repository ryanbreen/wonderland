//! Data connections and what moves on them: RFC 959 sections 3 and 5.2,
//! RFC 1639, RFC 2428, and RFC 3659.
use super::{
    control::Data,
    listing,
    names::path,
    session::{decimal, plain, refuse, say, Reply, Session},
};
use std::{
    fs::{self, File, Metadata, OpenOptions},
    io::{self, BufReader, Read, Seek, SeekFrom, Write},
    net::{IpAddr, SocketAddr, TcpListener, TcpStream},
    os::unix::ffi::OsStrExt,
    path::Path,
    time::Duration,
};

/// How long the client's side can take to accept a connection.
const CONNECT: Duration = Duration::from_secs(30);
const BLOCK: usize = 65536;
const STOPPED: &[u8] = b"426 Transfer aborted. Data connection closed.\r\n226 Abort successful\r\n";

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Kind {
    Ascii,
    Image,
    Local,
}

pub(crate) enum Channel {
    Active(SocketAddr),
    Passive(TcpListener),
}

/// Where a transfer broke.
enum Fault {
    Stopped,
    Net(io::Error),
    File(io::Error),
}

/// An address and a port as PORT and PASV write them.
pub(crate) fn numbers(at: SocketAddr) -> String {
    let ip = at.ip().to_string().replace('.', ",");
    format!("{ip},{},{}", at.port() >> 8, at.port() & 255)
}

fn octets(text: &[u8]) -> Option<Vec<u8>> {
    text.split(|&b| b == b',').map(decimal).collect()
}

/// The address in EPRT. The error is a family that no address here has.
fn extended(text: &[u8]) -> Result<Option<SocketAddr>, ()> {
    let Some((&mark, rest)) = text.split_first() else {
        return Ok(None);
    };
    let fields = rest.split(|&b| b == mark).collect::<Vec<_>>();
    let [family, ip, port, b""] = fields[..] else {
        return Ok(None);
    };
    if !mark.is_ascii_graphic() {
        return Ok(None);
    }
    if !matches!(family, b"1" | b"2") {
        return Err(());
    }
    let ip = bu_inet::parse_ip(ip).filter(|ip| ip.is_ipv4() == (family == b"1"));
    Ok(ip
        .zip(decimal(port))
        .map(|(ip, port)| SocketAddr::new(ip, port)))
}

fn long(text: &[u8]) -> Option<SocketAddr> {
    let fields = octets(text)?;
    let (family, rest) = fields.split_first()?;
    let (&length, rest) = rest.split_first()?;
    let (ip, port) = rest.split_at_checked(usize::from(length))?;
    let &[2, high, low] = port else {
        return None;
    };
    let ip = match (family, length) {
        (4, 4) => IpAddr::from(<[u8; 4]>::try_from(ip).ok()?),
        (6, 16) => IpAddr::from(<[u8; 16]>::try_from(ip).ok()?),
        _ => return None,
    };
    Some(SocketAddr::new(ip, u16::from_be_bytes([high, low])))
}

/// The size that a transfer of this type would have.
pub(crate) fn size(file: &Path, meta: &Metadata, kind: Kind) -> io::Result<u64> {
    if kind != Kind::Ascii {
        return Ok(meta.len());
    }
    let mut input = File::open(file)?;
    let mut buffer = vec![0; BLOCK];
    let mut size = 0;
    loop {
        let count = input.read(&mut buffer)?;
        if count == 0 {
            return Ok(size);
        }
        let ends = buffer[..count].iter().filter(|&&b| b == b'\n').count();
        size += (count + ends) as u64;
    }
}

/// Where in a text file a transfer goes on that has moved `sent` bytes of it.
/// Nothing, if the file does not have as many.
fn text_offset(file: &File, sent: u64) -> io::Result<Option<u64>> {
    let mut bytes = BufReader::with_capacity(BLOCK, file).bytes();
    let (mut at, mut moved) = (0, 0);
    while moved < sent {
        match bytes.next().transpose()? {
            None => return Ok(None),
            Some(b) => moved += 1 + u64::from(b == b'\n'),
        }
        at += 1;
    }
    Ok(Some(at))
}

/// Go to where a transfer goes on that has moved `sent` bytes. The result is
/// whether the file reaches that far.
fn resume(file: &mut File, sent: u64, ascii: bool) -> io::Result<bool> {
    let at = if ascii {
        text_offset(file, sent)?
    } else {
        (sent <= file.metadata()?.len()).then_some(sent)
    };
    if let Some(at) = at {
        file.seek(SeekFrom::Start(at))?;
    }
    Ok(at.is_some())
}
/// The client's copy and the file here cannot be of the same content.
fn too_far(sent: u64, text: &[u8]) -> Reply {
    let sent = sent.to_string();
    let what = b"Action not taken: invalid REST value ";
    say("554", &[what, sent.as_bytes(), b" for ", text, b"."])
}

/// Text from the network: CRLF ends a line, and CR NUL is a CR.
#[derive(Default)]
struct FromNetwork {
    open: bool,
    /// Line feeds without a carriage return.
    bare: u64,
}
impl FromNetwork {
    fn take(&mut self, input: &[u8], out: &mut Vec<u8>) {
        for &b in input {
            match (std::mem::replace(&mut self.open, b == b'\r'), b) {
                (true, b'\0') => {
                    out.push(b'\r');
                }
                (true, b'\n') => out.push(b'\n'),
                (before, b) => {
                    if before {
                        out.push(b'\r');
                    }
                    self.bare += u64::from(b == b'\n');
                    if b != b'\r' {
                        out.push(b);
                    }
                }
            }
        }
    }
}

impl Session {
    fn ours(&self) -> io::Result<SocketAddr> {
        self.control.stream.local_addr().map(plain)
    }

    /// PORT, EPRT, and LPRT. Files go only to the client itself, and to no
    /// port of a service there (RFC 2577).
    pub(crate) fn active(&mut self, verb: &'static str, text: &[u8]) -> Reply {
        self.channel = None;
        let to = match verb {
            "PORT" => octets(text)
                .filter(|octets| octets.len() == 6)
                .and_then(|n| bu_inet::socket_from_octets(&n[..4], [n[4], n[5]])),
            "LPRT" => long(text),
            _ => match extended(text) {
                Ok(to) => to,
                Err(()) => {
                    let use_ = b"Network protocol not supported, use (1,2)";
                    return say("522", &[use_]);
                }
            },
        };
        let verb = verb.as_bytes();
        let Some(to) = to else {
            return say("500", &[b"'", verb, b" ", text, b"': syntax error"]);
        };
        if to.ip() != self.peer.ip() || to.port() < 1024 {
            return say("500", &[b"Illegal ", verb, b" Command"]);
        }
        // The peer's own address knows the interface of a link-local one.
        let mut peer = self.peer;
        peer.set_port(to.port());
        self.channel = Some(Channel::Active(peer));
        say("200", &[verb, b" command successful."])
    }

    pub(crate) fn passive(&mut self, verb: &'static str, text: &[u8]) -> Reply {
        if verb == "EPSV" && text.eq_ignore_ascii_case(b"ALL") {
            self.epsv_only = true;
            self.channel = None;
            return say("200", &[b"EPSV ALL command successful."]);
        }
        let fail = |e: io::Error| {
            let why = bu_diag::file_error(&e);
            say(
                "425",
                &[b"Can't open passive connection: ", why.as_bytes(), b"."],
            )
        };
        let mut at = match self.ours() {
            Ok(at) => at,
            Err(e) => return fail(e),
        };
        let family: &[u8] = if at.is_ipv4() { b"1" } else { b"2" };
        if !text.is_empty() && text != family || verb == "PASV" && at.is_ipv6() {
            let known = say(
                "522",
                &[b"Network protocol not supported, use (", family, b")"],
            );
            return known;
        }
        at.set_port(0);
        let listener = match TcpListener::bind(at) {
            Ok(listener) => listener,
            Err(e) => return fail(e),
        };
        let at = match listener.local_addr() {
            Ok(at) => at,
            Err(e) => return fail(e),
        };
        self.channel = Some(Channel::Passive(listener));
        let (code, text) = match (verb, at.ip()) {
            ("EPSV", _) => (
                "229",
                format!("Entering Extended Passive Mode (|||{}|)", at.port()),
            ),
            ("PASV", _) => ("227", format!("Entering Passive Mode ({})", numbers(at))),
            (_, ip) => {
                let (family, ip) = match ip {
                    IpAddr::V4(ip) => (4, ip.octets().to_vec()),
                    IpAddr::V6(ip) => (6, ip.octets().to_vec()),
                };
                let mut all = vec![family, ip.len() as u8];
                all.extend(ip);
                all.push(2);
                all.extend(at.port().to_be_bytes());
                let all = all.iter().map(u8::to_string).collect::<Vec<_>>().join(",");
                ("228", format!("Entering Long Passive Mode ({all})"))
            }
        };
        say(code, &[text.as_bytes()])
    }

    /// Announce a transfer, and open its connection. The error is the reply.
    fn open(&mut self, what: &[u8], size: Option<u64>) -> io::Result<Result<TcpStream, Reply>> {
        let mode = match self.kind {
            Kind::Ascii => "ASCII",
            _ => "BINARY",
        };
        let size = size.map_or(String::new(), |size| format!(" ({size} bytes)"));
        let announce = say(
            "150",
            &[
                format!("Opening {mode} mode data connection for '").as_bytes(),
                what,
                b"'",
                size.as_bytes(),
                b".",
            ],
        );
        let fail = |e: io::Error| {
            let why = bu_diag::file_error(&e);
            say(
                "425",
                &[b"Can't build data connection: ", why.as_bytes(), b"."],
            )
        };
        let made = match self.channel.take() {
            Some(Channel::Passive(listener)) => {
                self.reply(&announce)?;
                loop {
                    match self.control.wait_for(&listener, self.idle) {
                        Ok(true) => (),
                        Ok(false) => return Ok(Err(STOPPED.to_vec())),
                        Err(e) if e.kind() == io::ErrorKind::TimedOut => break Err(e),
                        Err(e) => return Err(e),
                    }
                    match listener.accept() {
                        // Someone else's connection would get the client's file.
                        Ok((_, from)) if plain(from).ip() != self.peer.ip() => (),
                        Ok((stream, _)) => break Ok(stream),
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => (),
                        Err(e) => break Err(e),
                    }
                }
            }
            // RFC 959 §5.2. Without PORT or PASV, the client waits at the port
            // that it talks from.
            other => {
                let to = match other {
                    Some(Channel::Active(to)) => to,
                    _ => self.peer,
                };
                let made = bu_inet::connect(to, Some(CONNECT));
                if made.is_ok() {
                    self.reply(&announce)?;
                }
                made
            }
        };
        Ok(made
            .and_then(|stream| stream.set_nonblocking(true).map(|()| stream))
            .map_err(fail))
    }

    fn data(&mut self, socket: TcpStream, size: Option<u64>) -> Data<'_> {
        Data {
            socket,
            limit: self.idle,
            control: &mut self.control,
            aborted: false,
            count: 0,
            size,
        }
    }

    pub(crate) fn retrieve(
        &mut self,
        text: &[u8],
        own: &[u8],
        restart: Option<u64>,
    ) -> io::Result<Reply> {
        let file = path(own);
        // A look before the open: that of a pipe would wait for a writer.
        let opened = fs::metadata(file).and_then(|meta| match meta.is_file() {
            true => File::open(file).map(|file| Some((file, meta.len()))),
            false => Ok(None),
        });
        let (mut input, size) = match opened {
            Ok(Some(pair)) => pair,
            Ok(None) => return Ok(say("550", &[text, b": not a plain file."])),
            Err(e) => return Ok(refuse("550", text, &e)),
        };
        let ascii = self.kind == Kind::Ascii;
        if let Some(sent) = restart {
            match resume(&mut input, sent, ascii) {
                Ok(true) => (),
                Ok(false) => return Ok(too_far(sent, text)),
                Err(e) => return Ok(refuse("550", text, &e)),
            }
        }
        let socket = match self.open(own, Some(size))? {
            Ok(socket) => socket,
            Err(reply) => return Ok(reply),
        };
        let mut data = self.data(socket, Some(size));
        let result = send(&mut input, ascii, &mut data);
        let (count, stopped) = (data.count, data.aborted);
        drop(data);
        self.note("get", own, format!(" = {count} bytes").as_bytes());
        Ok(match result {
            _ if stopped => STOPPED.to_vec(),
            Ok(()) => say("226", &[b"Transfer complete."]),
            Err(Fault::File(e)) => refuse("551", b"Error on input file", &e),
            Err(Fault::Net(e)) => refuse("426", b"Data connection", &e),
            Err(Fault::Stopped) => STOPPED.to_vec(),
        })
    }

    pub(crate) fn store(
        &mut self,
        verb: &'static str,
        text: &[u8],
        own: &[u8],
        restart: Option<u64>,
    ) -> io::Result<Reply> {
        // What is appended goes to the end, wherever REST points, and one at 0
        // is no restart.
        let restart = restart.filter(|&at| verb == "STOR" && at > 0);
        let ascii = self.kind == Kind::Ascii;
        let mut name = own.to_vec();
        let mut options = OpenOptions::new();
        // To resume a text file, its line ends have to be counted.
        options.write(true).read(ascii && restart.is_some());
        let opened = if verb == "STOU" {
            options.create_new(true);
            let mut next = 1;
            loop {
                match options.open(path(&name)) {
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists && next < 1000 => {
                        name = [own, format!(".{next}").as_bytes()].concat();
                        next += 1;
                    }
                    result => break result,
                }
            }
        } else {
            match fs::metadata(path(&name)) {
                // The open of a pipe would wait for a reader.
                Ok(meta) if !meta.is_file() && !meta.is_dir() => {
                    return Ok(say("553", &[text, b": not a plain file."]))
                }
                _ => (),
            }
            options.create(restart.is_none());
            options.append(verb == "APPE");
            options.truncate(false);
            options.open(path(&name))
        };
        let mut output = match opened {
            Ok(output) => output,
            Err(e) => return Ok(refuse("553", text, &e)),
        };
        if let Some(sent) = restart {
            match resume(&mut output, sent, ascii) {
                Ok(true) => (),
                // A gap would leave a file that looks whole and is not.
                Ok(false) => return Ok(too_far(sent, text)),
                Err(e) => return Ok(refuse("553", text, &e)),
            }
        }
        let socket = match self.open(&name, None)? {
            Ok(socket) => socket,
            Err(reply) => return Ok(reply),
        };
        let fresh = verb == "STOR" && restart.is_none();
        let mut data = self.data(socket, None);
        let result = receive(&mut data, ascii, &mut output, fresh);
        let (count, stopped) = (data.count, data.aborted);
        drop(data);
        let what = if verb == "APPE" { "append" } else { "put" };
        self.note(what, &name, format!(" = {count} bytes").as_bytes());
        Ok(match result {
            _ if stopped => STOPPED.to_vec(),
            Ok(bare) => {
                let mut reply = Vec::new();
                if bare > 0 {
                    write!(
                        reply,
                        "226- WARNING! {bare} bare linefeeds received in ASCII mode\r\n   \
                         File may not have transferred correctly.\r\n"
                    )?;
                }
                let unique = [b" (unique file name:", &name[..], b")"].concat();
                let unique = if verb == "STOU" { &unique[..] } else { b"" };
                reply.extend(say("226", &[b"Transfer complete", unique, b"."]));
                reply
            }
            Err(Fault::File(e)) => refuse("452", b"Error writing file", &e),
            Err(Fault::Net(e)) => refuse("426", b"Data Connection", &e),
            Err(Fault::Stopped) => STOPPED.to_vec(),
        })
    }

    pub(crate) fn list(&mut self, verb: &'static str, text: &[u8]) -> io::Result<Reply> {
        // NLST with an option is a list of ls, and without one plain names.
        let options = text.starts_with(b"-") && fs::symlink_metadata(path(text)).is_err();
        let names = match verb {
            "NLST" if !options => match listing::names(text, &self.place) {
                Ok(names) => Some(names),
                Err(e) if e.raw_os_error().is_none() => {
                    return Ok(say("550", &[e.to_string().as_bytes(), b"."]))
                }
                Err(e) => return Ok(refuse("550", text, &e)),
            },
            "MLSD" => match self.machine_list(text) {
                Ok(lines) => Some(lines),
                Err(e) => return Ok(refuse("550", text, &e)),
            },
            _ => None,
        };
        let what: &[u8] = match verb {
            "MLSD" => b"MLSD",
            _ if names.is_some() => b"file list",
            _ => b"/bin/ls",
        };
        let socket = match self.open(what, None)? {
            Ok(socket) => socket,
            Err(reply) => return Ok(reply),
        };
        // MLSD has its line ends already, whatever the type.
        let ascii = self.kind == Kind::Ascii && verb != "MLSD";
        // The connection borrows the session, so the list has its own copies.
        let (place, zone) = (self.place.clone(), self.zone.clone());
        let mut data = self.data(socket, None);
        let lines = Lines {
            ascii,
            broken: false,
            out: &mut data,
        };
        let mut out = io::BufWriter::with_capacity(BLOCK, lines);
        let result = match names {
            Some(names) => out.write_all(&names),
            None => listing::Ls::new(verb == "LIST", &zone, &place).run(text, &mut out),
        }
        .and_then(|()| out.flush());
        drop(out);
        let stopped = data.aborted;
        drop(data);
        Ok(match result {
            _ if stopped => STOPPED.to_vec(),
            Ok(()) => say("226", &[b"Transfer complete."]),
            Err(e) => refuse("426", b"Data connection", &e),
        })
    }

    fn machine_list(&self, text: &[u8]) -> io::Result<Vec<u8>> {
        let own = super::names::untilde(text, &self.place);
        let place = if text.is_empty() {
            Path::new(".")
        } else {
            path(&own)
        };
        let mut lines = Vec::new();
        for entry in fs::read_dir(place)? {
            let entry = entry?;
            let name = entry.file_name();
            // A name with a line end in it cannot be told in this list.
            if name.as_bytes().iter().any(|b| matches!(b, b'\r' | b'\n')) {
                continue;
            }
            let file = entry.path();
            if let Ok(meta) = fs::metadata(&file).or_else(|_| fs::symlink_metadata(&file)) {
                self.describe(&meta, name.as_bytes(), &mut lines);
            }
        }
        Ok(lines)
    }
}

/// Lines on their way out, with the line ends of the type.
struct Lines<'a, 'b> {
    ascii: bool,
    /// After an error, the buffer in front of this must not try again.
    broken: bool,
    out: &'a mut Data<'b>,
}
impl Write for Lines<'_, '_> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.broken {
            return Err(io::ErrorKind::BrokenPipe.into());
        }
        let result = if self.ascii {
            self.out.write_all(&to_network(bytes))
        } else {
            self.out.write_all(bytes)
        };
        self.broken = result.is_err();
        result.map(|()| bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}

fn to_network(text: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.len() + text.len() / 16);
    for line in text.split_inclusive(|&b| b == b'\n') {
        match line.strip_suffix(b"\n") {
            Some(line) => {
                out.extend(line);
                out.extend(b"\r\n");
            }
            None => out.extend(line),
        }
    }
    out
}

fn send(input: &mut File, ascii: bool, data: &mut Data<'_>) -> Result<(), Fault> {
    let mut buffer = vec![0; BLOCK];
    loop {
        let count = match input.read(&mut buffer) {
            Ok(0) => return Ok(()),
            Ok(count) => count,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(Fault::File(e)),
        };
        let sent = if ascii {
            data.write_all(&to_network(&buffer[..count]))
        } else {
            data.write_all(&buffer[..count])
        };
        sent.map_err(|e| {
            if data.aborted {
                Fault::Stopped
            } else {
                Fault::Net(e)
            }
        })?;
    }
}

/// The result is the number of line feeds that came without a carriage return.
/// A `fresh` file loses what it had only when the client has sent something, or
/// has said that there is nothing. Until then ABOR, or a connection that breaks,
/// leaves it as it was.
fn receive(
    data: &mut Data<'_>,
    ascii: bool,
    output: &mut File,
    mut fresh: bool,
) -> Result<u64, Fault> {
    let mut buffer = vec![0; BLOCK];
    let mut text = FromNetwork::default();
    let mut lines = Vec::new();
    loop {
        let count = match data.read(&mut buffer) {
            Ok(count) => count,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) if data.aborted => return Err(Fault::Stopped),
            Err(e) => return Err(Fault::Net(e)),
        };
        if std::mem::take(&mut fresh) {
            output.set_len(0).map_err(Fault::File)?;
        }
        let bytes = if ascii {
            lines.clear();
            text.take(&buffer[..count], &mut lines);
            if count == 0 && text.open {
                lines.push(b'\r');
            }
            &lines[..]
        } else {
            &buffer[..count]
        };
        output.write_all(bytes).map_err(Fault::File)?;
        if count == 0 {
            return Ok(text.bare);
        }
    }
}

#[test]
fn text_from_the_network_keeps_lone_carriage_returns() {
    let mut text = FromNetwork::default();
    let mut out = Vec::new();
    for part in [b"a\rb\r".as_slice(), b"\r\nc\n\r", b"\0d\r", b"\n"] {
        text.take(part, &mut out);
    }
    assert_eq!(out, b"a\rb\r\nc\n\rd\n");
    assert_eq!(text.bare, 1);
}

#[test]
fn addresses_of_all_kinds_are_read() {
    let six = SocketAddr::new(std::net::Ipv6Addr::LOCALHOST.into(), 2 * 256 + 3);
    assert_eq!(extended(b"|2|::1|515|"), Ok(Some(six)));
    assert_eq!(extended(b"|1|::1|515|"), Ok(None));
    assert_eq!(extended(b"|3|::1|515|"), Err(()));
    assert_eq!(
        long(b"6,16,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,1,2,2,3"),
        Some(six)
    );
    assert_eq!(long(b"4,200,1,2,3,4,2,2,3"), None);
}
