//! A client of D-Bus over Unix sockets: the login, method calls, signals, and properties, by the
//! D-Bus Specification of freedesktop.org. No descriptors are passed.
#![forbid(unsafe_code)]
use std::{
    collections::{HashMap, VecDeque},
    env,
    ffi::OsString,
    fmt, fs,
    io::{self, Read, Write},
    os::{
        fd::AsFd,
        unix::{
            fs::MetadataExt,
            net::{SocketAddr, UnixStream},
        },
    },
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

mod link;
pub mod place;
mod wire;
pub use link::{booted, Link, Properties};
pub use place::Place;
pub use wire::{valid_path, valid_signature, Kind, Message, Value, Wrong, INTERACTIVE, NO_START};

pub const BUS: &str = "org.freedesktop.DBus";
const BUS_PATH: &str = "/org/freedesktop/DBus";
pub const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
/// Where the bus of the system listens if nothing else is said, by its old and its new path.
const SYSTEM: &str =
    "unix:path=/run/dbus/system_bus_socket;unix:path=/var/run/dbus/system_bus_socket";
/// The most signals that wait while an answer is read. The oldest go first.
const WAITING: usize = 1 << 16;
/// The longest line of the login.
const LINE: usize = 16 << 10;

#[derive(Debug)]
pub enum Error {
    /// The socket.
    Io(io::Error),
    /// What the other side answered: the name of the error, and its text.
    Says(String, String),
    Wrong(Wrong),
    /// The user at the other end, who may not speak for the system.
    Stranger(u32),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => f.write_str(&bu_sys::errno::reason(e)),
            Self::Says(name, text) if text.is_empty() => f.write_str(name),
            // The bus writes here which rules and processes it looked at.
            Self::Says(..) if self.name() == "AccessDenied" => f.write_str("Access denied"),
            Self::Says(_, text) => f.write_str(text),
            Self::Wrong(wrong) => wrong.fmt(f),
            Self::Stranger(uid) => write!(
                f,
                "The other end of the socket belongs to user {uid}, who may not speak for it"
            ),
        }
    }
}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}
impl From<Wrong> for Error {
    fn from(wrong: Wrong) -> Self {
        Self::Wrong(wrong)
    }
}

impl Error {
    /// The last part of the name of an error that was answered, as `NoSuchUnit`.
    pub fn name(&self) -> &str {
        match self {
            Self::Says(name, _) => name.rsplit('.').next().unwrap_or(name),
            _ => "",
        }
    }
}

pub type Result<T> = std::result::Result<T, Error>;

/// Where a method is: the name of a connection, a path, and an interface.
#[derive(Clone, Copy, Debug)]
pub struct Object<'a> {
    pub at: &'a str,
    pub path: &'a str,
    pub interface: &'a str,
}

/// Signals that somebody waits for: of the service with a name, from one object or from all below
/// a path, and of one interface.
#[derive(Clone, Copy, Debug)]
pub struct Watch<'a> {
    pub of: Object<'a>,
    pub below: bool,
}

struct Watched {
    at: String,
    path: String,
    interface: String,
    below: bool,
}

impl Watched {
    fn fits(&self, signal: &Message) -> bool {
        let path = signal.path.as_deref().unwrap_or_default();
        let after = path.strip_prefix(&*self.path);
        let place = after.is_some_and(|after| {
            after.is_empty() || self.below && (after.starts_with('/') || self.path == "/")
        });
        place && signal.interface.as_deref() == Some(&*self.interface)
    }
}

/// What a variable of the environment says about the way to a bus. A program that runs with other
/// rights than its caller does not go where the caller sends it.
pub fn told(name: &str) -> Option<OsString> {
    let (real, effective) = bu_sys::user_ids();
    let own = real == effective && bu_sys::real_gid() == bu_sys::effective_gid();
    env::var_os(name).filter(|value| own && !value.is_empty())
}

pub struct Bus {
    stream: UnixStream,
    serial: u32,
    /// Bytes that belong to messages that are not whole yet.
    bytes: Vec<u8>,
    signals: VecDeque<Message>,
    watched: Vec<Watched>,
    /// The connections that have the names which were called or watched, or nothing while nobody
    /// has one.
    owners: HashMap<String, String>,
    /// The other end is a bus, and not one program alone.
    shared: bool,
    timeout: Duration,
    /// Say with each call that a person can be asked for a password.
    pub interactive: bool,
}

/// The signal of the bus about who has a name.
const CHANGED: &str = "NameOwnerChanged";

/// Whether a signal says that a service which is listened to has gone. Another one with the same
/// name knows nothing of what the first one was asked.
pub fn lost(signal: &Message) -> bool {
    signal.interface.as_deref() == Some(BUS) && signal.member.as_deref() == Some(CHANGED)
}

/// The time until then, if there is some.
fn left(deadline: Instant) -> Result<Duration> {
    let left = deadline.saturating_duration_since(Instant::now());
    if left.is_zero() {
        return Err(io::Error::from(io::ErrorKind::TimedOut).into());
    }
    Ok(left.max(Duration::from_millis(1)))
}

/// The sockets of an address, which is a list of them.
fn sockets(address: &str) -> Vec<SocketAddr> {
    let one = |address: &str| {
        let keys = address.strip_prefix("unix:")?;
        keys.split(',').find_map(|pair| {
            let (key, value) = pair.split_once('=')?;
            let value = unescape(value)?;
            match key {
                "path" => SocketAddr::from_pathname(value).ok(),
                #[cfg(target_os = "linux")]
                "abstract" => {
                    use std::os::linux::net::SocketAddrExt;
                    SocketAddr::from_abstract_name(value.as_bytes()).ok()
                }
                _ => None,
            }
        })
    };
    address.split(';').filter_map(one).collect()
}

/// The value of a key in an address, where %41 is A.
fn unescape(value: &str) -> Option<String> {
    let mut bytes = Vec::new();
    let mut rest = value.as_bytes();
    while let Some((&first, after)) = rest.split_first() {
        rest = after;
        if first == b'%' {
            let (hex, after) = rest.split_at_checked(2)?;
            bytes.push(u8::from_str_radix(std::str::from_utf8(hex).ok()?, 16).ok()?);
            rest = after;
        } else {
            bytes.push(first);
        }
    }
    String::from_utf8(bytes).ok()
}

/// The time in SYSTEMD_BUS_TIMEOUT, in seconds.
fn wanted() -> Option<Duration> {
    let seconds: f64 = told("SYSTEMD_BUS_TIMEOUT")?.to_str()?.parse().ok()?;
    let time = Duration::try_from_secs_f64(seconds).ok()?;
    (!time.is_zero()).then_some(time)
}

/// The accounts that a bus of the system has where it does not run as root.
const SPEAKERS: [&[u8]; 2] = [b"messagebus", b"dbus"];

/// Fails if the program at the other end does not run as root or as somebody who is `known`.
fn trusted(stream: &UnixStream, known: impl Fn(u32) -> bool) -> Result<()> {
    let uid = bu_sys::socket::peer_user(stream.as_fd())?;
    if uid == 0 || known(uid) {
        return Ok(());
    }
    Err(Error::Stranger(uid))
}

/// Whether a map of users, as /proc/self/uid_map has it, leaves out root: user_namespaces(7).
fn without_root(map: &str) -> bool {
    let mut lines = map.lines().map(|line| line.split_whitespace().next());
    !map.is_empty() && lines.all(|first| first.is_some_and(|first| first != "0"))
}

/// The number that stands for all users whom the map leaves out, if root is one of them.
fn nobody() -> Option<u32> {
    let map = fs::read_to_string("/proc/self/uid_map").ok()?;
    let number = fs::read_to_string("/proc/sys/kernel/overflowuid").ok();
    let number = number.and_then(|number| number.trim().parse().ok());
    without_root(&map).then(|| number.unwrap_or(65534))
}

/// Whether a user may speak for the system at this socket, beside root. That is the bus's own
/// account, if the socket or its folder belongs to it: another service with the name of the other
/// account has neither. `nobody` is the number of a root who has none here.
fn speaks(uid: u32, socket: &Path, accounts: &[u32], nobody: Option<u32>) -> bool {
    let owner = |path: &Path| fs::metadata(path).ok().map(|data| data.uid());
    let owners = [Some(socket), socket.parent()].map(|path| path.and_then(owner));
    let own = accounts.contains(&uid) && owners.contains(&Some(uid));
    own || (nobody == Some(uid) && owners == [Some(uid); 2])
}

impl Bus {
    /// The bus of the system. Only root or the user of the bus can be at its other end.
    pub fn system() -> Result<Self> {
        let address =
            told("DBUS_SYSTEM_BUS_ADDRESS").and_then(|address| address.into_string().ok());
        let (stream, socket) = Self::connect(address.as_deref().unwrap_or(SYSTEM))?;
        trusted(&stream, |uid| {
            let users = bu_sys::accounts::Table::Users;
            let accounts = SPEAKERS.iter().filter_map(|name| users.id_of(name));
            // Where the environment leads, nobody is not taken for root.
            let nobody = address.is_none().then(nobody).flatten();
            let socket = socket.as_pathname();
            socket.is_some_and(|socket| speaks(uid, socket, &accounts.collect::<Vec<_>>(), nobody))
        })?;
        Self::over(stream)
    }

    /// The bus of the user's session.
    pub fn session() -> Result<Self> {
        if let Some(address) = told("DBUS_SESSION_BUS_ADDRESS") {
            return Self::shared(&address.to_string_lossy());
        }
        let Some(folder) = told("XDG_RUNTIME_DIR").map(PathBuf::from) else {
            return Err(Error::Io(io::ErrorKind::NotFound.into()));
        };
        Self::over(UnixStream::connect(folder.join("bus"))?)
    }

    /// A bus at an address, and a name there.
    pub fn shared(address: &str) -> Result<Self> {
        Self::over(Self::connect(address)?.0)
    }

    /// The first socket of an address where somebody listens, and which one it is.
    fn connect(address: &str) -> Result<(UnixStream, SocketAddr)> {
        let mut last = io::Error::from(io::ErrorKind::NotFound);
        for socket in sockets(address) {
            match UnixStream::connect_addr(&socket) {
                Ok(stream) => return Ok((stream, socket)),
                // A socket that is there says more than one that is not.
                Err(e) if last.kind() == io::ErrorKind::NotFound => last = e,
                Err(_) => {}
            }
        }
        Err(last.into())
    }

    /// A bus at the other end of a stream, and a name there.
    pub fn over(stream: UnixStream) -> Result<Self> {
        Self::over_as(stream, bu_sys::user_ids().1)
    }

    /// The same for a stream that a process of another user has opened.
    pub fn over_as(stream: UnixStream, uid: u32) -> Result<Self> {
        let mut bus = Self::open_as(stream, uid)?;
        bus.hello()?;
        Ok(bus)
    }

    /// One program at the end of a socket, without a bus. It runs as root or as this user.
    pub fn alone(path: &str) -> Result<Self> {
        let stream = UnixStream::connect(path)?;
        trusted(&stream, |uid| uid == bu_sys::user_ids().1)?;
        Self::open(stream)
    }

    /// Log in over a stream, as the user who runs this.
    pub fn open(stream: UnixStream) -> Result<Self> {
        Self::open_as(stream, bu_sys::user_ids().1)
    }

    fn open_as(stream: UnixStream, uid: u32) -> Result<Self> {
        let mut bus = Self {
            stream,
            serial: 0,
            bytes: Vec::new(),
            signals: VecDeque::new(),
            watched: Vec::new(),
            owners: HashMap::new(),
            shared: false,
            timeout: wanted().unwrap_or(Duration::from_secs(90)),
            interactive: false,
        };
        let hex: String = uid
            .to_string()
            .bytes()
            .map(|b| format!("{b:02x}"))
            .collect();
        // The end of the login goes along. The service manager without a bus can overlook a call
        // that comes right behind it, and there is only one way to log in anyway.
        let hello = format!("\0AUTH EXTERNAL {hex}\r\nBEGIN\r\n");
        let deadline = Instant::now() + bus.timeout;
        bus.write(hello.as_bytes(), deadline)?;
        let end = loop {
            if let Some(end) = bus.bytes.windows(2).position(|pair| pair == b"\r\n") {
                break end;
            }
            if bus.bytes.len() > LINE {
                return Err(Wrong("the login has no end").into());
            }
            bus.more(Some(deadline))?;
        };
        let line: Vec<u8> = bus.bytes.drain(..end + 2).collect();
        if !line.starts_with(b"OK ") && line != b"OK\r\n" {
            return Err(io::Error::from(io::ErrorKind::PermissionDenied).into());
        }
        Ok(bus)
    }

    fn hello(&mut self) -> Result<()> {
        self.shared = true;
        self.bus("Hello", vec![])?;
        Ok(())
    }

    /// A method of the bus itself.
    pub fn bus(&mut self, member: &str, body: Vec<Value>) -> Result<Vec<Value>> {
        let object = Object {
            at: BUS,
            path: BUS_PATH,
            interface: BUS,
        };
        self.call(object, member, body)
    }

    /// Have these signals sent here. No others are given out, whoever sends them. A program
    /// without a bus sends all of its own.
    pub fn listen(&mut self, watch: Watch) -> Result<()> {
        let Object {
            at,
            path,
            interface,
        } = watch.of;
        if self.shared {
            self.follow(at)?;
            let key = if watch.below {
                "path_namespace"
            } else {
                "path"
            };
            let rule =
                format!("type='signal',sender='{at}',interface='{interface}',{key}='{path}'");
            self.bus("AddMatch", vec![(*rule).into()])?;
        }
        self.watched.push(Watched {
            at: at.into(),
            path: path.into(),
            interface: interface.into(),
            below: watch.below,
        });
        Ok(())
    }

    /// Learn which connection has a name, now and from here on. The bus tells of a new one before
    /// it gives on anything that the new one says.
    fn follow(&mut self, name: &str) -> Result<()> {
        if name == BUS || name.starts_with(':') || self.owners.contains_key(name) {
            return Ok(());
        }
        let object = Object {
            at: BUS,
            path: BUS_PATH,
            interface: BUS,
        };
        let rule = format!(
            "type='signal',sender='{BUS}',interface='{BUS}',path='{BUS_PATH}',member='{CHANGED}',arg0='{name}'"
        );
        // An answer goes by this name, too, and there is none yet that could be wrong.
        self.owners.insert(name.into(), String::new());
        let rule = self.send(object, "AddMatch", vec![(*rule).into()])?;
        let owner = self.send(object, "GetNameOwner", vec![name.into()])?;
        let found = self
            .answer(rule, BUS, "")
            .and_then(|_| self.answer(owner, BUS, ""));
        match found {
            Ok(found) => {
                let owner = found.first().and_then(Value::text).unwrap_or_default();
                self.owners.insert(name.into(), owner.into());
            }
            // It can still be started.
            Err(e) if e.name() == "NameHasNoOwner" => {}
            Err(e) => {
                self.owners.remove(name);
                return Err(e);
            }
        }
        Ok(())
    }

    /// Whether a message is from the service with that name, or was from it when `before` had it.
    fn by(&self, message: &Message, name: &str, before: &str) -> bool {
        if !self.shared {
            return true;
        }
        let sender = message.sender.as_deref().unwrap_or_default();
        let known = match self.owners.get(name) {
            Some(owner) => owner,
            None => name,
        };
        !sender.is_empty() && (sender == known || sender == before)
    }

    /// Write all of it until then.
    fn write(&mut self, mut bytes: &[u8], deadline: Instant) -> Result<()> {
        while !bytes.is_empty() {
            self.stream.set_write_timeout(Some(left(deadline)?))?;
            match self.stream.write(bytes) {
                Ok(0) => return Err(io::Error::from(io::ErrorKind::WriteZero).into()),
                Ok(count) => bytes = &bytes[count..],
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    return Err(io::Error::from(io::ErrorKind::TimedOut).into())
                }
                Err(e) => return Err(e.into()),
            }
        }
        Ok(())
    }

    /// Read what there is, until then.
    fn more(&mut self, deadline: Option<Instant>) -> Result<()> {
        let left = deadline.map(left).transpose()?;
        self.stream.set_read_timeout(left)?;
        let mut part = [0; 64 << 10];
        loop {
            match self.stream.read(&mut part) {
                Ok(0) => return Err(io::Error::from(io::ErrorKind::ConnectionReset).into()),
                Ok(count) => {
                    self.bytes.extend(&part[..count]);
                    return Ok(());
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    return Err(io::Error::from(io::ErrorKind::TimedOut).into())
                }
                Err(e) => return Err(e.into()),
            }
        }
    }

    fn message(&mut self, deadline: Option<Instant>) -> Result<Message> {
        loop {
            if let Some(start) = self.bytes.first_chunk() {
                let length = wire::length(start)?;
                if self.bytes.len() >= length {
                    let message = Message::read(&self.bytes[..length]);
                    self.bytes.drain(..length);
                    return Ok(message?);
                }
            }
            self.more(deadline)?;
        }
    }

    /// Send a call, and give its number.
    fn send(&mut self, object: Object, member: &str, body: Vec<Value>) -> Result<u32> {
        self.serial = self.serial.checked_add(1).unwrap_or(1);
        let message = Message {
            kind: Kind::Call,
            flags: if self.interactive { INTERACTIVE } else { 0 },
            serial: self.serial,
            path: Some(object.path.into()),
            interface: Some(object.interface.into()),
            member: Some(member.into()),
            destination: self.shared.then(|| object.at.into()),
            body,
            ..Message::default()
        };
        self.write(&message.write()?, Instant::now() + self.timeout)?;
        Ok(self.serial)
    }

    /// The answer to the call with that number, by the service that was called, which had the name
    /// `before`, or by the bus if there is no such service. Signals that come before it are kept.
    fn answer(&mut self, serial: u32, at: &str, before: &str) -> Result<Vec<Value>> {
        let person = Duration::from_secs(300);
        let time = if self.interactive {
            self.timeout.max(person)
        } else {
            self.timeout
        };
        let deadline = Instant::now() + time;
        loop {
            let message = self.message(Some(deadline))?;
            let ours = message.reply == Some(serial);
            match message.kind {
                Kind::Return if ours && self.by(&message, at, before) => return Ok(message.body),
                Kind::Error
                    if ours && (self.by(&message, at, before) || self.by(&message, at, BUS)) =>
                {
                    let text = message.body.first().and_then(Value::text);
                    let text = text.unwrap_or_default().to_owned();
                    return Err(Error::Says(message.error.unwrap_or_default(), text));
                }
                Kind::Signal => self.keep(message),
                _ => {}
            }
        }
    }

    /// Keeps a signal if it is one that is waited for. What anybody else sends takes no place.
    fn keep(&mut self, signal: Message) {
        if self.shared && signal.sender.as_deref() == Some(BUS) {
            let own = signal.interface.as_deref() == Some(BUS)
                && signal.path.as_deref() == Some(BUS_PATH)
                && signal.member.as_deref() == Some(CHANGED);
            let text = |n: usize| signal.body.get(n).and_then(Value::text);
            let (Some(name), Some(now)) = (text(0), text(2)) else {
                return;
            };
            let Some(owner) = self.owners.get_mut(name).filter(|_| own) else {
                return;
            };
            let had = !std::mem::replace(owner, now.into()).is_empty();
            if !had || !self.watched.iter().any(|watched| watched.at == name) {
                return;
            }
        } else {
            let fits =
                |watched: &Watched| watched.fits(&signal) && self.by(&signal, &watched.at, "");
            if !self.watched.iter().any(fits) {
                return;
            }
        }
        if self.signals.len() == WAITING {
            self.signals.pop_front();
        }
        self.signals.push_back(signal);
    }

    pub fn call(&mut self, object: Object, member: &str, body: Vec<Value>) -> Result<Vec<Value>> {
        if self.shared {
            self.follow(object.at)?;
        }
        let before = self.owners.get(object.at).cloned().unwrap_or_default();
        let serial = self.send(object, member, body)?;
        self.answer(serial, object.at, &before)
    }

    /// The next signal that is listened to, or none until then. When a service that was there gives
    /// up its name, that comes as a signal of the bus itself: see [`lost`].
    pub fn signal(&mut self, deadline: Option<Instant>) -> Result<Option<Message>> {
        loop {
            if let Some(signal) = self.signals.pop_front() {
                return Ok(Some(signal));
            }
            match self.message(deadline) {
                Ok(message) if message.kind == Kind::Signal => self.keep(message),
                Ok(_) => {}
                Err(Error::Io(e)) if e.kind() == io::ErrorKind::TimedOut => return Ok(None),
                Err(e) => return Err(e),
            }
        }
    }

    /// Waits until somebody has the name of a service that is gone again, but not longer than until
    /// then. False if nobody has it.
    pub fn back(&mut self, name: &str, deadline: Instant) -> Result<bool> {
        while self.owners.get(name).is_some_and(String::is_empty) {
            match self.message(Some(deadline)) {
                Ok(message) if message.kind == Kind::Signal => self.keep(message),
                Ok(_) => {}
                Err(Error::Io(e)) if e.kind() == io::ErrorKind::TimedOut => return Ok(false),
                Err(e) => return Err(e),
            }
        }
        Ok(true)
    }

    /// One property of an object, without the variant around it.
    pub fn get(&mut self, object: Object, name: &str) -> Result<Value> {
        let properties = Object {
            interface: PROPERTIES,
            ..object
        };
        let body = vec![object.interface.into(), name.into()];
        let found = self.call(properties, "Get", body)?;
        let value = found.first().map(|value| value.plain().clone());
        value.ok_or(Wrong("a property has no value").into())
    }

    /// The properties of an interface of an object, or of all with an empty one, in their order.
    pub fn all(&mut self, object: Object) -> Result<Vec<(String, Value)>> {
        let properties = Object {
            interface: PROPERTIES,
            ..object
        };
        let found = self.call(properties, "GetAll", vec![object.interface.into()])?;
        let found = found.first().map(Value::entries).into_iter().flatten();
        Ok(found.map(|(k, v)| (k.to_owned(), v.clone())).collect())
    }

    pub fn set(&mut self, object: Object, name: &str, value: Value) -> Result<()> {
        let properties = Object {
            interface: PROPERTIES,
            ..object
        };
        let body = vec![object.interface.into(), name.into(), value.variant()];
        self.call(properties, "Set", body)?;
        Ok(())
    }

    /// The user who has a name on the bus.
    pub fn owner(&mut self, name: &str) -> Result<Option<u32>> {
        let found = self.bus("GetConnectionUnixUser", vec![name.into()])?;
        Ok(found
            .first()
            .and_then(Value::number)
            .and_then(|uid| u32::try_from(uid).ok()))
    }
}

#[cfg(test)]
mod tests;
