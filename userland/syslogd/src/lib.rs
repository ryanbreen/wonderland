//! syslogd, as the manual of GNU Inetutils describes it: messages of local sockets, the
//! network, and the kernel go where syslog.conf(5) sends them.
#![forbid(unsafe_code)]
mod forward;
mod journal;
mod names;
mod output;
use bu_opt::{Arg, Parsed, Spec};
use bu_sys::{
    sender::{self, Sender},
    signal::{sigaction, Sigaction, SIGHUP, SIGINT, SIGQUIT, SIGTERM},
    socket::{self, Setting},
};
use journal::Journal;
use names::Names;
use output::{named, Message, Outputs};
use std::{
    ffi::{OsStr, OsString},
    fs::{self, File, OpenOptions},
    io::{self, BufRead, Read, Write},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket},
    os::{
        fd::{AsFd, BorrowedFd},
        unix::{
            ffi::OsStrExt,
            fs::{FileTypeExt, OpenOptionsExt, PermissionsExt},
            net::UnixDatagram,
        },
    },
    path::{Path, PathBuf},
    process::ExitCode,
    time::{Duration, Instant},
};

const OPTIONS: &[Spec] = &[
    Spec::new("ipv4", Some('4'), Arg::Flag),
    Spec::new("ipv6", Some('6'), Arg::Flag),
    Spec::new("ipany", None, Arg::Flag),
    Spec::new("journal", None, Arg::Required),
    Spec::new("more-sockets", Some('a'), Arg::Required),
    Spec::new("bind", Some('b'), Arg::Required),
    Spec::new("bind-port", Some('B'), Arg::Required),
    Spec::new("debug", Some('d'), Arg::Flag),
    Spec::new("rcdir", Some('D'), Arg::Required),
    Spec::new("rcfile", Some('f'), Arg::Required),
    Spec::new("hop", Some('h'), Arg::Flag),
    Spec::new("short-hosts", Some('l'), Arg::Required),
    Spec::new("mark", Some('m'), Arg::Required),
    Spec::new("no-forward", None, Arg::Flag),
    Spec::new("no-klog", None, Arg::Flag),
    Spec::new("no-unixaf", None, Arg::Flag),
    Spec::new("no-detach", Some('n'), Arg::Flag),
    Spec::new("socket", Some('p'), Arg::Required),
    Spec::new("pidfile", Some('P'), Arg::Required),
    Spec::new("inet", Some('r'), Arg::Flag),
    Spec::new("strip-domains", Some('s'), Arg::Required),
    Spec::new("sync", Some('S'), Arg::Flag),
    Spec::new("local-time", Some('T'), Arg::Flag),
    Spec::new("input", None, Arg::Required),
    Spec::new("help", Some('?'), Arg::Flag),
    Spec::new("version", Some('V'), Arg::Flag),
];
const HELP: &str = "Usage: syslogd [OPTION]...
Write the messages of the system log where /etc/syslog.conf sends them.
  -n, --no-detach       stay in the foreground
  -d, --debug           show the rules and each message; stay in the foreground
  -f, --rcfile=FILE     read the rules from FILE, not /etc/syslog.conf
  -D, --rcdir=DIR       read more rules from the files in DIR, not /etc/syslog.d
  -p, --socket=FILE     listen on this socket, not on the system's
  -a SOCKET             listen on this socket too
      --no-unixaf       listen on no such sockets
      --no-klog         leave the kernel's messages out
  -r, --inet            take messages from the network, over UDP
  -b, --bind=ADDR       listen on this address only
  -B, --bind-port=PORT  listen on this port, not 514
  -4, --ipv4            listen with IPv4 (default); -6, --ipv6: with IPv6
      --ipany           listen with both
  -h, --hop             send messages of other hosts on
      --no-forward      send nothing to other hosts
  -l HOSTS              log these hosts by the first part of their names
  -s DOMAINS            leave these domains out of the names of hosts
  -T, --local-time      give messages the time of their arrival
  -m, --mark=MINUTES    write a mark when nothing else came; 0 for none
  -S, --sync            bring each line to the disk at once
      --journal=DIR     keep each message in the journal in this folder too,
                        as is done in /var/log/journal on Breenix
  -P, --pidfile=FILE    write the process ID to this file
      --input -         route the lines of standard input, and end
  -?, --help            show this text; -V, --version: the version
HOSTS and DOMAINS are lists with colons between the names.";

/// syslog.err and syslog.info, for this program's own messages, and mark.info.
const ERROR: u8 = 43;
const INFO: u8 = 46;
const MARK: u8 = 198;
/// The longest sleep. A signal that comes just before one is seen after it.
const SLEEP: Duration = Duration::from_secs(30);
/// Set for the process in the background, until it listens.
const BACKGROUND: &str = "SYSLOGD_BACKGROUND";
const READY: &[u8] = b"\0";

fn bad(s: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, s.to_owned())
}

/// An error in how the command was written.
fn usage(what: &OsStr) -> ExitCode {
    let mut out = io::stderr().lock();
    let _ = out.write_all(&[b"syslogd: ", what.as_bytes(), b"\n"].concat());
    let _ = writeln!(
        out,
        "Try 'syslogd --help' or 'syslogd --usage' for more information."
    );
    ExitCode::from(64)
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let args: Vec<_> = argv.skip(1).collect();
    // --usage is the short form of the help.
    let parsed = match bu_opt::getopt_native(OPTIONS, &args) {
        Ok(p) => p,
        Err(_) if args.iter().any(|a| a == "--usage") => {
            return bu_sys::finish("syslogd", writeln!(bu_sys::stdout(), "{HELP}"));
        }
        Err(e) => return usage(&e),
    };
    for o in &parsed.options {
        match o.name {
            "help" => return bu_sys::finish("syslogd", writeln!(bu_sys::stdout(), "{HELP}")),
            "version" => {
                let line = bu_diag::version_line("syslogd", env!("CARGO_PKG_VERSION"));
                return bu_sys::finish("syslogd", writeln!(bu_sys::stdout(), "{line}"));
            }
            "mark" => {
                let value = o.value.map_or(&b""[..], OsStr::as_bytes);
                let digits = value.iter().take_while(|b| b.is_ascii_digit()).count();
                if digits < value.len() {
                    let what = format!(
                        "invalid value (\x60{}' near \x60{}')",
                        String::from_utf8_lossy(value).escape_debug(),
                        String::from_utf8_lossy(&value[digits..]).escape_debug()
                    );
                    return usage(OsStr::new(&what));
                }
            }
            _ => (),
        }
    }
    if !parsed.operands.is_empty() {
        return usage(OsStr::new("Too many arguments"));
    }
    match run(&parsed, &args) {
        Ok(status) => ExitCode::from(status),
        Err(e) => {
            let _ = writeln!(io::stderr(), "syslogd: {}", bu_diag::file_error(&e));
            ExitCode::from(64)
        }
    }
}

/// Whether the message starts with the time that RFC 3164 describes.
fn stamped(msg: &[u8]) -> bool {
    const MONTHS: &[u8] = b"JanFebMarAprMayJunJulAugSepOctNovDec";
    msg.len() >= 16
        && MONTHS.chunks(3).any(|month| *month == msg[..3])
        && msg[3] == b' '
        && msg[6] == b' '
        && msg[15] == b' '
        && msg[9] == b':'
        && msg[12] == b':'
        && (msg[4] == b' ' || msg[4].is_ascii_digit())
        && [5, 7, 8, 10, 11, 13, 14]
            .iter()
            .all(|&i| msg[i].is_ascii_digit())
}

fn now() -> Vec<u8> {
    // Without a clock there is still a message.
    bu_syslog::stamp(false).unwrap_or_default().into_bytes()
}

/// The name of this host.
fn host() -> Vec<u8> {
    let fields = bu_sys::system_fields();
    fields.map_or_else(|_| b"localhost".to_vec(), |f| f[1].as_bytes().to_vec())
}

/// A message without its host.
fn message(wire: &[u8], own_time: bool) -> Message {
    let (priority, text) = bu_syslog::decode(wire);
    let text = text.strip_suffix(b"\0").unwrap_or(text);
    let text = text.strip_suffix(b"\n").unwrap_or(text);
    let (stamp, text) = match stamped(text) {
        true if own_time => (now(), &text[16..]),
        true => (text[..15].to_vec(), &text[16..]),
        false => (now(), text),
    };
    // Whoever sends a message would otherwise tell the terminal of a reader what to do.
    let mut body = Vec::with_capacity(text.len());
    for &b in text {
        match b {
            b'\n' | 0 => body.push(b' '),
            b'\t' => body.push(b),
            ..b' ' => body.extend([b'^', b ^ 0x40]),
            _ => body.push(b),
        }
    }
    Message {
        priority,
        stamp,
        host: Vec::new(),
        body,
        stays: false,
        sender: None,
    }
}

/// The kernel's messages, which come as lines.
struct Kernel {
    file: File,
    part: Vec<u8>,
}
impl Kernel {
    /// Not everybody may read them, and a container has none.
    fn open() -> Option<Self> {
        if !cfg!(target_os = "linux") {
            return None;
        }
        let mut options = OpenOptions::new();
        options
            .read(true)
            .custom_flags(bu_sys::OpenFlags::NONBLOCK as i32);
        let file = options.open("/proc/kmsg").ok()?;
        Some(Self {
            file,
            part: Vec::new(),
        })
    }

    /// The lines that are there. The second value tells that no more will come.
    fn read(&mut self) -> (Vec<Vec<u8>>, bool) {
        let mut bytes = [0; 8192];
        let end = match self.file.read(&mut bytes) {
            Ok(0) => true,
            Ok(n) => {
                self.part.extend_from_slice(&bytes[..n]);
                false
            }
            Err(e) => !matches!(
                e.kind(),
                io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted | io::ErrorKind::BrokenPipe
            ),
        };
        let mut lines: Vec<Vec<u8>> = self.part.split(|&b| b == b'\n').map(Vec::from).collect();
        self.part = lines.pop().unwrap_or_default();
        lines.retain(|line| !line.is_empty());
        (lines, end)
    }
}

/// What the options say about the network.
struct Net {
    address: Option<Vec<u8>>,
    port: u16,
    four: bool,
    six: bool,
}
impl Net {
    fn bind(&self) -> io::Result<Vec<UdpSocket>> {
        let any = [Ipv4Addr::UNSPECIFIED.into(), Ipv6Addr::UNSPECIFIED.into()];
        let mut addresses: Vec<_> = match &self.address {
            None => any.map(|ip: IpAddr| SocketAddr::new(ip, self.port)).into(),
            Some(name) => bu_inet::endpoints(name, self.port)?,
        };
        addresses.retain(|a| if a.is_ipv4() { self.four } else { self.six });
        addresses.dedup();
        if addresses.is_empty() {
            return Err(bad("no address of the chosen kind"));
        }
        let open = |address: &SocketAddr| {
            let socket = socket::create(*address, socket::Kind::Datagram)?;
            if address.is_ipv6() {
                socket::set(socket.as_fd(), Setting::OnlySix, 1)?;
            }
            socket::set_local(socket.as_fd(), *address)?;
            Ok(UdpSocket::from(socket))
        };
        let open = |a: &SocketAddr| open(a).map_err(|e| named(Path::new(&a.to_string()), &e));
        addresses.iter().map(open).collect()
    }
}

/// A socket in the file system, which goes with the program.
struct Local(UnixDatagram, PathBuf);
impl Local {
    fn bind(path: &Path) -> io::Result<Self> {
        let bind = || {
            if fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_socket()) {
                let test = UnixDatagram::unbound()?;
                if test
                    .connect(path)
                    .is_err_and(|e| e.kind() == io::ErrorKind::ConnectionRefused)
                {
                    fs::remove_file(path)?;
                }
            }
            let socket = UnixDatagram::bind(path)?;
            // Where the kernel does not say who sends, nobody knows it.
            let _ = sender::ask(&socket);
            fs::set_permissions(path, fs::Permissions::from_mode(0o666))?;
            Ok(socket)
        };
        let socket = bind().map_err(|e| named(path, &e))?;
        Ok(Self(socket, path.to_path_buf()))
    }
}
impl Drop for Local {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.1);
    }
}

struct Daemon {
    outputs: Outputs,
    journal: Option<Journal>,
    /// The folder of the journal, and the socket that it comes with, if it is not there without one.
    place: Option<(PathBuf, Option<PathBuf>)>,
    sync: bool,
    names: Names<Message>,
    own_time: bool,
    /// Send on what comes from other hosts.
    hop: bool,
    remote: bool,
}
impl Daemon {
    /// Open the journal, once the socket that it comes with is there.
    fn open_journal(&mut self, local: &[Local]) {
        let is_there = |socket: &PathBuf| local.iter().any(|l| l.1 == *socket);
        if let Some((folder, socket)) = &self.place {
            if self.journal.is_none() && socket.as_ref().is_none_or(is_there) {
                self.journal = Some(Journal::new(folder, self.sync));
            }
        }
    }

    /// A message of this host.
    fn own(&mut self, mut message: Message) {
        message.host = host();
        self.log(&message);
    }

    fn log(&mut self, message: &Message) {
        self.keep(message);
        let wrong = self.outputs.write(message);
        self.complain(wrong);
    }

    /// Bring a message into the journal. An error of the journal is for the other logs, and there once.
    fn keep(&mut self, message: &Message) {
        if let Some(wrong) = self.journal.as_mut().and_then(|j| j.keep(message)) {
            self.report(&wrong);
        }
    }

    fn report(&mut self, text: &str) -> Message {
        let _ = writeln!(io::stderr(), "syslogd: {text}");
        let mut message = own(ERROR, text);
        message.host = host();
        // An error about this report is only shown here.
        for text in self.outputs.write(&message) {
            let _ = writeln!(io::stderr(), "syslogd: {text}");
        }
        message
    }

    /// Report errors here and in the logs.
    fn complain(&mut self, wrong: Vec<String>) {
        for text in wrong {
            let message = self.report(&text);
            self.keep(&message);
        }
    }

    fn started(&mut self, stays: bool) {
        let how = if self.remote {
            " (remote reception)"
        } else {
            ""
        };
        let version = env!("CARGO_PKG_VERSION");
        let mut start = own(INFO, &format!("restart{how} (Wonderland {version})"));
        start.stays = stays;
        start.host = host();
        self.keep(&start);
        start.body = format!("syslogd (Wonderland {version}): restart{how}").into();
        let wrong = self.outputs.write(&start);
        self.complain(wrong);
    }

    fn receive(&mut self, wire: &[u8], sender: Option<Sender>, peer: Option<IpAddr>) {
        let mut message = message(wire, self.own_time);
        message.sender = sender;
        let Some(ip) = peer else {
            return self.own(message);
        };
        message.stays = !self.hop;
        if let Some((host, message)) = self.names.of(ip, message) {
            self.log(&Message { host, ..message });
        }
    }

    fn named(&mut self, messages: Vec<(Vec<u8>, Message)>) {
        for (host, message) in messages {
            self.log(&Message { host, ..message });
        }
    }
}

/// A message of this program without its host.
fn own(priority: u8, text: &str) -> Message {
    let line = format!("<{priority}>syslogd: {text}");
    let sender = Sender {
        pid: std::process::id(),
        uid: bu_sys::user_ids().1,
    };
    Message {
        sender: Some(sender),
        ..message(line.as_bytes(), false)
    }
}

fn run(p: &Parsed<'_>, args: &[OsString]) -> io::Result<u8> {
    // A service outlives whoever reads its messages.
    bu_sys::ignore_sigpipe()?;
    let has = |s| p.options.iter().any(|o| o.name == s);
    let values = |s| {
        let all = p.options.iter().filter(move |o| o.name == s);
        all.filter_map(|o| o.value)
    };
    let value = |s| values(s).next_back();
    let list = |s| -> Vec<Vec<u8>> {
        let names = values(s).flat_map(|v| v.as_bytes().split(|&b| b == b':'));
        names.filter(|n| !n.is_empty()).map(Vec::from).collect()
    };
    let input = has("input");
    if value("input").is_some_and(|v| v != "-") {
        return Err(bad("unexpected input"));
    }
    let (outputs, wrong) = Outputs::load(output::Options {
        file: value("rcfile").map(place),
        directory: place(value("rcdir").unwrap_or(OsStr::new("/etc/syslog.d"))),
        sync: has("sync"),
        debug: has("debug"),
        alone: has("no-forward"),
    })?;
    if !has("no-detach") && !has("debug") && !input {
        return detach(args);
    }

    let mut local = Vec::new();
    let mut later = Later::default();
    if !has("no-unixaf") {
        let main = value("socket").unwrap_or(OsStr::new(bu_syslog::SOCKET));
        later.sockets.push(place(main));
        later.sockets.extend(values("more-sockets").map(place));
    }
    let missing = only_full(later.open_sockets(&mut local))?;
    let mut udp = Vec::new();
    if has("inet") {
        let family = p.options.iter().rev().map(|o| o.name);
        let family = family
            .clone()
            .find(|n| matches!(*n, "ipv4" | "ipv6" | "ipany"));
        let port = value("bind-port").unwrap_or(OsStr::new("514")).as_bytes();
        let net = Net {
            address: value("bind").map(|v| v.as_bytes().to_vec()),
            port: bu_inet::service(port, b"udp").map_err(|_| bad("bad port"))?,
            four: family != Some("ipv6"),
            six: matches!(family, Some("ipv6" | "ipany")),
        };
        udp = net.bind()?;
    }
    // The system's own log of Breenix has its journal without being told.
    let system = cfg!(target_os = "breenix") && !input && !has("socket");
    let system = system.then(|| (bu_journal::FOLDER.into(), Some(bu_syslog::SOCKET.into())));
    let mut daemon = Daemon {
        outputs,
        journal: None,
        place: value("journal")
            .map(|folder| (place(folder), None))
            .or(system),
        sync: has("sync"),
        names: Names::new(list("short-hosts"), list("strip-domains"))?,
        own_time: has("local-time"),
        hop: has("hop"),
        remote: has("inet"),
    };
    daemon.open_journal(&local);
    if input {
        daemon.complain(wrong);
        return route_input(daemon, &local, &udp).map(|()| 0);
    }

    for signal in [SIGHUP, SIGINT, SIGQUIT, SIGTERM] {
        sigaction(signal, Some(&Sigaction::counted()), None)?;
    }
    let pidfile = value("pidfile").map(place);
    later.pid = Some(pidfile.clone());
    let unnamed = only_full(later.write_pid().err().into_iter().collect())?;
    daemon.started(true);
    daemon.complain(wrong);
    later.told = [missing, unnamed].concat();
    daemon.complain(later.told.clone());
    let kernel = if has("no-klog") { None } else { Kernel::open() };
    if std::env::var_os(BACKGROUND).is_some() {
        // The command that waits for this process ends when it reads this.
        bu_sys::messages().write_all(READY)?;
        bu_sys::launch::redirect(&OpenOptions::new().write(true).open("/dev/null")?, 2)?;
        // So that the folder where it was started can be unmounted.
        std::env::set_current_dir("/")?;
    }
    let minutes = value("mark").map_or(MARKS, |v| {
        let text = v.to_str().unwrap_or_default();
        if text.is_empty() {
            0
        } else {
            text.parse().unwrap_or(u64::MAX)
        }
    });
    let interval = Duration::from_secs(minutes.min(1 << 32) * 60);
    let signal = serve(&mut daemon, &mut local, later, &udp, kernel, interval)?;

    let rest = daemon.names.rest();
    daemon.named(rest);
    let wrong = daemon.outputs.flush();
    daemon.complain(wrong);
    daemon.own(own(ERROR, &format!("exiting on signal {signal}")));
    let wrong = daemon.outputs.finish(Duration::from_secs(1));
    daemon.complain(wrong);
    // Another one may have been started with the same file.
    let own = std::process::id().to_string();
    let ours = |path: &&Path| fs::read_to_string(path).is_ok_and(|text| text.trim() == own);
    if let Some(path) = pid_place(pidfile.as_deref()).filter(ours) {
        let _ = fs::remove_file(path);
    }
    Ok(0)
}

/// What is not there yet. The start tries all of it, and what a full disk had no room for is
/// tried again in the same way. The log goes on without it.
#[derive(Default)]
struct Later {
    sockets: Vec<PathBuf>,
    /// The file of -P, or none for the usual one, until it is written.
    pid: Option<Option<PathBuf>>,
    tried: Option<Instant>,
    /// Why something was missing the last time, which was told.
    told: Vec<String>,
}
impl Later {
    /// Open the sockets that are missing. The answer is why some still are.
    fn open_sockets(&mut self, local: &mut Vec<Local>) -> Vec<io::Error> {
        let mut wrong = Vec::new();
        self.sockets.retain(|path| match Local::bind(path) {
            Ok(socket) => {
                local.push(socket);
                false
            }
            Err(e) => {
                wrong.push(e);
                true
            }
        });
        wrong
    }
    /// Write the process ID, but not while a socket is missing: another syslogd can have it,
    /// and the file is that one's. The answer is the file, if it was written now.
    fn write_pid(&mut self) -> io::Result<Option<PathBuf>> {
        let written = match &self.pid {
            Some(path) if self.sockets.is_empty() => write_pid(path.as_deref())?,
            _ => return Ok(None),
        };
        self.pid = None;
        Ok(written)
    }
    /// Try again now and then, and tell what is there now.
    fn again(&mut self, local: &mut Vec<Local>, daemon: &mut Daemon) -> io::Result<()> {
        let none = self.sockets.is_empty() && self.pid.is_none();
        if none || self.tried.is_some_and(|at| at.elapsed() < SLEEP) {
            return Ok(());
        }
        self.tried = Some(Instant::now());
        let before = local.len();
        let mut wrong = self.open_sockets(local);
        let mut found = Vec::new();
        for Local(socket, path) in &local[before..] {
            socket.set_nonblocking(true)?;
            found.push(path.clone());
        }
        daemon.open_journal(local);
        match self.write_pid() {
            Ok(path) => found.extend(path),
            Err(e) => wrong.push(e),
        }
        for path in found {
            daemon.own(own(INFO, &format!("{} is there now", path.display())));
        }
        let wrong: Vec<_> = wrong.iter().map(bu_diag::file_error).collect();
        let new = wrong.iter().filter(|text| !self.told.contains(text));
        daemon.complain(new.cloned().collect());
        self.told = wrong;
        Ok(())
    }
}
fn is_full(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::StorageFull
}
/// The program starts without what a full disk has no room for. Any other error ends it.
fn only_full(errors: Vec<io::Error>) -> io::Result<Vec<String>> {
    let text = |e| {
        if is_full(&e) {
            Ok(bu_diag::file_error(&e))
        } else {
            Err(e)
        }
    };
    errors.into_iter().map(text).collect()
}

/// How often a mark is written without -m, in minutes.
const MARKS: u64 = 20;

/// Take messages until a signal ends the program.
fn serve(
    daemon: &mut Daemon,
    local: &mut Vec<Local>,
    mut later: Later,
    udp: &[UdpSocket],
    mut kernel: Option<Kernel>,
    interval: Duration,
) -> io::Result<i32> {
    for socket in &*local {
        socket.0.set_nonblocking(true)?;
    }
    for socket in udp {
        socket.set_nonblocking(true)?;
    }
    let mut buf = vec![0; 65536];
    let mut hangups = 0;
    let mut mark = Instant::now() + interval;
    loop {
        for signal in [SIGTERM, SIGINT, SIGQUIT] {
            if bu_sys::handlers::caught(signal) != 0 {
                return Ok(signal);
            }
        }
        let caught = bu_sys::handlers::caught(SIGHUP);
        if hangups != caught {
            hangups = caught;
            // What comes from now on goes to a new file, and the one before it can be removed.
            if let Some(journal) = &mut daemon.journal {
                journal.rotate();
            }
            match daemon.outputs.reload() {
                Ok(wrong) => {
                    daemon.started(false);
                    daemon.complain(wrong);
                }
                Err(e) => daemon.complain(vec![bu_diag::file_error(&e)]),
            }
        }
        later.again(local, daemon)?;
        let mut wrong = daemon.outputs.flush_old();
        wrong.extend(daemon.outputs.news());
        daemon.complain(wrong);
        let mut sleep = daemon.outputs.next().map_or(SLEEP, |next| next.min(SLEEP));
        if !interval.is_zero() {
            if Instant::now() >= mark {
                mark = Instant::now() + interval;
                let text = message(format!("<{INFO}>-- MARK --").as_bytes(), false);
                daemon.mark(text, interval / 2);
            }
            sleep = sleep.min(mark.saturating_duration_since(Instant::now()));
        }

        let mut inputs: Vec<BorrowedFd<'_>> = vec![daemon.names.bell()];
        inputs.extend(local.iter().map(|socket| socket.0.as_fd()));
        inputs.extend(udp.iter().map(AsFd::as_fd));
        inputs.extend(kernel.as_ref().map(|k| k.file.as_fd()));
        // A part of a millisecond more, so that the time has come after the wait.
        let wait = i32::try_from(sleep.as_millis()).unwrap_or(i32::MAX - 1) + 1;
        let ready = match bu_sys::terminal::poll_inputs(&inputs, wait) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            ready => ready?,
        };
        let mut ready = ready.into_iter();
        if ready.next() == Some(true) {
            let messages = daemon.names.answered();
            daemon.named(messages);
        }
        for (socket, ready) in local.iter().zip(ready.by_ref()) {
            if ready {
                match sender::receive(&socket.0, &mut buf) {
                    Ok((n, sender)) => daemon.receive(&buf[..n], sender, None),
                    Err(e) => idle(e)?,
                }
            }
        }
        for (socket, ready) in udp.iter().zip(ready.by_ref()) {
            if ready {
                match socket.recv_from(&mut buf) {
                    Ok((n, peer)) => daemon.receive(&buf[..n], None, Some(peer.ip())),
                    Err(e) => idle(e)?,
                }
            }
        }
        if ready.next() == Some(true) {
            let (lines, end) = kernel.as_mut().map_or((Vec::new(), true), Kernel::read);
            for line in lines {
                daemon.kernel(&line);
            }
            if end {
                kernel = None;
            }
        }
    }
}

/// An error of a socket that listens. Nothing to read is none.
fn idle(error: io::Error) -> io::Result<()> {
    match error.kind() {
        io::ErrorKind::WouldBlock
        | io::ErrorKind::Interrupted
        | io::ErrorKind::ConnectionRefused
        | io::ErrorKind::ConnectionReset => Ok(()),
        _ => Err(error),
    }
}

impl Daemon {
    fn kernel(&mut self, line: &[u8]) {
        let mut message = message(line, false);
        message.body.splice(..0, *b"vmunix: ");
        self.own(message);
    }

    fn mark(&mut self, mut mark: Message, lately: Duration) {
        mark.priority = MARK;
        mark.stays = true;
        mark.host = host();
        let wrong = self.outputs.mark(&mark, lately);
        self.complain(wrong);
    }
}

/// Route the lines of standard input through the socket, or through UDP with -r, as a
/// remote host's would come.
fn route_input(mut daemon: Daemon, local: &[Local], udp: &[UdpSocket]) -> io::Result<()> {
    let mut buf = vec![0; 65536];
    let target = match udp.first() {
        Some(udp) => {
            let mut at = udp.local_addr()?;
            if at.ip().is_unspecified() {
                at.set_ip(match at {
                    SocketAddr::V4(_) => Ipv4Addr::LOCALHOST.into(),
                    SocketAddr::V6(_) => Ipv6Addr::LOCALHOST.into(),
                });
            }
            let any: IpAddr = match at {
                SocketAddr::V4(_) => Ipv4Addr::UNSPECIFIED.into(),
                SocketAddr::V6(_) => Ipv6Addr::UNSPECIFIED.into(),
            };
            Some((udp, UdpSocket::bind((any, 0))?, at))
        }
        None => None,
    };
    for row in io::stdin().lock().split(b'\n') {
        let row = row?;
        let (n, from, peer) = match (&target, local.first()) {
            (Some((udp, sender, at)), _) => {
                sender.send_to(&row, at)?;
                let (n, peer) = udp.recv_from(&mut buf)?;
                (n, None, Some(peer.ip()))
            }
            (None, Some(Local(socket, path))) => {
                bu_syslog::send(path, &row)?;
                let (n, from) = sender::receive(socket, &mut buf)?;
                (n, from, None)
            }
            (None, None) => return Err(bad("--input needs a socket")),
        };
        daemon.receive(&buf[..n], from, peer);
    }
    let rest = daemon.names.rest();
    daemon.named(rest);
    let wrong = daemon.outputs.flush();
    daemon.complain(wrong);
    let wrong = daemon.outputs.finish(Duration::from_secs(10));
    daemon.complain(wrong);
    Ok(())
}

/// Where the process ID goes. The system's own log has the usual place on macOS.
fn pid_place(path: Option<&Path>) -> Option<&Path> {
    path.or((!cfg!(target_os = "macos")).then_some(Path::new("/run/syslog.pid")))
}

/// Write the process ID. A default place that the user may not write is no error.
fn write_pid(path: Option<&Path>) -> io::Result<Option<PathBuf>> {
    let Some(place) = pid_place(path) else {
        return Ok(None);
    };
    let mut options = OpenOptions::new();
    options.write(true).create(true).truncate(true).mode(0o644);
    options.custom_flags(bu_sys::OpenFlags::NOFOLLOW as i32);
    let written = options
        .open(place)
        .and_then(|mut file| writeln!(file, "{}", std::process::id()));
    match written {
        Ok(()) => Ok(Some(place.to_path_buf())),
        Err(e) if path.is_none() && !is_full(&e) => Ok(None),
        Err(e) => Err(named(place, &e)),
    }
}

/// A path of the command line. The one in the background leaves the folder that a relative
/// path starts from, and reads its rules again after SIGHUP.
fn place(path: &OsStr) -> PathBuf {
    let whole = std::env::var_os(BACKGROUND).and_then(|_| std::path::absolute(path).ok());
    whole.unwrap_or_else(|| path.into())
}

/// Start the program again in the background, and wait until it listens.
fn detach(args: &[OsString]) -> io::Result<u8> {
    use std::process::Stdio;
    let mut c = bu_sys::again("syslogd")?;
    c.arg("-n")
        .args(args)
        .env(BACKGROUND, "1")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    bu_sys::launch::new_session(&mut c, false);
    let mut child = c.spawn()?;
    let mut said = Vec::new();
    if let Some(mut errors) = child.stderr.take() {
        errors.read_to_end(&mut said)?;
    }
    match said.strip_suffix(READY) {
        Some(warnings) => bu_sys::messages().write_all(warnings).map(|()| 0),
        None => {
            bu_sys::messages().write_all(&said)?;
            let status = child.wait()?.code();
            Ok(status.and_then(|code| u8::try_from(code).ok()).unwrap_or(1))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two of them began on a full disk, and the other one was the first to have room.
    #[test]
    fn what_comes_later_is_for_the_one_with_the_socket() {
        let folder = std::env::temp_dir().join(format!("log-later-{}", std::process::id()));
        fs::create_dir(&folder).unwrap();
        let at = |name: &str| folder.join(name);
        fs::write(at("rules"), format!("*.* {}\n", at("log").display())).unwrap();
        let options = output::Options {
            file: Some(at("rules")),
            directory: at("none"),
            sync: false,
            debug: false,
            alone: true,
        };
        let mut daemon = Daemon {
            outputs: Outputs::load(options).unwrap().0,
            journal: None,
            place: Some((at("journal"), Some(at("socket")))),
            sync: false,
            names: Names::new(Vec::new(), Vec::new()).unwrap(),
            own_time: false,
            hop: false,
            remote: false,
        };
        let mut later = Later {
            sockets: vec![at("socket")],
            pid: Some(Some(at("pid"))),
            ..Later::default()
        };
        let mut local = Vec::new();
        let other = Local::bind(&at("socket")).unwrap();
        fs::write(at("pid"), "other\n").unwrap();
        later.again(&mut local, &mut daemon).unwrap();
        let before = (
            local.len(),
            daemon.journal.is_some(),
            fs::read_to_string(at("pid")).unwrap(),
        );

        drop(other);
        later.tried = None;
        later.again(&mut local, &mut daemon).unwrap();
        let after = (
            local.len(),
            daemon.journal.is_some(),
            fs::read_to_string(at("pid")).unwrap(),
        );
        let files = bu_journal::record::files(&at("journal")).unwrap();
        let log = fs::read_to_string(at("log")).unwrap();
        drop(local);
        fs::remove_dir_all(&folder).unwrap();
        assert_eq!(before, (0, false, "other\n".to_owned()));
        assert_eq!(after, (1, true, format!("{}\n", std::process::id())));
        assert_eq!(files.len(), 1);
        assert_eq!(log.matches("is there now").count(), 2, "{log}");
    }
}
