//! The places that a client reaches through its connection (RFC 4254 section 7): connections that
//! this side makes, and sockets on which it listens for the client. The user makes all of them,
//! and not the server.
use crate::{door::listen, grant, session::Visit};
use bu_accounts::Account;
use bu_ssh::wire::{Fields, Put};
use bu_sys::{
    privilege,
    process::{setgroups, setresgid, setresuid, take_account_groups},
    socket::{self, Kind},
};
use std::{
    fs, io,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpListener, TcpStream},
    os::{
        fd::{AsFd, BorrowedFd, OwnedFd},
        unix::{
            fs::{DirBuilderExt, FileTypeExt},
            net::{UnixListener, UnixStream},
        },
    },
    path::{Path, PathBuf},
};

pub const TO_TCP: &str = "direct-tcpip";
pub const TO_UNIX: &str = "direct-streamlocal@openssh.com";
pub const FROM_TCP: &str = "forwarded-tcpip";
pub const FROM_UNIX: &str = "forwarded-streamlocal@openssh.com";
/// How a channel to the client's agent begins, and what ChannelTimeout calls it.
const TO_AGENT: &str = "auth-agent@openssh.com";
pub const AGENT: &str = "agent-connection";

/// Do something as the user. The server is itself again afterwards, or it ends.
pub fn as_user<T>(account: &Account, what: impl FnOnce() -> io::Result<T>) -> io::Result<T> {
    /// It leaves an ID as it is.
    const SAME: u32 = u32::MAX;
    let (_, own) = bu_sys::user_ids();
    if own != 0 {
        return what();
    }
    let [_, group, _] = privilege::ids(true)?;
    let groups = privilege::groups()?;
    let taken = take_account_groups(account.name.as_bytes(), account.gid, &account.groups)
        .and_then(|()| setresgid(SAME, account.gid, SAME))
        .and_then(|()| setresuid(SAME, account.uid, SAME));
    let done = taken.and_then(|()| what());
    let back = setresuid(SAME, own, SAME)
        .and_then(|()| setresgid(SAME, group, SAME))
        .and_then(|()| setgroups(&groups));
    if back.is_err() || bu_sys::user_ids().1 != own {
        std::process::abort();
    }
    done
}

/// Whether forwarding of a kind is allowed, in the direction from the client or to it.
fn allowed(visit: &Visit, name: &str, local: bool) -> bool {
    let way: &[u8] = if local { b"local" } else { b"remote" };
    let word = visit.word(name);
    visit.grant.forwards && !visit.says_yes("disableforwarding") && (word == b"yes" || word == way)
}
/// Whether the client may use its agent from here.
pub fn agent_allowed(visit: &Visit) -> bool {
    visit.grant.agent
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
        || !visit.grant.anywhere()
    {
        refused(visit, "connect", path, None);
        return Ok(Err(prohibited()));
    }
    let made = as_user(&visit.account, || {
        let socket = UnixStream::connect(bu_sys::os_str(path))?;
        socket.set_nonblocking(true).map(|()| socket)
    });
    Ok(match made {
        Ok(socket) => Ok(Reached::Now(socket.into())),
        Err(_) => Err((UNREACHED, "open failed".into())),
    })
}
fn refused(visit: &Visit, what: &str, place: &[u8], port: Option<u16>) {
    let place = crate::config::shown(place);
    let port = port.map(|port| format!(" port {port}")).unwrap_or_default();
    let user = &visit.account.name;
    bu_sys::eprintln!("sshd: refused to {what} for '{user}': {place}{port}");
}

/// A socket that listens for the client.
pub struct Ear {
    socket: Heard,
    /// The host or the path as the client named it, and the port, which say what a connection to
    /// it is for.
    place: Vec<u8>,
    port: u32,
    pub kind: &'static str,
    /// The files that go away with it.
    files: Vec<PathBuf>,
    account: Account,
}
enum Heard {
    Tcp(TcpListener),
    Unix(UnixListener),
}
impl AsFd for Ear {
    fn as_fd(&self) -> BorrowedFd<'_> {
        match &self.socket {
            Heard::Tcp(socket) => socket.as_fd(),
            Heard::Unix(socket) => socket.as_fd(),
        }
    }
}
impl Drop for Ear {
    fn drop(&mut self) {
        let _ = as_user(&self.account, || {
            for file in &self.files {
                let _ = match file.is_dir() {
                    true => fs::remove_dir(file),
                    false => fs::remove_file(file),
                };
            }
            Ok(())
        });
    }
}
impl Ear {
    /// The next connection to it, with the kind of a channel for it and what follows the numbers
    /// in the message that opens one.
    pub fn next(&self) -> io::Result<(OwnedFd, &'static str, Vec<u8>)> {
        let mut more = Vec::new();
        match &self.socket {
            Heard::Tcp(socket) => {
                let (socket, from) = socket.accept()?;
                socket.set_nonblocking(true)?;
                let _ = socket.set_nodelay(true);
                more.string(&self.place);
                more.number(self.port);
                more.string(from.ip().to_canonical().to_string().as_bytes());
                more.number(from.port().into());
                Ok((socket.into(), FROM_TCP, more))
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
            let host = crate::config::shown(host);
            bu_sys::eprintln!("sshd: listen on {host} port {port}: {}", error_text(&error));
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
        files: Vec::new(),
        account: visit.account.clone(),
    }));
    let mut reply = Vec::new();
    if asked == 0 {
        reply.number(port.into());
    }
    Ok(Some(reply))
}
/// The addresses for a host that the client names, as GatewayPorts says.
fn addresses(gateway: &[u8], host: &[u8]) -> io::Result<Vec<IpAddr>> {
    let near = [Ipv4Addr::LOCALHOST.into(), Ipv6Addr::LOCALHOST.into()];
    let all = [Ipv4Addr::UNSPECIFIED.into(), Ipv6Addr::UNSPECIFIED.into()];
    Ok(match (gateway, host) {
        (b"yes", _) => all.to_vec(),
        (b"clientspecified", b"" | b"*") => all.to_vec(),
        (b"clientspecified", b"localhost") => near.to_vec(),
        (b"clientspecified", host) => {
            let found = bu_inet::endpoints(host, 0)?;
            found.iter().map(SocketAddr::ip).collect()
        }
        (_, b"127.0.0.1") => near[..1].to_vec(),
        (_, b"::1") => near[1..].to_vec(),
        _ => near.to_vec(),
    })
}
/// One listener for each address that can be had. The first one chooses a port that is open.
fn listeners(visit: &Visit, host: &[u8], mut port: u16) -> io::Result<Vec<TcpListener>> {
    let mut found = Vec::new();
    let mut last = io::Error::from_raw_os_error(NOT_KNOWN);
    for address in addresses(visit.word("gatewayports"), host)? {
        let address = SocketAddr::new(address, port);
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
    if !allowed(visit, "allowstreamlocalforwarding", false)
        || !allowed(visit, "allowtcpforwarding", false)
    {
        refused(visit, "listen", place, None);
        return Ok(None);
    }
    let path = Path::new(bu_sys::os_str(place));
    let mask = std::str::from_utf8(visit.word("streamlocalbindmask")).ok();
    let mask = mask.and_then(|mask| u32::from_str_radix(mask, 8).ok());
    let unlink = visit.says_yes("streamlocalbindunlink");
    let made = as_user(&visit.account, || {
        let old = path.symlink_metadata();
        if unlink && old.is_ok_and(|old| old.file_type().is_socket()) {
            fs::remove_file(path)?;
        }
        bind(path, mask.unwrap_or(0o177))
    });
    match made {
        Ok(socket) => {
            ears.push(Ear {
                socket: Heard::Unix(socket),
                place: place.to_vec(),
                port: 0,
                kind: FROM_UNIX,
                // As in the original, the file stays, for StreamLocalBindUnlink of the next one.
                files: Vec::new(),
                account: visit.account.clone(),
            });
            Ok(Some(Vec::new()))
        }
        Err(error) => {
            let place = crate::config::shown(place);
            bu_sys::eprintln!("sshd: listen on {place}: {}", error_text(&error));
            Ok(None)
        }
    }
}
fn bind(path: &Path, mask: u32) -> io::Result<UnixListener> {
    let before = bu_sys::replace_umask(mask);
    let made = UnixListener::bind(path);
    bu_sys::replace_umask(before);
    let socket = made?;
    socket.set_nonblocking(true).map(|()| socket)
}

/// A socket that programs of the user find in SSH_AUTH_SOCK. Its directory is the user's alone.
pub fn agent(account: &Account) -> io::Result<(Ear, PathBuf)> {
    const LETTERS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    let mut name = String::from("/tmp/ssh-");
    for byte in bu_cipher::random::<12>()? {
        name.push(LETTERS[usize::from(byte) % LETTERS.len()].into());
    }
    let dir = PathBuf::from(name);
    let path = dir.join(format!("agent.{}", std::process::id()));
    let made = as_user(account, || {
        fs::DirBuilder::new().mode(0o700).create(&dir)?;
        bind(&path, 0o177).inspect_err(|_| drop(fs::remove_dir(&dir)))
    });
    let ear = Ear {
        socket: Heard::Unix(made?),
        place: Vec::new(),
        port: 0,
        kind: AGENT,
        files: vec![path.clone(), dir],
        account: account.clone(),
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
            let found: Vec<String> = found.iter().map(IpAddr::to_string).collect();
            found.join(" ")
        };
        assert_eq!(shown("no", "10.0.0.1"), "127.0.0.1 ::1");
        assert_eq!(shown("no", "::1"), "::1");
        assert_eq!(shown("yes", "localhost"), "0.0.0.0 ::");
        assert_eq!(shown("clientspecified", "10.0.0.1"), "10.0.0.1");
        assert_eq!(shown("clientspecified", ""), "0.0.0.0 ::");
        assert_eq!(shown("clientspecified", "localhost"), "127.0.0.1 ::1");
    }
}
