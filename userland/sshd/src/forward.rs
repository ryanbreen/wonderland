//! The places that a client reaches through its connection (RFC 4254 section 7): connections that
//! this side makes, and sockets on which it listens for the client. The user makes all of them,
//! and not the server.
use crate::{
    door::{hold, listen},
    grant,
    journal::{fault, note},
    session::Visit,
};
use bu_accounts::Account;
use bu_ssh::{
    tunnel::{Layer, Tunnel},
    wire::{Fields, Put},
};
use bu_sys::{
    privilege,
    process::{setgroups, setresgid, setresuid, take_account_groups},
    shell::{self, Fork},
    socket::{self, Kind},
};
use std::{
    fs,
    io::{self, Write},
    net::{Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream},
    os::{
        fd::{AsFd, BorrowedFd, OwnedFd},
        unix::{
            ffi::OsStrExt,
            fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt},
            net::UnixListener,
        },
    },
    path::{Path, PathBuf},
    process::exit,
};

pub const TO_TCP: &str = "direct-tcpip";
pub const TO_UNIX: &str = "direct-streamlocal@openssh.com";
pub const FROM_TCP: &str = "forwarded-tcpip";
pub const FROM_UNIX: &str = "forwarded-streamlocal@openssh.com";
/// How a channel to the client's agent begins, and what ChannelTimeout calls it.
const TO_AGENT: &str = "auth-agent@openssh.com";
pub const AGENT: &str = "agent-connection";
/// The same for one to its display (section 6.3).
const TO_DISPLAY: &str = "x11";
pub const DISPLAY: &str = "x11-connection";

/// Do something as the user. The server is itself again afterwards, or it ends.
pub fn as_user<T>(account: &Account, what: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
    /// It leaves an ID as it is.
    const SAME: u32 = u32::MAX;
    let (real, own) = bu_sys::user_ids();
    if own != 0 {
        return what();
    }
    let [_, group, _] = privilege::ids(true)?;
    let groups = privilege::groups()?;
    let taken = take_account_groups(account.name.as_bytes(), account.gid, &account.groups)
        .and_then(|()| setresgid(SAME, account.gid, SAME))
        // kill(2) looks at the real ID too.
        .and_then(|()| setresuid(account.uid, account.uid, SAME));
    let done = taken.and_then(|()| what());
    let back = setresuid(real, own, SAME)
        .and_then(|()| setresgid(SAME, group, SAME))
        .and_then(|()| setgroups(&groups));
    if back.is_err() || bu_sys::user_ids().1 != own {
        std::process::abort();
    }
    done
}

/// The paths of the file system as a user has them, from the root directory that limits.conf(5) or
/// ChrootDirectory gives the user on, if there is one.
struct Reach<'a> {
    visit: &'a Visit<'a>,
    root: Option<PathBuf>,
}
impl<'a> Reach<'a> {
    fn new(visit: &'a Visit<'a>) -> io::Result<Self> {
        let root = visit.confinement().map_err(|why| {
            fault!(
                "sshd: forwarding for '{}' refused: {why}",
                visit.account.name
            );
            io::Error::from(io::ErrorKind::PermissionDenied)
        })?;
        Ok(Self { visit, root })
    }
    /// Do something with paths as the user. What another process does to a socket of ours is done
    /// for us too.
    fn act(&self, what: impl FnOnce() -> io::Result<()>) -> io::Result<()> {
        if self.root.is_none() && self.visit.jail().is_none() {
            return as_user(&self.visit.account, what);
        }
        apart(self.visit, self.root.as_deref(), what)
    }
    /// Listen on a path, with this mask for the mode of its file, after `first`.
    fn listen(
        &self,
        path: &Path,
        mask: u32,
        first: impl FnOnce() -> io::Result<()>,
    ) -> io::Result<UnixListener> {
        let socket = socket::create_local()?;
        self.act(|| {
            first()?;
            let before = bu_sys::replace_umask(mask);
            let made = socket::bind_local(socket.as_fd(), path);
            bu_sys::replace_umask(before);
            made?;
            socket::set_listening(socket.as_fd(), 128)
        })?;
        Ok(socket.into())
    }
}
/// Do something as the user in another process, which begins as a session does: in the home, or in
/// ROOT. Nobody leaves a root directory again, and the log is out of reach from there.
pub fn apart(
    visit: &Visit,
    root: Option<&Path>,
    what: impl FnOnce() -> io::Result<()>,
) -> io::Result<()> {
    let pid = match shell::fork()? {
        Fork::Parent(pid) => pid,
        Fork::Child => exit(match visit.enter(root) {
            Ok(_) => match what() {
                Ok(()) => 0,
                Err(error) => error.raw_os_error().unwrap_or(FAULT),
            },
            Err(why) => {
                fault!("sshd: {why}");
                FAULT
            }
        }),
    };
    loop {
        return match shell::wait(pid, true, false) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => Err(e),
            Ok(Some((_, status))) if status.success() => Ok(()),
            Ok(status) => {
                let code = status.and_then(|(_, status)| status.code());
                Err(io::Error::from_raw_os_error(code.unwrap_or(FAULT)))
            }
        };
    }
}
/// EINVAL, for an error that has no number, such as that of a path with a NUL byte.
pub const FAULT: i32 = 22;

/// Whether forwarding of a kind is allowed, in the direction from the client or to it.
fn allowed(visit: &Visit, name: &str, local: bool) -> bool {
    let way: &[u8] = if local { b"local" } else { b"remote" };
    let word = visit.word(name);
    visit.barred.is_none()
        && visit.grant.forwards
        && !visit.says_yes("disableforwarding")
        && (word == b"yes" || word == way)
}
/// Whether the client may use its agent from here.
pub fn agent_allowed(visit: &Visit) -> bool {
    visit.barred.is_none()
        && visit.grant.agent
        && !visit.says_yes("disableforwarding")
        && visit.says_yes("allowagentforwarding")
}

/// Why a channel does not open: the number of RFC 4254 section 5.1, and a text.
pub type No = (u32, String);
const PROHIBITED: u32 = 1;
const UNREACHED: u32 = 2;
pub fn prohibited() -> No {
    (PROHIBITED, "open failed".into())
}
fn unreached(error: &io::Error) -> No {
    let why = error_text(error);
    (UNREACHED, why)
}
pub fn error_text(error: &io::Error) -> String {
    bu_diag::file_error(error).to_string()
}

/// The device for a tunnel that the client wants. The user has to be one who may have it.
pub fn tunnel(visit: &Visit, mut fields: Fields) -> bu_ssh::Result<Result<Tunnel, No>> {
    let (layer, wanted) = (Layer::of(fields.number()?), fields.number()?);
    let user = &visit.account.name;
    let permitted = visit.barred.is_none() && !visit.says_yes("disableforwarding");
    let layer = layer.filter(|layer| permitted && layer.is_allowed(visit.word("permittunnel")));
    let failed = || (UNREACHED, "open failed".into());
    let (Some(layer), Some(unit)) = (layer, visit.grant.tunnel(wanted)) else {
        note!("sshd: no tunnel for '{user}': it is not allowed");
        return Ok(Err(failed()));
    };
    // Nobody leaves the root directory that is for the user by way of a device.
    if visit.jail().is_some() || !matches!(visit.confinement(), Ok(None)) {
        note!("sshd: no tunnel for '{user}': the user has a root directory");
        return Ok(Err(failed()));
    }
    Ok(
        match as_user(&visit.account, || Tunnel::open(layer, unit)) {
            Ok(tunnel) => {
                note!("sshd: tunnel for '{user}' at {}", tunnel.name);
                Ok(tunnel)
            }
            Err(error) => {
                note!("sshd: no tunnel for '{user}': {}", error_text(&error));
                Err(failed())
            }
        },
    )
}

/// A connection that is under way, and the addresses to try after it.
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
    fn begin(account: &Account, mut rest: Vec<SocketAddr>) -> Result<Reached, No> {
        let mut last = io::Error::from_raw_os_error(NOT_KNOWN);
        while !rest.is_empty() {
            let address = rest.remove(0);
            let tried = as_user(account, || {
                let socket = TcpStream::from(socket::create(address, Kind::Stream)?);
                socket.set_nonblocking(true)?;
                let _ = socket.set_nodelay(true);
                socket::begin_remote(socket.as_fd(), address).map(|done| (socket, done))
            });
            match tried {
                Ok((socket, true)) => return Ok(Reached::Now(socket.into())),
                Ok((socket, false)) => return Ok(Reached::Later(Self { socket, rest })),
                Err(error) => last = error,
            }
        }
        Err(unreached(&last))
    }
    /// The connection is there, or has failed.
    pub fn go_on(self, account: &Account) -> Result<Reached, No> {
        let error = match self.socket.take_error() {
            Ok(None) => return Ok(Reached::Now(self.socket.into())),
            Ok(Some(error)) | Err(error) => error,
        };
        match self.rest.is_empty() {
            true => Err(unreached(&error)),
            false => Self::begin(account, self.rest),
        }
    }
}
/// EHOSTUNREACH, for a name with no address.
const NOT_KNOWN: i32 = 113;
/// EAFNOSUPPORT, of a Linux without IPv6.
const NO_FAMILY: i32 = 97;

/// Connect to where the client asks: a host and a port, and then where that client is.
pub fn to_tcp(visit: &Visit, mut fields: Fields) -> bu_ssh::Result<Result<Reached, No>> {
    let (host, port) = (fields.string()?, fields.number()?);
    let Ok(port) = u16::try_from(port) else {
        return Ok(Err(prohibited()));
    };
    let list = visit.config.values("permitopen", Some(&visit.to));
    if !allowed(visit, "allowtcpforwarding", true)
        || !grant::permits(list, false, host, port)
        || !visit.grant.permits(false, host, port)
    {
        refused(visit, "connect", host, Some(port));
        return Ok(Err(prohibited()));
    }
    let found = bu_inet::endpoints(host, port).map(|mut found| {
        found.retain(|address| visit.config.has_family(address));
        found
    });
    Ok(match found {
        Ok(addresses) if !addresses.is_empty() => Dial::begin(&visit.account, addresses),
        _ => Err((UNREACHED, "Name or service not known".into())),
    })
}
pub fn to_unix(visit: &Visit, mut fields: Fields) -> bu_ssh::Result<Result<Reached, No>> {
    let path = fields.string()?;
    // A path is no host and port, so that a list of those leaves it out.
    let list = visit.config.values("permitopen", Some(&visit.to));
    if !allowed(visit, "allowstreamlocalforwarding", true)
        || !allowed(visit, "allowtcpforwarding", true)
        || list.is_some_and(|list| list[..] != [b"any"])
        || !visit.grant.anywhere(false)
    {
        refused(visit, "connect", path, None);
        return Ok(Err(prohibited()));
    }
    // One whose listener has no room for another connection now is out of reach, as in the
    // original: a wait would hold up the other channels.
    let made = Reach::new(visit).and_then(|reach| {
        let socket = socket::create_local()?;
        let path = Path::new(bu_sys::os_str(path));
        reach.act(|| socket::connect_local(socket.as_fd(), path))?;
        Ok(socket)
    });
    Ok(match made {
        Ok(socket) => Ok(Reached::Now(socket)),
        Err(_) => Err((UNREACHED, "open failed".into())),
    })
}
fn refused(visit: &Visit, what: &str, place: &[u8], port: Option<u16>) {
    let place = bu_ssh::config::shown(place);
    let port = port.map(|port| format!(" port {port}")).unwrap_or_default();
    let user = &visit.account.name;
    note!("sshd: refused to {what} for '{user}': {place}{port}");
}

/// A socket that listens for the client.
pub struct Ear<'a> {
    socket: Heard,
    /// The host or the path as the client named it, and the port, which say what a connection to
    /// it is for.
    place: Vec<u8>,
    port: u32,
    pub kind: &'static str,
    /// Whether it is for one connection only.
    pub once: bool,
    /// The file and its directory that go away with it.
    files: Option<(Reach<'a>, [PathBuf; 2])>,
}
enum Heard {
    Tcp(TcpListener),
    Unix(UnixListener),
}
impl AsFd for Ear<'_> {
    fn as_fd(&self) -> BorrowedFd<'_> {
        match &self.socket {
            Heard::Tcp(socket) => socket.as_fd(),
            Heard::Unix(socket) => socket.as_fd(),
        }
    }
}
impl Drop for Ear<'_> {
    fn drop(&mut self) {
        if let Some((reach, [path, dir])) = &self.files {
            // A program of the session may have removed the socket before.
            let _ = reach.act(|| fs::remove_file(path));
            let _ = reach.act(|| fs::remove_dir(dir));
        }
    }
}
impl Ear<'_> {
    /// The next connection to it, with the kind of a channel for it and what follows the numbers
    /// in the message that opens one.
    pub fn next(&self) -> io::Result<(OwnedFd, &'static str, Vec<u8>)> {
        let mut more = Vec::new();
        match &self.socket {
            Heard::Tcp(socket) => {
                let (socket, from) = socket.accept()?;
                socket.set_nonblocking(true)?;
                let _ = socket.set_nodelay(true);
                if self.kind != DISPLAY {
                    more.string(&self.place);
                    more.number(self.port);
                }
                more.string(from.ip().to_canonical().to_string().as_bytes());
                more.number(from.port().into());
                let kind = match self.kind {
                    DISPLAY => TO_DISPLAY,
                    kind => kind,
                };
                Ok((socket.into(), kind, more))
            }
            Heard::Unix(socket) => {
                let (socket, _) = socket.accept()?;
                socket.set_nonblocking(true)?;
                if self.kind == AGENT {
                    return Ok((socket.into(), TO_AGENT, more));
                }
                more.string(&self.place);
                more.string(b"");
                Ok((socket.into(), FROM_UNIX, more))
            }
        }
    }
    /// The number of the display whose place it takes, if it is for one.
    pub fn display(&self) -> Option<u32> {
        (self.kind == DISPLAY).then_some(self.port)
    }
    pub fn is(&self, kind: &str, place: &[u8], port: u32) -> bool {
        self.kind == kind && self.place == place && self.port == port
    }
}

/// Whether the system lets every user have the ports below 1024, so that this server has to
/// keep them for root.
const OPEN_PORTS: bool = cfg!(target_os = "breenix");
/// Listen on a port for the client. The answer has the port when the client left it open.
pub fn from_tcp(
    visit: &Visit,
    mut fields: Fields,
    ears: &mut Vec<Ear>,
) -> bu_ssh::Result<Option<Vec<u8>>> {
    let (host, asked) = (fields.string()?, fields.number()?);
    let Ok(port) = u16::try_from(asked) else {
        return Ok(None);
    };
    let list = visit.config.values("permitlisten", Some(&visit.to));
    let own = bu_sys::user_ids().1;
    if !allowed(visit, "allowtcpforwarding", false)
        || !grant::permits(list, true, host, port)
        || !visit.grant.permits(true, host, port)
        || (OPEN_PORTS && own == 0 && (1..1024).contains(&port))
    {
        refused(visit, "listen", host, Some(port));
        return Ok(None);
    }
    let heard = match listeners(visit, host, port) {
        Ok(heard) => heard,
        Err(error) => {
            let host = bu_ssh::config::shown(host);
            fault!("sshd: listen on {host} port {port}: {}", error_text(&error));
            return Ok(None);
        }
    };
    let first = heard.first().and_then(|socket| socket.local_addr().ok());
    let port = first.map_or(port, |address| address.port());
    ears.extend(heard.into_iter().map(|socket| Ear {
        socket: Heard::Tcp(socket),
        place: host.to_vec(),
        port: port.into(),
        kind: FROM_TCP,
        once: false,
        files: None,
    }));
    let mut reply = Vec::new();
    if asked == 0 {
        reply.number(port.into());
    }
    Ok(Some(reply))
}
/// The addresses for a host that the client names, as GatewayPorts says, without a port.
fn addresses(gateway: &[u8], host: &[u8]) -> io::Result<Vec<SocketAddr>> {
    let both = |four: Ipv4Addr, six: Ipv6Addr| [(four, 0).into(), (six, 0).into()];
    let near = both(Ipv4Addr::LOCALHOST, Ipv6Addr::LOCALHOST);
    let all = both(Ipv4Addr::UNSPECIFIED, Ipv6Addr::UNSPECIFIED);
    Ok(match (gateway, host) {
        (b"yes", _) => all.to_vec(),
        (b"clientspecified", b"" | b"*") => all.to_vec(),
        (b"clientspecified", b"localhost") => near.to_vec(),
        (b"clientspecified", host) => bu_inet::endpoints(host, 0)?,
        (_, b"127.0.0.1") => near[..1].to_vec(),
        (_, b"::1") => near[1..].to_vec(),
        _ => near.to_vec(),
    })
}
/// One listener for each address that can be had. The first one chooses a port that is open.
fn listeners(visit: &Visit, host: &[u8], mut port: u16) -> io::Result<Vec<TcpListener>> {
    let mut found = Vec::new();
    let mut last = io::Error::from_raw_os_error(NOT_KNOWN);
    for mut address in addresses(visit.word("gatewayports"), host)? {
        address.set_port(port);
        if !visit.config.has_family(&address) {
            continue;
        }
        match as_user(&visit.account, || listen(address, 128)) {
            Ok(socket) => {
                port = socket.local_addr()?.port();
                found.push(socket);
            }
            Err(error) => last = error,
        }
    }
    match found.is_empty() {
        true => Err(last),
        false => Ok(found),
    }
}
/// Listen on a path for the client.
pub fn from_unix(
    visit: &Visit,
    mut fields: Fields,
    ears: &mut Vec<Ear>,
) -> bu_ssh::Result<Option<Vec<u8>>> {
    let place = fields.string()?;
    // A path is no host and port either. The original goes on here, but whoever has a list of the
    // places for listeners gets no others.
    let list = visit.config.values("permitlisten", Some(&visit.to));
    if !allowed(visit, "allowstreamlocalforwarding", false)
        || !allowed(visit, "allowtcpforwarding", false)
        || list.is_some_and(|list| list[..] != [b"any"])
        || !visit.grant.anywhere(true)
    {
        refused(visit, "listen", place, None);
        return Ok(None);
    }
    let path = Path::new(bu_sys::os_str(place));
    let mask = std::str::from_utf8(visit.word("streamlocalbindmask")).ok();
    let mask = mask.and_then(|mask| u32::from_str_radix(mask, 8).ok());
    let unlink = visit.says_yes("streamlocalbindunlink");
    let made = Reach::new(visit).and_then(|reach| {
        reach.listen(path, mask.unwrap_or(0o177), || {
            let old = path.symlink_metadata();
            match unlink && old.is_ok_and(|old| old.file_type().is_socket()) {
                true => fs::remove_file(path),
                false => Ok(()),
            }
        })
    });
    match made {
        Ok(socket) => {
            ears.push(Ear {
                socket: Heard::Unix(socket),
                place: place.to_vec(),
                port: 0,
                kind: FROM_UNIX,
                once: false,
                // As in the original, the file stays, for StreamLocalBindUnlink of the next one.
                files: None,
            });
            Ok(Some(Vec::new()))
        }
        Err(error) => {
            let place = bu_ssh::config::shown(place);
            fault!("sshd: listen on {place}: {}", error_text(&error));
            Ok(None)
        }
    }
}

/// A display that stands here for the one of the client.
pub struct Display {
    /// The value of DISPLAY.
    pub name: String,
    pub number: u32,
    /// The file of xauth(1).
    pub xauth: Vec<u8>,
    /// What xauth(1) calls the display.
    own: String,
    /// How connections to it log in.
    method: String,
    digits: String,
    /// Its port, held at the addresses where it does not listen.
    _held: Vec<OwnedFd>,
}
impl Display {
    /// What ~/.ssh/rc reads.
    pub fn cookie(&self) -> String {
        format!("{} {}\n", self.method, self.digits)
    }
    /// What xauth(1) reads.
    pub fn commands(&self) -> String {
        let own = &self.own;
        format!("remove {own}\nadd {own} {}", self.cookie())
    }
}
/// Below this number a display can be, as in the original.
const DISPLAYS: u32 = 1000;
/// Listen as a display, for a client that has one: whether for one connection only, how those log
/// in, and the number of a screen.
pub fn display(
    visit: &Visit,
    mut fields: Fields,
    ears: &mut Vec<Ear>,
) -> bu_ssh::Result<Option<Display>> {
    let once = fields.flag()?;
    let (method, digits, screen) = (fields.string()?, fields.string()?, fields.number()?);
    let user = &visit.account.name;
    let refuse = |why: &str| {
        note!("sshd: no X11 forwarding for '{user}': {why}");
        Ok(None)
    };
    if visit.barred.is_some()
        || !visit.grant.display
        || visit.says_yes("disableforwarding")
        || !visit.says_yes("x11forwarding")
    {
        return refuse("it is not allowed");
    }
    // They become words in a command of xauth(1).
    let plain = |text: &[u8], most: usize, fits: fn(&u8) -> bool| {
        let fine = !text.is_empty() && text.len() <= most && text.iter().all(fits);
        fine.then(|| String::from_utf8_lossy(text).into_owned())
    };
    let method = plain(method, 64, |b| b.is_ascii_alphanumeric() || *b == b'-');
    let digits = plain(digits, 1024, u8::is_ascii_hexdigit);
    let (Some(method), Some(digits)) = (method, digits) else {
        return refuse("the client's cookie is none");
    };
    let xauth = visit.config.word("xauthlocation", None).to_vec();
    let file = fs::metadata(bu_sys::os_str(&xauth));
    if !file.is_ok_and(|file| file.is_file() && file.mode() & 0o111 != 0) {
        return refuse(&format!("there is no {}", bu_ssh::config::shown(&xauth)));
    }
    let near = visit.says_yes("x11uselocalhost");
    let host = match near {
        true => "localhost".into(),
        false => {
            let fits = |b: &u8| b.is_ascii_alphanumeric() || b"-._".contains(b);
            let name = bu_sys::system_fields().ok();
            match name.and_then(|[_, name, ..]| plain(name.as_bytes(), 255, fits)) {
                Some(name) => name,
                None => return refuse("this machine has no name for X11UseLocalhost no"),
            }
        }
    };
    let gateway: &[u8] = if near { b"no" } else { b"yes" };
    let mut last = String::from("X11DisplayOffset is too high");
    for number in visit.number("x11displayoffset")..DISPLAYS {
        let (heard, held) = match all_listeners(
            visit,
            addresses(gateway, b"localhost")?,
            6000 + number as u16,
        ) {
            Ok(heard) => heard,
            Err(error) => {
                last = error_text(&error);
                continue;
            }
        };
        ears.extend(heard.into_iter().map(|socket| Ear {
            socket: Heard::Tcp(socket),
            place: Vec::new(),
            port: number,
            kind: DISPLAY,
            once,
            files: None,
        }));
        let own = if near { "unix" } else { &host };
        return Ok(Some(Display {
            name: format!("{host}:{number}.{screen}"),
            number,
            xauth,
            own: format!("{own}:{number}.{screen}"),
            method,
            digits,
            _held: held,
        }));
    }
    refuse(&last)
}
/// A listener for each address that this machine can have, or none at all: at a port that another
/// program has for one of them, programs could take that one for the display, and tell it the
/// cookie. So the port is held at an address that AddressFamily leaves out too, and nobody listens
/// there.
fn all_listeners(
    visit: &Visit,
    addresses: Vec<SocketAddr>,
    port: u16,
) -> io::Result<(Vec<TcpListener>, Vec<OwnedFd>)> {
    let (mut found, mut held) = (Vec::new(), Vec::new());
    let mut absent = io::Error::from_raw_os_error(NOT_KNOWN);
    for mut address in addresses {
        address.set_port(port);
        let made = as_user(&visit.account, || {
            if visit.config.has_family(&address) {
                found.push(listen(address, 128)?);
            } else {
                held.push(hold(address)?);
            }
            Ok(())
        });
        match made {
            Ok(()) => {}
            Err(error) => match error.kind() {
                io::ErrorKind::AddrNotAvailable | io::ErrorKind::Unsupported => absent = error,
                _ if error.raw_os_error() == Some(NO_FAMILY) => absent = error,
                _ => return Err(error),
            },
        }
    }
    match found.is_empty() {
        true => Err(absent),
        false => Ok((found, held)),
    }
}

/// Letters and digits that nobody can guess.
pub fn letters<const N: usize>() -> io::Result<String> {
    const LETTERS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    let letter = |byte: u8| char::from(LETTERS[usize::from(byte) % LETTERS.len()]);
    Ok(bu_cipher::random::<N>()?.into_iter().map(letter).collect())
}
/// A file that says how the user logged in, for as long as its session. Programs of the user find
/// it in SSH_USER_AUTH.
pub struct Steps<'a> {
    reach: Reach<'a>,
    pub path: PathBuf,
}
impl<'a> Steps<'a> {
    pub fn new(visit: &'a Visit<'a>) -> io::Result<Self> {
        let path = PathBuf::from(format!("/tmp/sshauth.{}", letters::<15>()?));
        let reach = Reach::new(visit)?;
        reach.act(|| {
            let mut options = fs::File::options();
            let mut file = options
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&path)?;
            let done = file.write_all(&visit.steps);
            if done.is_err() {
                let _ = fs::remove_file(&path);
            }
            done
        })?;
        Ok(Self { reach, path })
    }
}
impl Drop for Steps<'_> {
    fn drop(&mut self) {
        let _ = self.reach.act(|| fs::remove_file(&self.path));
    }
}

/// A socket that programs of the user find in SSH_AUTH_SOCK. Its directory is the user's alone.
pub fn agent<'a>(visit: &'a Visit<'a>) -> io::Result<(Ear<'a>, PathBuf)> {
    let dir = PathBuf::from(format!("/tmp/ssh-{}", letters::<12>()?));
    let path = dir.join(format!("agent.{}", std::process::id()));
    let reach = Reach::new(visit)?;
    let made = reach.listen(&path, 0o177, || {
        fs::DirBuilder::new().mode(0o700).create(&dir)
    });
    if made.is_err() {
        let _ = reach.act(|| fs::remove_dir(&dir));
    }
    let ear = Ear {
        socket: Heard::Unix(made?),
        place: Vec::new(),
        port: 0,
        kind: AGENT,
        once: false,
        files: Some((reach, [path.clone(), dir])),
    };
    Ok((ear, path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gateway_ports_says_where_listeners_are() {
        let shown = |gateway: &str, host: &str| {
            let found = addresses(gateway.as_bytes(), host.as_bytes()).unwrap();
            let found: Vec<String> = found.iter().map(|a| a.ip().to_string()).collect();
            found.join(" ")
        };
        assert_eq!(shown("no", "10.0.0.1"), "127.0.0.1 ::1");
        assert_eq!(shown("no", "::1"), "::1");
        assert_eq!(shown("yes", "localhost"), "0.0.0.0 ::");
        assert_eq!(shown("clientspecified", "10.0.0.1"), "10.0.0.1");
        assert_eq!(shown("clientspecified", ""), "0.0.0.0 ::");
        assert_eq!(shown("clientspecified", "localhost"), "127.0.0.1 ::1");
        // An address that is good for one interface only keeps it.
        let near = addresses(b"clientspecified", b"fe80::1%1").unwrap();
        assert!(matches!(near[..], [SocketAddr::V6(near)] if near.scope_id() == 1));
    }
}
