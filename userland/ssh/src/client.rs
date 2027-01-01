//! What happens once the user is logged in (RFC 4254): the session, the forwarded connections
//! beside it, and one loop that waits for all of them.
mod master;

use crate::{
    ahead::{Ahead, ENDS},
    ask::ask,
    channel::{Channel, Sink, Source, State, PIECE, ROOM},
    config::{shell, Settings},
    escape::{self, Escape, Step},
    forward::{
        self, dial, listen, socks, wanted, Caller, Ear, Reached, Socks, Terms, FROM_TCP, FROM_UNIX,
        TO_AGENT,
    },
    keywords::{devices, key_of},
    log::{self, Level},
    login,
    mux::Guest,
    options::{Exit, Plan},
    place::{Forward, Place, Way},
    reach::Peer,
    share::{self, allocated, Pipe, Road},
    terminal::Terminal,
    ticket::Watch,
    trust::{print, Book, News, Trusted},
    veil::Veil,
    x11::{self, Display, Guard, X11},
};
use bu_ssh::{
    certificate::Certificate,
    config::shown,
    door::Door,
    key::title,
    number::{
        ASK, CLOSE, DATA, DISCONNECT, EOF, GLOBAL, GLOBAL_NO, GLOBAL_YES, MORE_DATA, NO, OPEN,
        OPENED, OPEN_NO, WINDOW, YES,
    },
    patterns,
    tunnel::{self, Layer, Tunnel},
    wire::{Fields, Put},
    Beat, Error, Pulse,
};
use bu_sys::{
    accounts::session::{wait_ready, Ready},
    handlers::caught,
    shell::{self, Fork},
    signal::{self, sigaction, Sigaction, SIGINT, SIGTERM, SIGTSTP, SIGWINCH, SIG_IGN},
};
use std::{
    collections::{BTreeMap, VecDeque},
    env,
    fs::File,
    io::{self, ErrorKind, Write},
    os::{
        fd::{AsFd, OwnedFd},
        unix::ffi::OsStringExt,
    },
    path::PathBuf,
    rc::Rc,
    time::{Duration, Instant},
};

/// With this much on its way to the server, nothing more is read for it here, and with the second
/// amount nothing from it either.
const CROWDED: usize = 512 << 10;
const FULL: usize = 4 << 20;
/// How soon to look again for a signal that came just before a wait began.
const LATER: Duration = Duration::from_secs(1);
/// The reasons of section 5.1 for a channel that cannot be opened.
const PROHIBITED: u32 = 1;
const FAILED: u32 = 2;
const UNKNOWN: u32 = 3;
/// How many bytes a program of SOCKS can say ahead of its connection.
const SAID: usize = 4096;
const PROVE: &str = "hostkeys-prove-00@openssh.com";
/// The name of a request that no server knows. It is as short as one with an at sign can be, which
/// are the ones that anybody can choose (RFC 4250 section 4.6.1).
const VEIL: &str = "@";

const WRONG: Error = Error::Wrong("a message for a channel that is not there");

/// Why the loop is over.
enum Stop {
    /// With this status, after a session that came to its end.
    Exit(u8),
    /// The user wants to go at once.
    Leave,
    /// Another process goes on with the connection.
    Parent,
    /// The same, and it shares the connection with this one.
    Share(Pipe),
    /// This process is one of its own for a client of OpenSSH, and has a way to the master.
    Guest(Box<Guest>, Pipe),
    /// The server gives this process no session on the connection of another one.
    Alone,
    /// The connection is gone.
    Lost(Error),
    /// The server says nothing any more.
    Silent,
}
impl From<Error> for Stop {
    fn from(error: Error) -> Self {
        Self::Lost(error)
    }
}
impl From<io::Error> for Stop {
    fn from(error: io::Error) -> Self {
        Self::Lost(error.into())
    }
}
type Result<T> = std::result::Result<T, Stop>;

/// A socket that listens on the server.
struct Far {
    from: Place,
    to: Option<Place>,
    /// The host and the port, or the path, as the server names them.
    name: Vec<u8>,
    port: u32,
    up: bool,
    terms: Terms,
    /// Which of the processes that share the connection wants to know.
    share: Option<u32>,
    /// The one that had it made, if nobody else wants it.
    maker: Option<u32>,
}
/// Another process that shares the connection.
struct Share {
    pipe: Pipe,
    greeted: bool,
    /// The user lets it open channels.
    allowed: bool,
}
/// A channel between the server and such a process.
struct Relay {
    /// Nothing once the process is gone.
    share: Option<u32>,
    /// The numbers that the process and the server have for it.
    number: u32,
    theirs: Option<u32>,
    /// What ~# calls it.
    name: String,
    /// Whether the process closed it, and whether the server did.
    closed: bool,
    left_alone: bool,
}
/// What the next answer to a request about the whole connection is for. They come in the order of
/// the requests.
enum Wanted {
    /// Whether the server is there.
    Alive,
    Far(Place),
    Nothing,
    /// The last of what the master ends for this process.
    Back(u32),
    /// Text for the user, from the master.
    Text,
    /// Whether the server has these keys too.
    Proof(News),
}
#[derive(Clone, Copy, PartialEq)]
enum Main {
    None,
    /// The session, or the connection of -W.
    Open(u32),
    Over,
}

pub struct Client<'a> {
    /// The device of a tunnel that has no channel yet.
    pub tunnel: Option<Tunnel>,
    /// The user's tickets, if new keys are due once they are renewed.
    pub tickets: Option<Watch>,
    plan: &'a Plan,
    book: Book,
    trusted: Trusted,
    peer: &'a mut Peer,
    line: Road,
    /// What is typed while the connection waits for new keys.
    ahead: Rc<Ahead>,
    channels: BTreeMap<u32, Channel>,
    /// Sockets that listen here have numbers beside those of the channels.
    ears: BTreeMap<u32, Ear>,
    /// Those of other processes that share the connection have such numbers too.
    relays: BTreeMap<u32, Relay>,
    shares: BTreeMap<u32, Share>,
    /// The number of the next one. None comes back, because an answer of the server can be for one
    /// that is gone.
    next: u32,
    door: Option<Door>,
    /// How long the connection stays without any channel, and since when it has none.
    unused: Option<Duration>,
    idle: Option<Instant>,
    /// No process can share the connection any more, and it ends with those that do.
    last_call: bool,
    far: Vec<Far>,
    wanted: VecDeque<Wanted>,
    /// What the session asked for and has no answer to yet.
    asked: VecDeque<&'static str>,
    main: Main,
    status: Option<u8>,
    /// The socket of the agent that programs on the far side may reach.
    agent: Option<PathBuf>,
    /// The display that programs on the far side may reach, once somebody has asked for it. For
    /// those that are not trusted, it is there once for each session, whose time begins with it.
    displays: Vec<Display>,
    /// The client of OpenSSH that this process stands in for.
    guest: Option<Guest>,
    /// The processes of the master that stand in for such clients.
    kin: Vec<i32>,
    terminal: Terminal,
    /// The session has a terminal.
    typed: bool,
    veil: Veil,
    escape: Escape,
    /// Whether the server has said which keys it has.
    told: bool,
    /// What the session wrote is not all where it was to go.
    broken: bool,
    /// How many signals came before.
    seen: [u32; 5],
    /// What the signals did before they were counted.
    before: Vec<(i32, Sigaction)>,
    pulse: Pulse,
    /// How long all channels together may be silent.
    limit: Option<Duration>,
    /// When the keys were new, and how long they are good for.
    keyed: Instant,
    renew: Option<Duration>,
    began: Instant,
    /// Room for a message on its way out.
    piece: Vec<u8>,
}
fn seconds(number: u32) -> Option<Duration> {
    (number > 0).then(|| Duration::from_secs(number.into()))
}
/// Write for the user, past the log.
fn tell(text: &str) {
    let _ = io::stderr().lock().write_all(text.as_bytes());
}
/// Let go of the standard streams: whoever waits for the end of the output is not to wait for a
/// process in the background. As in the original, -v shows what that one does too.
fn let_go() -> io::Result<()> {
    let null = File::options().read(true).write(true).open("/dev/null")?;
    let debug = log::shows(Level::Debug) && log::is_shown();
    for fd in 0..if debug { 2 } else { 3 } {
        bu_sys::launch::redirect(&null, fd)?;
    }
    Ok(())
}
fn error_text(error: &io::Error) -> String {
    bu_diag::file_error(error).to_string()
}
/// How often each signal came that ends this program, and the one for a new size.
pub fn count() -> [u32; 5] {
    let [a, b, c, d] = ENDS;
    [a, b, c, d, SIGWINCH].map(caught)
}
pub fn ends() -> [i32; 4] {
    ENDS
}
/// The variables that the settings have for the session.
pub fn variables(settings: &Settings) -> Vec<(Vec<u8>, Vec<u8>)> {
    let patterns = settings.all("sendenv");
    let sent = env::vars_os().map(|(name, value)| (name.into_vec(), value.into_vec()));
    let sent = sent.filter(|(name, _)| patterns.iter().any(|one| patterns::matches(one, name)));
    let set = settings.all("setenv").iter().filter_map(|pair| {
        let at = pair.iter().position(|b| *b == b'=')?;
        Some((pair[..at].to_vec(), pair[at + 1..].to_vec()))
    });
    sent.chain(set).collect()
}
/// The kind of the terminal, for the far side.
pub fn term(plan: &Plan) -> Vec<u8> {
    let mut set = plan.settings.all("setenv").iter();
    let set = set.find_map(|pair| pair.strip_prefix(b"TERM="));
    let own = || env::var_os("TERM").unwrap_or_default().into_vec();
    let set = plan.term.clone().or(set.map(<[u8]>::to_vec));
    set.unwrap_or_else(own)
}
/// Whether a read failed because the terminal is gone. Nobody types there any more, so that this
/// is the end of the input, and nothing of it is lost.
fn hung_up(source: &Source, error: &io::Error) -> bool {
    // errno.h has these numbers on each system.
    const EIO: i32 = 5;
    const ENOTTY: i32 = 25;
    let state = bu_sys::terminal_attributes(source.file.as_fd());
    error.raw_os_error() == Some(EIO)
        && !state.is_err_and(|error| error.raw_os_error() == Some(ENOTTY))
}

impl<'a> Client<'a> {
    pub fn new(
        plan: &'a Plan,
        book: Book,
        trusted: Trusted,
        peer: &'a mut Peer,
        line: Road,
    ) -> Self {
        let settings = &plan.settings;
        let now = Instant::now();
        let limits = settings.text("rekeylimit").into_owned();
        let renew = limits.split(' ').nth(1).and_then(|time| time.parse().ok());
        let agent = match settings.word("forwardagent") {
            _ if !trusted.sure => None,
            b"no" => None,
            b"yes" => login::agent_path(plan),
            [b'$', name @ ..] if !name.starts_with(b"{") => {
                env::var_os(bu_sys::os_str(name)).map(PathBuf::from)
            }
            path => Some(PathBuf::from(bu_sys::os_str(path))),
        };
        let mut this = Self {
            tunnel: None,
            tickets: None,
            plan,
            book,
            trusted,
            peer,
            line,
            ahead: Rc::default(),
            channels: BTreeMap::new(),
            ears: BTreeMap::new(),
            relays: BTreeMap::new(),
            shares: BTreeMap::new(),
            next: 0,
            door: None,
            unused: None,
            idle: None,
            last_call: false,
            far: Vec::new(),
            wanted: VecDeque::new(),
            asked: VecDeque::new(),
            main: Main::None,
            status: None,
            // Without an agent there is nothing to reach.
            agent: agent.filter(|path| forward::local(path).is_ok()),
            displays: Vec::new(),
            guest: None,
            kin: Vec::new(),
            terminal: Terminal::new(),
            typed: plan.terminal,
            veil: Veil::new(settings.word("obscurekeystroketiming")),
            escape: Escape::new(key_of(settings.word("escapechar")).filter(|_| plan.terminal)),
            told: false,
            broken: false,
            seen: count(),
            before: Vec::new(),
            pulse: Pulse::new(
                settings.number("serveraliveinterval"),
                settings.number("serveralivecountmax"),
                now,
            ),
            limit: None,
            keyed: now,
            renew: renew.and_then(seconds),
            began: now,
            piece: vec![0; PIECE + 10],
        };
        this.limit = this.timeout("global");
        this.line.stream().be_patient(this.pulse.patience());
        // An exchange of keys can wait for a server that is gone, and the user can end that.
        let ahead = this.ahead.clone();
        this.line.stream().watch(move || ahead.enough());
        this
    }
    /// The time of ChannelTimeout for a kind of channel, or for all of them.
    fn timeout(&self, kind: &str) -> Option<Duration> {
        let pairs = self.plan.settings.all("channeltimeout").iter();
        let mut pairs = pairs.filter_map(|pair| bu_ssh::config::timeout(pair));
        let found = pairs.find(|(name, _)| match kind {
            "global" => *name == b"global",
            _ => *name != b"global" && patterns::matches(name, kind.as_bytes()),
        });
        found.and_then(|(_, time)| seconds(time))
    }

    /// Do all of it. What comes back is the status for the program, or nothing if a connection of
    /// its own can still do what the shared one did not.
    pub fn run(mut self) -> Option<u8> {
        let mut stop = match self.go() {
            Err(Stop::Share(pipe)) => {
                let plan = self.plan;
                drop(self);
                return Self::shared(plan, pipe);
            }
            Err(Stop::Guest(guest, pipe)) => {
                let plan = self.plan;
                drop(self);
                guest.serve(plan, pipe);
                return Some(0);
            }
            Err(Stop::Alone) => {
                // The user can end the login that follows.
                for (signal, before) in &self.before {
                    let _ = sigaction(*signal, Some(before), None);
                }
                if let Road::Shared(pipe) = &mut self.line {
                    pipe.take_back();
                }
                return None;
            }
            Err(stop) => stop,
            Ok(never) => match never {},
        };
        // The user ended a wait for the server.
        if let Stop::Lost(Error::Io(_)) = &stop {
            stop = match self.signals() {
                Err(signal) => signal,
                Ok(()) if self.ahead.left() => Stop::Leave,
                Ok(()) => stop,
            };
        }
        Some(self.finish(stop))
    }
    fn go(&mut self) -> Result<std::convert::Infallible> {
        for signal in ENDS {
            // nohup(1) and the like have a say in this.
            let mut before = Sigaction::default();
            sigaction(signal, None, Some(&mut before))?;
            if before.handler != SIG_IGN {
                sigaction(signal, Some(&Sigaction::counted()), None)?;
                self.before.push((signal, before));
            }
        }
        sigaction(SIGWINCH, Some(&Sigaction::counted()), None)?;
        let settings = &self.plan.settings;
        let forks = settings.yes("forkafterauthentication");
        if self.line.is_shared() {
            self.begin()?;
            // Without a session here, this process needs its terminal for a login.
            while forks && self.channels.values().any(|channel| !channel.answered) {
                self.turn()?;
            }
            if forks && self.fork()? {
                return Err(Stop::Parent);
            }
            loop {
                self.turn()?;
            }
        }
        self.forwards()?;
        self.door = share::open(self.plan).map_err(|Exit(status)| {
            self.typed = false;
            Stop::Exit(status)
        })?;
        let stays = self.door.is_some() && settings.word("controlpersist") != b"no";
        // With a session, its output still comes from the process that goes on.
        let silent =
            stays || self.plan.straight.is_none() && settings.word("sessiontype") == b"none";
        if stays || forks {
            // What becomes of -R is for the user, whom a process without streams cannot reach.
            let waits = silent || settings.yes("exitonforwardfailure");
            while waits && (!self.wanted.is_empty() || self.digs()) {
                self.turn()?;
            }
            self.line.flush()?;
        }
        if stays && self.plan.straight.is_some() && !self.trusted.sure {
            return Err(Stop::Exit(255));
        }
        if stays {
            self.stay()?;
        } else if forks {
            if self.fork()? {
                return Err(Stop::Parent);
            }
            if silent {
                let_go()?;
            }
        }
        if !stays {
            self.begin()?;
        }
        loop {
            self.turn()?;
        }
    }
    /// Whether the server has yet to say something about a tunnel.
    fn digs(&self) -> bool {
        let mut all = self.channels.values();
        all.any(|channel| channel.tunnel.is_some() && !channel.answered)
    }
    /// Go on in a process of its own, away from the terminal. The answer is whether this is the
    /// old one, which leaves the connection to the new one.
    fn fork(&mut self) -> Result<bool> {
        // Nothing here has more than one thread.
        if let Fork::Parent(_) = bu_sys::shell::fork()? {
            self.peer.forget();
            if let Some(door) = &mut self.door {
                door.forget();
            }
            return Ok(true);
        }
        let _ = bu_sys::process::setsid();
        // -W is there for its input and output, and those of -J stand for another ssh.
        if self.plan.straight.is_none() {
            if let Ok(null) = File::open("/dev/null") {
                bu_sys::launch::redirect(&null, 0)?;
            }
        }
        Ok(false)
    }
    /// Let the user end what waits for the server from here on.
    fn listen_ahead(&self) {
        let typing = self.typing();
        let on = typing.is_some_and(|channel| channel.source.is_some());
        let [seen @ .., _] = self.seen;
        self.ahead.begin(on, &self.escape, seen);
    }
    fn turn(&mut self) -> Result<()> {
        self.listen_ahead();
        // What has come counts before the time that a channel had for it.
        let all = self.messages()?;
        self.time(all)?;
        // New keys can bring messages with them, which must not lie there during the wait.
        self.messages()?;
        self.requests()?;
        self.kin
            .retain(|kin| matches!(shell::wait(*kin, false, false), Ok(None)));
        self.signals()?;
        self.settle()?;
        self.line.push()?;
        let shared = self.is_shared();
        if self.main == Main::Over
            && !shared
            && self.channels.values().all(|channel| channel.expired)
        {
            return Err(Stop::Exit(self.status.unwrap_or(255)));
        }
        self.unused(shared)?;
        if !self.line.due() {
            self.wait()?;
        }
        Ok(())
    }
    /// Hand on what came before the connection was gone.
    fn drain(&mut self) {
        for channel in self.channels.values_mut() {
            channel.at = Instant::now();
        }
        while count()[..4] == self.seen[..4] {
            let channels = self.channels.values().filter(|channel| !channel.done());
            let sinks = channels.flat_map(|channel| &channel.sinks);
            let files = sinks.filter(|sink| !sink.waiting.is_empty());
            let files = files.filter_map(|sink| sink.file.as_ref());
            let ready = files.map(|file| Ready::new(file.as_fd(), false, true));
            let mut ready: Vec<_> = ready.collect();
            if ready.is_empty() || wait_ready(&mut ready, Some(LATER)).is_err() {
                return;
            }
            for channel in self.channels.values_mut() {
                for sink in &mut channel.sinks {
                    if sink.give(b"") > 0 {
                        channel.at = Instant::now();
                    }
                }
            }
        }
    }
    /// Say how it ended, and tell the server.
    fn finish(&mut self, stop: Stop) -> u8 {
        let host = self.plan.settings.text("hostname").into_owned();
        let closed = || log::info(&format!("Connection to {host} closed."));
        let mut status = 255;
        if self.line.is_shared() {
            return self.finish_shared(stop, &host);
        }
        match stop {
            // `run` goes on after these.
            Stop::Share(_) | Stop::Guest(..) | Stop::Alone => {}
            Stop::Parent => {
                self.terminal.leave();
                return 0;
            }
            Stop::Leave | Stop::Exit(_) => {
                if let Stop::Exit(own) = stop {
                    status = own;
                    self.terminal.leave();
                }
                if self.typed {
                    closed();
                }
                let mut message = vec![DISCONNECT];
                message.number(11);
                message.string(b"disconnected by user");
                message.string(b"");
                let _ = self.line.say(&message);
                let _ = self.line.push();
            }
            Stop::Silent => {
                self.terminal.leave();
                log::error(&format!("Timeout, server {host} not responding."));
            }
            Stop::Lost(Error::Cut) => {
                self.drain();
                self.terminal.leave();
                log::error(&format!("Connection to {host} closed by remote host."));
                if self.typed {
                    closed();
                }
            }
            Stop::Lost(Error::Io(error)) => {
                self.drain();
                self.terminal.leave();
                let why = error_text(&error);
                log::error(&format!("Read from remote host {host}: {why}"));
                if self.typed {
                    closed();
                }
            }
            Stop::Lost(error) => {
                self.drain();
                self.terminal.leave();
                login::lost(self.peer, &error);
            }
        }
        let (sent, received) = self.line.stream().moved();
        let time = self.began.elapsed().as_secs_f64();
        log::at(
            Level::Verbose,
            &format!("Transferred: sent {sent}, received {received} bytes, in {time:.1} seconds"),
        );
        let each = |bytes: u64| bytes as f64 / time.max(0.001);
        let (sent, received) = (each(sent), each(received));
        log::at(
            Level::Verbose,
            &format!("Bytes per second: sent {sent:.1}, received {received:.1}"),
        );
        status
    }

    /// Begin all that is forwarded, at this end and at the other one.
    fn forwards(&mut self) -> Result<()> {
        let settings = &self.plan.settings;
        let strict = settings.yes("exitonforwardfailure");
        if !self.trusted.sure {
            // It was said that this does not happen.
            let tunnel = Layer::named(settings.word("tunnel")).is_some();
            let any = !settings.forwards.is_empty() || self.plan.straight.is_some() || tunnel;
            if strict && any {
                log::error("Error: forwarding disabled due to host key check failure");
                self.typed = false;
                return Err(Stop::Exit(255));
            }
            return Ok(());
        }
        let layer = Layer::named(settings.word("tunnel"));
        if let Some((tunnel, layer)) = self.tunnel.take().zip(layer) {
            let (_, unit) = devices(settings.word("tunneldevice"));
            let mut channel = Channel::new(State::Asked, tunnel::KIND.into());
            channel.tunnel = Some(tunnel);
            let own = self.open_far(channel, tunnel::KIND, &tunnel::wanted(layer, unit))?;
            let limit = self.timeout(tunnel::TIMEOUT);
            if let Some(channel) = self.channels.get_mut(&own) {
                channel.limit = limit;
            }
        }
        let all = &settings.forwards;
        let (far, near): (Vec<_>, Vec<_>) = all.iter().partition(|one| one.way == Way::Remote);
        for one in near {
            if !self.listen(one, Terms::of(settings, one), None) {
                log::error("Could not request local forwarding.");
                if strict {
                    self.typed = false;
                    return Err(Stop::Exit(255));
                }
            }
        }
        for one in far {
            self.ask_far(one, Terms::of(settings, one), None)?;
        }
        Ok(())
    }
    /// Listen here, for the process `maker` if it is not this one.
    fn listen(&mut self, one: &Forward, terms: Terms, maker: Option<u32>) -> bool {
        let ears = listen(self.plan, one, &terms);
        let any = !ears.is_empty();
        for mut ear in ears {
            ear.maker = maker;
            let own = self.free();
            self.ears.insert(own, ear);
        }
        any
    }
    /// Ask the server to listen, for the process `maker` if it is not this one.
    fn ask_far(&mut self, one: &Forward, terms: Terms, maker: Option<u32>) -> Result<()> {
        let mut message = vec![GLOBAL];
        let (name, port) = far_name(&one.from);
        let kind = match one.from {
            Place::Path(_) => "streamlocal-forward@openssh.com",
            Place::Port(..) => "tcpip-forward",
        };
        message.string(kind.as_bytes());
        message.push(1);
        message.string(&name);
        if let Place::Port(..) = one.from {
            message.number(port);
        }
        self.line.say(&message)?;
        self.wanted.push_back(Wanted::Far(one.from.clone()));
        self.far.push(Far {
            from: one.from.clone(),
            to: one.to.clone(),
            name,
            port,
            up: false,
            terms,
            share: maker,
            maker,
        });
        Ok(())
    }
    /// The server listens, or not.
    fn far_answered(&mut self, from: &Place, done: bool, mut fields: Fields) -> Result<()> {
        let Some(at) = self.far.iter().position(|far| !far.up && far.from == *from) else {
            return Ok(());
        };
        let share = self.far[at].share.take();
        if done {
            let far = &mut self.far[at];
            far.up = true;
            let chosen = far.port == 0 && matches!(far.from, Place::Port(..));
            if chosen {
                far.port = fields.number()?;
            }
            let (to, port) = (far.to.as_ref(), chosen.then_some(far.port));
            match (share, port) {
                (Some(share), port) => self.answer_far(share, Ok(port)),
                (None, Some(port)) => log::info(&allocated(to, port)),
                _ => {}
            }
            return Ok(());
        }
        self.far.remove(at);
        let what = match from {
            Place::Path(path) => format!("path {}", shown(path)),
            Place::Port(_, port) => format!("port {port}"),
        };
        let line = format!("remote port forwarding failed for listen {what}");
        if let Some(share) = share {
            self.answer_far(share, Err(&line));
            return Ok(());
        }
        if self.plan.settings.yes("exitonforwardfailure") {
            log::error(&format!("Error: {line}"));
            self.typed = false;
            return Err(Stop::Exit(255));
        }
        log::error(&format!("Warning: {line}"));
        Ok(())
    }

    /// Open the session, or the one connection of -W.
    fn begin(&mut self) -> Result<()> {
        let settings = &self.plan.settings;
        let input = |null: bool| match null {
            true => File::open("/dev/null").map(|file| Source {
                file,
                shared: false,
            }),
            false => Source::shared(io::stdin()),
        };
        if let Some((host, port)) = &self.plan.straight {
            if !self.trusted.sure {
                return Err(Stop::Exit(255));
            }
            let caller = Caller {
                address: "127.0.0.1".into(),
                port: 65535,
            };
            let to = Place::Port(Some(host.clone()), *port);
            let mut channel = Channel::new(State::Asked, format!("direct-tcpip {}", said(&to)));
            channel.sinks[0] = Sink::shared(io::stdout())?;
            channel.source = Some(input(false)?);
            let (kind, more) = wanted(&to, &caller);
            let own = self.open_far(channel, kind, &more)?;
            self.main = Main::Open(own);
            return Ok(());
        }
        let kind = match settings.word("sessiontype") {
            b"none" => return Ok(()),
            b"subsystem" => format!("session:subsystem:{}", shown(&self.plan.command)),
            _ if self.plan.command.is_empty() => "session:shell".into(),
            _ => "session:command".into(),
        };
        let mut channel = Channel::new(State::Asked, "client-session".into());
        channel.sinks = [Sink::shared(io::stdout())?, Sink::shared(io::stderr())?];
        let source = input(settings.yes("stdinnull"))?;
        if self.typed {
            *self.ahead.terminal.borrow_mut() = Some(source.file.try_clone()?);
        }
        channel.source = Some(source);
        let limit = self.timeout(&kind);
        let own = self.open_far(channel, "session", &[])?;
        if let Some(channel) = self.channels.get_mut(&own) {
            channel.limit = limit;
        }
        self.main = Main::Open(own);
        if self.line.is_shared() || self.door.is_some() {
            return Ok(());
        }
        // Nobody else gets a session on this connection, so the server need not wait for one.
        let mut message = vec![GLOBAL];
        message.string(b"no-more-sessions@openssh.com");
        message.push(0);
        self.line.say(&message)?;
        Ok(())
    }
    /// The request that lets programs on the far side reach the display here, or that of the
    /// master, if the settings want it and there is one.
    fn display(&mut self) -> Option<Vec<u8>> {
        if let Road::Shared(pipe) = &self.line {
            return pipe.display.clone();
        }
        let (plan, sure) = (self.plan, self.trusted.sure);
        let wanted = sure && plan.settings.yes("forwardx11");
        if !wanted {
            return None;
        }
        self.displays.retain(|display| !display.is_late());
        if let Some(display) = self.displays.last().filter(|display| !display.ends()) {
            return Some(display.request());
        }
        let display = Display::find(plan)?;
        let request = display.request();
        self.displays.push(display);
        Some(request)
    }
    /// The server gave us a session: ask for all that belongs to it.
    fn start(&mut self, own: u32) -> Result<()> {
        let display = self.display();
        let plan = self.plan;
        let settings = &plan.settings;
        let channel = self.channels.get(&own).ok_or(WRONG)?;
        let ask = |kind: &str, wanted: bool| {
            let mut message = channel.message(ASK);
            message.string(kind.as_bytes());
            message.push(wanted.into());
            message
        };
        if let Some(display) = display {
            log::debug("Requesting X11 forwarding with authentication spoofing.");
            let mut message = ask("x11-req", true);
            message.extend(display);
            self.line.say(&message)?;
            self.asked.push_back(x11::REQUEST);
        }
        if self.agent.is_some() || self.line.has_agent() {
            log::debug("Requesting authentication agent forwarding.");
            self.line.say(&ask("auth-agent-req@openssh.com", false))?;
        }
        if plan.terminal {
            let mut message = ask("pty-req", true);
            message.string(&term(plan));
            message.extend(self.terminal.size());
            message.string(&self.terminal.modes(self.line.is_shared()));
            self.line.say(&message)?;
            self.asked.push_back("PTY allocation");
        }
        for (name, value) in variables(settings) {
            log::debug(&format!(
                "channel {own}: setting env {} = \"{}\"",
                shown(&name),
                shown(&value)
            ));
            let mut message = ask("env", false);
            message.string(&name);
            message.string(&value);
            self.line.say(&message)?;
        }
        let command = &plan.command;
        let kind = match settings.word("sessiontype") {
            b"subsystem" => "subsystem",
            _ if command.is_empty() => "shell",
            _ => "exec",
        };
        let mut message = ask(kind, true);
        if kind != "shell" {
            let what = if kind == "exec" { "command" } else { kind };
            log::debug(&format!("Sending {what}: {}", shown(command)));
            message.string(command);
        }
        self.line.say(&message)?;
        self.asked.push_back(kind);
        if self.typed {
            self.terminal.enter();
        }
        Ok(())
    }

    /// The lowest number that is free.
    fn free(&self) -> u32 {
        let used = |own: &u32| {
            self.channels.contains_key(own)
                || self.ears.contains_key(own)
                || self.relays.contains_key(own)
        };
        (0..).find(|own| !used(own)).unwrap_or(0)
    }
    /// Keep a channel, and ask the server to open it.
    fn open_far(&mut self, channel: Channel, kind: &str, more: &[u8]) -> Result<u32> {
        let own = self.free();
        self.channels.insert(own, channel);
        self.ask_open(own, kind, more)?;
        Ok(own)
    }
    fn ask_open(&mut self, own: u32, kind: &str, more: &[u8]) -> Result<()> {
        let mut message = vec![OPEN];
        message.string(kind.as_bytes());
        message.number(own);
        message.number(ROOM);
        message.number(PIECE as u32);
        message.extend(more);
        self.line.say(&message)?;
        let limit = self.timeout(kind);
        if let Some(channel) = self.channels.get_mut(&own) {
            channel.state = State::Asked;
            channel.limit = limit;
        }
        Ok(())
    }

    /// Do what the messages that have come ask for. The answer is whether that is all of them:
    /// some stay while there is too much on its way to the server.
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
            GLOBAL_YES | GLOBAL_NO => {
                let done = message[0] == GLOBAL_YES;
                return match self.wanted.pop_front() {
                    Some(Wanted::Far(from)) => self.far_answered(&from, done, fields),
                    Some(Wanted::Proof(news)) => self.proved(&news, done, fields),
                    Some(Wanted::Alive | Wanted::Nothing) => Ok(()),
                    Some(Wanted::Back(share)) => {
                        self.answer_far(share, Ok(None));
                        Ok(())
                    }
                    Some(Wanted::Text) => {
                        tell(&String::from_utf8_lossy(fields.0));
                        Ok(())
                    }
                    None => Err(Error::Wrong("an answer that nobody asked for").into()),
                };
            }
            OPEN => return self.open(fields),
            OPENED..=NO => {}
            _ => return Ok(self.line.unknown()?),
        }
        let own = fields.number()?;
        if self.relays.contains_key(&own) {
            return self.relayed(own, message);
        }
        let channel = self.channels.get_mut(&own).ok_or(WRONG)?;
        let is_main = self.main == Main::Open(own);
        match message[0] {
            OPENED => {
                if !matches!(channel.state, State::Asked) {
                    return Err(WRONG.into());
                }
                channel.agree(fields.number()?, fields.number()?, fields.number()?);
                if channel.tunnel.is_some() {
                    channel.most = channel.most.min(channel.room as usize);
                }
                channel.state = State::Open;
                channel.answered = true;
                channel.at = Instant::now();
                let answer = std::mem::take(&mut channel.answer);
                channel.sinks[0].give(&answer);
                if is_main && self.plan.straight.is_none() {
                    self.start(own)?;
                } else if is_main {
                    self.status = Some(0);
                }
                // By now the modes of its terminal are known, which it is free to change.
                if let Some(guest) = self.guest.as_mut().filter(|_| is_main) {
                    guest.opened();
                }
            }
            OPEN_NO => {
                if !matches!(channel.state, State::Asked) {
                    return Err(WRONG.into());
                }
                let reason = match fields.number()? {
                    PROHIBITED => "administratively prohibited",
                    FAILED => "connect failed",
                    UNKNOWN => "unknown channel type",
                    4 => "resource shortage",
                    _ => "unknown reason",
                };
                let why = shown(fields.string()?);
                let end = if why.is_empty() { "" } else { ": " };
                let shared = self.line.is_shared();
                log::at(
                    if shared { Level::Debug } else { Level::Error },
                    &format!("channel {own}: open failed: {reason}{end}{why}"),
                );
                let gone = self.channels.remove(&own);
                if gone.is_some_and(|channel| channel.tunnel.is_some()) {
                    log::error("Tunnel forwarding failed");
                    if self.plan.settings.yes("exitonforwardfailure") {
                        self.typed = false;
                        return Err(Stop::Exit(255));
                    }
                }
                if let Some(guest) = self.guest.as_mut().filter(|_| is_main) {
                    guest.refused();
                    return Err(Stop::Leave);
                }
                if is_main {
                    const REFUSED: &str = "request failed: Session open refused by peer";
                    if shared && self.plan.straight.is_none() {
                        log::error(&format!("mux_client_request_session: session {REFUSED}"));
                        return Err(Stop::Alone);
                    } else if shared {
                        log::error(&format!("Stdio forwarding {REFUSED}"));
                    } else if self.plan.straight.is_some() {
                        log::error("stdio forwarding failed");
                    }
                    self.typed = false;
                    return Err(Stop::Exit(255));
                }
            }
            WINDOW => {
                let more = fields.number()?;
                let room = channel.room.checked_add(more);
                channel.room = room.ok_or(Error::Wrong("a window that is too large"))?;
            }
            DATA | MORE_DATA => {
                let kind = match message[0] {
                    MORE_DATA => fields.number()? as usize,
                    _ => 0,
                };
                let bytes = fields.string()?;
                let size = bytes.len() as u32;
                let left = channel.left.checked_sub(size);
                channel.left = left.ok_or(Error::Wrong("more than the window allows"))?;
                channel.at = Instant::now();
                match (&channel.state, channel.sinks.get_mut(kind)) {
                    _ if channel.ended => channel.used += size,
                    _ if channel.tunnel.is_some() => {
                        if let Some(tunnel) = channel.tunnel.as_ref().filter(|_| kind == 0) {
                            tunnel.write(bytes);
                        }
                        channel.used += size;
                    }
                    // The answer to the question where it goes is not here yet.
                    (State::Asking { .. } | State::Dialing(_), _) if kind == 0 => {
                        channel.said.extend(bytes);
                        self.said(own)?;
                    }
                    (State::Open, Some(_)) if kind == 0 => match channel.give(bytes) {
                        Some(used) => channel.used += used,
                        None => self.wrong(own)?,
                    },
                    (State::Open, Some(sink)) => channel.used += sink.give(bytes),
                    _ => channel.used += size,
                }
            }
            EOF => channel.ended = true,
            CLOSE => channel.left_alone = true,
            ASK => {
                let kind = fields.string()?;
                let wanted = fields.flag()?;
                let done = is_main && self.told_status(kind, fields)?;
                if wanted {
                    let channel = self.channels.get(&own).ok_or(WRONG)?;
                    if !channel.closed {
                        let answer = channel.message(if done { YES } else { NO });
                        self.line.say(&answer)?;
                    }
                }
            }
            _ => {
                if !is_main {
                    return Ok(());
                }
                let what = self.asked.pop_front();
                if let Some(what) = what.filter(|what| message[0] == NO && *what != VEIL) {
                    log::error(&format!("{what} request failed on channel {own}"));
                    if what == x11::REQUEST {
                        return Ok(());
                    }
                    let forced =
                        matches!(self.plan.settings.word("requesttty"), b"true" | b"force");
                    self.terminal.leave();
                    if let Some(guest) = self.guest.as_mut().filter(|_| what == "PTY allocation") {
                        guest.no_terminal();
                    }
                    if what != "PTY allocation" || forced {
                        self.typed = false;
                        return Err(Stop::Exit(255));
                    }
                    self.escape = Escape::new(None);
                }
            }
        }
        Ok(())
    }
    /// What the server tells about the session.
    fn told_status(&mut self, kind: &[u8], mut fields: Fields) -> Result<bool> {
        match kind {
            b"exit-status" => {
                let status = fields.number()?;
                log::debug(&format!("Exit status {status}"));
                self.status = Some(status as u8);
            }
            b"exit-signal" => {
                let name = shown(fields.string()?);
                log::debug(&format!("Exit signal {name}"));
                self.status = Some(255);
            }
            // Nobody there reads what this side sends.
            b"eow@openssh.com" => {
                if let Main::Open(own) = self.main {
                    if let Some(channel) = self.channels.get_mut(&own) {
                        channel.source = None;
                    }
                }
            }
            _ => return Ok(false),
        }
        Ok(true)
    }

    /// A request about the whole connection.
    fn global(&mut self, mut fields: Fields) -> Result<()> {
        let kind = fields.string()?;
        let wanted = fields.flag()?;
        if kind == b"hostkeys-00@openssh.com" && !self.told {
            self.told = true;
            self.host_keys(fields)?;
        }
        if wanted {
            self.line.say(&[GLOBAL_NO])?;
        }
        Ok(())
    }
    /// The server says which keys it has. It has to prove that before the file gets them.
    fn host_keys(&mut self, mut fields: Fields) -> Result<()> {
        let settings = &self.plan.settings;
        if !self.trusted.updates || settings.word("updatehostkeys") == b"false" {
            return Ok(());
        }
        // A question can come only where a user is, and not in the middle of a command's work.
        let alone = !self.plan.terminal || !self.plan.command.is_empty();
        if settings.word("updatehostkeys") == b"ask" && (alone || settings.yes("batchmode")) {
            log::debug("UpdateHostKeys=ask needs a shell and someone to ask; disabling");
            return Ok(());
        }
        let mut offered = Vec::new();
        while !fields.0.is_empty() {
            offered.push(fields.string()?);
        }
        // A list without the key that the server has just used is no list of its keys, and all
        // that the file has about it would go.
        let host = self.line.host();
        let plain = Certificate::read(host).map_or_else(|_| host.to_vec(), |own| own.key);
        if !offered.contains(&&plain[..]) {
            return Ok(());
        }
        // The user can have added a key by now, here or by another ssh.
        self.book.again(self.plan);
        let news = self.book.news(self.plan, &offered);
        if news.keys.is_empty() {
            if !news.is_empty() {
                self.learn(&news);
            }
            return Ok(());
        }
        let mut message = vec![GLOBAL];
        message.string(PROVE.as_bytes());
        message.push(1);
        for key in &news.keys {
            message.string(key);
        }
        self.line.say(&message)?;
        self.wanted.push_back(Wanted::Proof(news));
        Ok(())
    }
    fn proved(&mut self, news: &News, done: bool, mut fields: Fields) -> Result<()> {
        if !done {
            log::debug("Server failed to confirm ownership of private host keys");
            return Ok(());
        }
        for key in &news.keys {
            let mut signed = Vec::new();
            signed.string(PROVE.as_bytes());
            signed.string(self.line.session());
            signed.string(key);
            if !bu_ssh::is_signed(key, &signed, fields.string()?) {
                log::error(&format!("server gave bad signature for {} key", title(key)));
                return Ok(());
            }
        }
        self.learn(news);
        Ok(())
    }
    /// Bring the file up to what the server has.
    fn learn(&mut self, news: &News) {
        if self.plan.settings.word("updatehostkeys") == b"ask" {
            let raw = self.terminal.is_raw();
            self.terminal.leave();
            log::info("The server has updated its host keys.");
            log::info("These changes were verified by the server's existing trusted key.");
            for key in &news.keys {
                log::info(&format!(
                    "Learned new hostkey: {} {}",
                    title(key),
                    print(self.plan, key)
                ));
            }
            let mut prompt = "Accept updated hostkeys? (yes/no): ";
            let fine = loop {
                match ask(prompt, true).as_deref().map(<[u8]>::trim_ascii) {
                    Some(b"yes") => break true,
                    Some(b"no") | None => break false,
                    Some(_) => prompt = "Please type 'yes' or 'no': ",
                }
            };
            if raw {
                self.terminal.enter();
            }
            if !fine {
                return;
            }
        }
        if let Err(error) = self.book.learn(self.plan, news) {
            log::error(&format!("known hosts: {}", error_text(&error)));
        }
    }

    /// The server opens a channel, for a connection to a socket of ours there, or to the agent.
    fn open(&mut self, mut fields: Fields) -> Result<()> {
        let kind = fields.string()?;
        let (theirs, room, most) = (fields.number()?, fields.number()?, fields.number()?);
        let mut channel = Channel::new(State::Dialing(None), shown(kind));
        channel.agree(theirs, room, most);
        channel.limit = self.timeout(&channel.name);
        let kind = String::from_utf8_lossy(kind);
        let (reached, to) = match &*kind {
            TO_AGENT => {
                let Some(path) = &self.agent else {
                    return self.refuse(theirs, PROHIBITED, "no agent is forwarded");
                };
                channel.limit = self.timeout("agent-connection");
                (
                    forward::agent(path, self.line.bond()).map(Reached::Now),
                    None,
                )
            }
            FROM_TCP | FROM_UNIX => {
                let name = fields.string()?;
                let port = match &*kind {
                    FROM_TCP => Some(fields.number()?),
                    _ => None,
                };
                let same = |far: &&Far| match far.from {
                    Place::Port(..) => port == Some(far.port),
                    Place::Path(_) => port.is_none(),
                };
                let far = self.far.iter().filter(same);
                let Some(far) = far.clone().find(|far| far.up && far.name == name) else {
                    let place = shown(name);
                    log::error(&format!(
                        "Warning: the server forwards a connection that nobody asked for: {place}"
                    ));
                    return self.refuse(theirs, PROHIBITED, "not requested");
                };
                let Some(to) = far.to.clone() else {
                    // The program there says where it goes, once it can.
                    channel.state = State::Asking {
                        here: false,
                        greeted: false,
                    };
                    channel.answered = true;
                    channel.terms = Some(far.terms.clone());
                    let own = self.free();
                    self.channels.insert(own, channel);
                    return self.opened(own);
                };
                channel.name = format!("{kind} to {}", said(&to));
                (dial(self.plan, &to), Some(to))
            }
            X11 => {
                fields.string()?;
                fields.number()?;
                let Some(display) = self.displays.last() else {
                    log::error("Warning: the server wants to reach the display, and may not");
                    return self.refuse(theirs, PROHIBITED, "not requested");
                };
                if self.displays.iter().all(Display::is_late) {
                    let line = "Rejected X11 connection after ForwardX11Timeout expired";
                    log::at(Level::Verbose, line);
                    return self.refuse(theirs, PROHIBITED, "too late");
                }
                channel.limit = self.timeout(x11::TIMEOUT);
                channel.guard = Some(Guard::new(&self.displays));
                (dial(self.plan, &display.place), Some(display.place.clone()))
            }
            _ => return self.refuse(theirs, UNKNOWN, "unknown channel type"),
        };
        channel.to = to;
        let own = self.free();
        self.channels.insert(own, channel);
        self.reached(own, reached)
    }
    fn opened(&mut self, own: u32) -> Result<()> {
        let mut message = self.channels.get(&own).ok_or(WRONG)?.message(OPENED);
        message.number(own);
        message.number(ROOM);
        message.number(PIECE as u32);
        Ok(self.line.say(&message)?)
    }
    fn refuse(&mut self, theirs: u32, reason: u32, why: &str) -> Result<()> {
        let mut message = vec![OPEN_NO];
        message.number(theirs);
        message.number(reason);
        message.string(why.as_bytes());
        message.string(b"");
        Ok(self.line.say(&message)?)
    }
    /// A connection from here is there, on its way, or not to be had.
    fn reached(&mut self, own: u32, reached: std::result::Result<Reached, String>) -> Result<()> {
        let channel = self.channels.get_mut(&own).ok_or(WRONG)?;
        let done = match reached {
            Ok(Reached::Later(dial)) => {
                channel.state = State::Dialing(Some(dial));
                return Ok(());
            }
            Ok(Reached::Now(socket)) => channel.connect(socket).map_err(|e| error_text(&e)),
            Err(why) => Err(why),
        };
        let Err(why) = done else {
            channel.state = State::Open;
            channel.at = Instant::now();
            let said = std::mem::take(&mut channel.said);
            // A server can send this before it hears that there is a connection.
            let used = channel.give(&said);
            channel.used += used.unwrap_or(said.len() as u32);
            if !channel.answer.is_empty() {
                let answer = std::mem::take(&mut channel.answer);
                let mut message = channel.message(DATA);
                message.string(&answer);
                channel.room = channel.room.saturating_sub(answer.len() as u32);
                self.line.say(&message)?;
            }
            if !channel.answered {
                channel.answered = true;
                self.opened(own)?;
            }
            return match used {
                Some(_) => Ok(()),
                None => self.wrong(own),
            };
        };
        let place = match &channel.to {
            Some(Place::Port(host, port)) => {
                let host = shown(host.as_deref().unwrap_or_default());
                format!("connect_to {host} port {port}")
            }
            Some(Place::Path(path)) => format!("connect_to {}", shown(path)),
            None => "agent".into(),
        };
        log::debug(&format!("{place}: {why}"));
        log::error(&match channel.guard {
            Some(_) => format!("{}: {why}", place.replacen("_to", "", 1)),
            None => format!("{place}: failed."),
        });
        let theirs = channel.theirs;
        if channel.answered {
            channel.state = State::Open;
            channel.stop();
            channel.left_alone |= channel.closed;
            return self.close(own);
        }
        self.channels.remove(&own);
        self.refuse(theirs, FAILED, &why)
    }
    /// A program that does not have the cookie for it wants to reach the display.
    fn wrong(&mut self, own: u32) -> Result<()> {
        log::error("X11 connection rejected because of wrong authentication.");
        self.close(own)
    }
    fn close(&mut self, own: u32) -> Result<()> {
        let channel = self.channels.get_mut(&own).ok_or(WRONG)?;
        channel.stop();
        if !channel.closed {
            channel.closed = true;
            let message = channel.message(CLOSE);
            self.line.say(&message)?;
        }
        Ok(())
    }

    /// Go on with what a program of SOCKS has said.
    fn said(&mut self, own: u32) -> Result<()> {
        loop {
            let channel = self.channels.get_mut(&own).ok_or(WRONG)?;
            let State::Asking { here, greeted } = channel.state else {
                return Ok(());
            };
            let step = socks(&channel.said, greeted);
            let (answer, used, to) = match step {
                Socks::More if channel.said.len() < SAID => return Ok(()),
                Socks::Answer(answer, used) => {
                    channel.state = State::Asking {
                        here,
                        greeted: true,
                    };
                    (answer, used, None)
                }
                Socks::Go(to, answer, used) => (answer, used, Some(to)),
                Socks::More | Socks::Wrong => {
                    if here {
                        self.channels.remove(&own);
                        return Ok(());
                    }
                    return self.close(own);
                }
            };
            channel.said.drain(..used);
            if !here {
                channel.used += used as u32;
            }
            let Some(to) = to else {
                if here {
                    channel.sinks[0].give(&answer);
                } else {
                    let mut message = channel.message(DATA);
                    message.string(&answer);
                    channel.room = channel.room.saturating_sub(answer.len() as u32);
                    self.line.say(&message)?;
                }
                continue;
            };
            channel.to = Some(to.clone());
            // Not before the connection is there.
            channel.answer = answer;
            if here {
                let caller = channel.caller.take().unwrap_or(Caller {
                    address: "127.0.0.1".into(),
                    port: 65535,
                });
                channel.name = format!("direct-tcpip to {}", said(&to));
                let (kind, more) = wanted(&to, &caller);
                return self.ask_open(own, kind, &more);
            }
            channel.name = format!("forwarded-tcpip to {}", said(&to));
            if !channel
                .terms
                .as_ref()
                .is_some_and(|terms| terms.allows(&to))
            {
                log::debug(&format!(
                    "PermitRemoteOpen does not let the server reach {}",
                    said(&to)
                ));
                return self.close(own);
            }
            channel.state = State::Dialing(None);
            let reached = dial(self.plan, &to);
            return self.reached(own, reached);
        }
    }

    /// The session that the user types to.
    fn typing(&self) -> Option<&Channel> {
        let Main::Open(own) = self.main else {
            return None;
        };
        let channel = self.channels.get(&own).filter(|_| self.typed);
        channel.filter(|channel| channel.is_open() && !channel.closed)
    }

    /// Say what is due about each channel, and forget those that both sides have closed.
    fn settle(&mut self) -> Result<()> {
        let mut gone = Vec::new();
        let mut broken = None;
        for (own, channel) in &mut self.channels {
            let is_main = self.main == Main::Open(*own);
            if !channel.answered {
                // The far side knows nothing about a program that left ahead of its connection.
                if let (State::Asking { .. }, None) = (&channel.state, &channel.source) {
                    gone.push(*own);
                }
                continue;
            }
            if channel.is_open() && !channel.closed {
                while !channel.said.is_empty() && channel.room > 0 && channel.most > 0 {
                    let most = (channel.room as usize).min(channel.most);
                    let size = channel.said.len().min(most);
                    let mut message = channel.message(DATA);
                    message.string(&channel.said[..size]);
                    self.line.say(&message)?;
                    channel.said.drain(..size);
                    channel.room -= size as u32;
                }
            }
            if channel.used >= ROOM / 2 && !channel.ended && !channel.closed {
                let mut message = channel.message(WINDOW);
                message.number(channel.used);
                self.line.say(&message)?;
                channel.left += channel.used;
                channel.used = 0;
            }
            let mut lost = false;
            for sink in &mut channel.sinks {
                let Some(error) = sink.broken.take() else {
                    continue;
                };
                lost = true;
                if is_main && error.kind() != ErrorKind::BrokenPipe {
                    broken = Some(error);
                }
            }
            if lost && is_main && self.plan.straight.is_none() && !channel.deaf && !channel.closed {
                // The program there learns that nobody reads what it writes.
                let mut message = channel.message(ASK);
                message.string(b"eow@openssh.com");
                message.push(0);
                self.line.say(&message)?;
                channel.deaf = true;
            } else if lost {
                channel.deaf = true;
            }
            if channel.ended && channel.is_open() && !channel.hears() {
                channel.tunnel = None;
                channel.finish();
            }
            if channel.is_open()
                && channel.source.is_none()
                && channel.tunnel.is_none()
                && channel.said.is_empty()
                && !channel.quiet
                && !channel.closed
            {
                self.line.say(&channel.message(EOF))?;
                channel.quiet = true;
            }
            // A session ends when the server says so.
            let session = is_main && self.plan.straight.is_none();
            let over =
                !session && channel.quiet && (channel.ended || channel.deaf) && !channel.hears();
            if !channel.closed && (channel.left_alone || over) {
                self.line.say(&channel.message(CLOSE))?;
                channel.closed = true;
                channel.at = Instant::now();
                channel.stop();
            }
            if channel.closed && channel.left_alone && channel.done() {
                gone.push(*own);
            }
        }
        if let Some(error) = broken {
            log::error(&format!("ssh: standard output: {}", error_text(&error)));
            self.broken = true;
        }
        for own in gone {
            self.channels.remove(&own);
            if self.main == Main::Open(own) {
                self.main = Main::Over;
                // Whoever waits for the other connections can end that by ^C.
                self.terminal.leave();
                if self.broken {
                    self.status = Some(255);
                }
            }
        }
        Ok(())
    }

    /// Do what the signals that came ask for.
    fn signals(&mut self) -> Result<()> {
        let now = count();
        let before = std::mem::replace(&mut self.seen, now);
        for (at, signal) in ENDS.into_iter().enumerate() {
            if now[at] == before[at] {
                continue;
            }
            log::at(Level::Verbose, &format!("Killed by signal {signal}."));
            log::set(Level::Info.min(log::level()));
            // The end of a forwarding without a session is no failure.
            let fine = signal == SIGTERM && self.main == Main::None;
            return Err(Stop::Exit(if fine { 0 } else { 255 }));
        }
        if now[4] != before[4] {
            self.resize()?;
            for kin in &self.kin {
                let _ = signal::kill(*kin, SIGWINCH);
            }
        }
        Ok(())
    }
    fn resize(&mut self) -> Result<()> {
        let Main::Open(own) = self.main else {
            return Ok(());
        };
        let channel = self.channels.get(&own).ok_or(WRONG)?;
        if !self.typed || !channel.is_open() || channel.closed {
            return Ok(());
        }
        let mut message = channel.message(ASK);
        message.string(b"window-change");
        message.push(0);
        message.extend(self.terminal.size());
        Ok(self.line.say(&message)?)
    }

    /// Do what the clock asks for. A channel does not end for its silence while messages are left
    /// that could be for it.
    fn time(&mut self, read: bool) -> Result<()> {
        let now = Instant::now();
        let past = |since: Instant, limit: Option<Duration>| {
            limit.is_some_and(|limit| now.duration_since(since) >= limit)
        };
        let fresh = self
            .tickets
            .as_mut()
            .is_some_and(|tickets| tickets.renewed(now));
        if fresh || self.line.due() || past(self.keyed, self.renew) {
            self.renew()?;
        }
        match self.pulse.beat(now) {
            Beat::Quiet => {}
            Beat::Ask => {
                // RFC 4254 section 4: a server answers a global request that it does not know
                // too, and says no.
                let mut message = vec![GLOBAL];
                message.string(b"keepalive@openssh.com");
                message.push(1);
                self.line.say(&message)?;
                self.wanted.push_back(Wanted::Alive);
            }
            Beat::Gone => return Err(Stop::Silent),
        }
        if !read {
            return Ok(());
        }
        let all = self.last().is_some_and(|last| past(last, self.limit));
        let late = self.channels.iter().filter(|(_, channel)| {
            channel.is_open() && !channel.closed && (all || past(channel.at, channel.limit))
        });
        for own in late.map(|(own, _)| *own).collect::<Vec<_>>() {
            log::debug(&format!("channel {own}: closing after its timeout"));
            self.close(own)?;
            if let Some(channel) = self.channels.get_mut(&own) {
                channel.expired = true;
            }
            if self.main == Main::Open(own) {
                // Its program there can run on for as long as it likes.
                self.main = Main::Over;
                self.terminal.leave();
            }
        }
        Ok(())
    }
    /// Agree on new keys.
    fn renew(&mut self) -> Result<()> {
        // An escape of the user can be what brought us here.
        self.listen_ahead();
        match self.line.renew() {
            Err(Error::Io(error)) if error.kind() == ErrorKind::TimedOut => {
                return Err(Stop::Silent)
            }
            done => done?,
        }
        self.keyed = Instant::now();
        self.pulse.heard(self.keyed);
        Ok(())
    }
    /// When something last came or went in any channel.
    fn last(&self) -> Option<Instant> {
        let open = self.channels.values();
        let open = open.filter(|channel| channel.is_open() && !channel.closed);
        open.map(|channel| channel.at).max()
    }
    /// How long nothing is due.
    fn left(&self) -> Duration {
        let now = Instant::now();
        let after = |since: Instant, limit: Option<Duration>| {
            limit.map(|limit| (since + limit).saturating_duration_since(now))
        };
        let mut all = vec![after(self.keyed, self.renew), self.pulse.left(now)];
        all.push(
            self.veil
                .next()
                .map(|next| next.saturating_duration_since(now)),
        );
        all.push(self.idle.and_then(|since| after(since, self.unused)));
        all.push(self.last().and_then(|last| after(last, self.limit)));
        let open = self.channels.values().filter(|channel| channel.is_open());
        all.extend(open.map(|channel| after(channel.at, channel.limit)));
        all.into_iter().flatten().fold(LATER, Duration::min)
    }

    /// Wait until something can go on, and let it.
    fn wait(&mut self) -> Result<()> {
        /// What a descriptor of the wait is.
        #[derive(Clone, Copy)]
        enum Token {
            Line,
            Ear(u32),
            Door,
            Share(u32),
            Dial(u32),
            Sink(u32, usize),
            Source(u32),
            Tunnel(u32),
            Guest,
        }
        if !self.ahead.is_empty() && self.line.waiting() < CROWDED {
            if let (Main::Open(own), Some(true)) = (self.main, self.typing().map(Channel::speaks)) {
                return self.carry(own);
            }
        }
        let line = Ready::new(
            self.line.stream().as_fd(),
            self.line.waiting() < FULL,
            self.line.waiting() > 0,
        );
        let mut ready = vec![line];
        let mut tokens = vec![Token::Line];
        let mut add = |entry, token| {
            ready.push(entry);
            tokens.push(token);
        };
        for (own, ear) in &self.ears {
            add(Ready::new(ear.as_fd(), true, false), Token::Ear(*own));
        }
        let room = self.line.waiting() < CROWDED;
        if let Some(door) = &self.door {
            add(Ready::new(door.as_fd(), true, false), Token::Door);
        }
        if let Some(guest) = &self.guest {
            add(Ready::new(guest.as_fd(), true, false), Token::Guest);
        }
        for (id, share) in &self.shares {
            let pipe = &share.pipe;
            let entry = Ready::new(pipe.as_fd(), room, pipe.waiting() > 0);
            add(entry, Token::Share(*id));
        }
        let beat = self.veil.next().map(|next| next <= Instant::now());
        for (own, channel) in &self.channels {
            if let State::Dialing(Some(dial)) = &channel.state {
                let socket = dial.socket.as_fd();
                add(Ready::new(socket, false, true), Token::Dial(*own));
            }
            for (at, sink) in channel.sinks.iter().enumerate() {
                if let Some(file) = sink.file.as_ref().filter(|_| !sink.waiting.is_empty()) {
                    let entry = Ready::new(file.as_fd(), false, true);
                    add(entry, Token::Sink(*own, at));
                }
            }
            if let Some(tunnel) = channel
                .tunnel
                .as_ref()
                .filter(|_| room && channel.carries())
            {
                add(Ready::new(tunnel.as_fd(), true, false), Token::Tunnel(*own));
            }
            let asks = matches!(channel.state, State::Asking { here: true, .. });
            if let Some(source) = &channel.source {
                let later = beat == Some(false) && self.main == Main::Open(*own);
                if asks || room && channel.speaks() && !later {
                    let entry = Ready::new(source.file.as_fd(), true, false);
                    add(entry, Token::Source(*own));
                }
            }
        }
        match wait_ready(&mut ready, Some(self.left())) {
            Err(e) if e.kind() != ErrorKind::Interrupted => return Err(e.into()),
            Err(_) => return Ok(()),
            Ok(_) => {}
        }
        let ready: Vec<bool> = ready.iter().map(|entry| entry.ready).collect();
        for (token, _) in tokens.into_iter().zip(ready).filter(|(_, ready)| *ready) {
            match token {
                Token::Line => {
                    self.line.push()?;
                    if self.line.waiting() < FULL && self.line.fill()? {
                        self.pulse.heard(Instant::now());
                    }
                }
                Token::Ear(own) => self.accept(own)?,
                Token::Door => self.admit(),
                Token::Share(id) => self.hear(id, room)?,
                Token::Dial(own) => {
                    let Some(channel) = self.channels.get_mut(&own) else {
                        continue;
                    };
                    if let State::Dialing(dial) = &mut channel.state {
                        if let Some(dial) = dial.take() {
                            let reached = dial.go_on();
                            self.reached(own, reached)?;
                        }
                    }
                }
                Token::Sink(own, at) => {
                    if let Some(channel) = self.channels.get_mut(&own) {
                        channel.used += channel.sinks[at].give(b"");
                        if channel.closed {
                            channel.at = Instant::now();
                        }
                    }
                }
                Token::Source(own) => self.carry(own)?,
                Token::Tunnel(own) => self.carry_packets(own)?,
                Token::Guest => {
                    if self.guest.as_mut().is_some_and(|guest| !guest.is_there()) {
                        return Err(Stop::Leave);
                    }
                }
            }
        }
        if beat == Some(true) && self.veil.over(Instant::now()) {
            self.pretend()?;
        }
        Ok(())
    }

    /// Someone here connects to a socket that is forwarded.
    fn accept(&mut self, at: u32) -> Result<()> {
        let Some(ear) = self.ears.get(&at) else {
            return Ok(());
        };
        let to = ear.to.clone();
        let (socket, caller): (OwnedFd, Caller) = match ear.next() {
            Ok(next) => next,
            Err(e) => {
                if !matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::Interrupted) {
                    log::error(&format!("accept: {}", error_text(&e)));
                    // Too many open files do not go away at once.
                    std::thread::sleep(Duration::from_millis(20));
                }
                return Ok(());
            }
        };
        let state = State::Asking {
            here: true,
            greeted: false,
        };
        let mut channel = Channel::new(state, "dynamic-tcpip".into());
        if let Err(e) = channel.connect(socket) {
            log::error(&format!("accept: {}", error_text(&e)));
            return Ok(());
        }
        let Some(to) = to else {
            channel.caller = Some(caller);
            let own = self.free();
            self.channels.insert(own, channel);
            return Ok(());
        };
        let (kind, more) = wanted(&to, &caller);
        channel.name = format!(
            "{kind} to {}, from {} port {}",
            said(&to),
            caller.address,
            caller.port
        );
        self.open_far(channel, kind, &more)?;
        Ok(())
    }

    /// Send a message that looks like a key, and whose answer looks like one that is shown. A
    /// server without a ping says no to a request that it does not know (RFC 4254 section 5.4), and
    /// the packets of both have the same length.
    fn pretend(&mut self) -> Result<()> {
        let Some(channel) = self.typing().filter(|channel| channel.source.is_some()) else {
            return Ok(());
        };
        let mut message = channel.message(ASK);
        if self.line.ping()? {
            return Ok(());
        }
        message.string(VEIL.as_bytes());
        message.push(1);
        self.line.say(&message)?;
        self.asked.push_back(VEIL);
        Ok(())
    }
    /// Bring what the network here has for a tunnel to the far side.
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
    /// Bring what is typed, or what a socket has, to the far side.
    fn carry(&mut self, own: u32) -> Result<()> {
        loop {
            let Some(channel) = self.channels.get_mut(&own) else {
                return Ok(());
            };
            let asks = matches!(channel.state, State::Asking { here: true, .. });
            if !asks && (!channel.speaks() || self.line.waiting() >= CROWDED) {
                return Ok(());
            }
            let Some(source) = &channel.source else {
                return Ok(());
            };
            let shared = source.shared;
            let typed = self.typed && self.main == Main::Open(own);
            let most = match asks {
                true => SAID,
                // An escape that turns out to be none adds a byte.
                false => (channel.room as usize).min(channel.most) - usize::from(typed),
            };
            let ahead = match typed {
                true => self.ahead.take(&mut self.piece[9..9 + most]),
                false => 0,
            };
            let read = match ahead {
                0 => source.read(&mut self.piece[9..9 + most]),
                size => Ok(size),
            };
            let size = match read {
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == ErrorKind::WouldBlock => return Ok(()),
                // The far side would take the end of a part for the end of all.
                Err(e) if self.main == Main::Open(own) && !hung_up(source, &e) => {
                    log::error(&format!("ssh: standard input: {}", error_text(&e)));
                    return Err(Stop::Exit(255));
                }
                Ok(0) | Err(_) => {
                    channel.source = None;
                    return Ok(());
                }
                Ok(size) => size,
            };
            channel.at = Instant::now();
            if asks {
                channel.said.extend(&self.piece[9..9 + size]);
                self.said(own)?;
                continue;
            }
            if typed {
                for step in self.escape.read(&self.piece[9..9 + size]) {
                    match step {
                        Step::Send(keys) => self.send(own, &keys)?,
                        Step::Do(letter) => self.act(own, letter)?,
                    }
                }
                self.veil.typed(Instant::now(), size);
            } else {
                channel.room -= size as u32;
                self.piece[0] = DATA;
                self.piece[1..5].copy_from_slice(&channel.theirs.to_be_bytes());
                self.piece[5..9].copy_from_slice(&(size as u32).to_be_bytes());
                self.line.say(&self.piece[..9 + size])?;
            }
            if shared {
                return Ok(());
            }
        }
    }
    fn send(&mut self, own: u32, bytes: &[u8]) -> Result<()> {
        let channel = self.channels.get_mut(&own).ok_or(WRONG)?;
        channel.room = channel.room.saturating_sub(bytes.len() as u32);
        let mut message = channel.message(DATA);
        message.string(bytes);
        self.veil.spoke = true;
        Ok(self.line.say(&message)?)
    }

    /// Do what an escape asks for.
    fn act(&mut self, own: u32, letter: u8) -> Result<()> {
        let settings = &self.plan.settings;
        let line = settings.yes("enableescapecommandline");
        let key = key_of(settings.word("escapechar")).unwrap_or(b'~');
        let name = format!("{}{}", escape::shown(key), escape::shown(letter));
        let shared = self.line.is_shared();
        match letter {
            b'C' | b'V' | b'v' | b'&' | 26 if shared => tell(&format!(
                "{name} escape not available to multiplexed sessions\r\n"
            )),
            b'R' if shared => {
                self.line.renew()?;
                self.wanted.push_back(Wanted::Nothing);
            }
            b'#' if shared => {
                self.line.say(&crate::share::request("list", &[]))?;
                self.wanted.push_back(Wanted::Text);
                tell(&format!("{name}\r\n"));
            }
            b'.' => return Err(Stop::Leave),
            b'B' => {
                tell(&format!("{name}\r\n"));
                // RFC 4335, with the usual time in milliseconds.
                let mut message = self.channels.get(&own).ok_or(WRONG)?.message(ASK);
                message.string(b"break");
                message.push(0);
                message.number(1000);
                self.line.say(&message)?;
            }
            b'R' => self.renew()?,
            b'V' | b'v' => {
                let level = log::step(letter == b'v');
                tell(&format!("{name} [LogLevel {level}]\r\n"));
            }
            26 => {
                tell(&format!("{name} [suspend ssh]\r\n"));
                self.terminal.leave();
                // All programs of the same command line stop with this one.
                signal::kill(0, SIGTSTP)?;
                self.terminal.look();
                self.terminal.enter();
                self.resize()?;
            }
            b'#' => {
                tell(&format!("{name}\r\n{}", self.list()));
            }
            b'&' => {
                tell(&format!("{name} [backgrounded]\r\n"));
                self.line.flush()?;
                if self.fork()? {
                    self.terminal.leave();
                    let host = settings.text("hostname");
                    log::info(&format!("Connection to {host} closed."));
                    return Err(Stop::Parent);
                }
                // The new process never had the terminal, and does not set it back.
                self.terminal = Terminal::new();
                self.typed = false;
                self.ears.clear();
                // The end of the input, as a terminal has it.
                self.send(own, b"\x04")?;
                if let Some(channel) = self.channels.get_mut(&own) {
                    channel.source = None;
                }
            }
            b'C' if !line => tell("commandline disabled\r\n"),
            b'C' => {
                self.terminal.leave();
                let command = ask("\r\nssh> ", true).unwrap_or_default();
                // ^C is for this line alone.
                self.seen[0] = caught(SIGINT);
                let done = self.command(command.trim_ascii());
                self.terminal.enter();
                done?;
            }
            _ => tell(&format!("{name}\r\n{}", escape::help(key, line, shared))),
        }
        Ok(())
    }
    /// One command of the line that ~C opens.
    fn command(&mut self, text: &[u8]) -> Result<()> {
        let invalid = || log::write("Invalid command.");
        let way = |letter: u8| match letter {
            b'L' => Some((Way::Local, "local")),
            b'R' => Some((Way::Remote, "remote")),
            b'D' => Some((Way::Dynamic, "dynamic")),
            _ => None,
        };
        match text {
            [] => {}
            [b'?' | b'h' | b'H', ..] | [b'-', b'?' | b'h' | b'H', ..] => tell(escape::COMMANDS),
            [b'!', own @ ..] if self.plan.settings.yes("permitlocalcommand") => {
                let _ = shell(own).status();
            }
            [b'-', b'K', letter, place @ ..] => {
                let Some((way, _)) = way(*letter) else {
                    invalid();
                    return Ok(());
                };
                let Some(place) = Forward::read(Way::Dynamic, place.trim_ascii()) else {
                    log::write("Bad forwarding close specification.");
                    return Ok(());
                };
                log::write(match self.cancel(way, &place.from, None)? {
                    true => "Canceled forwarding.",
                    false => "Unknown port forwarding.",
                });
            }
            [b'-', letter, place @ ..] => {
                let Some((way, name)) = way(*letter) else {
                    invalid();
                    return Ok(());
                };
                let Some(one) = Forward::read(way, place.trim_ascii()) else {
                    log::write(&format!("Bad {name} forwarding specification."));
                    return Ok(());
                };
                let terms = Terms::of(&self.plan.settings, &one);
                let done = match way {
                    Way::Remote => {
                        self.ask_far(&one, terms, None)?;
                        true
                    }
                    _ => self.listen(&one, terms, None),
                };
                log::write(match done {
                    true => "Forwarding port.",
                    false => "Port forwarding failed.",
                });
            }
            _ => invalid(),
        }
        Ok(())
    }
    /// Listen no more. The connections that are there stay. `to` is where they have to go, if
    /// that counts.
    fn cancel(&mut self, way: Way, from: &Place, to: Option<&Option<Place>>) -> Result<bool> {
        let there = |own: &Option<Place>| to.is_none_or(|to| to == own);
        if way != Way::Remote {
            let before = self.ears.len();
            let dynamic = way == Way::Dynamic;
            self.ears.retain(|_, ear| {
                ear.from != *from || ear.to.is_none() != dynamic || !there(&ear.to)
            });
            return Ok(self.ears.len() < before);
        }
        // The port can be one that the server chose.
        let same = |far: &Far| match (&far.from, from) {
            (Place::Port(own, named), Place::Port(host, port)) => {
                own == host && (far.port == u32::from(*port) || named == port)
            }
            (own, from) => own == from,
        };
        let mut all = self.far.iter();
        let Some(at) = all.position(|far| far.up && same(far) && there(&far.to)) else {
            return Ok(false);
        };
        self.end_far(at)?;
        self.wanted.push_back(Wanted::Nothing);
        Ok(true)
    }
    /// Ask the server to listen no more.
    fn end_far(&mut self, at: usize) -> Result<()> {
        let far = self.far.remove(at);
        let mut message = vec![GLOBAL];
        match far.from {
            Place::Path(_) => {
                message.string(b"cancel-streamlocal-forward@openssh.com");
                message.push(1);
                message.string(&far.name);
            }
            Place::Port(..) => {
                message.string(b"cancel-tcpip-forward");
                message.push(1);
                message.string(&far.name);
                message.number(far.port);
            }
        }
        Ok(self.line.say(&message)?)
    }
}

/// How the server is to know a place where it listens. Without a host, that is for itself alone,
/// and an empty one is for everybody (RFC 4254 section 7.1).
fn far_name(from: &Place) -> (Vec<u8>, u32) {
    match from {
        Place::Path(path) => (path.clone(), 0),
        Place::Port(None, port) => (b"localhost".to_vec(), (*port).into()),
        Place::Port(Some(host), port) => {
            let host = if host == b"*" { b"" } else { &host[..] };
            (host.to_vec(), (*port).into())
        }
    }
}
/// A place in a line of the log.
fn said(place: &Place) -> String {
    match place {
        Place::Path(path) => shown(path),
        Place::Port(host, port) => {
            format!("{} port {port}", shown(host.as_deref().unwrap_or_default()))
        }
    }
}
