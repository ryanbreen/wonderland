//! A shared connection whose other side is the ssh of OpenSSH: as its client at the socket of our
//! master, and as the master that a client of ours finds.
//!
//! The messages are what that program (10.0p2) says to itself at a socket. Each has its length
//! ahead of it, and all numbers have 32 bits. Open files go along with a byte of their own.
use crate::{
    client::{self, Client},
    keywords::key_of,
    log,
    options::Plan,
    place::{Forward, Place, Way},
    share::{self, packed, Pipe},
    terminal::Terminal,
};
use bu_ssh::{
    config::shown,
    wire::{Fields, Put},
    Error, Result,
};
use bu_sys::{
    accounts::session::{wait_ready, Ready},
    launch::redirect,
    passing::{receive_file, send_file},
    shell::Fork,
    signal::{self, sigaction, Sigaction, SIGWINCH, SIG_IGN},
};
use std::{
    fs::File,
    io::{self, ErrorKind, Read, Write},
    os::{
        fd::{AsFd, BorrowedFd},
        unix::net::UnixStream,
    },
    time::Duration,
};

const HELLO: u32 = 1;
const VERSION: u32 = 4;
/// What an ssh of ours adds to its greeting, so that a master of ours knows it.
const OURS: &[u8] = b"wonderland-ssh";

const SESSION: u32 = 0x1000_0002;
const ALIVE: u32 = 0x1000_0004;
const EXIT: u32 = 0x1000_0005;
const FORWARD: u32 = 0x1000_0006;
const CANCEL: u32 = 0x1000_0007;
const STRAIGHT: u32 = 0x1000_0008;
const STOP: u32 = 0x1000_0009;

const YES: u32 = 0x8000_0001;
const DENIED: u32 = 0x8000_0002;
const FAILED: u32 = 0x8000_0003;
const ENDED: u32 = 0x8000_0004;
const IS_ALIVE: u32 = 0x8000_0005;
const OPENED: u32 = 0x8000_0006;
const PORT: u32 = 0x8000_0007;
const NO_TERMINAL: u32 = 0x8000_0008;

/// The port of a place that is a path.
const PATH: u32 = 0xffff_fffe;
/// The host of a forwarding whose connections say where they go.
const SOCKS: &[u8] = b"socks";
/// The key of a session without escapes.
const NO_KEY: u32 = 0xffff_ffff;
/// The longest message. A command line of the system can have two megabytes.
const LONGEST: usize = 4 << 20;
const REFUSED: &str = "Session open refused by peer";

/// The first message of either side.
pub fn hello(ours: bool) -> Vec<u8> {
    let mut out = numbers(&[HELLO, VERSION]);
    if ours {
        out.string(OURS);
        out.string(b"");
    }
    out
}
/// Whether a first message comes from an ssh, and then whether it is one of ours.
pub fn greeting(message: &[u8]) -> Option<bool> {
    let mut fields = Fields(message);
    let known = fields.number().ok()? == HELLO && fields.number().ok()? == VERSION;
    known.then(|| fields.string().is_ok_and(|name| name == OURS))
}
fn numbers(all: &[u32]) -> Vec<u8> {
    all.iter().flat_map(|one| one.to_be_bytes()).collect()
}
fn from_numbers(all: &[u32], text: &str) -> Vec<u8> {
    let mut out = numbers(all);
    out.string(text.as_bytes());
    out
}

/// One end of the socket.
pub struct End {
    socket: UnixStream,
    /// What came with the greeting.
    ahead: Vec<u8>,
}
impl End {
    pub fn new(socket: UnixStream, ahead: Vec<u8>) -> io::Result<Self> {
        socket.set_nonblocking(false)?;
        Ok(Self { socket, ahead })
    }
    fn say(&mut self, message: &[u8]) -> Result<()> {
        let mut out = Vec::with_capacity(message.len() + 4);
        out.string(message);
        Ok(self.socket.write_all(&out)?)
    }
    /// Read as much as there is room for, and not a byte more: the next one can bring a file.
    fn read(&mut self, room: &mut [u8]) -> Result<()> {
        let ready = room.len().min(self.ahead.len());
        room[..ready].copy_from_slice(&self.ahead[..ready]);
        self.ahead.drain(..ready);
        match self.socket.read_exact(&mut room[ready..]) {
            Err(e)
                if [ErrorKind::UnexpectedEof, ErrorKind::ConnectionReset].contains(&e.kind()) =>
            {
                Err(Error::Cut)
            }
            done => Ok(done?),
        }
    }
    fn next(&mut self) -> Result<Vec<u8>> {
        let mut size = [0; 4];
        self.read(&mut size)?;
        let size = u32::from_be_bytes(size) as usize;
        if size == 0 || size > LONGEST {
            return Err(Error::Foreign);
        }
        // No room for more than has come.
        let mut message = Vec::new();
        while message.len() < size {
            let at = message.len();
            message.resize(size.min(at + (64 << 10)), 0);
            self.read(&mut message[at..])?;
        }
        Ok(message)
    }
    fn hand(&self, file: BorrowedFd) -> Result<()> {
        loop {
            match send_file(&self.socket, 0, file) {
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                done => return Ok(done?),
            }
        }
    }
    fn take(&mut self) -> Result<File> {
        if !self.ahead.is_empty() {
            return Err(Error::Foreign);
        }
        loop {
            match receive_file(&self.socket, &mut [0]) {
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) => return Err(e.into()),
                Ok((0, _)) => return Err(Error::Cut),
                Ok((_, file)) => return file.ok_or(Error::Foreign),
            }
        }
    }
}
impl AsFd for End {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.socket.as_fd()
    }
}

/// A session, as a request has it.
#[derive(Clone, Debug, Default, PartialEq)]
struct Session {
    terminal: bool,
    display: bool,
    agent: bool,
    subsystem: bool,
    key: Option<u8>,
    term: Vec<u8>,
    command: Vec<u8>,
    /// Each is NAME=VALUE.
    variables: Vec<Vec<u8>>,
}
#[derive(Clone, Debug, PartialEq)]
enum Ask {
    Alive,
    Exit,
    Stop,
    Forward(Forward),
    Cancel(Forward),
    Session(Session),
    /// The two ends of one connection, to this host and port.
    Straight(Vec<u8>, u16),
    /// Something else.
    Unknown,
}
impl Ask {
    /// The number of a request, and what it is.
    fn read(message: &[u8]) -> Result<(u32, Self)> {
        let mut fields = Fields(message);
        let kind = fields.number()?;
        let id = fields.number()?;
        let ask = match kind {
            ALIVE => Self::Alive,
            EXIT => Self::Exit,
            STOP => Self::Stop,
            FORWARD => Self::Forward(read_forward(&mut fields)?),
            CANCEL => Self::Cancel(read_forward(&mut fields)?),
            STRAIGHT => {
                fields.string()?;
                let host = fields.string()?.to_vec();
                Self::Straight(host, port(fields.number()?)?)
            }
            SESSION => {
                fields.string()?;
                let mut flag = || fields.number().map(|number| number != 0);
                let (terminal, display, agent) = (flag()?, flag()?, flag()?);
                let subsystem = flag()?;
                let key = u8::try_from(fields.number()?).ok();
                let (term, command) = (fields.string()?.to_vec(), fields.string()?.to_vec());
                let mut variables = Vec::new();
                while !fields.0.is_empty() {
                    variables.push(fields.string()?.to_vec());
                }
                Self::Session(Session {
                    terminal,
                    display,
                    agent,
                    subsystem,
                    key,
                    term,
                    command,
                    variables,
                })
            }
            _ => Self::Unknown,
        };
        Ok((id, ask))
    }
    fn write(&self, id: u32) -> Vec<u8> {
        let head = |kind| numbers(&[kind, id]);
        match self {
            Self::Alive => head(ALIVE),
            Self::Exit => head(EXIT),
            Self::Stop => head(STOP),
            Self::Unknown => head(0),
            Self::Forward(one) => [head(FORWARD), write_forward(one)].concat(),
            Self::Cancel(one) => [head(CANCEL), write_forward(one)].concat(),
            Self::Straight(host, port) => {
                let mut out = head(STRAIGHT);
                out.string(b"");
                out.string(host);
                out.number((*port).into());
                out
            }
            Self::Session(one) => {
                let mut out = head(SESSION);
                out.string(b"");
                for flag in [one.terminal, one.display, one.agent, one.subsystem] {
                    out.number(flag.into());
                }
                out.number(one.key.map_or(NO_KEY, u32::from));
                out.string(&one.term);
                out.string(&one.command);
                for variable in &one.variables {
                    out.string(variable);
                }
                out
            }
        }
    }
}
fn port(number: u32) -> Result<u16> {
    u16::try_from(number).map_err(|_| Error::Foreign)
}
fn write_forward(one: &Forward) -> Vec<u8> {
    let mut out = numbers(&[match one.way {
        Way::Local => 1,
        Way::Remote => 2,
        Way::Dynamic => 3,
    }]);
    let mut put = |host: &[u8], port| {
        out.string(host);
        out.number(port);
    };
    match &one.from {
        Place::Path(path) => put(path, PATH),
        Place::Port(None, port) => put(b"", (*port).into()),
        // An empty name is for all addresses here, and for none of them there.
        Place::Port(Some(host), port) if host.is_empty() => put(b"*", (*port).into()),
        Place::Port(Some(host), port) => put(host, (*port).into()),
    }
    match &one.to {
        None => put(SOCKS, 0),
        Some(Place::Path(path)) => put(path, PATH),
        Some(Place::Port(host, port)) => {
            put(host.as_deref().unwrap_or_default(), (*port).into());
        }
    }
    out
}
fn read_forward(fields: &mut Fields) -> Result<Forward> {
    let way = match fields.number()? {
        1 => Way::Local,
        2 => Way::Remote,
        3 => Way::Dynamic,
        _ => return Err(Error::Foreign),
    };
    let mut place = || {
        let (host, number) = (fields.string()?.to_vec(), fields.number()?);
        Ok::<_, Error>(match number {
            PATH if host.is_empty() => return Err(Error::Foreign),
            PATH => Place::Path(host),
            _ => Place::Port((!host.is_empty()).then_some(host), port(number)?),
        })
    };
    let (from, to) = (place()?, place()?);
    let to = match to {
        _ if way == Way::Dynamic => None,
        Place::Port(Some(host), 0) if way == Way::Remote && host == SOCKS => None,
        // A connection has to go somewhere.
        Place::Port(None, _) | Place::Port(_, 0) => return Err(Error::Foreign),
        to => Some(to),
    };
    Ok(Forward { way, from, to })
}

/// What the other master says to a request.
enum Said {
    Yes,
    /// The port that the server chose.
    Port(u32),
    Alive(u32),
    Opened,
    Denied(String),
    Failed(String),
}

/// A master that is not of ours.
pub struct Master {
    end: End,
    pub pid: u32,
    next: u32,
}
impl Master {
    pub fn new(end: End) -> Result<Self> {
        let mut this = Self {
            end,
            pid: 0,
            next: 0,
        };
        match this.ask(&Ask::Alive, &[])? {
            Said::Alive(pid) => this.pid = pid,
            _ => return Err(Error::Foreign),
        }
        Ok(this)
    }
    fn ask(&mut self, ask: &Ask, files: &[BorrowedFd]) -> Result<Said> {
        let id = self.next;
        self.next += 1;
        self.end.say(&ask.write(id))?;
        for file in files {
            self.end.hand(*file)?;
        }
        let message = self.end.next()?;
        let mut fields = Fields(&message);
        let (kind, about) = (fields.number()?, fields.number()?);
        if about != id {
            return Err(Error::Foreign);
        }
        Ok(match kind {
            YES => Said::Yes,
            PORT => Said::Port(fields.number()?),
            IS_ALIVE => Said::Alive(fields.number()?),
            OPENED => Said::Opened,
            DENIED => Said::Denied(shown(fields.string()?)),
            FAILED => Said::Failed(shown(fields.string()?)),
            _ => return Err(Error::Foreign),
        })
    }
    /// Have it forward something. A yes can have the port that the server chose.
    pub fn forward(&mut self, one: &Forward) -> Result<std::result::Result<Option<u32>, String>> {
        match self.ask(&Ask::Forward(one.clone()), &[])? {
            Said::Yes => Ok(Ok(None)),
            Said::Port(port) => Ok(Ok(Some(port))),
            Said::Denied(why) | Said::Failed(why) => Ok(Err(why)),
            _ => Err(Error::Foreign),
        }
    }
    pub fn cancel(&mut self, one: &Forward) -> Result<std::result::Result<(), String>> {
        self.plain(&Ask::Cancel(one.clone()))
    }
    pub fn stop(&mut self) -> Result<std::result::Result<(), String>> {
        self.plain(&Ask::Stop)
    }
    /// A master that ends does so without an answer.
    pub fn exit(&mut self) -> Result<std::result::Result<(), String>> {
        match self.plain(&Ask::Exit) {
            Err(Error::Cut) => Ok(Ok(())),
            done => done,
        }
    }
    fn plain(&mut self, ask: &Ask) -> Result<std::result::Result<(), String>> {
        match self.ask(ask, &[])? {
            Said::Yes => Ok(Ok(())),
            Said::Denied(why) | Said::Failed(why) => Ok(Err(why)),
            _ => Err(Error::Foreign),
        }
    }

    /// Have the session of the plan, or its one connection. What comes back is its status, or
    /// nothing if a connection of its own can still do it.
    pub fn session(mut self, plan: &Plan) -> Option<u8> {
        let settings = &plan.settings;
        if settings.word("sessiontype") == b"none" && plan.straight.is_none() {
            // The master does all that is left to do.
            return Some(0);
        }
        let null = match settings.yes("stdinnull") {
            true => File::open("/dev/null").ok(),
            false => None,
        };
        let (input, output, error) = (io::stdin(), io::stdout(), io::stderr());
        let input = null.as_ref().map_or(input.as_fd(), File::as_fd);
        let files = [input, output.as_fd(), error.as_fd()];
        let straight = plan.straight.is_some();
        let answer = match &plan.straight {
            Some((host, port)) => {
                let ask = Ask::Straight(host.clone(), *port);
                self.ask(&ask, &files[..2])
            }
            None => self.ask(&Ask::Session(asked(plan)), &files),
        };
        match answer {
            Ok(Said::Opened) => {}
            Ok(Said::Denied(why)) => {
                let what = if straight {
                    "stdio forwarding"
                } else {
                    "session"
                };
                log::error(&format!("Master refused {what} request: {why}"));
                return straight.then_some(255);
            }
            Ok(Said::Failed(why)) if straight => {
                log::error(&format!("Stdio forwarding request failed: {why}"));
                return Some(255);
            }
            Ok(Said::Failed(why)) => {
                log::error(&format!(
                    "mux_client_request_session: session request failed: {why}"
                ));
                return None;
            }
            _ => {
                share::gone();
                return Some(255);
            }
        }
        if settings.yes("forkafterauthentication") {
            match bu_sys::shell::fork() {
                Ok(Fork::Child) => {
                    let _ = bu_sys::process::setsid();
                }
                Ok(Fork::Parent(_)) => return Some(0),
                Err(error) => {
                    log::error(&format!("fork: {}", bu_diag::file_error(&error)));
                    return Some(255);
                }
            }
        }
        let mut terminal = Terminal::new();
        let before = client::count();
        for signal in client::ends() {
            let mut old = Sigaction::default();
            let known = sigaction(signal, None, Some(&mut old));
            if known.is_ok() && old.handler != SIG_IGN {
                let _ = sigaction(signal, Some(&Sigaction::counted()), None);
            }
        }
        let _ = sigaction(SIGWINCH, Some(&Sigaction::counted()), None);
        if plan.terminal {
            terminal.enter();
        }
        let status = self.wait(before, &mut terminal);
        terminal.leave();
        if plan.terminal {
            let host = settings.text("hostname");
            log::info(&format!("Shared connection to {host} closed."));
        }
        Some(status.unwrap_or(if straight { 0 } else { 255 }))
    }
    /// Wait for the end of the session, which the master carries all by itself.
    fn wait(&mut self, mut seen: [u32; 5], terminal: &mut Terminal) -> Option<u8> {
        let mut status = None;
        loop {
            let now = client::count();
            if now[..4] != seen[..4] {
                return Some(255);
            }
            if now[4] != seen[4] {
                // It looks at the terminal then.
                if let Some(pid) = i32::try_from(self.pid).ok().filter(|pid| *pid > 1) {
                    let _ = signal::kill(pid, SIGWINCH);
                }
            }
            seen = now;
            let mut ready = [Ready::new(self.end.as_fd(), true, false)];
            match wait_ready(&mut ready, Some(Duration::from_secs(1))) {
                Err(e) if e.kind() != ErrorKind::Interrupted => return Some(255),
                Err(_) => continue,
                Ok(_) if !ready[0].ready => continue,
                Ok(_) => {}
            }
            let Ok(message) = self.end.next() else {
                return status;
            };
            let mut fields = Fields(&message);
            match fields.number() {
                Ok(ENDED) => {
                    let _ = fields.number();
                    status = fields.number().ok().map(|status| status as u8);
                }
                Ok(NO_TERMINAL) => {
                    log::error("PTY allocation request failed");
                    terminal.leave();
                }
                _ => return Some(255),
            }
        }
    }
}
/// The session of a plan, as a request has it.
fn asked(plan: &Plan) -> Session {
    let settings = &plan.settings;
    let variables = client::variables(settings).into_iter();
    Session {
        terminal: plan.terminal,
        display: settings.yes("forwardx11"),
        agent: settings.word("forwardagent") != b"no",
        subsystem: settings.word("sessiontype") == b"subsystem",
        key: key_of(settings.word("escapechar")),
        term: client::term(plan),
        command: plan.command.clone(),
        variables: variables
            .map(|(name, value)| [&name[..], b"=", &value].concat())
            .collect(),
    }
}

/// A client of OpenSSH, as a process of ours sees it that stands between it and our master.
pub struct Guest {
    end: End,
    /// The process of our master.
    master: u32,
    /// The request that the session is for.
    id: u32,
}
impl AsFd for Guest {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.end.as_fd()
    }
}
/// The number of the only session that a guest has.
const ONLY: u32 = 1;
impl Guest {
    pub fn new(end: End, master: u32) -> Self {
        Self { end, master, id: 0 }
    }
    /// The server gave it the session.
    pub fn opened(&mut self) {
        let _ = self.end.say(&numbers(&[OPENED, self.id, ONLY]));
    }
    pub fn refused(&mut self) {
        let _ = self.end.say(&from_numbers(&[FAILED, self.id], REFUSED));
    }
    pub fn no_terminal(&mut self) {
        let _ = self.end.say(&numbers(&[NO_TERMINAL, ONLY]));
    }
    pub fn ended(&mut self, status: u8) {
        let _ = self.end.say(&numbers(&[ENDED, ONLY, status.into()]));
    }
    /// Whether it is still there, once its socket has something.
    pub fn is_there(&mut self) -> bool {
        let mut piece = [0; 512];
        match (&self.end.socket).read(&mut piece) {
            Err(e) => e.kind() == ErrorKind::Interrupted,
            Ok(size) => size > 0,
        }
    }

    /// Do what it asks for, until it goes. This is a process of its own.
    pub fn serve(self, plan: &Plan, pipe: Pipe) {
        log::set(log::Level::Quiet);
        // Whatever it was that went wrong, the guest sees the end of the connection.
        let _ = self.served(plan, pipe);
    }
    fn served(mut self, plan: &Plan, mut pipe: Pipe) -> Result<()> {
        self.end.say(&hello(false))?;
        loop {
            let (id, ask) = Ask::read(&self.end.next()?)?;
            let unknown = matches!(ask, Ask::Unknown);
            let answer = match ask {
                Ask::Alive => {
                    self.end.say(&numbers(&[IS_ALIVE, id, self.master]))?;
                    continue;
                }
                Ask::Unknown => Err("unsupported request".into()),
                Ask::Exit => match pipe.ask("exit", &[])? {
                    Ok(_) => return Ok(()),
                    Err(why) => Err(why),
                },
                Ask::Stop => pipe.ask("stop", &[])?,
                Ask::Cancel(one) => pipe.ask("cancel", &packed(&one))?,
                Ask::Forward(one) => {
                    let mut more = packed(&one);
                    crate::forward::Terms::of(&plan.settings, &one).pack(&mut more);
                    pipe.ask("forward", &more)?
                }
                Ask::Session(one) => {
                    let files = [self.end.take()?, self.end.take()?, self.end.take()?];
                    self.id = id;
                    // It does not say whether it minds a host whose key is not the known one.
                    let answer = pipe.ask("session", &[0, one.display.into()])?;
                    match answer {
                        Ok(more) => {
                            pipe.agent = more.first() == Some(&1) && one.agent;
                            let display = more.get(1..).filter(|request| !request.is_empty());
                            pipe.display = display.map(<[u8]>::to_vec);
                            stand_in(&files)?;
                            Client::for_guest(&one.plan(plan), pipe, self);
                            return Ok(());
                        }
                        Err(why) => Err(why),
                    }
                }
                Ask::Straight(host, port) => {
                    let files = [self.end.take()?, self.end.take()?];
                    self.id = id;
                    let mut more = Vec::new();
                    more.string(&host);
                    more.number(port.into());
                    match pipe.ask("straight", &more)? {
                        Ok(_) => {
                            stand_in(&files)?;
                            let mut plan = Session::default().plan(plan);
                            plan.straight = Some((host, port));
                            Client::for_guest(&plan, pipe, self);
                            return Ok(());
                        }
                        Err(why) => Err(why),
                    }
                }
            };
            self.end.say(&match answer {
                Ok(more) => match Fields(&more).number() {
                    Ok(port) => numbers(&[PORT, id, port]),
                    Err(_) => numbers(&[YES, id]),
                },
                Err(why) => {
                    let failed = unknown || FAILURES.iter().any(|one| why.starts_with(one));
                    from_numbers(&[if failed { FAILED } else { DENIED }, id], &why)
                }
            })?;
        }
    }
}
/// How the answers of our master begin that are no refusals of its user.
const FAILURES: [&str; 3] = ["Port forwarding", "remote port forwarding", "port not"];

/// Have the files of a guest in place of those of this process.
fn stand_in(files: &[File]) -> Result<()> {
    for (at, file) in files.iter().enumerate() {
        redirect(file, at as u32)?;
    }
    Ok(())
}
impl Session {
    /// The plan of our master with what the guest wants in it.
    fn plan(&self, own: &Plan) -> Plan {
        let mut plan = own.clone();
        plan.command = self.command.clone();
        plan.terminal = self.terminal;
        plan.straight = None;
        plan.order = None;
        plan.term = Some(self.term.clone());
        let settings = &mut plan.settings;
        settings.forwards.clear();
        for (name, value) in [
            (
                "sessiontype",
                if self.subsystem {
                    "subsystem"
                } else {
                    "default"
                },
            ),
            ("requesttty", "auto"),
            ("stdinnull", "no"),
            ("forkafterauthentication", "no"),
            ("controlpersist", "no"),
        ] {
            settings.set(name, value);
        }
        settings.set(
            "escapechar",
            self.key.map_or(b"none".to_vec(), |key| vec![key]),
        );
        settings.unset("sendenv");
        settings.put("setenv", self.variables.clone());
        plan
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all() -> Vec<Ask> {
        let forward = |way, text: &str| Forward::read(way, text.as_bytes()).unwrap();
        let session = Session {
            terminal: true,
            display: false,
            agent: true,
            subsystem: false,
            key: Some(b'~'),
            term: b"xterm".to_vec(),
            command: b"echo hi".to_vec(),
            variables: vec![b"A=1".to_vec(), b"B=".to_vec()],
        };
        vec![
            Ask::Alive,
            Ask::Exit,
            Ask::Stop,
            Ask::Forward(forward(Way::Local, "5001:h:22")),
            Ask::Forward(forward(Way::Local, "*:5001:/a/socket")),
            Ask::Forward(forward(Way::Remote, "5001")),
            Ask::Cancel(forward(Way::Remote, "/a/socket:h:22")),
            Ask::Cancel(forward(Way::Dynamic, "localhost:5001")),
            Ask::Straight(b"h".to_vec(), 22),
            Ask::Session(Session {
                key: None,
                ..session.clone()
            }),
            Ask::Session(session),
        ]
    }

    #[test]
    fn a_request_is_the_one_of_openssh() {
        for (at, ask) in all().iter().enumerate() {
            let (id, again) = Ask::read(&ask.write(at as u32)).unwrap();
            assert_eq!((id, &again), (at as u32, ask));
        }
        // These went from a client of OpenSSH 10.0p2 to its master.
        let taken = [
            &b"\x10\0\0\x06\0\0\0\0\0\0\0\x01\0\0\0\0\0\0\x13\x89\0\0\0\x01h\0\0\0\x16"[..],
            b"\x10\0\0\x02\0\0\0\x01\0\0\0\0\0\0\0\0\0\0\0\x01\0\0\0\x01\0\0\0\0\0\0\0\x7e\0\0\0\0\0\0\0\x04true",
        ];
        let one = Forward::read(Way::Local, b"5001:h:22").unwrap();
        assert_eq!(Ask::Forward(one).write(0), taken[0]);
        let session = Session {
            display: true,
            agent: true,
            key: Some(b'~'),
            command: b"true".to_vec(),
            ..Session::default()
        };
        assert_eq!(Ask::Session(session).write(1), taken[1]);
        // One for all addresses says so, and a place has to be one.
        let one = Forward::read(Way::Local, b":5001:h:22").unwrap();
        let (_, again) = Ask::read(&Ask::Forward(one).write(0)).unwrap();
        assert_eq!(
            again,
            Ask::Forward(Forward::read(Way::Local, b"*:5001:h:22").unwrap())
        );
        let mut wrong = numbers(&[FORWARD, 0, 1]);
        for (host, port) in [(&b""[..], 1), (b"h", 70000)] {
            wrong.string(host);
            wrong.number(port);
        }
        assert!(Ask::read(&wrong).is_err());
    }
    #[test]
    fn a_greeting_says_who_it_is() {
        assert_eq!(greeting(&hello(true)), Some(true));
        assert_eq!(greeting(&hello(false)), Some(false));
        assert_eq!(greeting(&numbers(&[HELLO, 5])), None);
    }
    #[test]
    fn a_damaged_request_is_no_harm() {
        let good: Vec<Vec<u8>> = all().iter().map(|ask| ask.write(3)).collect();
        bu_damage::run(
            "requests of a shared connection",
            20_000,
            8 << 20,
            &good,
            |bytes| {
                let _ = greeting(bytes);
                if let Ok((id, ask)) = Ask::read(bytes) {
                    assert!(ask.write(id).len() <= bytes.len() + 64);
                }
            },
        );
    }
    #[test]
    fn files_come_with_the_request_they_are_for() {
        let (one, other) = UnixStream::pair().unwrap();
        let (mut one, mut other) = (
            End::new(one, Vec::new()).unwrap(),
            End::new(other, Vec::new()).unwrap(),
        );
        let ask = Ask::Straight(b"h".to_vec(), 1);
        one.say(&ask.write(1)).unwrap();
        let (mut far, near) = UnixStream::pair().unwrap();
        for _ in 0..2 {
            one.hand(near.as_fd()).unwrap();
        }
        one.say(&Ask::Alive.write(2)).unwrap();
        drop(near);
        assert_eq!(Ask::read(&other.next().unwrap()).unwrap(), (1, ask));
        for file in [other.take().unwrap(), other.take().unwrap()] {
            (&file).write_all(b"x").unwrap();
        }
        assert_eq!(Ask::read(&other.next().unwrap()).unwrap(), (2, Ask::Alive));
        let mut said = String::new();
        far.read_to_string(&mut said).unwrap();
        assert_eq!(said, "xx");
        // A byte without a file is none, and neither is the end.
        one.socket.write_all(&[0]).unwrap();
        assert!(matches!(other.take(), Err(Error::Foreign)));
        drop(one);
        assert!(matches!(other.take(), Err(Error::Cut)));
        assert!(matches!(other.next(), Err(Error::Cut)));
    }
}
