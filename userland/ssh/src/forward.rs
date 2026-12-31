//! Places at this end of forwarded connections: sockets that listen here, connections from here,
//! and SOCKS, by which a program says itself where it wants to go.
use crate::{
    config::Settings,
    log,
    options::Plan,
    place::{Forward, Place, Way},
    reach::family,
};
use bu_ssh::{
    config::shown,
    wire::{Fields, Put},
    Agent, Bond,
};
use bu_sys::{
    accounts::session::{wait_ready, Ready},
    socket::{self, Kind, Setting},
};
use std::{
    fs, io,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream},
    os::{
        fd::{AsFd, BorrowedFd, OwnedFd},
        unix::{
            fs::FileTypeExt,
            net::{UnixListener, UnixStream},
        },
    },
    path::Path,
    time::Duration,
};

/// The kinds of channels (RFC 4254 section 7, and what OpenSSH has for sockets with a path).
pub const TO_TCP: &str = "direct-tcpip";
pub const TO_UNIX: &str = "direct-streamlocal@openssh.com";
pub const FROM_TCP: &str = "forwarded-tcpip";
pub const FROM_UNIX: &str = "forwarded-streamlocal@openssh.com";
pub const TO_AGENT: &str = "auth-agent@openssh.com";

fn error_text(error: &io::Error) -> String {
    bu_diag::file_error(error).to_string()
}

/// What the settings allow a forwarding, as far as they reach it. One that another process wants
/// from a master gets no more than the settings of either allow.
#[derive(Clone, Debug, PartialEq)]
pub struct Terms {
    /// GatewayPorts: a port without an address is for everybody.
    gateway: bool,
    /// StreamLocalBindMask and StreamLocalBindUnlink, for a path.
    mask: u32,
    unlink: bool,
    /// Each PermitRemoteOpen that says where programs of the far side can go by SOCKS. `any` is
    /// the same as none at all.
    open: Vec<Vec<Vec<u8>>>,
}
impl Terms {
    pub fn of(settings: &Settings, one: &Forward) -> Self {
        let here = one.way != Way::Remote;
        let path = here && matches!(one.from, Place::Path(_));
        let mask = u32::from_str_radix(&settings.text("streamlocalbindmask"), 8);
        let open = settings.all("permitremoteopen");
        let limited = !open.is_empty() && !open.iter().any(|one| one == b"any");
        let asks = !here && one.to.is_none() && limited;
        Self {
            gateway: here
                && matches!(one.from, Place::Port(None, _))
                && settings.yes("gatewayports"),
            mask: if path { mask.unwrap_or(0o177) } else { 0 },
            unlink: path && settings.yes("streamlocalbindunlink"),
            open: if asks {
                vec![open.to_vec()]
            } else {
                Vec::new()
            },
        }
    }
    /// What these and others allow.
    pub fn and(mut self, other: Self) -> Self {
        self.gateway &= other.gateway;
        self.mask |= other.mask;
        self.unlink &= other.unlink;
        for list in other.open {
            if !self.open.contains(&list) {
                self.open.push(list);
            }
        }
        self
    }
    /// Whether what listens under these terms does what the others ask for. What was there before
    /// it no longer counts.
    pub fn fits(&self, other: &Self) -> bool {
        (self.gateway, self.mask, &self.open) == (other.gateway, other.mask, &other.open)
    }
    /// Whether a program of the far side can go to a place.
    pub fn allows(&self, to: &Place) -> bool {
        let Place::Port(Some(host), port) = to else {
            return false;
        };
        let fits = |one: &Vec<u8>| {
            let at = one.iter().rposition(|b| *b == b':');
            let Some(at) = at else { return one == b"any" };
            let own = one[..at].strip_prefix(b"[");
            let own = own.and_then(|own| own.strip_suffix(b"]"));
            let (own, number) = (own.unwrap_or(&one[..at]), &one[at + 1..]);
            (own == b"*" || own.eq_ignore_ascii_case(host))
                && (number == b"*" || number == port.to_string().as_bytes())
        };
        self.open.iter().all(|list| list.iter().any(fits))
    }
    /// The same as a request to a master has it.
    pub fn pack(&self, out: &mut Vec<u8>) {
        out.push(self.gateway.into());
        out.push(self.unlink.into());
        out.number(self.mask);
        out.number(self.open.len() as u32);
        for list in &self.open {
            out.number(list.len() as u32);
            for one in list {
                out.string(one);
            }
        }
    }
    pub fn unpack(fields: &mut Fields) -> bu_ssh::Result<Self> {
        let (gateway, unlink) = (fields.flag()?, fields.flag()?);
        let mask = fields.number()?;
        let mut open = Vec::new();
        for _ in 0..fields.number()? {
            let mut list = Vec::new();
            for _ in 0..fields.number()? {
                list.push(fields.string()?.to_vec());
            }
            open.push(list);
        }
        Ok(Self {
            gateway,
            mask,
            unlink,
            open,
        })
    }
}

pub enum Heard {
    Tcp(TcpListener),
    Unix(UnixListener),
}
/// A socket that listens here.
pub struct Ear {
    pub socket: Heard,
    /// The place as the user named it.
    pub from: Place,
    /// Where connections go. Nothing lets each say so itself.
    pub to: Option<Place>,
    pub terms: Terms,
    /// The process that shares the connection and had it made, if nobody else wants it.
    pub maker: Option<u32>,
}
impl AsFd for Ear {
    fn as_fd(&self) -> BorrowedFd<'_> {
        match &self.socket {
            Heard::Tcp(socket) => socket.as_fd(),
            Heard::Unix(socket) => socket.as_fd(),
        }
    }
}
/// Who made a connection, as a message has it.
pub struct Caller {
    pub address: String,
    pub port: u16,
}
impl Ear {
    pub fn next(&self) -> io::Result<(OwnedFd, Caller)> {
        let made = match &self.socket {
            Heard::Tcp(socket) => {
                let (socket, from) = socket.accept()?;
                let _ = socket.set_nodelay(true);
                let caller = Caller {
                    address: from.ip().to_canonical().to_string(),
                    port: from.port(),
                };
                (OwnedFd::from(socket), caller)
            }
            Heard::Unix(socket) => {
                let caller = Caller {
                    address: "127.0.0.1".into(),
                    port: 65535,
                };
                (OwnedFd::from(socket.accept()?.0), caller)
            }
        };
        bu_sys::nonblocking(made.0.as_fd())?;
        Ok(made)
    }
}
/// How the message begins that opens a channel to a place. The numbers of the channel follow, and
/// then the second part.
pub fn wanted(to: &Place, caller: &Caller) -> (&'static str, Vec<u8>) {
    let mut more = Vec::new();
    match to {
        Place::Path(path) => {
            more.string(path);
            more.string(b"");
            more.number(0);
            (TO_UNIX, more)
        }
        Place::Port(host, port) => {
            more.string(host.as_deref().unwrap_or(b"localhost"));
            more.number((*port).into());
            more.string(caller.address.as_bytes());
            more.number(caller.port.into());
            (TO_TCP, more)
        }
    }
}

/// Listen for a forwarding. The log says why when that cannot be, and then nothing listens.
pub fn listen(plan: &Plan, one: &Forward, terms: &Terms) -> Vec<Ear> {
    let ear = |socket| Ear {
        socket,
        from: one.from.clone(),
        to: one.to.clone(),
        terms: terms.clone(),
        maker: None,
    };
    match &one.from {
        Place::Path(path) => match listen_path(terms, path) {
            Ok(socket) => vec![ear(Heard::Unix(socket))],
            Err(error) => {
                log::error(&format!(
                    "unix_listener: cannot bind to path {}: {}",
                    shown(path),
                    error_text(&error)
                ));
                Vec::new()
            }
        },
        Place::Port(host, port) => {
            const WHO: &str = "channel_setup_fwd_listener_tcpip";
            let addresses = match addresses(plan, terms, host.as_deref(), *port) {
                Ok(addresses) => addresses,
                Err(error) => {
                    let host = shown(host.as_deref().unwrap_or_default());
                    let why = bu_inet::lookup_reason(&error);
                    log::error(&format!("{WHO}: getaddrinfo({host}): {why}"));
                    return Vec::new();
                }
            };
            let mut ears = Vec::new();
            let mut said = false;
            for address in addresses {
                match listen_port(address) {
                    Ok(socket) => ears.push(ear(Heard::Tcp(socket))),
                    Err(error) => {
                        let (ip, port) = (address.ip(), address.port());
                        let line = format!("bind [{ip}]:{port}: {}", error_text(&error));
                        // A machine without IPv6 is nothing to talk about.
                        let absent = matches!(
                            error.kind(),
                            io::ErrorKind::AddrNotAvailable | io::ErrorKind::Unsupported
                        );
                        match said || absent && host.is_none() {
                            true => log::debug(&line),
                            false => log::error(&line),
                        }
                        said = true;
                    }
                }
            }
            if ears.is_empty() {
                log::error(&format!("{WHO}: cannot listen to port: {port}"));
            }
            ears
        }
    }
}
/// The addresses for a name in -L or -D. Without one, only this machine reaches the port, unless
/// GatewayPorts lets all others do so.
fn addresses(
    plan: &Plan,
    terms: &Terms,
    host: Option<&[u8]>,
    port: u16,
) -> io::Result<Vec<SocketAddr>> {
    let both = |four: Ipv4Addr, six: Ipv6Addr| -> Vec<SocketAddr> {
        let all: [IpAddr; 2] = [four.into(), six.into()];
        let all = all.map(|ip| SocketAddr::new(ip, port));
        let has = |address: &SocketAddr| match plan.settings.word("addressfamily") {
            b"inet" => address.is_ipv4(),
            b"inet6" => address.is_ipv6(),
            _ => true,
        };
        all.into_iter().filter(has).collect()
    };
    let near = || both(Ipv4Addr::LOCALHOST, Ipv6Addr::LOCALHOST);
    let all = || both(Ipv4Addr::UNSPECIFIED, Ipv6Addr::UNSPECIFIED);
    Ok(match host {
        None if terms.gateway => all(),
        None | Some(b"localhost") => near(),
        Some(b"" | b"*") => all(),
        Some(host) => bu_inet::endpoints_of(host, port, family(&plan.settings))?,
    })
}
fn listen_port(address: SocketAddr) -> io::Result<TcpListener> {
    let socket = socket::create(address, Kind::Stream)?;
    socket::set(socket.as_fd(), Setting::ReuseAddress, 1)?;
    if address.is_ipv6() {
        socket::set(socket.as_fd(), Setting::OnlySix, 1)?;
    }
    socket::set_local(socket.as_fd(), address)?;
    socket::set_listening(socket.as_fd(), 128)?;
    let socket = TcpListener::from(socket);
    socket.set_nonblocking(true)?;
    Ok(socket)
}
fn listen_path(terms: &Terms, path: &[u8]) -> io::Result<UnixListener> {
    let path = Path::new(bu_sys::os_str(path));
    let old = path.symlink_metadata();
    if terms.unlink && old.is_ok_and(|old| old.file_type().is_socket()) {
        fs::remove_file(path)?;
    }
    let socket = socket::create_local()?;
    let before = bu_sys::replace_umask(terms.mask);
    let made = socket::bind_local(socket.as_fd(), path);
    bu_sys::replace_umask(before);
    made?;
    socket::set_listening(socket.as_fd(), 128)?;
    let socket = UnixListener::from(socket);
    socket.set_nonblocking(true)?;
    Ok(socket)
}

/// A connection from here that is under way, and the addresses to try after it.
pub struct Dial {
    pub socket: TcpStream,
    rest: Vec<SocketAddr>,
}
pub enum Reached {
    Now(OwnedFd),
    Later(Dial),
}
impl Dial {
    /// Try the addresses in their order, and go on without waiting for the answer.
    fn begin(mut rest: Vec<SocketAddr>) -> Result<Reached, String> {
        let mut last = String::from("Name or service not known");
        while !rest.is_empty() {
            let address = rest.remove(0);
            let tried = socket::create(address, Kind::Stream).and_then(|socket| {
                let socket = TcpStream::from(socket);
                socket.set_nonblocking(true)?;
                let _ = socket.set_nodelay(true);
                socket::begin_remote(socket.as_fd(), address).map(|done| (socket, done))
            });
            match tried {
                Ok((socket, true)) => return Ok(Reached::Now(socket.into())),
                Ok((socket, false)) => return Ok(Reached::Later(Self { socket, rest })),
                Err(error) => last = error_text(&error),
            }
        }
        Err(last)
    }
    /// The connection is there, or has failed.
    pub fn go_on(self) -> Result<Reached, String> {
        let error = match self.socket.take_error() {
            Ok(None) => return Ok(Reached::Now(self.socket.into())),
            Ok(Some(error)) | Err(error) => error,
        };
        match self.rest.is_empty() {
            true => Err(error_text(&error)),
            false => Self::begin(self.rest),
        }
    }
}
/// Connect from here to a place.
pub fn dial(plan: &Plan, to: &Place) -> Result<Reached, String> {
    match to {
        Place::Path(path) => local(Path::new(bu_sys::os_str(path))).map(Reached::Now),
        Place::Port(host, port) => {
            let host = host.as_deref().unwrap_or(b"localhost");
            let found = bu_inet::endpoints_of(host, *port, family(&plan.settings));
            Dial::begin(found.map_err(|error| bu_inet::lookup_reason(&error).to_string())?)
        }
    }
}
pub fn local(path: &Path) -> Result<OwnedFd, String> {
    let made = UnixStream::connect(path).and_then(|socket| {
        socket.set_nonblocking(true)?;
        Ok(OwnedFd::from(socket))
    });
    made.map_err(|error| error_text(&error))
}

/// The same for an agent, which gets to know the server that asks it.
pub fn agent(path: &Path, bond: Option<Bond>) -> Result<OwnedFd, String> {
    let socket = UnixStream::connect(path).map_err(|error| error_text(&error))?;
    let mut agent = Agent(socket);
    if let Some(bond) = bond {
        // An agent answers this at once. One that does not is no reason to wait for long.
        let patience = |agent: &Agent<UnixStream>, time| agent.0.set_read_timeout(time);
        patience(&agent, Some(PATIENCE)).map_err(|error| error_text(&error))?;
        match bond.show(&mut agent, true) {
            Ok(true) => log::debug("client_request_agent: bound agent to hostkey"),
            Ok(false) => log::debug("client_request_agent: the agent takes no key of a server"),
            Err(why) => return Err(why.to_string()),
        }
        patience(&agent, None).map_err(|error| error_text(&error))?;
    }
    let made = agent.0.set_nonblocking(true).map(|()| agent.0.into());
    made.map_err(|error| error_text(&error))
}
/// How long an agent can take to look at a server.
const PATIENCE: Duration = Duration::from_secs(5);

/// Whether a read has something to give now, or an end.
pub fn readable(fd: BorrowedFd<'_>) -> bool {
    let mut ready = [Ready::new(fd, true, false)];
    wait_ready(&mut ready, Some(Duration::ZERO)).is_ok() && ready[0].ready
}
/// Whether a descriptor can be written now, so that a write of a small piece does not wait.
pub fn writable(fd: BorrowedFd<'_>) -> bool {
    let mut ready = [Ready::new(fd, false, true)];
    wait_ready(&mut ready, Some(Duration::ZERO)).is_ok() && ready[0].ready
}

/// What a program of SOCKS has said so far.
#[derive(Debug, PartialEq)]
pub enum Socks {
    /// More has to come.
    More,
    /// Say this first, and drop so many bytes of what came.
    Answer(Vec<u8>, usize),
    /// It wants to go there. Say this, and what comes after so many bytes is for that place.
    Go(Place, Vec<u8>, usize),
    /// This is no request that can be done.
    Wrong,
}
/// Read the next step of a client, of version 5 (RFC 1928) once it knows that it needs no login
/// (`greeted`), or of version 4 and its form with a name, 4a.
pub fn socks(said: &[u8], greeted: bool) -> Socks {
    /// The answers that there is a connection, for either version. The original has the address 0
    /// in them too.
    const FOUR: [u8; 8] = [0, 90, 0, 0, 0, 0, 0, 0];
    const FIVE: [u8; 10] = [5, 0, 0, 1, 0, 0, 0, 0, 0, 0];
    /// The longest user name and host of version 4.
    const LONG: usize = 1024;
    let port = |bytes: &[u8]| u16::from_be_bytes([bytes[0], bytes[1]]);
    match (said, greeted) {
        ([], _) => Socks::More,
        ([4, ..], false) => {
            let text = |from: usize| {
                let rest = said.get(from..)?;
                let end = rest.iter().position(|b| *b == 0);
                Some((rest, end))
            };
            if said.len() < 9 {
                return Socks::More;
            }
            if said[1] != 1 {
                return Socks::Wrong;
            }
            let Some((_, Some(name))) = text(8) else {
                return if said.len() > LONG {
                    Socks::Wrong
                } else {
                    Socks::More
                };
            };
            let mut end = 8 + name + 1;
            let ip = [said[4], said[5], said[6], said[7]];
            let host = match ip {
                // The name follows.
                [0, 0, 0, last] if last > 0 => {
                    let Some((rest, Some(size))) = text(end) else {
                        return match said.len() > 2 * LONG {
                            true => Socks::Wrong,
                            false => Socks::More,
                        };
                    };
                    end += size + 1;
                    rest[..size].to_vec()
                }
                ip => Ipv4Addr::from(ip).to_string().into_bytes(),
            };
            if host.is_empty() {
                return Socks::Wrong;
            }
            Socks::Go(
                Place::Port(Some(host), port(&said[2..])),
                FOUR.to_vec(),
                end,
            )
        }
        ([5, count, methods @ ..], false) => {
            let count = usize::from(*count);
            let Some(methods) = methods.get(..count) else {
                return Socks::More;
            };
            match methods.contains(&0) {
                true => Socks::Answer(vec![5, 0], 2 + count),
                false => Socks::Wrong,
            }
        }
        ([5], false) => Socks::More,
        ([5, rest @ ..], true) => {
            let [command, _, kind, more @ ..] = rest else {
                return Socks::More;
            };
            if *command != 1 {
                return Socks::Wrong;
            }
            let size = match (kind, more) {
                (1, _) => 4,
                (4, _) => 16,
                (3, [size, ..]) => 1 + usize::from(*size),
                (3, []) => return Socks::More,
                _ => return Socks::Wrong,
            };
            let Some(place) = more.get(..size + 2) else {
                return Socks::More;
            };
            let host = match kind {
                1 => {
                    let ip = [place[0], place[1], place[2], place[3]];
                    Ipv4Addr::from(ip).to_string().into_bytes()
                }
                4 => {
                    let mut ip = [0; 16];
                    ip.copy_from_slice(&place[..16]);
                    Ipv6Addr::from(ip).to_string().into_bytes()
                }
                _ => place[1..size].to_vec(),
            };
            if host.is_empty() {
                return Socks::Wrong;
            }
            let to = Place::Port(Some(host), port(&place[size..]));
            Socks::Go(to, FIVE.to_vec(), 4 + size + 2)
        }
        _ => Socks::Wrong,
    }
}

#[test]
fn what_programs_of_socks_say() {
    let to = |host: &str, port| Place::Port(Some(host.as_bytes().to_vec()), port);
    let went = |said: &[u8], greeted| match socks(said, greeted) {
        Socks::Go(place, _, used) => Some((place, used)),
        _ => None,
    };
    let four = b"\x04\x01\x00\x50\x7f\x00\x00\x01me\0rest";
    assert_eq!(went(four, false), Some((to("127.0.0.1", 80), 11)));
    let named = b"\x04\x01\x00\x50\x00\x00\x00\x01me\0web\0";
    assert_eq!(went(named, false), Some((to("web", 80), 15)));
    assert_eq!(
        socks(b"\x05\x02\x02\x00", false),
        Socks::Answer(vec![5, 0], 4)
    );
    assert_eq!(socks(b"\x05\x01\x02", false), Socks::Wrong);
    let five = b"\x05\x01\x00\x03\x03web\x00\x50";
    assert_eq!(went(five, true), Some((to("web", 80), 10)));
    let six = [&b"\x05\x01\x00\x04"[..], &[0; 15], &[1, 0, 80]].concat();
    assert_eq!(went(&six, true), Some((to("::1", 80), 22)));
    // Each beginning of these waits for the rest.
    for (whole, greeted) in [(&four[..11], false), (&named[..], false), (&five[..], true)] {
        for size in 0..whole.len() {
            assert_eq!(socks(&whole[..size], greeted), Socks::More, "{size}");
        }
    }
    assert_eq!(socks(b"GET / HTTP/1.1\r\n", false), Socks::Wrong);
    assert_eq!(socks(b"\x05\x02\x00\x01", true), Socks::Wrong);
}
