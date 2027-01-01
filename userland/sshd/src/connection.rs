//! What a client does once its user is logged in (RFC 4254): any number of channels, each with a
//! program or a socket at this end, and one loop that waits for all of them.
use crate::{
    forward::{self, error_text, prohibited, Dial, Display, Ear, No, Reached, Steps},
    journal::{fault, note},
    patterns,
    session::{self, Asked, Setting, Visit},
    terminal::{self, Terminal},
};
use bu_ssh::{
    number::{
        ASK, CLOSE, DATA, EOF, GLOBAL, GLOBAL_NO, GLOBAL_YES, MORE_DATA, NO, OPEN, OPENED, OPEN_NO,
        WINDOW, YES,
    },
    serve::{Server, PROVE},
    tunnel::{self, Tunnel},
    wire::{Fields, Put},
    Beat, Error, Line, Pulse, Result,
};
use bu_sys::{
    accounts::session::{wait_ready, Ready},
    signal,
};
use std::{
    collections::{BTreeMap, VecDeque},
    fs::File,
    io::{self, ErrorKind, Read, Write},
    net::{Shutdown, TcpStream},
    os::{
        fd::{AsFd, OwnedFd},
        unix::process::ExitStatusExt,
    },
    path::PathBuf,
    process::ExitStatus,
    time::{Duration, Instant},
};

/// What a client can send for a channel before this side has used any of it, and what one message
/// can have.
const ROOM: u32 = 2 << 20;
const PIECE: usize = 32 << 10;
/// With this much on its way to the client, nothing more is read for it here, and with the second
/// amount nothing from it either.
const CROWDED: usize = 512 << 10;
const FULL: usize = 4 << 20;
/// How soon to look again for the end of a program: when it seems to be over, and otherwise, for a
/// signal that came just before the wait began.
const SOON: Duration = Duration::from_millis(20);
const LATER: Duration = Duration::from_secs(1);
/// How long a program or a socket can take none of what is left for it in a closed channel.
const SLOW: Duration = Duration::from_secs(600);
/// How many channels can be closed here and have something left all the same: the client has yet to
/// close them, or someone here has yet to take what it sent. A client closes its side as soon as it
/// hears of it, so that it never has this many.
const SHUT: usize = 4096;
/// How much can be left in all closed channels together.
const UNREAD: usize = 64 << 20;
const SILENT: &str = "timeout, client not responding";
/// The reasons of section 5.1 for a channel that is of no known kind, and for one that the system
/// has no room for.
const UNKNOWN: u32 = 3;
const SHORT: u32 = 4;

const WRONG: Error = Error::Wrong("a message for a channel that is not there");

/// A program that a client asked for, and what it asked for before.
#[derive(Default)]
struct Session {
    variables: Vec<Vec<u8>>,
    terminal: Option<Terminal>,
    /// Whether the program can use the client's agent.
    agent: bool,
    display: Option<Display>,
    pid: Option<i32>,
    /// The program is not what the client asked for, and gets no signals from it.
    forced: bool,
    /// How it ended, and whether the client knows.
    status: Option<ExitStatus>,
    told: bool,
}
enum State {
    /// The connection here is on its way.
    Dialing(Option<Dial>),
    /// The client has yet to say yes.
    Asked,
    Open,
}
struct Channel {
    /// The number that the client has for it.
    theirs: u32,
    state: State,
    /// What the client can take now, and in one message.
    room: u32,
    most: usize,
    /// What the client can send now, and what it does not know is used.
    left: u32,
    used: u32,
    /// What the client sent and nobody here has taken.
    waiting: VecDeque<u8>,
    input: Option<File>,
    /// What goes to the client, and what goes to it as errors.
    outputs: [Option<File>; 2],
    /// Whether both of these are one socket, and no program.
    socket: bool,
    /// The device of a tunnel, in place of the files.
    tunnel: Option<Tunnel>,
    session: Option<Session>,
    /// Whether the client sends no more, and whether it closed the channel.
    ended: bool,
    left_alone: bool,
    /// The same for this side.
    quiet: bool,
    closed: bool,
    /// When something last came or went, and how long nothing may.
    at: Instant,
    limit: Option<Duration>,
}
impl Channel {
    fn new(theirs: u32, room: u32, most: u32, limit: Option<Duration>) -> Self {
        Self {
            theirs,
            state: State::Open,
            room,
            most: (most as usize).min(PIECE),
            left: ROOM,
            used: 0,
            waiting: VecDeque::new(),
            input: None,
            outputs: [None, None],
            socket: false,
            tunnel: None,
            session: None,
            ended: false,
            left_alone: false,
            quiet: false,
            closed: false,
            at: Instant::now(),
            limit,
        }
    }
    fn message(&self, number: u8) -> Vec<u8> {
        let mut message = vec![number];
        message.number(self.theirs);
        message
    }
    /// Take a socket for both directions.
    fn connect(&mut self, socket: OwnedFd) -> io::Result<()> {
        self.input = Some(socket.try_clone()?.into());
        self.outputs = [Some(socket.into()), None];
        self.socket = true;
        Ok(())
    }
    /// Hand on what the client sent, as much as goes now.
    fn give(&mut self, mut new: &[u8]) {
        self.at = Instant::now();
        let mut write = |bytes: &[u8]| loop {
            // Nobody reads it: it counts as used, so that the client can go on.
            let Some(mut input) = self.input.as_ref() else {
                return Some(bytes.len());
            };
            match input.write(bytes) {
                Ok(0) => return None,
                Ok(n) => return Some(n),
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) if e.kind() == ErrorKind::WouldBlock => return None,
                Err(_) => self.input = None,
            }
        };
        while !self.waiting.is_empty() {
            let Some(n) = write(self.waiting.as_slices().0) else {
                self.waiting.extend(new);
                return;
            };
            self.waiting.drain(..n);
            self.used += n as u32;
        }
        while !new.is_empty() {
            let Some(n) = write(new) else {
                self.waiting.extend(new);
                return;
            };
            new = &new[n..];
            self.used += n as u32;
        }
    }
    /// Whether there is something for the client that it can take.
    fn speaks(&self, at: usize) -> bool {
        matches!(self.state, State::Open)
            && !self.closed
            && self.outputs[at].is_some()
            && self.room > 0
            && self.most > 0
    }
    /// Whether the client can take a packet of any length.
    fn carries(&self) -> bool {
        self.runs() && self.tunnel.is_some() && self.room as usize >= self.most && self.most > 0
    }
    /// Whether it can be silent for too long. One that the other side has yet to agree to, or that
    /// is closed here, cannot.
    fn runs(&self) -> bool {
        matches!(self.state, State::Open) && !self.closed
    }
    /// Whether the program has ended, and all that it wrote is on its way.
    fn over(&self) -> bool {
        let silent = self.outputs.iter().all(Option::is_none);
        match &self.session {
            Some(session) => session.told && silent,
            None => self.quiet && self.ended && self.waiting.is_empty(),
        }
    }
    /// Nobody reads what comes from here any more. What the client sent before it closed the channel
    /// goes on to whoever reads it here, but a terminal is gone at once, as after a hangup, and so
    /// is the display of the session.
    fn hang_up(&mut self) {
        self.outputs = [None, None];
        self.tunnel = None;
        let typed = self.session.as_mut().is_some_and(|session| {
            session.display = None;
            session.terminal.take().is_some()
        });
        if self.waiting.is_empty() || typed {
            self.input = None;
            self.waiting.clear();
        }
    }
    fn close(&mut self) {
        self.closed = true;
        self.hang_up();
        self.session = None;
        self.state = State::Open;
        self.at = Instant::now();
    }
    /// Whether a closed channel has something left for someone here, who still takes it.
    fn lingers(&self) -> bool {
        self.closed && !self.waiting.is_empty() && self.at.elapsed() < SLOW
    }
    /// Let go of everything on this side.
    fn drop_all(&mut self) {
        (self.input, self.outputs) = (None, [None, None]);
        (self.session, self.tunnel) = (None, None);
        self.waiting.clear();
        self.state = State::Open;
    }
}

/// What a descriptor of the wait is.
#[derive(Clone, Copy)]
enum Token {
    Line,
    Ear(usize),
    Dial(u32),
    Input(u32),
    Output(u32, usize),
    Tunnel(u32),
}

/// A connection with a user.
pub struct Connection<'a> {
    line: Server<Line>,
    visit: &'a Visit<'a>,
    channels: BTreeMap<u32, Channel>,
    /// The channels that only the client has yet to close, with the numbers that it has for them.
    shut: BTreeMap<u32, u32>,
    /// The programs that go on after the time of their channels was up, each with the file that
    /// says how the user logged in.
    adrift: BTreeMap<i32, Option<Steps<'a>>>,
    ears: Vec<Ear<'a>>,
    /// Where programs find the client's agent.
    agent: Option<PathBuf>,
    /// The files that say how the user logged in, by the channels of their sessions.
    steps: BTreeMap<u32, Steps<'a>>,
    /// The displays that had their only connection.
    spent: Vec<u32>,
    pulse: Pulse,
    /// Whether the client gave up its right to further sessions.
    enough: bool,
    /// Since when there is no channel, and how long that is all right.
    idle: Option<Instant>,
    unused: Option<Duration>,
    /// How long all channels together may be silent.
    limit: Option<Duration>,
    /// When the keys were new, and how long they are good for.
    keyed: Instant,
    renew: Option<Duration>,
    /// Room for a message on its way out.
    piece: Vec<u8>,
}
fn seconds(number: u32) -> Option<Duration> {
    (number > 0).then(|| Duration::from_secs(number.into()))
}
impl<'a> Connection<'a> {
    pub fn new(line: Server<Line>, visit: &'a Visit<'a>) -> Self {
        let now = Instant::now();
        let mut this = Self {
            line,
            visit,
            channels: BTreeMap::new(),
            shut: BTreeMap::new(),
            adrift: BTreeMap::new(),
            ears: Vec::new(),
            agent: None,
            steps: BTreeMap::new(),
            spent: Vec::new(),
            pulse: Pulse::new(
                visit.number("clientaliveinterval"),
                visit.number("clientalivecountmax"),
                now,
            ),
            enough: false,
            idle: Some(now),
            unused: seconds(visit.number("unusedconnectiontimeout")),
            limit: None,
            keyed: now,
            renew: seconds(visit.config.renewal(Some(&visit.to)).1),
            piece: vec![0; PIECE + 13],
        };
        this.limit = this.timeout(None);
        this.line.stream().be_patient(this.pulse.patience());
        this
    }
    /// Whether there can be this many more open files. A channel takes fewer, so that one too many
    /// ends alone: without any left, the connection could not go on.
    fn room(&self) -> io::Result<()> {
        const FILES: usize = 4;
        let own = self.line.stream().as_fd();
        let more = (0..FILES).map(|_| own.try_clone_to_owned());
        more.collect::<io::Result<Vec<_>>>().map(drop)
    }
    /// Whether so many closed channels are left that there can be no new one.
    fn full(&self) -> bool {
        let closed = self.channels.values().filter(|channel| channel.closed);
        let (count, unread) = closed.fold((0, 0), |(n, sum), own| (n + 1, sum + own.waiting.len()));
        self.shut.len() + count >= SHUT || unread >= UNREAD
    }
    /// The time of ChannelTimeout for a kind of channel, or for all of them.
    fn timeout(&self, kind: Option<&str>) -> Option<Duration> {
        let values = self
            .visit
            .config
            .values("channeltimeout", Some(&self.visit.to));
        let mut pairs = values
            .into_iter()
            .flatten()
            .filter_map(|pair| bu_ssh::config::timeout(pair));
        let found = pairs.find(|(name, _)| match kind {
            Some(kind) => *name != b"global" && patterns::matches(name, kind.as_bytes()),
            None => *name == b"global",
        });
        found.and_then(|(_, time)| seconds(time))
    }

    /// Serve the client until it leaves.
    pub fn run(&mut self) -> Result<()> {
        let ended = signal::Sigaction::counted();
        signal::sigaction(signal::SIGCHLD, Some(&ended), None)?;
        self.line.tell_keys()?;
        loop {
            if self
                .visit
                .opened
                .as_ref()
                .is_some_and(|opened| opened.is_over())
            {
                return self.leave("a signal ends it");
            }
            // What has come counts before the time that a channel had for it.
            let all = self.messages()?;
            self.time(all)?;
            // New keys can bring messages with them, which must not lie there during the wait.
            self.messages()?;
            if let (Some(guest), Some(cache)) = (self.line.renewed(), &self.visit.cache) {
                cache.renew(*guest);
            }
            self.reap();
            self.drain()?;
            self.settle()?;
            self.line.push()?;
            if !self.line.due() {
                self.wait()?;
            }
        }
    }
    /// Do what the messages that have come ask for. The answer is whether that is all of them:
    /// some stay while there is too much on its way to the client.
    fn messages(&mut self) -> Result<bool> {
        while self.line.waiting() < FULL {
            let Some(message) = self.line.come()? else {
                return Ok(true);
            };
            self.message(&message)?;
            self.line.done(message);
        }
        Ok(false)
    }

    fn message(&mut self, message: &[u8]) -> Result<()> {
        let mut fields = Fields(&message[1..]);
        match message[0] {
            GLOBAL => return self.global(fields),
            // They answer our questions whether the client is there.
            GLOBAL_YES | GLOBAL_NO => return Ok(()),
            OPEN => return self.open(fields),
            OPENED..=NO => {}
            _ => return self.line.unknown(),
        }
        let own = fields.number()?;
        if let Some(theirs) = self.shut.get(&own) {
            match message[0] {
                OPENED | OPEN_NO => return Err(WRONG),
                CLOSE => drop(self.shut.remove(&own)),
                ASK => {
                    fields.string()?;
                    if fields.flag()? {
                        self.line.say(&channel_message(NO, *theirs))?;
                    }
                }
                _ => {}
            }
            return Ok(());
        }
        let channel = self.channels.get_mut(&own).ok_or(WRONG)?;
        match message[0] {
            OPENED => {
                if !matches!(channel.state, State::Asked) {
                    return Err(WRONG);
                }
                channel.theirs = fields.number()?;
                channel.room = fields.number()?;
                channel.most = (fields.number()? as usize).min(PIECE);
                channel.state = State::Open;
            }
            OPEN_NO => {
                if !matches!(channel.state, State::Asked) {
                    return Err(WRONG);
                }
                self.channels.remove(&own);
            }
            WINDOW => {
                let more = fields.number()?;
                let room = channel.room.checked_add(more);
                channel.room = room.ok_or(Error::Wrong("a window that is too large"))?;
            }
            DATA | MORE_DATA => {
                // No kind of data beside the usual one goes to a server.
                if message[0] == MORE_DATA {
                    fields.number()?;
                }
                let bytes = fields.string()?;
                let size = bytes.len() as u32;
                let left = channel.left.checked_sub(size);
                channel.left = left.ok_or(Error::Wrong("more than the window allows"))?;
                match message[0] {
                    DATA if channel.tunnel.is_some() => {
                        if let Some(tunnel) = &channel.tunnel {
                            tunnel.write(bytes);
                        }
                        channel.used += size;
                        channel.at = Instant::now();
                    }
                    DATA if !channel.ended && !channel.closed => channel.give(bytes),
                    _ => channel.used += size,
                }
            }
            EOF => channel.ended = true,
            CLOSE => {
                (channel.ended, channel.left_alone) = (true, true);
                channel.at = Instant::now();
            }
            ASK => {
                let kind = fields.string()?;
                let wanted = fields.flag()?;
                let over = channel.closed || channel.left_alone;
                let done = !over && self.ask(own, kind, fields)?;
                if wanted {
                    let channel = self.channels.get(&own).ok_or(WRONG)?;
                    let answer = channel.message(if done { YES } else { NO });
                    self.line.say(&answer)?;
                }
            }
            // This side asks nothing that has an answer.
            _ => {}
        }
        Ok(())
    }

    /// A request about the whole connection.
    fn global(&mut self, mut fields: Fields) -> Result<()> {
        let kind = fields.string()?;
        let wanted = fields.flag()?;
        let before = self.ears.len();
        let mut answer = match kind {
            b"tcpip-forward" => forward::from_tcp(self.visit, fields, &mut self.ears)?,
            b"streamlocal-forward@openssh.com" => {
                forward::from_unix(self.visit, fields, &mut self.ears)?
            }
            b"cancel-tcpip-forward" | b"cancel-streamlocal-forward@openssh.com" => {
                let tcp = kind == b"cancel-tcpip-forward";
                let place = fields.string()?;
                let port = if tcp { fields.number()? } else { 0 };
                let kind = if tcp {
                    forward::FROM_TCP
                } else {
                    forward::FROM_UNIX
                };
                let before = self.ears.len();
                self.ears.retain(|ear| !ear.is(kind, place, port));
                (self.ears.len() < before).then(Vec::new)
            }
            b"no-more-sessions@openssh.com" => {
                self.enough = true;
                Some(Vec::new())
            }
            PROVE => self.line.prove(fields)?,
            _ => None,
        };
        if self.ears.len() > before && self.room().is_err() {
            // It could take nobody in.
            self.ears.truncate(before);
            answer = None;
        }
        if !wanted {
            return Ok(());
        }
        self.line.say(&match answer {
            Some(more) => [&[GLOBAL_YES], &more[..]].concat(),
            None => vec![GLOBAL_NO],
        })
    }

    /// The client opens a channel.
    fn open(&mut self, mut fields: Fields) -> Result<()> {
        let kind = fields.string()?;
        let (theirs, room, most) = (fields.number()?, fields.number()?, fields.number()?);
        let name = String::from_utf8_lossy(kind);
        let limit = match &*name {
            tunnel::KIND => tunnel::TIMEOUT,
            name => name,
        };
        let mut channel = Channel::new(theirs, room, most, self.timeout(Some(limit)));
        if let Err(error) = self.room() {
            return self.refuse(theirs, (SHORT, error_text(&error)));
        }
        if self.full() {
            return self.refuse(
                theirs,
                (SHORT, "too many channels are not closed yet".into()),
            );
        }
        let reached = match &*name {
            "session" => {
                // A program that has ended by now does not count.
                self.reap();
                let sessions = self.channels.values().filter(|c| c.session.is_some());
                let count = sessions.count() + self.adrift.len();
                if self.enough || count >= self.visit.number("maxsessions") as usize {
                    return self.refuse(theirs, prohibited());
                }
                channel.session = Some(Session::default());
                let own = self.add(channel);
                return self.opened(own);
            }
            tunnel::KIND => match forward::tunnel(self.visit, fields)? {
                Ok(tunnel) => {
                    channel.tunnel = Some(tunnel);
                    channel.most = channel.most.min(room as usize);
                    let own = self.add(channel);
                    return self.opened(own);
                }
                Err(why) => return self.refuse(theirs, why),
            },
            forward::TO_TCP => forward::to_tcp(self.visit, fields)?,
            forward::TO_UNIX => forward::to_unix(self.visit, fields)?,
            _ => return self.refuse(theirs, (UNKNOWN, "unknown channel type".into())),
        };
        let own = self.add(channel);
        self.reached(own, reached)
    }
    /// A connection for a channel of the client is there, on its way, or not to be had.
    fn reached(&mut self, own: u32, reached: std::result::Result<Reached, No>) -> Result<()> {
        let channel = self.channels.get_mut(&own).ok_or(WRONG)?;
        let why = match reached {
            Ok(Reached::Later(dial)) => {
                channel.state = State::Dialing(Some(dial));
                return Ok(());
            }
            Ok(Reached::Now(socket)) => match channel.connect(socket) {
                Ok(()) => {
                    channel.state = State::Open;
                    channel.at = Instant::now();
                    return self.opened(own);
                }
                Err(error) => (SHORT, error_text(&error)),
            },
            Err(why) => why,
        };
        let theirs = channel.theirs;
        self.channels.remove(&own);
        self.refuse(theirs, why)
    }
    /// Keep a channel under the lowest number that is free.
    fn add(&mut self, channel: Channel) -> u32 {
        let own = (0..)
            .find(|own| !self.channels.contains_key(own) && !self.shut.contains_key(own))
            .unwrap_or(0);
        self.channels.insert(own, channel);
        own
    }
    fn opened(&mut self, own: u32) -> Result<()> {
        let mut message = self.channels.get(&own).ok_or(WRONG)?.message(OPENED);
        message.number(own);
        message.number(ROOM);
        message.number(PIECE as u32);
        self.line.say(&message)
    }
    fn refuse(&mut self, theirs: u32, (reason, why): No) -> Result<()> {
        let mut message = vec![OPEN_NO];
        message.number(theirs);
        message.number(reason);
        message.string(why.as_bytes());
        message.string(b"");
        self.line.say(&message)
    }

    /// A request about a channel. The answer is whether it is done.
    fn ask(&mut self, own: u32, kind: &[u8], mut fields: Fields) -> Result<bool> {
        let visit = self.visit;
        const OPENS: [&[u8]; 6] = [
            b"pty-req",
            b"shell",
            b"exec",
            b"subsystem",
            b"auth-agent-req@openssh.com",
            b"x11-req",
        ];
        if let Err(e) = if OPENS.contains(&kind) {
            self.room()
        } else {
            Ok(())
        } {
            let user = &visit.account.name;
            fault!("sshd: no session for '{user}': {}", error_text(&e));
            return Ok(false);
        }
        let others = self
            .channels
            .values()
            .filter_map(|c| c.session.as_ref()?.pid)
            .collect();
        let mut tunnels = self.channels.values().filter_map(|c| c.tunnel.as_ref());
        let tunnel = tunnels.next().map(|tunnel| tunnel.name.clone());
        let channel = self.channels.get_mut(&own).ok_or(WRONG)?;
        let Some(session) = &mut channel.session else {
            return Ok(false);
        };
        let begun = session.pid.is_some() || session.status.is_some();
        let asked = match kind {
            b"env" if !begun => {
                let (name, value) = (fields.string()?, fields.string()?);
                let accepted = visit.config.every("acceptenv", Some(&visit.to));
                let fits = |pattern: &Vec<u8>| patterns::matches(pattern, name);
                let odd = |bytes: &[u8]| bytes.contains(&0);
                if name.is_empty() || name.contains(&b'=') || odd(name) || odd(value) {
                    return Ok(false);
                }
                let fits = accepted.into_iter().flatten().any(fits);
                if fits && session.variables.len() < 1024 {
                    let entry = [name, b"=", value].concat();
                    crate::visit::put(&mut session.variables, entry);
                }
                return Ok(fits);
            }
            b"pty-req" if !begun && session.terminal.is_none() => {
                let term = fields.string()?;
                let size = terminal::size(&mut fields)?;
                let modes = fields.string()?;
                if !visit.grant.terminal || !visit.says_yes("permittty") {
                    return Ok(false);
                }
                match Terminal::open(&visit.account, term, size, modes) {
                    Ok(terminal) => session.terminal = Some(terminal),
                    Err(e) => fault!("sshd: terminal: {}", error_text(&e)),
                }
                return Ok(session.terminal.is_some());
            }
            // Nobody reads the output at the client. The program learns that as it would there.
            b"eow@openssh.com" => {
                if session.terminal.is_none() {
                    channel.outputs[0] = None;
                }
                return Ok(true);
            }
            b"window-change" => {
                let size = terminal::size(&mut fields)?;
                let done = session
                    .terminal
                    .as_ref()
                    .map(|terminal| terminal.resize(size));
                return Ok(done.is_some_and(|done| done.is_ok()));
            }
            b"signal" => {
                let name = String::from_utf8_lossy(fields.string()?).into_owned();
                let number = SIGNALS.iter().find(|(own, _)| *own == name);
                let (Some((_, number)), Some(pid), false) = (number, session.pid, session.forced)
                else {
                    return Ok(false);
                };
                // The program leads a session and a group of its own.
                return Ok(
                    forward::as_user(&visit.account, || signal::kill(-pid, *number)).is_ok(),
                );
            }
            b"auth-agent-req@openssh.com" if !begun => {
                if !forward::agent_allowed(visit) {
                    return Ok(false);
                }
                // One socket does for all sessions of the connection, and stays as long as that.
                if self.agent.is_none() {
                    match forward::agent(visit) {
                        Ok((ear, path)) => {
                            self.ears.push(ear);
                            self.agent = Some(path);
                        }
                        Err(e) => fault!("sshd: agent socket: {}", error_text(&e)),
                    }
                }
                session.agent = self.agent.is_some();
                return Ok(session.agent);
            }
            b"x11-req" if !begun && session.display.is_none() => {
                session.display = forward::display(visit, fields, &mut self.ears)?;
                return Ok(session.display.is_some());
            }
            b"shell" if !begun => Asked::Shell,
            b"exec" if !begun => Asked::Command(fields.string()?.to_vec()),
            b"subsystem" if !begun => Asked::Subsystem(fields.string()?.to_vec()),
            _ => return Ok(false),
        };
        // The other programs must not keep what this one is given.
        let kind = asked.kind();
        if visit.says_yes("exposeauthinfo") {
            match Steps::new(visit) {
                Ok(steps) => {
                    self.steps.insert(own, steps);
                }
                Err(e) => fault!("sshd: no file for SSH_USER_AUTH: {}", error_text(&e)),
            }
        }
        let setting = Setting {
            variables: &session.variables,
            terminal: session.terminal.as_mut(),
            agent: self.agent.as_deref().filter(|_| session.agent),
            display: session.display.as_ref(),
            steps: self.steps.get(&own).map(|steps| &*steps.path),
            tunnel,
            others,
        };
        match session::start(visit, asked, setting) {
            Ok(started) => {
                session.pid = Some(started.pid);
                session.forced = started.forced;
                (channel.input, channel.outputs) = (Some(started.input), started.outputs);
                channel.at = Instant::now();
                // From here on it is a session of this kind, and no plain one any more.
                let limit = self.timeout(Some(&kind));
                if let Some(channel) = self.channels.get_mut(&own) {
                    channel.limit = limit;
                }
                self.mark();
                Ok(true)
            }
            Err(why) => {
                let user = &visit.account.name;
                fault!("sshd: session for '{user}' refused: {why}");
                Ok(false)
            }
        }
    }

    /// Mark what goes to the client with the first kind of IPQoS while a session has a terminal, as
    /// whoever types wants short ways, and else with the second.
    fn mark(&self) {
        let Some(to) = self.visit.ends.address() else {
            return;
        };
        let terminal = |channel: &Channel| {
            channel
                .session
                .as_ref()
                .is_some_and(|s| s.terminal.is_some())
        };
        let typed = self.channels.values().any(terminal);
        let kinds = self.visit.config.values("ipqos", Some(&self.visit.to));
        if let Some(kind) = kinds.and_then(|kinds| kinds.get(usize::from(!typed))) {
            let kind = String::from_utf8_lossy(kind);
            bu_ssh::traffic::mark(self.line.stream().as_fd(), to, &kind);
        }
    }

    /// Note the programs that have ended.
    fn reap(&mut self) {
        while let Ok(Some((pid, status))) = bu_sys::shell::wait(-1, false, false) {
            let mut sessions = self
                .channels
                .values_mut()
                .filter_map(|c| c.session.as_mut());
            match sessions.find(|session| session.pid == Some(pid)) {
                Some(session) => (session.pid, session.status) = (None, Some(status)),
                None => drop(self.adrift.remove(&pid)),
            }
        }
    }

    /// Bring what is left in the terminals of programs that have ended. A job in the background can
    /// keep one, and there is then no word that nothing follows.
    fn drain(&mut self) -> Result<()> {
        let ended = |channel: &Channel| {
            let left = |s: &Session| s.terminal.is_some() && s.status.is_some();
            channel.outputs[0].is_some() && channel.session.as_ref().is_some_and(left)
        };
        let all = self.channels.iter().filter(|(_, channel)| ended(channel));
        for own in all.map(|(own, _)| *own).collect::<Vec<_>>() {
            self.carry(own, 0)?;
        }
        Ok(())
    }

    /// Say what is due about each channel, and keep only the numbers of one that is closed here.
    fn settle(&mut self) -> Result<()> {
        let mut gone = Vec::new();
        for (own, channel) in &mut self.channels {
            if !matches!(channel.state, State::Open) {
                if channel.left_alone {
                    gone.push(*own);
                }
                continue;
            }
            // A program that still runs keeps its session, and the client gets to know how it ends.
            if channel.left_alone && !channel.closed {
                channel.hang_up();
            }
            if channel.used >= ROOM / 2 && !channel.ended && !channel.closed {
                let mut message = channel.message(WINDOW);
                message.number(channel.used);
                self.line.say(&message)?;
                channel.left += channel.used;
                channel.used = 0;
            }
            let mut session = channel.session.as_mut();
            // The client's end of input is one for a program, but not for a terminal.
            let typed = session.as_ref().is_some_and(|s| s.terminal.is_some());
            if channel.ended && channel.waiting.is_empty() && !typed && channel.input.is_some() {
                let input = channel.input.take().map(OwnedFd::from);
                if let Some(input) = input.filter(|_| channel.socket) {
                    let _ = TcpStream::from(input).shutdown(Shutdown::Write);
                }
            }
            if channel.ended {
                channel.tunnel = None;
            }
            let silent = channel.outputs.iter().all(Option::is_none) && channel.tunnel.is_none();
            let begun = session
                .as_ref()
                .is_none_or(|s| s.pid.is_some() || s.status.is_some());
            if silent && begun && !channel.quiet && !channel.closed && !channel.left_alone {
                self.line.say(&channel_message(EOF, channel.theirs))?;
                channel.quiet = true;
            }
            if let Some(session) = session.as_mut().filter(|session| !session.told) {
                if let Some(status) = session.status.filter(|_| !channel.closed) {
                    self.line.say(&ending(channel.theirs, status))?;
                    session.told = true;
                }
            }
            let runs = session.is_some_and(|session| session.pid.is_some());
            if !channel.closed && (channel.left_alone && !runs || channel.over()) {
                self.line.say(&channel.message(CLOSE))?;
                if let Some(user) = channel.session.as_ref().map(|_| &self.visit.account.name) {
                    note!("sshd: session ended for user '{user}'");
                }
                channel.close();
            }
            if channel.closed && !channel.lingers() {
                gone.push(*own);
            }
        }
        for own in gone {
            let channel = self.channels.remove(&own);
            if let Some(channel) = channel.filter(|channel| !channel.left_alone) {
                self.shut.insert(own, channel.theirs);
            }
        }
        // What a session had to itself ends with it.
        let session = |own: &u32| self.channels.get(own)?.session.as_ref();
        self.steps.retain(|own, _| session(own).is_some());
        if self.ears.iter().any(|ear| ear.display().is_some()) {
            let sessions = self.channels.values().filter_map(|c| c.session.as_ref());
            let shown = sessions.filter_map(|session| Some(session.display.as_ref()?.number));
            let shown: Vec<u32> = shown.filter(|own| !self.spent.contains(own)).collect();
            let stays = |ear: &Ear| ear.display().is_none_or(|own| shown.contains(&own));
            self.ears.retain(stays);
        }
        self.spent.clear();
        match (self.channels.is_empty() && self.shut.is_empty(), self.idle) {
            (true, None) => self.idle = Some(Instant::now()),
            (false, Some(_)) => self.idle = None,
            _ => {}
        }
        Ok(())
    }

    /// Do what the clock asks for. A channel does not end for its silence while messages are left
    /// that could be for it.
    fn time(&mut self, read: bool) -> Result<()> {
        let now = Instant::now();
        let past = |since: Instant, limit: Option<Duration>| {
            limit.is_some_and(|limit| now.duration_since(since) >= limit)
        };
        if self.line.due() || past(self.keyed, self.renew) {
            match self.line.renew() {
                Err(error) if crate::server::late(&error) => return self.leave(SILENT),
                done => done?,
            }
            self.keyed = Instant::now();
            self.pulse.heard(self.keyed);
        }
        match self.pulse.beat(now) {
            Beat::Quiet => {}
            Beat::Ask => {
                // RFC 4254 section 4: a client answers a global request that it does not know
                // too, and says no.
                let mut message = vec![GLOBAL];
                message.string(b"keepalive@openssh.com");
                message.push(1);
                self.line.say(&message)?;
            }
            Beat::Gone => return self.leave(SILENT),
        }
        if !read {
            return Ok(());
        }
        if self.idle.is_some_and(|since| past(since, self.unused)) {
            return self.leave("terminating inactive connection");
        }
        let all = self.last().is_some_and(|last| past(last, self.limit));
        for (own, channel) in &mut self.channels {
            if channel.runs() && (all || past(channel.at, channel.limit)) {
                let user = &self.visit.account.name;
                note!("sshd: closed channel {own} of '{user}': nothing came or went");
                self.line.say(&channel.message(CLOSE))?;
                // Its program goes on, and the session counts for as long as that.
                if let Some(pid) = channel.session.as_ref().and_then(|session| session.pid) {
                    self.adrift.insert(pid, self.steps.remove(own));
                }
                channel.closed = true;
                channel.drop_all();
            }
        }
        Ok(())
    }
    fn leave(&mut self, why: &str) -> Result<()> {
        let (user, peer) = (&self.visit.account.name, self.visit.ends.peer);
        note!("sshd: connection of '{user}' from {peer}: {why}");
        Err(Error::Cut)
    }
    /// When something last came or went in any channel.
    fn last(&self) -> Option<Instant> {
        let runs = self.channels.values().filter(|channel| channel.runs());
        runs.map(|channel| channel.at).max()
    }
    /// How long nothing is due.
    fn left(&self) -> Option<Duration> {
        let now = Instant::now();
        let after = |since: Instant, limit: Option<Duration>| {
            limit.map(|limit| (since + limit).saturating_duration_since(now))
        };
        let mut all = vec![after(self.keyed, self.renew), self.pulse.left(now)];
        all.push(self.idle.and_then(|since| after(since, self.unused)));
        all.push(self.last().and_then(|last| after(last, self.limit)));
        let slow = self.channels.values().filter(|channel| channel.lingers());
        all.extend(slow.map(|channel| after(channel.at, Some(SLOW))));
        for channel in self.channels.values().filter(|channel| channel.runs()) {
            all.push(after(channel.at, channel.limit));
            if channel
                .session
                .as_ref()
                .is_some_and(|session| session.pid.is_some())
            {
                // One that goes on long after its output is not about to end.
                let silent = channel.outputs.iter().all(Option::is_none);
                let soon = silent && channel.at.elapsed() < LATER;
                all.push(Some(if soon { SOON } else { LATER }));
            }
        }
        // A signal that ends the connection can come just before the wait too.
        all.push(self.visit.opened.as_ref().map(|_| LATER));
        all.into_iter().flatten().min()
    }

    /// Wait until something can go on, and let it.
    fn wait(&mut self) -> Result<()> {
        let mut ready = vec![Ready::new(
            self.line.stream().as_fd(),
            self.line.waiting() < FULL,
            self.line.waiting() > 0,
        )];
        let mut tokens = vec![Token::Line];
        let mut add = |entry, token| {
            ready.push(entry);
            tokens.push(token);
        };
        let full = self.full();
        for (at, ear) in self.ears.iter().enumerate().filter(|_| !full) {
            add(Ready::new(ear.as_fd(), true, false), Token::Ear(at));
        }
        let room = self.line.waiting() < CROWDED;
        for (own, channel) in &self.channels {
            if let State::Dialing(Some(dial)) = &channel.state {
                add(
                    Ready::new(dial.socket.as_fd(), false, true),
                    Token::Dial(*own),
                );
            }
            if let Some(input) = channel
                .input
                .as_ref()
                .filter(|_| !channel.waiting.is_empty())
            {
                add(Ready::new(input.as_fd(), false, true), Token::Input(*own));
            }
            if let Some(tunnel) = channel
                .tunnel
                .as_ref()
                .filter(|_| room && channel.carries())
            {
                add(Ready::new(tunnel.as_fd(), true, false), Token::Tunnel(*own));
            }
            for (at, output) in channel.outputs.iter().enumerate() {
                if let Some(output) = output.as_ref().filter(|_| room && channel.speaks(at)) {
                    add(
                        Ready::new(output.as_fd(), true, false),
                        Token::Output(*own, at),
                    );
                }
            }
        }
        match wait_ready(&mut ready, self.left()) {
            Err(e) if e.kind() != ErrorKind::Interrupted => return Err(e.into()),
            // A program may have ended.
            Err(_) => return Ok(()),
            Ok(_) => {}
        }
        let ready: Vec<bool> = ready.iter().map(|entry| entry.ready).collect();
        let mut heard = false;
        for (token, _) in tokens.into_iter().zip(ready).filter(|(_, ready)| *ready) {
            match token {
                Token::Line => {
                    self.line.push()?;
                    if self.line.waiting() < FULL {
                        heard |= self.line.fill()?;
                    }
                }
                Token::Ear(at) => self.accept(at)?,
                Token::Dial(own) => {
                    let Some(channel) = self.channels.get_mut(&own) else {
                        continue;
                    };
                    if let State::Dialing(dial) = &mut channel.state {
                        if let Some(dial) = dial.take() {
                            let reached = dial.go_on(&self.visit.account);
                            self.reached(own, reached)?;
                        }
                    }
                }
                Token::Input(own) => {
                    if let Some(channel) = self.channels.get_mut(&own) {
                        channel.give(b"");
                    }
                }
                Token::Output(own, at) => self.carry(own, at)?,
                Token::Tunnel(own) => self.carry_packets(own)?,
            }
        }
        if heard {
            self.pulse.heard(Instant::now());
        }
        Ok(())
    }

    /// Someone here connects to a socket that listens for the client.
    fn accept(&mut self, at: usize) -> Result<()> {
        let ear = &self.ears[at];
        if ear.display().is_some_and(|own| self.spent.contains(&own)) {
            return Ok(());
        }
        let (socket, kind, more) = match self.room().and_then(|()| ear.next()) {
            Ok(next) => next,
            Err(e) => {
                if !matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) {
                    fault!("sshd: accept: {}", error_text(&e));
                    // Too many open files do not go away at once.
                    std::thread::sleep(SOON);
                }
                return Ok(());
            }
        };
        let name = match ear.kind {
            forward::AGENT | forward::DISPLAY => ear.kind,
            _ => kind,
        };
        self.spent.extend(ear.display().filter(|_| ear.once));
        let mut channel = Channel::new(0, 0, 0, self.timeout(Some(name)));
        channel.state = State::Asked;
        if let Err(e) = channel.connect(socket) {
            fault!("sshd: accept: {}", error_text(&e));
            return Ok(());
        }
        let own = self.add(channel);
        let mut message = vec![OPEN];
        message.string(kind.as_bytes());
        message.number(own);
        message.number(ROOM);
        message.number(PIECE as u32);
        message.extend(more);
        self.line.say(&message)
    }

    /// Bring what the network has for a tunnel to the client.
    fn carry_packets(&mut self, own: u32) -> Result<()> {
        let Some(channel) = self.channels.get_mut(&own) else {
            return Ok(());
        };
        while channel.carries() && self.line.waiting() < CROWDED {
            let Some(tunnel) = &channel.tunnel else { break };
            // A byte more than one message can have shows that a packet is too long.
            let size = match tunnel.read(&mut self.piece[9..channel.most + 10]) {
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                // Somebody took the device away.
                Err(_) => {
                    channel.tunnel = None;
                    break;
                }
                Ok(size) => size,
            };
            if size == 0 {
                continue;
            }
            self.piece[0] = DATA;
            self.piece[1..5].copy_from_slice(&channel.theirs.to_be_bytes());
            self.piece[5..9].copy_from_slice(&(size as u32).to_be_bytes());
            self.line.say(&self.piece[..9 + size])?;
            channel.room -= size as u32;
            channel.at = Instant::now();
        }
        Ok(())
    }

    /// Bring what a program or a socket has to the client.
    fn carry(&mut self, own: u32, at: usize) -> Result<()> {
        let Some(channel) = self.channels.get_mut(&own) else {
            return Ok(());
        };
        // The number of the message, the channel, the kind of the data, and its size.
        let head = if at == 0 { 9 } else { 13 };
        while channel.speaks(at) && self.line.waiting() < CROWDED {
            let size = (channel.room as usize).min(channel.most);
            let Some(mut output) = channel.outputs[at].as_ref() else {
                break;
            };
            let size = match output.read(&mut self.piece[head..head + size]) {
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == ErrorKind::WouldBlock => {
                    // What still has the terminal of a program that has ended does not keep the
                    // session.
                    let left = |s: &Session| s.terminal.is_some() && s.status.is_some();
                    if channel.session.as_ref().is_some_and(left) {
                        channel.outputs[at] = None;
                    }
                    break;
                }
                // A terminal says so with an error when no program has it any more.
                Ok(0) | Err(_) => {
                    channel.outputs[at] = None;
                    channel.at = Instant::now();
                    break;
                }
                Ok(size) => size,
            };
            self.piece[0] = if at == 0 { DATA } else { MORE_DATA };
            self.piece[1..5].copy_from_slice(&channel.theirs.to_be_bytes());
            if at == 1 {
                self.piece[5..9].copy_from_slice(&1u32.to_be_bytes());
            }
            self.piece[head - 4..head].copy_from_slice(&(size as u32).to_be_bytes());
            self.line.say(&self.piece[..head + size])?;
            channel.room -= size as u32;
            channel.at = Instant::now();
        }
        Ok(())
    }
}

#[test]
fn a_closed_channel_hands_on_what_is_left() {
    let (own, mut other) = std::os::unix::net::UnixStream::pair().unwrap();
    own.set_nonblocking(true).unwrap();
    let mut channel = Channel::new(0, 0, 0, None);
    channel.connect(own.into()).unwrap();
    let all: Vec<u8> = (0..1_000_000).map(|n| (n / 7) as u8).collect();
    channel.give(&all);
    assert!(!channel.waiting.is_empty());
    channel.close();
    assert!(channel.lingers());
    let mut got = Vec::new();
    while channel.lingers() {
        let mut part = [0; 4096];
        let size = other.read(&mut part).unwrap();
        got.extend(&part[..size]);
        channel.give(b"");
    }
    drop(channel);
    other.read_to_end(&mut got).unwrap();
    assert!(got == all);

    // Nobody waits for one who reads nothing, or for a program that is hung up on.
    let mut channel = Channel::new(0, 0, 0, None);
    channel.waiting.extend(b"left");
    channel.close();
    channel.at -= SLOW;
    assert!(!channel.lingers());
}

fn channel_message(number: u8, theirs: u32) -> Vec<u8> {
    let mut message = vec![number];
    message.number(theirs);
    message
}
/// How a program ended (section 6.10).
fn ending(theirs: u32, status: ExitStatus) -> Vec<u8> {
    let mut message = channel_message(ASK, theirs);
    let killed = status.signal().filter(|_| status.code().is_none());
    match killed.and_then(|n| SIGNALS.iter().find(|(_, number)| *number == n)) {
        Some((name, _)) => {
            message.string(b"exit-signal");
            message.push(0);
            message.string(name.as_bytes());
            message.push(status.core_dumped().into());
            message.string(b"");
            message.string(b"");
        }
        None => {
            message.string(b"exit-status");
            message.push(0);
            let code = status.code().or(killed.map(|n| 128 + n)).unwrap_or(255);
            message.number(code as u32);
        }
    }
    message
}
/// The names of signals in messages.
const SIGNALS: [(&str, i32); 13] = [
    ("ABRT", signal::SIGABRT),
    ("ALRM", signal::SIGALRM),
    ("FPE", signal::SIGFPE),
    ("HUP", signal::SIGHUP),
    ("ILL", signal::SIGILL),
    ("INT", signal::SIGINT),
    ("KILL", signal::SIGKILL),
    ("PIPE", signal::SIGPIPE),
    ("QUIT", signal::SIGQUIT),
    ("SEGV", signal::SIGSEGV),
    ("TERM", signal::SIGTERM),
    ("USR1", signal::SIGUSR1),
    ("USR2", signal::SIGUSR2),
];
