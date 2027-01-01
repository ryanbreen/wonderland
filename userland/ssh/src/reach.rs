//! The way to the host: a connection over TCP, or a program that carries the data.
use crate::{
    config::{shell, tokens, Settings},
    log,
    options::{Exit, Plan},
    place::Target,
};
use bu_inet::{Family, HEAD_START};
use bu_ssh::{config::shown, traffic, Line};
use bu_sys::{
    accounts::session::{wait_ready, Ready},
    passing::receive_file,
    signal::{self, SIGHUP},
    socket::{self, Kind, Setting},
};
use std::{
    io,
    net::{IpAddr, SocketAddr, TcpStream},
    os::{
        fd::{AsFd, OwnedFd},
        unix::net::UnixStream,
    },
    process::{Child, Command, Stdio},
    str::FromStr,
    thread::sleep,
    time::{Duration, Instant},
};

/// What leads to the host.
pub struct Reached {
    pub line: Line,
    pub from: Peer,
}
/// The other end, as messages name it.
pub struct Peer {
    /// Nothing with a program in between.
    pub address: Option<SocketAddr>,
    /// The program, which ends with this.
    carrier: Option<Child>,
}
impl Peer {
    /// One that nothing is known about.
    pub fn unknown() -> Self {
        Self {
            address: None,
            carrier: None,
        }
    }
    /// `ADDRESS port NUMBER`.
    pub fn name(&self) -> String {
        match self.address {
            Some(address) => format!("{} port {}", address.ip(), address.port()),
            None => "UNKNOWN port 65535".into(),
        }
    }
    /// The program belongs to another process of ours.
    pub fn forget(&mut self) {
        self.carrier = None;
    }
}
impl Drop for Peer {
    fn drop(&mut self) {
        if let Some(mut child) = self.carrier.take() {
            if child.try_wait().is_ok_and(|ended| ended.is_none()) {
                let _ = signal::kill(child.id() as i32, SIGHUP);
                let _ = child.wait();
            }
        }
    }
}

pub fn family(settings: &Settings) -> Family {
    match settings.word("addressfamily") {
        b"inet" => Family::V4,
        b"inet6" => Family::V6,
        _ => Family::Any,
    }
}
fn error_text(error: &io::Error) -> String {
    match error.kind() {
        io::ErrorKind::TimedOut => "Connection timed out".into(),
        _ => bu_diag::file_error(error).to_string(),
    }
}
fn fail(text: &str) -> Exit {
    log::error(text);
    Exit(255)
}

/// Connect as the settings say.
pub fn connect(plan: &Plan) -> Result<Reached, Exit> {
    let settings = &plan.settings;
    let limit = match settings.word("connecttimeout") {
        b"none" | b"0" => None,
        _ => Some(Duration::from_secs(
            settings.number("connecttimeout").into(),
        )),
    };
    let jumps = settings.some("proxyjump");
    let jumps = jumps.map(|jumps| hosts_before(plan, jumps));
    let command = if let Some(jumps) = jumps {
        jumps.map(|jumps| jump(plan, jumps)).transpose()?
    } else if let Some(text) = settings.some("proxycommand") {
        let all = tokens(settings, &plan.facts).only(b"hnpr");
        let text = all.expand(text, false);
        let text = text.map_err(|why| fail(&format!("ProxyCommand: {why}")))?;
        log::debug(&format!("Executing proxy command: exec {}", shown(&text)));
        Some(shell(&[b"exec ", &text[..]].concat()))
    } else {
        None
    };
    let line = |socket: OwnedFd| {
        let end = limit.map(|limit| Instant::now() + limit);
        Line::new(socket, end).map_err(|error| fail(&format!("ssh: {}", error_text(&error))))
    };
    if let Some(mut command) = command {
        let deep = std::env::var(DEEP).ok();
        let deep = deep.and_then(|deep| u32::from_str(&deep).ok()).unwrap_or(0);
        if deep >= MOST {
            return Err(fail(&format!(
                "ssh: more than {MOST} hosts in between: a ProxyJump or a ProxyCommand leads back \
                 to its own host"
            )));
        }
        command.env(DEEP, (deep + 1).to_string());
        if jumps.is_none() && settings.yes("proxyusefdpass") {
            let socket = handed(command, limit);
            let socket = socket.map_err(|error| {
                let why = error_text(&error);
                fail(&format!(
                    "ssh: the ProxyCommand handed over no connection: {why}"
                ))
            })?;
            return Ok(Reached {
                line: line(socket)?,
                from: Peer {
                    address: None,
                    carrier: None,
                },
            });
        }
        let (socket, child) =
            carried(command).map_err(|error| fail(&format!("ssh: {}", error_text(&error))))?;
        return Ok(Reached {
            line: line(socket)?,
            from: Peer {
                address: None,
                carrier: Some(child),
            },
        });
    }
    let (socket, address) = tcp(plan, limit)?;
    Ok(Reached {
        line: line(socket)?,
        from: Peer {
            address: Some(address),
            carrier: None,
        },
    })
}

/// How many programs of ours stand between the first one and this, each of them on the way to
/// another host, and how many there can be. A circle of hosts would start them without an end.
const DEEP: &str = "WONDERLAND_SSH_DEPTH";
const MOST: u32 = 32;

/// Those of the hosts in between that this host needs. One of a block for all hosts can be the
/// one that this ssh connects to, for another ssh or for the user, and has only those before it
/// in its way. What the command line has stays as it is.
pub fn hosts_before<'a>(plan: &Plan, jumps: &'a [u8]) -> Option<&'a [u8]> {
    let mut start = 0;
    for one in jumps.split(|b| *b == b',').filter(|_| !plan.led) {
        let target = Target::read(one, true).unwrap_or_default();
        let port = target.port.map(|port| port.to_string());
        let same = target.host.eq_ignore_ascii_case(&plan.facts.host)
            && port.is_none_or(|port| port == plan.settings.text("port"));
        if same {
            return (start > 0).then(|| &jumps[..start - 1]);
        }
        start += one.len() + 1;
    }
    Some(jumps)
}
/// Start a program whose input and output lead to the host.
fn carried(mut command: Command) -> io::Result<(OwnedFd, Child)> {
    let (own, other) = UnixStream::pair()?;
    let other = OwnedFd::from(other);
    command.stdin(other.try_clone()?).stdout(other);
    let child = command.stderr(Stdio::inherit()).spawn()?;
    Ok((own.into(), child))
}
/// Start a program that makes the connection to the host, hands it over by its output, and ends.
fn handed(mut command: Command, limit: Option<Duration>) -> io::Result<OwnedFd> {
    let (own, other) = UnixStream::pair()?;
    own.set_read_timeout(limit)?;
    command
        .stdin(Stdio::null())
        .stdout(OwnedFd::from(other))
        .stderr(Stdio::inherit());
    let mut child = command.spawn()?;
    // The other end is the program's alone, so that its end is the end of the wait.
    drop(command);
    let came = loop {
        match receive_file(&own, &mut [0]) {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            done => break done,
        }
    };
    if let Ok((_, Some(socket))) = came {
        // It has nothing more to do, and nobody waits for its end.
        return Ok(socket.into());
    }
    // It can be at work still.
    let _ = child.kill();
    child.wait()?;
    came.and_then(|_| Err(io::ErrorKind::UnexpectedEof.into()))
}
/// This program again, for the last of the hosts in between. It reaches that one through those
/// before it.
fn jump(plan: &Plan, jumps: &[u8]) -> Result<Command, Exit> {
    let bad = || fail("ssh: ProxyJump: the hosts cannot be read");
    let mut before = None;
    let mut last = jumps;
    if !jumps.starts_with(b"ssh://") || jumps.contains(&b',') {
        if let Some(at) = jumps.iter().rposition(|b| *b == b',') {
            (before, last) = (Some(&jumps[..at]), &jumps[at + 1..]);
        }
    }
    let target = Target::read(last, true).ok_or_else(bad)?;
    let mut command = bu_sys::again("ssh")
        .map_err(|error| fail(&format!("ssh: own program: {}", error_text(&error))))?;
    if let Some(user) = &target.user {
        command.arg("-l").arg(bu_sys::os_str(user));
    }
    if let Some(port) = target.port {
        command.arg("-p").arg(port.to_string());
    }
    if let Some(before) = before {
        command.arg("-J").arg(bu_sys::os_str(before));
    }
    command.args(&plan.handed);
    let host = shown(plan.settings.word("hostname"));
    let port = plan.settings.text("port").into_owned();
    command.arg("-W").arg(format!("[{host}]:{port}"));
    command.arg("--").arg(bu_sys::os_str(&target.host));
    log::debug(&format!("Setting implicit ProxyCommand: {command:?}"));
    Ok(command)
}

fn tcp(plan: &Plan, limit: Option<Duration>) -> Result<(OwnedFd, SocketAddr), Exit> {
    let settings = &plan.settings;
    let host = settings.word("hostname");
    let port = settings.number("port") as u16;
    let name = shown(host);
    let found = match &settings.addresses {
        Some(found) => {
            let mut found = found.clone();
            found.iter_mut().for_each(|address| address.set_port(port));
            found
        }
        None => bu_inet::endpoints_of(host, port, family(settings)).map_err(|error| {
            let why = bu_inet::lookup_reason(&error);
            fail(&format!("ssh: Could not resolve hostname {name}: {why}"))
        })?,
    };
    // The next address starts while one that says nothing still has its time.
    let found = family(settings).order(&found);
    // The second look at the files can ask for the other kind.
    let mut last = String::from(match found.is_empty() {
        true => "Address family not supported by protocol",
        false => "failure",
    });
    for attempt in 0..settings.number("connectionattempts") {
        if attempt > 0 {
            sleep(Duration::from_secs(1));
            log::debug("Trying again...");
        }
        match race(plan, &found, limit) {
            Ok((socket, address)) => {
                log::debug("Connection established.");
                let alive = i32::from(settings.yes("tcpkeepalive"));
                let _ = socket::set(socket.as_fd(), Setting::KeepAlive, alive);
                let _ = socket::set(socket.as_fd(), Setting::NoDelay, 1);
                return Ok((socket, address));
            }
            Err(error) => last = error.map_or(last, |error| error_text(&error)),
        }
    }
    let line = format!("ssh: connect to host {name} port {port}: {last}");
    Err(fail(&line))
}
/// The first connection that is there. An address gets a head start before the next one, or less
/// when it fails. This waits without a thread, because -f has this process go on as a copy of
/// itself, and a copy has no other threads. There is no error if no address had a socket.
fn race(
    plan: &Plan,
    addresses: &[SocketAddr],
    limit: Option<Duration>,
) -> Result<(OwnedFd, SocketAddr), Option<io::Error>> {
    let name = shown(plan.settings.word("hostname"));
    let end = limit.map(|limit| Instant::now() + limit);
    let mut last = None;
    let mut failed = |address: SocketAddr, error: io::Error| {
        let (ip, port) = (address.ip(), address.port());
        let why = error_text(&error);
        log::debug(&format!("connect to address {ip} port {port}: {why}"));
        last = Some(error);
    };
    let mut waiting: Vec<(OwnedFd, SocketAddr)> = Vec::new();
    let mut addresses = addresses.iter().copied().peekable();
    loop {
        if let Some(address) = addresses.next() {
            let (ip, port) = (address.ip(), address.port());
            log::debug(&format!("Connecting to {name} [{ip}] port {port}."));
            if let Some(socket) = bound(plan, address) {
                let begun = bu_sys::nonblocking(socket.as_fd())
                    .and_then(|()| socket::begin_remote(socket.as_fd(), address));
                match begun {
                    Ok(true) => return Ok((socket, address)),
                    Ok(false) => waiting.push((socket, address)),
                    Err(error) => failed(address, error),
                }
            }
        }
        let more = addresses.peek().is_some();
        let next = more.then(|| Instant::now() + HEAD_START);
        // Until the next address has its turn.
        while !waiting.is_empty() {
            let now = Instant::now();
            if end.is_some_and(|end| end <= now) {
                return Err(Some(io::ErrorKind::TimedOut.into()));
            }
            if next.is_some_and(|next| next <= now) {
                break;
            }
            let until = [end, next].into_iter().flatten().min();
            let ends = waiting
                .iter()
                .map(|(fd, _)| Ready::new(fd.as_fd(), false, true));
            let mut ends: Vec<_> = ends.collect();
            match wait_ready(&mut ends, until.map(|until| until - now)) {
                Err(error) if error.kind() != io::ErrorKind::Interrupted => {
                    return Err(Some(error));
                }
                Err(_) | Ok(0) => continue,
                Ok(_) => {}
            }
            let Some(at) = ends.iter().position(|one| one.ready) else {
                continue;
            };
            let (socket, address) = waiting.remove(at);
            let stream = TcpStream::from(socket);
            match stream.take_error() {
                Ok(None) => return Ok((stream.into(), address)),
                Ok(Some(error)) | Err(error) => failed(address, error),
            }
            // One that fails has no use for its head start.
            break;
        }
        if waiting.is_empty() && !more {
            return Err(last);
        }
    }
}
/// A socket for this address, with the address of -b or of the interface of -B at this end.
fn bound(plan: &Plan, to: SocketAddr) -> Option<OwnedFd> {
    let settings = &plan.settings;
    let made = socket::create(to, Kind::Stream);
    let made = made.map_err(|error| log::error(&format!("socket: {}", error_text(&error))));
    let socket = made.ok()?;
    let from = if let Some(name) = settings.some("bindaddress") {
        let family = if to.is_ipv4() { Family::V4 } else { Family::V6 };
        match bu_inet::endpoints_of(name, 0, family) {
            Ok(found) => found.first().copied(),
            Err(error) => {
                let why = bu_inet::lookup_reason(&error);
                log::error(&format!("getaddrinfo: {}: {why}", shown(name)));
                return None;
            }
        }
    } else if let Some(name) = settings.some("bindinterface") {
        let found = address_of(name, to.ip());
        if found.is_none() {
            log::error(&format!(
                "getifaddrs: {}: no suitable addresses",
                shown(name)
            ));
            return None;
        }
        found.map(|ip| SocketAddr::new(ip, 0))
    } else {
        None
    };
    if let Some(from) = from {
        if let Err(error) = socket::set_local(socket.as_fd(), from) {
            log::error(&format!("bind {}: {}", from.ip(), error_text(&error)));
            return None;
        }
    }
    Some(socket)
}
/// An address of the interface that can reach the other one. One that is good for a single link
/// only does for a host on such a link.
fn address_of(name: &[u8], to: IpAddr) -> Option<IpAddr> {
    let near = |ip: IpAddr| matches!(ip, IpAddr::V6(ip) if ip.is_unicast_link_local());
    let all = bu_sys::network_interfaces().unwrap_or_default();
    let own = all.into_iter().filter(|one| {
        one.up && one.name.as_encoded_bytes() == name && one.address.is_ipv4() == to.is_ipv4()
    });
    let mut own = own.map(|one| one.address);
    own.find(|ip| near(*ip) == near(to))
}

/// Mark the packets with their kind of traffic, for the network. That is the first value of IPQoS
/// for a session with a terminal, and else the second.
pub fn mark(plan: &Plan, line: &Line, address: Option<SocketAddr>) {
    let Some(address) = address else { return };
    let text = plan.settings.text("ipqos").into_owned();
    let mut kinds = text.split(' ');
    let kind = match plan.terminal {
        true => kinds.next(),
        false => kinds.nth(1),
    };
    traffic::mark(line.as_fd(), address.ip(), kind.unwrap_or("none"));
}
