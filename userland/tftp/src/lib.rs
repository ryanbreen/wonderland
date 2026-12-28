//! TFTP command mode and interactive transfers.
#![forbid(unsafe_code)]
use bu_inet::Family;
use bu_tftp::{Patience, Refused};
use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, BufRead, IsTerminal, Read, Write},
    net::SocketAddr,
    os::unix::ffi::OsStrExt,
    process::ExitCode,
    time::{Duration, Instant},
};
const USAGE: &str = "Usage: tftp [-4] [-6] [-v] [-m binary|ascii] [HOST [PORT]] [-c COMMAND ...]
Commands: connect HOST [PORT], get REMOTE [LOCAL], put LOCAL [REMOTE],
binary, ascii, mode [MODE], verbose, rexmt SECONDS, timeout SECONDS, status,
and quit. Interactive lines are limited to 4096 bytes.";
const OPTIONS: &str = "
  -4, -6       use IPv4 or IPv6 only
  -v           say more, as the command verbose does
  -m MODE      start in this mode
  -c COMMAND   run one command, and end
  -V           show the version";
fn usage() -> io::Error {
    io::Error::other(USAGE)
}
fn mode(name: &[u8]) -> io::Result<bool> {
    match name {
        b"binary" | b"octet" | b"image" => Ok(true),
        b"ascii" | b"netascii" => Ok(false),
        _ => Err(usage()),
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
struct Client {
    host: Vec<u8>,
    remote: Vec<SocketAddr>,
    family: Family,
    binary: bool,
    verbose: bool,
    /// The seconds until a packet goes out again, and until the transfer is given up.
    again: u32,
    most: u32,
}
impl Client {
    fn new() -> Self {
        Self {
            host: Vec::new(),
            remote: Vec::new(),
            family: Family::Any,
            binary: false,
            verbose: false,
            again: 5,
            most: 25,
        }
    }
    fn mode(&self) -> &'static str {
        match self.binary {
            true => "octet",
            false => "netascii",
        }
    }
    fn set_mode(&mut self, name: &[u8]) -> io::Result<()> {
        self.binary = mode(name)?;
        match self.verbose {
            true => say(&[b"mode set to ", self.mode().as_bytes(), b"\n"]),
            false => Ok(()),
        }
    }
    fn connect(&mut self, args: &[&[u8]]) -> io::Result<()> {
        if !(1..=2).contains(&args.len()) {
            return Err(usage());
        }
        let port = args
            .get(1)
            .map_or(Ok(69), |b| bu_inet::service(b, b"udp"))?;
        self.remote = bu_inet::endpoints_of(args[0], port, self.family)?;
        self.host = args[0].to_vec();
        match self.remote.first() {
            Some(first) if self.verbose => {
                let place = format!(" ({}), port {port}\n", first.ip());
                say(&[b"Connected to ", &self.host, place.as_bytes()])
            }
            _ => Ok(()),
        }
    }
    fn execute(&mut self, args: &[&[u8]]) -> io::Result<bool> {
        match args {
            [] => {}
            [b"quit" | b"q"] => return Ok(false),
            [name @ (b"binary" | b"ascii")] | [b"mode", name] => self.set_mode(name)?,
            [b"mode"] => {
                let mode = self.mode().as_bytes();
                say(&[b"Using ", mode, b" mode to transfer files.\n"])?
            }
            [b"verbose"] => {
                self.verbose = !self.verbose;
                let how: &[u8] = if self.verbose { b"on" } else { b"off" };
                say(&[b"Verbose mode ", how, b".\n"])?
            }
            [verb @ (b"rexmt" | b"timeout"), value] => {
                let seconds = std::str::from_utf8(value).ok().and_then(|v| v.parse().ok());
                let seconds = seconds.filter(|&n| n > 0).ok_or_else(|| {
                    io::Error::other(format!("{}: bad value", value.escape_ascii()))
                })?;
                match *verb {
                    b"rexmt" => self.again = seconds,
                    _ => self.most = seconds,
                }
            }
            [b"connect", rest @ ..] => self.connect(rest)?,
            [b"status"] => {
                match self.remote.is_empty() {
                    true => say(&[b"Not connected.\n"])?,
                    false => say(&[b"Connected to ", &self.host, b".\n"])?,
                }
                let text = format!(
                    "Mode: {} Verbose: {}\nRexmt-interval: {} seconds, Max-timeout: {} seconds\n",
                    self.mode(),
                    if self.verbose { "on" } else { "off" },
                    self.again,
                    self.most
                );
                say(&[text.as_bytes()])?
            }
            [b"?" | b"help"] => writeln!(bu_sys::stdout(), "{USAGE}")?,
            [verb @ (b"get" | b"put"), src, rest @ ..] if rest.len() <= 1 => {
                let dest = rest
                    .first()
                    .copied()
                    .unwrap_or_else(|| src.rsplit(|b| *b == b'/').next().unwrap_or_default());
                if self.remote.is_empty() {
                    return Err(io::Error::other("not connected"));
                }
                // The local file is opened first, so a get the server
                // refuses still leaves it created and emptied, as the
                // reference does. Neither a refusal nor a local file error
                // changes the exit status.
                let (local, file) = if *verb == b"get" {
                    (dest, File::create(OsStr::from_bytes(dest)))
                } else {
                    (*src, File::open(OsStr::from_bytes(src)))
                };
                let file = match file {
                    Ok(file) => file,
                    Err(e) => {
                        let reason = bu_diag::file_error(&e);
                        let line = [b"tftp: ", local, b": ", reason.as_bytes(), b"\n"].concat();
                        bu_sys::messages().write_all(&line)?;
                        return Ok(true);
                    }
                };
                let (binary, host) = (self.binary, &self.host[..]);
                if self.verbose {
                    let end = format!(" [{}]\n", self.mode());
                    let end = end.as_bytes();
                    match *verb == b"get" {
                        true => say(&[b"getting from ", host, b":", src, b" to ", dest, end])?,
                        false => say(&[b"putting ", src, b" to ", host, b":", dest, end])?,
                    }
                }
                let patience = Patience {
                    times: self.most.div_ceil(self.again),
                    wait: Duration::from_secs(self.again.into()),
                    always: true,
                    ..Patience::default()
                };
                let mut file = Counted {
                    file,
                    binary,
                    bytes: 0,
                };
                let start = Instant::now();
                let (done, result) = if *verb == b"get" {
                    let result = bu_tftp::get(&self.remote, src, binary, &mut file, None, patience);
                    ("Received", result)
                } else {
                    let result =
                        bu_tftp::put(&self.remote, dest, binary, &mut file, None, patience);
                    ("Sent", result)
                };
                if result.is_ok() && self.verbose {
                    let (bytes, seconds) = (file.bytes, start.elapsed().as_secs_f64());
                    let speed = bytes as f64 * 8.0 / seconds.max(1e-9);
                    let text = format!(
                        "{done} {bytes} bytes in {seconds:.1} seconds [{speed:.0} bit/s]\n"
                    );
                    say(&[text.as_bytes()])?;
                }
                if let Err(e) = result {
                    let Some(refused) = e.get_ref().and_then(|d| d.downcast_ref::<Refused>())
                    else {
                        return Err(e);
                    };
                    let code = refused.code.to_string();
                    say(&[
                        b"Error code ",
                        code.as_bytes(),
                        b": ",
                        &refused.message,
                        b"\n",
                    ])?;
                }
            }
            _ => return Err(usage()),
        }
        Ok(true)
    }
}
fn run(args: &[OsString]) -> io::Result<()> {
    let mut client = Client::new();
    let mut peer = Vec::new();
    let mut a = args.iter().map(|s| s.as_encoded_bytes());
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
                writeln!(bu_sys::stdout(), "{USAGE}\n{OPTIONS}")?;
                return Ok(());
            }
            b"-c" => {
                if !peer.is_empty() {
                    client.connect(&peer)?
                }
                let cmd = a.collect::<Vec<_>>();
                if cmd.is_empty() {
                    return Err(usage());
                }
                client.execute(&cmd)?;
                return Ok(());
            }
            [b'-', flags @ ..] => {
                for flag in flags {
                    match flag {
                        b'4' => client.family = Family::V4,
                        b'6' => client.family = Family::V6,
                        b'v' => client.verbose = true,
                        b'm' => {
                            let name = a.next().ok_or_else(usage)?;
                            mode(name).map_err(|_| io::Error::other(BadMode(name.to_vec())))?;
                            client.set_mode(name)?
                        }
                        _ => return Err(usage()),
                    }
                }
            }
            _ => peer.push(b),
        }
    }
    if !peer.is_empty() {
        client.connect(&peer)?
    }
    let mut input = io::stdin().lock();
    loop {
        if input.is_terminal() {
            bu_sys::print!("tftp> ");
            bu_sys::stdout().flush()?
        }
        let mut buf = Vec::new();
        let n = input.by_ref().take(4097).read_until(10, &mut buf)?;
        if n == 0 {
            break;
        }
        if n > 4096 {
            return Err(io::Error::other("command too long"));
        }
        let fields = buf
            .split(u8::is_ascii_whitespace)
            .filter(|v| !v.is_empty())
            .collect::<Vec<_>>();
        match client.execute(&fields) {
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
        for good in [[&b"rexmt"[..], b"2"], [b"timeout", b"5"]] {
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
        assert!(client.connect(&[b"127.0.0.1"]).is_err() && client.remote.is_empty());
        assert!(client.connect(&[b"::1", b"70"]).is_ok());
        assert_eq!(client.remote, ["[::1]:70".parse().unwrap()]);
    }
}
