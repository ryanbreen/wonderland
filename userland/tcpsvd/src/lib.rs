//! tcpsvd and udpsvd: run a program for each connection, or for each peer
//! that sends a datagram. Written from tcpsvd(8), udpsvd(8), and the help of
//! the capture image's BusyBox, run as a black box.
#![forbid(unsafe_code)]
mod names;

use bu_diag::{file_error, Diagnostics};
use bu_opt::{Arg, Parsed, Spec};
use bu_service::server;
use std::{
    collections::HashMap,
    ffi::{OsStr, OsString},
    fmt::Display,
    io::{self, Write},
    net::{IpAddr, SocketAddr, TcpListener},
    os::{
        fd::OwnedFd,
        unix::{ffi::OsStrExt, process::ExitStatusExt},
    },
    process::{Child, Command, ExitCode},
    sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError},
    time::Duration,
};

const HELP: &str = "  -c N           run at most N programs at a time (30)
  -u USER[:GRP]  change to this user and group after the port is bound
  -h             look up host names for the environment and the log
  -l NAME        take NAME as the local host name
  -E             leave the environment as it is
  -v             log each program to standard error
";
const TCP_HELP: &str = "  -C N[:MSG]     serve at most N connections from one address, and send the
                 others MSG
  -b N           accepted; the system chooses the backlog
";
const TABLE: &[Spec] = &[
    Spec::short_value("limit", 'c'),
    Spec::short_value("user", 'u'),
    Spec::short_only("lookup", 'h'),
    Spec::short_value("local-name", 'l'),
    Spec::short_only("plain", 'E'),
    Spec::short_only("verbose", 'v'),
    Spec::new("help", None, Arg::Flag),
    Spec::new("version", None, Arg::Flag),
    // Only tcpsvd has the last two.
    Spec::short_value("per-host", 'C'),
    Spec::short_value("backlog", 'b'),
];

struct Server {
    name: &'static str,
    /// The protocol's name, which also starts the variables' names.
    protocol: &'static str,
    program: Vec<OsString>,
    environment: bool,
    lookup: bool,
    verbose: bool,
    local_name: Option<OsString>,
    limit: usize,
    per_host: Option<(usize, Vec<u8>)>,
    /// How many programs run for each address.
    active: Mutex<HashMap<IpAddr, usize>>,
    ended: Condvar,
}

/// One client: its socket, and both ends' addresses.
struct Client {
    socket: OwnedFd,
    local: SocketAddr,
    peer: SocketAddr,
    /// How many programs run for this address, with this one.
    count: usize,
}

impl Server {
    fn say(&self, text: impl Display) {
        let _ = io::stderr().write_all(format!("{}: {text}\n", self.name).as_bytes());
    }
    fn log(&self, text: impl Display) {
        if self.verbose {
            self.say(text);
        }
    }

    fn active(&self) -> MutexGuard<'_, HashMap<IpAddr, usize>> {
        self.active.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn log_status(&self, active: &HashMap<IpAddr, usize>) {
        if self.limit > 1 {
            let count: usize = active.values().sum();
            self.log(format_args!("status {count}/{}", self.limit));
        }
    }

    /// Wait until another program may start.
    fn wait_for_room(&self) {
        let mut active = self.active();
        while active.values().sum::<usize>() >= self.limit {
            active = self
                .ended
                .wait(active)
                .unwrap_or_else(PoisonError::into_inner);
        }
    }

    /// Count a peer in, unless its address already has all it may have.
    fn enter(&self, peer: IpAddr) -> Option<usize> {
        let mut active = self.active();
        let count = active.get(&peer).map_or(1, |n| n + 1);
        if let Some((most, _)) = &self.per_host {
            self.log(format_args!("concurrency {peer} {count}/{most}"));
            if count > *most {
                return None;
            }
        }
        active.insert(peer, count);
        Some(count)
    }

    fn leave(&self, peer: IpAddr) {
        let mut active = self.active();
        if let Some(count) = active.get_mut(&peer) {
            *count -= 1;
            if *count == 0 {
                active.remove(&peer);
            }
        }
        self.log_status(&active);
        self.ended.notify_all();
    }

    /// Start the program with the socket as its input and output.
    fn start(&self, client: Client) -> io::Result<Child> {
        let Client {
            socket,
            local,
            peer,
            count,
        } = client;
        let mut cmd = Command::new(&self.program[0]);
        cmd.args(&self.program[1..]);
        // The look-ups may take a while. Only this client waits for them.
        let hosts = self.lookup.then(|| {
            let name = self.local_name.clone();
            [
                name.or_else(|| names::host(local.ip())),
                names::host(peer.ip()),
            ]
        });
        let hosts = hosts.unwrap_or_default();
        if self.environment {
            let mut set = |name: &str, value: Option<OsString>| {
                let name = format!("{}{name}", self.protocol);
                match value {
                    Some(value) => cmd.env(name, value),
                    // Nothing from the server's own caller may pass as ours.
                    None => cmd.env_remove(name),
                };
            };
            let [local_host, peer_host] = hosts.clone();
            set("LOCALADDR", Some(local.to_string().into()));
            set("REMOTEADDR", Some(peer.to_string().into()));
            set("LOCALHOST", local_host);
            set("REMOTEHOST", peer_host);
            let count = self.per_host.is_some().then(|| count.to_string().into());
            set("CONCURRENCY", count);
            cmd.env("PROTO", self.protocol);
        }
        let child = cmd
            .stdin(socket.try_clone()?)
            .stdout(socket)
            .spawn()
            .map_err(|e| {
                let program = self.program[0].display();
                io::Error::other(format!("can't execute '{program}': {}", file_error(&e)))
            })?;
        let mut line = format!("start {} {local}-{peer}", child.id());
        if self.lookup {
            let [local, peer] = hosts.map(|name| name.unwrap_or_default());
            line += &format!(" ({}-{})", local.display(), peer.display());
        }
        self.log(line);
        self.log_status(&self.active());
        Ok(child)
    }

    /// Run the program for one client, in a thread of its own.
    fn serve(self: &Arc<Self>, client: Client) {
        let peer = client.peer.ip();
        let server = Arc::clone(self);
        let started = std::thread::Builder::new().spawn(move || {
            let ended = server.start(client).and_then(|mut child| {
                let status = child.wait()?;
                let id = child.id();
                match (status.code(), status.signal()) {
                    (Some(code), _) => server.log(format_args!("end {id} exit {code}")),
                    (_, signal) => {
                        let signal = signal.unwrap_or_default();
                        server.log(format_args!("end {id} signal {signal}"));
                    }
                }
                Ok(())
            });
            if let Err(e) = ended {
                server.say(e);
            }
            server.leave(peer);
        });
        if let Err(e) = started {
            self.say(file_error(&e));
            self.leave(peer);
        }
    }

    fn announce(&self, local: SocketAddr, user: Option<[u32; 2]>) {
        let user = user.map_or(String::new(), |[uid, gid]| {
            format!(", uid {uid}, gid {gid}")
        });
        self.log(format_args!("listening on {local}, starting{user}"));
    }

    /// A failed accept or receive. Most pass, such as a client that has gone
    /// or a full descriptor table, so go on, but not at full speed.
    fn trouble(&self, what: &str, error: &io::Error) {
        if error.kind() != io::ErrorKind::Interrupted {
            self.say(format_args!("{what}: {}", file_error(error)));
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    fn tcp(self: Arc<Self>, addr: SocketAddr, user: Option<&OsStr>) -> Result<(), String> {
        let listener = TcpListener::bind(addr).map_err(server::bound)?;
        let local = listener.local_addr().map_err(|e| file_error(&e))?;
        self.announce(local, become_user(user)?);
        loop {
            self.wait_for_room();
            let (mut stream, peer) = match listener.accept() {
                Ok(found) => found,
                Err(e) => {
                    self.trouble("accept", &e);
                    continue;
                }
            };
            let Some(count) = self.enter(peer.ip()) else {
                let text = self.per_host.as_ref().map_or(&[][..], |(_, text)| text);
                // A client that doesn't read may not hold the others up.
                let _ = stream.set_nonblocking(true);
                let _ = stream.write_all(text);
                continue;
            };
            let local = stream.local_addr().unwrap_or(local);
            self.serve(Client {
                socket: stream.into(),
                local,
                peer,
                count,
            });
        }
    }

    fn udp(self: Arc<Self>, addr: SocketAddr, user: Option<&OsStr>) -> Result<(), String> {
        use bu_sys::udp::shared;
        let mut socket = shared(addr).map_err(server::bound)?;
        let addr = socket.local_addr().map_err(server::bound)?;
        self.announce(addr, become_user(user)?);
        loop {
            self.wait_for_room();
            // The program reads this datagram itself, so leave it there.
            let peer = match socket.peek_from(&mut [0]) {
                Ok((_, peer)) => peer,
                Err(e) => {
                    self.trouble("receive", &e);
                    continue;
                }
            };
            // The next socket takes everybody else's datagrams as soon as
            // this one is the peer's.
            let next = shared(addr).map_err(server::bound)?;
            if let Err(e) = socket.connect(peer) {
                self.trouble("connect", &e);
                socket = next;
                continue;
            }
            let client = std::mem::replace(&mut socket, next);
            let local = client.local_addr().unwrap_or(addr);
            if let Some(count) = self.enter(peer.ip()) {
                self.serve(Client {
                    socket: client.into(),
                    local,
                    peer,
                    count,
                });
            }
        }
    }
}

/// Change to the user, or fail. Nothing runs as root by mistake.
fn become_user(user: Option<&OsStr>) -> Result<Option<[u32; 2]>, String> {
    let Some(spec) = user else {
        return Ok(None);
    };
    let identity = server::identity(spec)?;
    identity.assume().map_err(|e| {
        format!(
            "can't change to user {}: {}",
            spec.display(),
            file_error(&e)
        )
    })?;
    Ok(Some([identity.uid, identity.gid]))
}

/// `N[:MSG]`.
fn per_host(text: &OsStr) -> Option<(usize, Vec<u8>)> {
    let bytes = text.as_bytes();
    let (n, message) = match bytes.iter().position(|&b| b == b':') {
        Some(at) => (&bytes[..at], &bytes[at + 1..]),
        None => (bytes, &[][..]),
    };
    let n = bu_service::number(OsStr::from_bytes(n)).filter(|&n| n != 0)?;
    Some((usize::try_from(n).ok()?, message.to_vec()))
}

enum Failure {
    Use(OsString),
    Run(String),
}

fn run(name: &'static str, parsed: &Parsed) -> Result<(), Failure> {
    let has = |key| parsed.options.iter().any(|o| o.name == key);
    let value = |key| {
        let last = parsed.options.iter().rev().find(|o| o.name == key);
        last.and_then(|o| o.value)
    };
    let udp = name == "udpsvd";
    let [host, port, program @ ..] = parsed.operands.as_slice() else {
        return Err(Failure::Use("missing operand".into()));
    };
    if program.is_empty() {
        return Err(Failure::Use("missing program".into()));
    }
    let limit = |key, default| match value(key) {
        Some(text) => server::number(text, 1..=i32::MAX as u64).map_err(Failure::Run),
        None => Ok(default),
    };
    limit("backlog", 20)?;
    let per_host = match value("per-host") {
        Some(text) => match per_host(text) {
            Some(found) => Some(found),
            None => {
                return Err(Failure::Use(
                    format!("invalid limit '{}'", text.display()).into(),
                ))
            }
        },
        None => None,
    };
    let protocol: &[u8] = if udp { b"udp" } else { b"tcp" };
    let number = bu_inet::service(port.as_bytes(), protocol)
        .map_err(|_| Failure::Run(format!("bad port '{}'", port.display())))?;
    let addr = server::address(host, number).map_err(Failure::Run)?;
    let user = value("user");
    // A wrong name is an error before the port is taken.
    user.map(server::identity)
        .transpose()
        .map_err(Failure::Run)?;
    let server = Arc::new(Server {
        name,
        protocol: if udp { "UDP" } else { "TCP" },
        program: program.iter().map(|&word| word.to_owned()).collect(),
        environment: !has("plain"),
        lookup: has("lookup"),
        verbose: has("verbose"),
        local_name: value("local-name").map(OsStr::to_owned),
        limit: limit("limit", 30)? as usize,
        per_host,
        active: Mutex::default(),
        ended: Condvar::new(),
    });
    match udp {
        true => server.udp(addr, user),
        false => server.tcp(addr, user),
    }
    .map_err(Failure::Run)
}

pub fn run_with_args(
    name: &'static str,
    version: &'static str,
    argv: impl Iterator<Item = OsString>,
) -> ExitCode {
    let diag = Diagnostics(name);
    let args: Vec<_> = argv.skip(1).collect();
    let udp = name == "udpsvd";
    let table = if udp {
        &TABLE[..TABLE.len() - 2]
    } else {
        TABLE
    };
    let parsed = match bu_opt::parse_native(table, &args, true, |_| false) {
        Ok(parsed) => parsed,
        Err(e) => return diag.usage_os(&e, 1),
    };
    for option in &parsed.options {
        match option.name {
            "help" => {
                let what = match udp {
                    true => "Run PROGRAM for each peer that sends a datagram to HOST:PORT.",
                    false => "Run PROGRAM for each connection to HOST:PORT.",
                };
                let more = if udp { "" } else { TCP_HELP };
                let usage = "[OPTION]... HOST PORT PROGRAM [ARG]...";
                let text = format!(
                    "Usage: {name} {usage}\n{what}\n\
                     The socket is its standard input and output. A HOST of 0 is every local address.\n{HELP}{more}"
                );
                return diag.help(&text, 0);
            }
            "version" => return diag.version(version, 0),
            _ => (),
        }
    }
    match run(name, &parsed) {
        Ok(()) => ExitCode::SUCCESS,
        Err(Failure::Use(message)) => diag.usage_os(&message, 1),
        Err(Failure::Run(message)) => diag.error(message, 1),
    }
}

pub fn main(argv: impl Iterator<Item = OsString>) -> ExitCode {
    run_with_args("tcpsvd", env!("CARGO_PKG_VERSION"), argv)
}
