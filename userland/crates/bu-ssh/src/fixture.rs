//! A server for tests, with files in memory. It has the other half of each exchange,
//! the logins, SFTP, and the program of scp.
use super::{
    channel::{ASK, CLOSE, EOF, OPEN, OPENED, WINDOW, YES},
    host::{self, Kind},
    login::{ANSWER, ASKED, CHANGE, FAILURE, KEY_FITS, REQUEST, SUCCESS},
    sftp::{self, number as sftp_number, Attributes},
    transport::{
        number::{EXT_INFO, SERVICE_ACCEPT, SERVICE_REQUEST},
        Own, Transport,
    },
    wire::{names, Fields, Put},
    Error, Key, Line, Link, Offer, Result, Session, Stream,
};
use std::{
    collections::{BTreeMap, HashMap},
    os::fd::OwnedFd,
    sync::{Arc, Mutex},
    time::Duration,
};

const ODD: Error = Error::Wrong("something that a client does not send");

/// What a path is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Node {
    Dir,
    File(Vec<u8>),
    Link(Vec<u8>),
}
#[derive(Clone, Debug)]
pub struct Item {
    pub node: Node,
    pub mode: u32,
    pub times: (u32, u32),
    pub owner: (u32, u32),
}
/// The files of the server, by their whole paths without a slash in front.
pub type Disk = BTreeMap<Vec<u8>, Item>;

/// A server with one user.
pub struct Site {
    /// The keys of the host, in the order of the kinds that it likes best.
    pub keys: Vec<Arc<Key>>,
    pub user: Vec<u8>,
    pub password: Vec<u8>,
    /// Another password, which is good for nothing but to change it to that one, and what the
    /// server says about that.
    pub old: Vec<u8>,
    pub wish: &'static [u8],
    /// The public keys that log the user in.
    pub lets: Vec<Vec<u8>>,
    /// The methods that the server names.
    pub methods: &'static str,
    /// The directory after the login, without a slash in front.
    pub home: Vec<u8>,
    pub disk: Mutex<Disk>,
    /// Whether the server tells about a path, and not only about an open file.
    pub paths: bool,
    /// Whether it tells about an open file.
    pub handles: bool,
    /// Whether it tells the sizes of files.
    pub sizes: bool,
    /// Whether it tells that of an open file.
    pub open_sizes: bool,
    /// Whether it gives the bytes of an open file.
    pub reads: bool,
    /// What another client puts in the place of the next file as soon as that is open.
    pub swap: Mutex<Option<Vec<u8>>>,
    pub offer: fn() -> Offer,
}
impl Site {
    /// A server with these keys, and with nothing but an empty home.
    pub fn new(keys: Vec<Key>) -> Self {
        let site = Self {
            keys: keys.into_iter().map(Arc::new).collect(),
            user: b"user".to_vec(),
            password: b"secret".to_vec(),
            old: Vec::new(),
            wish: b"",
            lets: Vec::new(),
            methods: "publickey,password,keyboard-interactive",
            home: b"home/user".to_vec(),
            disk: Mutex::default(),
            paths: true,
            handles: true,
            sizes: true,
            open_sizes: true,
            reads: true,
            swap: Mutex::default(),
            offer: Offer::default,
        };
        for dir in [&b""[..], b"home", b"home/user"] {
            site.put(dir, Node::Dir, 0o755);
        }
        site
    }
    pub fn put(&self, path: &[u8], node: Node, mode: u32) {
        self.disk().insert(path.to_vec(), item(node, mode));
    }
    pub fn disk(&self) -> std::sync::MutexGuard<'_, Disk> {
        self.disk.lock().unwrap_or_else(|e| e.into_inner())
    }
}
/// A key of a host for tests, which everyone knows.
pub fn known_key(kind: Kind) -> Option<Key> {
    let name = kind.curve().map(|(name, _)| name);
    let private = match name {
        Some(name) => bu_cipher::private::Private::Curve(name, name.secret(&[5; 80])),
        None if kind == Kind::Ed25519 => {
            bu_cipher::private::Private::Edwards(bu_cipher::edwards::Name::Ed25519, vec![7; 32])
        }
        None => return None,
    };
    Key::new(private)
}
fn item(node: Node, mode: u32) -> Item {
    // The first of January 2026.
    const DAY: u32 = 1767225600;
    Item {
        node,
        mode,
        times: (DAY, DAY),
        owner: (1000, 1000),
    }
}

/// One end of a connection.
pub(crate) fn line(stream: impl Into<OwnedFd>) -> Line {
    Line::new(stream.into(), None).unwrap()
}
/// Serve one client until it leaves, or says nothing for a minute.
pub fn serve(stream: impl Into<OwnedFd>, site: &Site) -> Result<()> {
    let stream = line(stream);
    stream.be_patient(Some(Duration::from_secs(60)));
    match attend(stream, site) {
        Err(Error::Left(..) | Error::Cut) => Ok(()),
        result => result,
    }
}
/// One end of a connection on which the user is logged in, without a login.
pub(crate) fn inner<S: Stream>(stream: S, serves: bool, limit: u64) -> Result<Transport<S>> {
    let offer = Offer {
        limit,
        ..Offer::default()
    };
    let mut line = Transport::new(stream, offer);
    line.serves = serves;
    if serves {
        let key = known_key(Kind::Ed25519).ok_or(ODD)?;
        line.own = vec![Own::new(Arc::new(key))];
        line.versions.swap(0, 1);
    }
    line.greet()?;
    line.exchange(None)?;
    line.enter();
    Ok(line)
}
/// One end of a connection whose ends both write `count` messages of 32 KB at once, with new keys
/// after `limit` bytes. The result is how often they agreed on keys.
pub fn crowd<S: Stream>(stream: S, serves: bool, count: u32, limit: u64) -> Result<u32> {
    let mut link = Link(inner(stream, serves, limit)?);
    let mut message = vec![100; 32 << 10];
    let (mut sent, mut came) = (0, 0);
    // Each one comes once, and in its place.
    let mut take = |link: &mut Link<S>, message: Vec<u8>| {
        assert_eq!(message[1..5], u32::to_be_bytes(came));
        came += 1;
        link.done(message);
        came == count
    };
    let mut all = count == 0;
    loop {
        while sent < count && link.waiting() < 256 << 10 {
            message[1..5].copy_from_slice(&sent.to_be_bytes());
            link.say(&message)?;
            sent += 1;
        }
        if sent == count && all {
            link.flush()?;
            return Ok(link.0.rounds);
        }
        if link.due() && sent < count {
            link.renew()?;
            continue;
        }
        link.push()?;
        while let Some(message) = link.come()? {
            all = take(&mut link, message);
        }
        // The other end can be gone once both have all.
        if sent == count && all || link.fill()? {
            continue;
        }
        if link.waiting() > 0 {
            link.0.stream.either()?;
        } else if sent == count && !all {
            let message = link.recv()?;
            all = take(&mut link, message);
        }
    }
}
fn attend<S: Stream>(stream: S, site: &Site) -> Result<()> {
    let mut offer = (site.offer)();
    offer.hosts = site.keys.iter().map(|key| key.kind()).collect();
    let mut line = Transport::new(stream, offer);
    line.serves = true;
    line.own = site.keys.iter().cloned().map(Own::new).collect();
    // The name has another end than the one of the client, which cannot take one for
    // the other then.
    line.versions[1] = [&line.versions[0][..], b" test"].concat();
    line.greet()?;
    line.exchange(None)?;
    let mut message = vec![EXT_INFO];
    message.number(1);
    message.string(b"server-sig-algs");
    message.string(b"ssh-ed25519,ecdsa-sha2-nistp256,rsa-sha2-512,rsa-sha2-256");
    line.send(&message)?;
    inside(line, site)
}
/// Go on once there are keys, or without them.
pub(crate) fn inside<S: Stream>(mut line: Transport<S>, site: &Site) -> Result<()> {
    if !login(&mut line, site)? {
        return Ok(());
    }
    let mut session = Session::new(line);
    loop {
        let (how, what) = begin(&mut session)?;
        let status = match &how[..] {
            b"subsystem" if what == b"sftp" => Files::new(site).serve(&mut session),
            b"exec" => copy(&mut session, site, &what),
            _ => Err(ODD),
        }?;
        session.over(status)?;
    }
}
fn login<S: Stream>(line: &mut Transport<S>, site: &Site) -> Result<bool> {
    let message = line.recv()?;
    if message[0] != SERVICE_REQUEST {
        return Err(ODD);
    }
    let mut reply = vec![SERVICE_ACCEPT];
    reply.string(b"ssh-userauth");
    line.send(&reply)?;
    loop {
        let message = line.recv()?;
        if message[0] != REQUEST {
            return Err(ODD);
        }
        let mut fields = Fields(&message[1..]);
        let known = fields.string()? == site.user;
        fields.string()?;
        let method = fields.string()?;
        let named = names(site.methods.as_bytes()).any(|name| name == method);
        let good = match method {
            _ if !named => false,
            b"password" => {
                let changes = fields.flag()?;
                let given = fields.string()?;
                let old = !site.old.is_empty() && given == site.old;
                let fresh = if changes { fields.string()? } else { b"" };
                if old && fresh != site.password {
                    let mut reply = vec![CHANGE];
                    reply.string(site.wish);
                    reply.string(b"");
                    line.send(&reply)?;
                    continue;
                }
                old || !changes && given == site.password
            }
            b"keyboard-interactive" => {
                let mut ask = vec![ASKED];
                ask.string(b"");
                ask.string(b"");
                ask.string(b"");
                ask.number(1);
                ask.string(b"Password: ");
                ask.push(0);
                line.send(&ask)?;
                let reply = line.recv()?;
                let mut fields = Fields(&reply[1..]);
                if reply[0] != ANSWER || fields.number()? != 1 {
                    return Err(ODD);
                }
                fields.string()? == site.password
            }
            b"publickey" => {
                let signed = fields.flag()?;
                let algorithm = fields.string()?;
                let key = fields.string()?;
                let fits = site.lets.iter().any(|one| one == key);
                if fits && !signed {
                    let mut reply = vec![KEY_FITS];
                    reply.string(algorithm);
                    reply.string(key);
                    line.send(&reply)?;
                    continue;
                }
                let mut told = Vec::new();
                told.string(&line.session);
                told.extend(&message[..message.len() - fields.0.len()]);
                fits && host::check(key, algorithm, &told, fields.string()?).is_ok()
            }
            _ => false,
        };
        if good && known {
            line.send(&[SUCCESS])?;
            line.enter();
            return Ok(true);
        }
        let mut reply = vec![FAILURE];
        reply.string(site.methods.as_bytes());
        reply.push(0);
        line.send(&reply)?;
    }
}
/// Wait until the client opens a channel and says what for.
fn begin<S: Stream>(session: &mut Session<S>) -> Result<(Vec<u8>, Vec<u8>)> {
    let mut peer = 0;
    loop {
        let message = session.line.recv()?;
        let mut fields = Fields(&message[1..]);
        match message[0] {
            OPEN => {
                fields.string()?;
                peer = fields.number()?;
                let own = session.opened(peer, fields.number()?, fields.number()?);
                let mut reply = vec![OPENED];
                for number in [&[peer][..], &own].concat() {
                    reply.number(number);
                }
                session.line.send(&reply)?;
            }
            ASK => {
                fields.number()?;
                let how = fields.string()?.to_vec();
                fields.flag()?;
                let what = fields.string()?.to_vec();
                let mut reply = vec![YES];
                reply.number(peer);
                session.line.send(&reply)?;
                return Ok((how, what));
            }
            WINDOW | EOF | CLOSE => {}
            _ => return Err(ODD),
        }
    }
}

/// The last part of a path, and what is ahead of it.
fn split(path: &[u8]) -> (&[u8], &[u8]) {
    match path.iter().rposition(|b| *b == b'/') {
        Some(at) => (&path[..at], &path[at + 1..]),
        None => (b"", path),
    }
}
impl Site {
    /// The path of a name on the disk, which begins at the home.
    fn path(&self, name: &[u8]) -> Vec<u8> {
        let whole = match name.first() {
            Some(b'/') => name.to_vec(),
            _ => [&self.home[..], b"/", name].concat(),
        };
        let mut parts: Vec<&[u8]> = Vec::new();
        for part in whole.split(|b| *b == b'/') {
            match part {
                b"" | b"." => {}
                b".." => drop(parts.pop()),
                part => parts.push(part),
            }
        }
        parts.join(&b'/')
    }
    /// The same after the links of it, or None for too many.
    fn follow(&self, disk: &Disk, name: &[u8]) -> Option<Vec<u8>> {
        let mut path = self.path(name);
        for _ in 0..8 {
            let Some(Item {
                node: Node::Link(target),
                ..
            }) = disk.get(&path)
            else {
                return Some(path);
            };
            let whole = match target.first() {
                Some(b'/') => target.clone(),
                _ => [b"/", split(&path).0, b"/", target].concat(),
            };
            path = self.path(&whole);
        }
        None
    }
}
const GONE: u32 = sftp::MISSING;
const FAILED: u32 = 4;
fn attributes(item: &Item) -> Attributes {
    let (size, kind) = match &item.node {
        Node::Dir => (4096, 0o040000),
        Node::File(bytes) => (bytes.len(), 0o100000),
        Node::Link(target) => (target.len(), 0o120000),
    };
    Attributes {
        size: Some(size as u64),
        owner: Some(item.owner),
        mode: Some(kind | item.mode),
        times: Some(item.times),
    }
}
/// A line of a long listing.
fn long(name: &[u8], item: &Item) -> Vec<u8> {
    let kind = match item.node {
        Node::Dir => 'd',
        Node::File(_) => '-',
        Node::Link(_) => 'l',
    };
    let mut line = String::from(kind);
    for i in (0..9).rev() {
        let letter = ['x', 'w', 'r'][i % 3];
        line.push(if item.mode >> i & 1 != 0 { letter } else { '-' });
    }
    let size = attributes(item).size.unwrap_or_default();
    line += &format!("    1 user     user     {size:>8} Jan  1  2026 ");
    [line.as_bytes(), name].concat()
}

/// What a request of SFTP comes to.
enum Said {
    Status(u32),
    Handle(u32),
    Data(Vec<u8>),
    Names(Vec<(Vec<u8>, Vec<u8>, Attributes)>),
    Known(Attributes),
}
/// The open files of a session: the path, and whether writes go to the end of it.
struct Files<'a> {
    site: &'a Site,
    open: HashMap<u32, (Vec<u8>, bool)>,
    /// The entries of open directories that no one has read.
    dirs: HashMap<u32, Vec<Vec<u8>>>,
    last: u32,
}
impl<'a> Files<'a> {
    fn new(site: &'a Site) -> Self {
        Self {
            site,
            open: HashMap::new(),
            dirs: HashMap::new(),
            last: 0,
        }
    }
    fn serve<S: Stream>(mut self, session: &mut Session<S>) -> Result<u32> {
        loop {
            let Some(size) = session.wait(4)?.first_chunk::<4>().copied() else {
                return Ok(0);
            };
            let size = u32::from_be_bytes(size) as usize;
            let there = session.wait(4 + size)?;
            let message = there.get(4..4 + size).ok_or(Error::Cut)?.to_vec();
            session.done(4 + size)?;
            let mut fields = Fields(&message[1..]);
            let id = fields.number()?;
            let mut reply = Vec::new();
            if message[0] == sftp_number::INIT {
                reply.push(sftp_number::VERSION);
                reply.number(3);
            } else {
                match self.request(message[0], &mut fields)? {
                    Said::Status(code) => {
                        reply.push(sftp_number::STATUS);
                        reply.number(id);
                        reply.number(code);
                        reply.string(sftp::text(code).as_bytes());
                        reply.string(b"");
                    }
                    Said::Handle(handle) => {
                        reply.push(sftp_number::HANDLE);
                        reply.number(id);
                        reply.string(&handle.to_be_bytes());
                    }
                    Said::Data(bytes) => {
                        reply.push(sftp_number::DATA);
                        reply.number(id);
                        reply.string(&bytes);
                    }
                    Said::Names(all) => {
                        reply.push(sftp_number::NAME);
                        reply.number(id);
                        reply.number(all.len() as u32);
                        for (name, long, attributes) in all {
                            reply.string(&name);
                            reply.string(&long);
                            attributes.write(&mut reply);
                        }
                    }
                    Said::Known(attributes) => {
                        reply.push(sftp_number::ATTRS);
                        reply.number(id);
                        attributes.write(&mut reply);
                    }
                }
            }
            let mut whole = Vec::new();
            whole.string(&reply);
            session.write(&whole)?;
        }
    }
    fn handle(&mut self) -> u32 {
        self.last += 1;
        self.last
    }
    fn request(&mut self, kind: u8, fields: &mut Fields) -> Result<Said> {
        use sftp_number::*;
        let site = self.site;
        let mut disk = site.disk();
        let number = |handle: &[u8]| match handle.first_chunk::<4>() {
            Some(handle) => u32::from_be_bytes(*handle),
            None => 0,
        };
        let first = fields.string()?;
        let whole = |disk: &Disk| site.follow(disk, first).unwrap_or_default();
        Ok(match kind {
            OPEN => {
                let how = fields.number()?;
                let attributes = Attributes::read(fields)?;
                let path = whole(&disk);
                match disk.get_mut(&path) {
                    Some(item) => {
                        let Node::File(bytes) = &mut item.node else {
                            return Ok(Said::Status(FAILED));
                        };
                        let bits = if how & sftp::WRITES != 0 {
                            0o200
                        } else {
                            0o400
                        };
                        if item.mode & bits == 0 {
                            return Ok(Said::Status(3));
                        }
                        if how & sftp::EMPTIES != 0 {
                            bytes.clear();
                        }
                    }
                    None => {
                        let above = disk.get(split(&path).0);
                        let there = above.is_some_and(|item| item.node == Node::Dir);
                        if how & sftp::CREATES == 0 || !there {
                            return Ok(Said::Status(GONE));
                        }
                        let mode = attributes.mode.unwrap_or(0o666) & 0o777;
                        disk.insert(path.clone(), item(Node::File(Vec::new()), mode));
                    }
                }
                let handle = self.handle();
                let path = match site.swap.lock().unwrap_or_else(|e| e.into_inner()).take() {
                    Some(new) => {
                        // The open one has no name any more.
                        let away = [&path[..], b"\0"].concat();
                        let new = item(Node::File(new), 0o644);
                        if let Some(old) = disk.insert(path, new) {
                            disk.insert(away.clone(), old);
                        }
                        away
                    }
                    None => path,
                };
                self.open.insert(handle, (path, how & sftp::APPENDS != 0));
                Said::Handle(handle)
            }
            OPENDIR => {
                let path = whole(&disk);
                match disk.get(&path).map(|item| &item.node) {
                    Some(Node::Dir) => {}
                    Some(_) => return Ok(Said::Status(FAILED)),
                    None => return Ok(Said::Status(GONE)),
                }
                let under = disk.keys().filter(|key| {
                    !key.is_empty() && split(key).0 == path && !split(key).1.is_empty()
                });
                let mut all = vec![[&path[..], b"/."].concat(), [&path[..], b"/.."].concat()];
                all.extend(under.cloned());
                let handle = self.handle();
                self.dirs.insert(handle, all);
                Said::Handle(handle)
            }
            READDIR => {
                let Some(left) = self.dirs.get_mut(&number(first)) else {
                    return Ok(Said::Status(FAILED));
                };
                if left.is_empty() {
                    return Ok(Said::Status(1));
                }
                let some = left.drain(..left.len().min(20)).map(|path| {
                    let name = split(&path).1.to_vec();
                    let item = disk[&site.path(&[b"/", &path[..]].concat())].clone();
                    let long = long(&name, &item);
                    (name, long, attributes(&item))
                });
                Said::Names(some.collect())
            }
            READ if !site.reads => Said::Status(FAILED),
            READ => {
                let (from, size) = (fields.long()? as usize, fields.number()? as usize);
                let file = self.open.get(&number(first));
                let Some(Node::File(bytes)) = file
                    .and_then(|(path, _)| disk.get(path))
                    .map(|item| &item.node)
                else {
                    return Ok(Said::Status(FAILED));
                };
                match bytes.get(from..).filter(|rest| !rest.is_empty()) {
                    Some(rest) => Said::Data(rest[..size.min(rest.len())].to_vec()),
                    None => Said::Status(1),
                }
            }
            WRITE => {
                let (from, data) = (fields.long()? as usize, fields.string()?);
                let Some((path, end)) = self.open.get(&number(first)) else {
                    return Ok(Said::Status(FAILED));
                };
                let Some(Node::File(bytes)) = disk.get_mut(path).map(|item| &mut item.node) else {
                    return Ok(Said::Status(FAILED));
                };
                let from = if *end { bytes.len() } else { from };
                bytes.resize(bytes.len().max(from + data.len()), 0);
                bytes[from..from + data.len()].copy_from_slice(data);
                Said::Status(0)
            }
            sftp_number::CLOSE => {
                let handle = number(first);
                let there = self.open.remove(&handle).is_some();
                let there = self.dirs.remove(&handle).is_some() || there;
                Said::Status(if there { 0 } else { FAILED })
            }
            STAT | LSTAT if !site.paths => Said::Status(3),
            FSTAT if !site.handles => Said::Status(8),
            STAT | LSTAT | FSTAT => {
                let path = match kind {
                    STAT => whole(&disk),
                    LSTAT => site.path(first),
                    _ => match self.open.get(&number(first)) {
                        Some((path, _)) => path.clone(),
                        None => return Ok(Said::Status(FAILED)),
                    },
                };
                match disk.get(&path) {
                    Some(item) => {
                        let mut known = attributes(item);
                        let told = site.sizes && (kind != FSTAT || site.open_sizes);
                        known.size = known.size.filter(|_| told);
                        Said::Known(known)
                    }
                    None => Said::Status(GONE),
                }
            }
            SETSTAT => {
                let new = Attributes::read(fields)?;
                let path = whole(&disk);
                let Some(item) = disk.get_mut(&path) else {
                    return Ok(Said::Status(GONE));
                };
                item.mode = new.mode.map_or(item.mode, |mode| mode & 0o7777);
                item.times = new.times.unwrap_or(item.times);
                item.owner = new.owner.unwrap_or(item.owner);
                Said::Status(0)
            }
            REMOVE | RMDIR => {
                let path = site.path(first);
                let full = disk.keys().any(|key| split(key).0 == path && *key != path);
                match disk.get(&path).map(|item| item.node == Node::Dir) {
                    None => return Ok(Said::Status(GONE)),
                    Some(dir) if dir != (kind == RMDIR) || dir && full => {
                        return Ok(Said::Status(FAILED));
                    }
                    Some(_) => drop(disk.remove(&path)),
                }
                Said::Status(0)
            }
            MKDIR => {
                let path = site.path(first);
                if !disk.contains_key(split(&path).0) {
                    return Ok(Said::Status(GONE));
                }
                if disk.contains_key(&path) {
                    return Ok(Said::Status(FAILED));
                }
                let mode = Attributes::read(fields)?.mode.unwrap_or(0o777);
                disk.insert(path, item(Node::Dir, mode & 0o777));
                Said::Status(0)
            }
            RENAME => {
                let (from, to) = (site.path(first), site.path(fields.string()?));
                if disk.contains_key(&to) {
                    return Ok(Said::Status(FAILED));
                }
                match disk.remove(&from) {
                    Some(item) => drop(disk.insert(to, item)),
                    None => return Ok(Said::Status(GONE)),
                }
                Said::Status(0)
            }
            SYMLINK => {
                // The name has none of OpenSSH, so the draft's order counts.
                let path = site.path(first);
                if disk.contains_key(&path) {
                    return Ok(Said::Status(FAILED));
                }
                let target = fields.string()?.to_vec();
                disk.insert(path, item(Node::Link(target), 0o777));
                Said::Status(0)
            }
            READLINK => match disk.get(&site.path(first)).map(|item| &item.node) {
                Some(Node::Link(target)) => {
                    let none = Attributes::default();
                    Said::Names(vec![(target.clone(), target.clone(), none)])
                }
                Some(_) => Said::Status(FAILED),
                None => Said::Status(GONE),
            },
            REALPATH => {
                let path = [b"/", &whole(&disk)[..]].concat();
                Said::Names(vec![(path.clone(), path, Attributes::default())])
            }
            _ => Said::Status(8),
        })
    }
}

/// The words of a command line, as a shell reads them.
fn words(line: &[u8]) -> Vec<Vec<u8>> {
    let mut words = vec![Vec::new()];
    let mut quote = 0;
    let mut rest = line.iter().copied();
    while let Some(b) = rest.next() {
        let word = words.last_mut().expect("one is always there");
        match b {
            b'\\' if quote != b'\'' => word.extend(rest.next()),
            b if quote == b => quote = 0,
            b if quote != 0 => word.push(b),
            b'\'' | b'"' => quote = b,
            b' ' => words.push(Vec::new()),
            b => word.push(b),
        }
    }
    words
}
/// The program of scp on the server.
fn copy<S: Stream>(session: &mut Session<S>, site: &Site, command: &[u8]) -> Result<u32> {
    let words = words(command);
    let [name, flags, path] = &words[..] else {
        return Err(ODD);
    };
    if name != b"scp" || !flags.starts_with(b"-") {
        return Err(ODD);
    }
    let path = site.path(path);
    let shown = String::from_utf8_lossy(&path).into_owned();
    let fail = |session: &mut Session<S>, what: &str| {
        session.write(format!("\x01scp: /{shown}: {what}\n").as_bytes())?;
        Ok(1)
    };
    if flags.contains(&b'f') {
        ready(session)?;
        let item = site.disk().get(&path).cloned();
        let bytes = match item.as_ref().map(|item| &item.node) {
            Some(Node::File(bytes)) => bytes,
            Some(_) => return fail(session, "not a regular file"),
            None => return fail(session, "No such file or directory"),
        };
        let (mode, times) = item
            .as_ref()
            .map(|item| (item.mode, item.times))
            .unwrap_or_default();
        if flags.contains(&b'p') {
            session.write(format!("T{} 0 {} 0\n", times.1, times.0).as_bytes())?;
            ready(session)?;
        }
        session.write(format!("C{mode:04o} {} ", bytes.len()).as_bytes())?;
        session.write(split(&path).1)?;
        session.write(b"\n")?;
        ready(session)?;
        session.write(bytes)?;
        session.write(&[0])?;
        ready(session)?;
        return Ok(0);
    }
    session.write(&[0])?;
    loop {
        let there = session.wait(1)?;
        if there.is_empty() {
            return Ok(0);
        }
        let mut line = Vec::new();
        while let Some(b) = session.wait(1)?.first().copied().filter(|b| *b != b'\n') {
            line.push(b);
            session.done(1)?;
        }
        session.done(1)?;
        if line[0] == b'T' {
            session.write(&[0])?;
            continue;
        }
        let text = String::from_utf8_lossy(&line[1..]).into_owned();
        let mut parts = text.splitn(3, ' ');
        let mode = parts
            .next()
            .and_then(|part| u32::from_str_radix(part, 8).ok());
        let size = parts.next().and_then(|part| part.parse::<usize>().ok());
        let (Some(mode), Some(size), Some(name)) = (mode, size, parts.next()) else {
            return Err(ODD);
        };
        let to = match site.disk().get(&path).map(|item| &item.node) {
            Some(Node::Dir) => [&path[..], b"/", name.as_bytes()].concat(),
            _ => path.clone(),
        };
        if !site.disk().contains_key(split(&to).0) {
            return fail(session, "No such file or directory");
        }
        session.write(&[0])?;
        let mut bytes = Vec::new();
        while bytes.len() < size {
            let there = session.wait(1)?;
            if there.is_empty() {
                return Err(Error::Cut);
            }
            let some = there[..there.len().min(size - bytes.len())].to_vec();
            session.done(some.len())?;
            bytes.extend(some);
        }
        ready(session)?;
        site.disk().insert(to, item(Node::File(bytes), mode));
        session.write(&[0])?;
    }
}
/// The zero byte of the client. Some clients leave the last one out.
fn ready<S: Stream>(session: &mut Session<S>) -> Result<()> {
    match session.wait(1)?.first() {
        Some(0) => session.done(1),
        Some(_) => Err(ODD),
        None => Ok(()),
    }
}
