//! ftp:// and ftps:// (RFC 959, with EPSV and EPRT from RFC 2428, SIZE and MDTM
//! from RFC 3659, and TLS as in RFC 4217) and tftp:// (RFC 1350). The command sequence follows the
//! reference's: log in, PWD, one CWD for each directory of the path, then EPSV
//! (or PASV), TYPE, and the transfer.
use super::{
    body::{self, Cursor, PIECE},
    connect::{self, Cable, Connection, Found, Place, Stream},
    flow::{self, Flow},
    message, meter,
    options::{ports, Options},
    origin::{self, Origin},
    output::{How, FULL},
    report::Report,
    route, split, tls, trace,
    transfer::{duration, held, sending, transport, Counted, Shared, Try, LARGE, TIME},
    Error, Result, BAD,
};
use bu_http::url::{decode, Url};
use bu_tls::{Client, Session};
use std::{
    cell::Cell,
    io::{self, BufRead, BufReader, Read, Write},
    net::{IpAddr, SocketAddr, TcpListener},
    sync::Arc,
    time::{Duration, Instant},
};

const WEIRD: Error = (8, "Weird server reply");
const MISSING: Error = (78, "The file does not exist");
const CWD: Error = (9, "Server denied you to change to the given directory");
pub(crate) const LEVEL: Error = (64, "Requested SSL level failed");
const URL: Error = (3, "URL rejected: Malformed input to a URL function");

/// A connection of the session, in the clear or with TLS.
enum Talk {
    Clear(Cable),
    Secure(Box<Client<connect::Wire>>),
}
impl Talk {
    /// Whether nothing is there to read, not even the end.
    fn quiet(&mut self) -> bool {
        match self {
            Self::Clear(cable) => cable.quiet(),
            Self::Secure(client) => client.quiet(),
        }
    }
}
impl Read for Talk {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Clear(cable) => cable.read(buf),
            Self::Secure(client) => client.read(buf),
        }
    }
}
impl Write for Talk {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        match self {
            Self::Clear(cable) => cable.write(bytes),
            Self::Secure(client) => client.write(bytes),
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Clear(cable) => cable.flush(),
            Self::Secure(client) => client.flush(),
        }
    }
}

/// The connection of a session, which can serve several transfers, and what the
/// server remembers from one to the next.
pub(crate) struct Kept {
    input: BufReader<Talk>,
    /// What is below `input`: the way through the proxies, and the connection
    /// that it takes.
    cable: Cable,
    line: Connection,
    key: Key,
    id: u64,
    /// The name of the server in the URL.
    host: String,
    /// Whether the data connections have TLS too.
    private: bool,
    /// The directory after the login.
    entry: Option<Vec<u8>>,
    /// The way from there to the directory of the session, or None if a step of
    /// it failed.
    dir: Option<Vec<u8>>,
    /// The type of the transfers, once a command chose one.
    binary: Option<bool>,
    /// The server refused EPSV, or EPRT.
    old: (bool, bool),
    sessions: Arc<tls::Sessions>,
    /// Whether the server learns that the session is over.
    farewell: bool,
}
/// Which transfers can share a session: those to one place with the same
/// protocol, login, and options about both.
#[derive(PartialEq)]
struct Key {
    name: String,
    place: Place,
    login: (Vec<u8>, Vec<u8>),
    options: Vec<crate::options::Given>,
}
const SHAPE: &[&str] = &[
    "ftp-account",
    "ftp-alternative-to-user",
    "ftp-ssl-ccc",
    "ftp-ssl-ccc-mode",
    "ftp-ssl-control",
    // The server knows the client by the start of the connection.
    "haproxy-clientip",
    "haproxy-protocol",
    "krb",
    "ssl",
    "ssl-reqd",
];
impl Kept {
    /// Whether the session can serve another transfer, as far as this side can
    /// tell. A server that has something to say ends it.
    fn fit(&mut self) -> bool {
        let input = &mut self.input;
        let read = input.buffer().is_empty();
        read && self.line.idle(|| input.get_mut().quiet())
    }
}
impl Drop for Kept {
    fn drop(&mut self) {
        self.sessions.forget(self.id);
        if !self.farewell {
            return;
        }
        trace::hush(true);
        if self.input.get_mut().write_all(b"QUIT\r\n").is_ok() {
            // Its answer is of no interest, but a connection that ends before it
            // looks like a failure from there.
            let soon = Instant::now().checked_add(Duration::from_secs(1));
            let end = self.line.deadline.get();
            self.line.until(soon.into_iter().chain(end).min());
            let _ = bu_ftp::reply(&mut self.input, &mut Vec::new());
        }
        trace::hush(false);
    }
}

/// A session during one transfer.
struct Control<'a> {
    kept: Kept,
    /// The connection of the data.
    data: Option<Connection>,
    /// The bytes of what the proxies said before the data connection.
    answered: Cell<u64>,
    url: &'a Url,
    opts: &'a Options,
    shared: &'a Shared,
    /// Whether the server is the one of the user, and not one that a redirect
    /// names.
    own: bool,
    dump: &'a crate::plan::Dump,
    /// The code of the last reply, for %{http_code}.
    code: u16,
    /// Whether the session is over, as when only a part of a file came.
    cut: bool,
    /// Whether the session can go on, whatever the error is.
    intact: bool,
    /// Whether the server answered in this transfer, and did more than to say
    /// that it ends the session.
    heard: bool,
}
/// The data connection, with the session of TLS to take up again, once the
/// server is ready for that.
struct Second(Cable, Connection, Option<Box<Session>>);
/// The data connection, or the place where the server opens it.
enum Data {
    Open(Box<Second>),
    Awaited(TcpListener),
}
impl Control<'_> {
    fn secured(&self) -> bool {
        matches!(self.kept.input.get_ref(), Talk::Secure(_))
    }
    fn peer(&self) -> tls::Peer<'_> {
        tls::Peer {
            side: tls::Side::Server,
            inner: self
                .kept
                .key
                .place
                .path
                .proxies
                .iter()
                .any(|proxy| proxy.secure),
            own: self.own,
            server: (&self.url.host, self.url.port),
            protocols: &[],
            sessions: &self.shared.sessions,
            only: Some(self.kept.id),
        }
    }
    /// Start TLS on the connection of the session, `late` once the server has
    /// said something.
    fn cover(&mut self, late: bool, info: &mut Report) -> Result<()> {
        let wire = Box::new(self.kept.cable.clone());
        let client = tls::secure(self.opts, &self.peer(), wire, info);
        let client = client.map_err(|error| if late { slow(error) } else { error })?;
        self.kept.input = BufReader::new(Talk::Secure(Box::new(client)));
        info.secure += info.hop.elapsed();
        self.greet();
        Ok(())
    }
    fn greet(&self) {
        let (address, port) = &self.kept.line.remote;
        let address = String::from_utf8_lossy(address);
        let host = &self.kept.host;
        trace::info(&format!("Connected to {host} ({address}) port {port}"));
    }
    /// Agree on TLS for the data, and on none for the commands from here on if
    /// the user wants that (RFC 4217 sections 9 and 12.3).
    fn protect(&mut self) -> Result<()> {
        let opts = self.opts;
        let all = opts.has("ssl-reqd");
        let only = opts.has("ftp-ssl-control") && !all && !opts.has("ssl");
        self.send(b"PBSZ", Some(b"0"))?;
        let level: &[u8] = if only { b"C" } else { b"P" };
        let agreed = self.send(b"PROT", Some(level))?[0] == b'2';
        if !agreed && all {
            return Err(LEVEL);
        }
        self.kept.private = agreed && !only;
        if !opts.has("ftp-ssl-ccc") && opts.get("ftp-ssl-ccc-mode").is_none() {
            return Ok(());
        }
        if self.send(b"CCC", None)?[0] != b'2' {
            return Ok(());
        }
        if let Talk::Secure(client) = self.kept.input.get_mut() {
            let first = opts.get("ftp-ssl-ccc-mode") == Some(b"active");
            client.end(first).map_err(|e| match transport(e) {
                (28, _) => (28, "SSL shutdown timeout"),
                error => error,
            })?;
        }
        self.kept.input = BufReader::new(Talk::Clear(self.kept.cable.clone()));
        Ok(())
    }
    fn reply(&mut self) -> Result<Vec<u8>> {
        let mut lines = Vec::new();
        if self.kept.input.fill_buf().map_err(transport)?.is_empty() {
            // The original shows the last error of the system, which is left
            // from connecting when the server only went away.
            self.cut = self.kept.entry.is_some();
            return Err((56, "response reading failed (errno: 115)"));
        }
        let last = bu_ftp::reply(&mut self.kept.input, &mut lines).map_err(|e| {
            if e.kind() == io::ErrorKind::InvalidData {
                WEIRD
            } else {
                transport(e)
            }
        })?;
        for line in lines.split(|b| *b == b'\n').filter(|l| !l.is_empty()) {
            let line = [line, b"\r\n"].concat();
            if let Some(file) = &mut *held(self.dump) {
                file.write_all(&line).map_err(|_| FULL)?;
            }
            trace::answered(&line);
        }
        self.code = std::str::from_utf8(&last[..3])
            .ok()
            .and_then(|s| s.parse().ok())
            .ok_or(WEIRD)?;
        if self.code == 421 {
            // The server ends the session (RFC 959 section 4.2.2).
            trace::info("We got a 421 - timeout");
            self.cut = self.kept.entry.is_some();
            return Err((28, "Timeout was reached"));
        }
        self.heard = true;
        Ok(last)
    }
    fn send(&mut self, verb: &[u8], arg: Option<&[u8]>) -> Result<Vec<u8>> {
        let mut line = verb.to_vec();
        if let Some(arg) = arg {
            line.push(b' ');
            // RFC 959 section 4.1.3: IAC in a pathname is doubled (RFC 854).
            for &b in arg {
                line.push(b);
                if b == 255 {
                    line.push(b)
                }
            }
        }
        if line.iter().any(|b| matches!(b, 0 | 10 | 13)) {
            return Err(URL);
        }
        line.extend(b"\r\n");
        let stream = self.kept.input.get_mut();
        let sent = stream.write_all(&line).and_then(|()| stream.flush());
        sent.map_err(sending)?;
        trace::asked(&line);
        if verb == b"EPSV" || verb == b"PASV" && self.opts.lacks("epsv") {
            trace::info("Connect data stream passively");
        }
        self.reply()
    }
    /// The transfer is over, and what follows is about the session again.
    fn remember(&self) {
        let mut dir = String::from_utf8_lossy(self.kept.dir.as_deref().unwrap_or_default());
        if !dir.is_empty() && !dir.ends_with('/') {
            dir.to_mut().push('/');
        }
        trace::info(&format!("Remembering we are in dir \"{dir}\""));
    }
    /// Whether the server has an IPv4 address, or None if only a proxy knows.
    fn four(&self) -> Result<Option<bool>> {
        if self.kept.key.place.path.proxies.is_empty() {
            let peer = self.kept.line.peer().map_err(transport)?;
            return Ok(Some(peer.is_ipv4()));
        }
        let (host, _) = route::direct(self.opts, self.url)?;
        Ok(bu_inet::parse_ip(&host).map(|ip| ip.is_ipv4()))
    }
    /// Agree on a data connection for the transfer that starts now.
    fn data(&mut self, opts: &Options, info: &mut Report) -> Result<Data> {
        let data = self.agree(opts)?;
        // The original does not count one that the server opens.
        if matches!(data, Data::Open(_)) {
            info.connects += 1;
        }
        if info.connect.is_zero() {
            info.connect = info.start.elapsed();
        }
        Ok(data)
    }
    /// The same without the numbers. It has the same deadline as this connection.
    fn agree(&mut self, opts: &Options) -> Result<Data> {
        let place = match opts.last(&["ftp-port", "ftp-pasv"]) {
            Some("ftp-port") => opts.get("ftp-port"),
            _ => None,
        };
        if let Some(place) = place {
            return self.wait(opts, place).map(Data::Awaited);
        }
        let peer = self.kept.line.peer().map_err(transport)?;
        let bad = |code| message(13, format!("Bad PASV/EPSV response: {code}"));
        // PASV is for IPv4 alone. The proxy next to this side says nothing about the server.
        let known = self.four()?;
        let four = known != Some(false);
        // As the original does it, --disable-epsv is not for a proxy with an IPv6 address.
        let refused = self.kept.old.0 && four;
        if !(refused || opts.lacks("epsv") && known.unwrap_or(peer.is_ipv4())) {
            let line = self.send(b"EPSV", None)?;
            if line[0] == b'2' {
                const WEIRD: Error = (13, "Weirdly formatted EPSV reply");
                let port = bu_ftp::passive_port(&line).map_err(|_| WEIRD)?;
                match self.beside(peer, None, port) {
                    // A firewall may know the reply to PASV alone.
                    Err(error) if four && !matches!(error.0, 28 | 45) => {}
                    data => return data.map(|data| self.awaits(data)),
                }
            } else if !four {
                return Err(bad(self.code));
            }
            trace::info("Failed EPSV attempt. Disabling EPSV");
            self.kept.old.0 = true;
        }
        let line = self.send(b"PASV", None)?;
        if line[0] != b'2' {
            return Err(bad(self.code));
        }
        const WEIRD: Error = (13, "Weird server reply to PASV");
        let named = named(&line);
        let ip = if opts.lacks("ftp-skip-pasv-ip") {
            let own = named.and_then(|named| named.parse().ok());
            Some(own.ok_or(WEIRD)?)
        } else {
            if let Some(named) = named {
                let host = match self.kept.key.place.path.proxies.is_empty() {
                    true => self.kept.host.clone(),
                    false => String::from_utf8_lossy(&self.url.host).into(),
                };
                trace::info(&format!(
                    "Skip {named} for data connection, reuse {host} instead"
                ));
            }
            None
        };
        let port = bu_ftp::passive_port(&line).map_err(|_| WEIRD)?;
        let data = self.beside(peer, ip, port)?;
        Ok(self.awaits(data))
    }
    /// Connect to this port of the server or of the address that it names, the
    /// same way as the session. The result is the wire and its connection.
    fn beside(
        &self,
        mut peer: SocketAddr,
        ip: Option<IpAddr>,
        port: u16,
    ) -> Result<(Cable, Connection)> {
        let opts = self.opts;
        let (mut cable, data) = if self.kept.key.place.path.proxies.is_empty() {
            peer.set_port(port);
            ip.into_iter().for_each(|ip| peer.set_ip(ip));
            let ip = peer.ip();
            let known = Found::one(peer);
            let place = (ip.to_string().into(), port);
            if self.shared.names().insert(place, known).is_some() {
                trace::info(&format!("Hostname {ip} was found in DNS cache"));
            }
            trace::info(&format!("Connecting to {ip} ({ip}) port {port}"));
            let timeout = duration(opts.get("connect-timeout"))?;
            let data = self.kept.line.beside(peer, timeout)?;
            (Cable::new(Box::new(data.clone())), data)
        } else {
            let host = match ip {
                Some(ip) => ip.to_string().into(),
                None => route::direct(opts, self.url)?.0,
            };
            // Neither --connect-to nor the port of the URL is about this one.
            let mut path = self.kept.key.place.path.clone();
            path.instead = Some((host, port));
            let end = self.kept.line.deadline.get();
            let mut info = Report::new(b"");
            let mut head = Vec::new();
            let reached = connect::reach(
                opts,
                self.shared,
                self.url,
                &path,
                connect::Speech::Auto,
                end,
                &mut head,
                &mut info,
            )?;
            self.answered.set(self.answered.get() + info.answered);
            tunneled(opts, self.dump, &head)?;
            reached.connection.settle(opts, end);
            (Cable::new(reached.wire), reached.connection)
        };
        connect::introduce(opts, data.ends(), &mut cable)?;
        Ok((cable, data))
    }
    /// A data connection that waits for the server to agree.
    fn awaits(&self, (cable, data): (Cable, Connection)) -> Data {
        let session = self.recall(&data);
        Data::Open(Box::new(Second(cable, data, session)))
    }
    /// The session for TLS on a data connection. Without TLS, that is ready.
    fn recall(&self, data: &Connection) -> Option<Box<Session>> {
        if self.kept.private {
            return tls::recall(self.opts, &self.peer());
        }
        second(data);
        None
    }
    /// Tell the server where to connect, for -P.
    fn wait(&mut self, opts: &Options, place: &[u8]) -> Result<TcpListener> {
        const REFUSED: Error = (30, "Failed to do PORT");
        let own = self.kept.line.own().map_err(transport)?.ip();
        let (name, ports) = active(place);
        let ip = if name.is_empty() {
            own
        } else {
            let all = match bu_inet::parse_ip(name) {
                Some(ip) => Some(vec![ip]),
                None => origin::owned(name).or_else(|| origin::found(name)),
            };
            let all = all.unwrap_or_default();
            // A server that this side reached with IPv4 may have no IPv6.
            let four = self.four()?.unwrap_or(own.is_ipv4());
            let near = all.iter().find(|ip| ip.is_ipv4() == four);
            // The reference names the server here.
            let unknown = || connect::unknown(&self.url.host);
            *near.or(all.first()).ok_or_else(unknown)?
        };
        let listener = listen(ip, ports).or_else(|e| match e.kind() {
            // The address can be one that the network turns into this one.
            io::ErrorKind::AddrNotAvailable => listen(own, ports),
            _ => Err(e),
        });
        let listener = listener.map_err(|e| match e.kind() {
            io::ErrorKind::AddrInUse => (2, "bind() failed, we ran out of ports"),
            _ => REFUSED,
        })?;
        let port = listener.local_addr().map_err(|_| REFUSED)?.port();
        let (kind, digits) = match ip {
            IpAddr::V4(ip) => (1, Some(ip.octets())),
            IpAddr::V6(_) => (2, None),
        };
        if digits.is_none() || !(self.kept.old.1 || opts.lacks("eprt")) {
            let text = format!("|{kind}|{ip}|{port}|");
            if self.send(b"EPRT", Some(text.as_bytes()))?[0] == b'2' {
                trace::info("Connect data stream actively");
                return Ok(listener);
            }
            self.kept.old.1 = true;
        }
        let Some([a, b, c, d]) = digits else {
            return Err(REFUSED);
        };
        let text = format!("{a},{b},{c},{d},{},{}", port >> 8, port & 255);
        match self.send(b"PORT", Some(text.as_bytes()))?[0] {
            b'2' => {
                trace::info("Connect data stream actively");
                Ok(listener)
            }
            _ => Err(REFUSED),
        }
    }
    /// The data connection, once the server agreed to the transfer.
    fn open(&self, data: Data) -> Result<Second> {
        match data {
            Data::Open(data) => Ok(*data),
            Data::Awaited(listener) => {
                trace::info("Ready to accept data connection from server");
                let data = self.kept.line.accept(&listener)?;
                trace::info("Connection accepted from server");
                let session = self.recall(&data);
                Ok(Second(Cable::new(Box::new(data.clone())), data, session))
            }
        }
    }
    /// Start TLS on a data connection, if the session has agreed on that. It
    /// takes up the session of this connection, which shows the server that
    /// both have the same client. The time for connecting counts from here once
    /// more.
    fn start(&mut self, Second(cable, data, session): Second, info: &mut Report) -> Result<Talk> {
        self.data = Some(data.clone());
        info.ready = info.start.elapsed();
        if !self.kept.private {
            return Ok(Talk::Clear(cable));
        }
        let wire = Box::new(cable);
        let end = data.deadline.get();
        let soon = Instant::now().checked_add(connect::patience(self.opts)?);
        data.until(soon.into_iter().chain(end).min());
        let client = tls::resume(self.opts, &self.peer(), session, wire, info);
        data.until(end);
        let client = client.map_err(slow)?;
        second(&data);
        Ok(Talk::Secure(Box::new(client)))
    }
    /// Tell the server that the data is complete. With TLS, what it still sends
    /// has to be read, or the system could throw away data on its way.
    fn finish(&mut self, data: Talk) {
        const WAIT: Duration = Duration::from_secs(2);
        // The connection closes with the last of its users.
        if let (Talk::Secure(mut client), Some(line)) = (data, self.data.take()) {
            let end = line.deadline.get();
            let soon = Instant::now().checked_add(WAIT);
            line.until(soon.into_iter().chain(end).min());
            let _ = client.end(true);
            line.until(end);
        }
    }
    fn binary(&mut self, on: bool) -> Result<()> {
        if self.kept.binary == Some(on) {
            return Ok(());
        }
        match self.send(b"TYPE", Some(if on { b"I" } else { b"A" }))?[0] {
            b'2' => {
                self.kept.binary = Some(on);
                Ok(())
            }
            _ => Err((17, "Couldn't set the transfer type")),
        }
    }
    /// Send the commands of -Q that go to this point of the session: "-" is
    /// after the transfer, and "+" right before it.
    fn quote(&mut self, opts: &Options, point: Option<u8>) -> Result<()> {
        for command in opts.all("quote") {
            let (own, rest) = match command.split_first() {
                Some((sign @ (b'-' | b'+'), rest)) => (Some(*sign), rest),
                _ => (None, command),
            };
            if own != point {
                continue;
            }
            // A star lets the command fail.
            let (free, rest) = match rest.strip_prefix(b"*") {
                Some(rest) => (true, rest),
                None => (false, rest),
            };
            let reply = self.send(rest, None)?;
            if reply[0] >= b'4' && !free {
                let text = match point {
                    Some(b'-') => {
                        let rest = String::from_utf8_lossy(rest);
                        format!("QUOT string not accepted: {rest}")
                    }
                    _ => format!("QUOT command failed with {}", self.code),
                };
                return Err(message(21, text));
            }
        }
        Ok(())
    }
}

/// Give -D what the proxies said to the requests for a tunnel.
pub(crate) fn tunneled(opts: &Options, dump: &crate::plan::Dump, head: &[u8]) -> Result<()> {
    match &mut *held(dump) {
        Some(file) if !opts.has("suppress-connect-headers") => {
            file.write_all(head).map_err(|_| FULL)
        }
        _ => Ok(()),
    }
}
/// A handshake in the middle of the session took too long.
fn slow(error: Error) -> Error {
    match error {
        TIME => (28, "connect timeout"),
        error => error,
    }
}
/// Tell that a data connection is there.
fn second(data: &Connection) {
    let (ip, port) = &data.remote;
    let ip = String::from_utf8_lossy(ip);
    trace::info(&format!("Connected 2nd connection to {ip} port {port}"));
}
/// The parts of -P: an interface or a host, empty for the address of the
/// session, and the ports to choose from.
fn active(place: &[u8]) -> (&[u8], (u16, u16)) {
    // As in the reference, a single port is no range and counts for nothing.
    let range = |text: &[u8]| ports(text).filter(|_| text.contains(&b'-'));
    if place == b"-" {
        return (b"", (0, 0));
    } else if bu_inet::parse_ip(place).is_some() {
        return (place, (0, 0));
    }
    let (name, rest) = match place.strip_prefix(b"[") {
        Some(inner) => {
            let (name, rest) = split(inner, b']');
            (name, rest.strip_prefix(b":").unwrap_or(rest))
        }
        None => split(place, b':'),
    };
    (name, range(rest).unwrap_or_default())
}
/// Wait for the server at the first of the ports that is free.
fn listen(ip: IpAddr, (first, last): (u16, u16)) -> io::Result<TcpListener> {
    let mut port = first;
    loop {
        match TcpListener::bind(SocketAddr::new(ip, port)) {
            Err(e) if e.kind() == io::ErrorKind::AddrInUse && port < last => port += 1,
            listener => return listener,
        }
    }
}
/// The address in a reply to PASV.
fn named(line: &[u8]) -> Option<String> {
    let text = std::str::from_utf8(line).ok()?;
    let numbers = text.split_once('(')?.1.split(',').take(4);
    Some(numbers.collect::<Vec<_>>().join("."))
}

/// "A-B", "A-", or "-B" of a file with this size: the first byte and how many
/// bytes, if limited.
fn range(opts: &Options, size: Option<u64>) -> Result<(u64, Option<u64>)> {
    let Some(spec) = opts.get("range") else {
        return Ok((0, None));
    };
    let (a, b) = split(spec, b'-');
    let number = |s: &[u8]| {
        std::str::from_utf8(s)
            .ok()
            .filter(|s| s.bytes().all(|c| c.is_ascii_digit()))
            .and_then(|s| s.parse::<u64>().ok())
            .ok_or(BAD)
    };
    if a.is_empty() {
        let count = number(b)?;
        let size = size.ok_or((31, "Couldn't use REST"))?;
        return Ok((size.saturating_sub(count), Some(count.min(size))));
    }
    let start = number(a)?;
    if b.is_empty() {
        return Ok((start, None));
    }
    let end = number(b)?;
    Ok((start, Some(end.checked_sub(start).ok_or(BAD)? + 1)))
}

fn mdtm(line: &[u8]) -> Option<String> {
    let s = std::str::from_utf8(line.get(4..18)?).ok()?;
    if !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let text = format!(
        "{}-{}-{} {}:{}:{}",
        &s[..4],
        &s[4..6],
        &s[6..8],
        &s[8..10],
        &s[10..12],
        &s[12..]
    );
    let zone = bu_time::Zone::utc();
    let t = zone
        .parse(&text, bu_time::Timestamp::new(0, 0).ok()?)
        .ok()?;
    zone.format(t, "%a, %d %b %Y %H:%M:%S GMT").ok()
}

/// A session with the server of a URL: one that waits, or a new one, which is
/// not logged in yet. The second value tells which.
fn found(this: &mut Try, url: &Url, name: &str) -> Result<(Kept, bool)> {
    let opts = this.opts;
    let path = route::through(opts, url, name)?;
    this.info.proxied = !path.proxies.is_empty();
    let login = this.login(url)?;
    let key = Key {
        name: name.into(),
        place: Place::new(opts, url, path, !this.away)?,
        login: login.unwrap_or_else(|| (b"anonymous".to_vec(), b"ftp@example.com".to_vec())),
        options: opts.uses(SHAPE).collect(),
    };
    let at = this.pool.2.iter().rposition(|kept| kept.key == key);
    if let Some(mut kept) = at.map(|at| this.pool.2.remove(at)) {
        if kept.fit() {
            trace::connection(kept.id);
            this.info.connection = Some(kept.id);
            let host = &kept.host;
            trace::info(&format!(
                "Re-using existing {name}: connection with host {host}"
            ));
            kept.line.settle(opts, this.deadline);
            return Ok((kept, true));
        }
        kept.farewell = false;
    }
    let id = this.shared.connection();
    trace::connection(id);
    this.info.connection = Some(id);
    let mut head = Vec::new();
    let reached = connect::reach(
        opts,
        this.shared,
        url,
        &key.place.path,
        connect::Speech::Auto,
        this.deadline,
        &mut head,
        this.info,
    );
    tunneled(opts, &this.job.plan.dump, &head)?;
    let connect::Reached {
        wire,
        connection,
        name: host,
        ..
    } = reached?;
    let mut cable = Cable::new(wire);
    connect::introduce(opts, connection.ends(), &mut cable)?;
    let kept = Kept {
        input: BufReader::new(Talk::Clear(cable.clone())),
        cable,
        line: connection,
        key,
        id,
        host: String::from_utf8_lossy(&host).into(),
        private: false,
        entry: None,
        dir: Some(Vec::new()),
        binary: None,
        old: (false, false),
        sessions: this.shared.sessions.clone(),
        farewell: false,
    };
    Ok((kept, false))
}
pub(crate) fn ftp(this: &mut Try, url: &Url, name: &str) -> Result<()> {
    /// The most sessions that wait for another transfer.
    const MOST: usize = 5;
    let (kept, again) = found(this, url, name)?;
    this.info.reached = true;
    (this.info.remote, this.info.local) = kept.line.ends();
    let plan = this.job.plan.clone();
    let mut control = Control {
        kept,
        data: None,
        answered: Cell::new(0),
        url,
        opts: this.opts,
        shared: this.shared,
        own: !this.away,
        dump: &plan.dump,
        code: 0,
        cut: false,
        intact: false,
        heard: false,
    };
    let result = session(this, url, &mut control, again);
    let ended = matches!(result, Err((55 | 56, _))) || control.code == 421;
    if again && ended && !control.heard {
        // The server ended the session just as this transfer came to it.
        trace::info("Connection died, retrying a fresh connect (retry count: 1)");
        drop(control);
        return ftp(this, url, name);
    }
    this.info.status = control.code;
    this.info.answered += control.answered.get();
    // Whether the session can go on, as after an error about a file.
    let mut lasts = !control.cut;
    if let Err((code, text)) = &result {
        let about_file = control.intact || matches!(code, 13 | 19 | 25 | 30 | 36 | 78);
        lasts = about_file || matches!(code, 9 | 21) && !text.starts_with("QUOT command");
        this.info.ended = lasts || *code == 21 || control.cut;
        if this.info.ended && *code != 28 {
            trace::info(text);
        }
        if about_file {
            control.remember();
        }
        if !this.info.ended {
            return result;
        }
    }
    let mut kept = control.kept;
    let (id, host) = (kept.id, &kept.host);
    trace::info(&if lasts {
        format!("Connection #{id} to host {host} left intact")
    } else {
        format!("shutting down connection #{id}")
    });
    kept.farewell = true;
    // Without the first directory, there is no way back to it.
    if lasts && kept.entry.is_some() {
        let pool = &mut this.pool.2;
        if pool.len() == MOST {
            pool.remove(0);
        }
        pool.push(kept);
    }
    result
}

/// Log in, and give the directory of the user to %{ftp_entry_path}.
fn enter(opts: &Options, c: &mut Control, info: &mut Report) -> Result<()> {
    let implicit = info.scheme == Some("ftps");
    if implicit {
        c.cover(false, info)?;
    } else {
        c.greet();
    }
    if c.reply()?[0] != b'2' {
        return Err(WEIRD);
    }
    let (try_it, all) = (opts.has("ssl"), opts.has("ssl-reqd"));
    let wanted = try_it || all || opts.has("ftp-ssl-control");
    if wanted && !implicit {
        for kind in [b"SSL", b"TLS"] {
            if c.send(b"AUTH", Some(kind))?[0] == b'2' {
                // What came with the reply came from no one in particular.
                if !c.kept.input.buffer().is_empty() {
                    return Err(WEIRD);
                }
                c.cover(true, info)?;
                break;
            }
        }
        if !c.secured() && (all || !try_it) {
            return Err(LEVEL);
        }
    }
    if opts.has("krb") {
        // No password goes out in the place of a ticket.
        trace::info("Trying mechanism GSSAPI...");
        if !matches!(c.send(b"AUTH", Some(b"GSSAPI"))?[0], b'2' | b'3') {
            trace::info("server does not support the security extensions");
        }
        return Err((8, "secure login failed"));
    }
    let login = c.kept.key.login.clone();
    let mut reply = c.send(b"USER", Some(&login.0))?;
    if reply[0] >= b'4' {
        if let Some(other) = opts.get("ftp-alternative-to-user") {
            reply = c.send(other, None)?;
        }
    }
    if reply.starts_with(b"331") {
        reply = c.send(b"PASS", Some(&login.1))?;
    }
    if reply.starts_with(b"332") {
        let Some(account) = opts.get("ftp-account") else {
            return Err((67, "ACCT requested but none available"));
        };
        reply = c.send(b"ACCT", Some(account))?;
        if reply[0] != b'2' {
            return Err((11, "ACCT rejected by server"));
        }
    }
    if reply[0] != b'2' {
        let code = c.code;
        return Err(message(67, format!("Access denied: {code}")));
    }
    if c.secured() {
        c.protect()?;
    }
    let place = c.send(b"PWD", None)?;
    if place.starts_with(b"257 ") {
        info.entry = quoted(&place);
        if let Some(entry) = &info.entry {
            let entry = String::from_utf8_lossy(entry);
            trace::info(&format!("Entry path is '{entry}'"));
        }
        c.kept.entry = info.entry.clone();
    }
    Ok(())
}
/// The name in a reply, where a quote that is a part of it comes twice (RFC 959
/// appendix II).
fn quoted(line: &[u8]) -> Option<Vec<u8>> {
    let mut rest = split(line, b'"').1.iter();
    let mut name = Vec::new();
    loop {
        match rest.next()? {
            b'"' if rest.as_slice().first() == Some(&b'"') => name.extend(rest.next()),
            b'"' => return Some(name),
            other => name.push(*other),
        }
    }
}
/// The path of a URL up to a ";type=X", and that letter as a small one. Any other letter
/// than a and d stands for the bytes as they are. What comes after a question mark is no part
/// of the path, as in the reference.
fn kind(url: &Url) -> (Vec<u8>, Option<u8>) {
    const WORD: &[u8] = b";type=";
    let path = url.path().strip_prefix(b"/").unwrap_or_default();
    let Some(at) = path.windows(WORD.len()).position(|part| part == WORD) else {
        return (decode(path), None);
    };
    let letter = path.get(at + WORD.len());
    let letter = letter.map_or(b'i', |b| b.to_ascii_lowercase());
    (decode(&path[..at]), Some(letter))
}
/// The directories of a path to go to, and the name of the file there.
fn route(opts: &Options, path: &[u8]) -> (Vec<Vec<u8>>, Vec<u8>) {
    let mut parts: Vec<&[u8]> = path.split(|b| *b == b'/').collect();
    let file = parts.pop().unwrap_or_default();
    let mut names = Vec::new();
    for (at, dir) in parts.iter().enumerate() {
        match dir {
            [] if at == 0 => names.push(b"/".to_vec()),
            [] => {}
            _ => names.push(dir.to_vec()),
        }
    }
    let file = file.to_vec();
    match opts.get("ftp-method") {
        Some(b"nocwd") => {
            names.push(file);
            return (Vec::new(), joined(&names));
        }
        Some(b"singlecwd") if !names.is_empty() => names = vec![joined(&names)],
        _ => {}
    }
    (names, file)
}
fn walk(opts: &Options, names: &[Vec<u8>], c: &mut Control) -> Result<()> {
    for name in names {
        if c.send(b"CWD", Some(name))?[0] == b'2' {
            continue;
        }
        let makes = opts.has("ftp-create-dirs") && name != b"/";
        if !makes {
            return Err(CWD);
        }
        c.send(b"MKD", Some(name))?;
        if c.send(b"CWD", Some(name))?[0] != b'2' {
            return Err(CWD);
        }
    }
    Ok(())
}
/// Names as one path, where the first can be the root.
fn joined(names: &[Vec<u8>]) -> Vec<u8> {
    let text = names.join(&b'/');
    match text.strip_prefix(b"//") {
        Some(rest) => [b"/", rest].concat(),
        None => text,
    }
}

/// One transfer of a session, which had others before if `again` is true.
fn session(this: &mut Try, url: &Url, c: &mut Control, again: bool) -> Result<()> {
    let opts = this.opts;
    if !again {
        enter(opts, c, this.info)?;
        // The time for connecting covers all of that.
        c.kept.line.settle(opts, this.deadline);
    }
    let (path, kind) = kind(url);
    let (dirs, file) = route(opts, &path);
    let dir = Some(joined(&dirs));
    let same = c.kept.dir == dir;
    if same {
        trace::info("Request has same path as previous transfer");
    }
    c.quote(opts, None)?;
    if !same {
        // Until all of the way worked, no one knows where the session is.
        c.kept.dir = None;
        if again && dirs.first().is_none_or(|name| name != b"/") {
            let entry = c.kept.entry.clone();
            if c.send(b"CWD", entry.as_deref())?[0] != b'2' {
                return Err(CWD);
            }
        }
        walk(opts, &dirs, c)?;
        c.kept.dir = dir;
    }
    let ascii = match kind {
        Some(kind) => kind == b'a',
        None => opts.has("use-ascii"),
    };
    let names = opts.has("list-only") || kind == Some(b'd');
    let offset = match this.sink.how {
        How::Resume(offset) => offset,
        _ => 0,
    };
    let done = if this.put {
        upload(this, &file, offset, ascii, c)
    } else if opts.has("head") {
        header(this, &file, ascii, c)
    } else if file.is_empty() || file.ends_with(b"/") || names {
        listing(this, &file, names, c)
    } else {
        download(this, &file, offset, ascii, c)
    };
    done?;
    c.quote(opts, Some(b'-'))
}

fn upload(this: &mut Try, file: &[u8], offset: u64, ascii: bool, c: &mut Control) -> Result<()> {
    let failed = |c: &Control| message(25, format!("Failed FTP upload: {}", c.code));
    let opts = this.opts;
    let body = this.body.map(|body| body.bytes.clone()).unwrap_or_default();
    let asks = opts.get("continue-at") == Some(b"-");
    // The rest of a text can depend on all of it.
    let flows = !(ascii && asks) && body.flow().is_some();
    let all = if flows {
        Default::default()
    } else {
        body.whole()?
    };
    if opts.has("remote-time") {
        // As the original does it, though nothing here depends on the answer.
        c.send(b"MDTM", Some(file))?;
    }
    pret(opts, c, b"STOR", Some(file))?;
    let data = c.data(opts, this.info)?;
    c.binary(!ascii)?;
    c.quote(opts, Some(b'+'))?;
    let mut lines = Vec::new();
    if ascii {
        lines = flow::lines(&all, &mut 0);
    }
    let (mut data, mut offset) = (data, offset);
    let mut rest = None;
    if asks {
        // The rest goes behind what the server has.
        let reply = c.send(b"SIZE", Some(file))?;
        offset = length(&reply).unwrap_or(0);
        let there = ..offset as usize;
        let looks = ascii && offset < lines.len() as u64 && all.get(there) != lines.get(there);
        if looks {
            // Servers keep the end of a line in a text as one byte or as two, so
            // the size alone can stand for two places in this file.
            rest = behind(this, file, &all, &lines, c)?;
            if rest.is_none() {
                trace::info("The file at the server does not tell where to resume in this one");
            }
        }
        let whole = match &rest {
            Some(rest) => rest.is_empty(),
            None => !flows && offset >= all.len() as u64 && offset > 0,
        };
        if whole {
            trace::info("File already completely uploaded");
            c.data = None;
            c.remember();
            return this.sink.finish();
        }
        if looks {
            pret(opts, c, b"STOR", Some(file))?;
            data = c.data(opts, this.info)?;
            c.binary(false)?;
        }
    }
    let mut bytes = all.get(offset as usize..).unwrap_or_default();
    if let Some(rest) = &rest {
        bytes = rest;
    } else if ascii {
        if offset > 0 {
            lines = flow::lines(bytes, &mut 0);
        }
        bytes = &lines;
    }
    let flow = body.flow().filter(|_| flows).map(|flow| match asks {
        true => flow.behind(offset),
        false => flow.after(offset),
    });
    let flow = flow.map(|flow| if ascii { flow.text() } else { flow });
    let begun = flow.as_ref().map_or(Ok(()), Flow::begin);
    begun.map_err(|error| match error.0 {
        26 => (31, "Failed to read data"),
        _ => error,
    })?;
    let verb: &[u8] = if opts.has("append") || offset > 0 {
        b"APPE"
    } else {
        b"STOR"
    };
    if c.send(verb, Some(file))?[0] != b'1' {
        return Err(failed(c));
    }
    let mut data = c.start(c.open(data)?, this.info)?;
    meter::upload(Some(bytes.len() as u64).filter(|_| flow.is_none()));
    let mut paced = bu_http::Paced::new(&mut data, opts.size("limit-rate"), this.deadline)
        .since(this.info.start);
    let (mut room, mut count) = (Vec::new(), 0);
    loop {
        let piece = match &flow {
            None => &bytes[count..bytes.len().min(count + PIECE)],
            Some(flow) => {
                room.resize(PIECE, 0);
                if let Some(line) = &c.data {
                    line.attend(flow).map_err(sending)?;
                }
                let got = flow.read(count as u64, &mut room).map_err(sending)?;
                &room[..got]
            }
        };
        if piece.is_empty() {
            break;
        }
        paced.write_all(piece).map_err(sending)?;
        trace::sent(piece);
        meter::sent(piece.len());
        count += piece.len();
        this.info.uploaded += piece.len() as u64;
        this.info.asked = this.info.uploaded;
    }
    c.finish(data);
    trace::info(&format!("upload completely sent off: {count} bytes"));
    c.remember();
    if c.reply()?[0] != b'2' {
        return Err(failed(c));
    }
    this.sink.finish()
}
/// What is still to come of a text whose first part the server has. The last
/// bytes there tell whether it keeps the lines as in `text` or as in `sent`,
/// which is what goes out. None if they are neither or no one may read them.
fn behind(
    this: &mut Try,
    file: &[u8],
    text: &[u8],
    sent: &[u8],
    c: &mut Control,
) -> Result<Option<Vec<u8>>> {
    const LAST: usize = 1 << 16;
    let opts = this.opts;
    pret(opts, c, b"RETR", Some(file))?;
    let data = c.data(opts, this.info)?;
    c.binary(true)?;
    let Some(size) = length(&c.send(b"SIZE", Some(file))?) else {
        return Ok(None);
    };
    let size = size as usize;
    let from = size.saturating_sub(LAST);
    if from > 0 && c.send(b"REST", Some(from.to_string().as_bytes()))?[0] != b'3' {
        return Ok(None);
    }
    if c.send(b"RETR", Some(file))?[0] != b'1' {
        return Ok(None);
    }
    let mut data = c.start(c.open(data)?, this.info)?;
    let mut last = Vec::new();
    let read = (&mut data).take(LAST as u64 + 1).read_to_end(&mut last);
    read.map_err(transport)?;
    c.finish(data);
    if c.reply()?[0] != b'2' {
        return Ok(None);
    }
    if text.get(from..size) == Some(&last) {
        return Ok(Some(flow::lines(&text[size..], &mut 0)));
    }
    let same = sent.get(from..size) == Some(&last);
    Ok(same.then(|| sent[size..].to_vec()))
}
/// The number in the reply to SIZE.
fn length(reply: &[u8]) -> Option<u64> {
    let size = reply.strip_prefix(b"213 ")?;
    std::str::from_utf8(size).ok()?.parse().ok()
}
/// Tell a distributed server what comes next, for --ftp-pret.
fn pret(opts: &Options, c: &mut Control, verb: &[u8], file: Option<&[u8]>) -> Result<()> {
    if !opts.has("ftp-pret") {
        return Ok(());
    }
    let text = match file {
        Some(file) => [verb, b" ", file].concat(),
        None => verb.to_vec(),
    };
    match c.send(b"PRET", Some(&text))?[0] {
        b'2' => Ok(()),
        _ => Err((84, "PRET command not accepted")),
    }
}

fn header(this: &mut Try, file: &[u8], ascii: bool, c: &mut Control) -> Result<()> {
    let opts = this.opts;
    if file.is_empty() {
        c.remember();
        return this.sink.finish();
    }
    let mut headers = Vec::new();
    let modified = c.send(b"MDTM", Some(file))?;
    if modified.starts_with(b"213 ") {
        if let Some(date) = mdtm(&modified) {
            headers.extend(format!("Last-Modified: {date}\r\n").bytes());
        }
    }
    c.binary(!ascii)?;
    c.quote(opts, Some(b'+'))?;
    let size = c.send(b"SIZE", Some(file))?;
    if size.starts_with(b"213 ") {
        headers.extend(b"Content-Length: ");
        headers.extend(&size[4..]);
        headers.extend(b"\r\n");
    } else if size.starts_with(b"550") {
        return Err(MISSING);
    }
    if c.send(b"REST", Some(b"0"))?[0] == b'3' {
        headers.extend(b"Accept-ranges: bytes\r\n");
    }
    c.remember();
    this.put(&headers)?;
    this.sink.finish()
}

fn listing(this: &mut Try, file: &[u8], names: bool, c: &mut Control) -> Result<()> {
    let opts = this.opts;
    let verb = if names { b"NLST" } else { b"LIST" };
    let verb = opts.get("request").unwrap_or(verb);
    let place = Some(file).filter(|_| opts.get("ftp-method") == Some(b"nocwd"));
    let place = place.map(|place| place.strip_suffix(b"/").unwrap_or(place));
    let place = place.filter(|place| !place.is_empty());
    pret(opts, c, verb, place)?;
    let data = c.data(opts, this.info)?;
    c.binary(false)?;
    c.quote(opts, Some(b'+'))?;
    if c.send(verb, place)?[0] != b'1' {
        return Err(message(19, format!("RETR response: {}", c.code)));
    }
    let data = c.open(data)?;
    // No one knows how long a listing is, so "-N" is about its start here.
    let (_, limit) = range(opts, Some(u64::MAX))?;
    trace::info(&match limit {
        Some(limit) => format!("Maxdownload = {limit}"),
        None => "Maxdownload = -1".into(),
    });
    let data = c.start(data, this.info)?;
    // A listing comes in ASCII mode; each CR LF arrives as LF.
    let mut input = Shown { data };
    let written = Cell::new(0);
    let mut part = (&mut input).take(limit.unwrap_or(u64::MAX));
    let counted = Counted::new(&mut *this.sink, opts, &written);
    let (copied, cut) = if limit.is_some() {
        let mut text = Vec::new();
        let read = part.read_to_end(&mut text);
        let cut = part.limit() == 0;
        // As in the reference, half the end of a line is nothing.
        let text = text.strip_suffix(b"\r").unwrap_or(&text);
        let copied = read.and_then(|_| bu_ftp::ascii(text, counted, false));
        (copied, cut)
    } else {
        (bu_ftp::ascii(&mut part, counted, false), false)
    };
    match cut {
        true => drop(input),
        false => c.finish(input.data),
    }
    this.info.size = *copied.as_ref().unwrap_or(&written.get());
    copied.map_err(|e| this.sink.cause(transport(e)))?;
    if cut {
        return leave(this, c);
    }
    whole(c);
    if c.reply()?[0] != b'2' {
        return Err((18, "partial file"));
    }
    this.sink.finish()
}
/// End a transfer in the middle. The server may still be sending, so the
/// session ends here.
fn leave(this: &mut Try, c: &mut Control) -> Result<()> {
    // A server that still sends hears nothing until its connection ends.
    c.data = None;
    c.remember();
    c.send(b"ABOR", None)?;
    trace::info("partial download completed, closing connection");
    c.cut = true;
    this.sink.finish()
}
/// The end of the data came.
fn whole(c: &Control) {
    trace::info("abort upload");
    trace::got(b"");
    c.remember();
}
/// Tells the trace and the meter about what arrives.
struct Shown {
    data: Talk,
}
impl Read for Shown {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.data.read(buf)?;
        if n > 0 {
            trace::got(&buf[..n]);
            meter::got(n);
        }
        Ok(n)
    }
}

fn download(this: &mut Try, file: &[u8], offset: u64, ascii: bool, c: &mut Control) -> Result<()> {
    let opts = this.opts;
    let since = this.job.plan.since;
    if opts.has("remote-time") || since.is_some() {
        let line = c.send(b"MDTM", Some(file))?;
        let date = Some(&line).filter(|l| l.starts_with(b"213 "));
        this.info.modified = date
            .and_then(|line| mdtm(line))
            .and_then(|date| bu_http::date::parse(date.as_bytes()));
        let modified = this.info.modified;
        if since.is_some_and(|since| modified.is_some_and(|m| since.excludes(m))) {
            c.remember();
            return Ok(());
        }
    }
    pret(opts, c, b"RETR", Some(file))?;
    let data = c.data(opts, this.info)?;
    c.binary(!ascii)?;
    c.quote(opts, Some(b'+'))?;
    let size = if ascii || opts.has("ignore-content-length") {
        // The size of a text depends on how its lines end.
        None
    } else {
        let reply = c.send(b"SIZE", Some(file))?;
        if reply.starts_with(b"550") {
            return Err(MISSING);
        }
        length(&reply)
    };
    if let Some((most, size)) = opts.size("max-filesize").zip(size) {
        if size > most {
            c.intact = true;
            return Err(LARGE);
        }
    }
    if offset > 0 {
        if let Some(size) = size.filter(|size| *size <= offset) {
            if size < offset {
                let text = format!("Offset ({offset}) was beyond file size ({size})");
                return Err(message(36, text));
            }
            this.sink.same()?;
            trace::info("File already completely downloaded");
            c.remember();
            return Ok(());
        }
    }
    let (start, limit) = match offset {
        0 => range(opts, size)?,
        _ => (offset, None),
    };
    if let Some(size) = size.filter(|size| start > *size) {
        let text = format!("Offset ({start}) was beyond file size ({size})");
        return Err(message(36, text));
    }
    if start > 0 {
        trace::info(&format!("Instructs server to resume from offset {start}"));
        if c.send(b"REST", Some(start.to_string().as_bytes()))?[0] != b'3' {
            return Err((31, "Couldn't use REST"));
        }
    }
    let reply = c.send(b"RETR", Some(file))?;
    if reply[0] != b'1' {
        let code = if reply.starts_with(b"550") { 78 } else { 19 };
        return Err(message(code, format!("RETR response: {}", c.code)));
    }
    let data = c.open(data)?;
    let left = size.map(|size| size.saturating_sub(start));
    this.info.expected = left.map(|left| limit.map_or(left, |limit| left.min(limit)));
    let number = |n: Option<u64>| n.map_or("-1".into(), |n| n.to_string());
    trace::info(&format!("Maxdownload = {}", number(limit)));
    let expected = number(this.info.expected);
    trace::info(&format!("Getting file with size: {expected}"));
    meter::expect(this.info.expected);
    let data = c.start(data, this.info)?;
    let mut input = Shown { data };
    let written = Cell::new(0);
    let counted = Counted::new(&mut *this.sink, opts, &written);
    let rate = opts.size("limit-rate");
    let (start, deadline) = (this.info.start, this.deadline);
    // The bytes of the server wait, and not the lines that become of them: what has come at the
    // deadline goes out whole.
    let copied = if limit.is_none() && ascii {
        let mut text = bu_ftp::Text::new(counted);
        let paced = bu_http::Paced::new(&mut text, rate, deadline).since(start);
        let copied = io::copy(&mut input, &mut paced.whole());
        let ended = text.end();
        copied.and_then(|count| ended.map(|()| count))
    } else {
        let paced = bu_http::Paced::new(counted, rate, deadline).since(start);
        let limit = limit.unwrap_or(u64::MAX);
        io::copy(&mut (&mut input).take(limit), &mut paced.whole())
    };
    match limit {
        None => c.finish(input.data),
        Some(_) => drop(input),
    }
    let count = written.get();
    this.info.size = count;
    copied.map_err(|e| this.sink.cause(transport(e)))?;
    if limit == Some(count) {
        return leave(this, c);
    }
    let expected = this.info.expected;
    if let Some(left) = expected
        .and_then(|all| all.checked_sub(count))
        .filter(|left| *left > 0)
    {
        let text = format!("transfer closed with {left} bytes remaining to read");
        return Err(message(18, text));
    }
    whole(c);
    // A range can reach beyond the end of the file.
    let short = expected.is_some_and(|all| all != count);
    if c.reply()?[0] != b'2' || short {
        return Err((18, "partial file"));
    }
    this.sink.finish()
}

/// curl's TFTP errors, by the error code of RFC 1350's ERROR packet.
fn tftp_error(e: io::Error) -> Error {
    if let Some(error) = origin::unbound(&e) {
        return error;
    }
    if let Some(larger) = e
        .get_ref()
        .and_then(|e| e.downcast_ref::<bu_tftp::Larger>())
    {
        return message(71, larger.to_string());
    }
    let text = e.to_string();
    let code = text
        .strip_prefix("Error code ")
        .and_then(|s| s.split(':').next()?.parse::<u16>().ok());
    match code {
        Some(1) => (68, "TFTP: File Not Found"),
        Some(2) => (69, "TFTP: Access Violation"),
        Some(3) => (70, "Disk full or allocation exceeded"),
        Some(4) => (71, "TFTP: Illegal operation"),
        Some(5) => (72, "TFTP: Unknown transfer ID"),
        Some(6) => (73, "Remote file already exists"),
        Some(7) => (74, "TFTP: No such user"),
        Some(_) => (71, "TFTP: Illegal operation"),
        None => match transport(e) {
            error @ (28 | 63, _) => error,
            _ => WEIRD,
        },
    }
}

pub(crate) fn tftp(this: &mut Try, url: &Url) -> Result<()> {
    let opts = this.opts;
    if let Some(proxy) = route::through(opts, url, "tftp")?.proxies.last() {
        return Err(match proxy.way {
            route::Way::Http => (1, "tftp cannot be done over CONNECT"),
            _ => (97, "TFTP cannot go through a SOCKS proxy"),
        });
    }
    if opts.has("head") {
        return Err(WEIRD);
    }
    let name = decode(url.path().strip_prefix(b"/").unwrap_or_default());
    let (host, port) = route::direct(opts, url)?;
    let unknown = connect::unknown(&host);
    let addresses = connect::resolve(opts, this.shared, (&host, port), unknown, this.deadline)?;
    this.info.reached = true;
    if let Some(address) = addresses.first() {
        this.info.remote = (address.ip().to_string().into(), address.port());
    }
    let id = this.shared.connection();
    this.info.connection = Some(id);
    this.info.connects += 1;
    let origin = Origin::read(opts, false)?;
    let open = |address| {
        let socket = origin.packets(address)?;
        origin.tell(address, socket.local_addr().ok());
        Ok(socket)
    };
    let binary = !opts.has("use-ascii");
    let body = this.body.map(|body| body.bytes.clone());
    let body = body.unwrap_or_else(|| Vec::new().into());
    // The time to connect, or all the time, has room for some requests, and the
    // server gets as long as one of them to send again what is lost. These shares
    // are those of the original.
    let connecting = connect::patience(opts)?;
    let left = this
        .deadline
        .map(|end| end.saturating_duration_since(Instant::now()));
    let left = left.into_iter().fold(connecting, Duration::min);
    let seconds = left.as_secs_f64().round() as u64;
    let times = (seconds / 5).clamp(3, 50);
    let wait = (seconds / times).max(1);
    let patience = bu_tftp::Patience {
        watch: None,
        times: times as u32,
        // The last request waits until the end.
        wait: (left / times as u32 + Duration::from_millis(1)).max(Duration::from_secs(1)),
        always: false,
        answer: Instant::now().checked_add(connecting),
        end: this.deadline,
        socket: Some(&open)
            .filter(|_| !origin.plain())
            .map(|open| open as _),
    };
    let put = this.put;
    let terms = bu_tftp::Terms {
        block: match opts.number("tftp-blksize") {
            Some(size @ 8..) => size.min(65464) as u16,
            _ => 512,
        },
        wait,
        // No one knows how long something is that is read as it goes out, and a
        // server could hold a wrong size against it.
        size: if put { body.known() } else { Some(0) },
        // For an upload, the server says the size that it got.
        known: &|size| {
            if !put {
                meter::expect(Some(size))
            }
        },
    };
    let terms = Some(terms).filter(|_| !opts.has("tftp-no-options"));
    // A server that says nothing for too long, before all the time is over.
    let deadline = this.deadline;
    let quiet = |error| match error {
        TIME if deadline.is_none_or(|end| Instant::now() < end) => (28, "Timeout was reached"),
        other => other,
    };
    if this.put {
        let mut source = Cursor::new(body);
        let sent = bu_tftp::put(&addresses, &name, binary, &mut source, terms, patience);
        this.info.uploaded = source.at();
        sent.map_err(|e| body::short(&e).unwrap_or_else(|| quiet(tftp_error(e))))?;
        return this.sink.finish();
    }
    let written = Cell::new(0);
    let counted = Counted::new(&mut *this.sink, opts, &written);
    let result = bu_tftp::get(&addresses, &name, binary, counted, terms, patience);
    this.info.size = written.get();
    result.map_err(|e| this.sink.cause(quiet(tftp_error(e))))?;
    this.sink.begins();
    this.sink.finish()
}

#[test]
fn names_with_quotes() {
    for (line, name) in [
        ("257 \"/a\" is \"it\"", Some("/a")),
        ("257 \"/a\"\"b\"\"\" is it", Some("/a\"b\"")),
        ("257 \"\"", Some("")),
        ("257 \"/a", None),
        ("257 a", None),
    ] {
        assert_eq!(quoted(line.as_bytes()), name.map(Vec::from), "{line}");
    }
}

#[test]
fn places_for_the_server_to_connect_to() {
    for (place, name, range) in [
        ("-", "", (0, 0)),
        ("192.0.2.1", "192.0.2.1", (0, 0)),
        ("192.0.2.1:5000-5009", "192.0.2.1", (5000, 5009)),
        ("eth0:5000-5009", "eth0", (5000, 5009)),
        ("eth0:5000", "eth0", (0, 0)),
        (":5000-5001", "", (5000, 5001)),
        ("2001:db8::1", "2001:db8::1", (0, 0)),
        ("[2001:db8::1]:5000-5001", "2001:db8::1", (5000, 5001)),
    ] {
        let found = active(place.as_bytes());
        assert_eq!(found, (name.as_bytes(), range), "{place}");
    }
}
