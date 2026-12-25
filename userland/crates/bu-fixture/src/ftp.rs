//! FTP from RFC 959, with EPSV and EPRT from RFC 2428 and SIZE and MDTM
//! from RFC 3659. Any user and password log in. The tree is read-only;
//! uploads stay in memory, visible to later sessions, for the server's
//! lifetime. Passive data uses the control port plus one; active data goes
//! only to the control connection's own address. TLS is as in RFC 4217.
use crate::fixture::Tree;
use bu_tls::fixture::{accept, Keep, Server, Site};
use std::{
    io::{self, BufRead, BufReader, Read, Write},
    net::{IpAddr, Ipv4Addr, Ipv6Addr, Shutdown, SocketAddr, TcpListener, TcpStream},
    sync::Mutex,
};

/// When a session gets TLS.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Cover {
    Never,
    Asked,
    Always,
}
pub(crate) struct Shared {
    tree: Mutex<Tree>,
    data: TcpListener,
    cover: Cover,
    keep: Keep,
    /// Whether names of `Odd` files count.
    odd: bool,
    /// Where a proxy listens, if each connection starts with what one gets.
    pub(crate) front: Option<TcpListener>,
}
impl Shared {
    pub(crate) fn new(tree: Tree, data: TcpListener) -> Self {
        Self {
            tree: Mutex::new(tree),
            data,
            cover: Cover::Never,
            keep: Keep::default(),
            odd: false,
            front: None,
        }
    }
    /// The server of the cases of curl, wget, and ftp.
    pub(crate) fn covered(data: TcpListener, cover: Cover) -> Self {
        Self {
            cover,
            odd: true,
            ..Self::new(files(), data)
        }
    }
    fn odd(&self, path: &str) -> Option<Odd> {
        Odd::named(path).filter(|_| self.odd)
    }
    fn secure(&self, stream: TcpStream) -> io::Result<Server> {
        let mut site = Site::default();
        site.keep = Some(&self.keep);
        accept(stream, &site)
    }
}

/// A file that no listing shows, because its transfer goes wrong.
#[derive(Clone, Copy, PartialEq)]
enum Odd {
    /// It is never there yet.
    Busy,
    /// The server gives up after a part of it.
    Cut,
    /// The server sends it only as fast as the client reads.
    Long,
    /// The server never answers on the data connection.
    Stall,
}
impl Odd {
    fn named(path: &str) -> Option<Self> {
        Some(match path {
            "busy" => Self::Busy,
            "cut" => Self::Cut,
            "long" => Self::Long,
            "stall" => Self::Stall,
            _ => return None,
        })
    }
    /// The size that the server tells.
    fn size(self) -> usize {
        match self {
            Self::Long => 16 << 20,
            _ => 9,
        }
    }
    fn bytes(self) -> Vec<u8> {
        let count = if self == Self::Cut { 4 } else { self.size() };
        b"01234567".iter().copied().cycle().take(count).collect()
    }
}

/// A connection, in the clear or with TLS.
enum Flow {
    Clear(TcpStream),
    Secure(Box<Server>),
}
impl Read for Flow {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Clear(stream) => stream.read(buf),
            Self::Secure(server) => server.read(buf),
        }
    }
}
impl Write for Flow {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        match self {
            Self::Clear(stream) => stream.write(bytes),
            Self::Secure(server) => server.write(bytes),
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

/// Resolve PATH against CWD, inside the root: `..` stops at the top.
pub(crate) fn resolve(cwd: &str, path: &str) -> String {
    let mut parts: Vec<&str> = if path.starts_with('/') {
        Vec::new()
    } else {
        cwd.split('/').filter(|p| !p.is_empty()).collect()
    };
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            p => parts.push(p),
        }
    }
    parts.join("/")
}

/// `*` and `?` in one name, for NLST patterns (mget, mdelete).
pub(crate) fn glob(pattern: &[u8], name: &[u8]) -> bool {
    match (pattern.first(), name.first()) {
        (None, None) => true,
        (Some(b'*'), _) => {
            glob(&pattern[1..], name) || (!name.is_empty() && glob(pattern, &name[1..]))
        }
        (Some(b'?'), Some(_)) => glob(&pattern[1..], &name[1..]),
        (Some(p), Some(n)) if p == n => glob(&pattern[1..], &name[1..]),
        _ => false,
    }
}

/// The entries directly inside DIR, sorted, each with its size (a
/// directory has no size).
pub(crate) fn children(tree: &Tree, dir: &str) -> Vec<(String, Option<usize>)> {
    let prefix = if dir.is_empty() {
        String::new()
    } else {
        format!("{dir}/")
    };
    let direct = |key: &String| {
        key.strip_prefix(&prefix)
            .filter(|rest| !rest.is_empty() && !rest.contains('/'))
            .map(str::to_owned)
    };
    let mut out: Vec<_> = tree
        .files
        .iter()
        .filter_map(|(k, v)| Some((direct(k)?, Some(v.len()))))
        .chain(tree.dirs.iter().filter_map(|k| Some((direct(k)?, None))))
        .collect();
    out.sort();
    out
}

pub(crate) fn listing(entries: &[(String, Option<usize>)], long: bool) -> Vec<u8> {
    let mut out = Vec::new();
    for (name, size) in entries {
        if long {
            let (mode, size) = match size {
                Some(n) => ("-rw-r--r--", *n),
                None => ("drwxr-xr-x", 4096),
            };
            out.extend(format!("{mode} 1 ftp ftp {size:>8} Jan 01  2026 {name}\r\n").bytes());
        } else {
            out.extend(format!("{name}\r\n").bytes());
        }
    }
    out
}

fn to_crlf(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    for &b in bytes {
        if b == b'\n' {
            out.push(b'\r');
        }
        out.push(b);
    }
    out
}

fn from_crlf(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len());
    for (i, &b) in bytes.iter().enumerate() {
        if b == b'\r' && bytes.get(i + 1) == Some(&b'\n') {
            continue;
        }
        out.push(b);
    }
    out
}

/// PORT h1,h2,h3,h4,p1,p2 (RFC 959) or EPRT |1|addr|port| (RFC 2428).
pub(crate) fn active(verb: &str, arg: &str) -> Option<SocketAddr> {
    if verb == "PORT" {
        let n: Vec<u8> = arg
            .split(',')
            .map(|s| s.trim().parse().ok())
            .collect::<Option<_>>()?;
        let [a, b, c, d, hi, lo] = n[..] else {
            return None;
        };
        return Some(SocketAddr::new(
            IpAddr::V4(Ipv4Addr::new(a, b, c, d)),
            u16::from_be_bytes([hi, lo]),
        ));
    }
    let delim = arg.chars().next()?;
    let mut parts = arg.split(delim).skip(1);
    let (family, host, port) = (parts.next()?, parts.next()?, parts.next()?);
    let ip = match family {
        "1" => IpAddr::V4(host.parse::<Ipv4Addr>().ok()?),
        "2" => IpAddr::V6(host.parse::<Ipv6Addr>().ok()?),
        _ => return None,
    };
    Some(SocketAddr::new(ip, port.parse().ok()?))
}

enum Data {
    None,
    Passive,
    Open(TcpStream),
    Active(SocketAddr),
}

/// Answer as a proxy that needs no login and connects to this server: with
/// CONNECT, or with SOCKS version 4 or 5. A PROXY line gets no answer, and the
/// result is false then, as no proxy is there.
fn front(mut stream: &TcpStream) -> io::Result<bool> {
    fn bytes(mut stream: &TcpStream, count: usize) -> io::Result<Vec<u8>> {
        let mut bytes = vec![0; count];
        stream.read_exact(&mut bytes).map(|()| bytes)
    }
    let byte = || bytes(stream, 1).map(|byte| byte[0]);
    let until = |end: &[u8]| {
        let mut text = Vec::new();
        while !text.ends_with(end) {
            text.push(byte()?);
        }
        Ok::<_, io::Error>(())
    };
    match byte()? {
        5 => {
            bytes(stream, byte()?.into())?;
            stream.write_all(&[5, 0])?;
            let size = match bytes(stream, 4)?[3] {
                1 => 4,
                4 => 16,
                _ => byte()?.into(),
            };
            bytes(stream, size + 2)?;
            stream.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0])
        }
        4 => {
            let ask = bytes(stream, 7)?;
            until(b"\0")?;
            // A name comes after an address that is none.
            if ask[3..6] == [0; 3] {
                until(b"\0")?;
            }
            stream.write_all(&[0, 90, 0, 0, 0, 0, 0, 0])
        }
        b'C' => {
            until(b"\r\n\r\n")?;
            stream.write_all(b"HTTP/1.1 200 Go on\r\n\r\n")
        }
        b'P' => return until(b"\r\n").map(|()| false),
        _ => Err(io::ErrorKind::InvalidData.into()),
    }?;
    Ok(true)
}

/// Close each data connection already waiting on the passive listener.
/// Sessions run one at a time, and a client that asked for passive mode and
/// connected without transferring (curl -I does) leaves its connection
/// queued; the next transfer would otherwise accept that dead connection
/// instead of its own client's. A client connects only after it reads the
/// PASV or EPSV reply, so anything queued before the reply is stale.
fn discard_waiting(listener: &TcpListener) -> io::Result<()> {
    listener.set_nonblocking(true)?;
    let result = loop {
        match listener.accept() {
            Ok(_) => continue,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => break Ok(()),
            Err(e) => break Err(e),
        }
    };
    listener.set_nonblocking(false)?;
    result
}

/// The directory and the files that the cases of curl, wget, and ftp read.
pub(crate) fn files() -> Tree {
    let mut tree = Tree::default();
    for (name, text) in [
        ("a", "a\n"),
        ("lines", "one\ntwo\n"),
        ("dir/b.txt", "bb\n"),
        ("dir/sub/c", "c\n"),
    ] {
        tree.files.insert(name.into(), text.into());
    }
    tree.dirs.extend(["dir".into(), "dir/sub".into()]);
    tree
}

/// Talk with one client. The result tells whether it said anything. The user
/// "wrong" cannot log in, "billed" needs an account, and "slow" gets no answer.
pub(crate) fn session(stream: TcpStream, shared: &Shared) -> io::Result<bool> {
    let peer = stream.peer_addr()?.ip().to_canonical();
    // Where the data connection comes, if it says the same at its start.
    let mut second = None;
    if let Some(proxy) = &shared.front {
        if stream.peek(&mut [0])? == 0 {
            return Ok(false);
        }
        second = Some(if front(&stream)? { proxy } else { &shared.data });
    }
    let mut input = Flow::Clear(stream.try_clone()?);
    if shared.cover == Cover::Always {
        if stream.peek(&mut [0])? == 0 {
            return Ok(false);
        }
        input = Flow::Secure(Box::new(shared.secure(stream.try_clone()?)?));
    }
    let mut input = BufReader::new(input);
    let mut private = false;
    if put(&mut input, b"220 Fixture FTP server ready.\r\n").is_err() {
        return Ok(false);
    }
    let mut cwd = String::new();
    let mut binary = false;
    let mut data = Data::None;
    let (mut user, mut rest, mut talked) = (String::new(), 0, false);
    let mut old = None;
    loop {
        let mut line = Vec::new();
        match input.by_ref().take(4096).read_until(b'\n', &mut line) {
            Ok(0) => return Ok(talked),
            Ok(_) => {}
            // Leaving with the greeting unread resets the connection.
            Err(_) if !talked => return Ok(false),
            Err(e) => return Err(e),
        }
        talked = true;
        let line = String::from_utf8_lossy(&line);
        let line = line.trim_end_matches(['\r', '\n']);
        let (verb, arg) = line.split_once(' ').unwrap_or((line, ""));
        let verb = verb.to_ascii_uppercase();
        let reply: Vec<u8> = match verb.as_str() {
            "USER" if arg == "wrong" => b"530 Not logged in.\r\n".to_vec(),
            "USER" => {
                user = arg.into();
                b"331 Password required.\r\n".to_vec()
            }
            "PASS" if user == "billed" => b"332 Account required.\r\n".to_vec(),
            "PASS" if user == "slow" => continue,
            "ACCT" if user == "billed" => format!("230 Welcome, {arg}.\r\n").into_bytes(),
            "PASS" => b"230 Login successful.\r\n".to_vec(),
            // Clients try the older name first, so refuse it here.
            "AUTH" if shared.cover == Cover::Asked && arg == "TLS" => {
                put(&mut input, b"234 Go on.\r\n")?;
                let secure = shared.secure(stream.try_clone()?)?;
                input = BufReader::new(Flow::Secure(Box::new(secure)));
                continue;
            }
            "PBSZ" if shared.cover != Cover::Never => b"200 OK.\r\n".to_vec(),
            "PROT" if shared.cover != Cover::Never => {
                private = arg == "P";
                b"200 OK.\r\n".to_vec()
            }
            "CCC" if matches!(input.get_ref(), Flow::Secure(_)) => {
                put(&mut input, b"200 OK.\r\n")?;
                if let Flow::Secure(server) = input.into_inner() {
                    server.close()?;
                }
                input = BufReader::new(Flow::Clear(stream.try_clone()?));
                // A client that closes TLS too sends one more record.
                if matches!(input.fill_buf()?.first(), Some(21 | 23)) {
                    let mut header = [0; 5];
                    input.read_exact(&mut header)?;
                    let size = u16::from_be_bytes([header[3], header[4]]);
                    let mut rest = vec![0; size.into()];
                    input.read_exact(&mut rest)?;
                }
                continue;
            }
            "PRET" => b"200 OK.\r\n".to_vec(),
            "REST" => match arg.parse() {
                Ok(at) => {
                    rest = at;
                    b"350 Restarting there.\r\n".to_vec()
                }
                Err(_) => b"501 Bad offset.\r\n".to_vec(),
            },
            "MKD" | "XMKD" => {
                let path = resolve(&cwd, arg);
                let reply = format!("257 \"/{path}\" created.\r\n").into_bytes();
                shared.tree.lock().unwrap().dirs.insert(path);
                reply
            }
            "RMD" => {
                let path = resolve(&cwd, arg);
                if shared.tree.lock().unwrap().dirs.remove(&path) {
                    b"250 Removed.\r\n".to_vec()
                } else {
                    b"550 No such directory.\r\n".to_vec()
                }
            }
            "RNFR" => {
                let path = resolve(&cwd, arg);
                old = Some(path).filter(|p| shared.tree.lock().unwrap().files.contains_key(p));
                match old {
                    Some(_) => b"350 Ready for the new name.\r\n".to_vec(),
                    None => b"550 No such file.\r\n".to_vec(),
                }
            }
            "RNTO" => {
                let mut tree = shared.tree.lock().unwrap();
                match old.take().and_then(|path| tree.files.remove(&path)) {
                    Some(bytes) => {
                        tree.files.insert(resolve(&cwd, arg), bytes);
                        b"250 Renamed.\r\n".to_vec()
                    }
                    None => b"503 Use RNFR first.\r\n".to_vec(),
                }
            }
            "SITE" => format!("200 Done: {arg}.\r\n").into_bytes(),
            "STAT" => b"211-Status:\r\n Nothing goes on.\r\n211 End\r\n".to_vec(),
            "HELP" => format!("214 No help for {arg:?}.\r\n").into_bytes(),
            "ACCT" | "NOOP" | "MODE" | "STRU" | "ALLO" => b"200 OK.\r\n".to_vec(),
            "OPTS" => b"200 OK.\r\n".to_vec(),
            "SYST" => b"215 UNIX Type: L8\r\n".to_vec(),
            "FEAT" => b"211-Features:\r\n EPSV\r\n PASV\r\n SIZE\r\n MDTM\r\n211 End\r\n".to_vec(),
            "PWD" | "XPWD" => format!("257 \"/{cwd}\" is the current directory.\r\n").into_bytes(),
            "TYPE" => {
                binary = arg.eq_ignore_ascii_case("I") || arg.eq_ignore_ascii_case("L 8");
                format!("200 Type set to {}.\r\n", if binary { "I" } else { "A" }).into_bytes()
            }
            "CWD" | "XCWD" | "CDUP" | "XCUP" => {
                let target = resolve(&cwd, if verb.ends_with("UP") { ".." } else { arg });
                if target.is_empty() || shared.tree.lock().unwrap().dirs.contains(&target) {
                    cwd = target;
                    b"250 Directory changed.\r\n".to_vec()
                } else {
                    b"550 No such directory.\r\n".to_vec()
                }
            }
            "PASV" => match shared.data.local_addr()? {
                SocketAddr::V4(a) => {
                    discard_waiting(&shared.data)?;
                    data = Data::Passive;
                    let [h1, h2, h3, h4] = a.ip().octets();
                    let [p1, p2] = a.port().to_be_bytes();
                    format!("227 Entering Passive Mode ({h1},{h2},{h3},{h4},{p1},{p2}).\r\n")
                        .into_bytes()
                }
                SocketAddr::V6(_) => b"522 Use EPSV.\r\n".to_vec(),
            },
            "EPSV" => {
                discard_waiting(&shared.data)?;
                data = Data::Passive;
                let port = shared.data.local_addr()?.port();
                format!("229 Entering Extended Passive Mode (|||{port}|).\r\n").into_bytes()
            }
            // The data connection goes only to the host the control
            // connection came from, so no client can aim the server at
            // another host (RFC 2577's bounce attack).
            "PORT" | "EPRT" => match active(&verb, arg) {
                Some(addr) if addr.ip().to_canonical() == peer => {
                    data = Data::Active(addr);
                    format!("200 {verb} command successful.\r\n").into_bytes()
                }
                Some(_) => b"501 Data address must be the client's own.\r\n".to_vec(),
                None => b"501 Bad address.\r\n".to_vec(),
            },
            "SIZE" | "MDTM" => {
                let path = resolve(&cwd, arg);
                let tree = shared.tree.lock().unwrap();
                let size = tree.files.get(&path).map(Vec::len);
                match size.or_else(|| shared.odd(&path).map(Odd::size)) {
                    Some(size) if verb == "SIZE" => format!("213 {size}\r\n").into_bytes(),
                    Some(_) => b"213 20260101000000\r\n".to_vec(),
                    None => b"550 No such file.\r\n".to_vec(),
                }
            }
            "DELE" => {
                let path = resolve(&cwd, arg);
                let mut tree = shared.tree.lock().unwrap();
                if tree.files.remove(&path).is_some() {
                    b"250 Deleted.\r\n".to_vec()
                } else {
                    b"550 No such file.\r\n".to_vec()
                }
            }
            "LIST" | "NLST" | "RETR" | "STOR" | "STOU" | "APPE" => {
                let odd = shared.odd(&resolve(&cwd, arg)).filter(|_| verb == "RETR");
                let payload = match transfer(&verb, arg, &cwd, binary, shared) {
                    Ok(payload) => payload,
                    Err(reply) => {
                        put(&mut input, reply)?;
                        continue;
                    }
                };
                let data = std::mem::replace(&mut data, Data::None);
                if matches!(data, Data::None) {
                    put(&mut input, b"425 Use PORT or PASV first.\r\n")?;
                    continue;
                }
                let waits = matches!(data, Data::Passive);
                let begins: &[u8] = b"150 Opening data connection.\r\n";
                let connection = match data {
                    Data::Active(addr) => TcpStream::connect(addr)?,
                    Data::Open(stream) => stream,
                    // Another server can be the one that connects, once the
                    // client knows that this one waits.
                    _ => {
                        put(&mut input, begins)?;
                        shared.data.accept()?.0
                    }
                };
                connection.set_read_timeout(Some(crate::fixture::IDLE))?;
                connection.set_write_timeout(Some(crate::fixture::IDLE))?;
                if !waits {
                    put(&mut input, begins)?;
                }
                if odd == Some(Odd::Stall) {
                    // The client gives up first.
                    let _ = io::copy(&mut &connection, &mut io::sink());
                    continue;
                }
                let mut connection = if private {
                    let server = shared.secure(connection)?;
                    if !server.resumed {
                        // Anyone could be there, as some servers say.
                        server.close()?;
                        put(&mut input, b"522 Take up the session.\r\n")?;
                        continue;
                    }
                    Flow::Secure(Box::new(server))
                } else {
                    Flow::Clear(connection)
                };
                if let Some(bytes) = payload {
                    let from = std::mem::take(&mut rest).min(bytes.len());
                    // A client that wants only a part closes early.
                    let sent = connection.write_all(&bytes[from..]);
                    let closed = match connection {
                        Flow::Clear(stream) => stream.shutdown(Shutdown::Write),
                        Flow::Secure(server) => server.close(),
                    };
                    if sent.is_err() || odd == Some(Odd::Cut) {
                        put(&mut input, b"426 Transfer aborted.\r\n")?;
                        continue;
                    }
                    closed?;
                } else {
                    let mut bytes = Vec::new();
                    (&mut connection).take(16 << 20).read_to_end(&mut bytes)?;
                    if let Flow::Secure(server) = connection {
                        server.close()?;
                    }
                    let bytes = if binary { bytes } else { from_crlf(&bytes) };
                    let mut path = resolve(&cwd, arg);
                    let mut tree = shared.tree.lock().unwrap();
                    while verb == "STOU" && tree.files.contains_key(&path) {
                        path += "1";
                    }
                    let file = tree.files.entry(path).or_default();
                    if verb == "STOR" {
                        file.clear();
                    }
                    file.extend(bytes);
                }
                b"226 Transfer complete.\r\n".to_vec()
            }
            "QUIT" => {
                put(&mut input, b"221 Goodbye.\r\n")?;
                return Ok(true);
            }
            _ => b"502 Command not implemented.\r\n".to_vec(),
        };
        put(&mut input, &reply)?;
        // The proxy has to answer before the next command.
        if let (Data::Passive, Some(second)) = (&data, second) {
            let stream = second.accept()?.0;
            front(&stream)?;
            data = Data::Open(stream);
        }
    }
}
fn put(input: &mut BufReader<Flow>, text: &[u8]) -> io::Result<()> {
    input.get_mut().write_all(text)
}

/// The bytes to send for LIST, NLST, and RETR, or a request to receive, for STOR.
fn transfer(
    verb: &str,
    arg: &str,
    cwd: &str,
    binary: bool,
    shared: &Shared,
) -> Result<Option<Vec<u8>>, &'static [u8]> {
    let tree = shared.tree.lock().unwrap();
    // ls -l and dir send options before the path; the listing ignores them.
    let arg: Vec<&str> = arg
        .split(' ')
        .filter(|w| !w.is_empty() && !w.starts_with('-'))
        .collect();
    let arg = arg.join(" ");
    match verb {
        "RETR" => {
            let path = resolve(cwd, &arg);
            let odd = match shared.odd(&path) {
                Some(Odd::Busy) => return Err(b"450 Not yet.\r\n"),
                odd => odd.map(Odd::bytes),
            };
            let bytes = tree.files.get(&path).or(odd.as_ref());
            let bytes = bytes.ok_or(&b"550 No such file.\r\n"[..])?;
            Ok(Some(if binary {
                bytes.clone()
            } else {
                to_crlf(bytes)
            }))
        }
        "STOR" | "STOU" | "APPE" if arg.is_empty() => Err(b"501 Missing file name.\r\n"),
        "STOR" | "STOU" | "APPE" => Ok(None),
        _ => {
            let (dir, pattern) = match arg.rsplit_once('/') {
                _ if arg.is_empty() => (cwd.to_owned(), None),
                _ if tree.dirs.contains(&resolve(cwd, &arg)) => (resolve(cwd, &arg), None),
                Some((dir, name)) => (resolve(cwd, dir), Some(name.to_owned())),
                None => (cwd.to_owned(), Some(arg.clone())),
            };
            if !dir.is_empty() && !tree.dirs.contains(&dir) {
                return Err(b"550 No such directory.\r\n");
            }
            let mut entries = children(&tree, &dir);
            if let Some(pattern) = pattern {
                entries.retain(|(name, _)| glob(pattern.as_bytes(), name.as_bytes()));
                if entries.is_empty() {
                    return Err(b"550 No files found.\r\n");
                }
            }
            Ok(Some(listing(&entries, verb == "LIST")))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_stay_inside_the_root() {
        assert_eq!(resolve("a/b", "../c"), "a/c");
        assert_eq!(resolve("a", "/../../x"), "x");
        assert_eq!(resolve("", ".."), "");
    }

    #[test]
    fn listings_and_patterns() {
        let mut tree = Tree::default();
        tree.files.insert("b.txt".into(), b"bb".to_vec());
        tree.files.insert("d/inner".into(), b"i".to_vec());
        tree.dirs.insert("d".into());
        let entries = children(&tree, "");
        assert_eq!(entries, [("b.txt".into(), Some(2)), ("d".into(), None)]);
        assert_eq!(
            listing(&entries, true),
            b"-rw-r--r-- 1 ftp ftp        2 Jan 01  2026 b.txt\r\ndrwxr-xr-x 1 ftp ftp     4096 Jan 01  2026 d\r\n"
        );
        assert!(glob(b"*.t?t", b"b.txt") && !glob(b"*.dat", b"b.txt"));
        assert_eq!(to_crlf(b"a\nb"), b"a\r\nb");
        assert_eq!(from_crlf(b"a\r\nb\r"), b"a\nb\r");
    }

    /// A client that opens a passive data connection and does not transfer
    /// (curl -I does) must not leave it for the next transfer.
    #[test]
    fn an_unused_data_connection_is_discarded() {
        let control = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let data = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let mut tree = Tree::default();
        tree.files.insert("f".into(), b"body".to_vec());
        let (address, port) = (control.local_addr().unwrap(), data.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let shared = Shared::new(tree, data);
            for _ in 0..2 {
                session(control.accept().unwrap().0, &shared).unwrap();
            }
        });
        let talk = |lines: &[&str]| {
            let stream = TcpStream::connect(address).unwrap();
            let mut reader = BufReader::new(&stream);
            let mut reply = String::new();
            reader.read_line(&mut reply).unwrap();
            let mut body = Vec::new();
            for line in lines {
                (&stream)
                    .write_all(format!("{line}\r\n").as_bytes())
                    .unwrap();
                reply.clear();
                reader.read_line(&mut reply).unwrap();
                if *line == "PASV" {
                    let stale = TcpStream::connect(port).unwrap();
                    drop(stale);
                } else if *line == "EPSV" {
                    let mut fresh = TcpStream::connect(port).unwrap();
                    fresh
                        .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                        .unwrap();
                    (&stream).write_all(b"RETR f\r\n").unwrap();
                    fresh.read_to_end(&mut body).unwrap();
                }
            }
            // Read the remaining replies until the server closes, so closing
            // with unread replies does not reset the server's last write.
            reader.read_to_end(&mut Vec::new()).unwrap();
            body
        };
        assert!(talk(&["PASV", "QUIT"]).is_empty());
        assert_eq!(talk(&["EPSV", "QUIT"]), b"body");
        server.join().unwrap();
    }

    /// PORT and EPRT name the data address; only the control connection's
    /// own peer is accepted, so the server cannot be aimed at another host.
    #[test]
    fn active_data_goes_only_to_the_control_peer() {
        let control = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let passive = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let client_data = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let mut tree = Tree::default();
        tree.files.insert("f".into(), b"body".to_vec());
        let address = control.local_addr().unwrap();
        let server = std::thread::spawn(move || {
            let shared = Shared::new(tree, passive);
            session(control.accept().unwrap().0, &shared).unwrap();
        });
        let stream = TcpStream::connect(address).unwrap();
        let mut reader = BufReader::new(&stream);
        let mut reply = String::new();
        reader.read_line(&mut reply).unwrap();
        let mut ask = |line: &str| {
            (&stream)
                .write_all(format!("{line}\r\n").as_bytes())
                .unwrap();
            let mut reply = String::new();
            reader.read_line(&mut reply).unwrap();
            reply
        };
        let [p1, p2] = client_data.local_addr().unwrap().port().to_be_bytes();
        let port = client_data.local_addr().unwrap().port();
        for refused in [
            "PORT 192,0,2,1,4,1".to_owned(),
            "PORT 10,0,2,15,4,1".to_owned(),
            "EPRT |1|192.0.2.1|1025|".to_owned(),
            format!("EPRT |2|::1|{port}|"),
        ] {
            assert_eq!(
                ask(&refused),
                "501 Data address must be the client's own.\r\n",
                "{refused}"
            );
        }
        // A refused PORT leaves no active address behind.
        assert_eq!(ask("RETR f"), "425 Use PORT or PASV first.\r\n");
        assert_eq!(
            ask(&format!("PORT 127,0,0,1,{p1},{p2}")),
            "200 PORT command successful.\r\n"
        );
        assert_eq!(ask("RETR f"), "150 Opening data connection.\r\n");
        let mut body = Vec::new();
        client_data
            .accept()
            .unwrap()
            .0
            .read_to_end(&mut body)
            .unwrap();
        assert_eq!(body, b"body");
        // The transfer's own reply is the next line, ahead of QUIT's.
        assert_eq!(ask("QUIT"), "226 Transfer complete.\r\n");
        server.join().unwrap();
    }

    #[test]
    fn active_addresses() {
        assert_eq!(
            active("PORT", "127,0,0,1,4,1"),
            Some(SocketAddr::new(Ipv4Addr::LOCALHOST.into(), 1025))
        );
        assert_eq!(active("EPRT", "|2|::1|80|").unwrap().port(), 80);
        assert_eq!(active("PORT", "1,2,3"), None);
    }
}
