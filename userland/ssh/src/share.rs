//! One connection for several processes of ssh. The first of them, the master, listens at the
//! socket of ControlPath, and the others reach the server through it.
//!
//! What goes over the socket is made for this program: each message has its length ahead of it.
//! After a greeting from both sides, the messages are those that a client and a server have for
//! channels (RFC 4254 section 5), and the master hands them on with other numbers of channels. The
//! rest are requests to the master itself, in the form of a global request (section 4).
use crate::{
    forward::Terms,
    log::{self, Level},
    options::{Exit, Plan},
    place::{Forward, Place, Way},
};
use bu_ssh::{
    config::shown,
    number::{GLOBAL, GLOBAL_NO, GLOBAL_YES},
    wire::{Fields, Put},
    Error, Line, Link, Result, Stream,
};
use bu_sys::socket;
use std::{
    fs,
    io::{self, ErrorKind, Read, Write},
    os::{
        fd::{AsFd, BorrowedFd},
        unix::{
            fs::{FileTypeExt, MetadataExt},
            net::{UnixListener, UnixStream},
        },
    },
    path::{Path, PathBuf},
};

/// What both sides say first. The master adds the number of its process.
const GREETING: &[u8] = b"Wonderland ssh shares a connection, version 2\n";
/// The longest message. A server sends none that is longer.
const LONGEST: usize = 1 << 20;
/// What a master answers when its user says no.
pub const DENIED: &str = "Permission denied";

fn error_text(error: &io::Error) -> String {
    bu_diag::file_error(error).to_string()
}

/// One end of a socket between two processes of ssh.
pub struct Pipe {
    line: Line,
    came: Vec<u8>,
    out: Vec<u8>,
    /// How much of `out` is written.
    gone: usize,
    /// Whether programs on the far side can reach the agent of the master.
    pub agent: bool,
}
impl Pipe {
    pub fn new(socket: UnixStream) -> io::Result<Self> {
        Ok(Self {
            line: Line::new(socket.into(), None)?,
            came: Vec::new(),
            out: Vec::new(),
            gone: 0,
            agent: false,
        })
    }
    pub fn say(&mut self, message: &[u8]) {
        self.out.number(message.len() as u32);
        self.out.extend(message);
    }
    pub fn waiting(&self) -> usize {
        self.out.len() - self.gone
    }
    pub fn push(&mut self) -> Result<()> {
        while self.waiting() > 0 {
            match self.line.write_now(&self.out[self.gone..]) {
                Ok(0) => return Err(Error::Cut),
                Ok(n) => self.gone += n,
                Err(e) if later(&e) => break,
                Err(e) => return Err(e.into()),
            }
        }
        if self.gone >= self.waiting() {
            self.out.drain(..self.gone);
            self.gone = 0;
        }
        Ok(())
    }
    pub fn flush(&mut self) -> Result<()> {
        self.line.write_all(&self.out[self.gone..])?;
        self.out.clear();
        self.gone = 0;
        Ok(())
    }
    /// Read once what there is. The answer is whether there was something.
    pub fn fill(&mut self) -> Result<bool> {
        self.read(Line::read_now)
    }
    fn read(&mut self, from: fn(&mut Line, &mut [u8]) -> io::Result<usize>) -> Result<bool> {
        let mut piece = [0; 32 << 10];
        match from(&mut self.line, &mut piece) {
            Ok(0) => Err(Error::Cut),
            Ok(n) => {
                self.came.extend(&piece[..n]);
                Ok(true)
            }
            Err(e) if later(&e) => Ok(false),
            // The other process ended with something of ours unread.
            Err(e) if e.kind() == ErrorKind::ConnectionReset => Err(Error::Cut),
            Err(e) => Err(e.into()),
        }
    }
    /// The next message of those that have come. None is empty.
    pub fn come(&mut self) -> Result<Option<Vec<u8>>> {
        let mut fields = Fields(&self.came);
        let Ok(size) = fields.number().map(|size| size as usize) else {
            return Ok(None);
        };
        if size == 0 || size > LONGEST {
            return Err(Error::Foreign);
        }
        let message = fields.take(size).ok().map(<[u8]>::to_vec);
        if message.is_some() {
            self.came.drain(..4 + size);
        }
        Ok(message)
    }
    /// Wait for the next message.
    fn recv(&mut self) -> Result<Vec<u8>> {
        self.flush()?;
        loop {
            if let Some(message) = self.come()? {
                return Ok(message);
            }
            self.read(|line, bytes| line.read(bytes))?;
        }
    }
    /// Ask the master for something, and wait for its answer: what it adds to a yes, or why not.
    fn ask(&mut self, kind: &str, more: &[u8]) -> Result<std::result::Result<Vec<u8>, String>> {
        self.say(&request(kind, more));
        let answer = self.recv()?;
        match answer[0] {
            GLOBAL_YES => Ok(Ok(answer[1..].to_vec())),
            GLOBAL_NO => Ok(Err(shown(&answer[1..]))),
            _ => Err(Error::Foreign),
        }
    }
    /// Have the master end what it began to forward for this process, which makes a connection of
    /// its own and forwards all of it there. If the master is gone, so is what it forwarded.
    pub fn take_back(&mut self) {
        let _ = self.ask("back", &[]);
    }
    pub fn greet(&mut self) {
        let mut greeting = GREETING.to_vec();
        greeting.number(std::process::id());
        self.say(&greeting);
    }
}
impl AsFd for Pipe {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.line.as_fd()
    }
}
fn later(error: &io::Error) -> bool {
    matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted)
}
/// The number of the process at the other end, if that is an ssh of ours.
pub fn greeted(message: &[u8]) -> Option<u32> {
    Fields(message.strip_prefix(GREETING)?).number().ok()
}
/// A request to the master.
pub fn request(kind: &str, more: &[u8]) -> Vec<u8> {
    let mut message = vec![GLOBAL];
    message.string(kind.as_bytes());
    message.push(1);
    message.extend(more);
    message
}

/// The way to the server: a connection of this process, or that of a master.
pub enum Road {
    Own(Link<Line>),
    Shared(Pipe),
}
impl Road {
    pub fn is_shared(&self) -> bool {
        matches!(self, Self::Shared(_))
    }
    /// Whether the master has an agent for the far side.
    pub fn has_agent(&self) -> bool {
        matches!(self, Self::Shared(pipe) if pipe.agent)
    }
    pub fn stream(&self) -> &Line {
        match self {
            Self::Own(link) => link.stream(),
            Self::Shared(pipe) => &pipe.line,
        }
    }
    /// The key that the server showed, and the hash that names the session. Only the master
    /// needs them.
    pub fn host(&self) -> &[u8] {
        match self {
            Self::Own(link) => link.host(),
            Self::Shared(_) => &[],
        }
    }
    pub fn session(&self) -> &[u8] {
        match self {
            Self::Own(link) => link.session(),
            Self::Shared(_) => &[],
        }
    }
    pub fn come(&mut self) -> Result<Option<Vec<u8>>> {
        match self {
            Self::Own(link) => link.come(),
            Self::Shared(pipe) => pipe.come(),
        }
    }
    pub fn fill(&mut self) -> Result<bool> {
        match self {
            Self::Own(link) => link.fill(),
            Self::Shared(pipe) => pipe.fill(),
        }
    }
    pub fn say(&mut self, message: &[u8]) -> Result<()> {
        match self {
            Self::Own(link) => link.say(message),
            Self::Shared(pipe) => {
                pipe.say(message);
                Ok(())
            }
        }
    }
    pub fn push(&mut self) -> Result<()> {
        match self {
            Self::Own(link) => link.push(),
            Self::Shared(pipe) => pipe.push(),
        }
    }
    pub fn flush(&mut self) -> Result<()> {
        match self {
            Self::Own(link) => link.flush(),
            Self::Shared(pipe) => pipe.flush(),
        }
    }
    pub fn waiting(&self) -> usize {
        match self {
            Self::Own(link) => link.waiting(),
            Self::Shared(pipe) => pipe.waiting(),
        }
    }
    pub fn unknown(&mut self) -> Result<()> {
        match self {
            Self::Own(link) => link.unknown(),
            Self::Shared(_) => Err(Error::Foreign),
        }
    }
    /// New keys are the work of the master.
    pub fn due(&self) -> bool {
        matches!(self, Self::Own(link) if link.due())
    }
    pub fn renew(&mut self) -> Result<()> {
        match self {
            Self::Own(link) => link.renew(),
            Self::Shared(pipe) => {
                pipe.say(&request("renew", &[]));
                Ok(())
            }
        }
    }
}

/// The socket at which a master listens. It goes away with this.
pub struct Door {
    socket: UnixListener,
    path: PathBuf,
    /// Its device and its number there, by which it is known again.
    own: Option<(u64, u64)>,
}
fn number_of(path: &Path) -> Option<(u64, u64)> {
    let status = path.symlink_metadata().ok()?;
    let socket = status.file_type().is_socket();
    socket.then(|| (status.dev(), status.ino()))
}
impl Door {
    /// Listen at the path of the settings, if this ssh is to be a master. Nobody but the user can
    /// connect.
    pub fn open(plan: &Plan) -> std::result::Result<Option<Self>, Exit> {
        let settings = &plan.settings;
        let Some(path) = settings.some("controlpath") else {
            return Ok(None);
        };
        if settings.word("controlmaster") == b"false" {
            return Ok(None);
        }
        let path = Path::new(bu_sys::os_str(path));
        let exists = || {
            let path = path.display();
            log::error(&format!(
                "ControlSocket {path} already exists, disabling multiplexing"
            ));
        };
        if path.symlink_metadata().is_ok() {
            exists();
            return Ok(None);
        }
        match Self::listen(path) {
            Ok(door) => Ok(Some(door)),
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                exists();
                Ok(None)
            }
            Err(error) => {
                let path = path.display();
                log::error(&match error.kind() {
                    ErrorKind::InvalidInput => {
                        format!("unix_listener: path \"{path}\" too long for Unix domain socket")
                    }
                    _ => format!(
                        "unix_listener: cannot bind to path {path}: {}",
                        error_text(&error)
                    ),
                });
                Err(Exit(255))
            }
        }
    }
    /// The socket gets its name when it already listens. Another ssh would take one that does
    /// not for a leftover.
    fn listen(path: &Path) -> io::Result<Self> {
        let own = socket::create_local()?;
        let mut first = path.as_os_str().to_owned();
        let random = u64::from_ne_bytes(bu_cipher::random()?);
        first.push(format!(".{random:016x}"));
        let first = PathBuf::from(first);
        let before = bu_sys::replace_umask(0o177);
        let made = socket::bind_local(own.as_fd(), &first);
        bu_sys::replace_umask(before);
        made?;
        let named = socket::set_listening(own.as_fd(), 128).and_then(|()| {
            // Unlike a new name, a second one never takes the place of a file.
            fs::hard_link(&first, path)
        });
        let _ = fs::remove_file(&first);
        named?;
        let socket = UnixListener::from(own);
        socket.set_nonblocking(true)?;
        Ok(Self {
            socket,
            path: path.to_owned(),
            own: number_of(path),
        })
    }
    /// The next process that wants to share the connection. One of another user cannot.
    pub fn next(&self) -> io::Result<Option<Pipe>> {
        let (socket, _) = self.socket.accept()?;
        if !is_own(&socket) {
            return Ok(None);
        }
        let mut pipe = Pipe::new(socket)?;
        pipe.greet();
        Ok(Some(pipe))
    }
    /// The socket belongs to another process of ours.
    pub fn forget(&mut self) {
        self.own = None;
    }
}
impl AsFd for Door {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.socket.as_fd()
    }
}
impl Drop for Door {
    fn drop(&mut self) {
        if self.own.is_some() && number_of(&self.path) == self.own {
            let _ = fs::remove_file(&self.path);
        }
    }
}
/// Whether the user, or root, is at the other end.
fn is_own(socket: &UnixStream) -> bool {
    let user = socket::peer_user(socket.as_fd());
    user.is_ok_and(|user| [0, bu_sys::user_ids().0].contains(&user))
}

/// What a process that wants to share a connection has got.
pub enum Joined {
    /// There is no master, or it does not want to share.
    Alone,
    Road(Pipe),
}
/// What the socket of a master leads to.
enum Knock {
    Open(Pipe, u32),
    /// Nobody is there, and why.
    Closed(io::Error),
    /// Another program or another user is.
    Foreign(&'static str),
}
fn knock(path: &Path) -> std::result::Result<Knock, Exit> {
    let too_long = |path: &Path| {
        log::error(&format!(
            "ControlPath too long ('{}' >= {} bytes)",
            path.display(),
            socket::PATH
        ));
        Exit(255)
    };
    let socket = match UnixStream::connect(path) {
        Ok(socket) => socket,
        Err(e) if e.kind() == ErrorKind::InvalidInput => return Err(too_long(path)),
        Err(error) => return Ok(Knock::Closed(error)),
    };
    if !is_own(&socket) {
        return Ok(Knock::Foreign("belongs to another user"));
    }
    let hello = Pipe::new(socket).map_err(Error::from).and_then(|mut pipe| {
        pipe.greet();
        let message = pipe.recv()?;
        Ok(greeted(&message).map(|pid| (pipe, pid)))
    });
    Ok(match hello {
        Ok(Some((pipe, pid))) => Knock::Open(pipe, pid),
        _ => Knock::Foreign("belongs to a program that is not this ssh"),
    })
}
fn lost(_: Error) -> Exit {
    log::error("The master of the shared connection is gone");
    Exit(255)
}

/// Share the connection of a master, if there is one.
pub fn join(plan: &Plan) -> std::result::Result<Joined, Exit> {
    let settings = &plan.settings;
    let mode = settings.word("controlmaster");
    let Some(path) = settings.some("controlpath") else {
        return Ok(Joined::Alone);
    };
    if matches!(mode, b"true" | b"ask") {
        return Ok(Joined::Alone);
    }
    let path = Path::new(bu_sys::os_str(path));
    let before = number_of(path);
    let mut pipe = match knock(path)? {
        Knock::Open(pipe, pid) => {
            log::debug(&format!("Sharing the connection of the process {pid}"));
            pipe
        }
        Knock::Foreign(why) => {
            let path = path.display();
            log::error(&format!(
                "ControlSocket {path} {why}, connecting without it"
            ));
            return Ok(Joined::Alone);
        }
        Knock::Closed(error) => {
            let why = error_text(&error);
            let line = format!("Control socket connect({}): {why}", path.display());
            let absent = error.kind() == ErrorKind::NotFound;
            let quiet = absent || mode != b"false";
            log::at(if quiet { Level::Debug } else { Level::Error }, &line);
            // A master that was killed leaves its socket behind.
            let refused = error.kind() == ErrorKind::ConnectionRefused;
            if refused && mode != b"false" && before.is_some() && number_of(path) == before {
                let _ = fs::remove_file(path);
            }
            return Ok(Joined::Alone);
        }
    };
    if let Some((host, port)) = &plan.straight {
        let mut more = Vec::new();
        more.string(host);
        more.number((*port).into());
        if let Err(why) = pipe.ask("straight", &more).map_err(lost)? {
            log::error(&format!("Master refused stdio forwarding request: {why}"));
            return Err(Exit(255));
        }
    } else if settings.word("sessiontype") != b"none" {
        // A master that did not get the known key of the host is good enough only for one that
        // does not mind.
        let loose = settings.word("stricthostkeychecking") == b"false";
        match pipe.ask("session", &[loose.into()]).map_err(lost)? {
            // The agent is the one of the master, and whether it is wanted is up to this process.
            Ok(answer) => {
                pipe.agent = answer.first() == Some(&1) && settings.word("forwardagent") != b"no"
            }
            Err(why) => {
                log::error(&format!("Master refused session request: {why}"));
                return Ok(Joined::Alone);
            }
        }
    }
    for one in &settings.forwards {
        match forward(plan, &mut pipe, one)? {
            (true, Some(port)) => log::info(&allocated(one.to.as_ref(), port)),
            (true, None) => {}
            // As in the original, a connection of its own shows whether that can do it, and what
            // ExitOnForwardFailure makes of it. Unlike there, what the master began is not in the
            // way.
            (false, _) => {
                pipe.take_back();
                return Ok(Joined::Alone);
            }
        }
    }
    Ok(Joined::Road(pipe))
}
/// The line that tells which port the server chose for -R.
pub fn allocated(to: Option<&Place>, port: u32) -> String {
    let to = match to {
        Some(Place::Port(host, port)) => {
            format!("{}:{port}", shown(host.as_deref().unwrap_or_default()))
        }
        Some(Place::Path(path)) => shown(path),
        None => "socks:0".into(),
    };
    format!("Allocated port {port} for remote forward to {to}")
}
/// Have the master forward something. The answer is whether it does, after an error is said here,
/// and the port, if the server chose it.
fn forward(
    plan: &Plan,
    pipe: &mut Pipe,
    one: &Forward,
) -> std::result::Result<(bool, Option<u32>), Exit> {
    let mut more = packed(one);
    Terms::of(&plan.settings, one).pack(&mut more);
    match pipe.ask("forward", &more).map_err(lost)? {
        Ok(answer) => Ok((true, Fields(&answer).number().ok())),
        Err(why) => {
            log::error(&match why == DENIED {
                true => format!("Master refused forwarding request: {why}"),
                false => format!("mux_client_forward: forwarding request failed: {why}"),
            });
            log::error("muxclient: master forward request failed");
            Ok((false, None))
        }
    }
}
/// What is to be forwarded, as a request has it.
pub fn packed(one: &Forward) -> Vec<u8> {
    let mut out = vec![match one.way {
        Way::Local => 0,
        Way::Remote => 1,
        Way::Dynamic => 2,
    }];
    for place in [Some(&one.from), one.to.as_ref()] {
        match place {
            None => out.push(0),
            Some(Place::Path(path)) => {
                out.push(1);
                out.string(path);
            }
            Some(Place::Port(host, port)) => {
                out.push(2 + u8::from(host.is_some()));
                out.string(host.as_deref().unwrap_or_default());
                out.number((*port).into());
            }
        }
    }
    out
}
/// The same, read again.
pub fn unpacked(fields: &mut Fields) -> Result<Forward> {
    let way = match fields.byte()? {
        0 => Way::Local,
        1 => Way::Remote,
        2 => Way::Dynamic,
        _ => return Err(Error::Foreign),
    };
    let mut place = || {
        Ok(match fields.byte()? {
            0 => None,
            1 => Some(Place::Path(fields.string()?.to_vec())),
            kind @ (2 | 3) => {
                let host = fields.string()?.to_vec();
                let port = fields.number()?;
                let port = u16::try_from(port).map_err(|_| Error::Foreign)?;
                Some(Place::Port((kind == 3).then_some(host), port))
            }
            _ => return Err(Error::Foreign),
        })
    };
    let from = place()?.ok_or(Error::Foreign)?;
    Ok(Forward {
        way,
        from,
        to: place()?,
    })
}
/// The question that the user gets about a request to forward something.
pub fn question(one: &Forward, host: &str) -> String {
    let way = match one.way {
        Way::Local => "local",
        Way::Remote => "remote",
        Way::Dynamic => "dynamic",
    };
    let place = |place: &Place| match place {
        Place::Path(path) => shown(path),
        Place::Port(None, port) => format!("LOCALHOST:{port}"),
        Place::Port(Some(host), port) => format!("{}:{port}", shown(host)),
    };
    let to = one.to.as_ref().map(place);
    let to = to.unwrap_or_else(|| if one.way == Way::Remote { "socks" } else { "*" }.into());
    format!("Open {way} forward {} -> {to} on {host}?", place(&one.from))
}

/// Do what -O asks of a master.
pub fn order(plan: &Plan, order: &str) -> std::result::Result<u8, Exit> {
    let settings = &plan.settings;
    let fail = |text: &str| {
        log::error(text);
        Exit(255)
    };
    let path = settings.some("controlpath");
    let path = path.ok_or_else(|| fail("No ControlPath specified for \"-O\" command"))?;
    let path = Path::new(bu_sys::os_str(path));
    let name = path.display();
    let (mut pipe, pid) = match knock(path)? {
        Knock::Open(pipe, pid) => (pipe, pid),
        Knock::Closed(error) => {
            let why = error_text(&error);
            return Err(fail(&format!("Control socket connect({name}): {why}")));
        }
        Knock::Foreign(why) => return Err(fail(&format!("ControlSocket {name} {why}"))),
    };
    match order {
        "check" => log::info(&format!("Master running (pid={pid})")),
        "forward" => {
            for one in &settings.forwards {
                let (done, port) = forward(plan, &mut pipe, one)?;
                if !done {
                    return Err(Exit(255));
                }
                if let Some(port) = port {
                    let done = writeln!(io::stdout(), "{port}");
                    done.map_err(|e| fail(&format!("ssh: standard output: {}", error_text(&e))))?;
                }
            }
        }
        "cancel" => {
            let mut fine = true;
            for one in &settings.forwards {
                if let Err(why) = pipe.ask("cancel", &packed(one)).map_err(lost)? {
                    log::error(&format!(
                        "mux_client_forward: forwarding request failed: {why}"
                    ));
                    fine = false;
                }
            }
            if !fine {
                log::error("muxclient: master cancel forward request failed");
            }
        }
        _ => {
            let (what, done) = match order {
                "exit" => ("termination", "Exit request sent."),
                _ => ("stop", "Stop listening request sent."),
            };
            if let Err(why) = pipe.ask(order, &[]).map_err(lost)? {
                return Err(fail(&format!("Master refused {what} request: {why}")));
            }
            log::info(done);
        }
    }
    Ok(0)
}

#[test]
fn a_door_is_for_its_owner_and_goes_with_it() {
    use std::os::unix::fs::PermissionsExt;
    // The name of a socket has about 100 bytes, and the folder of the system can take half.
    let folder = std::env::temp_dir().join(format!("door{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    let path = folder.join("s");
    let door = Door::listen(&path).unwrap();
    let mode = path.symlink_metadata().unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    assert_eq!(fs::read_dir(&folder).unwrap().count(), 1);
    // Two of them cannot have one name.
    let second = Door::listen(&path).err().unwrap();
    assert_eq!(second.kind(), ErrorKind::AlreadyExists);
    let mut other = Pipe::new(UnixStream::connect(&path).unwrap()).unwrap();
    let mut own = door.next().unwrap().unwrap();
    own.push().unwrap();
    assert_eq!(greeted(&other.recv().unwrap()), Some(std::process::id()));
    drop(door);
    assert!(!path.exists());

    // A message that is longer than any can be is none, and neither is an empty one.
    for size in [0, u32::MAX] {
        own.came = size.to_be_bytes().to_vec();
        assert!(own.come().is_err());
    }
    let forward = Forward::read(Way::Remote, b"*:0:web:80").unwrap();
    let again = unpacked(&mut Fields(&packed(&forward))).unwrap();
    assert_eq!(again.shown(), forward.shown());
    fs::remove_dir(folder).unwrap();
}
