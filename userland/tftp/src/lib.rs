//! TFTP command mode and interactive transfers.
#![forbid(unsafe_code)]
use bu_inet::Family;
use bu_tftp::{Patience, Refused};
use std::{
    cell::Cell,
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, BufRead, Error, Read, Write},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket},
    os::unix::ffi::OsStrExt,
    process::ExitCode,
    time::{Duration, Instant},
};
const USAGE: &str = "Usage: tftp [-4] [-6] [-l] [-v] [-m MODE] [-R LOW:HIGH] [HOST [PORT]] [-c COMMAND ...]
Copy files from and to a TFTP server. Without -c, commands come from standard
input, one on each line.

  -4, -6       use IPv4 or IPv6 only
  -l           take a colon in a file name as it is, as after literal
  -m MODE      begin in this mode: binary, octet, image, ascii, or netascii
  -R LOW:HIGH  send from a port in this range
  -v           say more, as after verbose
  -c COMMAND   run one command, and end
  -V           show the version

Commands, of which the first letters are enough:";
/// The commands: a name, what follows it, and what it does.
const COMMANDS: &[(&str, &str, &str)] = &[
    ("connect", "HOST [PORT]", "use this server from now on"),
    ("mode", "[MODE]", "take a mode, or show which one is in use"),
    ("put", "LOCAL [REMOTE], or put LOCAL LOCAL ... FOLDER", "send files"),
    ("get", "REMOTE [LOCAL], or get REMOTE REMOTE REMOTE ...", "fetch files"),
    ("quit", "", "end"),
    ("verbose", "", "say more, or no longer"),
    ("trace", "", "show each packet, or no longer"),
    ("literal", "", "take a colon in a file name as it is, or no longer"),
    ("status", "", "show the server and the settings"),
    ("binary", "", "transfer bytes unchanged"),
    ("ascii", "", "transfer text"),
    ("rexmt", "SECONDS", "send a packet again after this time"),
    ("timeout", "SECONDS", "give up after this time"),
    ("?", "[COMMAND]", "explain the commands, or one of them"),
    ("help", "[COMMAND]", "the same"),
];
fn wrong(text: String) -> Error {
    Error::other(text)
}
fn usage(name: &str) -> Error {
    let line = COMMANDS.iter().find(|(n, ..)| *n == name).map_or("", |(_, words, _)| words);
    wrong(format!("usage: {name} {line}"))
}
/// A command from its first letters.
fn command(word: &[u8]) -> io::Result<&'static str> {
    let mut found = COMMANDS.iter().map(|(name, ..)| *name).filter(|name| name.as_bytes().starts_with(word));
    match (found.next(), found.next()) {
        (Some(name), None) => Ok(name),
        (Some(_), Some(_)) => Err(wrong(format!("{}: more than one command begins so", word.escape_ascii()))),
        _ => Err(wrong(format!("{}: no such command. help shows them", word.escape_ascii()))),
    }
}
fn mode(name: &[u8]) -> Option<bool> {
    match name {
        b"binary" | b"octet" | b"image" => Some(true),
        b"ascii" | b"netascii" => Some(false),
        _ => None,
    }
}
/// A local file, and how many bytes of it went over the network.
struct Counted {
    file: File,
    binary: bool,
    bytes: usize,
}
impl Counted {
    fn add(&mut self, bytes: &[u8]) {
        self.bytes += match self.binary {
            true => bytes.len(),
            false => bu_tftp::encode(bytes).len(),
        }
    }
}
impl Read for Counted {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.file.read(buf)?;
        self.add(&buf[..n]);
        Ok(n)
    }
}
impl Write for Counted {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = self.file.write(buf)?;
        self.add(&buf[..n]);
        Ok(n)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.file.flush()
    }
}
fn say(parts: &[&[u8]]) -> io::Result<()> {
    let mut out = bu_sys::stdout();
    out.write_all(&parts.concat())?;
    out.flush()
}
fn on(value: bool) -> &'static str {
    ["off", "on"][usize::from(value)]
}
/// One line of standard input after this prompt, in words. `None` is the end of the input.
fn ask(prompt: &str) -> io::Result<Option<Vec<Vec<u8>>>> {
    say(&[prompt.as_bytes(), b" "])?;
    let mut line = Vec::new();
    match io::stdin().lock().take(4097).read_until(b'\n', &mut line)? {
        0 => return Ok(None),
        1..=4096 => (),
        _ => return Err(wrong("command too long".into())),
    }
    let words = line.split(u8::is_ascii_whitespace).filter(|word| !word.is_empty());
    Ok(Some(words.map(<[u8]>::to_vec).collect()))
}
/// The last part of a path.
fn tail(path: &[u8]) -> &[u8] {
    path.rsplit(|b| *b == b'/').next().unwrap_or_default()
}
/// The line of `trace` for a packet, which can have any bytes.
fn describe(sent: bool, packet: &[u8]) -> Vec<u8> {
    let number = |at: usize| packet.get(at..at + 2).map_or(0, |b| u16::from_be_bytes([b[0], b[1]]));
    let after = |at: usize| packet.get(at..).unwrap_or_default();
    let words = || after(2).split(|b| *b == 0).filter(|word| !word.is_empty());
    let what = match number(0) {
        kind @ (1 | 2) => {
            let mut words = words();
            let [name, mode] = [(); 2].map(|()| words.next().unwrap_or_default());
            let kind: &[u8] = if kind == 1 { b"RRQ" } else { b"WRQ" };
            [kind, b" <file=", name, b", mode=", mode].concat()
        }
        3 => format!("DATA <block={}, {} bytes", number(2), after(4).len()).into_bytes(),
        4 => format!("ACK <block={}", number(2)).into_bytes(),
        5 => {
            let text = after(4).split(|b| *b == 0).next().unwrap_or_default();
            [format!("ERROR <code={}, msg=", number(2)).as_bytes(), text].concat()
        }
        _ => [&b"OACK <"[..], &words().collect::<Vec<_>>().join(&b' ')].concat(),
    };
    [if sent { &b"sent "[..] } else { b"received " }, &what, b">\n"].concat()
}
struct Client {
    host: Vec<u8>,
    port: u16,
    remote: Vec<SocketAddr>,
    family: Family,
    binary: bool,
    verbose: bool,
    trace: bool,
    literal: bool,
    /// The seconds until a packet goes out again, and until the transfer is given up.
    again: u32,
    most: u32,
    /// The local ports to send from.
    ports: Option<(u16, u16)>,
}
impl Client {
    fn new() -> Self {
        Self {
            host: Vec::new(),
            port: 69,
            remote: Vec::new(),
            family: Family::Any,
            binary: false,
            verbose: false,
            trace: false,
            literal: false,
            again: 5,
            most: 25,
            ports: None,
        }
    }
    fn mode(&self) -> &'static str {
        match self.binary {
            true => "octet",
            false => "netascii",
        }
    }
    fn set_mode(&mut self, binary: bool) -> io::Result<()> {
        self.binary = binary;
        match self.verbose {
            true => say(&[b"mode set to ", self.mode().as_bytes(), b"\n"]),
            false => Ok(()),
        }
    }
    fn connect(&mut self, host: &[u8], port: Option<&[u8]>) -> io::Result<()> {
        let port = port.map_or(Ok(69), |b| bu_inet::service(b, b"udp"))?;
        self.reach(host, port)?;
        self.port = port;
        match self.verbose {
            true => self.connected(),
            false => Ok(()),
        }
    }
    fn connected(&self) -> io::Result<()> {
        let Some(first) = self.remote.first() else { return Ok(()) };
        let place = format!(" ({}), port {}\n", first.ip(), first.port());
        say(&[b"Connected to ", &self.host, place.as_bytes()])
    }
    fn reach(&mut self, host: &[u8], port: u16) -> io::Result<()> {
        let unknown = |e| wrong(format!("{}: {}", host.escape_ascii(), bu_diag::file_error(&e)));
        self.remote = bu_inet::endpoints_of(host, port, self.family).map_err(unknown)?;
        self.host = host.to_vec();
        Ok(())
    }
    /// The file of a name that can begin with a server, which the next names have too.
    fn place<'a>(&mut self, name: &'a [u8]) -> io::Result<&'a [u8]> {
        if !self.literal {
            // An IPv6 address stands in brackets.
            let inside = name.strip_prefix(b"[").and_then(|rest| {
                let end = rest.windows(2).position(|w| w == b"]:")?;
                Some((&rest[..end], &rest[end + 2..]))
            });
            let plain = || name.iter().position(|b| *b == b':').map(|at| (&name[..at], &name[at + 1..]));
            if let Some((host, file)) = inside.or_else(plain) {
                self.reach(host, self.port)?;
                return Ok(file);
            }
        }
        match self.remote.is_empty() {
            true => Err(wrong("not connected: name the file as HOST:FILE, or use connect first".into())),
            false => Ok(name),
        }
    }
    /// Run a command. The words that it lacks are asked for. The result is whether to go on.
    fn execute(&mut self, words: &[&[u8]]) -> io::Result<bool> {
        let [first, rest @ ..] = words else { return Ok(true) };
        let name = command(first)?;
        let missing = match name {
            "connect" => "(to)",
            "get" => "(files)",
            "put" => "(file)",
            "rexmt" | "timeout" => "(value)",
            _ => "",
        };
        let more = match rest.is_empty() && !missing.is_empty() {
            true => ask(missing)?.unwrap_or_default(),
            false => rest.iter().map(|word| word.to_vec()).collect(),
        };
        let args: Vec<&[u8]> = more.iter().map(Vec::as_slice).collect();
        match (name, args.as_slice()) {
            ("quit", []) => return Ok(false),
            ("binary" | "ascii", []) => self.set_mode(name == "binary")?,
            ("mode", []) => say(&[b"Using ", self.mode().as_bytes(), b" mode to transfer files.\n"])?,
            ("mode", [word]) => match mode(word) {
                Some(binary) => self.set_mode(binary)?,
                None => return Err(wrong(format!("{}: unknown mode", word.escape_ascii()))),
            },
            ("verbose", []) => {
                self.verbose = !self.verbose;
                say(&[b"Verbose mode ", on(self.verbose).as_bytes(), b".\n"])?
            }
            ("trace", []) => {
                self.trace = !self.trace;
                say(&[b"Packet tracing ", on(self.trace).as_bytes(), b".\n"])?
            }
            ("literal", []) => {
                self.literal = !self.literal;
                say(&[b"Literal mode ", on(self.literal).as_bytes(), b".\n"])?
            }
            ("rexmt" | "timeout", [value]) => {
                let seconds = std::str::from_utf8(value).ok().and_then(|v| v.parse().ok());
                let seconds = seconds
                    .filter(|&n| n > 0)
                    .ok_or_else(|| wrong(format!("{}: bad value", value.escape_ascii())))?;
                match name {
                    "rexmt" => self.again = seconds,
                    _ => self.most = seconds,
                }
            }
            ("connect", [host]) => self.connect(host, None)?,
            ("connect", [host, port]) => self.connect(host, Some(port))?,
            ("status", []) => {
                match self.remote.is_empty() {
                    true => say(&[b"Not connected.\n"])?,
                    false => say(&[b"Connected to ", &self.host, b".\n"])?,
                }
                let [verbose, trace, literal] = [self.verbose, self.trace, self.literal].map(on);
                let text = format!(
                    "Mode: {} Verbose: {verbose} Tracing: {trace} Literal: {literal}\n\
                     Rexmt-interval: {} seconds, Max-timeout: {} seconds\n",
                    self.mode(),
                    self.again,
                    self.most
                );
                say(&[text.as_bytes()])?
            }
            ("?" | "help", []) => list(None)?,
            ("?" | "help", names) => {
                for name in names {
                    list(Some(command(name)?))?
                }
            }
            // With three names or more, each is a file of the server.
            ("get", [remote]) => self.get(remote, None)?,
            ("get", [remote, local]) => self.get(remote, Some(local))?,
            ("get", names) if !names.is_empty() => {
                return self.each(names, |client, name| client.get(name, None));
            }
            ("put", [local]) => self.put(local, None)?,
            ("put", [local, remote]) => self.put(local, Some(remote))?,
            ("put", [names @ .., folder]) => {
                let mut folder = self.place(folder)?.to_vec();
                if !folder.is_empty() && !folder.ends_with(b"/") {
                    folder.push(b'/');
                }
                // The folder has named the server, and a colon in its name is one from here on.
                let literal = std::mem::replace(&mut self.literal, true);
                let done = self.each(names, |client, name| client.put(name, Some(&[&folder, tail(name)].concat())));
                self.literal = literal;
                return done;
            }
            _ => return Err(usage(name)),
        }
        Ok(true)
    }
    /// Every file, also after one that fails. The last failure is the result.
    fn each(&mut self, names: &[&[u8]], one: impl Fn(&mut Self, &[u8]) -> io::Result<()>) -> io::Result<bool> {
        let mut last = Ok(true);
        for name in names {
            if let Err(e) = one(self, name) {
                if let Err(e) = std::mem::replace(&mut last, Err(e)) {
                    bu_sys::eprintln!("tftp: {}", bu_diag::file_error(&e));
                }
            }
        }
        last
    }
    fn get(&mut self, remote: &[u8], local: Option<&[u8]>) -> io::Result<()> {
        let remote = self.place(remote)?;
        self.transfer(false, local.unwrap_or(tail(remote)), remote)
    }
    fn put(&mut self, local: &[u8], remote: Option<&[u8]>) -> io::Result<()> {
        let remote = self.place(remote.unwrap_or_default())?;
        self.transfer(true, local, if remote.is_empty() { tail(local) } else { remote })
    }
    fn transfer(&mut self, put: bool, local: &[u8], remote: &[u8]) -> io::Result<()> {
        // The local file is opened first, so a get the server
        // refuses still leaves it created and emptied, as the
        // reference does. Neither a refusal nor a local file error
        // changes the exit status.
        let file = match put {
            false => File::create(OsStr::from_bytes(local)),
            true => File::open(OsStr::from_bytes(local)),
        };
        let file = match file {
            Ok(file) => file,
            Err(e) => {
                let reason = bu_diag::file_error(&e);
                return bu_sys::messages().write_all(&[b"tftp: ", local, b": ", reason.as_bytes(), b"\n"].concat());
            }
        };
        let (binary, host) = (self.binary, &self.host[..]);
        if self.verbose {
            let end = format!(" [{}]\n", self.mode());
            let end = end.as_bytes();
            match put {
                false => say(&[b"getting from ", host, b":", remote, b" to ", local, end])?,
                true => say(&[b"putting ", local, b" to ", host, b":", remote, end])?,
            }
        }
        let ports = self.ports;
        let open = |addr: SocketAddr| bind(addr, ports.unwrap_or_default());
        // The server that answers is the first one to ask for the next file.
        let (answered, trace) = (Cell::new(None), self.trace);
        let watch = |sent: bool, packet: &[u8], peer: SocketAddr| {
            if !sent {
                answered.set(Some(peer.ip()));
            }
            if trace {
                let _ = say(&[&describe(sent, packet)]);
            }
        };
        let patience = Patience {
            times: self.most.div_ceil(self.again),
            wait: Duration::from_secs(self.again.into()),
            always: true,
            socket: ports.is_some().then_some(&open),
            watch: Some(&watch),
            ..Patience::default()
        };
        let mut file = Counted { file, binary, bytes: 0 };
        let start = Instant::now();
        let result = match put {
            false => bu_tftp::get(&self.remote, remote, binary, &mut file, None, patience),
            true => bu_tftp::put(&self.remote, remote, binary, &mut file, None, patience),
        };
        let other = self.remote.iter().position(|a| Some(a.ip()) == answered.get()).filter(|at| *at > 0);
        if let Some(at) = other {
            self.remote.swap(0, at);
            if self.verbose {
                self.connected()?;
            }
        }
        match result {
            Ok(()) if self.verbose => {
                let done = if put { "Sent" } else { "Received" };
                let (bytes, seconds) = (file.bytes, start.elapsed().as_secs_f64());
                let speed = bytes as f64 * 8.0 / seconds.max(1e-9);
                say(&[format!("{done} {bytes} bytes in {seconds:.1} seconds [{speed:.0} bit/s]\n").as_bytes()])
            }
            Ok(()) => Ok(()),
            Err(e) => match e.get_ref().and_then(|d| d.downcast_ref::<Refused>()) {
                Some(Refused { code, message }) => {
                    say(&[format!("Error code {code}: ").as_bytes(), message, b"\n"])
                }
                None => Err(e),
            },
        }
    }
}
/// A socket for packets to this address, from the first free port of a range.
fn bind(addr: SocketAddr, (low, high): (u16, u16)) -> io::Result<UdpSocket> {
    let ip = match addr.ip() {
        ip if ip.is_loopback() => ip,
        IpAddr::V4(_) => Ipv4Addr::UNSPECIFIED.into(),
        IpAddr::V6(_) => Ipv6Addr::UNSPECIFIED.into(),
    };
    let mut last = Error::from(io::ErrorKind::AddrInUse);
    for port in low..=high {
        match UdpSocket::bind((ip, port)) {
            Ok(socket) => return Ok(socket),
            Err(e) => last = e,
        }
    }
    Err(last)
}
/// Explain one command, or all of them.
fn list(only: Option<&str>) -> io::Result<()> {
    let mut out = bu_sys::stdout();
    for (name, words, what) in COMMANDS.iter().filter(|(name, ..)| only.is_none_or(|one| one == *name)) {
        writeln!(out, "{}: {what}", format!("{name} {words}").trim_end())?;
    }
    out.flush()
}
fn range(text: &[u8]) -> Option<(u16, u16)> {
    let (low, high) = std::str::from_utf8(text).ok()?.split_once(':')?;
    let (low, high) = (low.parse().ok()?, high.parse().ok()?);
    (0 < low && low <= high).then_some((low, high))
}
fn run(args: &[OsString]) -> io::Result<()> {
    let mut client = Client::new();
    let mut peer = Vec::new();
    let mut chosen = None;
    let mut a = args.iter().map(|s| s.as_encoded_bytes());
    let mut command = None;
    let hint = || wrong("bad usage. Try 'tftp --help'".into());
    while let Some(b) = a.next() {
        match b {
            b"-V" | b"--version" => {
                return writeln!(
                    bu_sys::stdout(),
                    "{}",
                    bu_diag::version_line("tftp", env!("CARGO_PKG_VERSION"))
                )
            }
            b"--help" => {
                writeln!(bu_sys::stdout(), "{USAGE}")?;
                return list(None);
            }
            b"-c" => {
                command = Some(a.by_ref().collect::<Vec<_>>());
            }
            [b'-', flags @ ..] => {
                for flag in flags {
                    match flag {
                        b'4' => client.family = Family::V4,
                        b'6' => client.family = Family::V6,
                        b'v' => client.verbose = true,
                        b'l' => client.literal = true,
                        b'm' => {
                            let name = a.next().ok_or_else(hint)?;
                            chosen = Some(mode(name).ok_or_else(|| Error::other(BadMode(name.to_vec())))?);
                        }
                        b'R' => {
                            let text = a.next().ok_or_else(hint)?;
                            let bad = || wrong(format!("{}: not a range of ports", text.escape_ascii()));
                            client.ports = Some(range(text).ok_or_else(bad)?);
                        }
                        _ => return Err(hint()),
                    }
                }
            }
            _ => peer.push(b),
        }
    }
    if let Some(binary) = chosen {
        client.set_mode(binary)?;
    }
    match peer.as_slice() {
        [] => (),
        [host] => client.connect(host, None)?,
        [host, port] => client.connect(host, Some(port))?,
        _ => return Err(hint()),
    }
    if let Some(words) = command {
        if words.is_empty() {
            return Err(hint());
        }
        return client.execute(&words).map(|_| ());
    }
    while let Some(words) = ask("tftp>")? {
        let words: Vec<&[u8]> = words.iter().map(Vec::as_slice).collect();
        match client.execute(&words) {
            Ok(true) => {}
            Ok(false) => break,
            Err(e) => bu_sys::eprintln!("tftp: {}", bu_diag::file_error(&e)),
        }
    }
    Ok(())
}
/// An unknown transfer mode named by -m: a usage error with status 64.
#[derive(Debug)]
struct BadMode(Vec<u8>);
impl std::fmt::Display for BadMode {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "invalid mode: {}", self.0.escape_ascii())
    }
}
impl std::error::Error for BadMode {}
pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    match run(&argv.skip(1).collect::<Vec<_>>()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            if let Some(BadMode(name)) = e.get_ref().and_then(|d| d.downcast_ref()) {
                // The mode's bytes reach stderr unchanged.
                let _ =
                    io::stderr().write_all(&[b"tftp: invalid mode: ", &name[..], b"\n"].concat());
                return ExitCode::from(64);
            }
            bu_sys::eprintln!("tftp: {}", bu_diag::file_error(&e));
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_and_kinds_of_address() {
        let mut client = Client::new();
        for good in [[&b"rexmt"[..], b"2"], [b"ti", b"5"]] {
            assert!(client.execute(&good).unwrap());
        }
        for bad in ["0", "-1", "3x", ""] {
            assert!(
                client.execute(&[b"rexmt", bad.as_bytes()]).is_err(),
                "{bad}"
            );
        }
        assert_eq!((client.again, client.most), (2, 5));
        client.family = Family::V6;
        assert!(client.execute(&[b"connect", b"127.0.0.1"]).is_err() && client.remote.is_empty());
        assert!(client.execute(&[b"c", b"::1", b"70"]).is_ok());
        assert_eq!(client.remote, ["[::1]:70".parse().unwrap()]);
    }

    #[test]
    fn names_with_a_server() {
        let mut client = Client::new();
        assert!(client.place(b"file").is_err());
        assert_eq!(client.place(b"127.0.0.1:dir/file").unwrap(), b"dir/file");
        assert_eq!(client.remote, ["127.0.0.1:69".parse().unwrap()]);
        client.execute(&[b"connect", b"127.0.0.1", b"70"]).unwrap();
        assert_eq!(client.place(b"[::1]:a:b").unwrap(), b"a:b");
        assert_eq!(client.remote, ["[::1]:70".parse().unwrap()]);
        client.literal = true;
        assert_eq!(client.place(b"127.0.0.1:c").unwrap(), b"127.0.0.1:c");
        assert_eq!(client.remote, ["[::1]:70".parse().unwrap()]);
        assert!(command(b"t").is_err() && command(b"").is_err() && command(b"q").unwrap() == "quit");
    }

    #[test]
    fn a_range_of_ports() {
        assert_eq!(range(b"4000:4010"), Some((4000, 4010)));
        for bad in [&b"4000"[..], b"5:4", b"0:4", b"a:b", b"1:70000"] {
            assert_eq!(range(bad), None);
        }
        let taken = UdpSocket::bind("127.0.0.1:0").unwrap();
        let port = taken.local_addr().unwrap().port();
        let to = "127.0.0.1:69".parse().unwrap();
        assert_eq!(bind(to, (port, port)).unwrap_err().kind(), io::ErrorKind::AddrInUse);
    }

    #[test]
    fn any_packet_has_a_line() {
        let line = |packet: &[u8]| String::from_utf8(describe(false, packet)).unwrap();
        assert_eq!(line(b"\0\x03"), "received DATA <block=0, 0 bytes>\n");
        assert_eq!(line(b"\0\x05"), "received ERROR <code=0, msg=>\n");
        assert_eq!(line(b""), "received OACK <>\n");
        let good = [&b"\0\x01f\0octet\0"[..], b"\0\x03\0\x01text", b"\0\x04\0\x01", b"\0\x05\0\x01No file\0", b"\0\x06tsize\x001\0"];
        bu_damage::run("TFTP trace", 20_000, 1 << 16, &good.map(<[u8]>::to_vec), |packet| {
            assert!(describe(packet.len() % 2 == 0, packet).ends_with(b">\n"));
        });
    }
}
