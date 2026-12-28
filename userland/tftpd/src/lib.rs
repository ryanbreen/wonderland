//! TFTP exports over an inetd datagram socket or an explicit listener.
#![forbid(unsafe_code)]
mod exports;
mod map;
mod wire;

use bu_opt::{Arg, Spec};
use bu_sys::{accounts, process, socket, Entry};
use exports::Exports;
use std::{
    ffi::{CString, OsStr, OsString},
    fs,
    io::{self, Write},
    net::{Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket},
    os::{
        fd::{AsFd, OwnedFd},
        unix::{ffi::OsStrExt, net::UnixDatagram},
    },
    path::{Path, PathBuf},
    process::{ExitCode, Stdio},
    sync::{
        atomic::{AtomicU8, Ordering},
        Arc, Mutex,
    },
    thread::JoinHandle,
    time::Duration,
};

const HELP: &str = "Usage: tftpd [OPTIONS] DIRECTORY...
Serve TFTP requests from inetd or start a standalone server.
  -l, --listen            detach and listen on UDP port 69
  -L, --foreground        listen without detaching
  -a, --address=ADDR      listen at ADDR[:PORT] or :PORT
  -4, --ipv4; -6, --ipv6  listen on this kind of address
  -P, --pidfile=FILE      write the process ID of the listener to FILE
  -t, --timeout=SECONDS   from inetd, wait so long for another request
  -s, --secure            change root to the single directory
  -u, --user=USER         serve with the rights of USER, not of nobody
  -c, --create            allow uploads to create new files
  -U, --umask=MASK        take MASK off the mode of new files
  -p, --permissive        leave all checks of permissions to the system
  -m, --map-file=FILE     rewrite the names of requests by the rules in FILE
  -r, --refuse=OPTION     do not negotiate OPTION, such as blksize
  -B, --blocksize=SIZE    use no larger blocks, from 512 to 65464
  -R, --port-range=A:B    send from the ports from A to B
  -T, --retransmit=TIME   send again after TIME microseconds
  -v, --verbose           log requests, and more with each other -v
      --verbosity=LEVEL   the same, as a number
Files must be publicly readable for download or publicly writable for upload.";
const OPTIONS: &[Spec] = &[
    Spec::new("listen", Some('l'), Arg::Flag),
    Spec::new("foreground", Some('L'), Arg::Flag),
    Spec::new("address", Some('a'), Arg::Required),
    Spec::new("ipv4", Some('4'), Arg::Flag),
    Spec::new("ipv6", Some('6'), Arg::Flag),
    Spec::new("pidfile", Some('P'), Arg::Required),
    Spec::new("timeout", Some('t'), Arg::Required),
    Spec::new("secure", Some('s'), Arg::Flag),
    Spec::new("user", Some('u'), Arg::Required),
    Spec::new("create", Some('c'), Arg::Flag),
    Spec::new("umask", Some('U'), Arg::Required),
    Spec::new("permissive", Some('p'), Arg::Flag),
    Spec::new("map-file", Some('m'), Arg::Required),
    Spec::new("refuse", Some('r'), Arg::Required),
    Spec::new("blocksize", Some('B'), Arg::Required),
    Spec::new("port-range", Some('R'), Arg::Required),
    Spec::new("retransmit", Some('T'), Arg::Required),
    Spec::new("verbose", Some('v'), Arg::Flag),
    Spec::new("verbosity", None, Arg::Required),
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", Some('V'), Arg::Flag),
];

/// The priorities of syslog.conf(5) for the facility daemon.
const ERROR: u8 = 27;
const NOTICE: u8 = 29;
const INFO: u8 = 30;

/// The system log, reached before the root changes. The zone comes from that root too.
struct Log {
    verbose: u32,
    socket: Option<UnixDatagram>,
    /// With --secure, the folder of the socket, which is outside of the new root, and the
    /// name there. A log daemon that starts again has a new socket under that name.
    place: Option<(Mutex<fs::File>, PathBuf)>,
    zone: bu_time::Zone,
}
impl Log {
    fn open(verbose: u32, secure: bool) -> Self {
        let socket = UnixDatagram::unbound().and_then(|socket| {
            socket.connect(bu_syslog::SOCKET)?;
            Ok(socket)
        });
        let zone = std::env::var("TZ").ok();
        let place = || {
            let named = PathBuf::from(bu_syslog::SOCKET);
            let path = named.canonicalize().unwrap_or(named);
            let folder = fs::File::open(path.parent()?).ok()?;
            Some((Mutex::new(folder), path.file_name()?.into()))
        };
        Self {
            verbose,
            place: if secure { place() } else { None },
            socket: socket.ok(),
            zone: bu_time::Zone::load(zone.as_deref()).unwrap_or_else(|_| bu_time::Zone::utc()),
        }
    }

    /// Send a message to the socket that has the name of the log now.
    fn anew(&self, message: &[u8]) -> io::Result<()> {
        let Some((folder, name)) = &self.place else {
            return bu_syslog::send(Path::new(bu_syslog::SOCKET), message);
        };
        // Nothing else here uses the working directory: a request starts at an open folder.
        let folder = folder.lock().unwrap_or_else(|e| e.into_inner());
        bu_sys::change_directory(folder.as_fd())?;
        let sent = bu_syslog::send(name, message);
        std::env::set_current_dir("/")?;
        sent
    }

    fn write(&self, priority: u8, text: &[u8]) {
        let pid = std::process::id().to_string();
        // A name comes from anybody, so it writes no lines of its own.
        let body: Vec<u8> = text
            .iter()
            .map(|b| if b.is_ascii_control() { b'?' } else { *b })
            .collect();
        if cfg!(target_os = "macos") {
            let tag = format!("tftpd[{pid}]");
            let _ = bu_syslog::local(priority, tag.as_bytes(), &body);
            return;
        }
        let clock = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
        let seconds = clock.map_or(0, |t| t.as_secs() as i64);
        let stamp = bu_time::Timestamp::new(seconds, 0)
            .and_then(|now| self.zone.format(now, "%b %e %T"))
            .unwrap_or_default();
        let message = bu_syslog::Message {
            pri: priority,
            stamp: stamp.as_bytes(),
            host: b"",
            tag: b"tftpd",
            pid: pid.as_bytes(),
            modern: false,
        };
        let text = message.encode(&body);
        let sent = self.socket.as_ref().map(|socket| socket.send(&text));
        if !matches!(sent, Some(Ok(_))) {
            let _ = self.anew(&text);
        }
    }
}

/// What every transfer needs to know.
struct Service {
    exports: Exports,
    rules: Vec<map::Rule>,
    limits: wire::Limits,
    ports: Option<(u16, u16)>,
    log: Log,
}

/// A failure reported through syslog, not standard error, with its own
/// exit status of sysexits(3), as the reference uses: EX_USAGE for a bad
/// command line, EX_NOINPUT for a listener or a file that cannot be opened,
/// EX_NOUSER, and EX_CONFIG.
#[derive(Debug)]
struct Logged {
    status: u8,
    message: String,
}
const USAGE: u8 = 64;
const NO_INPUT: u8 = 66;
const NO_USER: u8 = 67;
const CONFIG: u8 = 78;

impl std::fmt::Display for Logged {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Logged {}

fn logged(status: u8, message: impl Into<String>) -> io::Error {
    io::Error::other(Logged {
        status,
        message: message.into(),
    })
}

/// Take the identity of an account for good, and its groups.
fn become_user(user: &accounts::User, groups: &[u32]) -> io::Result<()> {
    process::setgid(user.gid)?;
    process::take_account_groups(&user.name, user.gid, groups)?;
    process::setuid(user.uid)
}

/// Change the root, drop root's rights, and open the folders.
fn open_exports(
    paths: &[&OsStr],
    user: Option<&OsStr>,
    secure: bool,
) -> io::Result<Vec<(PathBuf, fs::File)>> {
    let account = if bu_sys::user_ids().1 == 0 {
        let name = user.unwrap_or(OsStr::new("nobody"));
        let missing = || logged(NO_USER, format!("no user {}", name.display()));
        let account = accounts::user(name.as_bytes()).ok_or_else(missing)?;
        // The list of groups is out of reach after the root changes.
        let groups = account.group_ids();
        Some((account, groups))
    } else {
        None
    };
    if secure {
        let opened = CString::new(paths[0].as_bytes())
            .map_err(io::Error::from)
            .and_then(|path| process::chroot(&path));
        opened.map_err(|e| {
            let why = bu_diag::file_error(&e);
            logged(NO_INPUT, format!("{}: {why}", paths[0].display()))
        })?;
        std::env::set_current_dir("/")?;
    }
    if let Some((account, groups)) = account {
        become_user(&account, &groups)?;
    }
    let mut directories = Vec::new();
    for path in paths {
        let name = if secure {
            Path::new("/")
        } else {
            Path::new(path)
        };
        let dir = Entry { parent: None, name }.pin_directory().map_err(|e| {
            let why = bu_diag::file_error(&e);
            io::Error::other(format!("{}: {why}", name.display()))
        })?;
        directories.push((name.to_owned(), dir));
    }
    Ok(directories)
}

/// A socket at an address. One for IPv6 leaves IPv4 to others, as that of the reference does,
/// unless `both` says that a client of it has an IPv4 address in the form of IPv6.
fn bound(address: SocketAddr, both: bool) -> io::Result<UdpSocket> {
    let socket = socket::create(address, socket::Kind::Datagram)?;
    if address.is_ipv6() {
        socket::set(socket.as_fd(), socket::Setting::OnlySix, i32::from(!both))?;
    }
    socket::set_local(socket.as_fd(), address)?;
    Ok(socket.into())
}

fn inherited() -> io::Result<UdpSocket> {
    io::stdin()
        .as_fd()
        .try_clone_to_owned()
        .map(UdpSocket::from)
}

/// The most transfers at once, the descriptors that each of them has, and those that the server
/// itself needs, with some to spare.
const PLACES: usize = 64;
const EACH: usize = 4;
const OWN: usize = 24;

/// How many transfers there can be. The limit of open files is raised for them if it may be.
fn places() -> usize {
    use bu_sys::shell::{limit, set_limit, Limit};
    let wanted = (PLACES * EACH + OWN) as u64;
    let Ok([mut soft, hard]) = limit(Limit::Files) else {
        return PLACES;
    };
    if soft.is_some_and(|soft| soft < wanted) {
        let more = Some(hard.map_or(wanted, |hard| hard.min(wanted)));
        if set_limit(Limit::Files, [more, hard]).is_ok() {
            soft = more;
        }
    }
    let most = soft.map_or(PLACES, |n| {
        (n.min(wanted) as usize).saturating_sub(OWN) / EACH
    });
    most.clamp(1, PLACES)
}

// RFC 1350 §4. The peer confirms receipt of our chosen TID with
// its first valid response. That response competes with eviction.
struct Worker {
    peer: std::net::IpAddr,
    state: Arc<AtomicU8>,
    wake: io::PipeWriter,
    thread: JoinHandle<()>,
}

/// Start a transfer.
fn begin(
    service: &Arc<Service>,
    local: SocketAddr,
    peer: SocketAddr,
    packet: Vec<u8>,
) -> io::Result<Worker> {
    let service = Arc::clone(service);
    let (cancel, wake) = io::pipe()?;
    let state = Arc::new(AtomicU8::new(wire::OPEN));
    let own = state.clone();
    let thread = std::thread::Builder::new().spawn(move || {
        if let Err(e) = wire::serve(&service, local, peer, &packet, cancel, &own) {
            service.log.write(ERROR, bu_diag::file_error(&e).as_bytes());
        }
    })?;
    Ok(Worker {
        peer: peer.ip(),
        state,
        wake,
        thread,
    })
}

fn admit(workers: &mut Vec<Worker>, peer: SocketAddr, places: usize) -> bool {
    workers.retain(|w| !w.thread.is_finished());
    // Leave a fourth of the places to other addresses, even if this one completes handshakes.
    let most = (places * 3 / 4).max(1);
    let same = workers.iter().filter(|w| w.peer == peer.ip()).count() >= most;
    if workers.len() < places && !same {
        return true;
    }
    let take = |from| {
        workers.iter().position(|w| {
            (!same || w.peer == peer.ip())
                && w.state
                    .compare_exchange(from, wire::TAKEN, Ordering::AcqRel, Ordering::Acquire)
                    .is_ok()
        })
    };
    let Some(index) = take(wire::OPEN).or_else(|| take(wire::QUIET)) else {
        return false;
    };
    let old = workers.remove(index);
    drop(old.wake);
    // Join before spawning so the replacement uses the vacated slot.
    let _ = old.thread.join();
    true
}

/// Where --address says to listen: ADDRESS, ADDRESS:PORT, or :PORT. An IPv6 address with
/// a port stands in brackets.
fn listening(given: Option<&OsStr>, only: Option<bool>) -> io::Result<SocketAddr> {
    let any = |port| match only {
        Some(true) => SocketAddr::from((Ipv6Addr::UNSPECIFIED, port)),
        _ => SocketAddr::from((Ipv4Addr::UNSPECIFIED, port)),
    };
    let Some(given) = given else {
        return Ok(any(69));
    };
    let bytes = given.as_bytes();
    let numeric = given.to_str().and_then(|text| {
        let alone = text.parse().map(|ip| SocketAddr::new(ip, 69));
        alone.or_else(|_| text.parse::<SocketAddr>()).ok()
    });
    let invalid = |e: &io::Error| {
        let kind = if only == Some(true) { "IPv6" } else { "IPv4" };
        let why = bu_diag::file_error(e);
        let shown = given.display();
        logged(
            NO_INPUT,
            format!("cannot resolve local {kind} bind address: {shown}, {why}"),
        )
    };
    let found = match numeric {
        Some(address) => vec![address],
        None => {
            let (host, port) = match bytes.iter().rposition(|b| *b == b':') {
                Some(at) => (&bytes[..at], &bytes[at + 1..]),
                None => (bytes, &b"69"[..]),
            };
            let port = bu_inet::service(port, b"udp").map_err(|e| invalid(&e))?;
            if host.is_empty() {
                return Ok(any(port));
            }
            bu_inet::endpoints(host, port).map_err(|e| invalid(&e))?
        }
    };
    let fits = |a: &&SocketAddr| only.is_none_or(|six| a.is_ipv6() == six);
    let none = || invalid(&io::Error::other("no address of this kind"));
    found.iter().find(fits).copied().ok_or_else(none)
}

fn run(args: &[OsString], parsed: bu_opt::Parsed<'_>) -> io::Result<()> {
    let has = |key| parsed.options.iter().any(|o| o.name == key);
    let value = |key| {
        let found = parsed.options.iter().rev().find(|o| o.name == key);
        found.and_then(|o| o.value)
    };
    // A number from --NAME, within its limits.
    let number = |key, what: &str, least: u64, most: u64| {
        let read = |given: &OsStr| {
            let found = given.to_str().and_then(|s| s.parse().ok());
            let fits = found.filter(|n| (least..=most).contains(n));
            fits.ok_or_else(|| logged(USAGE, format!("Bad {what}: {}", given.display())))
        };
        value(key).map(read).transpose()
    };
    if has("help") {
        return writeln!(bu_sys::stdout(), "{HELP}");
    }
    if has("version") {
        return writeln!(
            bu_sys::stdout(),
            "{}",
            bu_diag::version_line("tftpd", env!("CARGO_PKG_VERSION"))
        );
    }
    if parsed.operands.is_empty() {
        return Err(io::Error::other(
            "specify export directories, exactly one with -s",
        ));
    }
    let secure = has("secure");
    if secure && parsed.operands.len() != 1 {
        return Err(logged(USAGE, "-s exports exactly one directory"));
    }
    let mut verbose = 0;
    for option in &parsed.options {
        match option.name {
            "verbose" => verbose += 1,
            "verbosity" => {
                let level = option.value.and_then(|v| v.to_str()?.parse().ok());
                verbose = level.ok_or_else(|| logged(USAGE, "Bad verbosity level"))?;
            }
            _ => {}
        }
    }
    let block = "maximum blocksize value (range 512-65464)";
    let largest = number("blocksize", block, 512, 65464)?.unwrap_or(65464) as usize;
    // From 10 milliseconds to 255 seconds, as the option utimeout has it.
    let wait = number("retransmit", "timeout value", 10_000, 255_000_000)?.unwrap_or(1_000_000);
    // inetd.conf(5) defaults to 40 launches per minute. Two idle
    // seconds between launches leave headroom for spaced requests.
    let idle = number("timeout", "timeout value", 0, 86400 * 24)?.unwrap_or(2);
    let ports = value("port-range").map(|given| {
        let (low, high) = given.to_str()?.split_once(':')?;
        let range: (u16, u16) = (low.parse().ok()?, high.parse().ok()?);
        (range.0 > 0 && range.0 <= range.1).then_some(range)
    });
    let ports = match ports {
        Some(None) => {
            let given = value("port-range").unwrap_or_default().display();
            return Err(logged(USAGE, format!("Bad port range: {given}")));
        }
        found => found.flatten(),
    };
    let umask = value("umask").map(|given| {
        let mask = given.to_str().and_then(|s| u32::from_str_radix(s, 8).ok());
        let wrong = || logged(USAGE, format!("Invalid umask: {}", given.display()));
        mask.filter(|m| *m <= 0o777).ok_or_else(wrong)
    });
    let umask = umask.transpose()?;
    let refused = parsed.options.iter().filter(|o| o.name == "refuse");
    let refused: Vec<_> = refused
        .filter_map(|o| o.value.map(OsStr::to_owned))
        .collect();
    if let Some(name) = refused
        .iter()
        .find(|name| !wire::OPTIONS.iter().any(|o| *name == o))
    {
        return Err(logged(USAGE, format!("Unknown option: {}", name.display())));
    }
    let rules = match value("map-file") {
        Some(path) => {
            let text = fs::read(path).map_err(|e| {
                let why = bu_diag::file_error(&e);
                logged(
                    NO_INPUT,
                    format!("Cannot open map file: {}: {why}", path.display()),
                )
            })?;
            map::parse(&text).map_err(|why| logged(CONFIG, why))?
        }
        None => Vec::new(),
    };

    // A service outlives whoever reads its messages.
    bu_sys::ignore_sigpipe()?;
    let foreground = has("foreground");
    let standalone = foreground || has("listen");
    let kinds = parsed
        .options
        .iter()
        .filter(|o| ["ipv4", "ipv6"].contains(&o.name));
    let only = kinds.last().map(|o| o.name == "ipv6");
    let address = value("address");
    if address.is_some() && !standalone {
        return Err(io::Error::other("-a requires -l or -L"));
    }
    // Bind before detaching so the exit status reports a bind failure.
    let listener = if !standalone || (foreground && std::env::var_os("TFTPD_BOUND_FD0").is_some()) {
        inherited()?
    } else {
        let address = listening(address, only)?;
        bound(address, false).map_err(|e| {
            let why = bu_diag::file_error(&e);
            logged(NO_INPUT, format!("cannot listen on {address}: {why}"))
        })?
    };
    if standalone && !foreground {
        let mut child = bu_sys::again("tftpd")?;
        child
            .arg("-L")
            .args(args)
            .env("TFTPD_BOUND_FD0", "1")
            .stdin(OwnedFd::from(listener))
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        bu_sys::launch::new_session(&mut child, false);
        child.spawn()?;
        return Ok(());
    }
    let log = Log::open(verbose, secure);
    let mut unwritten = None;
    if let Some(path) = value("pidfile").filter(|_| standalone) {
        if let Err(e) = fs::write(path, format!("{}\n", std::process::id())) {
            let (shown, why) = (path.display(), bu_diag::file_error(&e));
            let text = format!("cannot open pid file '{shown}' for writing: {why}");
            unwritten = Some(text);
        }
    }
    let local = listener.local_addr()?;
    let directories = open_exports(&parsed.operands, value("user"), secure);
    // A message can change the working directory, from which a folder can have its name.
    if let Some(text) = unwritten {
        log.write(ERROR, text.as_bytes());
    }
    let directories = directories?;
    let (create, permissive) = (has("create"), has("permissive"));
    // New files are for everybody, unless the options say otherwise.
    if let Some(mask) = umask.or((create && !permissive).then_some(0)) {
        bu_sys::replace_umask(mask);
    }
    let service = Arc::new(Service {
        exports: Exports {
            directories,
            secure,
            create,
            permissive,
        },
        rules,
        limits: wire::Limits {
            refused,
            largest,
            wait: Duration::from_micros(wait),
        },
        ports,
        log,
    });
    let mut workers = Vec::new();
    let places = places();
    loop {
        let mut packet = [0; 513];
        let (n, peer) = listener.recv_from(&mut packet)?;
        // RFC 1350 §2. Leave excess requests unanswered so the peer
        // can retry when a worker finishes. ERROR ends the transfer.
        if wire::asks(&packet[..n]) && admit(&mut workers, peer, places) {
            match begin(&service, local, peer, packet[..n].to_vec()) {
                Ok(worker) => workers.push(worker),
                // The client asks again. This must not end the other transfers.
                Err(e) => service.log.write(ERROR, bu_diag::file_error(&e).as_bytes()),
            }
        }
        if !standalone {
            let mut idle = i32::try_from(idle * 1000).unwrap_or(i32::MAX);
            while !bu_sys::terminal::poll_inputs(&[listener.as_fd()], idle)?[0] {
                if workers.iter().all(|w| w.thread.is_finished()) {
                    return Ok(());
                }
                // Without a time to wait, look for the end of the transfers now and then.
                idle = idle.max(100);
            }
        }
    }
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    bu_sys::quiet_sigpipe();
    let args: Vec<_> = argv.skip(1).collect();
    match bu_opt::getopt_native(OPTIONS, &args) {
        Ok(parsed) => match run(&args, parsed) {
            Err(e) if e.get_ref().is_some_and(|inner| inner.is::<Logged>()) => {
                let failure = e
                    .into_inner()
                    .and_then(|inner| inner.downcast::<Logged>().ok());
                let Some(failure) = failure else {
                    return ExitCode::FAILURE;
                };
                let _ = bu_syslog::local(ERROR, b"tftpd", failure.message.as_bytes());
                ExitCode::from(failure.status)
            }
            result => bu_sys::finish("tftpd", result),
        },
        Err(msg) => {
            let mut err = io::stderr().lock();
            let _ = err.write_all(b"tftpd: ");
            let _ = err.write_all(msg.as_bytes());
            let _ = writeln!(err);
            ExitCode::from(74)
        }
    }
}
