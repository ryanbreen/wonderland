//! A client of D-Bus over Unix sockets: the login, method calls, signals, and properties, by the
//! D-Bus Specification of freedesktop.org. No descriptors are passed.
#![forbid(unsafe_code)]
use std::{
    collections::VecDeque,
    env, fmt,
    io::{self, Read, Write},
    os::unix::net::{SocketAddr, UnixStream},
    path::PathBuf,
    time::{Duration, Instant},
};

mod link;
mod wire;
pub use link::{booted, Link, Properties};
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

pub struct Bus {
    stream: UnixStream,
    serial: u32,
    /// Bytes that belong to messages that are not whole yet.
    bytes: Vec<u8>,
    signals: VecDeque<Message>,
    /// The other end is a bus, and not one program alone.
    shared: bool,
    timeout: Duration,
    /// Say with each call that a person can be asked for a password.
    pub interactive: bool,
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
    let seconds: f64 = env::var("SYSTEMD_BUS_TIMEOUT").ok()?.parse().ok()?;
    let time = Duration::try_from_secs_f64(seconds).ok()?;
    (!time.is_zero()).then_some(time)
}

impl Bus {
    /// The bus of the system.
    pub fn system() -> Result<Self> {
        let address = env::var("DBUS_SYSTEM_BUS_ADDRESS").ok();
        let address = address.filter(|address| !address.is_empty());
        Self::shared(address.as_deref().unwrap_or(SYSTEM))
    }

    /// The bus of the user's session.
    pub fn session() -> Result<Self> {
        if let Some(address) = env::var("DBUS_SESSION_BUS_ADDRESS")
            .ok()
            .filter(|address| !address.is_empty())
        {
            return Self::shared(&address);
        }
        let folder = env::var_os("XDG_RUNTIME_DIR").filter(|folder| !folder.is_empty());
        let Some(folder) = folder.map(PathBuf::from) else {
            return Err(Error::Io(io::ErrorKind::NotFound.into()));
        };
        Self::over(UnixStream::connect(folder.join("bus"))?)
    }

    /// A bus at an address, and a name there.
    pub fn shared(address: &str) -> Result<Self> {
        let mut last = io::Error::from(io::ErrorKind::NotFound);
        for socket in sockets(address) {
            match UnixStream::connect_addr(&socket) {
                Ok(stream) => return Self::over(stream),
                // A socket that is there says more than one that is not.
                Err(e) if last.kind() == io::ErrorKind::NotFound => last = e,
                Err(_) => {}
            }
        }
        Err(last.into())
    }

    /// A bus at the other end of a stream, and a name there.
    pub fn over(stream: UnixStream) -> Result<Self> {
        let mut bus = Self::open(stream)?;
        bus.hello()?;
        Ok(bus)
    }

    /// One program at the end of a socket, without a bus.
    pub fn alone(path: &str) -> Result<Self> {
        Self::open(UnixStream::connect(path)?)
    }

    /// Log in over a stream, as the user who runs this.
    pub fn open(stream: UnixStream) -> Result<Self> {
        let mut bus = Self {
            stream,
            serial: 0,
            bytes: Vec::new(),
            signals: VecDeque::new(),
            shared: false,
            timeout: wanted().unwrap_or(Duration::from_secs(90)),
            interactive: false,
        };
        let uid = bu_sys::user_ids().1.to_string();
        let hex: String = uid.bytes().map(|b| format!("{b:02x}")).collect();
        // The end of the login goes along. The service manager without a bus can overlook a call
        // that comes right behind it, and there is only one way to log in anyway.
        let hello = format!("\0AUTH EXTERNAL {hex}\r\nBEGIN\r\n");
        bus.stream.write_all(hello.as_bytes())?;
        let deadline = Instant::now() + bus.timeout;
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

    /// Have the signals sent here that a rule names. A program without a bus sends all of its own.
    pub fn listen(&mut self, rule: &str) -> Result<()> {
        if self.shared {
            self.bus("AddMatch", vec![rule.into()])?;
        }
        Ok(())
    }

    /// Read what there is, until then.
    fn more(&mut self, deadline: Option<Instant>) -> Result<()> {
        let left = match deadline {
            None => None,
            Some(deadline) => {
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    return Err(io::Error::from(io::ErrorKind::TimedOut).into());
                }
                Some(left.max(Duration::from_millis(1)))
            }
        };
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
    pub fn send(&mut self, object: Object, member: &str, body: Vec<Value>) -> Result<u32> {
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
        self.stream.write_all(&message.write()?)?;
        Ok(self.serial)
    }

    /// The answer to the call with that number. Signals that come before it are kept.
    pub fn answer(&mut self, serial: u32) -> Result<Vec<Value>> {
        let person = Duration::from_secs(300);
        let time = if self.interactive {
            self.timeout.max(person)
        } else {
            self.timeout
        };
        let deadline = Instant::now() + time;
        loop {
            let message = self.message(Some(deadline))?;
            match message.kind {
                Kind::Return if message.reply == Some(serial) => return Ok(message.body),
                Kind::Error if message.reply == Some(serial) => {
                    let text = message.body.first().and_then(Value::text);
                    let text = text.unwrap_or_default().to_owned();
                    return Err(Error::Says(message.error.unwrap_or_default(), text));
                }
                Kind::Signal => self.keep(message),
                _ => {}
            }
        }
    }

    fn keep(&mut self, signal: Message) {
        if self.signals.len() == WAITING {
            self.signals.pop_front();
        }
        self.signals.push_back(signal);
    }

    pub fn call(&mut self, object: Object, member: &str, body: Vec<Value>) -> Result<Vec<Value>> {
        let serial = self.send(object, member, body)?;
        self.answer(serial)
    }

    /// The next signal, or none until then.
    pub fn signal(&mut self, deadline: Option<Instant>) -> Result<Option<Message>> {
        if let Some(signal) = self.signals.pop_front() {
            return Ok(Some(signal));
        }
        loop {
            match self.message(deadline) {
                Ok(message) if message.kind == Kind::Signal => return Ok(Some(message)),
                Ok(_) => {}
                Err(Error::Io(e)) if e.kind() == io::ErrorKind::TimedOut => return Ok(None),
                Err(e) => return Err(e),
            }
        }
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
