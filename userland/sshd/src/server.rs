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
//! - Logins are held against the files of AuthorizedKeysFile (`access.rs`) and against the
//!   passwords of the accounts (`password.rs`), in the steps of AuthenticationMethods.
//! - A PTY session is in utmp, wtmp, and lastlog while it runs. Each wrong password is in btmp, and
//!   so is a connection that ends without a key the account authorizes.
//! - The log goes to syslog(3), or to standard error with -e, -E, or no log of the system
//!   (`journal.rs`).
//! - A connection has LoginGraceTime to log in, and MaxStartups limits how many can be waiting to
//!   (`door.rs`), and PerSourcePenalties how soon one can come again after a bad one
//!   (`penalty.rs`).
//! - At SIGHUP the server runs its program again in the same process, with the same arguments and in
//!   the folder where it was started, and so it reads its configuration again. The connections that
//!   wait for a login still count (`Door::hand_over`).
//! - On Breenix, `--allow-peer ADDR [--lease-done PATH]` serves one peer in the foreground and
//!   stops after 45 seconds, or once PATH exists.
use crate::{
    config::Settings,
    connection::Connection,
    door::{Door, Event, Limits, ENDS},
    file::{address, Config},
    journal::{self, fault, note},
    keys::{self, Loaded},
    log,
    login::{Ends, Failed, Gate, Login},
    pam::{self, CLASSES},
    penalty::{Cause, Penalties},
    pid::PidFile,
    report,
    session::{self, origin, Visit},
    ticket::Kerberos,
    Exit,
};
use bu_login::runtime::Runtime;
use bu_ssh::{
    algorithms::Family,
    certificate,
    groups::Groups,
    log::debug,
    serve::{self, Server, Signer, Terms},
    ticket, Error, Line,
};
use bu_sys::{
    handlers::caught,
    shell::{self, fork, Fork},
    signal::{self, Sigaction},
    socket::{self, Setting},
    Signal, SignalSet,
};
use bu_utmp::session::Store;
use std::{
    ffi::{CString, OsStr},
    fs::File,
    io::{self, ErrorKind, PipeWriter, Read, Write},
    net::{Shutdown, SocketAddr, TcpStream},
    os::{
        fd::{AsFd, OwnedFd},
        unix::{ffi::OsStrExt, net::UnixStream, process::ExitStatusExt},
    },
    path::{Path, PathBuf},
    process::{exit, ExitStatus},
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

/// Record a refused connection, which has no terminal. With a reason it is in the log of the
/// logins too.
pub fn record_refusal(peer: SocketAddr, user: &str, why: Option<&str>) {
    if bu_sys::user_ids().1 != 0 {
        return;
    }
    let host = address(peer.ip());
    let origin = origin("ssh:notty", peer.ip(), &host);
    let records = Store(Path::new("/"));
    if let Err(error) = records.refused(&origin, std::process::id(), user.as_bytes()) {
        fault!("sshd: btmp: {}", bu_diag::file_error(&error));
    }
    if let Some(why) = why {
        record_login(user, Some(&why.replace(' ', "-")));
    }
}
/// Leave a line in the log of the logins, as su(1) and login(1) do.
fn record_login(user: &str, refused: Option<&str>) {
    let record = bu_accounts::session::Record {
        program: "sshd",
        user,
        target: user,
        tty: "-",
        refused,
        cmd: "",
    };
    if let Err(why) = bu_accounts::log(Path::new("/"), &record) {
        fault!("sshd: auth log: {why}");
    }
}

/// Why there is a penalty for a connection, as the end of its process tells. One that an
/// administrator ends is no crash.
fn cause(status: ExitStatus) -> Option<Cause> {
    use signal::{SIGABRT, SIGALRM, SIGBUS, SIGFPE, SIGILL, SIGSEGV};
    // Of a panic too.
    let crashed = [SIGABRT, SIGBUS, SIGFPE, SIGILL, SIGSEGV];
    match (status.signal(), status.code()) {
        // A module of a login took too long (`pam.rs`).
        (Some(SIGALRM), _) => Some(Cause::Late),
        (Some(signal), _) => crashed.contains(&signal).then_some(Cause::Crash),
        (_, Some(101)) => Some(Cause::Crash),
        (_, code) => code.and_then(Cause::of),
    }
}

/// The host keys, each with a line about it.
fn prepare(loaded: Loaded) -> Result<Vec<Signer>, Exit> {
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
        let how = match &key {
            Signer::Own(_) => "loaded",
            Signer::Agent(..) => "in the agent",
        };
        tell(&key, how);
        found.push(key);
    }
    #[cfg(target_os = "breenix")]
    if loaded.generate {
        found.push(breenix::own_key()?);
    }
    Ok(found)
}
fn tell(key: &Signer, how: &str) {
    let public = key.public();
    let (kind, print) = (keys::kind(public), keys::fingerprint(public));
    note!("sshd: host key {kind} {print} ({how})");
}

/// What this server has for its clients, as the configuration says.
fn terms(config: &Config, keys: &[(Signer, Option<Vec<u8>>)]) -> Terms {
    let list = |name| String::from_utf8_lossy(config.word(name, None)).into_owned();
    let of = |name, ours: &[&'static str]| -> Vec<&'static str> {
        let list = list(name);
        let has = |own: &&str| list.split(',').any(|name| name == *own);
        ours.iter().copied().filter(has).collect()
    };
    let named = |(key, certificate): &(Signer, Option<Vec<u8>>)| {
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
        all: keys.iter().map(|(key, _)| key.clone()).collect(),
        exchanges: of("kexalgorithms", Family::EXCHANGE.ours),
        ticketed: ticket::exchanges(config.word("gssapikexalgorithms", None)).unwrap_or_default(),
        judge: None,
        ciphers: of("ciphers", Family::CIPHER.ours),
        macs: of("macs", Family::MAC.ours),
        packed: config.says_yes("compression", None),
        limit: (limit > 0).then_some(limit),
        signatures: signatures(config.word("pubkeyacceptedalgorithms", None)),
        groups: None,
        addendum: match config.word("versionaddendum", None) {
            text if text.eq_ignore_ascii_case(b"none") => Vec::new(),
            text => text.to_vec(),
        },
    }
}

/// What ModuliFile has for the key exchanges of this server.
fn groups(config: &Config, keys: &[(Signer, Option<Vec<u8>>)]) -> Option<Groups> {
    let file = Path::new(bu_sys::os_str(config.given("modulifile", None)?));
    let terms = terms(config, keys);
    let ticketed = config
        .says_yes("gssapikeyexchange", None)
        .then_some(terms.ticketed);
    let exchanges = terms
        .exchanges
        .into_iter()
        .chain(ticketed.into_iter().flatten());
    Groups::read(file, exchanges)
}
fn shared(groups: Option<Groups>) -> Option<Arc<Mutex<Groups>>> {
    groups.map(|own| Arc::new(Mutex::new(own)))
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

/// The variable with the process ID of a server that started itself again, and then what
/// `Door::hand_over` says. Another process that has it from there has another number.
const AGAIN: &str = "WONDERLAND_SSHD_AGAIN";
fn started_again() -> Option<String> {
    let text = std::env::var(AGAIN).ok()?;
    let (own, waiting) = text.split_once(' ').unwrap_or((&text, ""));
    (own == std::process::id().to_string()).then(|| waiting.into())
}
/// What the server starts again at SIGHUP, as it was when it started.
struct Origin {
    program: io::Result<PathBuf>,
    /// The folder, in which the names of files in the arguments begin, when the server left it.
    folder: Option<io::Result<PathBuf>>,
}
impl Origin {
    /// Run the program again in this process. Every socket closes with that, and the connections
    /// have processes of their own. This returns only when it cannot be done, and says why.
    fn start(&self, waiting: &str) -> String {
        let said = |what: &Path, error: &io::Error| {
            format!("{}: {}", what.display(), bu_diag::file_error(error))
        };
        let program = match &self.program {
            Ok(program) => program,
            Err(error) => return said(Path::new("its program"), error),
        };
        match &self.folder {
            Some(Ok(folder)) => {
                if let Err(error) = std::env::set_current_dir(folder) {
                    return said(folder, &error);
                }
            }
            Some(Err(error)) => return said(Path::new("its folder"), error),
            None => {}
        }
        // One more that comes before the new program is ready for it would end that. It waits.
        let mut hangup = SignalSet::default();
        hangup.insert(Signal::HUP);
        let old = hangup.block();
        let string = |bytes: &[u8]| CString::new(bytes).unwrap_or_default();
        let words: Vec<_> = std::env::args_os()
            .map(|word| string(word.as_bytes()))
            .collect();
        let variables = std::env::vars_os().filter(|(name, _)| name != AGAIN);
        let mut variables: Vec<_> = variables
            .map(|(name, value)| string(&[name.as_bytes(), b"=", value.as_bytes()].concat()))
            .collect();
        variables.push(string(
            format!("{AGAIN}={}{waiting}", std::process::id()).as_bytes(),
        ));
        let path = string(program.as_os_str().as_bytes());
        let error = shell::execute(&path, &words, &variables);
        let _ = old.and_then(SignalSet::restore);
        if self.folder.is_some() {
            let _ = std::env::set_current_dir("/");
        }
        said(program, &error)
    }
}

/// What each connection is served with.
struct House<'a> {
    keys: &'a [(Signer, Option<Vec<u8>>)],
    groups: Option<Arc<Mutex<Groups>>>,
    config: &'a Config,
    /// This program, which is the SFTP server of a session too.
    own: &'a Path,
    /// As in `Settings`.
    width: usize,
    /// Whether -d has a person look at the connection, who can take a long time over it.
    slow: bool,
}
/// The host keys with their certificates.
fn all_keys(config: &Config, loaded: Loaded) -> Result<Vec<(Signer, Option<Vec<u8>>)>, Exit> {
    let keys = prepare(loaded)?;
    let certificates = keys::certificates(config, &keys);
    Ok(keys.into_iter().zip(certificates).collect())
}

/// Serve the connection that is standard input, as inetd(8) hands it over.
fn serve_input(settings: &Settings, loaded: Loaded) -> Result<(), Exit> {
    let said = |error: io::Error| {
        fault!("sshd: standard input: {}", bu_diag::file_error(&error));
        Exit(255)
    };
    let keys = all_keys(&settings.config, loaded)?;
    let own = std::env::current_exe();
    let input = shell::duplicate_owned(io::stdin().as_fd()).map_err(said)?;
    let socket = TcpStream::from(input);
    let ends = socket.peer_addr().and_then(|peer| {
        Ok(Ends {
            peer,
            local: socket.local_addr()?,
        })
    });
    let (socket, ends) = match ends {
        Ok(ends) => (socket.into(), ends),
        Err(_) => (carry(socket.into()).map_err(said)?.into(), Ends::UNKNOWN),
    };
    // Nothing may get between what the client reads.
    let null = File::options()
        .read(true)
        .write(true)
        .open("/dev/null")
        .map_err(said)?;
    for stdio in 0..if settings.shown { 2 } else { 3 } {
        bu_sys::launch::redirect(&null.as_fd(), stdio).map_err(said)?;
    }
    let house = House {
        keys: &keys,
        groups: shared(groups(&settings.config, &keys)),
        config: &settings.config,
        own: own.as_deref().unwrap_or(Path::new("/usr/sbin/sshd")),
        width: settings.width,
        slow: settings.debugs > 0,
    };
    match serve_client(socket, ends, &house, None) {
        0 => Ok(()),
        // The other numbers are for a server that has more than one.
        _ => Err(Exit(255)),
    }
}
/// The end of a socket for a process that serves what comes from `input` and goes to standard
/// output. The process that was here carries the bytes, and ends like the other one.
fn carry(input: OwnedFd) -> io::Result<UnixStream> {
    let output = shell::duplicate_owned(io::stdout().as_fd())?;
    let (own, other) = UnixStream::pair()?;
    let pid = match fork()? {
        Fork::Child => return Ok(own),
        Fork::Parent(pid) => pid,
    };
    drop(own);
    let up = other.try_clone()?;
    std::thread::spawn(move || {
        pour(File::from(input), &up);
        let _ = up.shutdown(Shutdown::Write);
    });
    pour(&other, File::from(output));
    // The client can be the first to go.
    let _ = other.shutdown(Shutdown::Both);
    let status = loop {
        match shell::wait(pid, true, false) {
            Err(error) if error.kind() == ErrorKind::Interrupted => {}
            ended => break ended?,
        }
    };
    exit(status.and_then(|(_, status)| status.code()).unwrap_or(255))
}

/// Copy until one end is over. `io::copy` moves bytes from a socket to a pipe in the kernel, where
/// they waited for more.
fn pour(mut from: impl Read, mut to: impl Write) {
    let mut room = vec![0; 64 << 10];
    loop {
        match from.read(&mut room) {
            Ok(0) => return,
            Ok(size) if to.write_all(&room[..size]).is_err() => return,
            Err(error) if error.kind() != ErrorKind::Interrupted => return,
            _ => {}
        }
    }
}

pub fn run(settings: Settings, loaded: Loaded) -> Result<(), Exit> {
    let logged = settings.log.is_some();
    journal::open(&settings);
    if settings.handed {
        return serve_input(&settings, loaded);
    }
    let debugs = settings.debugs > 0;
    let width = settings.width;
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
    door.heir = again.is_some();
    door.take_over(again.as_deref().unwrap_or_default());
    // The listeners are bound before the host key is read or generated, which
    // can wait for the random pool: early clients queue in the backlog
    // rather than being refused. A detaching server prepares the key first,
    // so a refused key fails the command that started it.
    let keys = all_keys(&config, loaded)?;
    let detaches = !settings.foreground && !leased && !debugs;
    let origin = Origin {
        program: std::env::current_exe(),
        folder: detaches.then(std::env::current_dir),
    };
    // A session's SFTP server is this program again.
    let own = origin.program.as_deref();
    let own = own.unwrap_or(Path::new("/usr/sbin/sshd")).to_path_buf();
    for address in door.addresses() {
        note!("sshd: listening on {address}");
    }
    if detaches {
        detach(logged, again.is_some())?;
    }
    // The clients that come meanwhile wait in the backlog, and no later one waits for a test.
    let mut groups = groups(&config, &keys);
    groups.iter_mut().for_each(Groups::prepare);
    let house = House {
        keys: &keys,
        groups: shared(groups),
        config: &config,
        own: &own,
        width,
        slow: debugs,
    };
    if debugs {
        debug("Server will not fork when running in debugging mode.");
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
    let write_pid = || {
        let path = OsStr::from_bytes(config.word("pidfile", None));
        PidFile::new(path.into())
    };
    let mut pid_file = if debugs { None } else { write_pid() };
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
                note!("Received SIGHUP; restarting.");
                let hangups = caught(signal::SIGHUP);
                // The new configuration can have another one.
                drop(pid_file.take());
                let why = origin.start(&door.hand_over());
                door.stay(hangups);
                fault!("sshd: cannot start again, and goes on with the old settings: {why}");
                pid_file = write_pid();
                continue;
            }
            Ok(Event::Stop(signal)) => {
                note!("Received signal {signal}; terminating.");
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
                        note!(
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
                fault!("sshd: accept: {}", bu_diag::file_error(&error));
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
        let ends = |client: &TcpStream| {
            Ok(Ends {
                peer: from,
                local: client.local_addr()?,
            })
        };
        let ends = match ends(&client) {
            Ok(ends) => ends,
            Err(error) => {
                fault!(
                    "sshd: connection setup failed: {}",
                    bu_diag::file_error(&error)
                );
                continue;
            }
        };
        if debugs {
            drop(door);
            serve_client(client.into(), ends, &house, None);
            // As in the original, whatever became of the connection.
            return Err(Exit(255));
        }
        // The connection writes to the pipe at its login, and holds it until it ends.
        let (waiting, login) = match std::io::pipe() {
            Ok(ends) => ends,
            Err(error) => {
                fault!("sshd: pipe: {}", bu_diag::file_error(&error));
                continue;
            }
        };
        match fork() {
            Ok(Fork::Child) => {
                // The file is the server's to remove.
                std::mem::forget(pid_file);
                drop((door, waiting));
                exit(serve_client(client.into(), ends, &house, Some(login)));
            }
            Ok(Fork::Parent(pid)) => {
                drop((client, login));
                door.count(waiting, from, pid);
            }
            Err(error) => fault!("sshd: fork: {}", bu_diag::file_error(&error)),
        }
    }
}

/// Serve one connection. The answer is the status of its process. A byte in the pipe says that the
/// user is logged in.
fn serve_client(client: OwnedFd, ends: Ends, house: &House, login: Option<PipeWriter>) -> i32 {
    let (peer, config) = (ends.peer, house.config);
    // What the listener does at the end of a child is its own.
    let usual = Sigaction::default_action();
    for signal in ENDS.into_iter().chain([signal::SIGCHLD]) {
        let _ = signal::sigaction(signal, Some(&usual), None);
    }
    let end = match config.number("logingracetime", None) {
        _ if house.slow => None,
        0 => None,
        seconds => Some(Instant::now() + Duration::from_secs(seconds.into())),
    };
    let set = || {
        if peer == Ends::UNKNOWN.peer {
            return Ok(());
        }
        if config.says_yes("tcpkeepalive", None) {
            socket::set(client.as_fd(), Setting::KeepAlive, 1)?;
        }
        socket::set(client.as_fd(), Setting::NoDelay, 1)
    };
    let line = match set().and_then(|()| Line::new(client, end)) {
        Ok(ready) => ready,
        Err(error) => {
            let why = bu_diag::file_error(&error);
            fault!("sshd: connection setup failed: {why}");
            return 255;
        }
    };
    let kerberos = Kerberos::new(config);
    let mut terms = terms(config, house.keys);
    terms.groups.clone_from(&house.groups);
    if config.says_yes("gssapikeyexchange", None) {
        terms.judge = kerberos
            .realm()
            .map(|realm| (realm.host.clone(), ends.address()));
    }
    let mut line = match Server::open(line, terms) {
        Ok(line) => line,
        Err(error) => {
            over(&error, &format!("sshd: no session with {peer}"));
            return if late(&error) {
                Cause::Late
            } else {
                Cause::Silent
            }
            .status();
        }
    };
    let mut gate = Gate::new(config, ends, end, &kerberos);
    let Login {
        mut account,
        to,
        grant,
        stale,
        steps,
        mut pam,
        tickets,
    } = match gate.run(&mut line) {
        Ok(login) => login,
        Err(failed) => {
            if let Failed::Line(error) = &failed {
                let who = gate.name.as_ref().map(|name| format!(" of {name:?}"));
                over(
                    error,
                    &format!("sshd: no login{} from {peer}", who.unwrap_or_default()),
                );
            }
            if let Some(user) = &gate.user {
                record_refusal(peer, user, None);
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
    // It is held until the connection ends.
    let _login = login.map(|mut login| {
        let _ = login.write_all(&[1]);
        login
    });
    if bu_sys::user_ids().1 == 0 {
        record_login(&account.name, None);
    }
    let limit = config.renewal(Some(&to)).0;
    if limit > 0 {
        line.limit(limit);
    }
    // A module can give this process mounts of its own, and all sessions of the user share the folder.
    let folder = Runtime::begin(&account).unwrap_or_else(|error| {
        fault!(
            "sshd: no XDG_RUNTIME_DIR for '{}': {}",
            account.name,
            bu_diag::file_error(&error)
        );
        None
    });
    if pam.is_some() {
        pam::watch(None);
    }
    let cache = tickets.and_then(|held| held.keep(config, &account));
    if let (Some(pam), Some(cache)) = (&mut pam, &cache) {
        pam.name_cache(&cache.name());
    }
    let (pam, opened) = pam.map(|pam| pam.open(&mut account)).unzip();
    let (rules, barred) = match (&opened, &pam) {
        (None, _) => session::rules(&account),
        (_, Some(Some(_))) if CLASSES => session::rules(&account),
        (_, Some(Some(_))) => (None, None),
        (Some(opened), _) => (
            None,
            Some(String::from_utf8_lossy(opened.texts.trim_ascii_end()).into_owned()),
        ),
    };
    let named = |entry: &Vec<u8>| entry.starts_with(b"XDG_RUNTIME_DIR=");
    // A module can name another folder, and who gets no session needs none.
    let is_named = opened
        .as_ref()
        .is_some_and(|opened| opened.variables.iter().any(named));
    let folder = folder.filter(|_| barred.is_none());
    let visit = Visit {
        folder: folder
            .as_ref()
            .filter(|_| !is_named)
            .map(|folder| folder.path().to_owned()),
        config,
        to,
        ends,
        account,
        grant,
        own: house.own,
        rules,
        barred,
        stale,
        steps,
        width: house.width,
        opened,
        cache,
    };
    let served = Connection::new(line, &visit).run();
    // Every program has lost its terminal and its client by now.
    drop(pam);
    drop(folder);
    match served {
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
            over(&error, &format!("sshd: connection of '{user}' from {peer}"));
            255
        }
    }
}

/// Say how a connection ended. As in the original, what a client does is no error of the server,
/// but an agent that does not sign is one.
fn over(error: &Error, what: &str) {
    use ErrorKind::{BrokenPipe, ConnectionReset, HostUnreachable, TimedOut, UnexpectedEof};
    let why = reason(error);
    let away = [
        BrokenPipe,
        ConnectionReset,
        HostUnreachable,
        TimedOut,
        UnexpectedEof,
    ];
    match error {
        Error::Io(error) if !away.contains(&error.kind()) => fault!("{what}: {why}"),
        _ => note!("{what}: {why}"),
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
        Error::Ticket(why) => format!("a ticket that is no good: {why}"),
        Error::Wrong(what) => format!("the client sent {what}"),
        Error::Left(_, why) => {
            let why = bu_ssh::config::shown(why.as_bytes());
            format!("the client ended the session: {why}")
        }
        Error::Unsigned | Error::Noise(_) | Error::Refused(_) => error.to_string(),
    }
}

/// What only Breenix has.
#[cfg(target_os = "breenix")]
mod breenix {
    use super::{log, report, tell, Door, Duration, Exit, Instant, Path, PathBuf, Signer};
    use super::{SocketAddr, TcpStream};
    use crate::{
        config,
        journal::{fault, note},
        peer,
    };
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
    pub fn own_key() -> Result<Signer, Exit> {
        let root = Path::new("/");
        let made = host_keys::load_or_generate(root, credited_random);
        let (_, generated) =
            made.map_err(|why| report(&[format!("sshd: no host key: {why}").as_bytes()], 1))?;
        let text = std::fs::read(crate::keys::DEFAULT_HOST_KEYS[2]).unwrap_or_default();
        let key = bu_ssh::Key::read(&text, None);
        let missing = |_| log(&[b"sshd: no hostkeys available -- exiting."], 1);
        let key = Signer::Own(std::sync::Arc::new(key.map_err(missing)?));
        tell(&key, if generated { "generated" } else { "loaded" });
        match machine_state::keep_host_key(root) {
            Ok(true) => note!("sshd: host key kept in the machine state store"),
            Ok(false) => {}
            Err(why) => {
                fault!("sshd: host key not kept in the machine state store: {why}");
            }
        }
        Ok(key)
    }
}
