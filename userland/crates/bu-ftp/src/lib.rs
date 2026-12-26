//! FTP control and data channels (RFC 959, 1639, 2428, and 3659).
#![forbid(unsafe_code)]
use std::{
    io::{self, BufRead, BufReader, BufWriter, Read, Write},
    net::{IpAddr, SocketAddr, TcpListener, TcpStream},
    os::fd::AsFd,
    time::Duration,
};

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "invalid FTP reply")
}

/// RFC 959 section 4.2. Stream intermediate lines, retaining only the final
/// line. A multiline greeting cannot consume more than 64 KiB.
pub fn reply(mut input: impl BufRead, mut display: impl Write) -> io::Result<Vec<u8>> {
    let mut first = None;
    let mut line = Vec::new();
    let mut budget = 65536;
    loop {
        line.clear();
        budget -= input.by_ref().take(budget).read_until(b'\n', &mut line)? as u64;
        if line.pop() != Some(b'\n') {
            return Err(invalid());
        }
        if line.last() == Some(&b'\r') {
            line.pop();
        }
        // RFC 3659 §2.2. Count wire bytes above, then unquote IAC
        // before displaying or parsing a pathname.
        let mut quoted = false;
        line.retain(|&b| {
            quoted = b == 255 && !quoted;
            b != 255 || quoted
        });
        display.write_all(&line)?;
        display.write_all(b"\n")?;
        match first {
            None => {
                if line.len() < 3
                    || !line[..3].iter().all(u8::is_ascii_digit)
                    || !(b'1'..=b'5').contains(&line[0])
                {
                    return Err(invalid());
                }
                match line.get(3) {
                    None | Some(b' ') => return Ok(line),
                    Some(b'-') => first = Some([line[0], line[1], line[2], b' ']),
                    _ => return Err(invalid()),
                }
            }
            Some(prefix) if line.starts_with(&prefix) => return Ok(line),
            _ => {}
        }
    }
}

/// The control peer determines the destination, even for a 227 reply.
pub fn passive_port(line: &[u8]) -> io::Result<u16> {
    let digits = |text: &[u8]| -> io::Result<Vec<u8>> {
        let start = text
            .iter()
            .position(u8::is_ascii_digit)
            .ok_or_else(invalid)?;
        let data = text[start..]
            .split(|b| !b.is_ascii_digit() && *b != b',')
            .next()
            .unwrap();
        data.split(|b| *b == b',')
            .map(|field| std::str::from_utf8(field).ok()?.parse::<u8>().ok())
            .collect::<Option<_>>()
            .ok_or_else(invalid)
    };
    let port = if line.starts_with(b"229 ") {
        let start = line.iter().position(|b| *b == b'(').ok_or_else(invalid)? + 1;
        let end = line[start..]
            .iter()
            .position(|b| *b == b')')
            .ok_or_else(invalid)?;
        let data = &line[start..start + end];
        if data.len() < 5 || data[..3] != [data[0]; 3] || data.last() != data.first() {
            return Err(invalid());
        }
        let digits = &data[3..data.len() - 1];
        if !digits.iter().all(u8::is_ascii_digit) {
            return Err(invalid());
        }
        std::str::from_utf8(digits)
            .ok()
            .and_then(|s| s.parse::<u16>().ok())
            .ok_or_else(invalid)?
    } else if line.starts_with(b"227 ") {
        let [_, _, _, _, high, low] = digits(&line[4..])?[..] else {
            return Err(invalid());
        };
        u16::from_be_bytes([high, low])
    } else if line.starts_with(b"228 ") {
        // RFC 1639: the version, and an address and a port with their lengths.
        let numbers = digits(&line[4..])?;
        let address = usize::from(*numbers.get(1).ok_or_else(invalid)?);
        let Some([2, high, low]) = numbers.get(2 + address..) else {
            return Err(invalid());
        };
        u16::from_be_bytes([*high, *low])
    } else {
        return Err(invalid());
    };
    if port == 0 {
        Err(invalid())
    } else {
        Ok(port)
    }
}

/// Translate between local LF and NVT ASCII, including an isolated CR.
pub fn ascii(mut input: impl Read, output: impl Write, sending: bool) -> io::Result<u64> {
    if !sending {
        let mut out = Text::new(output);
        let count = io::copy(&mut input, &mut out)?;
        return out.end().map(|()| count);
    }
    let mut count = 0;
    let mut out = BufWriter::new(output);
    let mut buf = [0; 32768];
    loop {
        let rest = match input.read(&mut buf) {
            Ok(0) => break,
            Ok(size) => &buf[..size],
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        count += rest.len() as u64;
        for part in rest.split_inclusive(|b| matches!(b, b'\r' | b'\n')) {
            let (last, text) = part.split_last().unwrap();
            let end: &[u8] = match last {
                b'\r' => b"\r\0",
                b'\n' => b"\r\n",
                _ => &[],
            };
            count += u64::from(!end.is_empty());
            out.write_all(if end.is_empty() { part } else { text })?;
            out.write_all(end)?;
        }
    }
    out.flush()?;
    Ok(count)
}

/// A writer that takes NVT ASCII and gives the lines of this system.
pub struct Text<W: Write> {
    out: BufWriter<W>,
    /// The last byte was a carriage return, and what follows it matters.
    open: bool,
}
impl<W: Write> Text<W> {
    pub fn new(out: W) -> Self {
        Self {
            out: BufWriter::new(out),
            open: false,
        }
    }
    /// Give what waits, with a carriage return that nothing came after.
    pub fn end(&mut self) -> io::Result<()> {
        if std::mem::take(&mut self.open) {
            self.out.write_all(b"\r")?;
        }
        self.out.flush()
    }
}
impl<W: Write> Write for Text<W> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let mut rest = data;
        while !rest.is_empty() {
            if std::mem::take(&mut self.open) {
                if rest[0] != b'\n' {
                    self.out.write_all(b"\r")?;
                }
                rest = rest.strip_prefix(b"\0").unwrap_or(rest);
            }
            let end = rest.iter().position(|b| *b == b'\r');
            self.out.write_all(&rest[..end.unwrap_or(rest.len())])?;
            self.open = end.is_some();
            rest = end.map_or(&[], |at| &rest[at + 1..]);
        }
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}

/// The control connection. A key that interrupts the program does not end the
/// wait for a reply, but a second one does, because a server can stay silent.
struct Control {
    stream: TcpStream,
    breaks: u8,
}
impl Read for Control {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let result = self.stream.read(buf);
        if matches!(&result, Err(e) if e.kind() == io::ErrorKind::Interrupted) {
            self.breaks += 1;
            if self.breaks > 1 {
                return Err(io::Error::other("no reply from the server"));
            }
        }
        result
    }
}

/// Connect. A key that interrupts the program ends the wait.
pub fn connect(address: SocketAddr) -> io::Result<TcpStream> {
    // The system gives up long before this.
    const LONG: Duration = Duration::from_secs(1 << 20);
    let socket = bu_sys::socket::create(address, bu_sys::socket::Kind::Stream)?;
    bu_sys::socket::set_remote(socket.as_fd(), address, Some(LONG))?;
    Ok(socket.into())
}

/// One side of a data connection.
enum Data {
    Open(TcpStream),
    Waiting(TcpListener),
}

/// Whether a reply shows.
#[derive(Clone, Copy, PartialEq)]
pub enum Show {
    /// A refusal does, without its code.
    Refusals,
    /// All of it does.
    All,
    Nothing,
}

pub struct Session {
    control: BufReader<Control>,
    /// Show every reply.
    pub verbose: bool,
    /// Show every command.
    pub debug: bool,
    /// What begins each line of a reply on the screen.
    pub label: Vec<u8>,
    pub passive: bool,
    /// Try EPSV or EPRT first over IPv4 too. A server that has neither turns
    /// this off.
    pub extended: bool,
    /// Tell the server where to connect. Otherwise it has to use the port of
    /// the control connection, as RFC 959 says in section 3.2.
    pub ports: bool,
    lost: bool,
    /// The server has begun a transfer and will say how it ends.
    pending: bool,
}
impl Session {
    pub fn new(stream: TcpStream) -> Self {
        Self {
            control: BufReader::new(Control { stream, breaks: 0 }),
            verbose: false,
            debug: false,
            label: Vec::new(),
            passive: false,
            extended: false,
            ports: true,
            lost: false,
            pending: false,
        }
    }
    pub fn greeting(&mut self) -> io::Result<Vec<u8>> {
        let line = self.receive(self.shown())?;
        if line.starts_with(b"120") {
            return self.receive(self.shown());
        }
        Ok(line)
    }
    /// Whether the control connection is of no more use.
    pub fn is_lost(&self) -> bool {
        self.lost
    }
    fn stream(&self) -> &TcpStream {
        &self.control.get_ref().stream
    }
    fn shown(&self) -> Show {
        if self.verbose {
            Show::All
        } else {
            Show::Refusals
        }
    }
    /// Read a reply. After the end of the connection, or a reply that announces
    /// it, the error is `ConnectionAborted`, and the user knows.
    fn receive(&mut self, show: Show) -> io::Result<Vec<u8>> {
        self.control.get_mut().breaks = 0;
        match self.read_reply(show) {
            Ok(line) if line.starts_with(b"421") => {
                self.lost = true;
                Err(io::ErrorKind::ConnectionAborted.into())
            }
            Ok(line) => Ok(line),
            Err(error) => Err(self.lose(error)),
        }
    }
    fn lose(&mut self, error: io::Error) -> io::Error {
        use io::ErrorKind::{BrokenPipe, ConnectionAborted, ConnectionReset, UnexpectedEof};
        self.lost = true;
        if !matches!(error.kind(), UnexpectedEof | ConnectionReset | BrokenPipe) {
            return error;
        }
        let code = if self.verbose { "421 " } else { "" };
        let text = "Service not available, remote server has closed connection";
        match writeln!(bu_sys::stdout(), "{code}{text}") {
            Ok(()) => ConnectionAborted.into(),
            Err(error) => error,
        }
    }
    fn read_reply(&mut self, show: Show) -> io::Result<Vec<u8>> {
        loop {
            match self.control.fill_buf() {
                Ok([]) => return Err(io::ErrorKind::UnexpectedEof.into()),
                Ok(_) => break,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
        let mut out = bu_sys::stdout();
        if show == Show::All {
            return reply(&mut self.control, Labeled(&self.label, true, out));
        }
        let mut text = Vec::new();
        let line = reply(&mut self.control, &mut text)?;
        if show == Show::Refusals && matches!(line[0], b'4' | b'5') {
            for line in text.split_inclusive(|b| *b == b'\n') {
                let coded = line.len() > 4
                    && line[..3].iter().all(u8::is_ascii_digit)
                    && matches!(line[3], b' ' | b'-');
                out.write_all(&self.label)?;
                out.write_all(if coded { &line[4..] } else { line })?;
            }
        }
        Ok(line)
    }
    /// Read a reply that nobody waits for. The result tells whether there was
    /// one.
    pub fn drain(&mut self) -> io::Result<bool> {
        let waits = !self.control.buffer().is_empty()
            || bu_inet::ready(self.stream(), false, Some(Duration::ZERO))?.0;
        if waits {
            self.receive(self.shown())?;
        }
        Ok(waits)
    }

    pub fn command(&mut self, verb: &[u8], arg: Option<&[u8]>) -> io::Result<Vec<u8>> {
        self.ask(verb, arg, self.shown())
    }
    /// Send a command, and show its reply as `show` says.
    pub fn ask(&mut self, verb: &[u8], arg: Option<&[u8]>, show: Show) -> io::Result<Vec<u8>> {
        let mut line = verb.to_vec();
        if let Some(value) = arg {
            line.push(b' ');
            line.extend(value);
        }
        if line.iter().any(|b| matches!(b, 0 | 10 | 13)) {
            return Err(io::Error::other("invalid FTP command"));
        }
        if self.debug {
            let secret = matches!(verb, b"PASS" | b"ACCT");
            let shown = if secret {
                [verb, b" XXXX"].concat()
            } else {
                line.clone()
            };
            bu_sys::stdout().write_all(&[b"---> ", &shown[..], b"\n"].concat())?;
        }
        if line.contains(&255) {
            let mut wire = Vec::with_capacity(line.len() + 2);
            for b in line {
                wire.push(b);
                if b == 255 {
                    wire.push(b);
                }
            }
            line = wire;
        }
        line.extend(b"\r\n");
        self.send(&line)?;
        self.receive(show)
    }
    fn send(&mut self, bytes: &[u8]) -> io::Result<()> {
        let result = self.stream().write_all(bytes);
        result.map_err(|error| self.lose(error))
    }
    pub fn expect(&mut self, verb: &[u8], arg: Option<&[u8]>, class: u8) -> io::Result<Vec<u8>> {
        let line = self.command(verb, arg)?;
        if line[0] != class {
            return Err(io::Error::other("FTP command refused"));
        }
        Ok(line)
    }

    /// Wait for the server at a port of ours that it knows. Nothing means that
    /// it knows none.
    fn listen(&mut self) -> io::Result<Option<TcpListener>> {
        let address = self.stream().local_addr()?;
        if !self.ports {
            return Ok(None);
        }
        let listener = TcpListener::bind((address.ip(), 0))?;
        let port = listener.local_addr()?.port();
        let short = |version: u8, address: &[u8]| {
            let mut bytes = vec![version, address.len() as u8];
            bytes.extend(address);
            bytes.push(2);
            bytes.extend(port.to_be_bytes());
            numbers(&bytes)
        };
        let ways = match address.ip() {
            IpAddr::V4(ip) => {
                let [high, low] = port.to_be_bytes();
                let [a, b, c, d] = ip.octets();
                let mut ways = vec![
                    ("PORT", numbers(&[a, b, c, d, high, low])),
                    ("LPRT", short(4, &ip.octets())),
                ];
                if self.extended {
                    ways.insert(0, ("EPRT", format!("|1|{ip}|{port}|")));
                }
                ways
            }
            IpAddr::V6(ip) => vec![
                ("EPRT", format!("|2|{ip}|{port}|")),
                ("LPRT", short(6, &ip.octets())),
            ],
        };
        for (verb, value) in ways {
            if self.command(verb.as_bytes(), Some(value.as_bytes()))?[0] == b'2' {
                return Ok(Some(listener));
            }
            if verb == "EPRT" {
                self.extended = false;
            }
        }
        Ok(None)
    }
    /// Ask the server where to connect.
    fn enter_passive(&mut self) -> io::Result<Option<Vec<u8>>> {
        let six = self.stream().peer_addr()?.is_ipv6();
        let ways: &[&[u8]] = match (six, self.extended) {
            (true, _) => &[b"EPSV", b"LPSV"],
            (false, true) => &[b"EPSV", b"PASV", b"LPSV"],
            (false, false) => &[b"PASV", b"LPSV"],
        };
        for verb in ways {
            let reply = self.command(verb, None)?;
            if reply[0] == b'2' && passive_port(&reply).is_ok() {
                return Ok(Some(reply));
            }
            if verb == b"EPSV" {
                self.extended = false;
            }
        }
        Ok(None)
    }
    /// Let the server wait for another one, and tell where, as PORT takes it.
    /// Nothing means that it does not. The address is that of this connection,
    /// so the reply cannot send the other server to a third host.
    pub fn wait_for_server(&mut self) -> io::Result<Option<String>> {
        let reply = self.command(b"PASV", None)?;
        let peer = self.stream().peer_addr()?.ip().to_canonical();
        let (Ok(port), IpAddr::V4(ip)) = (passive_port(&reply), peer) else {
            return Ok(None);
        };
        let [a, b, c, d] = ip.octets();
        let [high, low] = port.to_be_bytes();
        Ok(Some(numbers(&[a, b, c, d, high, low])))
    }
    fn prepare(&mut self) -> io::Result<Option<Data>> {
        if self.passive {
            let Some(reply) = self.enter_passive()? else {
                writeln!(bu_sys::stdout(), "Passive mode refused.")?;
                return Ok(None);
            };
            let mut peer = self.stream().peer_addr()?;
            peer.set_port(passive_port(&reply)?);
            return Ok(Some(Data::Open(connect(peer)?)));
        }
        Ok(Some(Data::Waiting(match self.listen()? {
            Some(listener) => listener,
            None => TcpListener::bind(self.stream().local_addr()?).map_err(|e| {
                io::Error::new(e.kind(), format!("bind: {}", bu_diag::file_error(&e)))
            })?,
        })))
    }

    /// Start a transfer at `offset`. Without a stream, the server refused it,
    /// and there is nothing to end.
    pub fn begin(
        &mut self,
        verb: &[u8],
        arg: Option<&[u8]>,
        offset: u64,
    ) -> io::Result<Option<TcpStream>> {
        let Some(data) = self.prepare()? else {
            return Ok(None);
        };
        if offset > 0 {
            let place = offset.to_string();
            if self.command(b"REST", Some(place.as_bytes()))?[0] != b'3' {
                return Ok(None);
            }
        }
        if self.command(verb, arg)?[0] != b'1' {
            return Ok(None);
        }
        self.pending = true;
        let listener = match data {
            Data::Open(stream) => return Ok(Some(stream)),
            Data::Waiting(listener) => listener,
        };
        let early = !self.control.buffer().is_empty();
        let (come, _) = if early {
            bu_inet::ready(&listener, false, Some(Duration::ZERO))?
        } else {
            bu_inet::ready_either(&listener, Some(self.stream().as_fd()), None)?
        };
        if !come {
            // The server gives up before it connects.
            return self.end().map(|_| None);
        }
        let (stream, source) = listener.accept()?;
        if source.ip() != self.stream().peer_addr()?.ip() {
            drop(stream);
            self.abort()?;
            let text = format!("data connection from another host: {}", source.ip());
            return Err(io::Error::other(text));
        }
        Ok(Some(stream))
    }
    pub fn is_pending(&self) -> bool {
        self.pending
    }
    /// The reply to the transfer, after the end of its data connection.
    pub fn end(&mut self) -> io::Result<Vec<u8>> {
        self.pending = false;
        self.receive(self.shown())
    }
    /// Stop a transfer that began (RFC 959, section 4.1.3). It and the command
    /// for that get a reply each.
    pub fn abort(&mut self) -> io::Result<()> {
        self.pending = false;
        // IAC IP and IAC DM (RFC 854), with the pointer to urgent data at the
        // second IAC, so that the server skips what is before the command.
        let sign = [255, 244, 255];
        if bu_sys::socket::send_urgent(self.stream().as_fd(), &sign).is_err() {
            self.send(&sign)?;
        }
        self.send(b"\xf2ABOR\r\n")?;
        self.receive(self.shown())?;
        self.receive(self.shown()).map(|_| ())
    }
    pub fn transfer<T>(
        &mut self,
        verb: &[u8],
        arg: Option<&[u8]>,
        action: impl FnOnce(TcpStream) -> io::Result<T>,
    ) -> io::Result<T> {
        let refused = || io::Error::other("FTP transfer failed");
        let result = action(self.begin(verb, arg, 0)?.ok_or_else(refused)?);
        // The action has closed the data connection, also after a local error.
        let completion = self.end();
        let value = result?;
        if completion?[0] != b'2' {
            return Err(refused());
        }
        Ok(value)
    }
}

/// Bytes in decimal, as PORT and LPRT have them.
fn numbers(bytes: &[u8]) -> String {
    let texts: Vec<_> = bytes.iter().map(u8::to_string).collect();
    texts.join(",")
}

/// Text whose lines begin with a label. The flag tells that a line begins.
struct Labeled<'a, W>(&'a [u8], bool, W);
impl<W: Write> Write for Labeled<'_, W> {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        for line in bytes.split_inclusive(|b| *b == b'\n') {
            if std::mem::replace(&mut self.1, line.ends_with(b"\n")) {
                self.2.write_all(self.0)?;
            }
            self.2.write_all(line)?;
        }
        Ok(bytes.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        self.2.flush()
    }
}

#[test]
fn control_quotes_adjacent_iac_bytes() {
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
    let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream.write_all(b"220 test\r\n").unwrap();
        let mut line = Vec::new();
        BufReader::new(&stream)
            .read_until(b'\n', &mut line)
            .unwrap();
        stream.write_all(b"257 x\xff\xff\xff\xff\r\n").unwrap();
        line
    });
    let mut ftp = Session::new(client);
    ftp.greeting().unwrap();
    let reply = ftp.command(b"MKD", Some(b"x\xff\xff")).unwrap();
    assert_eq!(server.join().unwrap(), b"MKD x\xff\xff\xff\xff\r\n");
    assert_eq!(reply, b"257 x\xff\xff");
}

/// A server that has no PORT and no PASV, but the commands of RFC 1639.
#[test]
fn long_addresses_carry_data_both_ways() {
    let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
    let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let server = std::thread::spawn(move || {
        let mut control = BufReader::new(listener.accept().unwrap().0);
        let put = |control: &mut BufReader<TcpStream>, text: &str| {
            control.get_mut().write_all(text.as_bytes()).unwrap();
        };
        let mut line = String::new();
        let mut to = None;
        while control.read_line(&mut line).unwrap() > 0 {
            match line
                .trim_end()
                .split_once(' ')
                .unwrap_or((line.trim_end(), ""))
            {
                ("LPRT", text) => {
                    let bytes: Vec<u8> = text.split(',').map(|n| n.parse().unwrap()).collect();
                    assert_eq!(bytes[..7], [4, 4, 127, 0, 0, 1, 2]);
                    let port = u16::from_be_bytes([bytes[7], bytes[8]]);
                    to = Some(TcpStream::connect(("127.0.0.1", port)).unwrap());
                    put(&mut control, "200 ok\r\n");
                }
                ("LPSV", _) => {
                    let data = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
                    let [high, low] = data.local_addr().unwrap().port().to_be_bytes();
                    let text = format!("228 there (4,4,127,0,0,1,2,{high},{low})\r\n");
                    put(&mut control, &text);
                    to = Some(data.accept().unwrap().0);
                }
                ("RETR", _) => {
                    put(&mut control, "150 go\r\n");
                    to.take().unwrap().write_all(b"data").unwrap();
                    put(&mut control, "226 done\r\n");
                }
                _ => put(&mut control, "500 what?\r\n"),
            }
            line.clear();
        }
    });
    let mut ftp = Session::new(client);
    for passive in [false, true] {
        ftp.passive = passive;
        let mut text = String::new();
        ftp.transfer(b"RETR", Some(b"f"), |mut data| {
            data.read_to_string(&mut text)
        })
        .unwrap();
        assert_eq!(text, "data");
    }
    drop(ftp);
    server.join().unwrap();
}

#[test]
fn damaged_answers() {
    let good = [
        &b"220-Welcome\r\n to 220 files\r\n220 ready\r\n"[..],
        b"227 Entering Passive Mode (127,0,0,1,200,10)\r\n",
        b"229 Entering Extended Passive Mode (|||51210|)\r\n",
        b"228 Entering Long Passive Mode (4,4,127,0,0,1,2,200,10)\r\n",
        b"257 \"/a\xff\xff\"\"b\" is there\r\n",
        b"-rw-r--r--   1 a  b  12 Dec 24 10:20 file\r\r\n\r\0drwx\r\n",
    ];
    let good = good.map(<[u8]>::to_vec);
    bu_damage::run("FTP answers", 200_000, 1 << 18, &good, |bytes| {
        let mut input = bytes;
        while let Ok(line) = reply(&mut input, io::sink()) {
            let _ = passive_port(&line);
        }
        let _ = passive_port(bytes);
        assert_eq!(ascii(bytes, io::sink(), false).unwrap(), bytes.len() as u64);
    });
}

#[test]
fn text_is_the_same_in_pieces_of_any_size() {
    /// Bytes that come one at a time.
    struct Slow<'a>(&'a [u8]);
    impl Read for Slow<'_> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let size = buf.len().min(1);
            self.0.read(&mut buf[..size])
        }
    }
    let text = b"a\n\rb\r\r\n\n\r";
    let wire = b"a\r\n\r\0b\r\0\r\0\r\n\r\n\r\0";
    for (from, to, sending, count) in [
        (&text[..], &wire[..], true, wire.len()),
        (wire, text, false, wire.len()),
        (b"\rb\r\0\n\0\r", b"\rb\r\n\0\r", false, 7),
    ] {
        let (mut whole, mut parts) = (Vec::new(), Vec::new());
        assert_eq!(ascii(from, &mut whole, sending).unwrap(), count as u64);
        assert_eq!(
            ascii(Slow(from), &mut parts, sending).unwrap(),
            count as u64
        );
        assert_eq!((&whole[..], &parts[..]), (to, to));
    }
}
