//! Serving connections on Breenix.
//!
//! Listens for SSH connections and runs each authenticated shell, exec
//! request or SFTP subsystem as the account that logged in.
//!
//! - With no host key named by `-h` or `HostKey`, the key is
//!   `/etc/ssh/ssh_host_ed25519_key`, generated from the kernel's random pool
//!   on the first start that finds no key; its SHA-256 fingerprint is printed
//!   on each start. On a persistent install a new key is also kept in the
//!   machine state store, from which init restores it into each later
//!   generation's `/etc/ssh` (`libbreenix::ssh::machine_state`).
//! - Logins are publickey only, against the files of AuthorizedKeysFile
//!   (`access.rs`). There is no password login, unknown users are refused, and
//!   root does not log in. The account must pass the accounts library's session
//!   checks (`libbreenix::accounts::session::validate`).
//! - Before a session runs, its process becomes the account through
//!   `session::become_account`, as login does: a PTY is given to the account
//!   (mode 0620, group tty) and returned to root when the session ends, then the
//!   groups, gid and uid, the umask from `/etc/login.defs`, the home directory,
//!   shell and environment. Each session start is recorded in `/var/log/auth.log`.
//! - A PTY session is in utmp, wtmp, and lastlog while it runs, and a connection
//!   that ends without a key the account authorizes is in btmp.
//! - A connection has LoginGraceTime to log in, and MaxStartups limits how many
//!   can be waiting to (`door.rs`).
//! - `--allow-peer ADDR [--lease-done PATH]` serves one peer in the
//!   foreground and stops after 45 seconds, or once PATH exists.

use std::ffi::{CString, OsStr};
use std::io::{PipeWriter, Write as _};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4, TcpStream};
use std::os::fd::{AsFd, IntoRawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};

use bu_utmp::session::{Origin, Store};
use libbreenix::accounts::{self, session};
use libbreenix::errno::Errno;
use libbreenix::error::Error;
use libbreenix::io;
use libbreenix::process;
use libbreenix::pty;
use libbreenix::signal;
use libbreenix::ssh::account::{self, Account};
use libbreenix::ssh::auth::Authorizer;
use libbreenix::ssh::channel::SessionCommand;
use libbreenix::ssh::host_keys;
use libbreenix::ssh::keys::{fingerprint_text, HostKey};
use libbreenix::ssh::machine_state;
use libbreenix::ssh::transport::ServerSession;
use libbreenix::ssh::SshError;
use libbreenix::termios;
use libbreenix::types::Fd;

use crate::access::{self, Owner};
use crate::config::{self, Settings};
use crate::door::{Door, Event, Limits};
use crate::file::{group_names, Config, Connection};
use crate::keys::Loaded;
use crate::visit::{self, Beat, Program, Pulse};
use crate::{log, peer, report, Exit};

/// A line on standard output for whoever runs the server, which goes on when nobody
/// can read it.
macro_rules! note {
    ($($line:tt)*) => {{
        let _ = writeln!(std::io::stdout(), $($line)*);
    }};
}

/// The two ends of a connection.
#[derive(Clone, Copy)]
struct Ends {
    peer: SocketAddrV4,
    local: SocketAddrV4,
}
impl Ends {
    /// The connection as the Match lines see it, once it has a user.
    fn of(self, user: &str) -> Connection {
        let account = account::read_account(Path::new("/"), user);
        let address = IpAddr::V4(*self.peer.ip());
        Connection {
            user: Some(user.into()),
            invalid: account.is_err(),
            groups: account.map_or_else(|_| Vec::new(), |a| group_names(&a.groups)),
            host: Some(address.to_string().into_bytes()),
            address: Some(address),
            local: Some(IpAddr::V4(*self.local.ip())),
            port: Some(self.local.port()),
        }
    }
}

/// Decides about each key that a client offers. The last name that was
/// refused is kept for btmp.
struct Gate<'a> {
    config: &'a Config,
    ends: Ends,
    user: Option<String>,
    failures: u32,
}

impl Gate<'_> {
    fn decide(&self, to: &Connection, user: &str, key: &[u8]) -> Result<(), String> {
        let entry = session::validate(Path::new("/"), user)?;
        account::may_log_in(&entry.account).map_err(|why| why.to_string())?;
        if let Some(why) = access::refusal(self.config, to) {
            return Err(why);
        }
        if let Some(why) = access::unwanted(self.config, to, key) {
            return Err(why);
        }
        let owner = Owner {
            name: &entry.account.name,
            uid: entry.account.uid,
            home: &entry.account.home,
        };
        let mut faults = Vec::new();
        if access::authorizes(self.config, to, &owner, key, &mut faults) {
            return Ok(());
        }
        faults.push("no such authorized key".into());
        Err(faults.join("; "))
    }
}
impl Authorizer for Gate<'_> {
    fn authorized(&mut self, user: &str, key_blob: &[u8]) -> bool {
        let to = self.ends.of(user);
        let peer = self.ends.peer;
        if self.config.says_yes("refuseconnection", Some(&to)) {
            bu_sys::eprintln!(
                "sshd: administratively prohibited connection for {user:?} from {peer}"
            );
            record_refusal(*peer.ip(), user);
            process::exit(255);
        }
        let most = self.config.number("maxauthtries", Some(&to));
        if most > 0 {
            match self.decide(&to, user, key_blob) {
                Ok(()) => {
                    self.user = None;
                    return true;
                }
                Err(why) => note!("sshd: login of {user:?} from {peer} refused: {why}"),
            }
        }
        self.user = Some(user.to_string());
        self.failures += 1;
        if self.failures >= most {
            bu_sys::eprintln!("sshd: too many authentication failures for {user:?} from {peer}");
            record_refusal(*peer.ip(), user);
            process::exit(255);
        }
        false
    }
}

/// A login, with what the configuration says about its sessions.
struct Visit<'a> {
    config: &'a Config,
    to: Connection,
    ends: Ends,
    account: Account,
}
impl Visit<'_> {
    fn says_yes(&self, name: &str) -> bool {
        self.config.says_yes(name, Some(&self.to))
    }
    /// The directory of ChrootDirectory, where only root can change what the
    /// account finds.
    fn confinement(&self) -> Result<Option<PathBuf>, String> {
        let Some(text) = self.config.given("chrootdirectory", Some(&self.to)) else {
            return Ok(None);
        };
        if text.eq_ignore_ascii_case(b"none") {
            return Ok(None);
        }
        let owner = Owner {
            name: &self.account.name,
            uid: self.account.uid,
            home: &self.account.home,
        };
        let path = owner.path(text)?;
        access::check_path(&path, [0, 0], true)?;
        Ok(Some(path))
    }
    fn environment(&self, term: Option<&str>) -> Vec<Vec<u8>> {
        let base = session::login_environment(&self.account, term).into_iter();
        let mut found: Vec<Vec<u8>> = base.map(String::into_bytes).collect();
        let Ends { peer, local } = self.ends;
        let (ip, port, here) = (peer.ip(), peer.port(), local.port());
        for entry in [
            format!("SSH_CLIENT={ip} {port} {here}"),
            format!("SSH_CONNECTION={ip} {port} {} {here}", local.ip()),
        ] {
            visit::put(&mut found, entry.into_bytes());
        }
        for entry in self
            .config
            .values("setenv", Some(&self.to))
            .into_iter()
            .flatten()
        {
            visit::put(&mut found, entry.clone());
        }
        found
    }
}

/// Record a refused connection, which has no terminal.
fn record_refusal(peer: Ipv4Addr, user: &str) {
    let host = peer.to_string();
    let origin = ssh_origin("ssh:notty", peer, &host);
    if let Err(error) = Store(Path::new("/")).refused(&origin, std::process::id(), user.as_bytes())
    {
        bu_sys::eprintln!("sshd: btmp: {}", bu_diag::file_error(&error));
    }
}

fn ssh_origin<'a>(line: &'a str, peer: Ipv4Addr, host: &'a str) -> Origin<'a> {
    let mut origin = Origin::local(line.as_bytes());
    origin.host = host.as_bytes();
    origin.address[..4].copy_from_slice(&peer.octets());
    origin
}

struct Lease {
    lease: config::Lease,
    deadline: Instant,
    refused: u64,
    active: u32,
}

impl Lease {
    fn stop_reason(&self) -> Option<&'static str> {
        if Instant::now() >= self.deadline {
            Some("timeout")
        } else if self.lease.done.as_ref().is_some_and(|path| path.is_file()) {
            Some("done")
        } else {
            None
        }
    }

    fn finish(&mut self, door: Door, mut reason: &str) {
        drop(door);
        // Give the authenticated completion command time to send its SSH exit status.
        while self.active > 0 && Instant::now() < self.deadline {
            self.active -= reap();
            if self.active > 0 {
                std::thread::sleep(Duration::from_millis(20));
            }
        }
        if self.active > 0 {
            reason = "timeout";
        }
        note!("sshd: lease-end reason={reason} refused={}", self.refused);
    }
}

/// Collect the connections that ended, and count them.
fn reap() -> u32 {
    let mut ended = 0;
    while process::waitpid(-1, core::ptr::null_mut(), 1).is_ok_and(|pid| pid.raw() > 0) {
        ended += 1;
    }
    ended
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

/// The host key: the first one named, or the default key, loaded or
/// generated and kept in the machine state store. Prints its fingerprint.
fn prepare(keys: &Loaded) -> Result<HostKey, Exit> {
    if let Some((named, others)) = keys.keys.split_first() {
        // Of several keys of one type, OpenSSH shows a client the first too.
        for other in others {
            note!("sshd: host key {} is not used", other.path.display());
        }
        let key = std::str::from_utf8(&named.text)
            .map_err(|_| "invalid format")
            .and_then(HostKey::from_openssh);
        return match key {
            Ok(key) => {
                note!(
                    "sshd: host key ED25519 {} (loaded)",
                    fingerprint_text(&key.public_key_blob())
                );
                Ok(key)
            }
            Err(why) => Err(log(
                &[
                    format!(
                        "Unable to load host key \"{}\": {why}",
                        named.path.display()
                    )
                    .as_bytes(),
                    b"sshd: no hostkeys available -- exiting.",
                ],
                1,
            )),
        };
    }
    let root = Path::new("/");
    let key = match host_keys::load_or_generate(root, credited_random) {
        Ok((key, generated)) => {
            note!(
                "sshd: host key ED25519 {} ({})",
                fingerprint_text(&key.public_key_blob()),
                if generated { "generated" } else { "loaded" }
            );
            key
        }
        Err(why) => return Err(report(&[format!("sshd: no host key: {why}").as_bytes()], 1)),
    };
    match machine_state::keep_host_key(root) {
        Ok(true) => note!("sshd: host key kept in the machine state store"),
        Ok(false) => {}
        Err(why) => bu_sys::eprintln!("sshd: host key not kept in the machine state store: {why}"),
    }
    Ok(key)
}

// POSIX exec preserves SIG_IGN. Undo init's ignored SIGHUP in each
// login child before acquiring a terminal or starting a remote command.
fn reset_login_signals() {
    let action = signal::Sigaction::default_action();
    if signal::sigaction(signal::SIGHUP, Some(&action), None).is_err() {
        process::exit(1);
    }
}

/// Make DIR the root directory of this process.
fn confine(dir: &Path) -> Result<(), String> {
    let name = CString::new(c_name(dir)).map_err(|_| "invalid root directory".to_string())?;
    bu_sys::process::chroot(&name).map_err(|error| format!("chroot: {error:?}"))?;
    std::env::set_current_dir("/").map_err(|error| format!("chroot: {error}"))
}
fn c_name(path: &Path) -> &[u8] {
    path.as_os_str().as_bytes()
}

/// In a session's child process: become the account, within the directory of
/// ChrootDirectory, and enter its home. The caller exits instead of running
/// anything when this fails.
fn enter_account(account: &Account, confinement: Option<&Path>) -> Result<(), String> {
    let defs = session::LoginDefs::read(Path::new("/"));
    if let Some(dir) = confinement {
        confine(dir)?;
    }
    session::become_account(account, &defs, None)?;
    let home =
        CString::new(account.home.as_str()).map_err(|_| "invalid home directory".to_string())?;
    if process::chdir(home.as_bytes_with_nul()).is_err() {
        if confinement.is_none() {
            bu_sys::eprintln!(
                "sshd: home directory {} is not available; starting in /",
                account.home
            );
        }
        let _ = process::chdir(b"/\0");
    }
    Ok(())
}

/// The SFTP worker of a session with a ChrootDirectory: the arguments after
/// the first are the directory, the account, and `openssh` for its order of
/// link names. The server starts it as root, because the program is not in the
/// directory, and it gives root up before it reads a request.
pub fn confined_sftp(args: &[Vec<u8>]) -> ExitCode {
    let [_, dir, user, order] = args else {
        return ExitCode::FAILURE;
    };
    let dir = Path::new(OsStr::from_bytes(dir));
    let user = String::from_utf8_lossy(user);
    let entered = access::check_path(dir, [0, 0], true)
        .and_then(|()| session::validate(Path::new("/"), &user))
        .and_then(|entry| enter_account(&entry.account, Some(dir)));
    match entered {
        Ok(()) => crate::sftp_worker(order == b"openssh"),
        Err(why) => {
            bu_sys::eprintln!("sshd: session for {user:?} refused: {why}");
            ExitCode::FAILURE
        }
    }
}

/// Leave the foreground: the parent exits once the listener is bound and
/// the host key is ready, and the server continues in a new session at /,
/// with /dev/null for its standard input, output, and error, so it keeps
/// its starter's pipes and terminal open no longer, and a closed reader
/// cannot stop it.
fn detach() -> Result<(), Exit> {
    let null = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/null")
        .map_err(|error| {
            let reason = bu_diag::file_error(&error);
            report(&[format!("sshd: /dev/null: {reason}").as_bytes()], 1)
        })?;
    match process::fork() {
        Ok(process::ForkResult::Child) => {
            process::setsid()
                .map_err(|error| report(&[format!("sshd: setsid: {error:?}").as_bytes()], 1))?;
            let null = Fd::from_raw(null.into_raw_fd() as u64);
            for stdio in 0..3 {
                io::dup2(null, Fd::from_raw(stdio))
                    .map_err(|error| report(&[format!("sshd: dup2: {error:?}").as_bytes()], 1))?;
            }
            if null.raw() > 2 {
                let _ = io::close(null);
            }
            process::chdir(b"/\0")
                .map_err(|error| report(&[format!("sshd: chdir: {error:?}").as_bytes()], 1))?;
            Ok(())
        }
        Ok(process::ForkResult::Parent(_)) => process::exit(0),
        Err(error) => Err(report(&[format!("sshd: fork: {error:?}").as_bytes()], 1)),
    }
}

pub fn run(settings: Settings, keys: Loaded) -> Result<(), Exit> {
    let addresses = settings.listen();
    let mut lease = settings.lease.map(|lease| Lease {
        lease,
        deadline: Instant::now(),
        refused: 0,
        active: 0,
    });
    for address in &addresses {
        note!("sshd: starting on port {}", address.port());
    }
    let config = settings.config;
    let Some(mut door) = Door::open(&addresses, Limits::new(&config)) else {
        return Err(log(&[b"Cannot bind any address."], 255));
    };
    // The listeners are bound before the host key is read or generated, which
    // can wait for the random pool: early clients queue in the backlog
    // rather than being refused. A detaching server prepares the key first,
    // so a refused key fails the command that started it.
    let host_key = prepare(&keys)?;
    drop(keys);
    if let Some(lease) = lease.as_mut() {
        lease.deadline = Instant::now() + Duration::from_secs(45);
    }
    for address in door.addresses() {
        note!("sshd: listening on {address}");
    }
    if !settings.foreground && lease.is_none() {
        detach()?;
    }

    // A lease looks for its end between the connections.
    let timeout = if lease.is_some() { 20 } else { -1 };
    loop {
        let ended = reap();
        if let Some(lease) = &mut lease {
            lease.active -= ended;
            if let Some(reason) = lease.stop_reason() {
                lease.finish(door, reason);
                return Ok(());
            }
        }
        // Take the next connection. A lease then refuses any other peer.
        let (client, from) = match door.next(timeout) {
            Ok(Event::Client(client, from)) => (client, from),
            Ok(Event::Quiet) => continue,
            Ok(Event::Gone(from)) => {
                note!("sshd: connection from {from} ended without a login");
                continue;
            }
            Err(error) => {
                bu_sys::eprintln!("sshd: accept: {}", bu_diag::file_error(&error));
                std::thread::sleep(Duration::from_millis(100));
                continue;
            }
        };
        let client = match &mut lease {
            Some(lease) => match peer::admit(
                client.into(),
                *from.ip(),
                lease.lease.peer,
                &mut lease.refused,
            ) {
                Some(client) => TcpStream::from(client),
                None => continue,
            },
            None => client,
        };
        note!("sshd: connection from {from}");
        // The connection holds the pipe until its login.
        let (waiting, login) = match std::io::pipe() {
            Ok(ends) => ends,
            Err(error) => {
                bu_sys::eprintln!("sshd: pipe: {}", bu_diag::file_error(&error));
                continue;
            }
        };

        match process::fork() {
            Ok(process::ForkResult::Child) => {
                drop((door, waiting));
                handle_connection(client, from, &host_key, &config, login);
                process::exit(0);
            }
            Ok(process::ForkResult::Parent(_child_pid)) => {
                drop((client, login));
                door.count(waiting, from);
                if let Some(lease) = &mut lease {
                    lease.active += 1;
                }
            }
            Err(error) => bu_sys::eprintln!("sshd: fork: {error:?}"),
        }
    }
}

/// Handle a single SSH connection.
fn handle_connection(
    client: TcpStream,
    peer: SocketAddrV4,
    host_key: &HostKey,
    config: &Config,
    mut login: PipeWriter,
) {
    let Ok(SocketAddr::V4(local)) = client.local_addr() else {
        bu_sys::eprintln!("sshd: connection setup failed: no local address");
        return;
    };
    let ends = Ends { peer, local };
    if config.says_yes("tcpkeepalive", None) {
        let setting = bu_sys::socket::Setting::KeepAlive;
        if let Err(error) = bu_sys::socket::set(client.as_fd(), setting, 1) {
            bu_sys::eprintln!("sshd: SO_KEEPALIVE: {}", bu_diag::file_error(&error));
        }
    }
    if let Err(error) = client.set_nodelay(true) {
        bu_sys::eprintln!(
            "sshd: connection setup failed: TCP_NODELAY: {}",
            bu_diag::file_error(&error)
        );
        return;
    }
    // The alarm's signal ends this process.
    let action = signal::Sigaction::default_action();
    if let Err(error) = signal::sigaction(signal::SIGALRM, Some(&action), None) {
        bu_sys::eprintln!("sshd: connection setup failed: SIGALRM: {error:?}");
        return;
    }
    signal::alarm(config.number("logingracetime", None));
    let fd = Fd::from_raw(client.into_raw_fd() as u64);
    let mut authorizer = Gate {
        config,
        ends,
        user: None,
        failures: 0,
    };
    let mut session = ServerSession::new(fd, host_key, &mut authorizer);

    let username = match session.handshake() {
        Ok(user) => {
            note!("sshd: authenticated user '{}'", user);
            user
        }
        Err(e) => {
            bu_sys::eprintln!("sshd: handshake failed: {:?}", e);
            if let Some(user) = &authorizer.user {
                record_refusal(*peer.ip(), user);
            }
            return;
        }
    };
    signal::alarm(0);
    let _ = login.write_all(&[1]);
    drop(login);
    let account = match session::validate(Path::new("/"), &username)
        .map_err(account::Refusal)
        .and_then(|entry| account::may_log_in(&entry.account).map(|_| entry.account))
    {
        Ok(account) => account,
        Err(why) => {
            bu_sys::eprintln!("sshd: session refused: {}", why);
            record_refusal(*peer.ip(), &username);
            session.close();
            return;
        }
    };

    let record = session::Record {
        program: "sshd",
        user: &account.name,
        target: &account.name,
        tty: "-",
        refused: None,
        cmd: "",
    };
    if let Err(why) = accounts::log(Path::new("/"), &record) {
        bu_sys::eprintln!("sshd: auth log: {}", why);
    }

    let visit = Visit {
        config,
        to: ends.of(&username),
        ends,
        account,
    };
    let unused = config.number("unusedconnectiontimeout", Some(&visit.to));
    loop {
        // The alarm ends a connection without a session.
        signal::alarm(unused);
        let command = session.wait_for_channel();
        signal::alarm(0);
        let result = command.and_then(|command| run_channel(&mut session, &visit, command));
        match result {
            Ok(()) => {}
            Err(SshError::Disconnected) => return,
            Err(error) => {
                bu_sys::eprintln!("sshd: session channel failed: {error:?}");
                return;
            }
        }
    }
}

fn run_channel(
    session: &mut ServerSession,
    visit: &Visit,
    command: SessionCommand,
) -> Result<(), SshError> {
    // RFC 4254 section 6.5: the command string goes to the shell unchanged,
    // and an argument string cannot carry a NUL byte.
    if matches!(&command, SessionCommand::Exec(command) if command.contains(&0)) {
        session.send_stderr(b"sshd: the command contains a NUL byte\n")?;
        return session.finish(1);
    }
    let asked = match command {
        SessionCommand::Sftp => Program::Sftp,
        SessionCommand::Exec(command) => Program::Command(command),
        _ => Program::Shell,
    };
    let to = Some(&visit.to);
    let forced = visit.config.word("forcecommand", to);
    let forced = Some(forced).filter(|command| !command.eq_ignore_ascii_case(b"none"));
    let sftp = visit.config.values("subsystem", to);
    let sftp = sftp.map_or(crate::keywords::INTERNAL_SFTP, |values| &values[1]);
    let (program, original) = visit::program(forced, asked, sftp);
    let mut environment = visit.environment(None);
    if let Some(original) = original {
        let entry = [b"SSH_ORIGINAL_COMMAND=", &original[..]].concat();
        visit::put(&mut environment, entry);
    }
    let confinement = match visit.confinement() {
        Ok(confinement) => confinement,
        Err(why) => {
            bu_sys::eprintln!("sshd: session for '{}' refused: {why}", visit.account.name);
            return Err(SshError::Disconnected);
        }
    };
    let mut start = Start {
        visit,
        environment,
        confinement,
        pulse: Pulse::new(
            visit.config.number("clientaliveinterval", to),
            visit.config.number("clientalivecountmax", to),
            Instant::now(),
        ),
    };
    let terminal = session.pty_term().is_some() && visit.says_yes("permittty");
    let status = match program {
        Program::SftpOnly => {
            session.send_data(b"This service allows sftp connections only.\n")?;
            1
        }
        Program::Sftp => {
            let target_first = session.client_version().starts_with("SSH-2.0-OpenSSH_");
            run_piped_program(session, &mut start, PipedProgram::Sftp { target_first })?
        }
        Program::Command(command) if !terminal => {
            run_piped_program(session, &mut start, PipedProgram::Exec(&command))?
        }
        Program::Command(command) => run_shell(session, &mut start, terminal, Some(command))?,
        Program::Shell => run_shell(session, &mut start, terminal, None)?,
    };
    session.finish(status)
}

/// What a session's process starts with, and the pulse of its client.
struct Start<'a> {
    visit: &'a Visit<'a>,
    environment: Vec<Vec<u8>>,
    confinement: Option<PathBuf>,
    pulse: Pulse,
}

/// Ask a client that is silent for an answer, or give it up.
fn keep(session: &mut ServerSession, pulse: &mut Pulse, heard: bool) -> Result<(), SshError> {
    let now = Instant::now();
    if heard {
        pulse.heard(now);
    }
    match pulse.beat(now) {
        Beat::Quiet => Ok(()),
        Beat::Ask => {
            // RFC 4254 section 4: a client answers a global request that it
            // does not know too, and says no.
            let name = b"keepalive@openssh.com";
            let mut packet = vec![80];
            packet.extend_from_slice(&(name.len() as u32).to_be_bytes());
            packet.extend_from_slice(name);
            packet.push(1);
            session.io().send_packet(&packet).map_err(|_| SshError::Io)
        }
        Beat::Gone => {
            bu_sys::eprintln!("sshd: timeout, client not responding");
            Err(SshError::Disconnected)
        }
    }
}

/// What a login shell shows first: when the account logged in before, and the
/// message of the day. A ~/.hushlogin file keeps both away.
fn greet(visit: &Visit, previous: &bu_utmp::LastLogin) {
    if Path::new(&visit.account.home).join(".hushlogin").exists() {
        return;
    }
    let mut text = Vec::new();
    if previous.seconds != 0 && visit.config.says_yes("printlastlog", None) {
        let time = bu_utmp::date(&bu_utmp::zone(), previous.seconds, "%a %b %e %H:%M:%S %Y");
        text.extend_from_slice(b"Last login: ");
        text.extend_from_slice(time.as_bytes());
        if !previous.host.is_empty() {
            text.extend_from_slice(b" from ");
            text.extend_from_slice(&bu_utmp::message::printable(&previous.host));
        }
        text.push(b'\n');
    }
    if visit.config.says_yes("printmotd", None) {
        text.extend(std::fs::read("/etc/motd").unwrap_or_default());
    }
    let mut out = std::io::stdout().lock();
    let _ = out.write_all(&text).and_then(|()| out.flush());
}

fn run_shell(
    session: &mut ServerSession,
    start: &mut Start,
    pty_requested: bool,
    exec_command: Option<Vec<u8>>,
) -> Result<i32, SshError> {
    let visit = start.visit;
    let account = &visit.account;
    let fd = session.io().fd();
    let term = session.pty_term();
    // Shell input and output are separate pipes without a requested PTY.
    let mut child_pipe_fds = None;
    let (master_fd, input_fd, slave_path) = if pty_requested {
        match pty::openpty() {
            Ok((master, path)) => {
                if let Err(error) = set_pty_size(master, session.pty_size()) {
                    bu_sys::eprintln!("sshd: initial PTY size: {error}");
                    let _ = io::close(master);
                    return Ok(1);
                }
                (master, master, path)
            }
            Err(e) => {
                bu_sys::eprintln!("sshd: openpty() failed: {:?}", e);
                return Ok(1);
            }
        }
    } else {
        let (input_read, input_write) = match io::pipe() {
            Ok(pipe) => pipe,
            Err(_) => return Ok(1),
        };
        let (output_read, output_write) = match io::pipe() {
            Ok(pipe) => pipe,
            Err(_) => {
                let _ = io::close(input_read);
                let _ = io::close(input_write);
                return Ok(1);
            }
        };
        child_pipe_fds = Some((input_read, output_write));
        (output_read, input_write, [0u8; 32])
    };

    // Fork a child for the shell
    match process::fork() {
        Ok(process::ForkResult::Child) => {
            // Child: close master, set up slave as stdin/stdout/stderr
            let _ = io::close(fd);
            let _ = io::close(master_fd);
            if input_fd != master_fd {
                let _ = io::close(input_fd);
            }
            if let Some((input_read, output_write)) = child_pipe_fds {
                let _ = io::dup2(input_read, Fd::from_raw(0));
                let _ = io::dup2(output_write, Fd::from_raw(1));
                let _ = io::dup2(output_write, Fd::from_raw(2));
                let _ = io::close(input_read);
                let _ = io::close(output_write);
            }

            reset_login_signals();
            let mut previous = bu_utmp::LastLogin::default();
            if pty_requested {
                // A PTY login owns a new session and its controlling terminal.
                if process::setsid().is_err() {
                    process::exit(1);
                }
                // Open the slave PTY
                let path_bytes = pty::slave_path_bytes(&slave_path);
                let path_str = core::str::from_utf8(path_bytes).unwrap_or("/dev/pts/0");
                let slave_fd = match libbreenix::fs::open(path_str, libbreenix::fs::O_RDWR) {
                    Ok(fd) => fd,
                    Err(_) => process::exit(1),
                };

                if libbreenix::termios::set_controlling_terminal(slave_fd).is_err()
                    || libbreenix::termios::tcsetpgrp(
                        slave_fd,
                        process::getpid().unwrap().raw() as i32,
                    )
                    .is_err()
                    || session::grant_terminal(slave_fd.raw() as i32, account).is_err()
                {
                    process::exit(1);
                }
                let peer = *visit.ends.peer.ip();
                let host = peer.to_string();
                let origin = ssh_origin(path_str.trim_start_matches("/dev/"), peer, &host);
                let records = Store(Path::new("/"));
                match records
                    .started(&origin, std::process::id(), account.name.as_bytes())
                    .and_then(|()| records.last_login(&origin, account.uid))
                {
                    Ok(login) => previous = login,
                    Err(error) => {
                        bu_sys::eprintln!("sshd: login records: {}", bu_diag::file_error(&error));
                    }
                }
                // TERM is known, and is no variable of a session without a PTY.
                let entries = visit.environment(term.as_deref()).into_iter();
                for entry in entries.filter(|entry| entry.starts_with(b"TERM=")) {
                    visit::put(&mut start.environment, entry);
                }
                let entry = format!("SSH_TTY={path_str}");
                visit::put(&mut start.environment, entry.into_bytes());

                // Set PTY to translate \n → \r\n (ONLCR) for SSH terminals
                let mut tio = libbreenix::termios::Termios {
                    c_iflag: 0,
                    c_oflag: 0,
                    c_cflag: 0,
                    c_lflag: 0,
                    c_line: 0,
                    c_cc: [0; libbreenix::termios::cc::NCCS],
                    c_ispeed: 0,
                    c_ospeed: 0,
                };
                let _ = libbreenix::termios::tcgetattr(slave_fd, &mut tio);
                tio.c_oflag |=
                    libbreenix::termios::oflag::OPOST | libbreenix::termios::oflag::ONLCR;
                tio.c_iflag |= libbreenix::termios::iflag::ICRNL;
                let _ = libbreenix::termios::tcsetattr(slave_fd, 0, &tio);

                // Redirect stdin/stdout/stderr to the slave PTY
                let _ = io::dup2(slave_fd, Fd::from_raw(0)); // stdin
                let _ = io::dup2(slave_fd, Fd::from_raw(1)); // stdout
                let _ = io::dup2(slave_fd, Fd::from_raw(2)); // stderr

                if slave_fd.raw() > 2 {
                    let _ = io::close(slave_fd);
                }
            }

            // Run the account's shell as the account, as a login shell.
            if let Err(why) = enter_account(account, start.confinement.as_deref()) {
                bu_sys::eprintln!("sshd: session for '{}' refused: {}", account.name, why);
                process::exit(1);
            }
            if pty_requested && exec_command.is_none() {
                greet(visit, &previous);
            }
            let environment: Vec<Vec<u8>> = start.environment.iter().map(c_string).collect();
            let mut envp: Vec<*const u8> = environment.iter().map(|entry| entry.as_ptr()).collect();
            envp.push(core::ptr::null());
            let shell = c_string(&account.shell);
            let shell_name = account.shell.rsplit('/').next().unwrap_or("sh");
            let arguments = match &exec_command {
                Some(command) => vec![c_string(shell_name), c_string("-c"), c_string(command)],
                None => vec![c_string(&format!("-{}", shell_name))],
            };
            let mut argv: Vec<*const u8> = arguments.iter().map(|arg| arg.as_ptr()).collect();
            argv.push(core::ptr::null());
            let _ = process::execve(&shell, argv.as_ptr(), envp.as_ptr());
            bu_sys::eprintln!("sshd: cannot run {}", account.shell);
            process::exit(127);
        }
        Ok(process::ForkResult::Parent(child_pid)) => {
            // Parent: shuttle data between SSH channel and PTY master
            note!(
                "sshd: shell started (pid {}) for user '{}'",
                child_pid.raw(),
                account.name
            );
            if let Some((input_read, output_write)) = child_pipe_fds {
                let _ = io::close(input_read);
                let _ = io::close(output_write);
            }
            let (input_closed, connected) = data_shuttle(
                session,
                &mut start.pulse,
                master_fd,
                input_fd,
                pty_requested,
            );
            note!("sshd: session ended for user '{}'", account.name);

            // Restore ownership while the master still keeps the slave alive.
            if pty_requested {
                let name = core::str::from_utf8(pty::slave_path_bytes(&slave_path)).unwrap();
                let line = name.trim_start_matches("/dev/");
                if let Err(error) = Store(Path::new("/")).ended(&Origin::local(line.as_bytes())) {
                    bu_sys::eprintln!("sshd: logout record: {}", bu_diag::file_error(&error));
                }
                if let Ok(slave) =
                    libbreenix::fs::open(name, libbreenix::fs::O_RDWR | pty::O_NOCTTY as u32)
                {
                    if session::return_terminal(slave.raw() as i32).is_err() {
                        bu_sys::eprintln!("sshd: cannot restore PTY ownership");
                    }
                    let _ = io::close(slave);
                }
            }
            // Clean up
            let _ = io::close(master_fd);
            if input_fd != master_fd && !input_closed {
                let _ = io::close(input_fd);
            }
            if connected {
                wait_for_shell(session, &mut start.pulse, child_pid.raw() as i32)
            } else {
                Err(SshError::Disconnected)
            }
        }
        Err(e) => {
            bu_sys::eprintln!("sshd: fork() for shell failed: {:?}", e);
            let _ = io::close(master_fd);
            if input_fd != master_fd {
                let _ = io::close(input_fd);
            }
            if let Some((input_read, output_write)) = child_pipe_fds {
                let _ = io::close(input_read);
                let _ = io::close(output_write);
            }
            Ok(1)
        }
    }
}

enum PipedProgram<'a> {
    Exec(&'a [u8]),
    Sftp { target_first: bool },
}

fn run_piped_program(
    session: &mut ServerSession,
    start: &mut Start,
    program: PipedProgram<'_>,
) -> Result<i32, SshError> {
    let account = &start.visit.account;
    let confined = start.confinement.clone();
    let sftp = matches!(program, PipedProgram::Sftp { .. });
    let (path, arguments) = match program {
        PipedProgram::Exec(command) => {
            note!("sshd: exec request");
            let shell_name = account.shell.rsplit('/').next().unwrap_or(&account.shell);
            (
                account.shell.as_str(),
                vec![c_string(shell_name), c_string("-c"), c_string(command)],
            )
        }
        PipedProgram::Sftp { target_first } if confined.is_some() => (
            "/usr/sbin/sshd",
            vec![
                c_string("sshd"),
                c_string("--confined-sftp-server"),
                c_string(confined.as_deref().map(c_name).unwrap_or_default()),
                c_string(&account.name),
                c_string(if target_first { "openssh" } else { "draft" }),
            ],
        ),
        PipedProgram::Sftp { target_first } => {
            let flag = if target_first {
                "--sftp-server-openssh"
            } else {
                "--sftp-server"
            };
            ("/usr/sbin/sshd", vec![c_string("sshd"), c_string(flag)])
        }
    };

    let (read_fd, write_fd) = match io::pipe() {
        Ok(pipe) => pipe,
        Err(e) => {
            let msg = format!("sshd: pipe failed: {:?}\n", e);
            let _ = if sftp {
                session.send_stderr(msg.as_bytes())
            } else {
                session.send_data(msg.as_bytes())
            };
            return Ok(1);
        }
    };

    let (input_read, input_write) = match io::pipe() {
        Ok(pipe) => pipe,
        Err(_) => {
            let _ = io::close(read_fd);
            let _ = io::close(write_fd);
            return Ok(1);
        }
    };
    let (error_read, error_write) = match io::pipe() {
        Ok(pipe) => pipe,
        Err(_) => {
            for fd in [read_fd, write_fd, input_read, input_write] {
                let _ = io::close(fd);
            }
            return Ok(1);
        }
    };
    // Backpressure on command input must not prevent draining its output.
    if io::fcntl_setfl(input_write, io::status_flags::O_NONBLOCK).is_err() {
        for fd in [
            read_fd,
            write_fd,
            error_read,
            error_write,
            input_read,
            input_write,
        ] {
            let _ = io::close(fd);
        }
        return Ok(1);
    }

    match process::fork() {
        Ok(process::ForkResult::Child) => {
            let _ = io::close(session.io().fd());
            let _ = io::close(read_fd);
            let _ = io::close(error_read);
            let _ = io::close(input_write);
            for (fd, stdio) in [(input_read, 0), (write_fd, 1), (error_write, 2)] {
                if io::dup2(fd, Fd::from_raw(stdio)).is_err() {
                    process::exit(1);
                }
                if fd.raw() > 2 {
                    let _ = io::close(fd);
                }
            }

            reset_login_signals();
            // The SFTP worker of a confined session confines itself.
            if !(sftp && confined.is_some()) {
                if let Err(why) = enter_account(account, confined.as_deref()) {
                    bu_sys::eprintln!("sshd: session for '{}' refused: {}", account.name, why);
                    process::exit(1);
                }
            }
            let environment: Vec<Vec<u8>> = start.environment.iter().map(c_string).collect();
            let mut envp: Vec<*const u8> = environment.iter().map(|entry| entry.as_ptr()).collect();
            envp.push(core::ptr::null());
            let path_c = c_string(path);
            let mut argv: Vec<*const u8> = arguments.iter().map(|arg| arg.as_ptr()).collect();
            argv.push(core::ptr::null());
            let _ = process::execve(&path_c, argv.as_ptr(), envp.as_ptr());
            process::exit(127);
        }
        Ok(process::ForkResult::Parent(child_pid)) => {
            let _ = io::close(write_fd);
            let _ = io::close(error_write);
            let _ = io::close(input_read);
            let outputs = [read_fd, error_read];
            exec_shuttle(session, &mut start.pulse, outputs, input_write).map_err(|why| {
                bu_sys::eprintln!("sshd: piped program relay failed: {}", why);
                SshError::Io
            })?;
            wait_for_shell(session, &mut start.pulse, child_pid.raw() as i32)
        }
        Err(e) => {
            let _ = io::close(error_read);
            let _ = io::close(error_write);
            let _ = io::close(input_read);
            let _ = io::close(input_write);
            let _ = io::close(read_fd);
            let _ = io::close(write_fd);
            let msg = format!("sshd: fork failed: {:?}\n", e);
            let _ = if sftp {
                session.send_stderr(msg.as_bytes())
            } else {
                session.send_data(msg.as_bytes())
            };
            Ok(1)
        }
    }
}

/// Program output read per channel packet: up to 32 KiB, still capped by
/// the peer's window and maximum packet size.
const RELAY_CHUNK: usize = 32 * 1024;

/// RFC 4254 section 5.3: input EOF closes only stdin; output keeps flowing.
fn exec_shuttle(
    session: &mut ServerSession,
    pulse: &mut Pulse,
    outputs: [Fd; 2],
    input: Fd,
) -> Result<(), String> {
    use io::poll_events::{POLLERR, POLLHUP, POLLIN, POLLOUT};
    let mut buf = vec![0u8; RELAY_CHUNK];
    let mut pending = Vec::new();
    let mut offset = 0;
    let mut input_open = true;
    let mut output_open = [true; 2];
    let result = (|| {
        loop {
            let capacity = session.send_capacity().min(RELAY_CHUNK);
            // A packet already taken off the socket will not wake poll.
            let buffered = session.io().packet_ready();
            let mut fds = [
                io::PollFd::new(
                    if capacity > 0 && output_open[0] {
                        outputs[0]
                    } else {
                        Fd::from_raw(u64::MAX)
                    },
                    POLLIN,
                ),
                io::PollFd::new(session.io().fd(), POLLIN),
                io::PollFd::new(
                    if input_open {
                        input
                    } else {
                        Fd::from_raw(u64::MAX)
                    },
                    if pending.is_empty() { 0 } else { POLLOUT },
                ),
                io::PollFd::new(
                    if capacity > 0 && output_open[1] {
                        outputs[1]
                    } else {
                        Fd::from_raw(u64::MAX)
                    },
                    POLLIN,
                ),
            ];
            match io::poll(&mut fds, if buffered { 0 } else { 100 }) {
                Err(libbreenix::error::Error::Os(libbreenix::errno::Errno::EINTR)) => continue,
                Err(e) => return Err(format!("poll: {:?}", e)),
                Ok(_) => {}
            }
            if buffered {
                fds[1].revents |= POLLIN;
            }
            let heard = fds[1].revents & POLLIN != 0;
            keep(session, pulse, heard).map_err(|e| format!("keepalive: {:?}", e))?;
            for (index, slot) in [(0, 0), (1, 3)] {
                let capacity = session.send_capacity().min(RELAY_CHUNK);
                if capacity == 0 || fds[slot].revents & (POLLIN | POLLHUP) == 0 {
                    continue;
                }
                match io::read(outputs[index], &mut buf[..capacity]) {
                    Ok(0) => output_open[index] = false,
                    Ok(n) => {
                        let sent = if index == 0 {
                            session.send_data(&buf[..n])
                        } else {
                            session.send_stderr(&buf[..n])
                        };
                        sent.map_err(|e| format!("send output: {:?}", e))?;
                    }
                    Err(e) => return Err(format!("read command output: {:?}", e)),
                }
            }
            if output_open == [false; 2] {
                return Ok(());
            }
            if fds[2].revents & POLLOUT != 0 {
                match io::write(input, &pending[offset..]) {
                    Ok(0) => return Err(String::from("zero-byte stdin write")),
                    Ok(n) => {
                        session
                            .consume_input(n)
                            .map_err(|e| format!("return input credit: {:?}", e))?;
                        offset += n;
                        if offset == pending.len() {
                            pending.clear();
                            offset = 0;
                        }
                    }
                    Err(libbreenix::error::Error::Os(libbreenix::errno::Errno::EAGAIN)) => {}
                    Err(_) => {
                        let _ = io::close(input);
                        input_open = false;
                        session
                            .consume_input(pending.len() - offset)
                            .map_err(|e| format!("discard input: {:?}", e))?;
                        pending.clear();
                        offset = 0;
                    }
                }
            }
            if fds[2].revents & (POLLERR | POLLHUP) != 0 && input_open {
                let _ = io::close(input);
                input_open = false;
                session
                    .consume_input(pending.len() - offset)
                    .map_err(|e| format!("closed input: {:?}", e))?;
                pending.clear();
                offset = 0;
            }
            if fds[1].revents & POLLIN != 0 {
                match session.try_recv_data_uncredited() {
                    Ok(Some(data)) if input_open => {
                        pending.drain(..offset);
                        offset = 0;
                        pending.extend_from_slice(&data);
                    }
                    Ok(Some(data)) => session
                        .consume_input(data.len())
                        .map_err(|e| format!("discard data: {:?}", e))?,
                    Ok(None) => {}
                    Err(SshError::Disconnected) if session.channel_closed() => return Ok(()),
                    Err(e) => return Err(format!("receive channel: {:?}", e)),
                }
            }
            if session.input_eof() && pending.is_empty() && input_open {
                let _ = io::close(input);
                input_open = false;
            }
            if fds[1].revents & (POLLERR | POLLHUP) != 0 {
                return Err(String::from("SSH socket closed before command output EOF"));
            }
        }
    })();
    // Close readers first so a publisher can distinguish an aborted relay
    // from a normal channel EOF, even after receiving the advertised length.
    for fd in outputs {
        let _ = io::close(fd);
    }
    if input_open {
        let _ = io::close(input);
    }
    result
}

fn c_string(value: impl AsRef<[u8]>) -> Vec<u8> {
    let mut bytes: Vec<u8> = value
        .as_ref()
        .iter()
        .map(|byte| if *byte == 0 { b'?' } else { *byte })
        .collect();
    bytes.push(0);
    bytes
}

fn set_pty_size(master: Fd, (cols, rows): (u32, u32)) -> Result<(), Error> {
    termios::set_winsize(
        master,
        &termios::Winsize {
            ws_col: cols.min(u32::from(u16::MAX)) as u16,
            ws_row: rows.min(u32::from(u16::MAX)) as u16,
            ..Default::default()
        },
    )
}

/// Relay a shell's input and output. Return which pipe end we closed and
/// whether the channel is still connected for an exit status.
fn data_shuttle(
    session: &mut ServerSession,
    pulse: &mut Pulse,
    master_fd: Fd,
    input_fd: Fd,
    has_pty: bool,
) -> (bool, bool) {
    use io::poll_events::{POLLERR, POLLHUP, POLLIN, POLLNVAL, POLLOUT, POLLRDHUP};
    let mut input_closed = false;
    let result = (|| {
        let flags = io::fcntl_getfl(input_fd).map_err(|_| SshError::Io)? as i32;
        io::fcntl_setfl(input_fd, flags | io::status_flags::O_NONBLOCK)
            .map_err(|_| SshError::Io)?;
        session.io().start_relay().map_err(|_| SshError::Io)?;
        let ssh_fd = session.io().fd();
        let unused = Fd::from_raw(u64::MAX);
        let mut size = session.pty_size();
        let mut pending = std::collections::VecDeque::new();
        let mut eof_sent = false;
        let mut pending_eof = false;
        let mut output_done = false;
        let mut bytes = vec![0u8; RELAY_CHUNK];

        loop {
            let queue_ready = session.io().relay_can_queue();
            let output_pending = session.io().relay_output_pending();
            if output_done && !output_pending {
                break;
            }
            let capacity = if queue_ready {
                session.send_capacity().min(RELAY_CHUNK)
            } else {
                0
            };
            // A packet already taken off the socket will not wake poll.
            let buffered = queue_ready && !session.channel_closed() && session.io().packet_ready();
            let output = if capacity > 0 && !output_done {
                master_fd
            } else {
                unused
            };
            let input = if !session.channel_closed() && !input_closed && !pending.is_empty() {
                input_fd
            } else {
                unused
            };
            let socket_events = (if queue_ready && !session.channel_closed() {
                POLLIN
            } else {
                POLLRDHUP
            }) | (if output_pending { POLLOUT } else { 0 });
            let mut fds = [
                io::PollFd::new(output, POLLIN),
                io::PollFd::new(ssh_fd, socket_events),
                io::PollFd::new(input, POLLOUT),
            ];
            match io::poll(&mut fds, if buffered { 0 } else { 100 }) {
                Err(Error::Os(Errno::EINTR)) => continue,
                Err(_) => return Err(SshError::Io),
                Ok(_) => {}
            }

            let ssh_events = fds[1].revents | if buffered { POLLIN } else { 0 };
            if ssh_events & (POLLERR | POLLHUP | POLLNVAL | POLLRDHUP) != 0 {
                return Err(SshError::Disconnected);
            }
            // With a full queue only the acknowledged output shows a client.
            let life = if queue_ready { POLLIN } else { POLLOUT };
            keep(session, pulse, ssh_events & life != 0)?;
            if ssh_events & POLLOUT != 0 {
                session.io().flush_relay().map_err(|_| SshError::Io)?;
            }
            let mut new_input = false;
            if ssh_events & POLLIN != 0 {
                match session.try_recv_data_uncredited() {
                    Ok(Some(data)) if input_closed => session.consume_input(data.len())?,
                    Ok(Some(data)) if !data.is_empty() => {
                        pending.extend(data);
                        new_input = true;
                    }
                    Ok(_) => {}
                    Err(SshError::Disconnected) if session.channel_closed() => {
                        output_done = true;
                        continue;
                    }
                    Err(error) => return Err(error),
                }
                if has_pty && session.pty_size() != size {
                    size = session.pty_size();
                    set_pty_size(master_fd, size).map_err(|_| SshError::Io)?;
                }
            }
            if session.input_eof() && !eof_sent && !input_closed {
                if has_pty {
                    // Deliver the PTY's existing end-of-input convention
                    // behind any channel data already accepted.
                    pending.push_back(4);
                    pending_eof = true;
                    new_input = true;
                    eof_sent = true;
                } else if pending.is_empty() {
                    let _ = io::close(input_fd);
                    input_closed = true;
                    eof_sent = true;
                }
            }

            if new_input || fds[2].revents & (POLLOUT | POLLERR | POLLHUP) != 0 {
                match io::write(input_fd, pending.as_slices().0) {
                    Ok(0) => return Err(SshError::Io),
                    Ok(n) => {
                        pending.drain(..n);
                        let local_eof = pending_eof && pending.is_empty();
                        session.consume_input(n - usize::from(local_eof))?;
                        pending_eof &= !local_eof;
                    }
                    Err(Error::Os(Errno::EAGAIN | Errno::EINTR)) => {}
                    // A PTY master EIO means the slave went away. Keep
                    // draining its last output below.
                    Err(Error::Os(Errno::EIO)) if has_pty => {
                        session.consume_input(pending.len() - usize::from(pending_eof))?;
                        pending.clear();
                        input_closed = true;
                    }
                    Err(_) if !has_pty => {
                        let _ = io::close(input_fd);
                        input_closed = true;
                        session.consume_input(pending.len())?;
                        pending.clear();
                    }
                    Err(_) => return Err(SshError::Io),
                }
            }

            if fds[0].revents & POLLIN != 0 {
                match io::read(master_fd, &mut bytes[..capacity]) {
                    Ok(0) | Err(Error::Os(Errno::EIO)) => output_done = true,
                    Ok(n) => session.send_data(&bytes[..n])?,
                    Err(Error::Os(Errno::EAGAIN | Errno::EINTR)) => {}
                    Err(_) => return Err(SshError::Io),
                }
            } else if fds[0].revents & POLLHUP != 0 {
                output_done = true;
            } else if fds[0].revents & (POLLERR | POLLNVAL) != 0 {
                return Err(SshError::Io);
            }
        }
        session.io().finish_relay().map_err(|_| SshError::Io)
    })();
    if result.is_err() && session.io().relay_output_pending() {
        // An explicit channel CLOSE can have queued an acknowledgment.
        let _ = session.io().flush_relay();
    }
    (input_closed, result.is_ok())
}

/// A shell can close its terminal descriptors before it exits. Keep
/// answering connection requests while waiting for its status.
fn wait_for_shell(
    session: &mut ServerSession,
    pulse: &mut Pulse,
    pid: i32,
) -> Result<i32, SshError> {
    use io::poll_events::{POLLERR, POLLHUP, POLLIN, POLLNVAL, POLLOUT, POLLRDHUP};
    session.io().start_relay().map_err(|_| SshError::Io)?;
    let mut status = 0;
    let mut exit = None;
    loop {
        if exit.is_none() {
            match process::waitpid(pid, &mut status, process::WNOHANG) {
                Ok(child) if child.raw() != 0 => {
                    exit = Some(if process::wifexited(status) {
                        process::wexitstatus(status)
                    } else if process::wifsignaled(status) {
                        128 + process::wtermsig(status)
                    } else {
                        1
                    });
                }
                Ok(_) | Err(Error::Os(Errno::EINTR)) => {}
                Err(_) => return Err(SshError::Io),
            }
        }
        let pending = session.io().relay_output_pending();
        let closed = session.channel_closed();
        if !pending && (exit.is_some() || closed) {
            session.io().finish_relay().map_err(|_| SshError::Io)?;
            if let Some(status) = exit {
                return Ok(status);
            }
            // The peer abandoned this channel. The unreaped PID still refers
            // to this channel's own child. Release it before accepting another.
            let _ = signal::kill(pid, signal::SIGKILL);
            loop {
                match process::waitpid(pid, &mut status, 0) {
                    Err(Error::Os(Errno::EINTR)) => continue,
                    Err(_) => return Err(SshError::Io),
                    Ok(_) => return Ok(1),
                }
            }
        }
        let readable = !closed && session.io().relay_can_queue();
        let buffered = readable && session.io().packet_ready();
        let events =
            (if readable { POLLIN } else { POLLRDHUP }) | (if pending { POLLOUT } else { 0 });
        let mut fds = [io::PollFd::new(session.io().fd(), events)];
        match io::poll(&mut fds, if buffered { 0 } else { 100 }) {
            Err(Error::Os(Errno::EINTR)) => continue,
            Err(_) => return Err(SshError::Io),
            Ok(_) => {}
        }
        let events = fds[0].revents | if buffered { POLLIN } else { 0 };
        if events & (POLLERR | POLLHUP | POLLNVAL | POLLRDHUP) != 0 {
            return Err(SshError::Disconnected);
        }
        let life = if readable { POLLIN } else { POLLOUT };
        keep(session, pulse, events & life != 0)?;
        if events & POLLOUT != 0 {
            session.io().flush_relay().map_err(|_| SshError::Io)?;
        }
        if events & POLLIN != 0 {
            match session.try_recv_data_uncredited() {
                Ok(Some(data)) => session.consume_input(data.len())?,
                Ok(None) => {}
                Err(SshError::Disconnected) if session.channel_closed() => {}
                Err(error) => return Err(error),
            }
        }
    }
}
