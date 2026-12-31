//! rsync-ssl: rsync with a daemon behind TLS.
//!
//! It starts rsync with itself as the remote shell. rsync then starts it once more, with the host behind
//! `--HELPER` and the port in `RSYNC_PORT`, and that one carries the bytes of both sides.
#![forbid(unsafe_code)]
use bu_diag::Diagnostics;
use bu_sys::accounts::session::{read_password, wait_ready, Ready};
use bu_tls::{Authorities, Client, Fault, Identity, IdentityError, Settings, Trust, Version};
use std::{
    ffi::{OsStr, OsString},
    fs::File,
    io::{self, ErrorKind, Read, Write},
    net::{Shutdown, TcpStream},
    os::{
        fd::AsFd,
        unix::{ffi::OsStrExt, process::CommandExt},
    },
    process::{Command, ExitCode},
    time::Duration,
};

const NAME: &str = "rsync-ssl";
const HELPER: &str = "--HELPER";
const PORT: u16 = 874;
/// How much one read takes, and how much waits at most for a side that does not read.
const BLOCK: usize = 1 << 16;
const ROOM: usize = 1 << 18;
/// How long the server may do nothing at all once rsync has gone.
const LAST: Duration = Duration::from_secs(60);
const HELP: &str = "\
Usage: rsync-ssl [--type=TYPE] ARGUMENT...
Run rsync with a daemon behind TLS. One of the arguments is HOST::MODULE or rsync://HOST/MODULE.

  --type=TYPE   openssl, gnutls, or stunnel. All of them mean the TLS of this command
  --help        show this text
  --version     show the version

Every other argument is for rsync. The port is 874 unless --port, the URL, or RSYNC_SSL_PORT has another.
RSYNC_SSL_CA_CERT names the authorities to trust in place of the system's. An empty one takes any server.
RSYNC_SSL_CERT and RSYNC_SSL_KEY name a certificate for the server, and its key.
RSYNC_SSL_SKIP_HOSTNAME_CHECK=1 takes a good certificate for another name.
";

type Result<T> = std::result::Result<T, String>;

pub fn main(mut args: impl Iterator<Item = OsString>) -> ExitCode {
    let own = args.next().unwrap_or_else(|| NAME.into());
    let mut args: Vec<OsString> = args.collect();
    let diag = Diagnostics(NAME);
    match args.first().map(|arg| arg.as_bytes()) {
        None => return diag.usage("an argument for rsync is missing", 1),
        Some(b"--help") => return diag.help(HELP, 0),
        Some(b"--version") => return diag.version(env!("CARGO_PKG_VERSION"), 0),
        Some(word) if word == HELPER.as_bytes() => {
            // The user is one of the daemon, which gets the name from rsync itself.
            let at = if args.get(1).is_some_and(|word| word == "-l") { 3 } else { 1 };
            return match args.get(at).ok_or("no host".into()).and_then(|host| carry(host.as_bytes())) {
                Ok(()) => ExitCode::SUCCESS,
                Err(why) => diag.error(why, 1),
            };
        }
        Some(word) => {
            if let Some(kind) = word.strip_prefix(b"--type=") {
                std::env::set_var("RSYNC_SSL_TYPE", OsStr::from_bytes(kind));
                args.remove(0);
            }
        }
    }
    if !args.iter().any(|arg| names_daemon(arg.as_bytes())) {
        return diag.error("no argument names a daemon, as HOST::MODULE or rsync://HOST/MODULE do", 1);
    }
    let error = Command::new("rsync").arg(shell(own.as_bytes())).args(args).exec();
    let status = if error.kind() == ErrorKind::NotFound { 127 } else { 126 };
    diag.error(format!("cannot start rsync: {}", bu_inet::reason(&error)), status)
}
/// Whether rsync takes this argument for the place of a daemon.
fn names_daemon(arg: &[u8]) -> bool {
    !arg.starts_with(b"-") && bu_rsync::place::host(arg).is_some_and(|place| place.daemon)
}
/// The option that makes OWN the remote shell. rsync parts it at spaces, and knows quotes, which stand
/// for themselves when they are doubled.
fn shell(own: &[u8]) -> OsString {
    let mut out = b"--rsh='".to_vec();
    for b in own {
        out.extend(if *b == b'\'' { &b"''"[..] } else { std::slice::from_ref(b) });
    }
    if own.iter().all(|b| b.is_ascii_alphanumeric() || b"/._-+".contains(b)) {
        out = [b"--rsh=", own].concat();
    } else {
        out.push(b'\'');
    }
    out.extend([b" ", HELPER.as_bytes()].concat());
    OsStr::from_bytes(&out).to_owned()
}

/// What the variables ask for.
struct Terms {
    /// None is the system's.
    trusted: Option<Authorities>,
    anyone: bool,
    unnamed: bool,
    identity: Option<Identity>,
}
fn variable(name: &str) -> Option<OsString> {
    std::env::var_os(name)
}
fn is_set(name: &str) -> bool {
    variable(name).is_some_and(|value| value == "1")
}
fn load(name: &OsStr) -> Result<Vec<u8>> {
    std::fs::read(name).map_err(|e| format!("{}: {}", name.display(), bu_inet::reason(&e)))
}
/// The password of a private key, from the terminal.
fn phrase() -> Option<Vec<u8>> {
    let terminal = File::options().read(true).write(true).open("/dev/tty").ok()?;
    let found = read_password(terminal.as_fd(), "pass phrase:");
    found.ok().map(|secret| secret.0.clone())
}
impl Terms {
    fn read() -> Result<Self> {
        let given = variable("RSYNC_SSL_CA_CERT");
        let kind = variable("RSYNC_SSL_TYPE").unwrap_or_default();
        match kind.as_bytes() {
            b"" | b"openssl" | b"gnutls" => {}
            b"stunnel" if given.is_some() || is_set("RSYNC_SSL_ALLOW_INSECURE_STUNNEL") => {}
            b"stunnel" => return Err("the type stunnel needs RSYNC_SSL_CA_CERT, or RSYNC_SSL_ALLOW_INSECURE_STUNNEL=1".into()),
            _ => return Err(format!("unknown type of TLS: {}", kind.display())),
        }
        let trusted = match given.as_ref().filter(|name| !name.is_empty()) {
            Some(name) => {
                let own = Authorities::read(&load(name)?);
                Some(own.ok_or_else(|| format!("{}: no certificate is there", name.display()))?)
            }
            None => None,
        };
        let identity = match variable("RSYNC_SSL_CERT").filter(|name| !name.is_empty()) {
            None => None,
            Some(name) => {
                let chain = load(&name)?;
                let key = variable("RSYNC_SSL_KEY").filter(|name| !name.is_empty()).unwrap_or_else(|| name.clone());
                let found = Identity::open(&chain, &load(&key)?, &mut phrase);
                Some(found.map_err(|why| {
                    let place = if matches!(why, IdentityError::Certificate) { &name } else { &key };
                    format!("{}: {why}", place.display())
                })?)
            }
        };
        let anyone = trusted.is_none() && (given.is_some() || kind == "stunnel");
        Ok(Self { trusted, anyone, unnamed: is_set("RSYNC_SSL_SKIP_HOSTNAME_CHECK"), identity })
    }
    fn port() -> Result<u16> {
        let number = |name: &str| variable(name).filter(|value| !value.is_empty() && value != "0");
        let Some(value) = number("RSYNC_PORT").or_else(|| number("RSYNC_SSL_PORT")) else { return Ok(PORT) };
        value.to_str().and_then(|value| value.parse().ok()).ok_or_else(|| format!("invalid port: {}", value.display()))
    }
}

/// What still has to go out on a way that does not wait.
#[derive(Default)]
struct Waiting {
    data: Vec<u8>,
    at: usize,
}
impl Waiting {
    fn len(&self) -> usize {
        self.data.len() - self.at
    }
    fn send(&mut self, to: &mut impl Write) -> io::Result<()> {
        while self.len() > 0 {
            match to.write(&self.data[self.at..]) {
                Ok(0) => return Err(ErrorKind::WriteZero.into()),
                Ok(size) => self.at += size,
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) if e.kind() == ErrorKind::WouldBlock => return Ok(()),
                Err(e) => return Err(e),
            }
        }
        self.data.clear();
        self.at = 0;
        Ok(())
    }
}
/// The connection under TLS. It waits during the handshake, and never after it.
struct Wire {
    stream: TcpStream,
    out: Waiting,
    /// The server takes nothing more. What it said before that can still be read.
    shut: bool,
    /// Something that rsync wrote did not get to it.
    lost: bool,
}
impl Wire {
    fn new(stream: TcpStream) -> Self {
        Self { stream, out: Waiting::default(), shut: false, lost: false }
    }
    fn push(&mut self) {
        if !self.shut && self.out.send(&mut self.stream).is_err() {
            (self.shut, self.lost) = (true, true);
        }
        if self.shut {
            self.out = Waiting::default();
        }
    }
}
impl Read for Wire {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        self.push();
        self.stream.read(buffer)
    }
}
impl Write for Wire {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        // Only a server that asks for more and more answers of TLS itself, and reads none, gets here.
        if self.out.len() > 4 * ROOM {
            return Err(io::Error::other("the server does not read"));
        }
        self.out.data.extend(data);
        Ok(data.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}
impl Drop for Wire {
    /// The alert about a handshake that failed still goes out.
    fn drop(&mut self) {
        self.push();
    }
}

fn reason(e: &io::Error) -> String {
    match e.get_ref() {
        _ if Fault::of(e).is_none() && e.kind() == ErrorKind::UnexpectedEof => "the server ended the connection".into(),
        Some(own) => own.to_string(),
        None => bu_inet::reason(e).to_string(),
    }
}
/// Carry the bytes between rsync and the daemon at HOST.
fn carry(host: &[u8]) -> Result<()> {
    let terms = Terms::read()?;
    let port = Terms::port()?;
    let place = format!("{}:{port}", String::from_utf8_lossy(&bu_tls::printable(host)));
    let addresses = bu_inet::endpoints(host, port).map_err(|e| format!("{place}: {}", bu_inet::lookup_reason(&e)))?;
    let stream = bu_inet::try_addresses(&addresses, |address| bu_inet::connect(address, None));
    let stream = stream.map_err(|e| format!("{place}: {}", bu_inet::reason(&e)))?;
    let _ = stream.set_nodelay(true);
    let failed = |e: io::Error| format!("{place}: {}", reason(&e));
    let settings = Settings {
        trust: match &terms.trusted {
            _ if terms.anyone => Trust::Anyone,
            Some(own) => Trust::Only(own),
            None => Trust::System,
        },
        identity: terms.identity.as_ref(),
        oldest: Version::Tls12,
        unnamed: terms.unnamed || terms.anyone,
        ..Settings::default()
    };
    let mut client = Client::connect(Wire::new(stream), host, &settings).map_err(failed)?;
    client.get_ref().stream.set_nonblocking(true).map_err(failed)?;
    relay(&mut client).map_err(failed)
}
/// Carry the bytes both ways until it is over. Only the wait for all sides at once ever waits: each side may write while
/// the other one does, and may take nothing until it has written all.
fn relay(client: &mut Client<Wire>) -> io::Result<()> {
    let mut input = File::from(io::stdin().as_fd().try_clone_to_owned()?);
    let mut output = File::from(io::stdout().as_fd().try_clone_to_owned()?);
    bu_sys::nonblocking(input.as_fd())?;
    bu_sys::nonblocking(output.as_fd())?;
    let mut back = Waiting::default();
    let mut buffer = vec![0; BLOCK];
    // How the server ended, whether rsync has ended what it says, and whether it reads nothing more.
    let (mut end, mut said, mut deaf) = (None, false, false);
    loop {
        // Whether the server has said nothing more for now, and how much of it came in this round, which has to end.
        let (mut dry, mut came) = (false, 0);
        while end.is_none() && !dry && back.len() < ROOM && came < ROOM {
            match client.read(&mut buffer) {
                Ok(0) => end = Some(Ok(())),
                Ok(size) => {
                    came += size;
                    back.data.extend(&buffer[..size]);
                }
                Err(e) if e.kind() == ErrorKind::WouldBlock => dry = true,
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) => end = Some(Err(e)),
            }
            if deaf {
                back = Waiting::default();
            }
        }
        match back.send(&mut output) {
            Err(e) if matches!(e.kind(), ErrorKind::BrokenPipe | ErrorKind::ConnectionReset) => {
                deaf = true;
                back = Waiting::default();
            }
            result => result?,
        }
        let wire = client.get_mut();
        wire.push();
        let gone = said && deaf;
        let handed = gone && wire.out.len() == 0 && !wire.lost;
        // What came ahead of an error is still for rsync.
        if let Some(end) = end.take_if(|_| back.len() == 0) {
            return match end {
                // Nobody is left who could miss anything.
                Err(e) if handed && matches!(Fault::of(&e), Some(Fault::Cut)) => Ok(()),
                end => end,
            };
        }
        if handed && !wire.shut {
            // This waits for the server's end all the same, since the system would take back what the server has not
            // read yet if this end went first.
            let _ = wire.stream.shutdown(Shutdown::Write);
            wire.shut = true;
        }
        // Once the server takes nothing more, what rsync says is read all the same, since rsync may read nothing before
        // it has said it.
        let ends = end.is_some() || wire.shut;
        let takes = !said && (ends || wire.out.len() < ROOM);
        let hears = end.is_none() && back.len() < ROOM;
        // A side that has ended is told of even if nobody asks, so only those that count are looked at.
        let mut fds = Vec::with_capacity(3);
        if !deaf {
            fds.push(Ready::new(output.as_fd(), false, back.len() > 0));
        }
        if takes {
            fds.push(Ready::new(input.as_fd(), true, false));
        }
        if hears || wire.out.len() > 0 {
            fds.push(Ready::new(wire.stream.as_fd(), hears, wire.out.len() > 0));
        }
        let more = hears && !dry;
        let wait = if more { Some(Duration::ZERO) } else { gone.then_some(LAST) };
        match wait_ready(&mut fds, wait) {
            Err(e) if e.kind() != ErrorKind::Interrupted => return Err(e),
            Err(_) => continue,
            Ok(0) if !more => {
                end = Some(Err(io::Error::new(ErrorKind::TimedOut, "the server does not end the connection")));
                continue;
            }
            Ok(_) => {}
        }
        let asks = takes && fds[usize::from(!deaf)].ready;
        deaf |= fds[0].ready && back.len() == 0;
        if !asks {
            continue;
        }
        let told = match input.read(&mut buffer) {
            Ok(0) => {
                // The server hears that this was all, and may still say how it went.
                said = true;
                if ends { Ok(()) } else { client.finish() }
            }
            Ok(_) if ends => {
                client.get_mut().lost = true;
                Ok(())
            }
            Ok(size) => client.write_all(&buffer[..size]),
            Err(e) if matches!(e.kind(), ErrorKind::Interrupted | ErrorKind::WouldBlock) => Ok(()),
            Err(e) => return Err(e),
        };
        if let Err(e) = told {
            end.get_or_insert(Err(e));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_that_name_a_daemon() {
        for arg in ["rsync://host/m", "RSYNC://host/m", "host::m", "me@[::1]::m", "[::1]::m/a::b", "host::m/a@2026", "me@host::m/a@b:c"] {
            assert!(names_daemon(arg.as_bytes()), "{arg}");
        }
        for arg in ["host:m", "dir/", "--exclude=a::b", "-a", "./old::tree/", "/a/old::tree", "host:a::b", "[::1]:m", "[::1"] {
            assert!(!names_daemon(arg.as_bytes()), "{arg}");
        }
    }
    #[test]
    fn a_path_with_a_space_stays_one_word() {
        assert_eq!(shell(b"/bin/rsync-ssl"), "--rsh=/bin/rsync-ssl --HELPER");
        assert_eq!(shell(b"/a b/it's"), "--rsh='/a b/it''s' --HELPER");
    }
}
