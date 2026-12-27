//! Serving connections.
//!
//! Listens for SSH connections, and gives each one a process of its own, which logs its user in
//! (`login.rs`) and then runs programs and forwards connections as that account
//! (`connection.rs`).
//!
//! - Without a host key named by `-h` or `HostKey`, the keys are the usual ones in `/etc/ssh`.
//!   Breenix has no program that makes them at the installation: there the server makes the
//!   Ed25519 key from the kernel's random pool on the first start that finds none. On a persistent
//!   install a new key is also kept in the machine state store, from which init restores it into
//!   each later generation's `/etc/ssh` (`libbreenix::ssh::machine_state`).
//! - Logins are publickey only, against the files of AuthorizedKeysFile (`access.rs`). There is no
//!   password login, unknown users are refused, and root does not log in.
//! - A PTY session is in utmp, wtmp, and lastlog while it runs, and a connection that ends without
//!   a key the account authorizes is in btmp.
//! - A connection has LoginGraceTime to log in, and MaxStartups limits how many can be waiting to
//!   (`door.rs`), and PerSourcePenalties how soon one can come again after a bad one
//!   (`penalty.rs`).
//! - At SIGHUP the server runs its program again in the same process, with the same arguments and in
//!   the folder where it was started, and so it reads its configuration again.
//! - On Breenix, `--allow-peer ADDR [--lease-done PATH]` serves one peer in the foreground and
//!   stops after 45 seconds, or once PATH exists.
use crate::{
    config::Settings,
    connection::Connection,
    door::{Door, Event, Limits, ENDS},
    file::Config,
    keys::{self, Loaded},
    log,
    login::{Ends, Failed, Gate, Login},
    note,
    penalty::{Cause, Penalties},
    report,
    session::{origin, Visit},
    Exit,
};
use bu_ssh::{
    algorithms::Family,
    certificate,
    serve::{self, Server, Terms},
    Error, Key, Line,
};
use bu_sys::{
    shell::{self, fork, Fork},
    signal::{self, Sigaction},
    Signal, SignalSet,
};
use bu_utmp::session::Store;
use std::{
    ffi::{CString, OsStr},
    fs::File,
    io::{ErrorKind, PipeWriter, Read, Write},
    net::{SocketAddr, TcpStream},
    os::{
        fd::{AsFd, AsRawFd},
        unix::{
            ffi::OsStrExt,
            fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
            process::ExitStatusExt,
        },
    },
    path::{Path, PathBuf},
    process::{exit, ExitStatus},
    sync::Arc,
    time::{Duration, Instant},
};

/// Record a refused connection, which has no terminal.
fn record_refusal(peer: SocketAddr, user: &str) {
    if bu_sys::user_ids().1 != 0 {
        return;
    }
    let host = peer.ip().to_string();
    let origin = origin("ssh:notty", peer.ip(), &host);
    let records = Store(Path::new("/"));
    if let Err(error) = records.refused(&origin, std::process::id(), user.as_bytes()) {
        bu_sys::eprintln!("sshd: btmp: {}", bu_diag::file_error(&error));
    }
}

/// Why there is a penalty for a connection, as the end of its process tells. One that an
/// administrator ends is no crash.
fn cause(status: ExitStatus) -> Option<Cause> {
    use signal::{SIGABRT, SIGBUS, SIGFPE, SIGILL, SIGSEGV};
    // Of a panic too.
    let crashed = [SIGABRT, SIGBUS, SIGFPE, SIGILL, SIGSEGV];
    match (status.signal(), status.code()) {
        (Some(signal), _) => crashed.contains(&signal).then_some(Cause::Crash),
        (_, Some(101)) => Some(Cause::Crash),
        (_, code) => code.and_then(Cause::of),
    }
}

/// The host keys, each with a line about it.
fn prepare(loaded: Loaded) -> Result<Vec<Arc<Key>>, Exit> {
    let mut found = Vec::new();
    let mut names = Vec::new();
    for keys::Key { path, key } in loaded.keys {
        let kind = serve::algorithms(&key);
        // Of several keys of one kind, a client sees the first.
        if names.contains(&kind) {
            note!("sshd: host key {} is not used", path.display());
            continue;
        }
        names.push(kind);
        tell(&key, "loaded");
        found.push(key);
    }
    #[cfg(target_os = "breenix")]
    if loaded.generate {
        found.push(breenix::own_key()?);
    }
    Ok(found)
}
fn tell(key: &Key, how: &str) {
    let public = key.public();
    let (kind, print) = (keys::kind(public), keys::fingerprint(public));
    note!("sshd: host key {kind} {print} ({how})");
}

/// What this server has for its clients, as the configuration says.
fn terms(config: &Config, keys: &[(Arc<Key>, Option<Vec<u8>>)]) -> Terms {
    let list = |name| String::from_utf8_lossy(config.word(name, None)).into_owned();
    let of = |name, ours: &[&'static str]| -> Vec<&'static str> {
        let list = list(name);
        let has = |own: &&str| list.split(',').any(|name| name == *own);
        ours.iter().copied().filter(has).collect()
    };
    let named = |(key, certificate): &(Arc<Key>, Option<Vec<u8>>)| {
        let own = (
            key.clone(),
            key.public().to_vec(),
            of("hostkeyalgorithms", serve::algorithms(key)),
        );
        let certified = certificate.as_ref().map(|certificate| {
            let names = of("hostkeyalgorithms", serve::certified(key));
            (key.clone(), certificate.clone(), names)
        });
        [Some(own), certified].into_iter().flatten()
    };
    let limit = config.renewal(None).0;
    Terms {
        keys: keys
            .iter()
            .flat_map(named)
            .filter(|(.., names)| !names.is_empty())
            .collect(),
        exchanges: of("kexalgorithms", Family::EXCHANGE.ours),
        ciphers: of("ciphers", Family::CIPHER.ours),
        macs: of("macs", Family::MAC.ours),
        packed: config.says_yes("compression", None),
        limit: (limit > 0).then_some(limit),
        signatures: signatures(config.word("pubkeyacceptedalgorithms", None)),
    }
}

/// The signatures of a list of kinds of keys. That of a certificate has the name of a plain key.
pub fn signatures(list: &[u8]) -> String {
    let mut found: Vec<&[u8]> = Vec::new();
    for name in list.split(|b| *b == b',').map(certificate::plain) {
        if !found.contains(&name) {
            found.push(name);
        }
    }
    String::from_utf8_lossy(&found.join(&b',')).into_owned()
}

/// Leave the foreground: the parent exits once the listener is bound and
/// the host key is ready, and the server continues in a new session at /,
/// with /dev/null for its standard input, output, and error, so it keeps
/// its starter's pipes and terminal open no longer, and a closed reader
/// cannot stop it. A log that goes to a file goes on. A server that started itself again has done
/// all of this but for the folder.
fn detach(logged: bool, again: bool) -> Result<(), Exit> {
    let said = |what: &'static str| {
        move |error: std::io::Error| {
            let reason = bu_diag::file_error(&error);
            report(&[format!("sshd: {what}: {reason}").as_bytes()], 1)
        }
    };
    let home = || std::env::set_current_dir("/").map_err(said("chdir"));
    if again {
        return home();
    }
    let mut options = File::options();
    let null = options.read(true).write(true).open("/dev/null");
    let null = null.map_err(said("/dev/null"))?;
    if let Fork::Parent(_) = fork().map_err(said("fork"))? {
        exit(0);
    }
    bu_sys::process::setsid().map_err(said("setsid"))?;
    for stdio in 0..if logged { 1 } else { 3 } {
        bu_sys::launch::redirect(&null.as_fd(), stdio).map_err(said("dup2"))?;
    }
    home()
}

/// The variable with the process ID of a server that started itself again. Another process that
/// has it from there has another number.
const AGAIN: &str = "WONDERLAND_SSHD_AGAIN";
fn started_again() -> bool {
    std::env::var(AGAIN).is_ok_and(|own| own == std::process::id().to_string())
}
/// Run this program again in this process, for SIGHUP. Every socket and pipe closes with that, and
/// the connections have processes of their own. This returns only when it cannot be done.
fn start_again(own: &Path, folder: Option<&Path>) -> Exit {
    // The names of files in the arguments begin there.
    if let Some(folder) = folder {
        let _ = std::env::set_current_dir(folder);
    }
    // One more that comes before the new program is ready for it would end that. It waits.
    let mut hangup = SignalSet::default();
    hangup.insert(Signal::HUP);
    let _ = hangup.block();
    let string = |bytes: &[u8]| CString::new(bytes).unwrap_or_default();
    let words: Vec<_> = std::env::args_os()
        .map(|word| string(word.as_bytes()))
        .collect();
    let variables = std::env::vars_os().filter(|(name, _)| name != AGAIN);
    let mut variables: Vec<_> = variables
        .map(|(name, value)| string(&[name.as_bytes(), b"=", value.as_bytes()].concat()))
        .collect();
    variables.push(string(format!("{AGAIN}={}", std::process::id()).as_bytes()));
    let error = shell::execute(&string(own.as_os_str().as_bytes()), &words, &variables);
    let reason = bu_diag::file_error(&error);
    let line = format!("sshd: cannot start {} again: {reason}", own.display());
    log(&[line.as_bytes()], 255)
}

/// The file with the process ID of the server, for as long as it runs. Another server can have
/// taken the same file since, and then it stays. Each holds the lock of the file while it looks
/// at it and changes it.
struct PidFile(PathBuf);
impl PidFile {
    fn line() -> String {
        format!("{}\n", std::process::id())
    }
    fn new(config: &Config) -> Option<Self> {
        let path = PathBuf::from(OsStr::from_bytes(config.word("pidfile", None)));
        if path.as_os_str() == "none" {
            return None;
        }
        match Self::write(&path) {
            Ok(()) => Some(Self(path)),
            Err(error) => {
                let reason = bu_diag::file_error(&error);
                bu_sys::eprintln!("Couldn't create pid file {path:?}: {reason}");
                None
            }
        }
    }
    fn write(path: &Path) -> std::io::Result<()> {
        let mut options = File::options();
        options.write(true).create(true).truncate(false).mode(0o644);
        let mut file = options.open(path)?;
        Self::lock(&file);
        // The one that had the lock can have taken the file away.
        let place = |of: std::fs::Metadata| (of.dev(), of.ino());
        for _ in 0..10 {
            if std::fs::metadata(path).map(place).ok() == Some(place(file.metadata()?)) {
                break;
            }
            file = options.open(path)?;
            Self::lock(&file);
        }
        let about = file.metadata()?;
        // What is no file, such as /dev/null, has a mode that others need.
        if about.is_file() {
            file.set_len(0)?;
            // Whoever can write to it chooses the process that a script ends.
            let mode = about.mode() & 0o7777;
            if mode & 0o022 != 0 {
                file.set_permissions(PermissionsExt::from_mode(mode & !0o022))?;
            }
        }
        file.write_all(Self::line().as_bytes())
    }
    /// Take the lock of the file. A program that keeps it for longer than a second is no reason to
    /// wait.
    fn lock(file: &File) {
        // LOCK_EX and LOCK_NB of flock(2).
        const NOW: i32 = 2 | 4;
        for _ in 0..50 {
            match bu_sys::launch::lock_number(file.as_raw_fd(), NOW) {
                Err(error) if error.kind() == ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                _ => return,
            }
        }
    }
}
impl Drop for PidFile {
    fn drop(&mut self) {
        let Ok(mut file) = File::open(&self.0) else {
            return;
        };
        Self::lock(&file);
        let mut text = Vec::new();
        if file.read_to_end(&mut text).is_ok() && text == Self::line().as_bytes() {
            let _ = std::fs::remove_file(&self.0);
        }
    }
}

pub fn run(settings: Settings, loaded: Loaded) -> Result<(), Exit> {
    let logged = settings.log.is_some();
    if logged {
        // The notes are a part of the log.
        let _ = bu_sys::launch::redirect(&std::io::stderr(), 1);
    }
    let addresses = settings.listen();
    let anywhere = settings.listens_anywhere();
    #[cfg(target_os = "breenix")]
    let mut lease = settings.lease.map(breenix::Lease::new);
    #[cfg(target_os = "breenix")]
    let leased = lease.is_some();
    #[cfg(not(target_os = "breenix"))]
    let leased = false;
    let config = settings.config;
    let mut ports: Vec<u16> = addresses.iter().map(SocketAddr::port).collect();
    ports.dedup();
    for port in ports {
        note!("sshd: starting on port {port}");
    }
    let limits = Limits::new(&config);
    let Some(mut door) = Door::open(&addresses, anywhere, limits) else {
        return Err(log(&[b"Cannot bind any address."], 255));
    };
    door.penalties = Penalties::new(&config, limits.bits);
    let again = started_again();
    door.heir = again;
    // The listeners are bound before the host key is read or generated, which
    // can wait for the random pool: early clients queue in the backlog
    // rather than being refused. A detaching server prepares the key first,
    // so a refused key fails the command that started it.
    let keys = prepare(loaded)?;
    let certificates = keys::certificates(&config, &keys);
    let keys: Vec<_> = keys.into_iter().zip(certificates).collect();
    // A session's SFTP server is this program again.
    let own = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("/usr/sbin/sshd"));
    for address in door.addresses() {
        note!("sshd: listening on {address}");
    }
    let folder = std::env::current_dir().ok();
    if !settings.foreground && !leased {
        detach(logged, again)?;
    }

    // The end of a connection interrupts the wait for the next one.
    let _ = signal::sigaction(signal::SIGCHLD, Some(&Sigaction::counted()), None);
    if !leased {
        for end in ENDS {
            let _ = signal::sigaction(end, Some(&Sigaction::counted()), None);
        }
        let mut mask = 0;
        let _ = signal::sigprocmask(signal::SIG_BLOCK, None, Some(&mut mask));
        mask &= !signal::sigmask(signal::SIGHUP);
        let _ = signal::sigprocmask(signal::SIG_SETMASK, Some(&mask), None);
    }
    // Whoever reads the number can send a signal at once.
    let pid_file = PidFile::new(&config);
    #[cfg(target_os = "breenix")]
    if let Some(lease) = &mut lease {
        lease.start();
    }
    // A lease looks for its end between the connections.
    let timeout = if leased { 20 } else { -1 };
    loop {
        #[cfg(target_os = "breenix")]
        if lease.as_mut().is_some_and(|lease| lease.over(&mut door)) {
            return Ok(());
        }
        // Take the next connection. A lease then refuses any other peer.
        let (client, from) = match door.next(timeout) {
            Ok(Event::Client(client, from)) => (client, from),
            Ok(Event::Quiet) => continue,
            Ok(Event::Stop(signal::SIGHUP)) => {
                bu_sys::eprintln!("Received SIGHUP; restarting.");
                drop(pid_file);
                return Err(start_again(&own, folder.as_deref()));
            }
            Ok(Event::Stop(signal)) => {
                bu_sys::eprintln!("Received signal {signal}; terminating.");
                return match signal {
                    signal::SIGTERM => Ok(()),
                    _ => Err(Exit(255)),
                };
            }
            Ok(Event::Over(end)) => {
                let from = end.peer;
                if !end.known {
                    note!("sshd: connection from {from} ended without a login");
                }
                let cause = end.status.and_then(cause);
                if let (Some(cause), Some(all)) = (cause, &mut door.penalties) {
                    if let Some(time) = all.add(from.ip(), cause, Instant::now()) {
                        bu_sys::eprintln!(
                            "sshd: connections from {} are refused for {} seconds: {}",
                            from.ip(),
                            time.as_secs(),
                            cause.text()
                        );
                    }
                }
                continue;
            }
            Err(error) => {
                bu_sys::eprintln!("sshd: accept: {}", bu_diag::file_error(&error));
                std::thread::sleep(Duration::from_millis(100));
                continue;
            }
        };
        #[cfg(target_os = "breenix")]
        let client = match &mut lease {
            Some(lease) => match lease.admit(client, from) {
                Some(client) => client,
                None => continue,
            },
            None => client,
        };
        note!("sshd: connection from {from}");
        // The connection writes to the pipe at its login, and holds it until it ends.
        let (waiting, login) = match std::io::pipe() {
            Ok(ends) => ends,
            Err(error) => {
                bu_sys::eprintln!("sshd: pipe: {}", bu_diag::file_error(&error));
                continue;
            }
        };
        match fork() {
            Ok(Fork::Child) => {
                // The file is the server's to remove.
                std::mem::forget(pid_file);
                drop((door, waiting));
                let status = serve_client(client, from, &keys, &config, login, &own);
                exit(status);
            }
            Ok(Fork::Parent(pid)) => {
                drop((client, login));
                door.count(waiting, from, pid);
            }
            Err(error) => bu_sys::eprintln!("sshd: fork: {}", bu_diag::file_error(&error)),
        }
    }
}

/// Serve one connection. The answer is the status of its process.
fn serve_client(
    client: TcpStream,
    peer: SocketAddr,
    keys: &[(Arc<Key>, Option<Vec<u8>>)],
    config: &Config,
    mut login: PipeWriter,
    own: &Path,
) -> i32 {
    // What the listener does at the end of a child is its own.
    let usual = Sigaction::default_action();
    for signal in ENDS.into_iter().chain([signal::SIGCHLD]) {
        let _ = signal::sigaction(signal, Some(&usual), None);
    }
    let end = match config.number("logingracetime", None) {
        0 => None,
        seconds => Some(Instant::now() + Duration::from_secs(seconds.into())),
    };
    let set = || {
        if config.says_yes("tcpkeepalive", None) {
            bu_sys::socket::set(client.as_fd(), bu_sys::socket::Setting::KeepAlive, 1)?;
        }
        client.set_nodelay(true)?;
        client.local_addr()
    };
    let ends = set().map(|local| Ends { peer, local });
    let line = ends.and_then(|ends| Ok((ends, Line::new(client.into(), end)?)));
    let (ends, line) = match line {
        Ok(ready) => ready,
        Err(error) => {
            let why = bu_diag::file_error(&error);
            bu_sys::eprintln!("sshd: connection setup failed: {why}");
            return 255;
        }
    };
    let mut line = match Server::open(line, terms(config, keys)) {
        Ok(line) => line,
        Err(error) => {
            bu_sys::eprintln!("sshd: no session with {peer}: {}", reason(&error));
            return if late(&error) {
                Cause::Late
            } else {
                Cause::Silent
            }
            .status();
        }
    };
    let mut gate = Gate::new(config, ends, end);
    let Login { account, to, grant } = match gate.run(&mut line) {
        Ok(login) => login,
        Err(failed) => {
            if let Failed::Line(error) = &failed {
                bu_sys::eprintln!("sshd: no login from {peer}: {}", reason(error));
            }
            if let Some(user) = &gate.user {
                record_refusal(peer, user);
            }
            let cause = match failed {
                Failed::Closed => return 255,
                Failed::Refused => Cause::Refused,
                Failed::Many => Cause::Failed,
                Failed::Line(error) if late(&error) => Cause::Late,
                Failed::Line(_) if gate.tried() => Cause::Failed,
                Failed::Line(_) => Cause::Silent,
            };
            return cause.status();
        }
    };
    note!("sshd: authenticated user '{}'", account.name);
    let _ = login.write_all(&[1]);
    if bu_sys::user_ids().1 == 0 {
        let record = bu_accounts::session::Record {
            program: "sshd",
            user: &account.name,
            target: &account.name,
            tty: "-",
            refused: None,
            cmd: "",
        };
        if let Err(why) = bu_accounts::log(Path::new("/"), &record) {
            bu_sys::eprintln!("sshd: auth log: {why}");
        }
    }
    let limit = config.renewal(Some(&to)).0;
    if limit > 0 {
        line.limit(limit);
    }
    let visit = Visit {
        config,
        to,
        ends,
        account,
        grant,
        own,
    };
    match Connection::new(line, &visit).run() {
        Err(Error::Cut | Error::Left(..)) | Ok(()) => 0,
        // The client went away without a word.
        Err(Error::Io(error))
            if matches!(
                error.kind(),
                ErrorKind::ConnectionReset | ErrorKind::BrokenPipe
            ) =>
        {
            0
        }
        Err(error) => {
            let user = &visit.account.name;
            bu_sys::eprintln!(
                "sshd: connection of '{user}' from {peer}: {}",
                reason(&error)
            );
            255
        }
    }
}

/// Whether the time was over.
pub fn late(error: &Error) -> bool {
    matches!(error, Error::Io(error) if error.kind() == ErrorKind::TimedOut)
}
/// Why a connection ended, as the log of a server says it.
fn reason(error: &Error) -> String {
    match error {
        Error::Io(error) if error.kind() == ErrorKind::TimedOut => {
            "timeout before the login".into()
        }
        Error::Io(error) => bu_diag::file_error(error).to_string(),
        Error::Cut => "connection closed by the client".into(),
        Error::Foreign | Error::Version(_) | Error::Name(_) => {
            "the client does not speak SSH 2.0".into()
        }
        Error::Apart(what, _) => format!("no {what} that both sides have"),
        Error::Altered => "a packet was altered on its way".into(),
        Error::Wrong(what) => format!("the client sent {what}"),
        Error::Left(_, why) => {
            let why = bu_ssh::config::shown(why.as_bytes());
            format!("the client ended the session: {why}")
        }
        Error::Unsigned | Error::Refused(_) => error.to_string(),
    }
}

/// What only Breenix has.
#[cfg(target_os = "breenix")]
mod breenix {
    use super::{log, report, tell, Arc, Door, Duration, Exit, Instant, Key, Path};
    use super::{PathBuf, SocketAddr, TcpStream};
    use crate::{config, note, peer};
    use bu_sys::signal::{self, SIGTERM};
    use libbreenix::ssh::{host_keys, machine_state};

    /// How long a lease is, from when the server can serve.
    const LEASE: Duration = Duration::from_secs(45);

    /// `--allow-peer` and `--lease-done`: a server for one peer and a short time, which ends by
    /// itself, so that a test that fails leaves no open door.
    pub struct Lease {
        peer: std::net::IpAddr,
        done: Option<PathBuf>,
        end: Instant,
        refused: u64,
    }
    impl Lease {
        pub fn new(lease: config::Lease) -> Self {
            Self {
                peer: lease.peer.into(),
                done: lease.done,
                end: Instant::now() + LEASE,
                refused: 0,
            }
        }
        /// The server is ready, and its time begins.
        pub fn start(&mut self) {
            self.end = Instant::now() + LEASE;
        }
        /// Give a connection back if it is the peer's.
        pub fn admit(&mut self, client: TcpStream, from: SocketAddr) -> Option<TcpStream> {
            let client = peer::admit(client.into(), from.ip(), self.peer, &mut self.refused);
            client.map(TcpStream::from)
        }
        /// Whether the server has to stop now, which this then reports.
        ///
        /// Once the file is there, nobody listens any more, so another server can have the port.
        /// The command that makes the file is itself one of the peer's, and the client still has
        /// to get its status. So a connection can end by itself until the time is over.
        pub fn over(&mut self, door: &mut Door) -> bool {
            let reason = if Instant::now() >= self.end {
                for process in door.processes() {
                    let _ = signal::kill(process, SIGTERM);
                }
                "timeout"
            } else {
                if self.done.as_deref().is_some_and(Path::is_file) {
                    door.close();
                }
                if !door.closed() || door.processes().next().is_some() {
                    return false;
                }
                "done"
            };
            note!("sshd: lease-end reason={reason} refused={}", self.refused);
            true
        }
    }

    /// Fill `buffer` from the kernel's random pool; getrandom without flags waits
    /// until the pool is initialized.
    fn credited_random(buffer: &mut [u8]) -> Result<(), &'static str> {
        let mut filled = 0;
        while filled < buffer.len() {
            match libbreenix::crypto::rand::getrandom_bytes(&mut buffer[filled..]) {
                Ok(0) | Err(_) => return Err("getrandom failed"),
                Ok(n) => filled += n,
            }
        }
        Ok(())
    }

    /// The Ed25519 key, which is made on the first start and kept in the machine state store.
    pub fn own_key() -> Result<Arc<Key>, Exit> {
        let root = Path::new("/");
        let made = host_keys::load_or_generate(root, credited_random);
        let (_, generated) =
            made.map_err(|why| report(&[format!("sshd: no host key: {why}").as_bytes()], 1))?;
        let text = std::fs::read(crate::keys::DEFAULT_HOST_KEYS[2]).unwrap_or_default();
        let key = Key::read(&text, None);
        let missing = |_| log(&[b"sshd: no hostkeys available -- exiting."], 1);
        let key = Arc::new(key.map_err(missing)?);
        tell(&key, if generated { "generated" } else { "loaded" });
        match machine_state::keep_host_key(root) {
            Ok(true) => note!("sshd: host key kept in the machine state store"),
            Ok(false) => {}
            Err(why) => {
                bu_sys::eprintln!("sshd: host key not kept in the machine state store: {why}");
            }
        }
        Ok(key)
    }
}
